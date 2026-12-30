//! Whether you are in a call, for CollapsibleUI on macOS (#1657): the plugin runs in the proxy
//! there and the loader sees no gateway event, so this keeps an `in_call.sub` connection to the
//! proxy, which pushes what the plugin knows (`in_call.push`). While you are in a call, or nobody
//! said, the channel list keeps the voice panel and is not hidden.

use crate::ipc::{self, Msg};
use std::io::BufRead;
use std::sync::atomic::{AtomicU8, Ordering};

/// What the proxy said last: 0 nothing, 1 in no call, 2 in a call.
#[derive(Default)]
pub struct InCall(AtomicU8);

impl InCall {
    /// Whether you are in a call; `None` when nobody said.
    pub fn now(&self) -> Option<bool> {
        match self.0.load(Ordering::Acquire) {
            1 => Some(false),
            2 => Some(true),
            _ => None,
        }
    }

    fn set(&self, in_call: Option<bool>) {
        let byte = match in_call {
            None => 0,
            Some(false) => 1,
            Some(true) => 2,
        };
        self.0.store(byte, Ordering::Release);
    }
}

/// What the proxy said, for CollapsibleUI's thread.
#[cfg(target_os = "macos")]
pub static IN_CALL: InCall = InCall(AtomicU8::new(0));

/// Reads `in_call.push` lines from `r` into `call` until the connection ends, then forgets what
/// it said. Returns why it ended.
pub fn read_pushes<R: BufRead>(r: &mut R, call: &InCall) -> String {
    let why = loop {
        match ipc::read_line(r) {
            Err(e) => break format!("read failed: {e}"),
            Ok(Err(e)) => break format!("bad line: {e}"),
            Ok(Ok(ipc::Read1::Eof)) => break "closed".into(),
            Ok(Ok(ipc::Read1::Line(l))) => match ipc::decode_line(&l) {
                Ok(Msg::InCallPush { in_call }) => call.set(in_call),
                Ok(_) => break "not an in_call.push".into(),
                Err(e) => break format!("bad line: {e}"),
            },
        }
    };
    call.set(None);
    why
}

/// CollapsibleUI is on: subscribes to the proxy. Called once, by the worker.
#[cfg(target_os = "macos")]
pub fn start() {
    super::voice_feed::subscribe("in call", Msg::InCallSub, |mut r| {
        read_pushes(&mut r, &IN_CALL)
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wire(msgs: &[Msg]) -> Vec<u8> {
        msgs.iter()
            .flat_map(|msg| ipc::encode_line(msg).unwrap())
            .collect()
    }

    #[test]
    fn the_last_push_is_kept_until_the_connection_ends() {
        let call = InCall::default();
        let lines = wire(&[
            Msg::InCallPush { in_call: None },
            Msg::InCallPush {
                in_call: Some(false),
            },
        ]);
        assert_eq!(read_pushes(&mut lines.as_slice(), &call), "closed");
        // Nobody says any more.
        assert_eq!(call.now(), None);
        let lines = wire(&[
            Msg::InCallPush {
                in_call: Some(true),
            },
            Msg::VoiceSub,
        ]);
        assert_eq!(
            read_pushes(&mut lines.as_slice(), &call),
            "not an in_call.push"
        );
        assert_eq!(call.now(), None);
    }

    #[test]
    fn each_answer_is_told_apart() {
        let call = InCall::default();
        for in_call in [Some(true), Some(false), None] {
            call.set(in_call);
            assert_eq!(call.now(), in_call);
        }
    }
}

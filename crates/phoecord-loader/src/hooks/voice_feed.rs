//! Who is in voice, for UserVoiceShow's badges in the member list on macOS (#1657): the plugins run
//! in the proxy there and the loader sees no gateway event, so this keeps a `voice.sub` connection
//! to the proxy, which pushes who is in voice and how they are silenced (`voice.push`), never
//! where. A list of its own, not the plugin's `shared_voice`: that one also knows channels and
//! servers, which nobody tells a Mac's loader.

use crate::ipc::{self, Msg};
use phoecord_plugins::state::Quiet;
use phoecord_plugins::user_voice_show::Badge;
use std::collections::HashMap;
use std::io::BufRead;
#[cfg(target_os = "macos")]
use std::sync::LazyLock;
use std::sync::{Mutex, MutexGuard, PoisonError};

/// Everyone in voice, by user id.
#[derive(Default)]
pub struct InVoice(Mutex<HashMap<u64, Option<Quiet>>>);

impl InVoice {
    fn lock(&self) -> MutexGuard<'_, HashMap<u64, Option<Quiet>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The badge after `user`'s name, if they are in voice.
    pub fn badge_of(&self, user: u64) -> Option<Badge> {
        self.lock().get(&user).map(|&quiet| Badge::of(quiet))
    }
}

/// What the proxy said, for the member list's rows.
#[cfg(target_os = "macos")]
pub static IN_VOICE: LazyLock<InVoice> = LazyLock::new(InVoice::default);

/// Reads `voice.push` lines from `r` into `voice` until the connection ends. Returns why.
pub fn read_pushes<R: BufRead>(r: &mut R, voice: &InVoice) -> String {
    loop {
        match ipc::read_line(r) {
            Err(e) => return format!("read failed: {e}"),
            Ok(Err(e)) => return format!("bad line: {e}"),
            Ok(Ok(ipc::Read1::Eof)) => return "closed".into(),
            Ok(Ok(ipc::Read1::Line(l))) => match ipc::decode_line(&l) {
                Ok(Msg::VoicePush {
                    reset,
                    open,
                    muted,
                    deafened,
                    remove,
                }) => {
                    let mut users = voice.lock();
                    if reset {
                        users.clear();
                    }
                    for (these, quiet) in [
                        (open, None),
                        (muted, Some(Quiet::Muted)),
                        (deafened, Some(Quiet::Deafened)),
                    ] {
                        users.extend(these.into_iter().map(|user| (user, quiet)));
                    }
                    for user in remove {
                        users.remove(&user);
                    }
                }
                Ok(_) => return "not a voice.push".into(),
                Err(e) => return format!("bad line: {e}"),
            },
        }
    }
}

/// Keeps a connection to the proxy open for the life of the process: asks with `sub`, lets `read`
/// take the pushes until the connection ends (it returns why), and connects again. `what` names
/// the feed in the log.
#[cfg(target_os = "macos")]
pub fn subscribe(
    what: &'static str,
    sub: Msg,
    read: impl Fn(&mut dyn BufRead) -> String + Send + 'static,
) {
    subscribe_while(what, sub, || true, read);
}

/// [`subscribe`] until `wanted` is false, asked before each connection.
#[cfg(target_os = "macos")]
pub fn subscribe_while(
    what: &'static str,
    sub: Msg,
    wanted: impl Fn() -> bool + Send + 'static,
    read: impl Fn(&mut dyn BufRead) -> String + Send + 'static,
) {
    use std::io::{BufReader, Write};
    use std::time::{Duration, Instant};
    const RECONNECT: Duration = Duration::from_secs(2);
    const RECONNECT_MAX: Duration = Duration::from_secs(30);
    let forever = move || {
        let mut pause = RECONNECT;
        let mut said = false;
        while wanted() {
            let began = Instant::now();
            let Ok(name) = crate::pipe::current_pipe_name() else {
                return;
            };
            if let Ok(mut f) = crate::pipe::connect_waiting(&name)
                && let Ok(line) = ipc::encode_line(&sub)
                && f.write_all(&line).and_then(|()| f.flush()).is_ok()
            {
                let why = read(&mut BufReader::new(f));
                if !said || began.elapsed() > RECONNECT_MAX {
                    crate::log::Logger::from_env()
                        .log(&format!("{what}: proxy subscription ended ({why})"));
                    said = true;
                }
                if began.elapsed() > RECONNECT_MAX {
                    pause = RECONNECT;
                }
            }
            std::thread::sleep(pause);
            pause = (pause * 2).min(RECONNECT_MAX);
        }
    };
    if let Err(e) = std::thread::Builder::new()
        .name(format!("phoecord {what}"))
        .spawn(forever)
    {
        crate::log::Logger::from_env()
            .log(&format!("{what}: proxy subscription not started ({e})"));
    }
}

/// The member list's rows are hooked: subscribes to the proxy. Called once, by the worker.
#[cfg(target_os = "macos")]
pub fn start() {
    subscribe("voice badges", Msg::VoiceSub, |mut r| {
        let why = read_pushes(&mut r, &IN_VOICE);
        // Nobody says any more who leaves.
        IN_VOICE.lock().clear();
        why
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
    fn the_proxys_pushes_say_who_gets_which_badge() {
        let voice = InVoice::default();
        voice.lock().insert(8, None);
        let users = [(1, None), (2, Some(ipc::WireQuiet::Muted)), (3, None)];
        let mut lines = ipc::voice_lines(true, &users, &[]);
        lines.extend(ipc::voice_lines(
            false,
            &[(1, Some(ipc::WireQuiet::Deafened))],
            &[3],
        ));
        lines.extend(ipc::voice_lines(false, &[], &[]));
        assert_eq!(read_pushes(&mut &wire(&lines)[..], &voice), "closed");
        assert_eq!(voice.badge_of(1), Some(Badge::of(Some(Quiet::Deafened))));
        assert_eq!(voice.badge_of(2), Some(Badge::of(Some(Quiet::Muted))));
        assert_eq!((voice.badge_of(3), voice.badge_of(8)), (None, None));
    }

    #[test]
    fn another_message_ends_the_subscription() {
        let voice = InVoice::default();
        let why = read_pushes(&mut &wire(&[Msg::VoiceSub])[..], &voice);
        assert_eq!(why, "not a voice.push");
    }
}

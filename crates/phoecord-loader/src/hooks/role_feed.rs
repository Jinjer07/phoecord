//! The roles' colours, for RoleColorEverywhere's role headers in the member list on macOS (#1657):
//! the plugins run in the proxy there and the loader sees no gateway event, so this keeps a
//! `roles.sub` connection to the proxy, which pushes the id and colour of every role that has one
//! (`roles.push`), and nothing else about it.

use crate::ipc::{self, Msg};
use std::collections::HashMap;
use std::io::BufRead;
#[cfg(target_os = "macos")]
use std::sync::LazyLock;
use std::sync::{Mutex, MutexGuard, PoisonError};

/// The colour of every role that has one, as `0xRRGGBB` by role id.
#[derive(Default)]
pub struct Colours(Mutex<HashMap<u64, u32>>);

impl Colours {
    fn lock(&self) -> MutexGuard<'_, HashMap<u64, u32>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The colour of `role`, if it has one.
    pub fn of(&self, role: u64) -> Option<u32> {
        self.lock().get(&role).copied()
    }

    /// How many are known, for a log line.
    pub fn known(&self) -> usize {
        self.lock().len()
    }
}

/// What the proxy said, for the member list's headers.
#[cfg(target_os = "macos")]
pub static COLOURS: LazyLock<Colours> = LazyLock::new(Colours::default);

/// Reads `roles.push` lines from `r` into `colours` until the connection ends. Returns why.
pub fn read_pushes<R: BufRead>(r: &mut R, colours: &Colours) -> String {
    loop {
        match ipc::read_line(r) {
            Err(e) => return format!("read failed: {e}"),
            Ok(Err(e)) => return format!("bad line: {e}"),
            Ok(Ok(ipc::Read1::Eof)) => return "closed".into(),
            Ok(Ok(ipc::Read1::Line(l))) => match ipc::decode_line(&l) {
                Ok(Msg::RolesPush {
                    reset,
                    colors,
                    remove,
                }) => {
                    let mut known = colours.lock();
                    if reset {
                        known.clear();
                    }
                    known.extend(colors);
                    for role in remove {
                        known.remove(&role);
                    }
                }
                Ok(_) => return "not a roles.push".into(),
                Err(e) => return format!("bad line: {e}"),
            },
        }
    }
}

/// The member list's headers are hooked: subscribes to the proxy. Called once, by the worker. A
/// lost connection keeps the colours: the next one replaces them whole.
#[cfg(target_os = "macos")]
pub fn start() {
    super::voice_feed::subscribe("role colours", Msg::RolesSub, |mut r| {
        read_pushes(&mut r, &COLOURS)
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
    fn the_proxys_pushes_say_each_roles_colour() {
        let colours = Colours::default();
        colours.lock().insert(8, 1);
        let mut lines = ipc::role_lines(true, &[(1, 0xff), (2, 0xff00), (3, 7)], &[]);
        lines.extend(ipc::role_lines(false, &[(1, 0xfe)], &[3]));
        lines.extend(ipc::role_lines(false, &[], &[]));
        assert_eq!(read_pushes(&mut &wire(&lines)[..], &colours), "closed");
        assert_eq!(
            [1, 2, 3, 8].map(|role| colours.of(role)),
            [Some(0xfe), Some(0xff00), None, None]
        );
        assert_eq!(colours.known(), 2);
    }

    #[test]
    fn another_message_ends_the_subscription() {
        let why = read_pushes(&mut &wire(&[Msg::RolesSub])[..], &Colours::default());
        assert_eq!(why, "not a roles.push");
    }
}

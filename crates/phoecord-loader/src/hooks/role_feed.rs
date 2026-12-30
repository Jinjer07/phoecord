//! The role colours RoleColorEverywhere draws with on macOS (#1657): the plugins run in the proxy
//! there and the loader sees no gateway event, so this keeps a connection to the proxy for each
//! hooked part, which pushes only what that part looks up: the colour of every role that has one
//! for the member list's role headers (`roles.sub`), and the colour of who is in voice for the
//! names in the channel list (`voice.colors.sub`). The role menus' entries get every role with its
//! server, colour and picture the same way (`role.menus.sub`).

use crate::ipc::{self, Msg};
use std::collections::HashMap;
use std::io::BufRead;
#[cfg(target_os = "macos")]
use std::sync::LazyLock;
use std::sync::{Mutex, MutexGuard, PoisonError};

/// The colours of one push, by the id of a role or a user.
#[derive(Default)]
pub struct Colours<V>(Mutex<HashMap<u64, V>>);

impl<V: Clone> Colours<V> {
    fn lock(&self) -> MutexGuard<'_, HashMap<u64, V>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The colour of `id`, if it has one.
    pub fn of(&self, id: u64) -> Option<V> {
        self.lock().get(&id).cloned()
    }

    /// How many are known, for a log line.
    pub fn known(&self) -> usize {
        self.lock().len()
    }
}

/// The `0xRRGGBB` of every role that has a colour, for the member list's headers.
#[cfg(target_os = "macos")]
pub static COLOURS: LazyLock<Colours<u32>> = LazyLock::new(Colours::default);

/// The server everyone in voice is on and their `0xRRGGBB` there, for the channel list's names.
#[cfg(target_os = "macos")]
pub static VOICES: LazyLock<Colours<(u64, u32)>> = LazyLock::new(Colours::default);

/// Every role with its server, its `0xRRGGBB` (0 for none) and its picture, for its menu.
#[cfg(target_os = "macos")]
pub static MENUS: LazyLock<Colours<ipc::MenuRole>> = LazyLock::new(Colours::default);

/// What a push line says: whether to forget all first, what to put and what to forget.
pub type Push<V> = (bool, Vec<(u64, V)>, Vec<u64>);

/// The push in a `roles.push`.
pub fn of_roles(msg: Msg) -> Option<Push<u32>> {
    match msg {
        Msg::RolesPush {
            reset,
            colors,
            remove,
        } => Some((reset, colors, remove)),
        _ => None,
    }
}

/// The push in a `role.menus.push`.
pub fn of_menus(msg: Msg) -> Option<Push<ipc::MenuRole>> {
    match msg {
        Msg::RoleMenusPush {
            reset,
            roles,
            remove,
        } => Some((reset, roles, remove)),
        _ => None,
    }
}

/// The push in a `voice.colors.push`.
pub fn of_voices(msg: Msg) -> Option<Push<(u64, u32)>> {
    match msg {
        Msg::VoiceColorsPush {
            reset,
            colors,
            remove,
        } => Some((reset, colors, remove)),
        _ => None,
    }
}

/// Reads the pushes `push` knows from `r` into `colours` until the connection ends. Returns why.
pub fn read_pushes<R: BufRead, V: Clone>(
    r: &mut R,
    colours: &Colours<V>,
    push: fn(Msg) -> Option<Push<V>>,
) -> String {
    loop {
        match ipc::read_line(r) {
            Err(e) => return format!("read failed: {e}"),
            Ok(Err(e)) => return format!("bad line: {e}"),
            Ok(Ok(ipc::Read1::Eof)) => return "closed".into(),
            Ok(Ok(ipc::Read1::Line(l))) => match ipc::decode_line(&l).map(push) {
                Ok(Some((reset, put, remove))) => {
                    let mut known = colours.lock();
                    if reset {
                        known.clear();
                    }
                    known.extend(put);
                    for id in remove {
                        known.remove(&id);
                    }
                }
                Ok(None) => return "not a push of colours".into(),
                Err(e) => return format!("bad line: {e}"),
            },
        }
    }
}

/// The member list's headers are hooked: subscribes to the roles' colours. Called once, by the
/// worker. A lost connection keeps the colours: the next one replaces them whole.
#[cfg(target_os = "macos")]
pub fn start() {
    super::voice_feed::subscribe("role colours", Msg::RolesSub, |mut r| {
        read_pushes(&mut r, &COLOURS, of_roles)
    });
}

/// [`start`] for the role menus and what they show of each role.
#[cfg(target_os = "macos")]
pub fn start_menus() {
    super::voice_feed::subscribe("role menus", Msg::RoleMenusSub, |mut r| {
        read_pushes(&mut r, &MENUS, of_menus)
    });
}

/// [`start`] for the channel list's voice names and the colours of who is in voice.
#[cfg(target_os = "macos")]
pub fn start_voices() {
    super::voice_feed::subscribe("voice colours", Msg::VoiceColorsSub, |mut r| {
        read_pushes(&mut r, &VOICES, of_voices)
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
        assert_eq!(
            read_pushes(&mut &wire(&lines)[..], &colours, of_roles),
            "closed"
        );
        assert_eq!(
            [1, 2, 3, 8].map(|role| colours.of(role)),
            [Some(0xfe), Some(0xff00), None, None]
        );
        assert_eq!(colours.known(), 2);
    }

    #[test]
    fn the_proxys_pushes_say_who_in_voice_has_which_colour_where() {
        let colours = Colours::default();
        let mut lines = ipc::voice_color_lines(true, &[(1, (9, 0xff)), (2, (9, 7))], &[]);
        lines.extend(ipc::voice_color_lines(false, &[(1, (8, 0xfe))], &[2]));
        let why = read_pushes(&mut &wire(&lines)[..], &colours, of_voices);
        assert_eq!(why, "closed");
        assert_eq!([1, 2].map(|user| colours.of(user)), [Some((8, 0xfe)), None]);
    }

    #[test]
    fn the_proxys_pushes_say_what_a_roles_menu_shows() {
        let menus = Colours::default();
        let picture = Some("ab".to_owned());
        let mut lines =
            ipc::role_menu_lines(true, &[(1, (9, 0xff, picture)), (2, (9, 0, None))], &[]);
        lines.extend(ipc::role_menu_lines(false, &[(1, (9, 7, None))], &[2]));
        let why = read_pushes(&mut &wire(&lines)[..], &menus, of_menus);
        assert_eq!(why, "closed");
        assert_eq!(
            [1, 2].map(|role| menus.of(role)),
            [Some((9, 7, None)), None]
        );
    }

    #[test]
    fn another_message_ends_the_subscription() {
        let roles = wire(&ipc::role_lines(true, &[(1, 1)], &[]));
        let why = read_pushes(&mut &roles[..], &Colours::default(), of_voices);
        assert_eq!(why, "not a push of colours");
        let sub = wire(&[Msg::RolesSub]);
        let why = read_pushes(&mut &sub[..], &Colours::default(), of_roles);
        assert_eq!(why, "not a push of colours");
    }
}

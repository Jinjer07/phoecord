//! NoServerEmojis' `currentServer` on macOS (#1657): the plugin runs in the proxy there, so which
//! emoji the open server has is not in this process. The client's server list says which server is
//! open ([`crate::hooks::open_server`]); its emoji are asked of the proxy (`server.emojis.get`).
//! Until both are known every emoji stays, as before the client drew a channel on Windows.

use crate::hooks::ask;
use crate::hooks::no_server_emojis::Keep;
use crate::ipc::Msg;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long the first list of a server's channel waits for the proxy, as a menu's first frame does.
const WAIT: Duration = Duration::from_millis(40);
/// How old a server's list gets before it is asked again: an emoji may have been added.
const STALE: Duration = Duration::from_secs(10);
/// How soon a server the proxy does not know is asked about again.
const RETRY: Duration = Duration::from_secs(2);

/// What `currentServer` keeps: the emoji of the server `open` names (`Some(None)`: none is open,
/// as in a direct message, which has no emoji of its own; `None`: not known). `request` asks the
/// proxy on a thread of its own; `None` when it could not be reached.
pub fn keep(
    open: impl Fn() -> Option<Option<u64>> + Send + Sync + 'static,
    request: impl Fn(&Msg) -> Option<Msg> + Send + 'static,
) -> std::io::Result<Keep> {
    let fetch = move |guild| match request(&Msg::ServerEmojisGet { id: 1, guild })? {
        Msg::ServerEmojisValue { emojis, .. } => {
            Some(emojis.map(|all| Arc::new(all.into_iter().collect::<HashSet<u64>>())))
        }
        _ => None,
    };
    let asked = ask::spawn("phoecord-server-emojis", STALE, RETRY, fetch)?;
    Ok(Box::new(move |emoji| match open() {
        None => true,
        Some(None) => false,
        Some(Some(guild)) => asked
            .get_waiting(guild, Instant::now(), WAIT)
            .is_none_or(|own| own.contains(&emoji)),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Server 1 has emoji 11, and the proxy knows no other.
    fn proxy(ask: &Msg) -> Option<Msg> {
        let Msg::ServerEmojisGet { id, guild } = ask else {
            panic!("{ask:?}")
        };
        let emojis = (*guild == 1).then(|| vec![11]);
        Some(Msg::ServerEmojisValue { id: *id, emojis })
    }

    /// Asks until the answer is `want`: the first question may outlast [`WAIT`] on a busy machine.
    fn becomes(keep: &Keep, emoji: u64, want: bool) -> bool {
        let start = Instant::now();
        while keep(emoji) != want {
            if start.elapsed() > Duration::from_secs(5) {
                return false;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        true
    }

    #[test]
    fn the_open_servers_emoji_stay_and_the_others_go() {
        let open = Arc::new(Mutex::new(Some(Some(1))));
        let seen = open.clone();
        let keep = keep(move || *seen.lock().unwrap(), proxy).unwrap();
        assert!(becomes(&keep, 21, false));
        assert!(keep(11));
        // A direct message keeps none.
        *open.lock().unwrap() = Some(None);
        assert!(!keep(11));
        // A server the proxy does not know, and no known server: nothing is hidden.
        *open.lock().unwrap() = Some(Some(2));
        assert!(keep(11) && keep(21));
        *open.lock().unwrap() = None;
        assert!(keep(21));
    }

    #[test]
    fn a_silent_proxy_hides_nothing() {
        let keep = keep(|| Some(Some(1)), |_| None).unwrap();
        assert!(keep(21));
        assert!(keep(21));
    }
}

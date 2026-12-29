//! TypingTweaks' and NoTypingAnimation's typing line on macOS (#1657): the plugins run in the
//! proxy there and the loader sees no gateway event, so the names, role colours, pictures and
//! settings are not in this process. The client's own view says who types
//! ([`crate::hooks::typing::typers`]); the line for them is asked of the proxy (`typing.get`),
//! which builds it with the plugin's own code. Until the answer lands the client's line stays.

use crate::hooks::ask;
use crate::ipc::{Msg, WireTyping};
use phoecord_plugins::typing_tweaks::Part;
use std::time::{Duration, Instant};

/// Who a line is for: the server (`None` in a DM) and the typers in the client's order.
type Key = (Option<u64>, Vec<u64>);

/// What the typing hook asks for a line: the server and the typers.
pub type Line = Box<dyn Fn(Option<u64>, &[u64]) -> Option<Vec<Part>> + Send + Sync>;

/// How old a line gets before it is asked again: a nick, a colour or a setting may have changed.
const STALE: Duration = Duration::from_secs(10);
/// How soon a line the proxy could not build is asked again.
const RETRY: Duration = Duration::from_secs(2);

fn part_of(wire: WireTyping) -> Part {
    match wire {
        WireTyping::Person {
            name,
            color,
            avatar,
        } => Part::Person {
            name,
            color,
            avatar,
        },
        WireTyping::Text(text) => Part::Text(text),
    }
}

/// The line for the typing hook, asked through `request` on a thread of its own (`None`: the proxy
/// could not be reached); `redraw` is called when an answer changed what is known. `plain`:
/// NoTypingAnimation's line, not TypingTweaks'.
pub fn line(
    plain: bool,
    request: impl Fn(&Msg) -> Option<Msg> + Send + 'static,
    redraw: impl Fn() + Send + 'static,
) -> std::io::Result<Line> {
    let fetch = move |(guild, users): Key| {
        let ask = Msg::TypingGet {
            id: 1,
            guild,
            users,
            plain,
        };
        match request(&ask)? {
            Msg::TypingValue { parts, .. } => {
                Some(parts.map(|parts| parts.into_iter().map(part_of).collect::<Vec<_>>()))
            }
            _ => None,
        }
    };
    let kept = move |_, last: Option<Vec<Part>>, answer: Option<Vec<Part>>| {
        if last != answer {
            redraw();
        }
    };
    let asked = ask::spawn_telling("phoecord-typing-line", STALE, RETRY, fetch, kept)?;
    Ok(Box::new(move |guild, users| {
        asked.get((guild, users.to_vec()), Instant::now())
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    const ANN: u64 = 168_290_535_847_493_632;
    const BOB: u64 = 336_081_411_050_045_440;
    const G: u64 = 1_324_239_354_154_975_252;

    /// A proxy that knows Annie only.
    fn proxy(ask: &Msg) -> Option<Msg> {
        let Msg::TypingGet {
            id,
            guild,
            users,
            plain,
        } = ask
        else {
            panic!("{ask:?}")
        };
        let parts = (users == &[ANN]).then(|| {
            vec![
                WireTyping::Person {
                    name: "Annie".into(),
                    color: guild.filter(|_| !plain).map(|_| 0xFF0000),
                    avatar: None,
                },
                WireTyping::Text(" is typing…".into()),
            ]
        });
        Some(Msg::TypingValue { id: *id, parts })
    }

    fn annie(color: Option<u32>) -> Option<Vec<Part>> {
        Some(vec![
            Part::Person {
                name: "Annie".into(),
                color,
                avatar: None,
            },
            Part::Text(" is typing…".into()),
        ])
    }

    #[test]
    fn the_line_comes_from_the_proxy_and_asks_for_a_redraw() {
        let limit = Duration::from_secs(5);
        let (tell, told) = channel();
        let line = line(false, proxy, move || tell.send(()).unwrap()).unwrap();
        assert_eq!(line(Some(G), &[ANN]), None, "not answered yet");
        told.recv_timeout(limit).unwrap();
        assert_eq!(line(Some(G), &[ANN]), annie(Some(0xFF0000)));
        // Another server is another line.
        assert_eq!(line(None, &[ANN]), None);
        told.recv_timeout(limit).unwrap();
        assert_eq!(line(None, &[ANN]), annie(None));
        assert_eq!(line(Some(G), &[ANN]), annie(Some(0xFF0000)));
    }

    #[test]
    fn a_typer_the_proxy_does_not_know_and_a_silent_proxy_leave_the_clients_line() {
        let (asked_tx, asked) = channel();
        let limit = Duration::from_secs(5);
        let unknown = line(
            true,
            move |ask| {
                asked_tx.send(ask.clone()).unwrap();
                proxy(ask)
            },
            || panic!("nothing to draw again"),
        )
        .unwrap();
        assert_eq!(unknown(Some(G), &[ANN, BOB]), None);
        let want = Msg::TypingGet {
            id: 1,
            guild: Some(G),
            users: vec![ANN, BOB],
            plain: true,
        };
        assert_eq!(asked.recv_timeout(limit).unwrap(), want);
        assert_eq!(unknown(Some(G), &[ANN, BOB]), None);
        let (gone_tx, gone) = channel();
        let silent = line(
            false,
            move |_| {
                gone_tx.send(()).unwrap();
                None
            },
            || panic!("nothing to draw again"),
        )
        .unwrap();
        assert_eq!(silent(Some(G), &[ANN]), None);
        gone.recv_timeout(limit).unwrap();
        assert_eq!(silent(Some(G), &[ANN]), None);
    }
}

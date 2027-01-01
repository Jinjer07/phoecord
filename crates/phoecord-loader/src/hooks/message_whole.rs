//! A message PhoeCord sends the client whole, in place of the one it holds (HideMedia's stickers).
//!
//! Third-party code (EUPL-1.2): see LICENSES/.
//!
//! DISCORD-BUG: Phoenix takes the `Message` of a `MESSAGE_UPDATE` only when the update carries an
//! edit time; of a message never edited it takes a few fields instead, and stickers are not among
//! them, so HideMedia could not hide or show the stickers of a message already drawn. Remove when
//! a local update without `edited_timestamp` that changes `sticker_items` changes the drawn
//! sticker (docs/DISCORD-BUGS.md).
//!
//! The hook sits on Discord's parse of a `MESSAGE_UPDATE` (`fn(out, &GatewayEvent) -> out`, the
//! `message update parse` locator, the first call the event's handler hands its event to). Only an
//! update PhoeCord itself sends with [`MARK`] in its data is touched: the key is taken off, and a
//! message never edited is parsed with a made-up edit time ([`MADE_UP`]), so the parse gives the
//! whole `Message`. Before anything else sees it, that time is taken off the `Message` again
//! (where the serializer's offsets say it is, next to the message's id and channel), so the
//! message is not drawn as edited. A message that was edited is parsed as it is, without the key.
//!
//! When the parse gives no `Message` with the made-up time (a build this does not fit), the update
//! is parsed again as it came and the hook stops marking: [`works`] turns false, HideMedia then
//! sends plain updates again, which change everything but the stickers. The text the parse read
//! is kept for good (a few KB per click), as the `Message` may borrow from it.
//!
//! Windows x64 and macOS arm64, whose parse takes its two arguments the same way (out there until a
//! live test, `skip::not_run_on_mac`); Linux has no hook yet. On macOS HideMedia runs in the proxy,
//! which hears of the hook for as long as it works ([`activate`]).

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

#[cfg(windows)]
use crate::hooks::abi::Memory;
use crate::hooks::guard::LogFn;
use phoecord_sigs::locate::message::MessageFields;

/// The key of the data PhoeCord's own updates carry when the client should take them whole.
pub const MARK: &str = phoecord_plugins::hide_media::WHOLE_MARK;
/// The edit time a message never edited is parsed with.
const MADE_UP: &str = "2001-02-03T04:05:06.070809+00:00";
/// [`MADE_UP`] in a `Message`: microseconds since 1970 with the sign bit flipped, which leaves
/// zero for none.
const HELD: u64 = 981_173_106_070_809 + (1 << 63);
/// How far into what the parse gives the `Message` may start (0x1b0 on the builds seen).
const REACH: usize = 0x400;
/// How much of the handler's event is copied for a parse of other text: its name and data and the
/// words after them, with room to spare.
const EVENT: usize = 0x80;

type Parse = unsafe extern "C" fn(*mut u8, *const u8) -> *mut u8;

struct State {
    original: Parse,
    fields: MessageFields,
    log: LogFn,
}

static STATE: OnceLock<State> = OnceLock::new();
/// Cleared when the parse gave no whole message for a marked update.
static WORKS: AtomicBool = AtomicBool::new(false);
static LOGGED: AtomicU32 = AtomicU32::new(0);

/// Whether marked updates are taken whole on this client.
pub fn works() -> bool {
    WORKS.load(Ordering::Acquire)
}

fn say(line: &str) {
    if LOGGED.fetch_add(1, Ordering::Relaxed) < 8
        && let Some(st) = STATE.get()
    {
        (st.log)(line);
    }
}

/// What a marked update's data becomes: the text to parse without [`MARK`], with [`MADE_UP`] for
/// the edit time of a message never edited (`dated`), and the message's and channel's ids.
#[derive(Debug, PartialEq, Eq)]
pub struct Marked {
    pub text: String,
    pub dated: bool,
    pub id: u64,
    pub channel: u64,
}

/// Reads a marked update's data; `None` when it carries no [`MARK`] or is no message.
pub fn marked(data: &[u8]) -> Option<Marked> {
    memchr::memmem::find(data, MARK.as_bytes())?;
    let mut map: serde_json::Map<String, serde_json::Value> = serde_json::from_slice(data).ok()?;
    map.remove(MARK)?;
    let id_of = |key: &str| map.get(key)?.as_str()?.parse::<u64>().ok();
    let (id, channel) = (id_of("id")?, id_of("channel_id")?);
    let never = map
        .get("edited_timestamp")
        .is_none_or(serde_json::Value::is_null);
    if never {
        map.insert(
            "edited_timestamp".into(),
            serde_json::Value::String(MADE_UP.into()),
        );
    }
    Some(Marked {
        text: serde_json::to_string(&map).ok()?,
        dated: never,
        id,
        channel,
    })
}

/// Where in `out` (what the parse gave) the made-up edit time of the `Message` with `id` in
/// `channel` is: the first start within [`REACH`] whose fields hold all three.
pub fn held_at(out: &[u8], fields: &MessageFields, id: u64, channel: u64) -> Option<usize> {
    let word = |at: usize| Some(u64::from_ne_bytes(out.get(at..at + 8)?.try_into().ok()?));
    (0..=REACH).step_by(8).find_map(|start| {
        let found = word(start + fields.id)? == id
            && word(start + fields.channel_id)? == channel
            && word(start + fields.edited)? == HELD;
        found.then_some(start + fields.edited)
    })
}

/// A copy of the handler's `event` whose data is `text` (which must outlive the parse).
fn event_with(event: *const u8, text: &str) -> Option<[u8; EVENT]> {
    let mut copy = [0u8; EVENT];
    if !crate::hooks::ProcessMemory.read(event as usize, &mut copy) {
        // The event may sit at the end of what is mapped: its name and data and four words.
        let mut short = [0u8; 0x40];
        if !crate::hooks::ProcessMemory.read(event as usize, &mut short) {
            return None;
        }
        copy[..0x40].copy_from_slice(&short);
    }
    copy[0x10..0x18].copy_from_slice(&(text.as_ptr() as usize).to_ne_bytes());
    copy[0x18..0x20].copy_from_slice(&text.len().to_ne_bytes());
    Some(copy)
}

unsafe extern "C" fn parse_detour(out: *mut u8, event: *const u8) -> *mut u8 {
    let st = STATE.get().expect("set before the hook was installed");
    // SAFETY: the parse's own arguments.
    let run = |event: *const u8| unsafe { (st.original)(out, event) };
    if event.is_null() || out.is_null() {
        return run(event);
    }
    // The handler's event opens with its name and data, borrowed text live for the call. Both are
    // read through the checked reader: a caller of the parse that passes something else costs
    // a failed read, never a fault.
    let memory = crate::hooks::ProcessMemory;
    let (Some(ptr), Some(len)) = (
        memory.word(event as usize + 0x10),
        memory.word(event as usize + 0x18),
    ) else {
        return run(event);
    };
    if ptr == 0 || len == 0 || len > 1 << 20 {
        return run(event);
    }
    let mut data = vec![0u8; len];
    if !memory.read(ptr, &mut data) {
        return run(event);
    }
    let data = data.as_slice();
    let Some(marked) = std::panic::catch_unwind(|| marked(data)).ok().flatten() else {
        return run(event);
    };
    // The text stays for good: the `Message` may borrow from it.
    let text: &'static str = Box::leak(marked.text.into_boxed_str());
    let Some(copy) = event_with(event, text) else {
        say("message whole: the event could not be copied; parsed as it came");
        return run(event);
    };
    let parsed = run(copy.as_ptr());
    if !marked.dated {
        return parsed;
    }
    let f = st.fields;
    let end = f.id.max(f.channel_id).max(f.edited) + 8;
    let mut held = vec![0u8; REACH + end];
    let found = crate::hooks::ProcessMemory
        .read(out as usize, &mut held)
        .then(|| held_at(&held, &f, marked.id, marked.channel))
        .flatten();
    let Some(at) = found else {
        WORKS.store(false, Ordering::Release);
        say(
            "message whole: the parse gave no whole message with the made-up edit time; \
             stickers of drawn messages stay as they are from now on",
        );
        // What the first parse gave leaks, once: no update is marked any more.
        let plain = Box::leak(
            serde_json::from_slice::<serde_json::Map<String, serde_json::Value>>(data)
                .ok()
                .and_then(|mut m| {
                    m.remove(MARK);
                    serde_json::to_string(&m).ok()
                })
                .unwrap_or_default()
                .into_boxed_str(),
        );
        return match event_with(event, plain) {
            Some(copy) if !plain.is_empty() => run(copy.as_ptr()),
            _ => run(event),
        };
    };
    // SAFETY: `held_at` found the `Message` the parse just wrote there, which its caller alone
    // holds; the word is its edit time.
    unsafe { out.add(at).cast::<u64>().write_unaligned(0) };
    parsed
}

/// Puts the detour on the parse at `func` (an address in this process) with the `Message`'s
/// `fields`. On an error the set is left as it was.
///
/// # Safety
/// `func` is the entry of Discord's `MESSAGE_UPDATE` parse, `fn(out, &GatewayEvent) -> out`, and
/// `fields` the offsets the serializer passes.
pub unsafe fn prepare(
    set: &mut crate::hook::HookSet,
    func: usize,
    fields: MessageFields,
    log: LogFn,
) -> Result<(), crate::hook::HookError> {
    // SAFETY: the caller's contract; the detour has the parse's signature and passes on its
    // arguments.
    let hook = unsafe { set.add(func as *const (), parse_detour as Parse as *const ()) }?;
    // SAFETY: the trampoline has the parse's signature.
    let original = unsafe { std::mem::transmute::<*const (), Parse>(hook.original()) };
    let _ = STATE.set(State {
        original,
        fields,
        log,
    });
    Ok(())
}

/// Tells HideMedia that marked updates are taken whole, once the detour is installed.
pub fn activate() {
    if STATE.get().is_some() {
        WORKS.store(true, Ordering::Release);
        #[cfg(windows)]
        phoecord_plugins::hide_media::set_whole_updates(works);
        #[cfg(target_os = "macos")]
        super::voice_feed::subscribe_while(
            "message whole",
            crate::ipc::Msg::MediaWholeSub,
            works,
            |mut r| read_pushes(&mut r, works),
        );
    }
}

/// Reads the proxy's keep-alives from `r` until the connection ends or the hook no longer `works`,
/// which the closed connection tells the proxy. Returns why.
#[cfg(any(target_os = "macos", test))]
fn read_pushes<R: std::io::BufRead>(r: &mut R, works: impl Fn() -> bool) -> String {
    use crate::ipc::{self, Msg, Read1};
    loop {
        match ipc::read_line(r) {
            Err(e) => return format!("read failed: {e}"),
            Ok(Err(e)) => return format!("bad line: {e}"),
            Ok(Ok(Read1::Eof)) => return "closed".into(),
            Ok(Ok(Read1::Line(line))) => match ipc::decode_line(&line) {
                Ok(Msg::MediaWholePush) if works() => {}
                Ok(Msg::MediaWholePush) => return "the client's parse does not fit".into(),
                Ok(_) => return "not a media.whole.push".into(),
                Err(e) => return format!("bad line: {e}"),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: MessageFields = MessageFields {
        id: 0x1E8,
        channel_id: 0x1F0,
        edited: 0x208,
    };

    #[test]
    fn only_a_marked_message_never_edited_is_dated() {
        let data = |edited: &str| {
            format!(r#"{{"id":"900","channel_id":"500",{edited}"sticker_items":[],"{MARK}":true}}"#)
        };
        for never in ["", r#""edited_timestamp":null,"#] {
            let m = marked(data(never).as_bytes()).unwrap();
            assert!(m.dated && m.id == 900 && m.channel == 500);
            assert!(!m.text.contains(MARK));
            assert!(
                m.text
                    .contains(r#""edited_timestamp":"2001-02-03T04:05:06.070809+00:00""#)
            );
        }
        let edited =
            marked(data(r#""edited_timestamp":"2026-12-24T01:00:00+00:00","#).as_bytes()).unwrap();
        assert!(!edited.dated);
        assert!(edited.text.contains("2026-12-24"));
        assert_eq!(marked(br#"{"id":"900","channel_id":"500"}"#), None);
        assert_eq!(marked(format!(r#"{{"{MARK}":true}}"#).as_bytes()), None);
    }

    #[test]
    fn finds_the_whole_message_past_the_fields_of_the_update() {
        let mut out = vec![0_u8; 0x700];
        let mut put = |at: usize, word: u64| out[at..at + 8].copy_from_slice(&word.to_ne_bytes());
        // The update names the message, its channel and its edit time too.
        for (at, word) in [(0x170, 900), (0x178, 500), (0x180, HELD)] {
            put(at, word);
        }
        for (at, word) in [(AT.id, 900), (AT.channel_id, 500), (AT.edited, HELD)] {
            put(0x1B0 + at, word);
        }
        assert_eq!(held_at(&out, &AT, 900, 500), Some(0x1B0 + AT.edited));
        assert_eq!(held_at(&out, &AT, 901, 500), None);
        assert_eq!(held_at(&out, &AT, 900, 501), None);
        out[0x1B0 + AT.edited] ^= 1;
        assert_eq!(held_at(&out, &AT, 900, 500), None);
    }

    #[test]
    fn the_proxy_is_told_until_the_hook_no_longer_works() {
        use crate::ipc::{Msg, encode_line};
        let pushes = [Msg::MediaWholePush, Msg::MediaWholePush]
            .iter()
            .flat_map(|m| encode_line(m).unwrap())
            .collect::<Vec<u8>>();
        assert_eq!(read_pushes(&mut pushes.as_slice(), || true), "closed");
        let asked = std::cell::Cell::new(0);
        let once = || asked.replace(asked.get() + 1) == 0;
        let why = read_pushes(&mut pushes.as_slice(), once);
        assert_eq!(why, "the client's parse does not fit");
        let other = encode_line(&Msg::FriendsSub).unwrap();
        let why = read_pushes(&mut other.as_slice(), || true);
        assert_eq!(why, "not a media.whole.push");
    }
}

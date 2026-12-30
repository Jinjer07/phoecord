//! StreamerModeOnStream's switch (P.73): `Host::set_streamer_mode` on Phoenix.
//!
//! The client switches streamer mode with one function of its own, `set_streamer_mode(enabled:
//! bool, automatic: bool, cx: &mut App)` (`phoecord_sigs::locate::streamer_mode`): its settings
//! toggle, its keybind and its OBS check all call it. It writes the preference, shows or hides the
//! notice, redraws the windows and sends its analytics event, as a click on the toggle would.
//!
//! A plugin asks on its own thread, where there is no `&mut App`. [`SharedSink`] only keeps the
//! wish ([`WANTED`]); [`RootHook`], after each render of the root view, puts [`apply`] on the
//! window's next-frame list ([`frames::run_after_draw`]), and the client calls it once the frame
//! is drawn, on its UI thread, with its app. The last wish wins. Starting or ending a stream
//! redraws the client, so the switch follows within a frame or two.
//!
//! `automatic` is `false`, as for the user's own toggle: the client then forgets that its OBS
//! check turned streamer mode on, and that check does not turn it off behind the plugin.
//!
//! On macOS the plugins run in the proxy only, so the wishes come over the socket ([`feed`],
//! `streamer.push`); the part stays out until a live test (`skip::not_run_on_mac`).
//!
//! **Not run on Phoenix** (2.5.1).

use crate::found::View;
use crate::hooks::frames;
use crate::hooks::view_wrap::{RenderCall, ViewHook, ViewHooks};
use phoecord_transport::streamer_mode::StreamerModeSink;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

/// The client's `set_streamer_mode(enabled, automatic, cx)`.
pub type SetFn = unsafe extern "C-unwind" fn(bool, bool, usize);

/// No wish waiting.
const NONE: u8 = 0;
/// Streamer mode off.
const OFF: u8 = 1;
/// Streamer mode on.
const ON: u8 = 2;

/// The client's setter, once [`install`] put the hook in.
static SETTER: OnceLock<SetFn> = OnceLock::new();
/// The wish waiting for the next frame: [`NONE`], [`OFF`] or [`ON`].
static WANTED: AtomicU8 = AtomicU8::new(NONE);

/// Keeps `on` for the next frame, or says why it cannot be switched.
fn want(on: bool) -> Result<(), String> {
    if SETTER.get().is_none() {
        return Err(
            "streamer mode: the client's switch is not located on this build (or its hook is \
             not in)"
                .into(),
        );
    }
    WANTED.store(if on { ON } else { OFF }, Ordering::Release);
    Ok(())
}

/// The wish to apply now, taken: `Some(on)`, or `None` when none waits.
fn take() -> Option<bool> {
    match WANTED.swap(NONE, Ordering::AcqRel) {
        ON => Some(true),
        OFF => Some(false),
        _ => None,
    }
}

/// [`StreamerModeSink`] of the loader's engines: keeps the wish for the next frame.
pub struct SharedSink;

impl StreamerModeSink for SharedSink {
    fn set(&self, _plugin: &str, on: bool) -> Result<(), String> {
        want(on)
    }
}

/// Takes the wishes of the plugin in the proxy for the life of the process: on macOS no plugin runs
/// in the client. Called once, when the switch is in.
#[cfg(target_os = "macos")]
pub fn feed() {
    let sub = crate::ipc::Msg::StreamerSub {
        pid: Some(std::process::id()),
    };
    super::voice_feed::subscribe("streamer mode", sub, |mut r| {
        read_pushes(&mut r, &|on| {
            // Refused only while the switch is not in, and this starts after it.
            let _ = want(on);
        })
    });
}

/// Gives each `streamer.push` line from `r` to `wish` until the connection ends. Returns why.
#[cfg(any(target_os = "macos", test))]
fn read_pushes<R: std::io::BufRead>(r: &mut R, wish: &dyn Fn(bool)) -> String {
    use crate::ipc::{self, Msg, Read1};
    loop {
        match ipc::read_line(r) {
            Err(e) => return format!("read failed: {e}"),
            Ok(Err(e)) => return format!("bad line: {e}"),
            Ok(Ok(Read1::Eof)) => return "closed".into(),
            Ok(Ok(Read1::Line(line))) => match ipc::decode_line(&line) {
                Ok(Msg::StreamerPush { on }) => on.into_iter().for_each(wish),
                Ok(_) => return "not a streamer.push".into(),
                Err(e) => return format!("bad line: {e}"),
            },
        }
    }
}

/// The next-frame callback: switches streamer mode as the last wish says.
fn apply(app: usize) {
    let (Some(on), Some(&setter)) = (take(), SETTER.get()) else {
        return;
    };
    // SAFETY: the client's own setter, called by its frame callback on its UI thread, after the
    // draw, with its own `&mut App`.
    unsafe { setter(on, false, app) };
}

/// After each render of the root view: a waiting wish goes on the window's next-frame list.
struct RootHook;

impl ViewHook for RootHook {
    fn after(&self, call: &RenderCall) {
        if WANTED.load(Ordering::Acquire) == NONE {
            return;
        }
        // SAFETY: a render of the client's own window is running on its UI thread.
        unsafe { frames::run_after_draw(call.window, apply) };
    }
}

/// Puts the switch in: `setter` is the client's `set_streamer_mode`, and the root view's render
/// carries a waiting wish to the next frame.
///
/// # Safety
/// `setter` is the address of the client's own `set_streamer_mode` in this process.
pub unsafe fn install(hooks: &mut ViewHooks, setter: usize) {
    // SAFETY: the caller's contract; a function pointer is one address.
    let setter = unsafe { std::mem::transmute::<usize, SetFn>(setter) };
    let _ = SETTER.set(setter);
    hooks.add(View::App, RootHook);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wish_waits_until_taken_and_the_last_one_wins() {
        // Before `install`, nothing is kept.
        if SETTER.get().is_none() {
            assert!(want(true).is_err());
            assert_eq!(take(), None);
            unsafe extern "C-unwind" fn fake(_: bool, _: bool, _: usize) {}
            let _ = SETTER.set(fake);
        }
        want(true).unwrap();
        want(false).unwrap();
        assert_eq!(take(), Some(false));
        assert_eq!(take(), None);
        want(true).unwrap();
        assert_eq!(take(), Some(true));
    }

    #[test]
    fn the_proxys_wishes_are_read_until_the_connection_ends() {
        use crate::ipc::{self, Msg};
        let wire = |msgs: &[Msg]| {
            let lines = msgs.iter().map(|m| ipc::encode_line(m).unwrap());
            std::io::Cursor::new(lines.collect::<Vec<_>>().concat())
        };
        let push = |on| Msg::StreamerPush { on };
        let got = std::cell::RefCell::new(Vec::new());
        let read = |msgs: &[Msg]| read_pushes(&mut wire(msgs), &|on| got.borrow_mut().push(on));
        assert_eq!(
            read(&[push(Some(true)), push(None), push(Some(false))]),
            "closed"
        );
        assert_eq!(
            *got.borrow(),
            [true, false],
            "a keep-alive asks for nothing"
        );
        let sub = Msg::StreamerSub { pid: Some(7) };
        assert_eq!(read(&[sub, push(Some(true))]), "not a streamer.push");
        assert_eq!(got.borrow().len(), 2);
    }
}

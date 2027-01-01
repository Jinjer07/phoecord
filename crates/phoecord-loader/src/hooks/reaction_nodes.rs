//! WhoReacted inside Phoenix's own reaction button. The component lives longer
//! than the message-row draw, so refresh the button entity, not the whole row.
//! The view supplies the message and key; its nested contents builder supplies
//! the live horizontal node, after the emoji and count but before any listeners.

use super::{
    ProcessMemory,
    frames::{self, Frames},
    guard::{Breaker, LogFn},
    node_image::Images,
    reactions::{REFRESH, Remote},
};
#[cfg(windows)]
use super::{abi::Memory, reactions::HISTORY};
use crate::{hook::HookSet, log::Logger, ui::context_menu::plausible_snowflake};
use phoecord_plugins::{
    state::Bounded,
    who_reacted::{MAX_NAME, PLUGIN_ID, Shown, avatar_url},
};
use phoecord_sigs::locate::reaction_nodes::{DRAW, Layout};
use phoecord_transport::config::{Config, Paths};
#[cfg(any(windows, target_os = "macos"))]
use std::sync::atomic::{AtomicBool, Ordering};
use std::{
    cell::Cell,
    sync::{Arc, Mutex, OnceLock},
    time::Instant,
};

/// Vencord's: a 24 px user summary, scaled by 0.9.
const SIDE: f32 = 21.6;
/// Between the count and the first picture, with the button's own spacing about Vencord's 0.5em.
const GAP: f32 = 6.;
type Render = unsafe extern "C-unwind" fn(usize, usize, usize, usize) -> usize;
/// On arm64 the row may take the avatar's size in `s0` besides ([`Layout::Split`]): it goes on as it
/// came.
#[cfg(target_os = "macos")]
type Contents = unsafe extern "C-unwind" fn(usize, usize, f32) -> usize;
#[cfg(not(target_os = "macos"))]
type Contents = unsafe extern "C-unwind" fn(usize, usize) -> usize;
type Make = unsafe extern "C-unwind" fn(usize, usize, usize) -> usize;

struct State {
    render: Render,
    contents: Contents,
    /// The button's own function, where the client has one ([`Layout::Split`]).
    make: Option<Make>,
    vtable: usize,
    layout: Layout,
    images: Images,
    frames: Frames,
    scheduled: Mutex<Bounded<u64, Instant>>,
    remote: Arc<Remote>,
    /// When a button of a message this process knows no reactions of was first drawn.
    #[cfg(windows)]
    unknown: Mutex<Bounded<u64, Instant>>,
    log: LogFn,
}

static STATE: OnceLock<State> = OnceLock::new();
static BREAKER: Breaker = Breaker::new(PLUGIN_ID);

/// Whether the buttons are hooked: the line under the message is not drawn then.
#[cfg(any(windows, target_os = "macos"))]
static INSTALLED: AtomicBool = AtomicBool::new(false);

#[cfg(any(windows, target_os = "macos"))]
pub fn installed() -> bool {
    INSTALLED.load(Ordering::Relaxed)
}

/// Said once the hooks of [`prepare`] are in.
#[cfg(any(windows, target_os = "macos"))]
pub fn now_installed() {
    INSTALLED.store(true, Ordering::Relaxed);
}

struct Button {
    capture: usize,
    /// The next contents drawn are this button's.
    ready: bool,
    avatars: Vec<String>,
}

// Only the matching nested call can consume this, at most once. Restore an
// enclosing button even if a render unwinds or another view is rendered inside.
thread_local! { static BUTTON: Cell<Option<Button>> = const { Cell::new(None) }; }
struct Scope(Option<Button>);
impl Drop for Scope {
    fn drop(&mut self) {
        BUTTON.set(self.0.take());
    }
}

/// The key is the native element name, not the position of the reaction in the
/// message. No partial matches, super reactions or guesses based on the count.
fn emoji_key(key: &str, message: u64) -> Option<&str> {
    let key = key.strip_prefix("reaction-")?.strip_suffix("-n")?;
    let (id, emoji) = key.split_once('-')?;
    (id.parse::<u64>().ok()? == message && !emoji.is_empty()).then_some(emoji)
}

fn group<'a>(emoji: &str, shown: &'a [Shown]) -> Option<&'a Shown> {
    let mut matches = shown.iter().filter(|g| match g.emoji.id {
        None => g.emoji.name == emoji,
        Some(id) => emoji.parse::<u64>() == Ok(id),
    });
    let first = matches.next()?;
    matches.next().is_none().then_some(first)
}

fn key(capture: usize, layout: Layout) -> Option<String> {
    let mut text = [0u8; 24];
    if !ProcessMemory.read(capture.checked_add(layout.key())?, &mut text) {
        return None;
    }
    // SAFETY: decode only the local copy. Read any referenced bytes through the
    // process reader, including Arc strings where the first two words are counts.
    let (_, ptr, len) = unsafe { super::element_rules::path::shared_text(text.as_ptr()) }?;
    if len == 0 || len > MAX_NAME + 64 {
        return None;
    }
    let mut bytes = vec![0; len];
    ProcessMemory
        .read(ptr, &mut bytes)
        .then(|| String::from_utf8(bytes).ok())?
}

/// How long one request for a redraw stands for the next ones. It ends before the redraw comes:
/// a frame's clock counts whole milliseconds, so the redraw can be a little early, and one that
/// asked for nothing would be the last.
fn asked_until(now: Instant) -> Instant {
    now + REFRESH / 2
}

impl State {
    fn button(&self, view: usize) -> Option<(Button, bool)> {
        if crate::start::engine().is_some_and(|engine| !engine.cfg().is_enabled(PLUGIN_ID)) {
            return None;
        }
        let cell = ProcessMemory.word(view)?;
        if ProcessMemory.word(cell.checked_add(DRAW + 8)?)? != self.vtable {
            return None;
        }
        let capture = ProcessMemory
            .word(cell.checked_add(DRAW)?)?
            .checked_add(16)?;
        let message = ProcessMemory.word(capture.checked_add(self.layout.message())?)? as u64;
        if !plausible_snowflake(message) {
            return None;
        }
        let key = key(capture, self.layout)?;
        let emoji = emoji_key(&key, message)?;
        let (shown, waiting) = self.reactions(message, Instant::now())?;
        let avatars = group(emoji, &shown)
            .into_iter()
            .flat_map(|g| &g.avatars)
            .map(|(id, hash)| avatar_url(*id, hash.as_deref()))
            .collect();
        Some((
            Button {
                capture,
                ready: false,
                avatars,
            },
            waiting,
        ))
    }

    #[cfg(not(windows))]
    fn reactions(&self, message: u64, now: Instant) -> Option<(Vec<Shown>, bool)> {
        self.remote.show(message, now)
    }

    /// This process's plugin knows them, or on a proxy launch the proxy's.
    #[cfg(windows)]
    fn reactions(&self, message: u64, now: Instant) -> Option<(Vec<Shown>, bool)> {
        if crate::worker::proxy_runs(PLUGIN_ID) {
            return self.remote.show(message, now);
        }
        let known = phoecord_plugins::who_reacted::shared_reactors().show(message);
        if known.is_some() {
            return known;
        }
        // The client draws from its own cache first; the history comes a moment later.
        let mut unknown = self.unknown.try_lock().ok()?;
        let since = match unknown.get(&message) {
            Some(&since) => since,
            None => {
                unknown.insert(message, now);
                now
            }
        };
        (now.duration_since(since) < HISTORY).then(|| (Vec::new(), true))
    }

    /// # Safety
    /// `window` and `cx` are the hosted view's live render arguments.
    unsafe fn refresh(&self, window: usize, cx: usize) {
        let Some(id) = frames::entity_of(&ProcessMemory, cx) else {
            return;
        };
        let now = Instant::now();
        let Ok(mut requests) = self.scheduled.try_lock() else {
            return;
        };
        if requests.get(&id).is_some_and(|&due| due > now) {
            return;
        }
        // SAFETY: this render is still on the UI thread with its own entity.
        if unsafe { self.frames.request_in(&ProcessMemory, window, cx, REFRESH) }.is_ok() {
            requests.insert(id, asked_until(now));
        }
    }
}

unsafe extern "C-unwind" fn render(out: usize, view: usize, window: usize, cx: usize) -> usize {
    let state = STATE.get().expect("prepared before install");
    let info = BREAKER.guard(&state.log, || None, || state.button(view));
    let waiting = info.as_ref().is_some_and(|(_, waiting)| *waiting);
    let scope = Scope(BUTTON.replace(info.map(|(button, _)| button)));
    // SAFETY: pass all arguments once to the original hosted renderer.
    let result = unsafe { (state.render)(out, view, window, cx) };
    drop(scope);
    if waiting {
        // SAFETY: the window and entity context are still the caller's.
        BREAKER.guard(&state.log, || (), || unsafe { state.refresh(window, cx) });
    }
    result
}

/// Marks the button being drawn as the one whose contents come next.
fn ready(capture: usize) {
    if let Some(mut button) = BUTTON.take() {
        button.ready = button.capture == capture;
        BUTTON.set(Some(button));
    }
}

unsafe extern "C-unwind" fn make(message: usize, capture: usize, parts: usize) -> usize {
    let state = STATE.get().expect("prepared before install");
    ready(capture);
    let original = state.make.expect("hooked with its original");
    // SAFETY: pass all arguments once to the client's own function.
    unsafe { original(message, capture, parts) }
}

fn take_button(parts: usize, layout: Layout) -> Option<Button> {
    let button = BUTTON.take()?;
    let own = match layout.parts_state() {
        Some(at) => {
            parts.checked_add(at).and_then(|p| ProcessMemory.word(p)) == Some(button.capture)
        }
        None => button.ready,
    };
    if !own {
        BUTTON.set(Some(button));
        return None;
    }
    Some(button)
}

#[cfg(target_os = "macos")]
unsafe extern "C-unwind" fn contents(row: usize, parts: usize, size: f32) -> usize {
    // SAFETY: the client's own call, its arguments passed on once.
    unsafe { filled(parts, |original| original(row, parts, size)) }
}

#[cfg(not(target_os = "macos"))]
unsafe extern "C-unwind" fn contents(row: usize, parts: usize) -> usize {
    // SAFETY: the client's own call, its arguments passed on once.
    unsafe { filled(parts, |original| original(row, parts)) }
}

/// The row with its avatars after what the client puts in it, which `draw` does.
///
/// # Safety
/// `parts` are those of the call `draw` passes on.
unsafe fn filled(parts: usize, draw: impl FnOnce(Contents) -> usize) -> usize {
    let state = STATE.get().expect("prepared before install");
    let button = BREAKER.guard(&state.log, || None, || take_button(parts, state.layout));
    // The client consumes its own parts and returns the row to continue building.
    let mut node = draw(state.contents);
    if let Some(button) = button {
        if node != 0 && !button.avatars.is_empty() {
            // SAFETY: as for the pictures below. An image without a source takes its place and
            // draws nothing.
            node = unsafe { state.images.append(node, "", GAP, false) };
        }
        for url in button.avatars {
            if node == 0 {
                break;
            }
            // SAFETY: the live node belongs to this call. Retain the returned owner
            // after every push; never reuse a consumed handle on a later failure.
            node = unsafe { state.images.append(node, &url, SIDE, true) };
        }
    }
    node
}

/// # Safety
/// `scan` and `base` must refer to this running image before hook installation.
pub unsafe fn prepare(
    log: &Logger,
    set: &mut HookSet,
    scan: &crate::found::Scan<'_>,
    base: usize,
) -> bool {
    if super::skip::skipped(PLUGIN_ID)
        || !Config::load(&Paths::resolve().config).is_ok_and(|c| c.is_enabled(PLUGIN_ID))
    {
        return false;
    }
    let before = set.len();
    let mut try_prepare = || -> Result<State, String> {
        let target = scan
            .structural
            .ok_or("no structural locators")?
            .targets
            .layouts
            .reaction_nodes
            .as_ref()
            .map_err(Clone::clone)?;
        let f = scan.frame_requests().map_err(|e| e.to_string())?;
        let remote = Remote::start(None).ok_or("no IPC worker")?;
        // SAFETY: optional unique structural matches, at the expected ABIs.
        // The set is not enabled until the trampolines are saved in STATE.
        unsafe {
            let draw = super::out_first::add(
                set,
                base + target.render,
                render as Render as *const () as usize,
            )
            .map_err(|e| e.to_string())?;
            let inner = set
                .add(
                    (base + target.contents) as *const (),
                    contents as Contents as *const (),
                )
                .map_err(|e| e.to_string())?;
            let button = target
                .button
                .map(|at| set.add((base + at) as *const (), make as Make as *const ()))
                .transpose()
                .map_err(|e| e.to_string())?;
            Ok(State {
                make: button.map(|b| std::mem::transmute::<usize, Make>(b.original() as usize)),
                #[cfg(windows)]
                unknown: Mutex::new(Bounded::new(512)),
                render: std::mem::transmute::<usize, Render>(draw),
                contents: std::mem::transmute::<usize, Contents>(inner.original() as usize),
                images: Images::at(base, target.image),
                vtable: base + target.vtable,
                layout: target.layout,
                frames: Frames::at(
                    base + f.rva as usize,
                    base + f.target.notify_rva as usize,
                    f.target.callbacks,
                ),
                scheduled: Mutex::new(Bounded::new(512)),
                remote,
                log: Arc::new(|line| Logger::from_env().log(line)),
            })
        }
    };
    match try_prepare().and_then(|s| STATE.set(s).map_err(|_| "already prepared".to_owned())) {
        Ok(()) => {
            log.log("who_reacted: prepared native reaction buttons");
            true
        }
        Err(e) => {
            let _ = set.roll_back(before);
            log.log(&format!("who_reacted: native buttons unchanged ({e})"));
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use phoecord_plugins::who_reacted::Emoji;

    #[test]
    fn a_button_matches_one_normal_reaction_by_message_and_emoji_not_position() {
        let make = |name: &str, id, user| Shown {
            emoji: Emoji {
                name: name.into(),
                id,
                animated: false,
            },
            count: 1,
            avatars: vec![(user, None)],
            more: 0,
        };
        let shown = [
            make("party", Some(8), 10),
            make("❤️", None, 11),
            make("party", Some(9), 12),
        ];
        let find = |key| group(emoji_key(key, 42)?, &shown);
        assert_eq!(find("reaction-42-9-n"), Some(&shown[2]));
        assert_eq!(find("reaction-42-❤️-n"), Some(&shown[1]));
        for wrong in [
            "reaction-41-9-n",
            "reaction-42-9-b",
            "reaction-42-party-n",
            "reaction-42--n",
            "reaction-count-42-9-n",
        ] {
            assert_eq!(find(wrong), None);
        }
        assert_eq!(group("8", &[shown[0].clone(), shown[0].clone()]), None);
    }

    #[test]
    fn a_redraw_that_comes_a_little_early_asks_for_the_next_one() {
        let now = Instant::now();
        assert!(asked_until(now) < now + REFRESH - std::time::Duration::from_millis(20));
        assert!(asked_until(now) > now);
    }

    #[test]
    fn nested_draws_can_only_append_once_to_their_own_contents() {
        let scope = |capture| {
            Scope(BUTTON.replace(Some(Button {
                capture,
                ready: false,
                avatars: vec![],
            })))
        };
        for layout in [Layout::Original, Layout::Expanded] {
            let state = layout.parts_state().unwrap() / 8;
            let mut parts = [0usize; 0x2d0 / 8 + 1];
            let at = parts.as_ptr() as usize;
            let outer = scope(1);
            let nested = scope(2);
            parts[state] = 1;
            assert!(take_button(at, layout).is_none());
            parts[state] = 2;
            assert_eq!(take_button(at, layout).unwrap().capture, 2);
            assert!(take_button(at, layout).is_none());
            drop(nested);
            parts[state] = 1;
            assert_eq!(take_button(at, layout).unwrap().capture, 1);
            drop(outer);
            assert!(BUTTON.take().is_none());
            std::hint::black_box(parts);
        }
        // Where the parts do not name the button, the button's own function does.
        let outer = scope(1);
        assert!(take_button(0, Layout::Split).is_none());
        ready(2);
        assert!(take_button(0, Layout::Split).is_none());
        ready(1);
        assert_eq!(take_button(0, Layout::Split).unwrap().capture, 1);
        assert!(take_button(0, Layout::Split).is_none());
        drop(outer);
    }
}

//! The call timer (task 2.3.16; Vencord: CallTimer): after `PanelView`'s render, while you are in
//! a voice call, how long you have been in it ([`crate::ui::call_timer`]), pinned over the
//! render's root ([`Builders::overlay`]) on the voice panel's "Voice Connected" line.
//!
//! Where it is drawn: first inside the user area's panel stack, pinned from the stack's own top
//! left on the voice panel's first line ([`crate::hooks::user_stack`], found structurally), so it
//! does not depend on how tall the voice panel is. Where that is not available (its locators
//! missed, a hook was refused, or it has not drawn in the call's first seconds) the overlay
//! below draws it. Once the stack has drawn the time, the overlay stays off for the rest of the
//! run ([`choose`]): the two never show at once.
//!
//! The time is drawn as pieces of fixed strings ([`crate::ui::call_timer::pieces`]) in a flex row
//! ([`Builders::block`]), because a text element's string is never freed. Without the style
//! layout the pieces would stack, so then nothing is drawn.
//!
//! It moves once a second without a render per frame: each render asks for the next one only
//! when the previous request has come due ([`Frames::request_in`], to the next whole second),
//! and the frames in between cost only a small callback. Without the frame functions the time
//! only moves when the panel is drawn for some other reason.

use crate::hooks::abi::Memory;
use crate::hooks::account::PANEL_INSET;
use crate::hooks::element::{Block, Builders, Child, ElementError, Placement, holds_element};
use crate::hooks::frames::{Frames, has_come, now_ms};
use crate::hooks::guard::LogFn;
use crate::hooks::hover_card::{self, Card};
use crate::hooks::style::{Align, Direction, Hsla, Length, Style};
use crate::hooks::user_stack;
use crate::hooks::view_wrap::{RenderCall, ViewHook};
use crate::ui::call_timer::{Format, pieces};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};
use std::time::Duration;

/// The hover group of the card on a voice user's row.
pub const CARD_GROUP: &str = "phoecord-call-card";

/// The card sits inside the row, at its right edge.
const CARD_AT: Placement = Placement {
    top: 4.0,
    right: 8.0,
    from_bottom: false,
    from_left: false,
};

fn card_style() -> Style {
    Style {
        flex: Some(Direction::Row),
        align: Some(Align::Center),
        height: Some(Length::Px(20.0)),
        padding: Some(crate::hooks::style::Edges::xy(6.0, 0.0)),
        background: Some(Hsla::rgb(0x11_12_14, 1.0)),
        radius: Some(4.0),
        text_size: Some(12.0),
        text_color: Some(Hsla::rgb(0xdb_de_e1, 1.0)),
        ..Style::default()
    }
}

/// The hover card of a voice user (task P.25): over the row's element at `out`, while it is
/// hovered, how long that user has been in the channel. `fill` for an element as high as its slot
/// ([`Card::fill`]). Called by [`crate::hooks::voice_user_card`].
///
/// # Safety
/// As [`hover_card::show`].
pub unsafe fn user_card(
    builders: &Builders,
    mem: &dyn Memory,
    out: usize,
    elapsed: Duration,
    format: Format,
    fill: bool,
) -> Result<bool, ElementError> {
    let children: Vec<Child> = pieces(elapsed.as_secs(), format)
        .into_iter()
        .map(Child::Text)
        .collect();
    let card = Card {
        group: CARD_GROUP,
        style: card_style(),
        children: &children,
        at: CARD_AT,
        fill,
    };
    // SAFETY: forwarded from the caller's contract.
    unsafe { hover_card::show(builders, mem, out, &card) }
}

/// How long you have been in a call; `None` when you are in none.
pub trait Elapsed: Send + Sync + 'static {
    fn elapsed(&self) -> Option<Duration>;
    /// Whether you share your screen in the call: the client then draws the stream's panel at
    /// the top of the panel stack, over the voice panel.
    fn streaming(&self) -> bool {
        false
    }
}

impl<F: Fn() -> Option<Duration> + Send + Sync + 'static> Elapsed for F {
    fn elapsed(&self) -> Option<Duration> {
        self()
    }
}

/// The surface.
pub struct CallTimerHook<M, E> {
    memory: M,
    builders: Builders,
    frames: Option<Frames>,
    elapsed: E,
    format: Format,
    log: LogFn,
    off: AtomicBool,
    unasked: AtomicBool,
    /// When the next frame is due ([`now_ms`]); 0 when none is pending.
    due: AtomicU32,
    /// When the time was last drawn into the panel stack ([`now_ms`]); 0 before that.
    stack_at: AtomicU32,
    /// When the panel was first drawn in the call that runs ([`now_ms`]); 0 outside a call.
    call_from: AtomicU32,
    /// Whether the log has said that the stack stopped drawing for a while.
    stale_said: AtomicBool,
    /// What the panel's last render was logged as: 0 nothing yet, 1 no call, 2 the overlay, 3 the
    /// stack, 4 the stack missed (overlay used).
    logged: AtomicU8,
}

impl<M: Memory + Send + Sync + 'static, E: Elapsed> CallTimerHook<M, E> {
    /// # Safety
    /// `builders` (with text, styling and layout) and `frames` must be the client's own
    /// functions, and the hook registered only on `PanelView`'s render in that client.
    pub unsafe fn new(
        memory: M,
        builders: Builders,
        frames: Option<Frames>,
        elapsed: E,
        format: Format,
        log: LogFn,
    ) -> CallTimerHook<M, E> {
        CallTimerHook {
            memory,
            builders,
            frames,
            elapsed,
            format,
            log,
            off: AtomicBool::new(false),
            unasked: AtomicBool::new(false),
            due: AtomicU32::new(0),
            stack_at: AtomicU32::new(0),
            call_from: AtomicU32::new(0),
            stale_said: AtomicBool::new(false),
            logged: AtomicU8::new(0),
        }
    }

    /// Turns the surface off for the rest of the run, saying why the first time.
    fn turn_off(&self, why: &str) {
        if !self.off.swap(true, Ordering::AcqRel) {
            (self.log)(&format!("call timer: off ({why})"));
        }
    }
}

/// The timer row's element ID (element rules: `#phoecord-call-timer`).
const ID: &str = "phoecord-call-timer";

/// Where the time goes: on the voice panel's "Voice Connected" line, after that text. The height
/// is set from live screenshots of 0.1.0.2498 (2026-12-10): pinned 9 pixels higher, where an
/// earlier screenshot put the line, the time sat above it. The line's icons are anchored to the
/// panel's right edge, so a left anchor keeps clear of them down to a panel about 300 wide.
/// Above the account panel itself is the voice panel's button row, which the time used to cover.
const ROW_AT: Placement = Placement {
    top: PANEL_INSET + 103.0,
    right: PANEL_INSET + 156.0,
    from_bottom: true,
    from_left: true,
};

/// How long the time in the stack counts as on the screen. It is drawn there every second.
const STACK_STAYS_MS: u32 = 3000;

/// Whether the stack, last drawn on at `at` (0: never), still shows the time at `now`.
fn still_shown(at: u32, now: u32) -> bool {
    at != 0 && !has_come(now, at.wrapping_add(STACK_STAYS_MS))
}

/// Where a render of the panel puts the time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Spot {
    /// The stack has drawn it during this render.
    Stack,
    /// The stack shows it: the overlay would be a second timer.
    Nowhere,
    /// The overlay on the panel's root.
    Overlay,
}

/// Where the time goes, from what the panel stack did: `armed` its hooks are in, `drew_now` it
/// drew during the render that has just run, `ever` it has drawn the time in this run, `refused`
/// it could not build or pin it. `call_from` is when the panel was first drawn in this call.
///
/// The stack is not always drawn with the panel: Luna's screenshot of 2027-01-01 (Windows, a
/// screen shared) had the time on the voice line from the stack and a second one under it from
/// the overlay, though the overlay already waited three seconds after the stack's last draw. So
/// once the stack has drawn, the overlay stays off for the run; before that it waits for the
/// call's first seconds, as the first render of a call can come before the stack's.
fn choose(
    armed: bool,
    drew_now: bool,
    ever: bool,
    refused: bool,
    call_from: u32,
    now: u32,
) -> Spot {
    if !armed {
        return Spot::Overlay;
    }
    if drew_now {
        return Spot::Stack;
    }
    if refused {
        return Spot::Overlay;
    }
    if ever || (call_from != 0 && still_shown(call_from, now)) {
        return Spot::Nowhere;
    }
    Spot::Overlay
}

/// The row: the pieces side by side, small and quiet, only as wide as they are.
pub(crate) fn row_style() -> Style {
    Style {
        flex: Some(Direction::Row),
        align: Some(Align::Center),
        height: Some(Length::Px(20.0)),
        text_size: Some(12.0),
        text_color: Some(Hsla::rgb(0xb5_ba_c1, 1.0)),
        ..Style::default()
    }
}

impl<M: Memory + Send + Sync + 'static, E: Elapsed> ViewHook for CallTimerHook<M, E> {
    fn after(&self, call: &RenderCall) {
        if self.off.load(Ordering::Acquire) {
            return;
        }
        let Some(elapsed) = self.elapsed.elapsed() else {
            self.note(1, "call timer: panel drawn, no call known");
            user_stack::take_drawn();
            self.call_from.store(0, Ordering::Release);
            // The client does not draw the panel again when the news of a join arrives, so it
            // is asked to look once a second.
            self.ask_for_next_second(call, Duration::ZERO);
            return;
        };
        let now = now_ms().max(1);
        let _ = self
            .call_from
            .compare_exchange(0, now, Ordering::AcqRel, Ordering::Acquire);
        // Drawn into the panel stack by the render that has just run: only the next frame is
        // asked for. Once the stack has drawn, a render without it draws nothing: the stack's
        // time is on the screen, and the overlay would be a second one.
        let stacked = user_stack::armed();
        let drew_now = stacked && user_stack::take_drawn();
        let last = self.stack_at.load(Ordering::Acquire);
        let spot = choose(
            stacked,
            drew_now,
            last != 0,
            user_stack::refused(),
            self.call_from.load(Ordering::Acquire),
            now,
        );
        match spot {
            Spot::Stack => {
                self.stack_at.store(now, Ordering::Release);
                self.note(3, "call timer: time drawn in the panel stack");
                self.ask_for_next_second(call, elapsed);
                return;
            }
            Spot::Nowhere => {
                if last != 0
                    && !still_shown(last, now)
                    && !self.stale_said.swap(true, Ordering::AcqRel)
                {
                    (self.log)(&format!(
                        "call timer: the panel stack has not drawn for {} ms, the overlay stays off (one timer)",
                        now.wrapping_sub(last)
                    ));
                }
                self.ask_for_next_second(call, elapsed);
                return;
            }
            Spot::Overlay => {}
        }
        // Checked before anything is built: an element made for nothing would never be dropped.
        if !holds_element(&self.memory, call.out) {
            self.turn_off("the render's output is not an element");
            return;
        }
        let children: Vec<Child> = pieces(elapsed.as_secs(), self.format)
            .into_iter()
            .map(Child::Text)
            .collect();
        let block = Block {
            style: row_style(),
            children: &children,
            ..Block::default()
        };
        // SAFETY: `new`'s contract: the functions are the client's own, and this runs from the
        // wrap of `PanelView`'s render, right after it, on the UI thread. The row is used once,
        // right here.
        let drawn = unsafe {
            match self.builders.block(&block) {
                Ok(built) if built.styled => self.builders.overlay_named(
                    &self.memory,
                    call.out,
                    &[built.element],
                    ROW_AT,
                    ID,
                ),
                Ok(_) => {
                    self.turn_off("the style layout is not in this client");
                    return;
                }
                Err(e) => Err(e),
            }
        };
        match drawn {
            Ok(true) => {}
            Ok(false) => {
                self.turn_off("the row cannot be pinned in this client");
                return;
            }
            Err(e) => {
                self.turn_off(&format!("nothing added: {e:?}"));
                return;
            }
        }
        if stacked {
            self.note(
                4,
                "call timer: the panel stack was not drawn on, overlay used",
            );
        } else {
            self.note(2, "call timer: panel drawn with the call's row");
        }
        self.ask_for_next_second(call, elapsed);
    }
}

impl<M: Memory + Send + Sync + 'static, E: Elapsed> CallTimerHook<M, E> {
    /// Logs `line` when the render changes from what was logged last.
    fn note(&self, what: u8, line: &str) {
        if self.logged.swap(what, Ordering::AcqRel) != what {
            (self.log)(line);
        }
    }

    /// Asks for this view to be rendered at the next whole second of the call, unless a request
    /// made earlier has not come due yet (renders for other reasons must not pile requests up).
    fn ask_for_next_second(&self, call: &RenderCall, elapsed: Duration) {
        let Some(frames) = &self.frames else {
            return;
        };
        let now = now_ms();
        let due = self.due.load(Ordering::Acquire);
        if due != 0 && !has_come(now, due) {
            return;
        }
        let wait = Duration::from_millis(1000 - u64::from(elapsed.subsec_millis()));
        // 0 means "none pending", so a deadline that lands on it is moved by a millisecond.
        let deadline = now.wrapping_add(wait.as_millis() as u32).max(1);
        // SAFETY: the window and context of the render that is running now.
        match unsafe { frames.request_in(&self.memory, call.window, call.cx, wait) } {
            Ok(()) => self.due.store(deadline, Ordering::Release),
            Err(e) => {
                if !self.unasked.swap(true, Ordering::AcqRel) {
                    (self.log)(&format!("call timer: no next frame ({e:?})"));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::found::View;
    use crate::hooks::element::stand_in;
    use std::sync::{Arc, Mutex};

    #[test]
    fn once_the_stack_has_drawn_the_overlay_never_does() {
        // No stack hooks: the overlay is the only place.
        assert_eq!(choose(false, false, false, false, 0, 10), Spot::Overlay);
        assert_eq!(choose(true, true, false, false, 5, 10), Spot::Stack);
        // A render without the stack, long after it last drew (Luna's two timers).
        assert_eq!(choose(true, false, true, false, 5, 60_000), Spot::Nowhere);
        // The call's first render, before the stack's first draw.
        assert_eq!(
            choose(true, false, false, false, 1_000, 1_000),
            Spot::Nowhere
        );
        assert_eq!(
            choose(true, false, false, false, 1_000, 3_500),
            Spot::Nowhere
        );
        // The stack never drew in the call's first seconds: the overlay takes over.
        assert_eq!(
            choose(true, false, false, false, 1_000, 4_000),
            Spot::Overlay
        );
        // The stack refused the time: the overlay, except in a render where it drew.
        assert_eq!(
            choose(true, false, true, true, 1_000, 60_000),
            Spot::Overlay
        );
        assert_eq!(choose(true, true, true, true, 1_000, 60_000), Spot::Stack);
    }

    #[test]
    fn the_overlay_waits_until_the_stack_has_stopped_drawing() {
        assert!(!still_shown(0, 500), "never drawn there");
        assert!(still_shown(1_000, 1_000));
        assert!(still_shown(1_000, 2_016), "a frame between two seconds");
        assert!(!still_shown(1_000, 4_000));
        assert!(still_shown(u32::MAX - 10, 5), "across the wrap");
    }

    struct Out(usize);

    impl Memory for Out {
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            let word = addr
                .checked_sub(self.0)
                .filter(|off| *off < 32 && off % 8 == 0)
                .map(|off| [0x11u64, 0x22, 0x33, 0][off / 8]);
            match word {
                Some(w) if buf.len() == 8 => {
                    buf.copy_from_slice(&w.to_le_bytes());
                    true
                }
                _ => false,
            }
        }
    }

    fn hook(
        out: usize,
        builders: Builders,
        secs: Option<u64>,
    ) -> (CallTimerHook<Out, impl Elapsed>, Arc<Mutex<Vec<String>>>) {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let sink = lines.clone();
        let log: LogFn = Arc::new(move |line: &str| sink.lock().unwrap().push(line.into()));
        // SAFETY: the builders are the stand-ins; nothing is registered in a client.
        let hook = unsafe {
            CallTimerHook::new(
                Out(out),
                builders,
                None,
                move || secs.map(Duration::from_secs),
                Format::Stopwatch,
                log,
            )
        };
        (hook, lines)
    }

    fn call(out: usize) -> RenderCall {
        RenderCall {
            view: View::AccountPanel,
            out,
            state: 0x10,
            window: 0x20,
            cx: 0x40,
        }
    }

    fn texts() -> Vec<String> {
        stand_in::take()
            .into_iter()
            .filter_map(|c| match c {
                stand_in::Call::Text { text, .. } => Some(text),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn in_a_call_the_time_is_drawn_as_pieces() {
        let mut out = [0x11u64, 0x22, 0x33, 0];
        let at = (&raw mut out) as usize;
        let (hook, lines) = hook(at, stand_in::BUILDERS, Some(3600 + 62));
        stand_in::take();
        hook.after(&call(at));
        assert_eq!(texts(), ["1", ":", "01", ":", "02"]);
        assert_ne!(out, [0x11, 0x22, 0x33, 0]);
        assert_eq!(
            *lines.lock().unwrap(),
            ["call timer: panel drawn with the call's row"]
        );
    }

    #[test]
    fn a_voice_users_card_shows_their_time_only_while_hovered() {
        let mut out = [0x11u64, 0x22, 0x33, 0];
        let at = (&raw mut out) as usize;
        stand_in::take();
        stand_in::take_looks();
        // SAFETY: the stand-in builders over this test's buffer.
        let drawn = unsafe {
            user_card(
                &stand_in::BUILDERS,
                &Out(at),
                at,
                Duration::from_secs(65),
                Format::Stopwatch,
                false,
            )
        };
        assert_eq!(drawn, Ok(true));
        assert_eq!(texts(), ["01", ":", "05"]);
        assert!(
            stand_in::take_looks()
                .iter()
                .any(|l| l.group_hover == Some((CARD_GROUP.to_string(), Some(1.0))))
        );
    }

    #[test]
    fn outside_a_call_nothing_is_built() {
        let mut out = [0x11u64, 0x22, 0x33, 0];
        let at = (&raw mut out) as usize;
        let (hook, lines) = hook(at, stand_in::BUILDERS, None);
        stand_in::take();
        hook.after(&call(at));
        hook.after(&call(at));
        assert!(stand_in::take().is_empty());
        assert_eq!(out, [0x11, 0x22, 0x33, 0]);
        assert_eq!(
            *lines.lock().unwrap(),
            ["call timer: panel drawn, no call known"]
        );
    }

    #[test]
    fn without_the_style_layout_the_pieces_would_stack_so_nothing_is_drawn() {
        let mut out = [0x11u64, 0x22, 0x33, 0];
        let at = (&raw mut out) as usize;
        let plain = Builders {
            layout: false,
            ..stand_in::BUILDERS
        };
        let (hook, lines) = hook(at, plain, Some(5));
        hook.after(&call(at));
        hook.after(&call(at));
        assert_eq!(out, [0x11, 0x22, 0x33, 0]);
        assert_eq!(lines.lock().unwrap().len(), 1);
    }

    #[test]
    fn an_output_that_is_no_element_turns_the_surface_off_before_building() {
        let mut out = [0x11u64, 0x22, 0x33, 0];
        let at = (&raw mut out) as usize;
        let (hook, lines) = hook(at, stand_in::BUILDERS, Some(5));
        stand_in::take();
        hook.after(&call(0xdead_0000));
        hook.after(&call(at));
        assert!(stand_in::take().is_empty());
        assert_eq!(lines.lock().unwrap().len(), 1);
    }
}

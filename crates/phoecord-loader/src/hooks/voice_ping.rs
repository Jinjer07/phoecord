//! VoicePing on screen: after `PanelView`'s render, while a voice connection runs, a small chip
//! above the voice panel with your ping, coloured by how good it is, and its recent history
//! ([`crate::voice_ping`]). One notification when the connection turns bad.
//!
//! The panel is asked to draw again once a second, as CallTimer asks ([`Frames::request_in`]), so
//! the chip moves and a call that begins is noticed. The place is read from CallTimer's, one line
//! above the voice panel's "Voice Connected". Not run on Phoenix.

use crate::hooks::abi::Memory;
use crate::hooks::account::PANEL_INSET;
use crate::hooks::element::{Block, Builders, Child, Placement, holds_element};
use crate::hooks::frames::{Frames, has_come, now_ms};
use crate::hooks::guard::LogFn;
use crate::hooks::style::{Align, Direction, Edges, Hsla, Length, Style};
use crate::hooks::view_wrap::{RenderCall, ViewHook};
use crate::voice_ping::{self, Alarm, Options, Quality};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

/// The chip's element ID (element rules: `#phoecord-voice-ping`).
const ID: &str = "phoecord-voice-ping";

/// Above the voice panel, at its left.
const AT: Placement = Placement {
    top: PANEL_INSET + 130.0,
    right: PANEL_INSET + 8.0,
    from_bottom: true,
    from_left: true,
};

fn style(quality: Quality) -> Style {
    let color = match quality {
        Quality::Good => 0x3b_a5_5d,
        Quality::Poor => 0xf0b232,
        Quality::Bad => 0xf2_3f_43,
    };
    Style {
        flex: Some(Direction::Row),
        align: Some(Align::Center),
        height: Some(Length::Px(20.0)),
        padding: Some(Edges::xy(6.0, 0.0)),
        background: Some(Hsla::rgb(0x11_12_14, 1.0)),
        radius: Some(4.0),
        text_size: Some(12.0),
        text_color: Some(Hsla::rgb(color, 1.0)),
        ..Style::default()
    }
}

/// Shows the warning: the notification's title and text.
pub type Warn = Box<dyn Fn() + Send + Sync>;

/// Whether the plugin is still on (it may be switched off while Discord runs).
pub type Enabled = Box<dyn Fn() -> bool + Send + Sync>;

/// The surface.
pub struct VoicePingHook<M> {
    memory: M,
    builders: Builders,
    frames: Option<Frames>,
    options: Options,
    enabled: Enabled,
    warn: Warn,
    alarm: Mutex<Alarm>,
    log: LogFn,
    off: AtomicBool,
    shown: AtomicBool,
    due: AtomicU32,
}

impl<M: Memory + Send + Sync + 'static> VoicePingHook<M> {
    /// # Safety
    /// `builders` (with text, styling and layout) and `frames` must be the client's own
    /// functions, and the hook registered only on `PanelView`'s render in that client.
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn new(
        memory: M,
        builders: Builders,
        frames: Option<Frames>,
        options: Options,
        enabled: Enabled,
        warn: Warn,
        log: LogFn,
    ) -> VoicePingHook<M> {
        VoicePingHook {
            memory,
            builders,
            frames,
            options,
            enabled,
            warn,
            alarm: Mutex::default(),
            log,
            off: AtomicBool::new(false),
            shown: AtomicBool::new(false),
            due: AtomicU32::new(0),
        }
    }

    fn turn_off(&self, why: &str) {
        if !self.off.swap(true, Ordering::AcqRel) {
            (self.log)(&format!("voice ping: off ({why})"));
        }
    }

    fn ask_for_next_second(&self, call: &RenderCall) {
        let Some(frames) = &self.frames else {
            return;
        };
        let now = now_ms();
        let due = self.due.load(Ordering::Acquire);
        if due != 0 && !has_come(now, due) {
            return;
        }
        let wait = Duration::from_secs(1);
        // SAFETY: the window and context of the render that is running now.
        if unsafe { frames.request_in(&self.memory, call.window, call.cx, wait) }.is_ok() {
            self.due.store(
                now.wrapping_add(wait.as_millis() as u32).max(1),
                Ordering::Release,
            );
        }
    }
}

impl<M: Memory + Send + Sync + 'static> ViewHook for VoicePingHook<M> {
    fn after(&self, call: &RenderCall) {
        if self.off.load(Ordering::Acquire) || !(self.enabled)() {
            return;
        }
        self.ask_for_next_second(call);
        let now = u64::from(now_ms());
        let reading = voice_ping::shared().reading(voice_ping::clock());
        let Some(reading) = reading else {
            return;
        };
        let warn = self
            .alarm
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .step(&reading, self.options.warn_ms, now);
        if warn && self.options.notify {
            (self.warn)();
        }
        if !holds_element(&self.memory, call.out) {
            self.turn_off("the render's output is not an element");
            return;
        }
        let children: Vec<Child> = voice_ping::pieces(&reading, self.options)
            .into_iter()
            .map(Child::Text)
            .collect();
        let block = Block {
            style: style(reading.quality(self.options.warn_ms)),
            children: &children,
            ..Block::default()
        };
        // SAFETY: `new`'s contract: the client's own functions, from the wrap of `PanelView`'s
        // render, right after it, on the UI thread. The chip is used once, right here.
        let drawn = unsafe {
            match self.builders.block(&block) {
                Ok(built) if built.styled => {
                    self.builders
                        .overlay_named(&self.memory, call.out, &[built.element], AT, ID)
                }
                Ok(_) => return self.turn_off("the style layout is not in this client"),
                Err(e) => Err(e),
            }
        };
        match drawn {
            Ok(true) => {
                if !self.shown.swap(true, Ordering::Relaxed) {
                    (self.log)("voice ping: drawn above the voice panel");
                }
            }
            Ok(false) => self.turn_off("the chip cannot be pinned in this client"),
            Err(e) => self.turn_off(&format!("nothing added: {e:?}")),
        }
    }
}

/// The hover group of the members' cards, apart from CallTimer's.
pub const MEMBER_GROUP: &str = "phoecord-ping-card";

/// Where a member's card sits in their row: at its right edge, or left of CallTimer's card when
/// that one is on too.
fn member_at(beside_timer: bool) -> Placement {
    Placement {
        top: 4.0,
        right: if beside_timer { 88.0 } else { 8.0 },
        from_bottom: false,
        from_left: false,
    }
}

fn member_style(grade: crate::voice_quality::Grade) -> Style {
    use crate::voice_quality::Grade;
    let color = match grade {
        Grade::Good => 0x3b_a5_5d,
        Grade::Poor => 0xf0b232,
        Grade::Bad => 0xf2_3f_43,
    };
    Style {
        flex: Some(Direction::Row),
        align: Some(Align::Center),
        height: Some(Length::Px(20.0)),
        padding: Some(Edges::xy(6.0, 0.0)),
        background: Some(Hsla::rgb(0x11_12_14, 1.0)),
        radius: Some(4.0),
        text_size: Some(12.0),
        text_color: Some(Hsla::rgb(color, 1.0)),
        ..Style::default()
    }
}

/// VoicePing's `others`: over a call member's row, while the pointer is on it, how their voice
/// reaches you ([`crate::voice_quality`]): the share of their packets lost and the jitter. A
/// member not heard yet gets no card.
pub struct MemberCard {
    builders: Builders,
    words: crate::voice_quality::Words,
    enabled: Enabled,
    /// Whether CallTimer's card is on the same rows.
    beside_timer: bool,
    log: LogFn,
    drawn: AtomicBool,
}

impl MemberCard {
    /// # Safety
    /// `builders` (with text, styling and layout) must be the client's own functions.
    pub unsafe fn new(
        builders: Builders,
        words: crate::voice_quality::Words,
        enabled: Enabled,
        beside_timer: bool,
        log: LogFn,
    ) -> MemberCard {
        MemberCard {
            builders,
            words,
            enabled,
            beside_timer,
            log,
            drawn: AtomicBool::new(false),
        }
    }

    /// Draws the card over the row of `user` at `out`; `fill` for the new channel list's layer.
    ///
    /// # Safety
    /// `out` is the element the client has just written for the row, on this thread.
    pub unsafe fn draw(&self, user: Option<u64>, out: usize, fill: bool) {
        let Some(user) = user else {
            return;
        };
        if !(self.enabled)() {
            return;
        }
        let now = crate::voice_quality::clock_us() / 1_000;
        let member = crate::voice_quality::shared()
            .as_mut()
            .and_then(|calls| calls.member(user, now));
        let Some(member) = member else {
            return;
        };
        let children: Vec<Child> = crate::voice_quality::pieces(member, self.words)
            .into_iter()
            .map(Child::Text)
            .collect();
        let card = crate::hooks::hover_card::Card {
            group: MEMBER_GROUP,
            style: member_style(member.grade()),
            children: &children,
            at: member_at(self.beside_timer),
            fill,
        };
        let memory = crate::hooks::ProcessMemory;
        // SAFETY: `new`'s contract and the caller's: the client's own builders, the row's element
        // just written, on this thread.
        let shown = unsafe { crate::hooks::hover_card::show(&self.builders, &memory, out, &card) };
        if matches!(shown, Ok(true)) && !self.drawn.swap(true, Ordering::Relaxed) {
            (self.log)("voice ping: a member's card is on their voice row");
        }
    }
}

#[cfg(all(windows, target_arch = "x86_64"))]
impl crate::hooks::voice_user_row::Part for MemberCard {
    unsafe fn after(&self, row: &crate::hooks::voice_user_row::Row, out: usize) {
        // SAFETY: forwarded from the caller's contract.
        unsafe { self.draw(row.user, out, false) }
    }
}

/// The same card in Discord's new channel list, over the layer on each row.
#[cfg(any(
    all(windows, target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
pub struct MemberLayer(pub MemberCard);

#[cfg(any(
    all(windows, target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
impl crate::hooks::voice_row_over::Layer for MemberLayer {
    unsafe fn draw(&self, user: Option<u64>, out: usize) {
        // SAFETY: forwarded from the caller's contract.
        unsafe { self.0.draw(user, out, true) }
    }
}

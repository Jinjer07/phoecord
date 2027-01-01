//! The server list as a row along the window's top or bottom edge (HorizontalServerList).
//!
//! The client's list is a virtual list that stacks each entry by itself, so no style turns it.
//! It stays: laid out, clipped, below the row's edge. The row in front of it is a `div` of
//! PhoeCord's that scrolls sideways and holds each entry drawn once more by the client's own
//! drawer ([`crate::hooks::server_list`]), so clicks, menus, drags, folders and badges are the
//! client's own.
//!
//! - The list's box becomes an absolute one over the edge of the window's body (`#app-body`),
//!   which gets as much padding there as the row is high ([`place`], [`lay_out`]).
//! - One small function gives the list's width. The callers that only reckon what lies beside the
//!   list get 0 from it ([`width`]), so the channel column and the user panel take the room.
//! - The drawer takes an entry's voice and event badges as arguments, from views the list keeps
//!   per server. The list below the edge goes on drawing, and [`saw`] keeps what it hands over.
//! - An open folder's servers lie beside its tile ([`area`], [`sideways`]); it opens and closes at
//!   once ([`transition`]), as the client's slide is one of height.
//! - An entry paints its unread marker at its own left; the hook on GPUI's `paint_quad` moves it to
//!   the row's edge ([`turned`]), and tooltips open away from the row ([`tooltip`]).
//!
//! All of it is put in at start with the plugin on, or none. What fails later turns the row off
//! for the run ([`give_up`]): the list is back at the left with the next frame.
//!
//! Third-party code (EUPL-1.2): see LICENSES/.

use crate::hooks::element::{Builders, intern};
use crate::hooks::element_ids::Call;
use crate::hooks::element_rules::layout::{
    LENGTH_AUTO, NO_ID, Style, base_of, children, fraction, gpui_px,
};
use crate::hooks::element_rules::{self, FOUND, Found};
#[cfg(target_arch = "x86_64")]
use crate::hooks::folder_nodes::Part;
pub(crate) use crate::hooks::rail_parts::vec_of;
use crate::hooks::rail_parts::{
    AreaFn, AreaNodeFn, Captures, ContainsFn, Element, TransitionFn, add_slotted, div_in,
    folder_of, has_style_mut, node_style, settle,
};
use crate::log::Logger;
use phoecord_sigs::locate::gpui_layout::StyleOffsets;
use phoecord_sigs::locate::server_row::{Folders, Tooltip};
use phoecord_sigs::targets::ServerRow;
use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

/// The plugin's id.
pub const PLUGIN: &str = phoecord_plugins::horizontal_server_list::PLUGIN_ID;
/// The id of the box the row's entries sit in, for theme rules too.
pub const ID: &str = "phoecord-server-row";
/// The id of the empty box behind it, as large as what shows of the row, for theme rules.
const BAR: &str = "phoecord-server-bar";
/// The id of the window's body, under its title bar.
const BODY: &[u8] = b"app-body";
/// The body's box on Canary 2.0.102267 and later.
const BODY_BOX: &[u8] = b"app-body-box";

/// How far apart two entries' icons begin at 100% zoom: 40 pixels of icon and 8 between two.
const PITCH: f32 = 48.0;
/// The gap between two entries at 100% zoom.
const GAP: f32 = 8.0;
/// The widest a marker's own box may be at 100% zoom; it is 8 pixels wide.
const MARKER: f32 = 12.0;
/// The thickest the line between the direct messages and the servers may be, in pixels.
const LINE_PX: f32 = 4.0;
/// As tall as the list is laid out unseen, so it draws every entry.
const LIST_PX: f32 = 100_000.0;
/// How the width of the list's box compares to the getter's (64, 72 or 80 pixels, by the density
/// Discord is set to): the window's zoom.
const ZOOMS: std::ops::RangeInclusive<f32> = 0.3..=3.2;

const POSITION_ABSOLUTE: u8 = 1;
const DISPLAY_FLEX: u8 = 1;
const FLEX_ROW: u8 = 0;
const ALIGN_CENTER: u8 = 4;
const OVERFLOW_HIDDEN: u8 = 2;
const OVERFLOW_SCROLL: u8 = 3;
/// `Length`'s tag for pixels, in the low word of an `Option<Length>`.
const PIXELS: u64 = 0;
/// GPUI's `Placement::Top`, `Placement::Bottom` and `Placement::Right`.
const ABOVE: usize = 0;
const BELOW: usize = 1;
#[cfg(target_arch = "x86_64")]
const RIGHT: u8 = 3;

/// `f32 width()`.
type WidthFn = unsafe extern "C-unwind" fn() -> f32;
/// `fn(out, &AnyView, &mut StyleRefinement, cached: bool) -> out`, which boxes a view.
type BoxFn = unsafe extern "C-unwind" fn(usize, usize, usize, usize) -> usize;
#[cfg(target_arch = "x86_64")]
/// What gives an entry the tooltip with its name: `fn(out, ..) -> out`. The last arguments are
/// past those some of them take.
type TooltipFn = unsafe extern "C-unwind" fn(
    usize,
    usize,
    usize,
    usize,
    usize,
    usize,
    usize,
    usize,
    usize,
) -> usize;
/// The same with the sixteen words of `macos::call::sret_entry_wide`.
#[cfg(target_arch = "aarch64")]
type WideFn = unsafe extern "C-unwind" fn(
    usize,
    usize,
    usize,
    usize,
    usize,
    usize,
    usize,
    usize,
    usize,
    usize,
    usize,
    usize,
    usize,
    usize,
    usize,
    usize,
) -> usize;
/// What the row runs on, as addresses of this process.
struct Live {
    builders: Builders,
    folders: Folders,
    beside: Vec<usize>,
    boxes: usize,
    bottom: bool,
    /// Which argument each hooked tooltip function takes its side in.
    placements: Vec<usize>,
    /// Where in the settings that argument points at the side is, for a call of the tooltip's
    /// builder.
    #[cfg(target_arch = "x86_64")]
    fields: Vec<Option<usize>>,
}

static LIVE: OnceLock<Live> = OnceLock::new();
/// Whether the row's own hooks are in.
static ON: AtomicBool = AtomicBool::new(false);
/// Whether something failed: the list stays at the left for the rest of the run.
static BROKEN: AtomicBool = AtomicBool::new(false);
/// The row's height in pixels as `f32` bits, 0 while the list's box is not placed, and the zoom.
static PLACED: AtomicU32 = AtomicU32::new(0);
static ZOOM: AtomicU32 = AtomicU32::new(0);
/// Whether the drawer was seen with the arguments the row hands it ([`saw`]).
static ARGS_SEEN: AtomicBool = AtomicBool::new(false);

static WIDTH: AtomicUsize = AtomicUsize::new(0);
static BOXED: AtomicUsize = AtomicUsize::new(0);
static AREA: AtomicUsize = AtomicUsize::new(0);
static TRANSITION: AtomicUsize = AtomicUsize::new(0);
static TOOLTIPS: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];

thread_local! {
    /// The next box the workspace makes is the list's.
    static NEXT_BOX: Cell<bool> = const { Cell::new(false) };
    /// Inside the drawer's call for an entry of the row.
    static DRAWING: Cell<bool> = const { Cell::new(false) };
    /// The open folders' server areas, by the boxed `Interactivity` that stays where it is as the
    /// `Div` is moved into an element.
    static AREAS: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
    /// What the list last handed its drawer for each entry.
    static STATES: RefCell<Vec<State>> = const { RefCell::new(Vec::new()) };
    /// What the entries were at the last render, which [`STATES`] goes by.
    static KINDS: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
    /// States the list moved on from: the next render has the drawer take their references.
    static SPENT: RefCell<Vec<State>> = const { RefCell::new(Vec::new()) };
    /// The window the row was last drawn in.
    static WINDOW: Cell<usize> = const { Cell::new(0) };
    /// The entry being drawn for the row is a folder the user opened.
    static OPEN: Cell<bool> = const { Cell::new(false) };
    /// How thick the line is that was turned for the entry being drawn.
    static LINE: Cell<Option<f32>> = const { Cell::new(None) };
}

/// What the list hands its drawer about an entry's badges.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct State {
    /// The number on the entry's purple badge.
    count: usize,
    /// Whether the entry has the badge with the wand.
    marked: bool,
    /// An `Arc` of the server's media state, or null. The drawer takes a reference.
    media: usize,
}

impl State {
    /// The drawer's three arguments.
    pub fn arguments(self) -> [usize; 3] {
        [self.count, usize::from(self.marked), self.media]
    }

    /// Takes another reference to the media state.
    fn share(self) -> Self {
        if self.media != 0 {
            // SAFETY: the strong count opens the `Arc`'s allocation, which a reference the caller
            // has keeps alive ([`saw`] checked the alignment).
            let count = unsafe { &*(self.media as *const AtomicUsize) };
            count.fetch_add(1, Ordering::Relaxed);
        }
        self
    }
}

/// Whether the plugin is on, and whether it puts the row at the bottom. On macOS only where the row
/// is tried: what makes room for the row must not do so for one that does not come.
pub fn configured(config: &phoecord_transport::config::Config) -> Option<bool> {
    #[cfg(target_os = "macos")]
    if crate::hooks::skip::not_run_on_mac("server_row").is_some() {
        return None;
    }
    config.is_enabled(PLUGIN).then(|| {
        config
            .plugins
            .get(PLUGIN)
            .and_then(|table| table.get("position"))
            .and_then(|value| value.as_str())
            == Some("bottom")
    })
}

/// Whether the list is a row now.
pub fn active() -> bool {
    ON.load(Ordering::Relaxed) && !BROKEN.load(Ordering::Relaxed) && element_rules::lays_row()
}

/// Whether an entry of the row is being drawn.
pub fn drawing() -> bool {
    // A panic inside the drawing leaves the cell set; the row is off then.
    !BROKEN.load(Ordering::Relaxed) && DRAWING.try_with(Cell::get).unwrap_or(false)
}

/// The row as the list's box was last placed.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Row {
    /// In pixels, and an entry's width; 0 while there is no row.
    height: f32,
    zoom: f32,
}

impl Row {
    fn now() -> Row {
        Row {
            height: f32::from_bits(PLACED.load(Ordering::Acquire)),
            zoom: f32::from_bits(ZOOM.load(Ordering::Acquire)),
        }
    }

    /// The space at either side of an entry's icon that the next entry takes too.
    fn side(self) -> f32 {
        ((self.height - PITCH * self.zoom) / 2.0).max(0.0)
    }
}

/// Turns the row off for the rest of the run, with one line in the log.
fn give_up(why: &str) {
    if BROKEN.swap(true, Ordering::AcqRel) {
        return;
    }
    PLACED.store(0, Ordering::Release);
    Logger::from_env().log(&format!(
        "server row: off for this run ({why}); the server list is at the left"
    ));
    element_rules::refresh::want();
}

/// Runs a hook's own work, and turns the row off if it panics: a panic must not reach the client.
pub(crate) fn guard(what: &str, work: impl FnOnce()) {
    if catch_unwind(AssertUnwindSafe(work)).is_err() {
        give_up(&format!("a panic while {what}"));
    }
}

/// Prepares the row's hooks in `set`, not active until the set is installed and [`installed`] says
/// so. On an error the caller rolls the set back.
///
/// # Safety
/// `found` and `tooltips` are what the structural locators found in this image, their code as
/// addresses of this process, and `builders` the client's own functions.
pub unsafe fn prepare(
    set: &mut crate::hook::HookSet,
    found: &ServerRow,
    tooltips: &[Tooltip],
    builders: Builders,
    bottom: bool,
) -> Result<(), String> {
    let tooltips = &tooltips[..tooltips.len().min(TOOLTIPS.len())];
    let live = Live {
        builders,
        folders: found.folders,
        beside: found.width.beside.clone(),
        boxes: found.width.boxes,
        bottom,
        placements: tooltips.iter().map(|t| t.placement).collect(),
        #[cfg(target_arch = "x86_64")]
        fields: tooltips.iter().map(|t| t.field).collect(),
    };
    if found.area_node && !has_style_mut() {
        return Err("an open folder is a node on this build, and its style is not found".into());
    }
    if LIVE.set(live).is_err() {
        return Err("prepared twice".into());
    }
    // Whether the function returns through a slot, which arm64 passes in `x8`.
    let mut hooks: Vec<(usize, usize, bool, &AtomicUsize)> = vec![
        (found.width.func, width as *const () as usize, false, &WIDTH),
        (found.width.boxed, boxed as *const () as usize, true, &BOXED),
        (
            found.area,
            if found.area_node {
                area_node as *const () as usize
            } else {
                area as *const () as usize
            },
            !found.area_node,
            &AREA,
        ),
        (
            found.transition,
            transition as *const () as usize,
            true,
            &TRANSITION,
        ),
    ];
    #[cfg(target_arch = "x86_64")]
    {
        let detours: [TooltipFn; 4] = [tooltip::<0>, tooltip::<1>, tooltip::<2>, tooltip::<3>];
        for ((tip, detour), original) in tooltips.iter().zip(detours).zip(&TOOLTIPS) {
            if tip.field.is_none() {
                hooks.push((tip.entry, detour as *const () as usize, false, original));
            }
        }
    }
    for (target, detour, slotted, original) in hooks.drain(..) {
        // SAFETY: forwarded from the caller's contract; each detour has its target's signature
        // and passes every argument on.
        let trampoline = unsafe {
            if slotted {
                add_slotted(set, target, detour)
            } else {
                set.add(target as *const (), detour as *const ())
                    .map(|hook| hook.original() as usize)
            }
        }
        .map_err(|e| format!("{target:#x}: {e}"))?;
        // Before the set is installed, so a detour never runs without it.
        original.store(trampoline, Ordering::Release);
    }
    #[cfg(target_arch = "aarch64")]
    {
        let detours: [WideFn; 4] = [
            tooltip_wide::<0>,
            tooltip_wide::<1>,
            tooltip_wide::<2>,
            tooltip_wide::<3>,
        ];
        for ((tip, detour), original) in tooltips.iter().zip(detours).zip(&TOOLTIPS) {
            if tip.field.is_some() {
                return Err("the tooltips' builder is not hooked on arm64".into());
            }
            // SAFETY: as above.
            let trampoline = unsafe { add_wide(set, tip.entry, detour) }
                .map_err(|e| format!("{:#x}: {e}", tip.entry))?;
            original.store(trampoline, Ordering::Release);
        }
    }
    #[cfg(target_arch = "x86_64")]
    // SAFETY: the caller's contract.
    unsafe { redirect_tooltips(tooltips) }?;
    Ok(())
}

/// Hooks the function at `target`, which returns through a slot and takes more arguments than
/// [`add_slotted`] hands on. Returns what calls the original with the slot first.
///
/// # Safety
/// `target` is the entry of such a function in this process, and `detour` passes every word on.
#[cfg(target_arch = "aarch64")]
unsafe fn add_wide(
    set: &mut crate::hook::HookSet,
    target: usize,
    detour: WideFn,
) -> Result<usize, crate::hook::HookError> {
    let detour = crate::macos::call::sret_entry_wide(detour as *const () as usize)?;
    // SAFETY: forwarded from the caller's contract.
    let hook = unsafe { set.add(target as *const (), detour as *const ()) }?;
    Ok(crate::macos::call::sret_thunk_wide(
        hook.original() as usize
    )?)
}

/// Hooks the tooltips whose side is in their builder's settings.
///
/// # Safety
/// As [`prepare`].
#[cfg(target_arch = "x86_64")]
unsafe fn redirect_tooltips(tooltips: &[Tooltip]) -> Result<(), String> {
    // Calls of the tooltip's builder, pointed at their detours at once: those pass every call on
    // unchanged until the set is installed. Last, so nothing after them can fail.
    let calls: [TooltipFn; 4] = [
        tooltip_settings::<0>,
        tooltip_settings::<1>,
        tooltip_settings::<2>,
        tooltip_settings::<3>,
    ];
    for ((tip, detour), original) in tooltips.iter().zip(calls).zip(&TOOLTIPS) {
        if tip.field.is_none() {
            continue;
        }
        // SAFETY: `tip.entry` is the locator's call of the builder in this image.
        let target = unsafe { call_target(tip.entry) }
            .ok_or_else(|| format!("{:#x} is not a call", tip.entry))?;
        original.store(target, Ordering::Release);
        // SAFETY: a call of the builder, and a detour that takes and passes on its arguments.
        let old = unsafe { redirect(tip.entry, detour as *const () as usize) }?;
        original.store(old, Ordering::Release);
    }
    Ok(())
}

#[cfg(target_arch = "x86_64")]
/// Where the call at `site` goes: `call rel32`, or `call [rip + slot]`.
///
/// # Safety
/// `site` must be readable code of the client's.
unsafe fn call_target(site: usize) -> Option<usize> {
    // SAFETY: as the caller promises; a call is at most six bytes.
    let code = unsafe { std::slice::from_raw_parts(site as *const u8, 6) };
    let rel = |at: usize| i32::from_le_bytes([code[at], code[at + 1], code[at + 2], code[at + 3]]);
    match code {
        [0xE8, ..] => Some(site.wrapping_add_signed(5 + rel(1) as isize)),
        [0xFF, 0x15, ..] => {
            let slot = site.wrapping_add_signed(6 + rel(2) as isize);
            // SAFETY: the slot a call through memory reads, in the client's image.
            Some(unsafe { (slot as *const usize).read_unaligned() })
        }
        _ => None,
    }
}

#[cfg(target_arch = "x86_64")]
/// Points the call at `site` to `to`; returns the function it went to.
///
/// # Safety
/// `site` must be a call in the client's code, and `to` a function with the callee's signature.
unsafe fn redirect(site: usize, to: usize) -> Result<usize, String> {
    // SAFETY: forwarded from the caller's contract.
    #[cfg(target_os = "linux")]
    let done = unsafe { crate::linux::detour::redirect_call(site, to) };
    // SAFETY: forwarded from the caller's contract.
    #[cfg(not(target_os = "linux"))]
    let done = unsafe { crate::hooks::context_menu::redirect_call(site, to) };
    done.map_err(|e| format!("{site:#x}: {e}"))
}

/// Whether [`prepare`] went through.
#[cfg(target_os = "macos")]
pub fn prepared() -> bool {
    LIVE.get().is_some() && !BROKEN.load(Ordering::Acquire)
}

/// Said when [`prepare`] failed and its hooks were taken back.
pub fn not_prepared() {
    BROKEN.store(true, Ordering::Release);
}

/// Said once the set the hooks were prepared in is installed.
pub fn installed(log: &Logger) {
    if LIVE.get().is_none() || BROKEN.load(Ordering::Acquire) {
        return;
    }
    ON.store(true, Ordering::Release);
    element_rules::want_row(log);
    element_rules::refresh::want();
}

/// One line in the log on whether the list is a row, once everything it needs was tried.
pub fn report(log: &Logger) {
    if !ON.load(Ordering::Acquire) {
        return;
    }
    let edge = if LIVE.get().is_some_and(|live| live.bottom) {
        "bottom"
    } else {
        "top"
    };
    match element_rules::row_off() {
        None => log.log(&format!("server row: on, at the {edge}")),
        Some(why) => log.log(&format!(
            "server row: off ({why}); the server list is at the left"
        )),
    }
}

/// The list's width, `f32 width()`: a stub that hands [`width_for`] the address the call returns to.
#[unsafe(naked)]
unsafe extern "C" fn width() {
    #[cfg(windows)]
    core::arch::naked_asm!("mov rcx, [rsp]", "jmp {body}", body = sym width_for);
    #[cfg(all(not(windows), target_arch = "x86_64"))]
    core::arch::naked_asm!("mov rdi, [rsp]", "jmp {body}", body = sym width_for);
    // The detour is entered by a `br`: the link register still holds where the call returns to.
    #[cfg(target_arch = "aarch64")]
    core::arch::naked_asm!("mov x0, x30", "b {body}", body = sym width_for);
}

/// The list's width for the caller at `returns`: none for one that only reckons what lies beside
/// the list. The caller that makes the list's box gets the real one, which is the row's height,
/// and its next box is [`boxed`]'s to place.
unsafe extern "C-unwind" fn width_for(returns: usize) -> f32 {
    // SAFETY: `prepare` stored the original, which takes nothing, before the detour went in.
    let real = unsafe { std::mem::transmute::<usize, WidthFn>(WIDTH.load(Ordering::Acquire))() };
    if !active() {
        return real;
    }
    let Some(live) = LIVE.get() else {
        return real;
    };
    if returns == live.boxes {
        let _ = NEXT_BOX.try_with(|next| next.set(true));
        return real;
    }
    if live.beside.contains(&returns) {
        0.0
    } else {
        real
    }
}

unsafe extern "C-unwind" fn boxed(out: usize, view: usize, style: usize, cached: usize) -> usize {
    if NEXT_BOX
        .try_with(|next| next.replace(false))
        .unwrap_or(false)
        && active()
    {
        guard("placing the list", || {
            // SAFETY: the workspace hands the box its live `StyleRefinement`.
            match unsafe { place(style) } {
                Some(row) => {
                    ZOOM.store(row.zoom.to_bits(), Ordering::Release);
                    let height = row.height.to_bits();
                    if PLACED.swap(height, Ordering::AcqRel) != height {
                        // The body is laid out before the list is placed: this frame's made no
                        // room for the row yet, or room of another height.
                        element_rules::refresh::want_frame();
                    }
                }
                None => give_up("the list's box has no width in pixels"),
            }
        });
    }
    // SAFETY: the client's own call, with the arguments it made it with.
    unsafe {
        std::mem::transmute::<usize, BoxFn>(BOXED.load(Ordering::Acquire))(out, view, style, cached)
    }
}

/// Lays the list's box, styled by the refinement at `style`, over the body's edge. The row is as
/// high as the box was wide.
///
/// # Safety
/// `style` is null or the box's live `StyleRefinement`.
unsafe fn place(style: usize) -> Option<Row> {
    let (live, found) = (LIVE.get()?, FOUND.get()?);
    if style == 0 {
        return None;
    }
    // SAFETY: the original getter, as in `width_for`.
    let rail = unsafe { std::mem::transmute::<usize, WidthFn>(WIDTH.load(Ordering::Acquire))() };
    // SAFETY: the caller's refinement.
    let style = unsafe { Style::at(style as *mut u8, &found.rules.style) };
    place_at(&style, rail, live.bottom)
}

fn place_at(style: &Style, rail: f32, bottom: bool) -> Option<Row> {
    let at = style.at;
    let width = style.read::<u64>(at.size[0]).and_then(pixels)?;
    let (height, zoom) = (width.round(), width / rail);
    if height <= 0.0 || !ZOOMS.contains(&zoom) {
        return None;
    }
    style.set(at.position, POSITION_ABSOLUTE);
    // The box's parent lies inside the padding.
    style.length(at.inset[if bottom { 2 } else { 0 }], gpui_px(-height));
    // An entry paints its marker from its own left edge, which the row's clip must not cut: the
    // row begins an entry early, outside the window.
    style.length(at.inset[1], gpui_px(0.0));
    style.length(at.inset[3], gpui_px(-height));
    style.length(at.size[0], LENGTH_AUTO);
    style.length(at.size[1], gpui_px(height));
    Some(Row { height, zoom })
}

/// The pixels `length` is, unless it is of another kind.
fn pixels(length: u64) -> Option<f32> {
    (length & 0xFFFF_FFFF == PIXELS)
        .then(|| f32::from_bits((length >> 32) as u32))
        .filter(|px| px.is_finite())
}

/// Before a container's layout: turns the servers of an open folder of the row, and gives the
/// window's body the row's room.
///
/// # Safety
/// `call` is Discord's, of the container layout, before the original runs.
pub(crate) unsafe fn lay_out(call: &Call) {
    let row = Row::now();
    let Some(found) = FOUND.get().filter(|_| row.height > 0.0) else {
        return;
    };
    let [window, _, env, ..] = call.x;
    if env == 0 {
        return;
    }
    // SAFETY: the closure's first word is the `Div` being laid out, which boxes its
    // `Interactivity`; the `Option<ElementId>`'s tag is inside it.
    let (div, interactivity, named) = unsafe {
        let div = *(env as *const usize);
        if div == 0 {
            return;
        }
        let interactivity =
            ((div + found.rules.div.interactivity) as *const usize).read_unaligned();
        if interactivity == 0 {
            return;
        }
        let id = (interactivity + found.rules.ids.layout.element_id) as *const u8;
        (div, interactivity, *id != NO_ID)
    };
    let area = AREAS.with_borrow_mut(|areas| {
        let index = areas.iter().position(|&at| at == interactivity)?;
        Some(areas.swap_remove(index))
    });
    if area.is_some() {
        // The drawer put the servers' own column in after the area was made.
        // SAFETY: the live `Div`, whose children the layout has not read yet.
        unsafe {
            for child in children(div as *mut u8).into_iter().flatten() {
                if let Some(list) = root_div(child) {
                    flip(list, row);
                }
            }
        }
    }
    if !named {
        return;
    }
    // SAFETY: the window Discord is laying out in, the container's own id pushed last.
    let Some(stack) = (unsafe { found.stack(window) }) else {
        return;
    };
    // Up to Canary 2.0.102263 the body itself is laid out as a container; since then the boxes
    // right inside it are (seen live on Canary 2.0.102276).
    let last = stack.len().checked_sub(1);
    let is_body = |at: Option<usize>| {
        at.and_then(|at| stack.name(at))
            .is_some_and(|name| name == BODY || name == BODY_BOX)
    };
    // The body itself, once seen, is the only one: its boxes get no room of their own then.
    static BODY_LAID_OUT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if is_body(last) {
        BODY_LAID_OUT.store(true, Ordering::Relaxed);
    } else if BODY_LAID_OUT.load(Ordering::Relaxed)
        || !is_body(last.and_then(|last| last.checked_sub(1)))
    {
        return;
    }
    let bottom = LIVE.get().is_some_and(|live| live.bottom);
    // SAFETY: the live `Div`, its style not read yet.
    if let Some(style) = unsafe { base_of(div, found) } {
        make_room(&style, if bottom { 2 } else { 0 }, row);
    }
}

/// Adds the row's height to the padding at `edge`, a theme's own or none.
fn make_room(style: &Style, edge: usize, row: Row) {
    let field = style.at.padding[edge];
    let own = match style.read::<[u32; 2]>(field) {
        Some([0, bits]) => f32::from_bits(bits),
        // Rems, 16 pixels each at 100% zoom.
        Some([1, bits]) => f32::from_bits(bits) * 16.0 * row.zoom,
        // None, or a share of a width not known here.
        _ => 0.0,
    };
    let own = if own.is_finite() { own.max(0.0) } else { 0.0 };
    style.length(field, gpui_px(own + row.height));
}

/// Where a quad painted at `bounds` (left, top, width and height) inside `clip` goes when it is the
/// marker of an entry: along the row's bottom edge under the icon. In the list the edge cuts the
/// marker in half; here it is whole and a little off the edge, so that the dot of unread news and
/// the line of the server on screen stand on one line, equally thick: 5 px of the marker's 4 shown.
/// The marker slides in from behind the left edge of its own narrow box, which is the edge of its
/// entry's box, as wide as the list, and level with the row's middle.
pub fn turned(bounds: [f32; 4], clip: [f32; 4]) -> Option<[f32; 4]> {
    turned_in(Row::now(), bounds, clip)
}

fn turned_in(
    row: Row,
    [left, top, width, height]: [f32; 4],
    [clip, _, clip_width, _]: [f32; 4],
) -> Option<[f32; 4]> {
    let shown = left + width - clip;
    let marker = row.height > 0.0
        && clip_width > 0.0
        && clip_width <= row.zoom * MARKER
        && height <= row.height
        && shown > 0.0
        && shown <= clip_width;
    marker.then(|| {
        let middle = clip + row.height / 2.0;
        let bottom = top + f32::midpoint(height, row.height);
        // The dot is 8 px high in the list: as much shorter as makes it round.
        let long = (height - 0.75 * shown).max(0.0);
        let thick = 1.25 * shown;
        [
            middle - long / 2.0,
            bottom - 0.5 * shown - thick,
            long,
            thick,
        ]
    })
}

unsafe extern "C-unwind" fn area(out: usize, div: usize, args: *const Captures) -> usize {
    let row = drawing() && active();
    // At rest the closure looks at nothing but the first flag.
    let rest = Captures::rest();
    let args = if row { &raw const rest } else { args };
    // SAFETY: the client's own call, or three live references read during it.
    let returned = unsafe {
        std::mem::transmute::<usize, AreaFn>(AREA.load(Ordering::Acquire))(out, div, args)
    };
    if row && returned != 0 {
        guard("turning a folder", || {
            // SAFETY: the closure just returned the live server area to its drawer.
            unsafe { turn_area(returned) };
        });
    }
    returned
}

/// [`area`] where the area is a node: the node is laid out in a row as it is made.
unsafe extern "C-unwind" fn area_node(node: usize, args: *const Captures) -> usize {
    let row = drawing() && active();
    let rest = Captures::rest();
    let args = if row { &raw const rest } else { args };
    // SAFETY: the client's own call, or three live references read during it.
    let mut returned = unsafe {
        std::mem::transmute::<usize, AreaNodeFn>(AREA.load(Ordering::Acquire))(node, args)
    };
    if row && returned != 0 {
        guard("turning a folder", || {
            // SAFETY: the node the closure just returned to its drawer.
            match unsafe { node_style(&mut returned) } {
                Some(style) => flip_style(&style, Row::now()),
                None => once_said("an open folder's node has no style: left as it is"),
            }
        });
    }
    returned
}

#[cfg(target_arch = "x86_64")]
/// Turns `part` of an open folder that is made of nodes, as the drawer adds the node `child` to the
/// node `parent` ([`crate::hooks::folder_nodes`]): what [`sideways`], [`turn_area`] and [`lay_out`]
/// do for one made of `Div`s.
///
/// # Safety
/// Both are live node handles the drawer is building, on its UI thread.
pub(crate) unsafe fn turn_part(part: Part, parent: &mut usize, child: &mut usize) {
    if !(drawing() && active()) {
        return;
    }
    guard("turning a folder's part", || {
        let row = Row::now();
        // SAFETY: the caller's handles.
        unsafe {
            match part {
                Part::Backdrop => {
                    if let Some(style) = node_style(child) {
                        spread(&style, row);
                    }
                }
                Part::Tile => {}
                Part::Servers => {
                    if let Some(style) = node_style(child) {
                        flip_style(&style, row);
                    }
                }
                Part::List => {
                    if let Some(style) = node_style(parent) {
                        flip_style(&style, row);
                    }
                }
            }
        }
    });
}

#[cfg(target_arch = "x86_64")]
/// Turns the line between the direct messages and the servers upright, where it is a node.
///
/// # Safety
/// As [`turn_part`].
pub(crate) unsafe fn turn_line(node: &mut usize) {
    if !(drawing() && active()) {
        return;
    }
    guard("turning the list's line", || {
        // SAFETY: the caller's handle.
        LINE.set(unsafe { node_style(node) }.and_then(|style| upright(&style)));
    });
}

#[cfg(target_arch = "x86_64")]
/// What [`tighten`] and [`sideways`] do for the box of an entry that is a `Div`, where it is a node.
///
/// # Safety
/// As [`turn_part`].
pub(crate) unsafe fn turn_entry(node: &mut usize) {
    if !(drawing() && active()) {
        return;
    }
    guard("turning an entry", || {
        let line = LINE.take();
        // SAFETY: the caller's handle.
        if let Some(entry) = unsafe { node_style(node) } {
            level(&entry, line, Row::now());
            if OPEN.get() {
                entry.length(entry.at.size[0], LENGTH_AUTO);
            }
        }
    });
}

/// Says `line` in the log the first time only.
fn once_said(line: &str) {
    static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !SAID.swap(true, Ordering::AcqRel) {
        Logger::from_env().log(&format!("server row: {line}"));
    }
}

/// Turns the `Div` of an open folder's server area at `div`, and notes it for [`lay_out`].
///
/// # Safety
/// `div` is a live `Div` no one else touches during the call.
unsafe fn turn_area(div: usize) {
    let Some(found) = FOUND.get() else {
        return;
    };
    // SAFETY: the caller's `Div`, which boxes its `Interactivity`.
    let interactivity = unsafe {
        flip(div, Row::now());
        ((div + found.rules.div.interactivity) as *const usize).read_unaligned()
    };
    AREAS.with_borrow_mut(|areas| areas.push(interactivity));
}

/// The folder's open transition, settled at its end: both progress values at 1 for an open folder
/// or 0 for a closed one, then the state the drawer checks as `open`.
unsafe extern "C-unwind" fn transition(
    out: usize,
    id: usize,
    open: usize,
    cx: usize,
    window: usize,
    config: usize,
) -> usize {
    // SAFETY: the client's own call.
    let returned = unsafe {
        std::mem::transmute::<usize, TransitionFn>(TRANSITION.load(Ordering::Acquire))(
            out, id, open, cx, window, config,
        )
    };
    if active() && returned != 0 {
        // `open` is a `bool` in the low byte, the rest of its register stale.
        // SAFETY: the locator found the transition writing these fields of what it returns.
        unsafe { settle(returned, open & 0xFF != 0) };
    }
    returned
}

/// Opens an entry's tooltip away from the row's edge instead of over the next entry. Only the
/// server list calls these; it draws the servers of an open folder after the row itself, so this
/// goes by the row being there, not by [`drawing`].
#[cfg(target_arch = "x86_64")]
unsafe extern "C-unwind" fn tooltip<const N: usize>(
    out: usize,
    a0: usize,
    a1: usize,
    a2: usize,
    a3: usize,
    a4: usize,
    a5: usize,
    a6: usize,
    a7: usize,
) -> usize {
    let [a0, a1, a2, a3, a4, a5, a6, a7] = away::<N>([a0, a1, a2, a3, a4, a5, a6, a7]);
    // SAFETY: the caller's own arguments, and a side GPUI knows.
    unsafe {
        std::mem::transmute::<usize, TooltipFn>(TOOLTIPS[N].load(Ordering::Acquire))(
            out, a0, a1, a2, a3, a4, a5, a6, a7,
        )
    }
}

/// The arguments of the tooltip function `N` with the side away from the row's edge.
fn away<const N: usize>(mut args: [usize; 8]) -> [usize; 8] {
    if active()
        && let Some(live) = LIVE.get()
        && let Some(side) = live.placements.get(N).and_then(|&at| args.get_mut(at))
    {
        *side = if live.bottom { ABOVE } else { BELOW };
    }
    args
}

/// `tooltip` on arm64, where a server's own takes eight words past the slot: the sixteen that
/// `macos::call::sret_entry_wide` hands on, the last ones the caller's frame.
#[cfg(target_arch = "aarch64")]
#[allow(clippy::too_many_arguments)]
unsafe extern "C-unwind" fn tooltip_wide<const N: usize>(
    out: usize,
    a0: usize,
    a1: usize,
    a2: usize,
    a3: usize,
    a4: usize,
    a5: usize,
    a6: usize,
    a7: usize,
    s0: usize,
    s1: usize,
    s2: usize,
    s3: usize,
    s4: usize,
    s5: usize,
    s6: usize,
) -> usize {
    let [a0, a1, a2, a3, a4, a5, a6, a7] = away::<N>([a0, a1, a2, a3, a4, a5, a6, a7]);
    // SAFETY: the caller's own arguments, and a side GPUI knows.
    unsafe {
        std::mem::transmute::<usize, WideFn>(TOOLTIPS[N].load(Ordering::Acquire))(
            out, a0, a1, a2, a3, a4, a5, a6, a7, s0, s1, s2, s3, s4, s5, s6,
        )
    }
}

#[cfg(target_arch = "x86_64")]
/// [`tooltip`] for a call of the tooltip's builder: the side is a byte in the settings an
/// argument points at, set to `Placement::Right` by the server list.
unsafe extern "C-unwind" fn tooltip_settings<const N: usize>(
    out: usize,
    a0: usize,
    a1: usize,
    a2: usize,
    a3: usize,
    a4: usize,
    a5: usize,
    a6: usize,
    a7: usize,
) -> usize {
    let args = [a0, a1, a2, a3, a4, a5, a6, a7];
    if active()
        && let Some(live) = LIVE.get()
        && let Some(&Some(field)) = live.fields.get(N)
        && let Some(&settings) = live.placements.get(N).and_then(|&at| args.get(at))
        && settings != 0
    {
        let side = settings.wrapping_add(field) as *mut u8;
        let to = if live.bottom { ABOVE } else { BELOW };
        // SAFETY: the locator found the caller handing the builder its settings in this argument,
        // their side a byte at `field`; only the side the list asked for is changed.
        unsafe {
            if side.read() == RIGHT {
                side.write(to as u8);
            }
        }
    }
    // SAFETY: the caller's own arguments, to the builder they were for.
    unsafe {
        std::mem::transmute::<usize, TooltipFn>(TOOLTIPS[N].load(Ordering::Acquire))(
            out, a0, a1, a2, a3, a4, a5, a6, a7,
        )
    }
}

/// Keeps what the list hands its drawer for entry `index`, for the row. `window` is the argument
/// after the media state. Whether the row has to be drawn anew.
pub fn saw(index: usize, count: usize, marked: usize, media: usize, window: usize) -> bool {
    if drawing() || !active() || window == 0 || window != WINDOW.get() {
        return false;
    }
    if !media.is_multiple_of(align_of::<usize>()) {
        return false;
    }
    // The first one that has the window where the row puts it: the row can be drawn.
    let first = !ARGS_SEEN.swap(true, Ordering::AcqRel);
    let state = State {
        // The small arguments ride in whole registers, their rest stale.
        count: count & 0xFFFF_FFFF,
        marked: marked & 0xFF != 0,
        media,
    };
    let changed = STATES.with_borrow_mut(|states| {
        let Some(slot) = states.get_mut(index) else {
            return false;
        };
        if *slot == state {
            return false;
        }
        let old = std::mem::replace(slot, state.share());
        if old.media != 0 {
            SPENT.with_borrow_mut(|spent| spent.push(old));
        }
        true
    });
    first || changed
}

/// Puts a row of the list's entries, each drawn by `draw` as the list would, in place of the list's
/// `Div` at `out`, inside the list's render; the list goes below the row's edge.
///
/// # Safety
/// `out` holds the render's finished `Div` of the list at `rail`, on the drawing thread; `draw`
/// runs the client's drawer and hands back the element it made.
pub unsafe fn wrap(
    out: usize,
    rail: usize,
    window: usize,
    draw: impl Fn(usize, State) -> Option<Element>,
) {
    AREAS.with_borrow_mut(Vec::clear);
    let row = Row::now();
    if out == 0 || rail == 0 || !active() || row.height <= 0.0 {
        return;
    }
    WINDOW.set(window);
    if !ARGS_SEEN.load(Ordering::Acquire) {
        // The list draws its entries first, once.
        return;
    }
    // SAFETY: forwarded from the caller's contract.
    if unsafe { build(out, rail, row, &draw) }.is_none() {
        give_up("the row could not be built");
    }
}

/// # Safety
/// As [`wrap`].
unsafe fn build(
    out: usize,
    rail: usize,
    placed: Row,
    draw: &impl Fn(usize, State) -> Option<Element>,
) -> Option<()> {
    let (live, found) = (LIVE.get()?, FOUND.get()?);
    let builders = &live.builders;
    let height = placed.height;
    let at: &'static StyleOffsets = &found.rules.style;
    let (id, bar_id) = (intern(ID)?, intern(BAR)?);
    // SAFETY: the render's live list and its `Div`.
    let (kinds, list) = unsafe { (kinds(rail, &live.folders)?, base_of(out, found)?) };
    let count = kinds.len();
    KINDS.with_borrow_mut(|old| {
        if *old != kinds {
            let gone = STATES.with_borrow_mut(|states| follow(states, old, &kinds));
            SPENT.with_borrow_mut(|spent| {
                spent.extend(gone.into_iter().filter(|state| state.media != 0));
            });
            *old = kinds;
        }
    });
    let mut cells = Vec::with_capacity(count);
    for index in 0..count {
        let state = STATES
            .with_borrow(|states| states.get(index).copied().unwrap_or_default())
            .share();
        // SAFETY: the live list.
        let open = unsafe { is_open(rail, &live.folders, index) };
        OPEN.set(open);
        LINE.set(None);
        let element = drawn(draw, index, state);
        OPEN.set(false);
        let Some(element) = element else {
            continue;
        };
        // SAFETY: the element just drawn, which nothing else holds.
        unsafe {
            tighten(&element, placed);
            if open {
                sideways(&element, placed);
            }
        }
        let cell = |style: *mut u8| {
            // SAFETY: the fresh `div`'s own refinement.
            let s = unsafe { Style::at(style, at) };
            s.float(at.flex_shrink, 0.0);
            // The entry is as wide as the list, its icon in the middle. The first and the last keep
            // their distance from the row's ends.
            for (side, outer) in [(3, 0), (1, count - 1)] {
                if index != outer {
                    s.length(at.margin[side], gpui_px(-placed.side()));
                }
            }
            // An entry that shows nothing must not pull the others along.
            s.length(at.min_size[0], gpui_px(2.0 * placed.side()));
        };
        // SAFETY: the client's builders, during its render; the element is used once.
        cells.push(unsafe { builders.framed(cell, None, &[element]) }?);
    }
    let row = |style: *mut u8| {
        // SAFETY: the fresh `div`'s own refinement.
        let s = unsafe { Style::at(style, at) };
        at.size
            .iter()
            .for_each(|&side| s.length(side, fraction(1.0)));
        s.set(at.display, DISPLAY_FLEX);
        s.set(at.flex_direction, FLEX_ROW);
        s.set(at.align_items, ALIGN_CENTER);
        s.set(at.overflow_x, OVERFLOW_SCROLL);
        // The row starts one entry left of the window, for the markers.
        s.length(at.padding[3], gpui_px(height));
    };
    let bar = |style: *mut u8| {
        // SAFETY: the fresh `div`'s own refinement.
        let s = unsafe { Style::at(style, at) };
        s.set(at.position, POSITION_ABSOLUTE);
        for (side, px) in [0.0, 0.0, 0.0, height].into_iter().enumerate() {
            s.length(at.inset[side], gpui_px(px));
        }
    };
    // SAFETY: as above, for both.
    let mut after = unsafe {
        vec![
            builders.framed(bar, Some(bar_id), &[])?,
            builders.framed(row, Some(id), &cells)?,
        ]
    };
    // SAFETY: as above.
    after.extend(unsafe { empty_spent(builders, at, draw) });
    let background = list.read::<[u8; 0x48]>(at.background);
    // The frame clips the list there, but its entries still draw, for `saw`.
    list.set(at.position, POSITION_ABSOLUTE);
    list.length(at.inset[0], gpui_px(height));
    list.length(at.inset[3], gpui_px(0.0));
    list.length(at.size[0], gpui_px(height));
    list.length(at.size[1], gpui_px(LIST_PX));
    let frame = |style: *mut u8| {
        // SAFETY: the fresh `div`'s own refinement.
        let s = unsafe { Style::at(style, at) };
        at.size
            .iter()
            .for_each(|&side| s.length(side, fraction(1.0)));
        s.set(at.overflow_x, OVERFLOW_HIDDEN);
        s.set(at.overflow_y, OVERFLOW_HIDDEN);
        if let Some(background) = background {
            s.put(at.background, background);
        }
    };
    // SAFETY: the render's finished `Div`, of the located size.
    unsafe { builders.reframe(out, found.rules.div.size, frame, &after) }.then_some(())
}

/// Draws entry `index` with a reference to `state`'s media state, which the drawer takes.
fn drawn(
    draw: &impl Fn(usize, State) -> Option<Element>,
    index: usize,
    state: State,
) -> Option<Element> {
    let outer = DRAWING.replace(true);
    let element = draw(index, state);
    DRAWING.set(outer);
    element
}

/// Has the drawer take the references of the spent states, in a box that shows nothing.
///
/// # Safety
/// As [`wrap`].
unsafe fn empty_spent(
    builders: &Builders,
    at: &'static StyleOffsets,
    draw: &impl Fn(usize, State) -> Option<Element>,
) -> Option<Element> {
    let elements: Vec<Element> = SPENT
        .take()
        .into_iter()
        .filter_map(|state| drawn(draw, 0, state))
        .collect();
    if elements.is_empty() {
        return None;
    }
    let hide = |style: *mut u8| {
        // SAFETY: the fresh `div`'s own refinement.
        unsafe { Style::at(style, at) }.set(at.display, 3);
    };
    // SAFETY: the client's builders, during its render; each element is used once.
    unsafe { builders.framed(hide, None, &elements) }
}

/// Puts Home's element, which `out` holds, before `buttons` (PhoeCord's own, already a row) in the
/// server row: the next entry comes as close as after a server. `false` with `out` as it was.
///
/// # Safety
/// `out` holds the element the drawer just returned, and `buttons` is one used here only.
pub unsafe fn beside_home(out: usize, buttons: Element) -> bool {
    let (Some(live), Some(found)) = (LIVE.get(), FOUND.get()) else {
        return false;
    };
    let at: &'static StyleOffsets = &found.rules.style;
    let placed = Row::now();
    // SAFETY: the caller's element.
    let home = unsafe { *(out as *const Element) };
    // SAFETY: as above.
    unsafe { tighten(&home, placed) };
    let near = |style: *mut u8| {
        // SAFETY: the fresh `div`'s own refinement.
        let s = unsafe { Style::at(style, at) };
        s.float(at.flex_shrink, 0.0);
        s.length(at.margin[3], gpui_px(-placed.side()));
    };
    let row = |style: *mut u8| {
        // SAFETY: as above.
        let s = unsafe { Style::at(style, at) };
        s.set(at.display, DISPLAY_FLEX);
        s.set(at.flex_direction, FLEX_ROW);
        s.set(at.align_items, ALIGN_CENTER);
        s.length(at.padding[1], gpui_px(placed.side()));
    };
    // SAFETY: the client's builders, during its render; each element is used once, and Home's is
    // read out of `out` only once the new root holding it is there.
    unsafe {
        let Some(buttons) = live.builders.framed(near, None, &[buttons]) else {
            return false;
        };
        let Some(root) = live.builders.framed(row, None, &[home, buttons]) else {
            return false;
        };
        (out as *mut Element).write(root);
    }
    true
}

/// Moves `states` along with their entries when the list goes from the kinds `old` to `new`, and
/// hands back the ones left over. The list draws after the row, so a new message's entry would
/// otherwise give every server its neighbour's badges for a frame. Entries keep their order within
/// a kind. A kind that gained or lost some starts over.
fn follow(states: &mut Vec<State>, old: &[u32], new: &[u32]) -> Vec<State> {
    let mut left = std::mem::take(states);
    let places = |kinds: &[u32], kind| {
        kinds
            .iter()
            .enumerate()
            .filter_map(|(index, &at)| (at == kind).then_some(index))
            .collect::<Vec<_>>()
    };
    states.resize(new.len(), State::default());
    let mut done = Vec::new();
    for &kind in new {
        if done.contains(&kind) {
            continue;
        }
        done.push(kind);
        let (from, to) = (places(old, kind), places(new, kind));
        if from.len() == to.len() {
            for (from, to) in from.into_iter().zip(to) {
                if let Some(state) = left.get_mut(from) {
                    states[to] = std::mem::take(state);
                }
            }
        }
    }
    left
}

/// The `Div` behind `element`, when it is one.
///
/// # Safety
/// `element` is a live `AnyElement`, on the UI thread during a render or a layout.
unsafe fn root_div(element: &Element) -> Option<usize> {
    // SAFETY: forwarded.
    unsafe { div_in(&LIVE.get()?.builders, element) }
}

/// Levels the entry `element` with the row's middle, and turns the line between the direct messages
/// and the servers upright.
///
/// # Safety
/// `element` is live and no one else touches it during the call.
unsafe fn tighten(element: &Element, row: Row) {
    let Some(found) = FOUND.get() else {
        return;
    };
    // SAFETY: the caller's element and its first child, both live.
    let (entry, line) = unsafe {
        let Some(div) = root_div(element) else {
            return;
        };
        let line = children(div as *mut u8)
            .and_then(|children| children.first())
            .and_then(|child| root_div(child))
            .and_then(|line| base_of(line, found));
        (base_of(div, found), line)
    };
    if let Some(entry) = entry {
        level(&entry, line.and_then(|line| upright(&line)), row);
    }
}

/// Stands `line` upright when it is the thin line that lies in the list, and says how thick it is.
fn upright(line: &Style) -> Option<f32> {
    let at = line.at;
    let [Some(length), Some(thick)] = at.size.map(|side| line.read::<u64>(side)) else {
        return None;
    };
    let px = pixels(thick).filter(|&px| px > 0.0 && px <= LINE_PX)?;
    line.length(at.size[0], thick);
    line.length(at.size[1], length);
    Some(px)
}

/// Levels `entry` with the row's middle, and has it be as narrow as the upright line it holds.
fn level(entry: &Style, line: Option<f32>, row: Row) {
    // The gap to the entry above it in the list.
    entry.length(entry.at.padding[0], gpui_px(0.0));
    if let Some(px) = line {
        let width = 2.0 * row.side() + GAP * row.zoom + px;
        entry.length(entry.at.size[0], gpui_px(width));
    }
}

/// Lays an open folder's tile and servers out beside each other. The drawer stacks the tile and the
/// server area in a column as wide as a tile, inside the entry's box, and the servers in a column of
/// their own in the area ([`turn_area`], [`lay_out`]).
///
/// # Safety
/// `element` is live and no one else touches it during the call.
unsafe fn sideways(element: &Element, row: Row) {
    let Some(found) = FOUND.get() else {
        return;
    };
    // SAFETY: the caller's element and its children, all live.
    unsafe {
        let Some(entry) = root_div(element) else {
            return;
        };
        if let Some(entry) = base_of(entry, found) {
            entry.length(entry.at.size[0], LENGTH_AUTO);
        }
        // Where the column is a node, `turn_part` turned it as it was made.
        let Some(column) = children(entry as *mut u8)
            .and_then(|children| children.first())
            .and_then(|child| root_div(child))
        else {
            return;
        };
        flip(column, row);
        // The backdrop reaches as far past the icons as it does in the list.
        for child in children(column as *mut u8).into_iter().flatten() {
            let Some(s) = root_div(child).and_then(|child| base_of(child, found)) else {
                continue;
            };
            spread(&s, row);
        }
    }
}

/// Lays a folder's backdrop, the one part placed out of the flow, under all of the folder.
fn spread(s: &Style, row: Row) {
    if s.read::<u8>(s.at.position) == Some(POSITION_ABSOLUTE) {
        s.length(s.at.size[0], LENGTH_AUTO);
        for side in [1, 3] {
            s.length(s.at.inset[side], gpui_px(row.side()));
        }
    }
}

/// Has the `Div` at `div` lay its children out in a row, as wide as they are. Each is as wide as the
/// list, so they overlap for their icons to be as far apart as the row's.
///
/// # Safety
/// `div` is a live `Div` no one else touches during the call.
unsafe fn flip(div: usize, row: Row) {
    // SAFETY: the caller's `Div`.
    let style = FOUND
        .get()
        .and_then(|found: &'static Found| unsafe { base_of(div, found) });
    if let Some(s) = style {
        flip_style(&s, row);
    }
}

/// [`flip`] for a style already at hand.
fn flip_style(s: &Style, row: Row) {
    s.length(s.at.size[0], LENGTH_AUTO);
    s.set(s.at.display, DISPLAY_FLEX);
    s.set(s.at.flex_direction, FLEX_ROW);
    s.set(s.at.align_items, ALIGN_CENTER);
    s.length(s.at.gap[0], gpui_px(-2.0 * row.side()));
}

/// What each entry of the list at `rail` is: each opens with its kind.
///
/// # Safety
/// `rail` is the live list, on the UI thread inside its render.
unsafe fn kinds(rail: usize, folders: &Folders) -> Option<Vec<u32>> {
    // SAFETY: forwarded; every index is under the entries' own count.
    unsafe {
        let (entries, count) = vec_of(rail, folders.entries)?;
        Some(
            (0..count)
                .map(|index| {
                    ((entries + index * folders.entry_size) as *const u32).read_unaligned()
                })
                .collect(),
        )
    }
}

/// Whether entry `index` of the list at `rail` is a folder the user opened.
///
/// # Safety
/// As [`kinds`], with `folders.contains` the client's own function.
unsafe fn is_open(rail: usize, folders: &Folders, index: usize) -> bool {
    // SAFETY: forwarded.
    let Some((_, open)) = (unsafe { folder_of(rail, folders, index) }) else {
        return false;
    };
    // SAFETY: the client's `contains(&set, &id)`, on the thread that owns the set.
    unsafe {
        let contains = std::mem::transmute::<usize, ContainsFn>(folders.contains);
        contains(open.1, &raw const open.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A list's box of 72 at 125% zoom becomes a strip over the top or the bottom edge that begins
    /// one entry left of the window; one that is no pixel length, or no width the list has, is
    /// left alone.
    #[test]
    fn the_box_is_laid_over_an_edge_and_the_body_makes_room() {
        let at = crate::hooks::element_rules::layout::tests::offsets();
        for (bottom, edge, other) in [(false, 0, 2), (true, 2, 0)] {
            let mut bytes = [0xAAu8; 0x280];
            // SAFETY: the buffer above, as long as `at` says.
            let style = unsafe { Style::at(bytes.as_mut_ptr(), at) };
            style.length(at.size[0], gpui_px(90.0));
            let row = place_at(&style, 72.0, bottom);
            assert_eq!(
                row,
                Some(Row {
                    height: 90.0,
                    zoom: 1.25
                })
            );
            assert_eq!(row.unwrap_or_default().side(), 15.0);
            let read = |field| style.read::<u64>(field);
            assert_eq!(style.read::<u8>(at.position), Some(POSITION_ABSOLUTE));
            assert_eq!(read(at.inset[edge]), Some(gpui_px(-90.0)));
            assert_eq!(read(at.inset[3]), Some(gpui_px(-90.0)));
            assert_eq!(read(at.inset[other]), Some(0xAAAA_AAAA_AAAA_AAAA));
            assert_eq!(read(at.size[0]), Some(LENGTH_AUTO));
            assert_eq!(read(at.size[1]), Some(gpui_px(90.0)));
            // A theme's 12px of padding, written as rems, stays beside the row's room.
            style.put(at.padding[edge], [1, 0.75_f32.to_bits()]);
            make_room(&style, edge, row.unwrap_or_default());
            assert_eq!(read(at.padding[edge]), Some(gpui_px(105.0)));
        }
        for width in [
            fraction(1.0),
            gpui_px(f32::NAN),
            gpui_px(0.0),
            gpui_px(900.0),
        ] {
            let mut bytes = [0u8; 0x280];
            // SAFETY: as above.
            let style = unsafe { Style::at(bytes.as_mut_ptr(), at) };
            style.length(at.size[0], width);
            assert_eq!(place_at(&style, 72.0, false), None);
            assert_eq!(style.read::<u64>(at.size[0]), Some(width));
        }
    }

    /// A folder's column, its width and direction set by the client, becomes a row, and only the
    /// part placed out of the flow is spread under it.
    #[test]
    fn a_folders_parts_are_turned() {
        let at = crate::hooks::element_rules::layout::tests::offsets();
        let row = Row {
            height: 90.0,
            zoom: 1.25,
        };
        let mut bytes = [0xAAu8; 0x280];
        // SAFETY: the buffer above, as long as `at` says.
        let style = unsafe { Style::at(bytes.as_mut_ptr(), at) };
        style.length(at.size[0], gpui_px(90.0));
        style.set(at.flex_direction, 1);
        flip_style(&style, row);
        assert_eq!(style.read::<u64>(at.size[0]), Some(LENGTH_AUTO));
        assert_eq!(style.read::<u8>(at.display), Some(DISPLAY_FLEX));
        assert_eq!(style.read::<u8>(at.flex_direction), Some(FLEX_ROW));
        assert_eq!(style.read::<u8>(at.align_items), Some(ALIGN_CENTER));
        assert_eq!(style.read::<u64>(at.gap[0]), Some(gpui_px(-30.0)));

        let inset = |side: usize| style.read::<u64>(at.inset[side]);
        let was = inset(3);
        style.set(at.position, 0);
        spread(&style, row);
        assert_eq!(inset(3), was, "a part in the flow stays");
        style.set(at.position, POSITION_ABSOLUTE);
        spread(&style, row);
        assert_eq!([inset(1), inset(3)], [Some(gpui_px(15.0)); 2]);
    }

    #[test]
    fn the_line_stands_upright_and_its_entry_is_narrow() {
        let at = crate::hooks::element_rules::layout::tests::offsets();
        let row = Row {
            height: 72.0,
            zoom: 1.0,
        };
        let (mut line, mut entry) = ([0xAAu8; 0x280], [0xAAu8; 0x280]);
        // SAFETY: the buffers above, as long as `at` says.
        let (line, entry) = unsafe {
            (
                Style::at(line.as_mut_ptr(), at),
                Style::at(entry.as_mut_ptr(), at),
            )
        };
        line.length(at.size[0], gpui_px(32.0));
        line.length(at.size[1], gpui_px(1.0));
        entry.length(at.size[0], gpui_px(72.0));
        level(&entry, None, row);
        assert_eq!(entry.read::<u64>(at.padding[0]), Some(gpui_px(0.0)));
        assert_eq!(entry.read::<u64>(at.size[0]), Some(gpui_px(72.0)));

        let px = upright(&line);
        assert_eq!(px, Some(1.0));
        assert_eq!(line.read::<u64>(at.size[0]), Some(gpui_px(1.0)));
        assert_eq!(line.read::<u64>(at.size[1]), Some(gpui_px(32.0)));
        level(&entry, px, row);
        let width = 2.0 * row.side() + GAP + 1.0;
        assert_eq!(entry.read::<u64>(at.size[0]), Some(gpui_px(width)));
        assert_eq!(upright(&line), None, "one that stands is left alone");
    }

    #[test]
    fn badges_follow_their_servers() {
        let seen = |media| State {
            media,
            ..State::default()
        };
        let media = |states: &[State]| states.iter().map(|state| state.media).collect::<Vec<_>>();
        let gone = |gone: Vec<State>| {
            gone.into_iter()
                .map(|state| state.media)
                .filter(|&media| media != 0)
                .collect::<Vec<_>>()
        };
        // Home, a line, then servers. A message's entry comes in after Home.
        let mut states = [0, 0, 8, 16].map(seen).to_vec();
        let left = follow(&mut states, &[0, 1, 2, 2], &[0, 3, 1, 2, 2]);
        assert_eq!(media(&states), [0, 0, 0, 8, 16]);
        assert_eq!(gone(left), [0; 0]);
        // And goes again.
        let left = follow(&mut states, &[0, 3, 1, 2, 2], &[0, 1, 2, 2]);
        assert_eq!(media(&states), [0, 0, 8, 16]);
        assert_eq!(gone(left), [0; 0]);
        // A server left, which might be any of them.
        let left = follow(&mut states, &[0, 1, 2, 2], &[0, 1, 2]);
        assert_eq!(media(&states), [0, 0, 0]);
        assert_eq!(gone(left), [8, 16]);
    }

    #[test]
    fn a_marker_turns_to_the_rows_edge() {
        // The marker of the selected server whose box starts at 100, in a row from 30 down. Of its
        // 16 pixels 4 show.
        let at = Row {
            height: 72.0,
            zoom: 1.0,
        };
        let clip = [100.0, 46.0, 8.0, 40.0];
        let selected = [88.0, 46.0, 16.0, 40.0];
        assert_eq!(
            turned_in(at, selected, clip),
            Some([117.5, 95.0, 37.0, 5.0])
        );
        // The dot of unread news: round, on the same line.
        let dot = [88.0, 62.0, 16.0, 8.0];
        assert_eq!(turned_in(at, dot, clip), Some([133.5, 95.0, 5.0, 5.0]));
        // One of a server without any news, and an icon.
        assert_eq!(turned_in(at, [84.0, 62.0, 16.0, 8.0], clip), None);
        let row = [0.0, 30.0, 1280.0, 72.0];
        assert_eq!(turned_in(at, [116.0, 46.0, 40.0, 40.0], row), None);
        assert_eq!(turned_in(Row::default(), selected, clip), None);
    }

    /// The stub hands its caller's return address on and brings the original's answer back.
    #[test]
    fn the_width_stub_answers_for_the_original() {
        extern "C-unwind" fn wide() -> f32 {
            72.0
        }
        WIDTH.store(wide as *const () as usize, Ordering::Release);
        // SAFETY: the stub takes nothing and answers as `WidthFn` does.
        let stub = unsafe { std::mem::transmute::<unsafe extern "C" fn(), WidthFn>(width) };
        // SAFETY: as above; the row is off, so the original's answer comes back.
        assert_eq!(unsafe { stub() }, 72.0);
    }

    #[test]
    fn a_state_shares_its_media_once_per_drawing() {
        let strong = Box::new(AtomicUsize::new(1));
        let state = State {
            count: 2,
            marked: true,
            media: (&raw const *strong) as usize,
        };
        assert_eq!(state.share().arguments(), [2, 1, state.media]);
        assert_eq!(strong.load(Ordering::Relaxed), 2);
        assert_eq!(State::default().share(), State::default());
    }

    /// A list of a lone server, a closed folder's tile and another kind of entry, as the locator
    /// describes them.
    #[test]
    fn only_a_folders_entry_is_one() {
        const FOLDERS: Folders = Folders {
            entries: 0x08,
            entry_size: 16,
            tile_kind: 10,
            tile_index: 8,
            tiles: 0x20,
            tile_size: 24,
            servers: 0,
            folder_id: 16,
            open: 0x30,
            contains: 0,
        };
        let entries: [[usize; 2]; 4] = [[0, 0], [10, 0], [10, 1], [10, 2]];
        let tiles: [[usize; 3]; 2] = [[usize::MAX, 0, 5], [4, 0, 77]];
        let rail: [usize; 7] = [
            4,
            entries.as_ptr() as usize,
            4,
            2,
            tiles.as_ptr() as usize,
            2,
            0,
        ];
        let at = rail.as_ptr() as usize;
        // SAFETY: the arrays above, laid out as `FOLDERS` says.
        unsafe {
            assert_eq!(kinds(at, &FOLDERS), Some(vec![0, 10, 10, 10]));
            assert_eq!(folder_of(at, &FOLDERS, 0), None, "no tile");
            assert_eq!(folder_of(at, &FOLDERS, 1), None, "a lone server");
            let folder = folder_of(at, &FOLDERS, 2);
            assert_eq!(folder.map(|(_, (id, _))| id), Some(77));
            assert_eq!(folder_of(at, &FOLDERS, 3), None, "past the tiles");
            assert_eq!(folder_of(at, &FOLDERS, 4), None, "past the entries");
        }
    }

    /// Returned through `x8`, as an entry with its tooltip is.
    #[cfg(target_arch = "aarch64")]
    #[repr(C)]
    #[derive(Debug, PartialEq, Eq)]
    struct Made([usize; 8]);

    #[cfg(target_arch = "aarch64")]
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    extern "C-unwind" fn with_tooltip(
        a0: usize,
        a1: usize,
        a2: usize,
        a3: usize,
        a4: usize,
        a5: usize,
        a6: usize,
        a7: usize,
    ) -> Made {
        Made(std::hint::black_box([a0, a1, a2, a3, a4, a5, a6, a7]))
    }

    /// A server's own tooltip takes eight words and a slot: one more than `add_slotted` hands on.
    #[cfg(target_arch = "aarch64")]
    #[test]
    fn a_tooltip_with_eight_arguments_and_a_slot_goes_there_and_back() {
        type Plain =
            extern "C-unwind" fn(usize, usize, usize, usize, usize, usize, usize, usize) -> Made;
        let call = || std::hint::black_box(with_tooltip as Plain)(1, 2, 3, 4, 5, 6, 7, 8);
        static CALLS: AtomicUsize = AtomicUsize::new(0);
        #[allow(clippy::too_many_arguments)]
        unsafe extern "C-unwind" fn counted(
            out: usize,
            a0: usize,
            a1: usize,
            a2: usize,
            a3: usize,
            a4: usize,
            a5: usize,
            a6: usize,
            a7: usize,
            s0: usize,
            s1: usize,
            s2: usize,
            s3: usize,
            s4: usize,
            s5: usize,
            s6: usize,
        ) -> usize {
            CALLS.fetch_add(1, Ordering::Relaxed);
            // SAFETY: the row's detour, whose original the test stored.
            unsafe {
                tooltip_wide::<3>(
                    out, a0, a1, a2, a3, a4, a5, a6, a7, s0, s1, s2, s3, s4, s5, s6,
                )
            }
        }
        let mut set = crate::hook::HookSet::new();
        // SAFETY: a function of this test, with a detour of its arguments.
        let original = unsafe { add_wide(&mut set, with_tooltip as Plain as usize, counted) };
        TOOLTIPS[3].store(original.unwrap(), Ordering::Release);
        set.install_all().unwrap();
        assert_eq!(call(), Made([1, 2, 3, 4, 5, 6, 7, 8]));
        assert_eq!(CALLS.load(Ordering::Relaxed), 1);
        set.roll_back(0).unwrap();
        assert_eq!(call(), Made([1, 2, 3, 4, 5, 6, 7, 8]));
        assert_eq!(CALLS.load(Ordering::Relaxed), 1);
    }
}

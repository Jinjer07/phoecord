//! The server list in two or three columns (BetterFolders' `serverColumns`).
//!
//! The client's list stacks each entry by itself, so no style puts its entries side by side. As
//! with the server list in a row ([`crate::hooks::server_row`]), it stays: laid out where nothing
//! of it shows, as long as all of it, so it draws every entry. In front of it a `div` of PhoeCord's
//! wraps the entries into rows of [`columns`] and scrolls, each entry drawn once more by the
//! client's own drawer ([`crate::hooks::server_list`]), so clicks, menus, drags, folders and
//! badges are the client's own. The room comes from [`sidebar_widths`], as for BetterFolders'
//! column, which then lies right of the grid.
//!
//! The drawer takes an entry's voice and event badges as a reference to a view the list keeps per
//! server: [`saw`] keeps what the list hands it, a reference of its own on each, and the grid hands
//! each drawing one more. A state the list moved on from goes to the drawer once more, in a box
//! that shows nothing, so that its reference is taken back.
//!
//! What fails turns the grid off for the run ([`give_up`]): the list is back in one column with the
//! next frame.

use crate::hooks::element::{Builders, intern};
use crate::hooks::element_rules::layout::{Style, base_of, fraction, gpui_px, zoomed};
use crate::hooks::element_rules::{FOUND, refresh};
use crate::hooks::rail_parts::{Element, vec_of};
use crate::log::Logger;
use phoecord_sigs::locate::gpui_layout::StyleOffsets;
use phoecord_sigs::locate::server_row::Folders;
use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};

/// The id of the grid's box, for theme rules too.
pub const ID: &str = "phoecord-server-grid";
/// The most columns.
pub const MOST: u8 = 3;
/// As tall as the list is laid out unseen, so it draws every entry.
const LIST_PX: f32 = 100_000.0;
/// More entries than an account has servers: the list was not read right.
const ENTRIES: usize = 1 << 16;

const POSITION_ABSOLUTE: u8 = 1;
const DISPLAY_FLEX: u8 = 1;
const DISPLAY_NONE: u8 = 3;
const FLEX_ROW: u8 = 0;
const FLEX_WRAP: u8 = 1;
const OVERFLOW_HIDDEN: u8 = 2;
const OVERFLOW_SCROLL: u8 = 3;

/// The columns asked for, 1 while the grid is off.
static COLUMNS: AtomicU8 = AtomicU8::new(1);
/// Whether something failed: one column for the rest of the run.
static BROKEN: AtomicBool = AtomicBool::new(false);
/// Whether the drawer was seen with the arguments the grid hands it ([`saw`]).
static ARGS_SEEN: AtomicBool = AtomicBool::new(false);
/// The window the grid was last drawn in.
static WINDOW: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    /// Inside the drawer's call for an entry of the grid.
    static DRAWING: Cell<bool> = const { Cell::new(false) };
    /// What the list last handed its drawer for each entry.
    static STATES: RefCell<Vec<State>> = const { RefCell::new(Vec::new()) };
    /// What the entries were at the last render, which [`STATES`] goes by.
    static KINDS: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
    /// States the list moved on from: the next render has the drawer take their references.
    static SPENT: RefCell<Vec<State>> = const { RefCell::new(Vec::new()) };
}

/// What the list hands its drawer about an entry's badges.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct State {
    /// The number on the entry's badge.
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

/// Puts the list in `columns` columns from the next frame on, 1 for none.
pub fn set_columns(columns: u8) {
    COLUMNS.store(columns.clamp(1, MOST), Ordering::Release);
}

/// The columns the list is drawn in now.
pub fn columns() -> u8 {
    if BROKEN.load(Ordering::Relaxed) {
        1
    } else {
        COLUMNS.load(Ordering::Acquire)
    }
}

/// Turns the grid off for the rest of the run, with one line in the log.
pub fn give_up(why: &str) {
    if BROKEN.swap(true, Ordering::AcqRel) {
        return;
    }
    Logger::from_env().log(&format!(
        "server grid: off for this run ({why}); the server list is in one column"
    ));
    refresh::want();
}

/// Keeps what the list hands its drawer for entry `index`, for the grid. `window` is the argument
/// after the media state. Whether the grid has to be drawn anew.
pub fn saw(index: usize, count: usize, marked: usize, media: usize, window: usize) -> bool {
    let drawing = DRAWING.try_with(Cell::get).unwrap_or(true);
    if drawing || columns() < 2 || window == 0 || window != WINDOW.load(Ordering::Relaxed) {
        return false;
    }
    if !media.is_multiple_of(align_of::<usize>()) {
        return false;
    }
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

/// What each entry of the list at `rail` is: each opens with its kind.
///
/// # Safety
/// `rail` is the live list, on the UI thread inside its render.
unsafe fn kinds(rail: usize, folders: &Folders) -> Option<Vec<u32>> {
    // SAFETY: forwarded; every index is under the entries' own count.
    unsafe {
        let (entries, count) = vec_of(rail, folders.entries)?;
        (count <= ENTRIES).then(|| {
            (0..count)
                .map(|index| {
                    ((entries + index * folders.entry_size) as *const u32).read_unaligned()
                })
                .collect()
        })
    }
}

/// Moves `states` along with their entries when the list goes from the kinds `old` to `new`, and
/// hands back the ones left over. Entries keep their order within a kind; a kind that gained or
/// lost some starts over.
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

/// Draws entry `index` with a reference to `state`'s media state, which the drawer takes.
fn drawn(
    draw: &impl Fn(usize, [usize; 3]) -> Option<Element>,
    index: usize,
    state: State,
) -> Option<Element> {
    let outer = DRAWING.replace(true);
    let element = draw(index, state.arguments());
    DRAWING.set(outer);
    element
}

/// Puts the grid of the list's entries in place of the list's `Div` at `out`, inside the list's
/// render, a column `rail` pixels wide at 100% zoom. The list goes where nothing of it shows.
/// Whether the grid is in.
///
/// # Safety
/// `out` holds the render's finished `Div` of the list at `rail_at`, on the drawing thread; `draw`
/// runs the client's drawer with an entry's place and its three arguments, and hands back the
/// element it made.
pub unsafe fn wrap(
    builders: &Builders,
    folders: &Folders,
    out: usize,
    rail_at: usize,
    window: usize,
    rail: f32,
    draw: &impl Fn(usize, [usize; 3]) -> Option<Element>,
) -> bool {
    let columns = columns();
    if columns < 2 || out == 0 || rail_at == 0 {
        return false;
    }
    WINDOW.store(window, Ordering::Relaxed);
    if !ARGS_SEEN.load(Ordering::Acquire) {
        // The list draws its entries first, once.
        return false;
    }
    // SAFETY: forwarded from the caller's contract.
    let built = unsafe { build(builders, folders, out, rail_at, rail, columns, draw) };
    if built.is_none() {
        give_up("the grid could not be built");
    }
    built.is_some()
}

/// # Safety
/// As [`wrap`].
unsafe fn build(
    builders: &Builders,
    folders: &Folders,
    out: usize,
    rail_at: usize,
    rail: f32,
    columns: u8,
    draw: &impl Fn(usize, [usize; 3]) -> Option<Element>,
) -> Option<()> {
    let found = FOUND.get()?;
    let at: &'static StyleOffsets = &found.rules.style;
    let id = intern(ID)?;
    // SAFETY: the render's live list and its `Div`.
    let (kinds, list) = unsafe { (kinds(rail_at, folders)?, base_of(out, found)?) };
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
        let Some(element) = drawn(draw, index, state) else {
            continue;
        };
        let cell = |style: *mut u8| {
            // SAFETY: the fresh `div`'s own refinement.
            let s = unsafe { Style::at(style, at) };
            s.float(at.flex_shrink, 0.0);
            s.length(at.size[0], zoomed(rail));
        };
        // SAFETY: the client's builders, during its render; the element is used once.
        cells.push(unsafe { builders.framed(cell, None, &[element]) }?);
    }
    let wide = rail * f32::from(columns);
    let grid = |style: *mut u8| {
        // SAFETY: the fresh `div`'s own refinement.
        let s = unsafe { Style::at(style, at) };
        s.length(at.size[0], zoomed(wide));
        s.length(at.min_size[0], zoomed(wide));
        s.length(at.size[1], fraction(1.0));
        s.float(at.flex_shrink, 0.0);
        s.set(at.display, DISPLAY_FLEX);
        s.set(at.flex_direction, FLEX_ROW);
        s.set(at.flex_wrap, FLEX_WRAP);
        s.set(at.overflow_y, OVERFLOW_SCROLL);
    };
    // SAFETY: as above.
    let mut after = vec![unsafe { builders.framed(grid, Some(id), &cells) }?];
    // SAFETY: as above.
    after.extend(unsafe { empty_spent(builders, at, draw) });
    let background = list.read::<[u8; 0x48]>(at.background);
    // The frame clips the list there, but its entries still draw, for `saw`.
    list.set(at.position, POSITION_ABSOLUTE);
    list.length(at.inset[0], gpui_px(LIST_PX));
    list.length(at.inset[3], gpui_px(0.0));
    list.length(at.size[1], gpui_px(LIST_PX));
    let frame = |style: *mut u8| {
        // SAFETY: the fresh `div`'s own refinement.
        let s = unsafe { Style::at(style, at) };
        // As wide as the list's box: BetterFolders' column lies right of the grid in it.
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

/// Has the drawer take the references of the spent states, in a box that shows nothing.
///
/// # Safety
/// As [`wrap`].
unsafe fn empty_spent(
    builders: &Builders,
    at: &'static StyleOffsets,
    draw: &impl Fn(usize, [usize; 3]) -> Option<Element>,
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
        unsafe { Style::at(style, at) }.set(at.display, DISPLAY_NONE);
    };
    // SAFETY: the client's builders, during its render; each element is used once.
    unsafe { builders.framed(hide, None, &elements) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn badges_follow_their_entries_and_a_kind_that_changed_starts_over() {
        let state = |count| State {
            count,
            ..State::default()
        };
        let mut states = vec![state(1), state(2), state(3)];
        // A server came in before the others: the folder's badge moves along with it.
        let left = follow(&mut states, &[7, 9, 9], &[9, 7, 9, 9]);
        assert_eq!(
            states,
            [
                State::default(),
                state(1),
                State::default(),
                State::default()
            ]
        );
        assert_eq!(left, [State::default(), state(2), state(3)]);
        let mut states = vec![state(1), state(2)];
        let left = follow(&mut states, &[7, 9], &[7, 9]);
        assert_eq!(states, [state(1), state(2)]);
        assert!(left.iter().all(|left| *left == State::default()));
    }

    #[test]
    fn the_columns_are_one_to_three() {
        for (asked, got) in [(0, 1), (1, 1), (2, 2), (3, 3), (9, 3)] {
            set_columns(asked);
            assert_eq!(columns(), got);
        }
        set_columns(1);
    }
}

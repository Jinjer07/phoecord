//! What the hooks on the server list share: HorizontalServerList's ([`crate::hooks::server_row`],
//! x86-64 only) and BetterFolders' ([`crate::hooks::folder_column`], [`crate::hooks::server_grid`]).
//! The shapes of Discord's functions for an open folder, and where its list keeps the folders.

use crate::hook::{HookError, HookSet};
use crate::hooks::element::{ANY_ELEMENT_WORDS, Builders};
use crate::hooks::element_rules::FOUND;
use crate::hooks::element_rules::layout::Style;
use phoecord_sigs::locate::server_row::Folders;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

/// More entries or tiles than an account has servers: the list was not read right.
const MOST: usize = 1 << 16;

/// An `AnyElement`'s words.
pub type Element = [usize; ANY_ELEMENT_WORDS];

/// Prepares `detour` in `set` on a function of Discord's that returns a large value, both taken as
/// `(out, args..) -> out`; what calls the original that way. arm64 passes `out` in `x8`: there a
/// stub on either side moves it. Seven arguments at most follow `out`.
///
/// # Safety
/// `target` is the entry of such a function in this process and `detour` has its arguments.
pub(crate) unsafe fn add_slotted(
    set: &mut HookSet,
    target: usize,
    detour: usize,
) -> Result<usize, HookError> {
    #[cfg(target_os = "macos")]
    let detour = crate::macos::call::sret_entry(detour)?;
    // SAFETY: forwarded from the caller's contract.
    let hook = unsafe { set.add(target as *const (), detour as *const ()) }?;
    let original = hook.original() as usize;
    #[cfg(target_os = "macos")]
    let original = crate::macos::call::sret_thunk(original)?;
    Ok(original)
}

/// `fn(out, div, &Captures) -> out`, which sizes an open folder's servers.
pub(crate) type AreaFn = unsafe extern "C-unwind" fn(usize, usize, *const Captures) -> usize;
/// `fn(node, &Captures) -> node`, the same where an open folder's servers are a UI node (Canary
/// 2.0.102272 and later).
pub(crate) type AreaNodeFn = unsafe extern "C-unwind" fn(usize, *const Captures) -> usize;
/// `style_mut(&mut node) -> *mut StyleRefinement`, the call every node style setter starts with.
type StyleMutFn = unsafe extern "C-unwind" fn(*mut usize) -> *mut u8;
/// [`StyleMutFn`] of this process, 0 until [`set_style_mut`].
static STYLE_MUT: AtomicUsize = AtomicUsize::new(0);

/// Gives the row and BetterFolders the client's `style_mut`, for an area that is a node.
pub fn set_style_mut(at: usize) {
    STYLE_MUT.store(at, Ordering::Release);
}

/// Whether [`set_style_mut`] was given one.
pub fn has_style_mut() -> bool {
    STYLE_MUT.load(Ordering::Acquire) != 0
}

/// The style of the node `*node`, to change fields the client has set already.
///
/// # Safety
/// `node` is a live node handle the client is building, on its UI thread; the client's
/// `style_mut` may hand it back moved, so the caller goes on with `*node`. Nothing else touches the
/// style while the result is used.
pub(crate) unsafe fn node_style(node: &mut usize) -> Option<Style> {
    let (at, found) = (STYLE_MUT.load(Ordering::Acquire), FOUND.get()?);
    if at == 0 || *node == 0 {
        return None;
    }
    // SAFETY: the client's `style_mut`, with the caller's live handle.
    unsafe {
        let style = std::mem::transmute::<usize, StyleMutFn>(at)(node);
        (!style.is_null()).then(|| Style::at(style, &found.rules.style))
    }
}

/// `fn(out, id, open: bool, cx, window, config) -> out`, a folder's open transition.
pub(crate) type TransitionFn =
    unsafe extern "C-unwind" fn(usize, usize, usize, usize, usize, usize) -> usize;

/// `fn(&HashSet<u64>, &u64) -> bool`.
pub(crate) type ContainsFn = unsafe extern "C-unwind" fn(usize, *const u64) -> bool;

/// What the folder's closure takes by reference.
#[repr(C)]
pub(crate) struct Captures {
    sliding: *const u8,
    height: *const f32,
    progress: *const f32,
}

impl Captures {
    /// Those of a folder that does not slide.
    pub(crate) const fn rest() -> Captures {
        Captures {
            sliding: &0,
            height: &0.0,
            progress: &0.0,
        }
    }
}

/// Puts what a folder's transition returned, at `state`, at its end.
///
/// # Safety
/// `state` holds the transition's two progress values and then whether the folder is open.
pub(crate) unsafe fn settle(state: usize, open: bool) {
    let at = if open { 1.0_f32 } else { 0.0 };
    // SAFETY: as the caller promises.
    unsafe {
        (state as *mut f32).write_unaligned(at);
        ((state + 4) as *mut f32).write_unaligned(at);
        ((state + 8) as *mut u8).write(u8::from(open));
    }
}

/// The `Div` behind `element`, when it is one, by the client's `builders`.
///
/// # Safety
/// `element` is a live `AnyElement`, on the UI thread during a render or a layout.
pub(crate) unsafe fn div_in(builders: &Builders, element: &Element) -> Option<usize> {
    static SHAPE: OnceLock<Option<(usize, usize)>> = OnceLock::new();
    let found = FOUND.get()?;
    let (vtable, offset) = (*SHAPE.get_or_init(|| {
        let div = &found.rules.div;
        // SAFETY: the client's builders, on its UI thread during a draw.
        unsafe { builders.div_shape(div.interactivity, div.size) }
    }))?;
    let [_, data, held, _] = *element;
    (held == vtable && data != 0).then(|| data + offset)
}

/// The data and count of the `Vec` whose pointer is at `base + field`, its capacity before it and
/// its count after, when that is plausible.
///
/// # Safety
/// `base` is live and holds such a `Vec` there.
pub(crate) unsafe fn vec_of(base: usize, field: isize) -> Option<(usize, usize)> {
    let at = base.checked_add_signed(field)?;
    // SAFETY: as the caller promises.
    let [cap, ptr, len] = unsafe { ((at - 8) as *const [usize; 3]).read_unaligned() };
    (ptr != 0 && ptr.is_multiple_of(8) && len <= cap && len <= MOST).then_some((ptr, len))
}

/// The tile entry `index` draws when it is a folder's, with the folder's id and where the set of
/// open ones is.
///
/// # Safety
/// `rail` is live and laid out as `folders` says.
pub(crate) unsafe fn folder_of(
    rail: usize,
    folders: &Folders,
    index: usize,
) -> Option<(usize, (u64, usize))> {
    /// A tile's servers' capacity for a lone server, and for no tile at all.
    const LONE: usize = usize::MAX;
    const NO_TILE: usize = usize::MAX - 1;
    // SAFETY: as the caller promises; every read is bounded by the vectors' own counts.
    unsafe {
        let (entries, count) = vec_of(rail, folders.entries)?;
        if index >= count {
            return None;
        }
        let entry = entries + index * folders.entry_size;
        if (entry as *const u32).read_unaligned() != folders.tile_kind {
            return None;
        }
        let at = entry.checked_add_signed(folders.tile_index)? as *const usize;
        let (tiles, count) = vec_of(rail, folders.tiles)?;
        let at = at.read_unaligned();
        if at >= count {
            return None;
        }
        let tile = tiles + at * folders.tile_size;
        let servers = tile.checked_add_signed(folders.servers)? as *const usize;
        if matches!(servers.read_unaligned(), LONE | NO_TILE) {
            return None;
        }
        let id = tile.checked_add_signed(folders.folder_id)? as *const u64;
        Some((
            tile,
            (id.read_unaligned(), rail.checked_add_signed(folders.open)?),
        ))
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    /// Returned through `x8`, as an `AnyElement` is.
    #[repr(C)]
    #[derive(Debug, PartialEq, Eq)]
    struct Made([usize; 4]);

    /// As many arguments as the drawer of the list's entries takes.
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    extern "C-unwind" fn drawer(
        rail: usize,
        index: usize,
        count: usize,
        marked: usize,
        media: usize,
        window: usize,
        cx: usize,
    ) -> Made {
        Made([
            rail + 10 * index,
            count + 10 * marked,
            media + 10 * window,
            std::hint::black_box(cx),
        ])
    }

    type Slotted = unsafe extern "C-unwind" fn(
        usize,
        usize,
        usize,
        usize,
        usize,
        usize,
        usize,
        usize,
    ) -> usize;
    static ORIGINAL: AtomicUsize = AtomicUsize::new(0);

    #[allow(clippy::too_many_arguments)]
    unsafe extern "C-unwind" fn detour(
        out: usize,
        rail: usize,
        index: usize,
        a3: usize,
        a4: usize,
        a5: usize,
        a6: usize,
        a7: usize,
    ) -> usize {
        // SAFETY: the test stored the original before it installed the detour, and `out` is the
        // caller's slot.
        unsafe {
            let original: Slotted = std::mem::transmute(ORIGINAL.load(Ordering::Acquire));
            let returned = original(out, rail, index, a3, a4, a5, a6, a7);
            assert_eq!(returned, out);
            (*(returned as *mut Made)).0[3] += 100;
            returned
        }
    }

    #[test]
    fn a_drawer_with_seven_arguments_and_a_slot_goes_there_and_back() {
        type Plain = extern "C-unwind" fn(usize, usize, usize, usize, usize, usize, usize) -> Made;
        let call = || std::hint::black_box(drawer as Plain);
        assert_eq!(call()(1, 2, 3, 4, 5, 6, 7), Made([21, 43, 65, 7]));
        let mut set = HookSet::new();
        // SAFETY: a function of this test, with a detour of its arguments.
        let original = unsafe {
            add_slotted(
                &mut set,
                drawer as Plain as usize,
                detour as Slotted as usize,
            )
        };
        ORIGINAL.store(original.unwrap(), Ordering::Release);
        set.install_all().unwrap();
        assert_eq!(call()(1, 2, 3, 4, 5, 6, 7), Made([21, 43, 65, 107]));
        set.roll_back(0).unwrap();
        assert_eq!(call()(1, 2, 3, 4, 5, 6, 7), Made([21, 43, 65, 7]));
    }
}

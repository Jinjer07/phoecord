//! NoMosaic (task 2.4.15): a message's pictures and videos one under another, each at its own
//! size, instead of the client's grid.
//!
//! The client builds a message's media with one function, `mosaic(this, model, cx) -> *Div`
//! (`phoecord_sigs::locate::mosaic`, structural): one item takes a path of its own at the item's
//! natural size, two or more are laid out as grid rows. The detour calls the original once per
//! item with the model's item list narrowed to that item (pointer moved, count 1), so every item
//! takes the one-item path, and adds each result after the first to the first one's column with
//! the client's own `child`. The model's pointer and count are put back before the detour
//! returns. A model of fewer than two items, or of more than [`MOST`], goes to the original as it
//! is.
//!
//! The original also adds the message's other files under its pictures. Where the locator names
//! their count (macOS), it is 0 for every call but the last, so they come once, under the last
//! picture. The notice of a clip, which it adds last, is still made by every call: the flag that
//! turns it off is one the pictures read too.
//!
//! On macOS arm64 the function takes the same three pointers and returns the element in `x0`, so
//! the detour needs no stub. It stays out there until a live test (`skip::not_run_on_mac`).
//!
//! Off until `[plugins.no_mosaic] enabled = true`. Read when the client starts: a change needs a
//! client restart.

use phoecord_transport::config::Config;

/// The plugin's table in `config.toml`.
pub const ID: &str = "no_mosaic";

/// The most items a mosaic may have for the detour to split it; a larger count is not a real
/// message's (Discord allows 10 attachments) and goes to the original untouched.
pub const MOST: usize = 50;

/// Whether the user switched it on.
pub fn wanted(cfg: &Config) -> bool {
    cfg.is_enabled(ID)
}

/// One element per item, the first one's column holding the rest: `one(i)` builds item `i`'s
/// element (`None` when the client makes none), `child(parent, element)` adds an element to a
/// parent and answers the parent. `None` when no item has an element.
pub fn split<E>(
    len: usize,
    mut one: impl FnMut(usize) -> Option<E>,
    mut child: impl FnMut(E, E) -> E,
) -> Option<E> {
    let mut column = None;
    for i in 0..len {
        let Some(element) = one(i) else {
            continue;
        };
        column = Some(match column {
            None => element,
            Some(parent) => child(parent, element),
        });
    }
    column
}

/// Whether a model of `len` items is split.
pub fn splits(len: usize) -> bool {
    (2..=MOST).contains(&len)
}

#[cfg(any(
    all(windows, target_arch = "x86_64"),
    all(native_hooks, target_os = "macos")
))]
pub use install::{Layout, prepare};

#[cfg(any(
    all(windows, target_arch = "x86_64"),
    all(native_hooks, target_os = "macos")
))]
mod install {
    use super::{split, splits};
    use crate::hook::{HookError, HookSet};
    use std::sync::OnceLock;

    /// `mosaic(this, model, cx) -> *mut Div` (null for no element).
    type MosaicFn = unsafe extern "C" fn(*mut u8, *mut u8, *mut u8) -> *mut u8;
    /// `child(parent: *mut Div, child: *mut Div) -> *mut Div`.
    type ChildFn = unsafe extern "C" fn(*mut u8, *mut u8) -> *mut u8;

    /// Where the model keeps its items, from the locator.
    #[derive(Clone, Copy, Debug)]
    pub struct Layout {
        pub items_ptr: usize,
        pub items_len: usize,
        pub stride: usize,
        /// The count of the files under the pictures, where the locator reads it.
        pub files_len: Option<usize>,
    }

    struct State {
        original: MosaicFn,
        child: ChildFn,
        layout: Layout,
    }

    static STATE: OnceLock<State> = OnceLock::new();

    /// Prepares NoMosaic's detour over `mosaic` at `target`.
    ///
    /// # Safety
    /// `target` and `child` must be the mosaic function and its child function the structural
    /// locator found in this image, and `layout` what it read for them.
    pub unsafe fn prepare(
        set: &mut HookSet,
        target: usize,
        child: usize,
        layout: Layout,
    ) -> Result<(), HookError> {
        // SAFETY: forwarded from the caller's contract; `no_mosaic` has the signature and ABI of
        // the function it replaces.
        let hook = unsafe { set.add(target as *const (), no_mosaic as MosaicFn as *const ()) }?;
        // SAFETY: the trampoline runs the original with its signature; `child` is the client's
        // function of `ChildFn`'s signature (the caller's contract).
        let state = unsafe {
            State {
                original: std::mem::transmute::<*const (), MosaicFn>(hook.original()),
                child: std::mem::transmute::<usize, ChildFn>(child),
                layout,
            }
        };
        // A second `prepare` keeps the first state: the hook set holds one detour per target.
        let _ = STATE.set(state);
        Ok(())
    }

    /// The detour: the original once per item (see the module docs).
    unsafe extern "C" fn no_mosaic(this: *mut u8, model: *mut u8, cx: *mut u8) -> *mut u8 {
        let Some(state) = STATE.get() else {
            // Not reachable: the detour is installed after the state is set. Without the
            // original there is nothing to call, so no element.
            return std::ptr::null_mut();
        };
        if model.is_null() {
            // SAFETY: the original with the client's own arguments.
            return unsafe { (state.original)(this, model, cx) };
        }
        let l = state.layout;
        // SAFETY: `model` is the client's mosaic model, which holds its items' pointer and count
        // at the offsets its own code reads (the locator's `items_ptr`, `items_len`).
        let (ptr_at, len_at) = unsafe {
            (
                model.add(l.items_ptr).cast::<usize>(),
                model.add(l.items_len).cast::<usize>(),
            )
        };
        // SAFETY: as above; both fields are aligned words of the model.
        let (items, len) = unsafe { (ptr_at.read(), len_at.read()) };
        if items == 0 || !splits(len) {
            // SAFETY: the original with the client's own arguments.
            return unsafe { (state.original)(this, model, cx) };
        }
        // SAFETY: as above, for the count of the model's files.
        let files_at = l
            .files_len
            .map(|at| unsafe { model.add(at).cast::<usize>() });
        // SAFETY: as above.
        let files = files_at.map_or(0, |at| unsafe { at.read() });
        let out = split(
            len,
            |i| {
                // SAFETY: `i < len`, so item `i` is inside the client's item list; the model is
                // the client's own, on its UI thread, and is put back below before returning.
                let element = unsafe {
                    ptr_at.write(items.wrapping_add(i.wrapping_mul(l.stride)));
                    len_at.write(1);
                    if let Some(at) = files_at {
                        at.write(if i + 1 == len { files } else { 0 });
                    }
                    (state.original)(this, model, cx)
                };
                (!element.is_null()).then_some(element)
            },
            // SAFETY: both are elements the client's mosaic function just made, each owned here
            // once; `child` takes the second and answers the first.
            |parent, element| unsafe { (state.child)(parent, element) },
        );
        // SAFETY: the model's own words, as read above; the last call left the files' count as it
        // was.
        unsafe {
            ptr_at.write(items);
            len_at.write(len);
        }
        out.unwrap_or(std::ptr::null_mut())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_item_once_and_the_rest_under_the_first() {
        let mut built = Vec::new();
        let mut added = Vec::new();
        let out = split(
            3,
            |i| {
                built.push(i);
                Some(i * 10)
            },
            |parent, element| {
                added.push((parent, element));
                parent
            },
        );
        assert_eq!(out, Some(0));
        assert_eq!(built, [0, 1, 2]);
        assert_eq!(added, [(0, 10), (0, 20)]);
    }

    #[test]
    fn items_without_an_element_are_skipped() {
        let mut added = Vec::new();
        let out = split(
            4,
            |i| (i % 2 == 1).then_some(i),
            |parent, element| {
                added.push((parent, element));
                parent
            },
        );
        assert_eq!(out, Some(1));
        assert_eq!(added, [(1, 3)]);
        assert_eq!(split(2, |_| None::<u8>, |p, _| p), None);
    }

    #[test]
    fn only_real_multi_item_mosaics_are_split() {
        assert!(!splits(0));
        assert!(!splits(1));
        assert!(splits(2));
        assert!(splits(10));
        assert!(splits(MOST));
        assert!(!splits(MOST + 1));
    }

    /// The mosaic model as the arm64 client lays it out: the pictures, then the files.
    #[cfg(target_os = "macos")]
    #[repr(C)]
    struct Model {
        items: (usize, *const Item, usize),
        files: (usize, *const u8, usize),
    }

    #[cfg(target_os = "macos")]
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Item {
        id: usize,
        rest: [u8; 0x128],
    }

    /// An element: what it shows, in order. A picture is its id, a grid 1000 and the count.
    #[cfg(target_os = "macos")]
    type Shown = Vec<usize>;

    /// The client's function: no element for an empty model, one picture by itself, more as a
    /// grid, and the files (7) after them.
    #[cfg(target_os = "macos")]
    #[inline(never)]
    extern "C" fn mosaic(this: *mut u8, model: *mut u8, cx: *mut u8) -> *mut u8 {
        assert_eq!((this as usize, cx as usize), (0x11, 0x33));
        // SAFETY: the test below passes its own `Model`, with `len` items behind the pointer.
        let (model, items) = unsafe {
            let model = &*model.cast::<Model>();
            (
                model,
                std::slice::from_raw_parts(model.items.1, model.items.2),
            )
        };
        let mut shown = match items {
            [] => return std::ptr::null_mut(),
            [one] => vec![one.id],
            more => vec![1000 + more.len()],
        };
        shown.extend(std::iter::repeat_n(7, model.files.2));
        Box::into_raw(Box::new(std::hint::black_box(shown))).cast()
    }

    #[cfg(target_os = "macos")]
    #[inline(never)]
    extern "C" fn child(parent: *mut u8, child: *mut u8) -> *mut u8 {
        // SAFETY: both were made by `mosaic` above, and `child` is not used again.
        unsafe {
            let more = Box::from_raw(child.cast::<Shown>());
            (*parent.cast::<Shown>()).extend(*more);
        }
        parent
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_macos_mosaic_becomes_a_column_with_its_files_once_at_the_end() {
        type Build = extern "C" fn(*mut u8, *mut u8, *mut u8) -> *mut u8;
        let layout = Layout {
            items_ptr: std::mem::offset_of!(Model, items) + 8,
            items_len: std::mem::offset_of!(Model, items) + 16,
            stride: size_of::<Item>(),
            files_len: Some(std::mem::offset_of!(Model, files) + 16),
        };
        let mut set = crate::hook::HookSet::new();
        // SAFETY: the stand-ins above have the client functions' arm64 shape and this layout.
        set.install_new(|set| unsafe {
            prepare(
                set,
                mosaic as Build as usize,
                child as extern "C" fn(*mut u8, *mut u8) -> *mut u8 as usize,
                layout,
            )
        })
        .unwrap();
        let items: Vec<Item> = (0..=MOST)
            .map(|i| Item {
                id: 100 + i,
                rest: [0xEE; 0x128],
            })
            .collect();
        let shown = |count: usize, files: usize| {
            let mut model = Model {
                items: (77, items.as_ptr(), count),
                files: (88, std::ptr::null(), files),
            };
            // Called through a pointer the optimizer does not follow, as the client's code would.
            let made = std::hint::black_box(mosaic as Build)(
                0x11 as *mut u8,
                (&raw mut model).cast(),
                0x33 as *mut u8,
            );
            assert_eq!(model.items, (77, items.as_ptr(), count), "put back");
            assert_eq!(model.files, (88, std::ptr::null(), files), "put back");
            // SAFETY: `mosaic` made the box, and nothing else frees it.
            (!made.is_null()).then(|| *unsafe { Box::from_raw(made.cast::<Shown>()) })
        };
        assert_eq!(shown(3, 2), Some(vec![100, 101, 102, 7, 7]));
        assert_eq!(shown(2, 0), Some(vec![100, 101]));
        assert_eq!(shown(1, 1), Some(vec![100, 7]));
        assert_eq!(shown(0, 0), None);
        assert_eq!(
            shown(MOST + 1, 1),
            Some(vec![1000 + MOST + 1, 7]),
            "too many"
        );
    }

    #[test]
    fn off_by_default() {
        assert!(!wanted(&Config::default()));
    }
}

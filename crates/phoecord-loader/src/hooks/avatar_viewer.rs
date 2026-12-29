//! ViewIcons' copy and save of an avatar opened in the client's media viewer (P.1).
//!
//! Third-party code (EUPL-1.2): see LICENSES/.
//! (Author of the reference mod plugin: acasamit.)
//!
//! The client builds the `ViewerStart` an avatar opens with copying and saving turned off and
//! the viewer's options hidden, where an attachment has them on. One function builds it
//! (`phoecord_sigs::locate::media_viewer`, structural: `fn(out: &mut ViewerStart, url, len,
//! animated, options) -> out`, the return slot first). The detour calls the original, and once
//! it has returned turns the flags the locator read around: the start's `hide_media_options`
//! off, the one item's `can_copy_image` and `can_save` on. The viewer's own menu and buttons
//! then offer what they do for an attachment, and saving goes through the client's own save
//! (the Downloads folder), as PhoeCord adds no path of its own.
//!
//! BetterRoleContext opens a role's picture in the same viewer ([`show`]): it asks the client for
//! the signed-in user's avatar, and the detour hands the original the picture's link instead.
//!
//! Off until `[plugins.view_icons] enabled = true` (or BetterRoleContext is on); read when the client starts, so a change
//! needs a client restart. Windows x86-64; macOS on arm64 (#1657), without BetterRoleContext's
//! part, as the client's opener is not located there. Any miss (the locator, the hook) is a line in `loader.log` and
//! leaves the client's viewer as it is.

use phoecord_transport::config::Config;

/// The plugin whose switch turns this on.
pub const ID: &str = "view_icons";

/// Whether the user switched ViewIcons on.
pub fn wanted(cfg: &Config) -> bool {
    cfg.is_enabled(ID)
}

/// Where `ViewerStart` and its item keep what the hook changes, from the locator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    /// Where `ViewerStart` keeps the pointer to its items.
    pub items: isize,
    /// `ViewerStart::hide_media_options`.
    pub hide_options: isize,
    /// `ViewerItem::can_copy_image`.
    pub copy: isize,
    /// `ViewerItem::can_save`.
    pub save: isize,
    /// The width and the height the item is drawn at, two `u32`; `None` when not found.
    pub size: Option<isize>,
}

/// Shows the viewer's options and lets the avatar be copied and saved.
///
/// # Safety
///
/// `start` must be a live `ViewerStart` laid out as `layout` says: a byte at `hide_options`,
/// and at `items` the pointer of the `Vec` holding its one item (null while it has none), which
/// has bytes at `copy` and `save`. All of it must be writable.
pub unsafe fn open_up(start: *mut u8, layout: Layout) {
    // SAFETY: the caller's contract. The flags are `bool`s, so 0 and 1 are valid values, and
    // the items pointer is read unaligned in case the field is not word aligned.
    unsafe {
        start.offset(layout.hide_options).write(0);
        let item = start
            .offset(layout.items)
            .cast::<*mut u8>()
            .read_unaligned();
        if !item.is_null() {
            item.offset(layout.copy).write(1);
            item.offset(layout.save).write(1);
        }
    }
}

/// Draws the start's one item `side` pixels wide and high. Nothing is written over a size that is
/// not a square of the client's (at most 1024).
///
/// # Safety
///
/// As [`open_up`], with two `u32` at `layout.size` in the item.
pub unsafe fn draw_at(start: *mut u8, layout: Layout, side: u32) {
    let Some(size) = layout.size else { return };
    // SAFETY: the caller's contract; read and written unaligned, as the fields' alignment is not
    // known.
    unsafe {
        let item = start
            .offset(layout.items)
            .cast::<*mut u8>()
            .read_unaligned();
        if item.is_null() {
            return;
        }
        let at = item.offset(size).cast::<[u32; 2]>();
        let [width, height] = at.read_unaligned();
        if width == height && width <= 1024 {
            at.write_unaligned([side; 2]);
        }
    }
}

#[cfg(all(windows, target_arch = "x86_64"))]
pub use install::show;

#[cfg(any(
    all(windows, target_arch = "x86_64"),
    all(native_hooks, target_os = "macos")
))]
pub use install::prepare;

#[cfg(any(
    all(windows, target_arch = "x86_64"),
    all(native_hooks, target_os = "macos")
))]
mod install {
    use super::{Layout, draw_at, open_up};
    use crate::hook::{HookError, HookSet};
    use std::cell::RefCell;
    use std::sync::OnceLock;

    /// `build(out, url, len, animated, options) -> out`, Win64. The small arguments ride in
    /// whole registers or stack slots, so they pass through as words. arm64 takes `out` in `x8`:
    /// the stubs of `macos::call` give and take this shape.
    type BuildFn = unsafe extern "C" fn(*mut u8, usize, usize, usize, usize) -> *mut u8;

    /// `open(user, in_server, server, window, app)`.
    #[cfg(windows)]
    type OpenFn = unsafe extern "C-unwind" fn(u64, usize, u64, usize, usize);

    struct State {
        original: BuildFn,
        layout: Layout,
        /// ViewIcons is on: an avatar can be copied and saved.
        unlock: bool,
        /// The client's function that opens the viewer with an avatar.
        #[cfg_attr(not(windows), allow(dead_code))]
        open: Option<usize>,
    }

    thread_local! {
        /// The picture [`show`] is opening instead of an avatar, and its side.
        static PICTURE: RefCell<Option<(String, u32)>> = const { RefCell::new(None) };
    }

    static STATE: OnceLock<State> = OnceLock::new();

    /// Prepares the detour over the avatar viewer's builder at `target`.
    ///
    /// # Safety
    /// `target` must be the builder the structural locator found in this image, and `layout`
    /// what it read for the `ViewerStart` it builds; `open`, the opener it found.
    pub unsafe fn prepare(
        set: &mut HookSet,
        target: usize,
        layout: Layout,
        unlock: bool,
        open: Option<usize>,
    ) -> Result<(), HookError> {
        let detour = build as BuildFn as *const () as usize;
        #[cfg(target_os = "macos")]
        let detour = crate::macos::call::sret_entry(detour).map_err(HookError::from)?;
        // SAFETY: forwarded from the caller's contract; `build` has the signature of the function
        // it replaces, and on macOS the stub gives it that function's ABI.
        let hook = unsafe { set.add(target as *const (), detour as *const ()) }?;
        let original = hook.original() as usize;
        #[cfg(target_os = "macos")]
        let original = crate::macos::call::sret_thunk(original).map_err(HookError::from)?;
        // SAFETY: the trampoline runs the original with its signature.
        let original = unsafe { std::mem::transmute::<usize, BuildFn>(original) };
        // A second `prepare` keeps the first state: the hook set holds one detour per target.
        let _ = STATE.set(State {
            original,
            layout,
            unlock,
            open,
        });
        Ok(())
    }

    /// Opens the client's viewer with the picture at `url`, drawn `side` pixels wide and high.
    /// `me` is the signed-in user, whose avatar the client is asked for. `false`, and nothing
    /// opened, when that is not possible on this build.
    ///
    /// # Safety
    /// On the client's UI thread, in a click; `window` and `app` are its `&mut Window` and
    /// `&mut App`.
    #[cfg(windows)]
    pub unsafe fn show(url: &str, side: u32, me: u64, window: usize, app: usize) -> bool {
        let Some(open) = STATE.get().and_then(|state| state.open) else {
            return false;
        };
        PICTURE.set(Some((url.to_owned(), side)));
        // SAFETY: the locator matched the function by how it uses these arguments; the rest is
        // the caller's contract.
        unsafe {
            let open: OpenFn = std::mem::transmute(open);
            open(me, 0, 0, window, app);
        }
        // Still there when the client made no start, so it opened nothing.
        PICTURE.take().is_none()
    }

    /// The detour: the original, then the flags turned around (see the module docs).
    unsafe extern "C" fn build(
        out: *mut u8,
        url: usize,
        len: usize,
        animated: usize,
        options: usize,
    ) -> *mut u8 {
        let Some(state) = STATE.get() else {
            // Not reachable: the detour is installed after the state is set. Without the
            // original there is nothing to call, so no start.
            return std::ptr::null_mut();
        };
        let picture = PICTURE.take();
        let (url, len, animated) = match &picture {
            Some((link, _)) => (link.as_ptr() as usize, link.len(), 0),
            None => (url, len, animated),
        };
        // SAFETY: the original with the client's own arguments, or with a link that outlives the
        // call, which copies it.
        let returned = unsafe { (state.original)(out, url, len, animated, options) };
        if let Some((_, side)) = &picture
            && !returned.is_null()
        {
            // SAFETY: as below.
            unsafe { draw_at(returned, state.layout, *side) };
        }
        if !returned.is_null() && (state.unlock || picture.is_some()) {
            // SAFETY: `returned` is the `ViewerStart` the builder just wrote into `out`, whose
            // one item it allocated, at the offsets the locator read from the builder's stores.
            unsafe { open_up(returned, state.layout) };
        }
        returned
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAYOUT: Layout = Layout {
        items: 0x10,
        hide_options: 0x31,
        copy: 0x21,
        save: 0x22,
        size: Some(0x24),
    };

    /// A `ViewerStart` whose items pointer holds `item`, and every flag as the client builds an
    /// avatar's: options hidden, nothing copied or saved.
    fn start(item: *mut u8) -> Vec<u8> {
        let mut start = vec![0u8; 0x40];
        start[0x10..0x18].copy_from_slice(&(item as usize).to_ne_bytes());
        start[0x31] = 1;
        start
    }

    #[test]
    fn avatars_get_the_options_copy_and_save() {
        let mut item = vec![0u8; 0x30];
        item[0x20] = 1; // `can_zoom` stays
        let mut start = start(item.as_mut_ptr());
        // SAFETY: `start` and `item` are writable buffers laid out as `LAYOUT` says.
        unsafe { open_up(start.as_mut_ptr(), LAYOUT) };
        assert_eq!(start[0x31], 0, "the options are shown");
        assert_eq!(item[0x20], 1, "the byte before the flags is not touched");
        assert_eq!(item[0x21], 1, "copy is on");
        assert_eq!(item[0x22], 1, "save is on");
        assert_eq!(item[0x23], 0, "the byte after the flags is not touched");
    }

    #[test]
    fn no_item_still_shows_the_options_and_writes_nowhere_else() {
        let mut start = start(std::ptr::null_mut());
        let before = start.clone();
        // SAFETY: as above, with no item.
        unsafe { open_up(start.as_mut_ptr(), LAYOUT) };
        assert_eq!(start[0x31], 0);
        start[0x31] = 1;
        assert_eq!(start, before, "only the options flag changed");
    }

    #[test]
    fn a_picture_is_drawn_at_its_own_size() {
        let size = |item: &[u8]| item[0x24..0x2c].to_vec();
        for (was, now) in [([1024u32; 2], [128u32; 2]), ([0, 1 << 20], [0, 1 << 20])] {
            let mut item = vec![0u8; 0x30];
            item[0x24..0x28].copy_from_slice(&was[0].to_ne_bytes());
            item[0x28..0x2c].copy_from_slice(&was[1].to_ne_bytes());
            let mut start = start(item.as_mut_ptr());
            // SAFETY: `start` and `item` are writable buffers laid out as `LAYOUT` says.
            unsafe { draw_at(start.as_mut_ptr(), LAYOUT, 128) };
            let want: Vec<u8> = now.iter().flat_map(|v| v.to_ne_bytes()).collect();
            assert_eq!(size(&item), want);
        }
    }

    /// A `ViewerStart` as arm64 returns it, through `x8`, with the item behind its pointer.
    #[cfg(target_os = "macos")]
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Start {
        capacity: usize,
        item: *mut [u8; 0x30],
        len: usize,
        given: [usize; 4],
        flags: [u8; 8],
    }

    #[cfg(target_os = "macos")]
    #[inline(never)]
    extern "C-unwind" fn build(url: usize, len: usize, animated: usize, options: usize) -> Start {
        let mut item = [0u8; 0x30];
        item[0x20] = 1;
        Start {
            capacity: 1,
            item: Box::into_raw(Box::new(std::hint::black_box(item))),
            len: 1,
            given: [url, len, animated, options],
            flags: [0, 1, 0, 9, 9, 9, 9, 9],
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_macos_avatar_can_be_copied_and_saved() {
        type Build = extern "C-unwind" fn(usize, usize, usize, usize) -> Start;
        let flags = std::mem::offset_of!(Start, flags) as isize;
        let layout = Layout {
            items: std::mem::offset_of!(Start, item) as isize,
            hide_options: flags + 1,
            copy: 0x21,
            save: 0x22,
            size: None,
        };
        let mut set = crate::hook::HookSet::new();
        // SAFETY: the stand-in above has the builder's arm64 shape and this layout.
        set.install_new(|set| unsafe { prepare(set, build as Build as usize, layout, true, None) })
            .unwrap();
        // Called through a pointer the optimizer does not follow, as the client's code would.
        let made = std::hint::black_box(build as Build)(11, 12, 1, 14);
        assert_eq!((made.capacity, made.len), (1, 1));
        assert_eq!(made.given, [11, 12, 1, 14]);
        assert_eq!(
            made.flags,
            [0, 0, 0, 9, 9, 9, 9, 9],
            "the options are shown"
        );
        // SAFETY: the stand-in made the box, and nothing else frees it.
        let item = unsafe { Box::from_raw(made.item) };
        assert_eq!(item[0x20..0x24], [1, 1, 1, 0], "copy and save are on");
    }

    #[test]
    fn off_by_default() {
        assert!(!wanted(&Config::default()));
    }

    #[test]
    fn on_when_the_plugin_is_enabled() {
        let mut cfg = Config::default();
        cfg.set_enabled(ID, true).unwrap();
        assert!(wanted(&cfg));
    }
}

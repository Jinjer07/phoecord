//! Images for the client's node trees (as opposed to `element::Builders`' GPUI
//! children). Let the client allocate and own the URL, the image and the node.

use phoecord_sigs::locate::reaction_nodes::{IMAGE_BYTES, NodeImage};
use std::mem::MaybeUninit;

// Both native values are word-aligned. A constructor may leave padding uninitialized.
type Text = [MaybeUninit<usize>; 3];
type Leaf = [MaybeUninit<usize>; IMAGE_BYTES / 8];
#[cfg(not(target_os = "macos"))]
type StringNew = unsafe extern "C-unwind" fn(*mut Text, *const u8, usize) -> *mut Text;
#[cfg(not(target_os = "macos"))]
type ImageNew = unsafe extern "C-unwind" fn(*mut Leaf, *mut Text, f32, u8) -> *mut Leaf;
// On arm64 both return through `x8`, as a C function does with a struct over two words.
#[cfg(target_os = "macos")]
#[repr(C)]
struct NewText(Text);
#[cfg(target_os = "macos")]
#[repr(C)]
struct NewLeaf(Leaf);
#[cfg(target_os = "macos")]
type StringNew = unsafe extern "C-unwind" fn(*const u8, usize) -> NewText;
#[cfg(target_os = "macos")]
type ImageNew = unsafe extern "C-unwind" fn(*mut Text, f32, u8) -> NewLeaf;
type ImagePush = unsafe extern "C-unwind" fn(usize, *mut Leaf) -> usize;

pub struct Images {
    string: StringNew,
    new: ImageNew,
    push: ImagePush,
}

impl Images {
    /// # Safety
    /// `image` must come from the node image locator for this running module.
    pub unsafe fn at(base: usize, image: NodeImage) -> Self {
        // SAFETY: the locator checked the constructor ABI, leaf size and consuming push.
        unsafe {
            Self {
                string: std::mem::transmute::<usize, StringNew>(base + image.string),
                new: std::mem::transmute::<usize, ImageNew>(base + image.new),
                push: std::mem::transmute::<usize, ImagePush>(base + image.push),
            }
        }
    }

    /// Move a square image into a live node. As with `child_node`, keep the *returned*
    /// node: the client can copy on write. This does not install a click listener.
    ///
    /// # Safety
    /// On the UI thread, during the build of `node`, which the caller gives up here.
    pub unsafe fn append(&self, node: usize, url: &str, side: f32, round: bool) -> usize {
        // SAFETY: as below.
        #[cfg(target_os = "macos")]
        unsafe {
            let mut text = (self.string)(url.as_ptr(), url.len()).0;
            let mut leaf = (self.new)(&mut text, side, u8::from(round)).0;
            (self.push)(node, &mut leaf)
        }
        #[cfg(not(target_os = "macos"))]
        let mut text = [MaybeUninit::uninit(); 3];
        #[cfg(not(target_os = "macos"))]
        let mut leaf = [MaybeUninit::uninit(); IMAGE_BYTES / 8];
        // SAFETY: `string` copies `url`; the two constructors fill client-sized slots.
        // Each value is moved exactly once and never dropped by the loader.
        #[cfg(not(target_os = "macos"))]
        unsafe {
            (self.string)(&mut text, url.as_ptr(), url.len());
            (self.new)(&mut leaf, &mut text, side, u8::from(round));
            (self.push)(node, &mut leaf)
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static SEEN: Mutex<Vec<(usize, f32, u8)>> = Mutex::new(Vec::new());

    unsafe extern "C-unwind" fn string(ptr: *const u8, len: usize) -> NewText {
        NewText([ptr as usize, len, 7].map(MaybeUninit::new))
    }

    unsafe extern "C-unwind" fn new(text: *mut Text, side: f32, round: u8) -> NewLeaf {
        // SAFETY: `string` filled the text.
        let words = unsafe { (*text).map(|word| word.assume_init()) };
        assert_eq!(words[2], 7);
        SEEN.lock().unwrap().push((words[1], side, round));
        let mut leaf = [MaybeUninit::new(0); IMAGE_BYTES / 8];
        leaf[IMAGE_BYTES / 8 - 1] = MaybeUninit::new(words[1]);
        NewLeaf(leaf)
    }

    unsafe extern "C-unwind" fn push(node: usize, leaf: *mut Leaf) -> usize {
        // SAFETY: `new` filled the leaf to its last word.
        node + unsafe { (*leaf)[IMAGE_BYTES / 8 - 1].assume_init() }
    }

    #[test]
    fn an_image_goes_through_the_clients_calls_the_arm64_way() {
        let images = Images { string, new, push };
        // SAFETY: the calls above have the client's shapes.
        let node = unsafe { images.append(100, "abcd", 21.6, true) };
        assert_eq!(node, 104, "the returned node is the one to keep");
        assert_eq!(*SEEN.lock().unwrap(), [(4, 21.6, 1)]);
    }
}

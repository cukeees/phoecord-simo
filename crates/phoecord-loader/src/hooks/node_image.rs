//! Images for the client's node trees (as opposed to `element::Builders`' GPUI
//! children). Let the client allocate and own the URL, the image and the node.

use phoecord_sigs::locate::reaction_nodes::{IMAGE_BYTES, NodeImage};
use std::mem::MaybeUninit;

// Both native values are word-aligned. A constructor may leave padding uninitialized.
type Text = [MaybeUninit<usize>; 3];
type Leaf = [MaybeUninit<usize>; IMAGE_BYTES / 8];
type StringNew = unsafe extern "C-unwind" fn(*mut Text, *const u8, usize) -> *mut Text;
type ImageNew = unsafe extern "C-unwind" fn(*mut Leaf, *mut Text, f32, u8) -> *mut Leaf;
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
        let mut text = [MaybeUninit::uninit(); 3];
        let mut leaf = [MaybeUninit::uninit(); IMAGE_BYTES / 8];
        // SAFETY: `string` copies `url`; the two constructors fill client-sized slots.
        // Each value is moved exactly once and never dropped by the loader.
        unsafe {
            (self.string)(&mut text, url.as_ptr(), url.len());
            (self.new)(&mut leaf, &mut text, side, u8::from(round));
            (self.push)(node, &mut leaf)
        }
    }
}

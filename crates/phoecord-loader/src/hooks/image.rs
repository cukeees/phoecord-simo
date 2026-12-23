//! A picture from an `https` URL, as an element (2.4.12): built by the client's own functions,
//! never laid out by hand. ken's own RE, `phoecord-recon` `ken-static-2.4.12-image-2026-12-03.md`
//! (static, then live, 0.1.0.2208), gives the way the client builds one of its pictures:
//!
//! 1. `source(url, len)` makes the picture's source from a `&str`: a `SharedString` copy of the
//!    URL in the client's `ImageSource`, behind an `Rc` (the pointer is returned);
//! 2. `new(out, source, id, id_len)` writes the client's image element ([`IMAGE_SIZE`] bytes) into
//!    `out`: a `StyleRefinement::default()` at offset 0 (the very function
//!    [`crate::hooks::found::Scan::element_layout`] takes), its element id (a `&'static str`) and
//!    the source, which it takes;
//! 3. the size is written in that style, as the client's own `size_full()` does
//!    ([`crate::hooks::element`]'s width and height);
//! 4. `into_any(out, image)` moves the element into the frame's arena and leaves an `AnyElement`
//!    of four words, which is a [`Child::Ready`].
//!
//! The client loads and draws the picture as it does its own: a URL it cannot load stays an
//! empty box of the asked size. Only `https` URLs are taken. A build that moves the element's
//! fields misses the locator ([`crate::hooks::found::Scan::element_image`]): no images, nothing
//! built by guess.
//!
//! **Drawing it live is 2.5.1.** The field-by-field comparison with an element the client built
//! on 0.1.0.2208 is in the recon note.

use crate::hooks::element::{
    ANY_ELEMENT_WORDS, Child, RELATIVE, REMS, STYLE_HEIGHT, STYLE_WIDTH, Two, length_unset,
    set_length,
};

use crate::hooks::style::ZOOM_REM;

/// Size of the client's image element; its alignment is 8.
pub const IMAGE_SIZE: usize = 0x320;
/// The element id PhoeCord's pictures carry: a `&'static str`, as the client's are.
pub const IMAGE_ID: &str = "phoecord-image";
/// The longest URL taken.
pub const MAX_URL: usize = 2048;

/// `ImageSource` from a `&str`: the `Rc`'s pointer.
pub type SourceFn = unsafe extern "C-unwind" fn(usize, usize) -> usize;
/// The element's constructor: `(out, source, id, id_len)`.
pub type NewFn = unsafe extern "C-unwind" fn(usize, usize, usize, usize);

/// The client's functions a picture is built with.
#[derive(Clone, Copy)]
pub struct Images {
    pub source: SourceFn,
    pub new: NewFn,
    /// `into_any_element(out, image)`.
    pub into_any: Two,
    /// GPUI's `img(&str)` in place of the client's own image element, where that is not located
    /// (arm64): it takes the URL and loads it through the client's HTTP client.
    pub img: Option<ImgPicture>,
    /// The client's own image element is located (`source`, `new` and `into_any` are real). Not
    /// so for [`Images::from_img`].
    pub element: bool,
}

/// GPUI's `Img` builders, as functions of this process, called the x86-64 way
/// (`returns_through_slot`).
#[derive(Clone, Copy)]
pub struct ImgPicture {
    /// `img(out, ptr, len, cx)`.
    pub new: unsafe extern "C-unwind" fn(usize, usize, usize, usize),
    /// `Img::into_any_element(out, img)`.
    pub into_any: Two,
    /// `Img`'s size; at most [`IMG_ROOM`].
    pub size: usize,
    /// Where `Img` keeps its boxed `StyleRefinement`.
    pub style_box: usize,
}

/// Room for an `Img`.
pub const IMG_ROOM: usize = 0x1000;

/// Whether `word` can be a pointer of this process: not null, not in the first 64 KiB, aligned
/// to 8. `img` is only called with an app that is one.
pub fn is_pointer(word: usize) -> bool {
    word >= 0x10000 && word.is_multiple_of(8)
}

/// Where an `Img` keeps its `ImageStyle`'s `ObjectFit`, counted back from its end: `img(&str)`
/// on Windows Stable 2.0.101989 (`Img` of `0x568` bytes) writes the word `0x0001` at `+0x538`
/// (`object_fit` `Contain`, then `grayscale` `false`) after the `loading` and `fallback` boxes at
/// `+0x518` and `+0x528` (`None`: a null pointer), and the image cache after it.
const OBJECT_FIT_FROM_END: usize = 0x30;
/// `loading` and `fallback`, `Option<Box<dyn Fn>>`, counted back from the end as
/// [`OBJECT_FIT_FROM_END`].
const LOADING_FROM_END: usize = 0x50;
const FALLBACK_FROM_END: usize = 0x40;
/// GPUI's `ObjectFit::Contain`, `img`'s default, and `ObjectFit::Cover`.
const CONTAIN: u8 = 1;
const COVER: u8 = 2;

/// Sets an `Img`'s `object_fit` to `Cover`, the picture filling its box with no bars (CSS
/// `background-size: cover`): `img` is the `Img` as `img(&str)` left it, all of its bytes.
/// `false`, nothing written, unless its tail holds what `img` writes there
/// ([`OBJECT_FIT_FROM_END`]): `Contain`, `grayscale` off, no `loading` and no `fallback`.
fn cover(img: &mut [u8]) -> bool {
    let size = img.len();
    if size < LOADING_FROM_END + 8 {
        return false;
    }
    let word = |from_end: usize| {
        let at = size - from_end;
        img[at..at + 8]
            .try_into()
            .map(usize::from_ne_bytes)
            .unwrap_or(usize::MAX)
    };
    let fit = size - OBJECT_FIT_FROM_END;
    let as_made = img[fit] == CONTAIN
        && img[fit + 1] == 0
        && word(LOADING_FROM_END) == 0
        && word(FALLBACK_FROM_END) == 0;
    if as_made {
        img[fit] = COVER;
    }
    as_made
}

#[repr(C, align(16))]
struct ImgSlot([u8; IMG_ROOM]);

/// How big a picture is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Size {
    /// As wide and as high as its parent (the client's `size_full()`).
    Fill,
    /// A box of this many pixels at Discord's 100 % zoom; it follows the zoom.
    Pixels { width: f32, height: f32 },
}

/// How a built picture fits its box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fit {
    /// As the client made it: GPUI's `Img` and the client's image element fit the picture whole
    /// (`Contain`), with bars where its shape is not the box's.
    AsMade,
    /// `ObjectFit::Cover`: the picture fills the box, cut where its shape is not the box's.
    Cover,
}

/// A built picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Image {
    /// The picture, a [`Child::Ready`]: use it once.
    pub element: Child,
    /// The asked size is on it. `false`: the element's size was not unset, so it was left as
    /// the client made it.
    pub sized: bool,
    pub fit: Fit,
}

impl ImgPicture {
    /// The picture at `url`, `size` big; `fill` covers its box ([`cover`]).
    ///
    /// # Safety
    /// As [`Images::image`]; the functions are the client's `Img` builders.
    unsafe fn build(&self, url: &str, size: Size, cx: usize, fill: bool) -> Option<Image> {
        use crate::hooks::style::{Length, Style, write};
        if self.size > IMG_ROOM || self.style_box + 8 > self.size || !is_pointer(cx) {
            return None;
        }
        let (width, height) = match size {
            Size::Fill => (Length::Fraction(1.0), Length::Fraction(1.0)),
            Size::Pixels { width, height } => (Length::Px(width), Length::Px(height)),
        };
        let mut img = Box::new(ImgSlot([0; IMG_ROOM]));
        let at = img.0.as_mut_ptr() as usize;
        let mut out = [0usize; ANY_ELEMENT_WORDS];
        // SAFETY: the caller's contract; the `Img` is moved once, and its boxed style (made by
        // `img`) is written before it becomes an element.
        unsafe {
            (self.new)(at, url.as_ptr() as usize, url.len(), cx);
            let boxed = *((at + self.style_box) as *const usize);
            if boxed < 0x10000 {
                return None;
            }
            let style = Style {
                width: Some(width),
                height: Some(height),
                ..Style::default()
            };
            write(boxed as *mut u8, &style);
        }
        let fit = if fill && cover(&mut img.0[..self.size]) {
            Fit::Cover
        } else {
            Fit::AsMade
        };
        // SAFETY: as above; the `Img` is moved once.
        unsafe { (self.into_any)(out.as_mut_ptr() as usize, at) };
        Some(Image {
            element: ready(out)?,
            sized: true,
            fit,
        })
    }
}

/// The element's buffer: [`IMAGE_SIZE`] bytes, aligned as the element.
#[repr(C, align(8))]
struct Buffer([u8; IMAGE_SIZE]);

/// `words` as a child, when they are an `AnyElement`: arena, data and vtable set, the last word
/// zero. The client calls through the vtable at layout, so anything else must never reach it.
fn ready(words: [usize; ANY_ELEMENT_WORDS]) -> Option<Child> {
    let [arena, data, vtable, zero] = words;
    (arena != 0 && data != 0 && vtable != 0 && zero == 0).then_some(Child::Ready(words))
}

/// Whether `url` is taken: `https`, not too long, with nothing a URL does not hold.
pub fn takes(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    !rest.is_empty()
        && url.len() <= MAX_URL
        && !url.bytes().any(|b| b.is_ascii_control() || b == b' ')
}

impl Images {
    /// The functions at these addresses.
    ///
    /// # Safety
    /// Each address must be the entry of that client function in this process.
    #[cfg(target_pointer_width = "64")]
    pub unsafe fn at(source: usize, new: usize, into_any: usize) -> Images {
        // SAFETY: forwarded from the caller's contract; a function pointer is one address.
        unsafe {
            Images {
                source: std::mem::transmute::<usize, SourceFn>(source),
                new: std::mem::transmute::<usize, NewFn>(new),
                into_any: std::mem::transmute::<usize, Two>(into_any),
                img: None,
                element: true,
            }
        }
    }

    /// These builders with GPUI's `img(&str)` as well: a picture that is to cover its box
    /// ([`Fit::Cover`]) is built with it, the client's own image element being the fallback.
    pub fn with_img(mut self, img: ImgPicture) -> Images {
        self.img = Some(img);
        self
    }

    /// Builders made of `img` alone: the client's image element is not used. Only
    /// [`Images::served_image_at`] builds with them, as `img` needs the app; every other picture
    /// is `None`.
    pub fn from_img(img: ImgPicture) -> Images {
        unsafe extern "C-unwind" fn no_source(_: usize, _: usize) -> usize {
            0
        }
        unsafe extern "C-unwind" fn no_new(_: usize, _: usize, _: usize, _: usize) {}
        unsafe extern "C-unwind" fn no_any(_: usize, _: usize) {}
        Images {
            source: no_source,
            new: no_new,
            into_any: no_any,
            img: Some(img),
            element: false,
        }
    }

    /// The picture at `url`, `size` big, as the client's own image element; `None` when the URL is
    /// not taken ([`takes`]) or that element is not located ([`Images::from_img`]).
    ///
    /// # Safety
    /// Called on the client's UI thread during a draw, as the element builders are; the
    /// functions are the client's (located for this build).
    pub unsafe fn image(&self, url: &str, size: Size) -> Option<Image> {
        if !takes(url) {
            return None;
        }
        // SAFETY: forwarded.
        unsafe { self.build(url, size) }
    }

    /// The theme's background picture (3.1.4), from the loader's own loopback server
    /// ([`crate::theme::serve`]) or an `https` link the theme names ([`takes`]); `None` for any
    /// other URL. Kept apart from [`Images::image`], which plugins reach: they get `https` only,
    /// never a local address.
    ///
    /// # Safety
    /// As [`Images::image`].
    pub unsafe fn served_image(&self, url: &str, size: Size) -> Option<Image> {
        // SAFETY: forwarded.
        unsafe { self.served_image_at(url, size, 0, true) }
    }

    /// [`Images::served_image`] with the app (`cx`) `img` takes after the URL. A picture of
    /// [`Size::Fill`] built with `img` covers its box ([`Fit::Cover`]) when `cover` is set (a
    /// background fills the window with no bars); not set, it is fitted whole (contain). Where
    /// `img` builds nothing the client's own image element is the fallback, as it made the
    /// picture (contain).
    ///
    /// # Safety
    /// As [`Images::image`]; `cx` is the client's `&mut App` of this draw: the first word of a
    /// render's `&mut Context<T>`, never the context itself (`img` looks a global up in it, and
    /// read a hash map out of the stack when given the context: Discord crashed, 0xc000041d, on
    /// Windows Stable 2.0.101989). 0 skips `img`.
    pub unsafe fn served_image_at(
        &self,
        url: &str,
        size: Size,
        cx: usize,
        cover: bool,
    ) -> Option<Image> {
        if !takes(url) && !crate::theme::serve::is_served_url(url) {
            return None;
        }
        if let Some(img) = self.img {
            // SAFETY: forwarded.
            let built = unsafe { img.build(url, size, cx, cover && size == Size::Fill) };
            if built.is_some() {
                return built;
            }
        }
        // SAFETY: forwarded.
        unsafe { self.build(url, size) }
    }

    unsafe fn build(&self, url: &str, size: Size) -> Option<Image> {
        // The functions of [`Images::from_img`] are stand-ins that build nothing.
        if !self.element {
            return None;
        }
        let (width, height) = match size {
            Size::Fill => ((RELATIVE, 1.0), (RELATIVE, 1.0)),
            Size::Pixels { width, height } => {
                if !(width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0) {
                    return None;
                }
                ((REMS, width / ZOOM_REM), (REMS, height / ZOOM_REM))
            }
        };
        let mut buffer = Buffer([0; IMAGE_SIZE]);
        let at = buffer.0.as_mut_ptr();
        let mut out = [0usize; ANY_ELEMENT_WORDS];
        // SAFETY: the caller's contract; `source` copies the URL, `new` fills the buffer and
        // takes the source, `into_any` moves the buffer's element out (the buffer is plain bytes
        // afterwards, nothing of it is dropped here).
        let sized = unsafe {
            let source = (self.source)(url.as_ptr() as usize, url.len());
            (self.new)(
                at as usize,
                source,
                IMAGE_ID.as_ptr() as usize,
                IMAGE_ID.len(),
            );
            let sized = length_unset(at, STYLE_WIDTH) && length_unset(at, STYLE_HEIGHT);
            if sized {
                set_length(at, STYLE_WIDTH, width.0, width.1);
                set_length(at, STYLE_HEIGHT, height.0, height.1);
            }
            (self.into_any)(out.as_mut_ptr() as usize, at as usize);
            sized
        };
        Some(Image {
            element: ready(out)?,
            sized,
            fit: Fit::AsMade,
        })
    }
}

#[cfg(test)]
pub(crate) mod stand_in {
    //! Functions with the image builders' calling convention that write down what they are given.

    use super::*;
    use std::cell::RefCell;

    /// Where the stand-in `new` puts the source, as the client's does.
    pub const SOURCE_AT: usize = 0x2e0;
    /// Where it puts the id's pointer and length.
    pub const ID_AT: usize = 0x2c8;

    #[derive(Debug, Default, PartialEq)]
    pub struct Seen {
        pub urls: Vec<String>,
        /// `into_any`: the source, the id and the width and height fields of the element given.
        pub built: Vec<(usize, String, [u32; 2], [f32; 2])>,
    }

    thread_local! {
        static SEEN: RefCell<Seen> = RefCell::new(Seen::default());
        /// When set, `new` leaves a width in the style, as a changed default would.
        pub static PRESIZED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    pub fn take() -> Seen {
        SEEN.with(|s| std::mem::take(&mut *s.borrow_mut()))
    }

    unsafe extern "C-unwind" fn source(ptr: usize, len: usize) -> usize {
        // SAFETY: the stand-in is given a `&str`.
        let url = unsafe { std::str::from_utf8(std::slice::from_raw_parts(ptr as *const u8, len)) };
        SEEN.with(|s| s.borrow_mut().urls.push(url.unwrap().to_owned()));
        0x5eed
    }

    unsafe extern "C-unwind" fn new(out: usize, source: usize, id: usize, id_len: usize) {
        let out = out as *mut u8;
        // SAFETY: `out` is [`IMAGE_SIZE`] bytes; every field written is inside it and aligned.
        unsafe {
            std::ptr::write_bytes(out, 0, IMAGE_SIZE);
            for field in [STYLE_WIDTH, STYLE_HEIGHT] {
                out.add(field).cast::<u32>().write(0xffff_fffe);
            }
            if PRESIZED.with(|p| p.get()) {
                set_length(out, STYLE_WIDTH, crate::hooks::element::PIXELS, 7.0);
            }
            out.add(ID_AT).cast::<usize>().write(id);
            out.add(ID_AT + 8).cast::<usize>().write(id_len);
            out.add(SOURCE_AT).cast::<usize>().write(source);
        }
    }

    unsafe extern "C-unwind" fn into_any(out: usize, image: usize) {
        let at = image as *const u8;
        // SAFETY: `image` is an element the stand-in `new` filled; `out` is four words.
        unsafe {
            let field = |f: usize| {
                (
                    at.add(f).cast::<u32>().read(),
                    at.add(f + 4).cast::<f32>().read(),
                )
            };
            let (w, h) = (field(STYLE_WIDTH), field(STYLE_HEIGHT));
            let id = std::str::from_utf8(std::slice::from_raw_parts(
                at.add(ID_AT).cast::<*const u8>().read(),
                at.add(ID_AT + 8).cast::<usize>().read(),
            ))
            .unwrap()
            .to_owned();
            let source = at.add(SOURCE_AT).cast::<usize>().read();
            SEEN.with(|s| {
                s.borrow_mut()
                    .built
                    .push((source, id, [w.0, h.0], [w.1, h.1]))
            });
            (out as *mut [usize; 4]).write([0xa7e4a, image, 0x1e, 0]);
        }
    }

    pub const IMAGES: Images = Images {
        source,
        new,
        into_any,
        img: None,
        element: true,
    };
}

#[cfg(test)]
mod tests {
    use super::stand_in::{self, IMAGES, Seen};
    use super::*;

    const URL: &str = "https://cdn.discordapp.com/emojis/1234567890.webp?size=48";

    #[test]
    fn a_picture_is_built_by_the_three_functions_with_its_size() {
        stand_in::take();
        // SAFETY: the stand-ins.
        let image = unsafe {
            IMAGES.image(
                URL,
                Size::Pixels {
                    width: 48.0,
                    height: 32.0,
                },
            )
        };
        let image = image.unwrap();
        assert!(image.sized);
        let Child::Ready(words) = image.element else {
            panic!("not an element: {image:?}");
        };
        assert_eq!(words[0], 0xa7e4a);
        assert_eq!(
            stand_in::take(),
            Seen {
                urls: vec![URL.to_owned()],
                built: vec![(0x5eed, IMAGE_ID.to_owned(), [REMS, REMS], [3.0, 2.0])],
            }
        );
    }

    #[test]
    fn fill_is_the_clients_size_full() {
        stand_in::take();
        // SAFETY: the stand-ins.
        let image = unsafe { IMAGES.image(URL, Size::Fill) }.unwrap();
        assert!(image.sized);
        assert_eq!(
            stand_in::take().built,
            vec![(
                0x5eed,
                IMAGE_ID.to_owned(),
                [RELATIVE, RELATIVE],
                [1.0, 1.0]
            )]
        );
    }

    /// An `Img`'s tail as `img(&str)` leaves it on Windows Stable 2.0.101989 (`0x568` bytes).
    fn img_tail() -> Vec<u8> {
        let mut img = vec![0xaa; 0x568];
        img[0x518..0x538].fill(0);
        img[0x538] = CONTAIN;
        img[0x539] = 0;
        img
    }

    #[test]
    fn cover_writes_the_object_fit_img_leaves_as_contain() {
        let mut img = img_tail();
        assert!(cover(&mut img));
        assert_eq!(img[0x538], COVER);
        let mut expected = img_tail();
        expected[0x538] = COVER;
        assert_eq!(img, expected, "nothing else is written");
    }

    #[test]
    fn cover_leaves_a_tail_it_does_not_know() {
        for change in [
            |img: &mut Vec<u8>| img[0x538] = 0,
            |img: &mut Vec<u8>| img[0x539] = 1,
            |img: &mut Vec<u8>| img[0x518] = 1,
            |img: &mut Vec<u8>| img[0x52f] = 1,
            |img: &mut Vec<u8>| img.truncate(0x40),
        ] {
            let mut img = img_tail();
            change(&mut img);
            let before = img.clone();
            assert!(!cover(&mut img));
            assert_eq!(img, before);
        }
    }

    #[test]
    fn only_https_urls_are_built() {
        for url in [
            "http://cdn.discordapp.com/a.png",
            "https://",
            "file:///C:/a.png",
            "https://a b",
            "https://a\nb",
            "",
        ] {
            stand_in::take();
            // SAFETY: the stand-ins.
            assert_eq!(unsafe { IMAGES.image(url, Size::Fill) }, None, "{url:?}");
            assert_eq!(stand_in::take(), Seen::default(), "{url:?}");
        }
        let long = format!("https://{}", "a".repeat(MAX_URL));
        assert!(!takes(&long));
    }

    #[test]
    fn a_size_that_is_no_size_builds_nothing() {
        for (width, height) in [
            (0.0, 10.0),
            (10.0, -1.0),
            (f32::NAN, 10.0),
            (f32::INFINITY, 1.0),
        ] {
            stand_in::take();
            // SAFETY: the stand-ins.
            let image = unsafe { IMAGES.image(URL, Size::Pixels { width, height }) };
            assert_eq!(image, None);
            assert_eq!(stand_in::take(), Seen::default());
        }
    }

    #[test]
    fn a_size_already_set_is_left_as_the_client_made_it() {
        stand_in::take();
        stand_in::PRESIZED.with(|p| p.set(true));
        // SAFETY: the stand-ins.
        let image = unsafe {
            IMAGES.image(
                URL,
                Size::Pixels {
                    width: 48.0,
                    height: 48.0,
                },
            )
        };
        stand_in::PRESIZED.with(|p| p.set(false));
        let image = image.unwrap();
        assert!(!image.sized);
        let built = stand_in::take().built;
        assert_eq!(built[0].2, [crate::hooks::element::PIXELS, 0xffff_fffe]);
        assert_eq!(built[0].3[0], 7.0);
    }

    thread_local! {
        /// The app each stand-in `img` call was given.
        static IMG_APPS: std::cell::RefCell<Vec<usize>> = const { std::cell::RefCell::new(Vec::new()) };
        /// The style box the stand-in `img` points its `Img` at.
        static STYLE: std::cell::RefCell<Box<[u64; 0x80]>> = std::cell::RefCell::new(Box::new([0; 0x80]));
    }

    /// `img(out, ptr, len, cx)` as on Windows Stable 2.0.101989: an `Img` of `0x568` bytes, its
    /// style box at `0x448` and its tail as [`img_tail`]; the app it is given is written down.
    unsafe extern "C-unwind" fn img_new(out: usize, _: usize, _: usize, cx: usize) {
        IMG_APPS.with(|a| a.borrow_mut().push(cx));
        let tail = img_tail();
        let style = STYLE.with(|s| s.borrow_mut().as_mut_ptr() as usize);
        // SAFETY: `out` is an `ImgSlot`, larger than the `Img`.
        unsafe {
            std::ptr::copy_nonoverlapping(tail.as_ptr(), out as *mut u8, tail.len());
            ((out + 0x448) as *mut usize).write(style);
        }
    }

    unsafe extern "C-unwind" fn img_any(out: usize, img: usize) {
        // SAFETY: `out` is four words.
        unsafe { (out as *mut [usize; 4]).write([0x1a6, img, 0x1e, 0]) };
    }

    const IMG: ImgPicture = ImgPicture {
        new: img_new,
        into_any: img_any,
        size: 0x568,
        style_box: 0x448,
    };

    #[test]
    fn img_is_given_the_app_and_never_called_without_one() {
        let both = IMAGES.with_img(IMG);
        let app = 0x7ff6_1234_0000;
        stand_in::take();
        IMG_APPS.with(|a| a.borrow_mut().clear());
        // SAFETY: the stand-ins.
        let image = unsafe { both.served_image_at(URL, Size::Fill, app, true) }.unwrap();
        assert_eq!(image.fit, Fit::Cover);
        assert_eq!(IMG_APPS.with(|a| a.borrow().clone()), [app]);
        assert_eq!(
            stand_in::take(),
            Seen::default(),
            "the client's element is not built"
        );

        // No app (unreadable, or not a pointer): `img` is not called, the client's own image
        // element builds the picture, fitted as it makes it.
        for no_app in [0, 0x40, app + 4] {
            IMG_APPS.with(|a| a.borrow_mut().clear());
            // SAFETY: the stand-ins.
            let image = unsafe { both.served_image_at(URL, Size::Fill, no_app, true) }.unwrap();
            assert_eq!(image.fit, Fit::AsMade);
            assert!(
                IMG_APPS.with(|a| a.borrow().is_empty()),
                "img called with {no_app:#x}"
            );
            assert_eq!(stand_in::take().urls, [URL]);
        }

        // `img` alone (arm64) and no app: nothing is built.
        let alone = Images::from_img(IMG);
        // SAFETY: the stand-ins.
        assert_eq!(
            unsafe { alone.served_image_at(URL, Size::Fill, 0, true) },
            None
        );
        assert!(IMG_APPS.with(|a| a.borrow().is_empty()));
    }

    /// Apple Silicon crashed on any picture of a pop-up or a message row: with `img` alone the
    /// stand-in functions "built" an element of four zero words.
    #[test]
    fn img_alone_never_hands_out_an_element_without_a_vtable() {
        let alone = Images::from_img(IMG);
        let box_of = Size::Pixels {
            width: 48.0,
            height: 48.0,
        };
        for size in [Size::Fill, box_of] {
            // SAFETY: the stand-ins.
            unsafe {
                assert_eq!(alone.image(URL, size), None);
                assert_eq!(alone.served_image(URL, size), None);
            }
        }
        // SAFETY: the stand-ins.
        let drawn = unsafe { alone.served_image_at(URL, Size::Fill, 0x7ff6_1234_0000, true) };
        let Child::Ready([_, _, vtable, 0]) = drawn.unwrap().element else {
            panic!("not an element");
        };
        assert_ne!(vtable, 0, "with the app `img` builds a real one");
    }

    #[test]
    fn what_a_client_function_left_empty_is_no_picture() {
        unsafe extern "C-unwind" fn nothing(_: usize, _: usize) {}
        let own = Images {
            into_any: nothing,
            ..IMAGES
        };
        let img = Images::from_img(ImgPicture {
            into_any: nothing,
            ..IMG
        });
        // SAFETY: the stand-ins.
        unsafe {
            assert_eq!(own.image(URL, Size::Fill), None);
            assert_eq!(
                img.served_image_at(URL, Size::Fill, 0x7ff6_1234_0000, true),
                None
            );
        }
        stand_in::take();
        assert_eq!(ready([1, 2, 0, 0]), None);
        assert_eq!(ready([1, 2, 3, 4]), None);
        assert_eq!(ready([1, 2, 3, 0]), Some(Child::Ready([1, 2, 3, 0])));
    }

    #[test]
    fn contain_leaves_the_fit_img_made() {
        let both = IMAGES.with_img(IMG);
        // SAFETY: the stand-ins.
        let image = unsafe { both.served_image_at(URL, Size::Fill, 0x7ff6_1234_0000, false) };
        assert_eq!(image.unwrap().fit, Fit::AsMade);
        stand_in::take();
    }
}

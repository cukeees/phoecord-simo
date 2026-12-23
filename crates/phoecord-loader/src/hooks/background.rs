//! The theme's background picture behind the client (task 3.1.4), through the view-render wrap
//! of 2.3.10 on `DiscordApp`'s render.
//!
//! After the root view's render, the content element at [`APP_CONTENT`] is put in a new root
//! with a `div` as large as it pinned **behind** it ([`Builders::underlay`]), holding the picture
//! at full size ([`Images::served_image`](crate::hooks::image::Images::served_image)). The
//! picture comes from the loader's loopback server ([`crate::theme::serve`]), or is an `https`
//! link the theme names, loaded by the client's image element itself; [`set_url`] says which
//! one (the live reload of `theme.toml` calls it).
//!
//! The client's surfaces are opaque by default, so the picture shows only where the theme makes
//! their background tokens translucent (alpha inside the app blends, checked live on 0.1.0.2208,
//! `phoecord-recon` "3.1.4 prep"). Blur and brightness are baked into the file by the setup's
//! "Save to PhoeCord": Phoenix cannot blur (docs/phase-3/ai/ledger.md, 3.1.4).
//!
//! The hook is registered before the overlay's and the modals', so their layers stay over the
//! picture and the content.
//!
//! A picture built with GPUI's `img` covers the window (`ObjectFit::Cover`, CSS
//! `background-size: cover`): no bars where its shape is not the window's.
//!
//! The loader log says what was built (`background: underlay built ...`: the URL, where it comes
//! from, the builder, size and fit), when it is first in a frame and how many frames later it
//! still is, and whether Discord's own Nitro colour theme is on: its gradient is painted over the
//! picture, which then does not show anywhere (`background: ... Nitro colour theme is on`).
//!
//! **Not run on Phoenix yet:** whether the client's image loader takes the loopback URL.

use crate::found::View;
use crate::hooks::abi::Memory;
use crate::hooks::element::{Builders, holds_element};
use crate::hooks::guard::LogFn;
use crate::hooks::image::{Fit, Image, Size};
use crate::hooks::overlay::APP_CONTENT;
use crate::hooks::view_wrap::{RenderCall, ViewHook, ViewHooks};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

/// The URL of the picture drawn now; `None`: nothing is drawn.
fn current() -> &'static Mutex<Option<Arc<str>>> {
    static CURRENT: Mutex<Option<Arc<str>>> = Mutex::new(None);
    &CURRENT
}

/// Counts [`set_url`]'s calls: a picture set again (a theme switched away and back) is logged
/// again.
static SETS: AtomicU64 = AtomicU64::new(0);

/// Whether the picture covers the window (`true`, the default) or is fitted whole (`false`).
static COVER: AtomicBool = AtomicBool::new(true);

/// How the picture fits the window from the next frame on: `true` covers it, `false` fits the
/// picture whole with bars where its shape is not the window's.
pub fn set_cover(cover: bool) {
    if COVER.swap(cover, Ordering::Relaxed) != cover {
        SETS.fetch_add(1, Ordering::Relaxed);
    }
}

/// Draws the picture at `url` from the next frame on; `None` stops drawing it.
pub fn set_url(url: Option<&str>) {
    *current().lock().unwrap_or_else(PoisonError::into_inner) = url.map(Arc::from);
    SETS.fetch_add(1, Ordering::Relaxed);
}

/// What the hook asks of the running client, on its UI thread during the root view's render.
pub trait BackgroundClient: Send + Sync + 'static {
    /// Draws the picture at `url` behind the element the client's render wrote.
    fn draw(&self, call: &RenderCall, url: &str);
}

/// The [`ViewHook`] of [`View::App`].
pub struct BackgroundHook<C> {
    client: C,
}

impl<C: BackgroundClient> ViewHook for BackgroundHook<C> {
    fn after(&self, call: &RenderCall) {
        let url = current()
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(url) = url {
            self.client.draw(call, &url);
        }
    }
}

/// Registers the hook on [`View::App`]. Call it before the overlay and the modals register.
pub fn add<C: BackgroundClient>(hooks: &mut ViewHooks, client: C) {
    hooks.add(View::App, BackgroundHook { client });
}

/// The [`BackgroundClient`] of the running client: its element and image builders.
pub struct WrapClient<M> {
    builders: Builders,
    memory: M,
    log: LogFn,
    /// One line per kind of refusal, not one per frame.
    refused: AtomicBool,
    /// What was last logged of the picture drawn, so a line comes once, not once per frame.
    seen: Mutex<Option<Seen>>,
}

/// The picture the log last spoke of.
struct Seen {
    url: Arc<str>,
    /// [`SETS`] when it was first logged.
    set: u64,
    /// Frames it has been in so far.
    frames: u64,
    /// Discord's Nitro colour theme, on or off (`None`: not read yet), when last logged.
    colour_theme: Option<Option<bool>>,
}

/// The frame counts at which the log says the picture is still drawn.
const STILL_DRAWN: [u64; 2] = [60, 600];

/// The line logged when the underlay holding `image` is built for `url`.
fn built_line(url: &str, image: &Image, with_img: bool) -> String {
    let source = if crate::theme::serve::is_served_url(url) {
        "a file the loader serves"
    } else {
        "an https link"
    };
    let builder = if with_img {
        "GPUI's img(&str)"
    } else {
        "the client's image element"
    };
    let size = if image.sized {
        "100% x 100% of the window"
    } else {
        "as the client made it (its size was not unset)"
    };
    let fit = match image.fit {
        Fit::Cover => "cover (fills the window, no bars)",
        Fit::AsMade => "as the client made it (contain: bars where its shape is not the window's)",
    };
    format!(
        "background: underlay built for {url} ({source}), picture by {builder}, size {size}, fit {fit}, pinned behind the app content"
    )
}

/// The line logged for the state of Discord's own colour theme while the picture is drawn.
fn colour_theme_line(on: Option<bool>) -> &'static str {
    match on {
        Some(true) => {
            "background: Discord's Nitro colour theme is on: its gradient is painted over the picture, which does not show (Settings > Appearance: Dark)"
        }
        Some(false) => {
            "background: Discord's Nitro colour theme is off: the picture shows where the theme's panels are translucent"
        }
        None => "background: Discord's colour theme not read back yet",
    }
}

impl<M: Memory + Send + Sync + 'static> WrapClient<M> {
    /// # Safety
    /// `builders` are the running client's, with styling, layout and images, and every
    /// [`RenderCall`] this client is given comes from the view-render wrap, after the root
    /// view's render, on the client's UI thread.
    pub unsafe fn new(builders: Builders, memory: M, log: LogFn) -> WrapClient<M> {
        WrapClient {
            builders,
            memory,
            log,
            refused: AtomicBool::new(false),
            seen: Mutex::new(None),
        }
    }

    /// Logs what is new of the picture at `url`: `image` when it was just built for a URL not
    /// logged before, and `drawn` when it is in this frame.
    fn note(&self, url: &str, image: Option<&Image>, drawn: bool) {
        let set = SETS.load(Ordering::Relaxed);
        let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        if seen
            .as_ref()
            .is_none_or(|seen| &*seen.url != url || seen.set != set)
        {
            if let Some(image) = image {
                let with_img = self.builders.images.is_some_and(|i| i.img.is_some());
                (self.log)(&built_line(url, image, with_img));
            }
            *seen = Some(Seen {
                url: Arc::from(url),
                set,
                frames: 0,
                colour_theme: None,
            });
        }
        let Some(seen) = seen.as_mut() else {
            return;
        };
        if !drawn {
            return;
        }
        seen.frames += 1;
        if seen.frames == 1 {
            (self.log)(
                "background: underlay in the frame for the first time, behind the app content",
            );
        } else if STILL_DRAWN.contains(&seen.frames) {
            (self.log)(&format!(
                "background: underlay still in the frame after {} frames",
                seen.frames
            ));
        }
        let on = crate::ui::theme_hint::client_colour_theme();
        if seen.colour_theme != Some(on) {
            seen.colour_theme = Some(on);
            (self.log)(colour_theme_line(on));
        }
    }

    fn refuse(&self, why: &str) {
        if !self.refused.swap(true, Ordering::Relaxed) {
            (self.log)(&format!("background: not drawn ({why})"));
        }
    }
}

/// The `&mut App` of a render call: the first word of its `&mut Context<T>`
/// ([`crate::hooks::frames::CX_APP`]). 0 when it cannot be read or is no pointer: GPUI's `img` is
/// then not called, and the client's own image element builds the picture (fitted whole).
fn app_of<M: Memory>(memory: &M, call: &RenderCall) -> usize {
    memory
        .word(call.cx.wrapping_add(crate::hooks::frames::CX_APP))
        .filter(|&app| crate::hooks::image::is_pointer(app))
        .unwrap_or(0)
}

impl<M: Memory + Send + Sync + 'static> BackgroundClient for WrapClient<M> {
    fn draw(&self, call: &RenderCall, url: &str) {
        let at = call.out + APP_CONTENT;
        // Nothing is built for an output that holds no element there: a picture built and not
        // used would only stay in the frame's arena.
        if !holds_element(&self.memory, at) {
            return self.refuse("the root view holds no element");
        }
        let Some(images) = self.builders.images else {
            return self.refuse("no image builders");
        };
        // `img` takes the `&mut App`, which it looks a global up in: the render's last argument
        // is its `&mut Context<T>`, whose first word that is. Given the context itself, `img`
        // read a hash map out of the stack and Discord crashed (Windows Stable 2.0.101989).
        let app = app_of(&self.memory, call);
        // SAFETY: the contract of `new`: this is the root view's render that just returned, on
        // the UI thread; the picture is used once, right here.
        let Some(image) = (unsafe {
            images.served_image_at(url, Size::Fill, app, COVER.load(Ordering::Relaxed))
        }) else {
            return self.refuse("not a URL of the loader's own server or an https link");
        };
        // SAFETY: as above.
        let drawn = unsafe { self.builders.underlay(&self.memory, at, &[image.element]) };
        self.note(url, Some(&image), matches!(drawn, Ok(true)));
        match drawn {
            Ok(true) => {}
            Ok(false) => self.refuse("no styling"),
            Err(e) => self.refuse(&format!("{e:?}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Seen(Mutex<Vec<(usize, String)>>);

    impl BackgroundClient for Arc<Seen> {
        fn draw(&self, call: &RenderCall, url: &str) {
            self.0.lock().unwrap().push((call.out, url.to_string()));
        }
    }

    fn call() -> RenderCall {
        RenderCall {
            view: View::App,
            out: 0x100,
            state: 0x200,
            window: 0x300,
            cx: 0x400,
        }
    }

    #[test]
    fn the_built_line_names_url_source_builder_size_and_fit() {
        let image = Image {
            element: crate::hooks::element::Child::EmptyDiv,
            sized: true,
            fit: Fit::Cover,
        };
        let line = built_line(
            "https://clearvision.github.io/images/sapphire.jpg",
            &image,
            true,
        );
        assert_eq!(
            line,
            "background: underlay built for https://clearvision.github.io/images/sapphire.jpg (an https link), picture by GPUI's img(&str), size 100% x 100% of the window, fit cover (fills the window, no bars), pinned behind the app content"
        );
        let as_made = Image {
            fit: Fit::AsMade,
            sized: false,
            ..image
        };
        let line = built_line(
            "http://127.0.0.1:5000/phoecord/background/ab.png",
            &as_made,
            false,
        );
        assert!(line.contains("(a file the loader serves)"), "{line}");
        assert!(line.contains("the client's image element"), "{line}");
        assert!(
            line.contains("fit as the client made it (contain"),
            "{line}"
        );
    }

    #[test]
    fn the_colour_theme_line_says_whether_the_gradient_covers_the_picture() {
        assert!(colour_theme_line(Some(true)).contains("painted over the picture"));
        assert!(colour_theme_line(Some(false)).contains("the picture shows"));
        assert!(colour_theme_line(None).contains("not read back yet"));
    }

    /// Fake memory: one region of words.
    struct Words(usize, Vec<usize>);

    impl Memory for Words {
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            let bytes: Vec<u8> = self.1.iter().flat_map(|w| w.to_le_bytes()).collect();
            let Some(off) = addr.checked_sub(self.0) else {
                return false;
            };
            match bytes.get(off..off + buf.len()) {
                Some(src) => {
                    buf.copy_from_slice(src);
                    true
                }
                None => false,
            }
        }
    }

    /// `img` is given the `&mut App` the render's `&mut Context` holds, never the context: the
    /// crash of 2.0.101989 (`img` read the app's globals out of the stack).
    #[test]
    fn img_gets_the_app_out_of_the_renders_context() {
        let call = call();
        let app = 0x7ff6_0000_1000;
        // The context: the app, then the entity's id.
        let memory = Words(call.cx, vec![app, 0x0000_0001_0000_002a]);
        assert_eq!(app_of(&memory, &call), app);
        assert_ne!(app_of(&memory, &call), call.cx);
        // Unreadable, null or not a pointer: no app, `img` is skipped.
        assert_eq!(app_of(&Words(0x9000, vec![app]), &call), 0);
        assert_eq!(app_of(&Words(call.cx, vec![0]), &call), 0);
        assert_eq!(app_of(&Words(call.cx, vec![0x1234]), &call), 0);
        assert_eq!(app_of(&Words(call.cx, vec![app + 3]), &call), 0);
    }

    /// One test: the URL is process-wide.
    #[test]
    fn draws_only_while_a_picture_is_set() {
        let seen = Arc::new(Seen::default());
        let mut hooks = ViewHooks::new();
        add(&mut hooks, seen.clone());
        assert_eq!(hooks.views(), [View::App]);
        let hook = BackgroundHook {
            client: seen.clone(),
        };
        hook.after(&call());
        assert!(seen.0.lock().unwrap().is_empty());
        let url = "http://127.0.0.1:5000/phoecord/background/ab.png";
        set_url(Some(url));
        hook.after(&call());
        assert_eq!(*seen.0.lock().unwrap(), [(0x100, url.to_string())]);
        set_url(None);
        hook.after(&call());
        assert_eq!(seen.0.lock().unwrap().len(), 1);
    }
}

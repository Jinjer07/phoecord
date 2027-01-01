//! Profile backgrounds (USRBG's `profileBackgrounds`): a picture behind a user's whole profile
//! card, which PhoeCord users send in through our Discord bot as they do banners. The client has
//! no such picture, so nothing of its data is changed: the profile surface draws it itself.
//!
//! * **Whose and which:** the viewed user's id is read from `ProfileView` as the profile surface
//!   reads it (`view_layout::current().profile_user`), and their picture is looked up in the
//!   process's [`PictureOverrides`] by their key ([`PictureOverrides::profile`]). On a proxy
//!   launch the proxy's USRBG fills it over the pipe (`super::picture_feed`, `pictures.sub` with
//!   `profile`); in an in-process launch the plugin fills it here.
//! * **Where:** in the card's own frame, the rounded `div` the client lays the banner, the body
//!   and the footer in ([`Place::Card`], [`super::profile::install_card`]'s frame builder, used by
//!   the popout, the panel beside a DM, the profile preview and the full profile's left column).
//!   A `div` pinned to the frame's four edges goes first among its children
//!   ([`Builders::backdrop`]): it is painted over the frame's own background and under the card's
//!   content, and takes no room. It holds the picture, covering the frame (GPUI's `img` with
//!   `object-fit: cover` where it is located, else the client's image element, fitted whole), with
//!   the frame's own corners, and a veil over it: a gradient of black from [`VEIL_TOP`] to
//!   [`VEIL_BOTTOM`], lighter where the banner is and darker where the text is. The card's body
//!   gets its own background cleared ([`Place::UnderCard`]), so the picture shows under it too.
//!   Where the frame builder is not found the picture goes into the body as before
//!   ([`Place::Body`]).
//! * **When something misses:** no image builders or children that do not look as expected turn
//!   it off for the run, said once in the loader log; nothing is drawn then, and the card is as
//!   the client made it.
//!
//! * **The content** ([`Place::Content`]): the full profile, and on Canary 2.0.102280 every card,
//!   gets the picture under the finished element the frame builder is given.
//! * **The banner's colour** ([`BannerColour`]): a banner without a picture paints the profile's
//!   colour over the background, so it is made clear while the banner is laid out inside a card
//!   with a picture.
//!
//! The panel's card was seen live on Stable 2.0.102170; the rest is read in the files of Stable
//! 2.0.102170 and Canary 2.0.102280.

use crate::hooks::abi::Memory;
use crate::hooks::element::{Builders, ChildrenLayout, ElementError};
use crate::hooks::guard::LogFn;
use crate::hooks::image::Size;
use crate::hooks::profile::Backdrop as Place;
use crate::hooks::style::{self, Gradient, Hsla};
use crate::hooks::view_wrap::{RenderCall, ViewHook, ViewHooks};
use phoecord_plugins::picture_overrides::PictureOverrides;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

/// How dark the veil over the picture is at the card's top and at its bottom: black at these
/// alphas, as a gradient.
pub const VEIL_TOP: f32 = 0.2;
pub const VEIL_BOTTOM: f32 = 0.45;

/// The veil: a gradient of black from the top down.
pub fn veil() -> Gradient {
    Gradient {
        angle: 180.0,
        from: Hsla::rgb(0x00_0000, VEIL_TOP),
        to: Hsla::rgb(0x00_0000, VEIL_BOTTOM),
    }
}

/// What the drawing needs of the running client.
pub trait BackdropClient: Send + Sync + 'static {
    /// Puts the picture at `url` behind what the `Div` at `div` holds, `place` saying which
    /// `Div` of the card it is; `Err` says why not.
    fn draw(&self, call: &RenderCall, div: usize, place: Place, url: &str) -> Result<(), String>;
    /// Clears the own background of the card's body at `body`; `false` when it has none.
    fn clear(&self, body: usize) -> bool;
}

/// Draws a user's profile background into their card.
pub struct Backdrop<C, M> {
    client: C,
    memory: M,
    pictures: Arc<PictureOverrides>,
    log: LogFn,
    off: AtomicBool,
    /// The first picture drawn was logged.
    drawn_said: AtomicBool,
    /// The first body cleared under a picture was logged.
    cleared_said: AtomicBool,
    /// The first lookup, and the first one that found a picture, were logged.
    lookup_said: AtomicBool,
    found_said: AtomicBool,
}

impl<C: BackdropClient, M: Memory + Send + Sync + 'static> Backdrop<C, M> {
    pub fn new(client: C, memory: M, pictures: Arc<PictureOverrides>, log: LogFn) -> Self {
        Backdrop {
            client,
            memory,
            pictures,
            log,
            off: AtomicBool::new(false),
            drawn_said: AtomicBool::new(false),
            cleared_said: AtomicBool::new(false),
            lookup_said: AtomicBool::new(false),
            found_said: AtomicBool::new(false),
        }
    }

    /// Turns the drawing off for the rest of the run, saying why the first time.
    fn turn_off(&self, why: &str) {
        if !self.off.swap(true, Ordering::AcqRel) {
            (self.log)(&format!("profile backgrounds: off ({why})"));
        }
    }

    /// The viewed user's picture behind what the `Div` at `div` of their card holds, during
    /// `call`, the render of their `ProfileView`. Nothing when they have none.
    pub fn draw(&self, call: &RenderCall, div: usize, place: Place) {
        if self.off.load(Ordering::Acquire) {
            return;
        }
        let at = call.state + crate::hooks::view_layout::current().profile_user;
        let Some(user) = self.memory.word(at).map(|w| w as u64) else {
            return self.turn_off("the view's user id cannot be read");
        };
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        if !super::profile::is_snowflake(user, now) {
            return;
        }
        let url = self.pictures.profile(user);
        if !self.lookup_said.swap(true, Ordering::AcqRel) {
            (self.log)(&format!(
                "profile backgrounds: first look-up (user {user}, {place:?}): {}; {} pictures known",
                if url.is_some() { "a picture" } else { "none" },
                self.pictures.profile_count(),
            ));
        }
        let Some(url) = url else {
            return;
        };
        if !self.found_said.swap(true, Ordering::AcqRel) {
            (self.log)(&format!(
                "profile backgrounds: first user with a picture (user {user}, {place:?})"
            ));
        }
        if place == Place::UnderCard {
            if self.client.clear(div) && !self.cleared_said.swap(true, Ordering::AcqRel) {
                (self.log)("profile backgrounds: the card's body lets the picture show through");
            }
            return;
        }
        match self.client.draw(call, div, place, &url) {
            Ok(()) => {
                if !self.drawn_said.swap(true, Ordering::AcqRel) {
                    let into = match place {
                        Place::Card => "the card's frame",
                        Place::Content => "the card's content",
                        _ => "the card's body",
                    };
                    (self.log)(&format!(
                        "profile backgrounds: first picture drawn into {into} (user {user}, {url})"
                    ));
                }
            }
            Err(why) => self.turn_off(&why),
        }
    }
}

/// The [`BackdropClient`] of the running client: its element, style and image builders.
pub struct PhoenixBackdrop<M> {
    builders: Builders,
    memory: M,
    log: LogFn,
    /// How the client keeps a `Div`'s children, found once from its own push.
    layout: OnceLock<Option<ChildrenLayout>>,
    /// The first frame's look was logged.
    frame_said: AtomicBool,
    /// The first frame's children were logged.
    children_said: AtomicBool,
}

impl<M: Memory + Send + Sync + 'static> PhoenixBackdrop<M> {
    /// # Safety
    /// `builders` are the running client's, with styling, layout and images, and every call this
    /// client is given comes from `ProfileView`'s render on the client's UI thread, with `div` a
    /// live `Div` of that render.
    pub unsafe fn new(builders: Builders, memory: M, log: LogFn) -> PhoenixBackdrop<M> {
        PhoenixBackdrop {
            builders,
            memory,
            log,
            layout: OnceLock::new(),
            frame_said: AtomicBool::new(false),
            children_said: AtomicBool::new(false),
        }
    }
}

impl<M: Memory + Send + Sync + 'static> BackdropClient for PhoenixBackdrop<M> {
    fn draw(&self, call: &RenderCall, div: usize, place: Place, url: &str) -> Result<(), String> {
        let b = &self.builders;
        let Some(images) = b.images else {
            return Err("no image builders".into());
        };
        // The content is one finished element: wrapped with the picture under the name the
        // scoped rules clear its backgrounds by ([`RULES`]).
        if place == Place::Content {
            let app = super::background::app_of(&self.memory, call);
            // SAFETY: `new`'s contract: a draw on the UI thread; the picture is used once, here.
            let Some(image) =
                (unsafe { images.served_image_rounded(url, Size::Fill, app, true, None) })
            else {
                return Ok(());
            };
            // SAFETY: as above, `div` holds the content's element, which only the client's
            // frame builder reads next.
            return match unsafe {
                b.wrap_element_with_backdrop(
                    &self.memory,
                    div,
                    image.element,
                    veil(),
                    None,
                    CARD_ID,
                )
            } {
                Ok(true) => Ok(()),
                Ok(false) => Err("the card's content could not be wrapped".into()),
                Err(e) => Err(format!("the card's content could not be wrapped: {e:?}")),
            };
        }
        let layout = self.layout.get_or_init(|| {
            // SAFETY: `new`'s contract: a draw on the UI thread; the probe's `Div` is of this
            // render's frame.
            let found = unsafe { b.probe_children(&self.memory) };
            if let Err(why) = &found {
                (self.log)(&format!(
                    "profile backgrounds: children layout not found: {why}"
                ));
            }
            found.ok()
        });
        let Some(layout) = layout else {
            return Err("the layout of a div's children was not found".into());
        };
        let what = match place {
            Place::Card => "card's frame",
            _ => "card's body",
        };
        // The frame's own corners, so the picture is as round as the card.
        // SAFETY: as below, `div` is a live `Div` of this render.
        let style = unsafe { b.style_of(&self.memory, div) };
        let corners = match (place, &style) {
            (Place::Card, Some((_, bytes))) => style::corners_in(bytes),
            _ => None,
        };
        if place == Place::Card && !self.frame_said.swap(true, Ordering::AcqRel) {
            let ground = style
                .as_ref()
                .and_then(|(_, bytes)| style::background_alpha_in(bytes))
                .map_or("none".to_string(), |a| format!("alpha {a}"));
            (self.log)(&format!(
                "profile backgrounds: the card's frame has corners {corners:?}, its own background {ground}"
            ));
        }
        let app = super::background::app_of(&self.memory, call);
        // SAFETY: as above; the picture is used once, right here.
        let Some(image) =
            (unsafe { images.served_image_rounded(url, Size::Fill, app, true, corners) })
        else {
            // Not an https link: this one picture is left out, the others still show.
            return Ok(());
        };
        // A panel lays its own fill (Mana's `SurfaceFill`, pinned to its edges) first: the
        // picture goes after it, else the fill covers it.
        let (children, fills, theme) = match place {
            Place::Card => {
                let kids = b
                    .children_words(&self.memory, layout, div)
                    .unwrap_or_default();
                if !self.children_said.load(Ordering::Acquire) {
                    let kinds: Vec<&str> = kids
                        .iter()
                        .map(|k| {
                            let data = k[1] as usize;
                            if is_component(&self.memory, data, SURFACE_FILL) {
                                "fill"
                            } else if is_component(&self.memory, data, THEME_SURFACE) {
                                "theme"
                            } else {
                                "?"
                            }
                        })
                        .collect();
                    (self.log)(&format!(
                        "profile backgrounds: the card's frame's children: [{}]",
                        kinds.join(", ")
                    ));
                }
                // After the last fill, wherever it is.
                let fills = kids
                    .iter()
                    .rposition(|k| is_component(&self.memory, k[1] as usize, SURFACE_FILL))
                    .map_or(0, |last| last + 1);
                let theme = kids
                    .iter()
                    .position(|k| is_component(&self.memory, k[1] as usize, THEME_SURFACE));
                (kids.len(), fills, theme)
            }
            _ => (0, 0, None),
        };
        // The theme layer is wrapped with the picture, under a name the scoped rules clear its
        // backgrounds by ([`RULES`]).
        if let Some(index) = theme {
            // SAFETY: as below, `div` is a live `Div` of this render.
            let wrapped = unsafe {
                b.wrap_with_backdrop(
                    &self.memory,
                    layout,
                    div,
                    index,
                    image.element,
                    veil(),
                    corners,
                    CARD_ID,
                )
            };
            if !self.children_said.swap(true, Ordering::AcqRel) {
                (self.log)(&format!(
                    "profile backgrounds: the card's theme layer (child {index} of {children}) wrapped as #{CARD_ID}: {wrapped:?}"
                ));
            }
            return match wrapped {
                Ok(true) => Ok(()),
                Ok(false) => Err(format!(
                    "the theme layer could not be wrapped: {}",
                    b.explain_children(&self.memory, div, Some(layout), 0)
                )),
                Err(e) => Err(format!("the theme layer could not be wrapped: {e:?}")),
            };
        }
        if place == Place::Card && !self.children_said.swap(true, Ordering::AcqRel) {
            (self.log)(&format!(
                "profile backgrounds: the card's frame has {children} children, the picture goes in at {fills} (after the panel's fill)"
            ));
        }
        // SAFETY: as above, `div` is a live `Div` of this render.
        match unsafe {
            b.backdrop(
                &self.memory,
                layout,
                div,
                image.element,
                veil(),
                corners,
                fills,
            )
        } {
            Ok(true) => Ok(()),
            Ok(false) => Err(format!(
                "the {what} is not as expected: {}",
                b.explain_children(&self.memory, div, Some(layout), 0)
            )),
            Err(ElementError::Unreadable) => Err(format!("the {what} cannot be read")),
            Err(e) => Err(format!("the picture was not put in the {what}: {e:?}")),
        }
    }

    fn clear(&self, body: usize) -> bool {
        // SAFETY: `new`'s contract: `body` is a live `Div` of this render, on the UI thread; its
        // style is the `Div`'s own and nothing else holds it now.
        match unsafe { self.builders.style_of(&self.memory, body) } {
            Some((at, bytes)) if style::background_alpha_in(&bytes).is_some_and(|a| a > 0.0) => {
                // SAFETY: as above.
                unsafe { style::clear_background(at as *mut u8) }
            }
            _ => false,
        }
    }
}

/// The name the card's theme layer is wrapped under, with the picture first in it.
pub const CARD_ID: &str = "phoecord-profile-card";

/// What is cleared over the picture, only under [`CARD_ID`] (so only on a card whose user has
/// one): the solid backgrounds of the card's own layers (`profile-reveal`, `profile-card-reveal`,
/// `profile`, `profile-body`) and of the banner's strip (`profile-banner`, the header block
/// above the name and its fill pinned under the banner, `div:nth-child(1)`, which loses whatever
/// background it has: its colour is no solid one a tint reaches), seen live on Stable 2.0.102170.
/// A banner picture of the person's own is an element of its own, painted over, so it stays.
/// The theme layer's own `profile-theme` is cleared too: the animated background's rule that makes
/// a see-through one opaque ([`crate::backdrop::settings_layer_css`]) is read before these, and
/// would hide the picture under it.
pub const RULES: &str = "\
#phoecord-profile-card #profile-theme, \
#phoecord-profile-card #profile-reveal, #phoecord-profile-card #profile-card-reveal, \
#phoecord-profile-card #profile, #phoecord-profile-card #profile-body, \
#phoecord-profile-card #profile-banner, \
#phoecord-profile-card #profile-body > div:nth-child(2) > div:nth-child(1), \
#phoecord-profile-card #profile-body > div:nth-child(2) > div:nth-child(1) div:nth-child(1) \
{ background-tint: #ffffff00; }
#phoecord-profile-card #profile-body > div:nth-child(2) > div:nth-child(1) div:nth-child(1) \
{ background: #00000000; }
#phoecord-full-profile-paint::box { background-tint: #ffffff00; }
";

/// [`RULES`], read.
pub fn rules() -> std::sync::Arc<crate::theme::elements::Elements> {
    std::sync::Arc::new(crate::theme::elements::Elements::parse(
        &[RULES.to_owned()],
        &std::collections::BTreeMap::new(),
    ))
}

/// Where `BaseUserProfileBanner` keeps the colours it paints, from the start of the banner: the
/// one at `0x50` is its "background" (the render gives it to a transition of that name and paints
/// what that gives), the one at `0x40` goes to the same painting. Read in the render on Stable
/// 2.0.102170.
pub const BANNER_COLOURS: [usize; 2] = [0x40, 0x50];

/// Where the banner starts in the cell behind `state` (a render closure's second argument).
/// One closure's cell is a `RefCell<Option<Banner>>`, the banner after its free borrow flag (0);
/// the others' is a bare `Option<Banner>`, the banner at the cell itself (Stable 2.0.102170: one
/// of the first kind, two of the second; [`super::banner::read`] tells them apart the same way).
/// A banner starts with its `Option<f32>` height, tag 0 or 1; 2 is a taken one.
fn banner_start(memory: &dyn Memory, state: usize) -> Option<usize> {
    let cell = memory.word(state)?;
    let at = match memory.word(cell)? {
        0 => cell + super::banner::BANNER_AT,
        _ => cell,
    };
    let mut tag = [0u8; 4];
    (memory.read(at, &mut tag) && u32::from_le_bytes(tag) <= 1).then_some(at)
}

/// The four floats at `at`.
fn floats(memory: &dyn Memory, at: usize) -> Option<[f32; 4]> {
    let mut raw = [0u8; 16];
    memory.read(at, &mut raw).then(|| {
        std::array::from_fn(|i| {
            f32::from_le_bytes(raw[4 * i..4 * i + 4].try_into().unwrap_or_default())
        })
    })
}

/// The addresses of the alphas of the colours the banner of the cell behind `state` paints
/// ([`BANNER_COLOURS`]). Empty for a borrowed or taken cell, and for values that are no colour.
pub fn banner_alphas(memory: &dyn Memory, state: usize) -> Vec<usize> {
    let Some(banner) = banner_start(memory, state) else {
        return Vec::new();
    };
    BANNER_COLOURS
        .iter()
        .filter_map(|&at| {
            let parts = floats(memory, banner + at)?;
            // Each part is 0 or a normal number up to 1: no pointer, size or denormal is.
            let colour = parts.iter().all(|&v| v == 0.0 || (1e-6..=1.0).contains(&v));
            (colour && parts[3] > 0.0).then_some(banner + at + 12)
        })
        .collect()
}

/// What the banner held, for the log: where it starts and the floats at [`BANNER_COLOURS`].
fn banner_said(memory: &dyn Memory, state: usize) -> String {
    let (Some(cell), Some(banner)) = (memory.word(state), banner_start(memory, state)) else {
        return "no banner in the cell".into();
    };
    let values = BANNER_COLOURS.map(|at| floats(memory, banner + at));
    format!("at +{}: {values:?}", banner - cell)
}

/// Makes the banner's own colour clear on a card that has a profile background: run around the
/// banner's render closures, which GPUI calls with the card's [`CARD_ID`] on its ID stack. A
/// banner picture of the person's own is painted over the colour and stays.
pub struct BannerColour<M> {
    memory: M,
    /// Writes an alpha of 0 at an address of the banner.
    write: fn(usize),
    /// Whether the window is inside a card with a picture.
    inside: fn(usize) -> bool,
    log: LogFn,
    said: AtomicBool,
}

impl<M: Memory + Send + Sync + 'static> BannerColour<M> {
    /// # Safety
    /// It may run only before the banner's render closures, on the thread that draws them, with
    /// the [`RenderCall`] of that call.
    pub unsafe fn new(memory: M, log: LogFn) -> BannerColour<M> {
        BannerColour {
            memory,
            // SAFETY: an address [`banner_alphas`] just read from the banner in the cell, which
            // the closure takes only after this; it is the banner's own memory.
            write: |at| unsafe { std::ptr::write_unaligned(at as *mut f32, 0.0) },
            inside: inside_card,
            log,
            said: AtomicBool::new(false),
        }
    }
}

/// Whether `window` is laying out inside an element named [`CARD_ID`], or inside the full
/// profile's card with a picture ([`super::full_profile_card::inside`]).
fn inside_card(window: usize) -> bool {
    if super::full_profile_card::inside() {
        return true;
    }
    let Some(found) = super::element_rules::FOUND.get() else {
        return false;
    };
    // SAFETY: the render closure's own window, on its thread.
    let Some(stack) = (unsafe { found.stack(window) }) else {
        return false;
    };
    stack.names(0).any(|name| name == CARD_ID.as_bytes())
}

impl<M: Memory + Send + Sync + 'static> ViewHook for BannerColour<M> {
    fn before(&self, call: &RenderCall) {
        if !(self.inside)(call.window) {
            return;
        }
        let alphas = banner_alphas(&self.memory, call.state);
        if !self.said.swap(true, Ordering::AcqRel) {
            (self.log)(&format!(
                "profile backgrounds: the banner's colour under a picture: {} of {} colours made clear ({})",
                alphas.len(),
                BANNER_COLOURS.len(),
                banner_said(&self.memory, call.state)
            ));
        }
        for at in alphas {
            (self.write)(at);
        }
    }

    fn after(&self, _call: &RenderCall) {}
}

/// Registers [`BannerColour`] on every copy of the banner's closure.
///
/// # Safety
/// As [`BannerColour::new`].
pub unsafe fn add_banner_colour<M: Memory + Clone + Send + Sync + 'static>(
    hooks: &mut ViewHooks,
    memory: M,
    log: LogFn,
) {
    for view in super::banner::VIEWS {
        // SAFETY: forwarded from the caller's contract.
        let hook = unsafe { BannerColour::new(memory.clone(), log.clone()) };
        hooks.add(view, hook);
    }
}

/// Whether the element whose data is at `data` is Mana's panel fill ([`SURFACE_FILL`]).
pub(crate) fn is_fill(memory: &dyn Memory, data: usize) -> bool {
    is_component(memory, data, SURFACE_FILL)
}

/// What the element whose data is at `data` is, for the log: `fill`, `theme` or `?`.
pub(crate) fn kind_of(memory: &dyn Memory, data: usize) -> &'static str {
    if is_component(memory, data, SURFACE_FILL) {
        "fill"
    } else if is_component(memory, data, THEME_SURFACE) {
        "theme"
    } else {
        "?"
    }
}

/// The first type name (a `&str` of a Rust path, `a::b`) among the first `0x800` bytes of the
/// element whose data is at `data`, for the log: what an element is that is no known one.
pub(crate) fn type_name_in(memory: &dyn Memory, data: usize) -> Option<String> {
    const WITHIN: usize = 0x800;
    let mut raw = vec![0u8; WITHIN + 16];
    if data == 0 || !memory.read(data, &mut raw) {
        return None;
    }
    let word = |at: usize| u64::from_le_bytes(raw[at..at + 8].try_into().unwrap_or_default());
    (0..WITHIN).step_by(8).find_map(|at| {
        let (ptr, len) = (word(at) as usize, word(at + 8) as usize);
        if !(6..=160).contains(&len) || ptr < 0x10000 {
            return None;
        }
        let mut text = vec![0u8; len];
        if !memory.read(ptr, &mut text) {
            return None;
        }
        let path = text
            .iter()
            .all(|&c| c.is_ascii_alphanumeric() || b"_:<>, &'".contains(&c));
        (path && text.windows(2).any(|w| w == b"::"))
            .then(|| String::from_utf8_lossy(&text).into_owned())
    })
}

/// The type name Mana's panel fill is made with (Stable 2.0.102170: kept as a `&str` in the
/// component, `0x3c0` bytes into what its `into_any` boxes).
const SURFACE_FILL: &[u8] = b"mana_gpui::gradient_theme::SurfaceFill";
/// The type name of Discord's profile theme layer, which wraps the whole card.
const THEME_SURFACE: &[u8] =
    b"discord_desktop_features_ui::features_ui::profile_theme::ProfileThemeSurface";
/// How much of an element's data is searched for its type name.
const NAME_WITHIN: usize = 0x500;

/// Whether the element whose data is at `data` is the component named `name`: a `&str` of
/// exactly that text among its first [`NAME_WITHIN`] bytes.
fn is_component(memory: &dyn Memory, data: usize, name: &[u8]) -> bool {
    let mut raw = vec![0u8; NAME_WITHIN + 16];
    if data == 0 || !memory.read(data, &mut raw) {
        return false;
    }
    let word = |at: usize| u64::from_le_bytes(raw[at..at + 8].try_into().unwrap_or_default());
    (0..NAME_WITHIN).step_by(8).any(|at| {
        if word(at + 8) != name.len() as u64 {
            return false;
        }
        let mut text = vec![0u8; name.len()];
        memory.read(word(at) as usize, &mut text) && text == name
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::found::View;
    use std::sync::Mutex;

    const USER: u64 = 715_548_813_896_581_222;
    const STATE: usize = 0x5000_0000;

    /// The view's user id word, wherever the running build keeps it.
    struct Id(Option<u64>);

    impl Memory for Id {
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            let at = STATE + crate::hooks::view_layout::current().profile_user;
            match self.0 {
                Some(id) if addr == at && buf.len() == 8 => {
                    buf.copy_from_slice(&id.to_le_bytes());
                    true
                }
                _ => false,
            }
        }
    }

    #[derive(Default)]
    struct Seen {
        drawn: Mutex<Vec<(usize, String)>>,
        places: Mutex<Vec<Place>>,
        cleared: Mutex<Vec<usize>>,
        fail: Option<&'static str>,
    }

    impl BackdropClient for Arc<Seen> {
        fn draw(
            &self,
            _call: &RenderCall,
            div: usize,
            place: Place,
            url: &str,
        ) -> Result<(), String> {
            if let Some(why) = self.fail {
                return Err(why.into());
            }
            self.drawn.lock().unwrap().push((div, url.to_string()));
            self.places.lock().unwrap().push(place);
            Ok(())
        }

        fn clear(&self, body: usize) -> bool {
            self.cleared.lock().unwrap().push(body);
            true
        }
    }

    fn call() -> RenderCall {
        RenderCall {
            view: View::Profile,
            out: 0x100,
            state: STATE,
            window: 0x300,
            cx: 0x400,
        }
    }

    type Said = Arc<Mutex<Vec<String>>>;

    fn backdrop(id: Option<u64>, seen: Arc<Seen>) -> (Backdrop<Arc<Seen>, Id>, Said) {
        let pictures = Arc::new(PictureOverrides::default());
        pictures.set_profiles(vec![(
            phoecord_plugins::usrbg::banner_key(USER),
            "https://raw.githubusercontent.com/phoecord/phoecord-banners/main/k-p-0123abcd.png"
                .into(),
        )]);
        let said = Arc::new(Mutex::new(Vec::new()));
        let log = said.clone();
        let log: LogFn = Arc::new(move |l: &str| log.lock().unwrap().push(l.to_string()));
        (Backdrop::new(seen, Id(id), pictures, log), said)
    }

    #[test]
    fn a_listed_user_gets_their_picture_in_the_body_and_others_nothing() {
        let seen = Arc::new(Seen::default());
        let (b, said) = backdrop(Some(USER), seen.clone());
        b.draw(&call(), 0x700, Place::Body);
        b.draw(&call(), 0x700, Place::Body);
        let drawn = seen.drawn.lock().unwrap().clone();
        assert_eq!(drawn.len(), 2);
        assert_eq!(drawn[0].0, 0x700);
        assert!(drawn[0].1.ends_with("k-p-0123abcd.png"));
        let firsts = said
            .lock()
            .unwrap()
            .iter()
            .filter(|l| l.contains("first picture"))
            .count();
        assert_eq!(firsts, 1, "said once");
        let other = Arc::new(Seen::default());
        let (b, _) = backdrop(Some(USER + 1), other.clone());
        b.draw(&call(), 0x700, Place::Body);
        assert!(other.drawn.lock().unwrap().is_empty());
        // No snowflake there: that view is left alone.
        let (b, said) = backdrop(Some(0x1234), other.clone());
        b.draw(&call(), 0x700, Place::Body);
        assert!(other.drawn.lock().unwrap().is_empty());
        assert!(said.lock().unwrap().is_empty());
    }

    #[test]
    fn a_miss_turns_it_off_once_and_for_the_run() {
        let seen = Arc::new(Seen {
            fail: Some("no image builders"),
            ..Seen::default()
        });
        let (b, said) = backdrop(Some(USER), seen.clone());
        b.draw(&call(), 0x700, Place::Body);
        b.draw(&call(), 0x700, Place::Body);
        let offs: Vec<String> = said
            .lock()
            .unwrap()
            .iter()
            .filter(|l| l.contains(": off"))
            .cloned()
            .collect();
        assert_eq!(offs, ["profile backgrounds: off (no image builders)"]);
        assert!(said.lock().unwrap()[0].contains("first look-up"));
        let (b, said) = backdrop(None, Arc::new(Seen::default()));
        b.draw(&call(), 0x700, Place::Body);
        assert_eq!(
            *said.lock().unwrap(),
            ["profile backgrounds: off (the view's user id cannot be read)"]
        );
    }

    #[test]
    fn the_frame_gets_the_picture_and_the_body_only_a_clear_background() {
        let seen = Arc::new(Seen::default());
        let (b, said) = backdrop(Some(USER), seen.clone());
        b.draw(&call(), 0x700, Place::UnderCard);
        b.draw(&call(), 0x800, Place::Card);
        assert_eq!(*seen.cleared.lock().unwrap(), [0x700]);
        assert_eq!(*seen.places.lock().unwrap(), [Place::Card]);
        assert_eq!(seen.drawn.lock().unwrap()[0].0, 0x800);
        let said = said.lock().unwrap();
        assert!(
            said.iter().any(|l| l.contains("into the card's frame")),
            "{said:?}"
        );
        // Someone without a picture: their body keeps its background.
        let other = Arc::new(Seen::default());
        let (b, _) = backdrop(Some(USER + 1), other.clone());
        b.draw(&call(), 0x700, Place::UnderCard);
        assert!(other.cleared.lock().unwrap().is_empty());
    }

    #[test]
    fn the_veil_is_a_light_gradient_darker_at_the_bottom() {
        let v = veil();
        assert_eq!(v.angle, 180.0, "from the top down");
        assert_eq!(v.from, Hsla::rgb(0, VEIL_TOP));
        assert_eq!(v.to, Hsla::rgb(0, VEIL_BOTTOM));
        const { assert!(0.0 < VEIL_TOP && VEIL_TOP < VEIL_BOTTOM && VEIL_BOTTOM < 0.5) };
    }

    #[test]
    fn a_component_is_told_by_its_type_name() {
        struct Data;
        const AT: usize = 0x7000_0000;
        const NAME: usize = 0x6000_0000;
        impl Memory for Data {
            fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
                if addr == NAME && buf.len() == SURFACE_FILL.len() {
                    buf.copy_from_slice(SURFACE_FILL);
                    return true;
                }
                if addr != AT {
                    return false;
                }
                buf.fill(0);
                buf[0x3c0..0x3c8].copy_from_slice(&(NAME as u64).to_le_bytes());
                buf[0x3c8..0x3d0].copy_from_slice(&(SURFACE_FILL.len() as u64).to_le_bytes());
                true
            }
        }
        assert!(is_component(&Data, AT, SURFACE_FILL));
        assert!(!is_component(
            &Data,
            AT,
            b"mana_gpui::gradient_theme::SurfaceFilX"
        ));
        assert!(!is_component(&Data, AT + 8, SURFACE_FILL));
    }

    #[test]
    fn the_scoped_rules_read_without_a_problem() {
        let read = rules();
        assert!(read.problems.is_empty(), "{:?}", read.problems);
        // One for each selector, and the `::box` one that keeps the paint hook on for the full
        // profile's panel.
        assert_eq!(read.dark.rules.len(), 10, "one rule for each selector");
    }

    /// Byte-addressed memory of a test.
    #[derive(Default)]
    struct Bytes(std::collections::HashMap<usize, u8>);

    impl Bytes {
        fn put(&mut self, at: usize, bytes: &[u8]) {
            for (i, b) in bytes.iter().enumerate() {
                self.0.insert(at + i, *b);
            }
        }
    }

    impl Memory for Bytes {
        fn read(&self, at: usize, out: &mut [u8]) -> bool {
            for (i, b) in out.iter_mut().enumerate() {
                match self.0.get(&(at + i)) {
                    Some(v) => *b = *v,
                    None => return false,
                }
            }
            true
        }
    }

    #[test]
    fn only_the_banners_colours_are_cleared() {
        const CELL: usize = 0x2000;
        let banner = CELL + crate::hooks::banner::BANNER_AT;
        let mut mem = Bytes::default();
        mem.put(0x1000, &(CELL as u64).to_le_bytes());
        mem.put(CELL, &[0; 8 + crate::hooks::banner::BANNER_LEN]);
        // A pointer where the first colour would be (its high half is a denormal), a colour at
        // the second.
        mem.put(banner + 0x40, &0x0000_0231_7a5f_0010u64.to_le_bytes());
        let colour: Vec<u8> = [0.6f32, 0.5, 0.25, 1.0]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        mem.put(banner + 0x50, &colour);
        assert_eq!(banner_alphas(&mem, 0x1000), [banner + 0x50 + 12]);
        // Borrowed, and taken (`None` is 2): nothing.
        mem.put(CELL, &u64::MAX.to_le_bytes());
        assert!(banner_alphas(&mem, 0x1000).is_empty());
        mem.put(CELL, &0u64.to_le_bytes());
        mem.put(banner, &2u32.to_le_bytes());
        assert!(banner_alphas(&mem, 0x1000).is_empty());
    }

    #[test]
    fn a_bare_option_banner_starts_at_its_cell() {
        const CELL: usize = 0x2000;
        let mut mem = Bytes::default();
        mem.put(0x1000, &(CELL as u64).to_le_bytes());
        mem.put(CELL, &[0; 8 + crate::hooks::banner::BANNER_LEN]);
        // Tag 1 and a height: no borrow flag.
        mem.put(CELL, &1u32.to_le_bytes());
        mem.put(CELL + 4, &105f32.to_le_bytes());
        let colour: Vec<u8> = [0.6f32, 0.5, 0.25, 1.0]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        mem.put(CELL + 0x50, &colour);
        assert_eq!(banner_alphas(&mem, 0x1000), [CELL + 0x50 + 12]);
    }

    #[test]
    fn the_cards_content_is_drawn_like_its_frame() {
        let seen = Arc::new(Seen::default());
        let (b, said) = backdrop(Some(USER), seen.clone());
        b.draw(&call(), 0x900, Place::Content);
        assert_eq!(*seen.places.lock().unwrap(), [Place::Content]);
        assert!(
            said.lock()
                .unwrap()
                .iter()
                .any(|l| l.contains("drawn into the card's content"))
        );
    }
}

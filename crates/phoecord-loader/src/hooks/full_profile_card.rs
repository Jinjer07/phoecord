//! A profile background (USRBG's `profileBackgrounds`) in the full profile window, the one
//! "View Full Profile" opens. The popout and the panel beside a DM get theirs in
//! [`super::profile`] and [`super::profile_background`]; this window is another view
//! (`discord_desktop_profile_view::full_profile::FullProfileView`), whose tree is made of the
//! client's UI nodes and becomes GPUI elements only as the window lays it out, so no call of its
//! render can be given the picture. It goes in as the card begins its layout instead, with the
//! element rules' layout hook ([`super::element_rules::layout`]), the way a `::before` does.
//!
//! * **Whose:** the view keeps the viewed user's id, at a place not read yet. Its render's `self`
//!   is read up to [`SCAN`] bytes for user ids ([`choose`]): another person's id is taken before
//!   the account's own, and the one met most often wins. Only an id with a picture is taken, and
//!   another person without one leaves the card as it is (never the account's own picture on
//!   someone else's card). While no account id is known, only the id met most often is taken.
//! * **Which element:** the card is the container of the card's header (`profile-header`, which
//!   holds the banner and the avatar; or its buttons, `profile-buttons`) that is not one of the
//!   tabs' (`profile-tabs`, `profile-tab-body`): the child, on the header's side, of the deepest
//!   container both are in. These are element ids, on the window's ID stack. The column's and the
//!   avatar's names (`fp-card-column`, `profile-card-avatar-face`) are the client's node ids,
//!   which the ID stack does not carry on Stable 2.0.102170 and Canary 2.0.102280 (the client
//!   sets a node's element id with a call of its own), so the first live run found nothing; they
//!   are still taken if a build puts them there. A popout's or a panel's card laid out in the same
//!   window has a `profile-header` too: the header whose chain shares the most containers with the
//!   tabs' is the full profile's ([`closest`]). All is read from one layout of the window and the
//!   card is known by its path (each container's place and name), so the next layout finds it as
//!   it begins: the picture shows from the frame after the window was first laid out.
//! * **What:** a `div` pinned to the card's edges with the picture (cover, the card's corners)
//!   and the veil of the panel's card ([`super::profile_background::veil`]) goes first among the
//!   card's children: painted over the card's own background, under all it holds, taking no
//!   room. The containers in the card down to [`CLEAR_LEVELS`] below it lose their own solid
//!   backgrounds, so the picture shows through; the banner's colour is made clear by
//!   [`super::profile_background::BannerColour`], which asks [`inside`].
//!
//! Each step says once in the loader log what it found, the user ids' places in the view
//! included, so a live run tells what to change. A render after which no picture could go in
//! says why at the next render, with `MISS` in the line: no card found (the names met under the
//! view, which the window lays out right after its render), or a card found and not met again. Read in the files of Windows Stable 2.0.102170
//! and Canary 2.0.102280 (the ids are the same on Linux Canary 2.0.102280 and macOS); not run
//! yet.

use crate::hooks::abi::Memory;
use crate::hooks::element::{ANY_ELEMENT_WORDS, Builders};
use crate::hooks::element_rules::path::{FRAMES, Frame, Stack};
use crate::hooks::guard::LogFn;
use crate::hooks::image::Size;
use crate::hooks::style;
use crate::hooks::view_wrap::{RenderCall, ViewHook};
use phoecord_plugins::picture_overrides::PictureOverrides;
use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

/// The card's avatar, a name on the ID stack of everything inside it.
pub const AVATAR: &[u8] = b"profile-card-avatar-face";
/// The open tab's body, beside the card.
pub const TABS: &[u8] = b"profile-tab-body";
/// The card's column, where the client names it.
pub const COLUMN: &[u8] = b"fp-card-column";
/// The names that mark the card's side: what holds them is in the card. `profile-header` (the
/// banner and the avatar, made by the profile card's header builder for the full profile too)
/// and `profile-buttons` (the card's buttons) are element ids, on the ID stack; the avatar's and
/// the column's names are the client's own node ids, which the window's ID stack does not carry
/// (Stable 2.0.102170 and Canary 2.0.102280 set them apart from the element ids), kept in case a
/// build makes them element ids.
pub const CARD_SIDE: [&[u8]; 3] = [AVATAR, b"profile-header", b"profile-buttons"];
/// The names that mark the tabs' side: `profile-tabs` (the tab bar's element id) and the open
/// tab's body.
pub const TABS_SIDE: [&[u8]; 2] = [TABS, b"profile-tabs"];
/// The names of what the full profile's card holds, from its avatar down to the note field:
/// the deepest container under the view that holds all of them met is the card, where the tabs
/// are laid out apart from it (Stable 2.0.102170, live 2026-12-31: the tab body comes in a layout
/// of its own, and the view's first container wraps the whole window's content).
pub const CARD_CONTENT: [&[u8]; 9] = [
    AVATAR,
    b"profile-avatar",
    b"profile-header",
    b"profile-buttons",
    b"prof-msg",
    b"prof-rel",
    b"prof-more",
    b"mana-field",
    b"rich-text-caret",
];
/// How many chains of the card's side one layout keeps: the popout's and the panel's cards have
/// a `profile-header` too, and the full profile's is the one closest to its tabs.
const CARD_CHAINS: usize = 8;
/// How many container levels below the card lose their own solid backgrounds.
pub const CLEAR_LEVELS: usize = 4;
/// How much of the view is read for user ids: past the last field its build reads (`0x91f` on
/// Stable 2.0.102170).
pub const SCAN: usize = 0x940;
/// How many places of ids the log names.
const SAID_PLACES: usize = 12;
/// How many names met under the view the log gives when no card was found.
const SAID_NAMES: usize = 48;
/// How many renders without a card the log tells of.
const SAID_MISSES: usize = 3;

/// What the card is drawn with, set once by [`start`].
struct Shared {
    builders: Builders,
    pictures: Arc<PictureOverrides>,
    own: Box<dyn Fn() -> Vec<u64> + Send + Sync>,
    log: LogFn,
}

static SHARED: OnceLock<Shared> = OnceLock::new();
/// The user the full profile shows, 0 for none known; and the client's `App`, which the picture
/// is made with.
static USER: AtomicU64 = AtomicU64::new(0);
static APP: AtomicUsize = AtomicUsize::new(0);
/// Turned off for the run after a draw failed.
static OFF: AtomicBool = AtomicBool::new(false);

/// The first time of each step, said once: [`said`].
static SAID: [AtomicBool; 17] = [const { AtomicBool::new(false) }; 17];
const SAID_USER: usize = 0;
const SAID_NO_USER: usize = 1;
const SAID_CARD: usize = 2;
const SAID_DRAWN: usize = 3;
const SAID_NO_PICTURE: usize = 4;
const SAID_CLEARED: usize = 5;
const SAID_NOT_DRAWN: usize = 6;
const SAID_BANNER: usize = 7;
const SAID_UNMET: usize = 8;
const SAID_VIEW: usize = 9;
const SAID_THEME: usize = 10;
const SAID_NO_SPLIT: usize = 11;
const SAID_TABS_ALONE: usize = 12;
const SAID_ROOT: usize = 13;
const SAID_CARD_KIDS: usize = 14;
const SAID_PLACE: usize = 15;
const SAID_PANEL_ARMED: usize = 16;
/// How many cleared containers the log names.
const SAID_CLEARS: usize = 12;
/// How many names one log line gives.
const NAMES_PER_LINE: usize = 16;
/// How many renders without a card were told of.
static MISSES: AtomicUsize = AtomicUsize::new(0);

fn said(step: usize, line: impl FnOnce() -> String) {
    if let Some(shared) = SHARED.get()
        && !SAID[step].swap(true, Ordering::AcqRel)
    {
        (shared.log)(&line());
    }
}

/// Draws the full profile's backgrounds from now on with `builders` (with styling, layout and
/// images), the pictures in `pictures`; `own` are the account's ids. `false` when it was set
/// already.
pub fn start(
    builders: Builders,
    pictures: Arc<PictureOverrides>,
    own: Box<dyn Fn() -> Vec<u64> + Send + Sync>,
    log: LogFn,
) -> bool {
    SHARED
        .set(Shared {
            builders,
            pictures,
            own,
            log,
        })
        .is_ok()
}

/// One container of a path: its place among its parent's children and its own name's hash.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Key {
    pub place: Option<(u32, u32)>,
    pub name: Option<u64>,
}

fn hash(name: &[u8]) -> u64 {
    // FNV-1a: stable within the run, which is all a path needs.
    name.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// The keys of `frames`, their own names read from `stack`.
fn keys(frames: &[Frame], stack: Stack<'_>) -> Vec<Key> {
    frames
        .iter()
        .map(|frame| Key {
            place: frame.place,
            name: frame
                .named
                .then(|| frame.id_len.checked_sub(1).and_then(|at| stack.name(at)))
                .flatten()
                .map(hash),
        })
        .collect()
}

/// The containers of one layout of the window that hold the card's side, the tabs and the named
/// column: their `Div`s and keys, outermost first.
#[derive(Default)]
struct Pass {
    card_side: Vec<Vec<(usize, Key)>>,
    tabs: Option<Vec<(usize, Key)>>,
    column: Option<Vec<Key>>,
    /// The chains for the log ([`describe`]), the card side's in step with `card_side`.
    card_said: Vec<String>,
    tabs_said: Option<String>,
}

/// A chain for the log: each container's depth, its place among its parent's children and its
/// own name, outermost first.
fn describe(chain: &[Frame], stack: Stack<'_>) -> String {
    chain
        .iter()
        .enumerate()
        .map(|(i, frame)| {
            let place = frame
                .place
                .map_or(String::new(), |(at, of)| format!("({at}/{of})"));
            let name = frame
                .named
                .then(|| frame.id_len.checked_sub(1).and_then(|at| stack.name(at)))
                .flatten()
                .map_or(String::new(), |n| {
                    format!(" #{}", String::from_utf8_lossy(n))
                });
            format!("{i}{place}{name}")
        })
        .collect::<Vec<_>>()
        .join(" > ")
}

/// Where the card is in the chain of the avatar and that of the tabs: the index, on the avatar's
/// chain, of the first container that is not in both. `None` when one holds the other.
pub fn split(avatar: &[usize], tabs: &[usize]) -> Option<usize> {
    let common = avatar.iter().zip(tabs).take_while(|(a, b)| a == b).count();
    (common < avatar.len() && common < tabs.len()).then_some(common)
}

/// Which of the card's side's chains goes with the tabs' chain: the one that shares the most
/// containers with it (the full profile's own card, not a popout's or a panel's that is laid out
/// in the same window), the first on a tie. Its index and where it splits from the tabs.
pub fn closest(card_side: &[Vec<usize>], tabs: &[usize]) -> Option<(usize, usize)> {
    card_side
        .iter()
        .enumerate()
        .filter_map(|(i, chain)| split(chain, tabs).map(|at| (i, at)))
        .fold(None, |best, (i, at)| match best {
            Some((_, most)) if most >= at => best,
            _ => Some((i, at)),
        })
}

thread_local! {
    static PASS: RefCell<Pass> = RefCell::default();
    /// The card's path, from an earlier layout.
    static LEARNED: RefCell<Option<Vec<Key>>> = const { RefCell::new(None) };
    /// The card with a picture being laid out: its frame's depth and its `Div`.
    static INSIDE: Cell<Option<(usize, usize)>> = const { Cell::new(None) };
    static WATCH: RefCell<Watch> = RefCell::default();
    /// The learned card came from the names under the view, not from the tabs: a later render
    /// may find it better.
    static FROM_VIEW: Cell<bool> = const { Cell::new(false) };
    /// The path of the container inside the card that holds the card's own fill.
    static FILL: RefCell<Option<Vec<Key>>> = const { RefCell::new(None) };
    /// The paths of the containers whose clearing was said.
    static CLEARED: RefCell<Vec<Vec<Key>>> = const { RefCell::new(Vec::new()) };
    /// How many containers were looked at for a fill.
    static FILL_SCANS: Cell<usize> = const { Cell::new(0) };
}

/// What the layouts after one render of the full profile's view met, for the log: the next
/// render says it when no card was found ([`say_watch`]), so a miss is plain in `loader.log`.
#[derive(Default)]
struct Watch {
    /// A render was watched.
    rendered: bool,
    /// The depth the view's containers are laid out from (the window lays a view out right
    /// after its render), until a container above it begins.
    view: Option<usize>,
    /// How many containers were laid out under the view.
    containers: usize,
    /// The names met under the view, each once.
    names: Vec<String>,
    /// Whether a name of [`CARD_SIDE`] and of [`TABS_SIDE`] was met in the window.
    card_side: bool,
    tabs_side: bool,
    /// The learned card was met again where it may get the picture.
    met: bool,
    /// The path of the first container laid out under the view, the card where the view holds
    /// the card and not the tabs ([`say_watch`]).
    root: Option<Vec<Key>>,
    /// The deepest chain every container with a name of [`CARD_CONTENT`] under the view is in:
    /// `Div`s and keys, outermost first, and how it reads for the log.
    common: Option<Vec<(usize, Key)>>,
    common_said: String,
    /// The names of [`CARD_CONTENT`] met under the view.
    content: Vec<&'static [u8]>,
    /// A name of [`CARD_SIDE`] was met under the view.
    card_in_view: bool,
}

/// Counts the container at `depth` and keeps its names when it is laid out under the watched
/// view.
fn watch_container(chain: &[Frame], depth: usize, stack: Stack<'_>) {
    let _ = WATCH.try_with(|watch| {
        let Ok(mut watch) = watch.try_borrow_mut() else {
            return;
        };
        let Some(from) = watch.view else {
            return;
        };
        if depth < from {
            watch.view = None;
            return;
        }
        if watch.containers == 0 {
            watch.root = Some(keys(&chain[..=depth], stack));
            said(SAID_VIEW, || {
                format!(
                    "profile backgrounds: the full profile's view is laid out right after its render, from {from} containers deep"
                )
            });
        }
        watch.containers += 1;
        let since = depth
            .checked_sub(1)
            .map_or(0, |parent| chain[parent].id_len.min(stack.len()));
        let mut content = false;
        for name in stack.names(since) {
            if let Some(known) = CARD_CONTENT.iter().find(|&&n| n == name) {
                content = true;
                if !watch.content.contains(known) {
                    watch.content.push(known);
                }
            }
        }
        if content {
            let own: Vec<(usize, Key)> = chain[..=depth]
                .iter()
                .map(|f| f.div)
                .zip(keys(&chain[..=depth], stack))
                .collect();
            let common = match watch.common.take() {
                None => own,
                Some(mut common) => {
                    let shared = common
                        .iter()
                        .zip(&own)
                        .take_while(|((a, _), (b, _))| a == b)
                        .count();
                    common.truncate(shared);
                    common
                }
            };
            watch.common_said = describe(&chain[..common.len().min(depth + 1)], stack);
            watch.common = Some(common);
        }
        for name in stack.names(since) {
            if watch.names.len() >= SAID_NAMES {
                break;
            }
            let name = String::from_utf8_lossy(name);
            if !watch.names.iter().any(|n| *n == name) {
                watch.names.push(name.into_owned());
            }
        }
    });
}

/// Whether the container being laid out is under the full profile's view, right after its render.
fn in_watched_view() -> bool {
    WATCH
        .try_with(|watch| watch.try_borrow().is_ok_and(|w| w.view.is_some()))
        .unwrap_or(false)
}

/// Notes that a container with a name of the card's side or of the tabs' side was laid out.
fn watch_landmarks(card_side: bool, tabs_side: bool) {
    let _ = WATCH.try_with(|watch| {
        if let Ok(mut watch) = watch.try_borrow_mut() {
            watch.card_side |= card_side;
            watch.tabs_side |= tabs_side;
        }
    });
}

/// Notes that a name of the card's side was met under the view.
fn watch_card_in_view() {
    let _ = WATCH.try_with(|watch| {
        if let Ok(mut watch) = watch.try_borrow_mut() {
            watch.card_in_view = true;
        }
    });
}

/// Notes that the learned card was met again where it may get the picture.
fn watch_met() {
    let _ = WATCH.try_with(|watch| {
        if let Ok(mut watch) = watch.try_borrow_mut() {
            watch.met = true;
        }
    });
}

/// Starts watching the layouts after a render of the view, `depth` containers deep.
fn watch_render(depth: usize) {
    let _ = WATCH.try_with(|watch| {
        if let Ok(mut watch) = watch.try_borrow_mut() {
            *watch = Watch {
                rendered: true,
                view: Some(depth),
                ..Watch::default()
            };
        }
    });
}

/// Says, at the next render, what the layouts after the last one met when no picture could go
/// in: no card found (with the names met under the view), or a card found once and not met again.
/// `user` is the user the full profile shows, 0 for none.
fn say_watch(user: u64) {
    let Ok(watch) =
        WATCH.try_with(|watch| watch.try_borrow_mut().map(|mut w| std::mem::take(&mut *w)))
    else {
        return;
    };
    let Ok(watch) = watch else {
        return;
    };
    if !watch.rendered || user == 0 {
        return;
    }
    let learned = LEARNED
        .try_with(|l| l.borrow().as_ref().map(Vec::len))
        .ok()
        .flatten();
    // A card taken from the names under the view follows them as they change.
    if learned.is_some()
        && FROM_VIEW.try_with(Cell::get).unwrap_or(false)
        && let Some((path, said_how)) = common_card(&watch)
    {
        let changed = LEARNED
            .try_with(|l| {
                let mut l = l.borrow_mut();
                let changed = l.as_ref() != Some(&path);
                *l = Some(path.clone());
                changed
            })
            .unwrap_or(false);
        if changed {
            crate::hooks::element_rules::refresh::want_frame();
            if let Some(shared) = SHARED.get() {
                (shared.log)(&format!(
                    "profile backgrounds: the full profile's card moved to the deepest container holding its names ({said_how}), {} containers deep: {}",
                    path.len(),
                    watch.common_said
                ));
            }
        }
    }
    match learned {
        None => {
            let Some(shared) = SHARED.get() else {
                return;
            };
            if MISSES.fetch_add(1, Ordering::AcqRel) < SAID_MISSES {
                let met = |m: bool| if m { "met" } else { "not met" };
                (shared.log)(&format!(
                    "profile backgrounds: MISS, the full profile's card was not found after its render (user {user}): {} containers laid out under the view; the card's side ({}) {} ({} under the view), the tabs' side ({}) {}; {} names met under the view, in the lines below",
                    watch.containers,
                    names(&CARD_SIDE),
                    met(watch.card_side),
                    met(watch.card_in_view),
                    names(&TABS_SIDE),
                    met(watch.tabs_side),
                    watch.names.len(),
                ));
                for (i, part) in watch.names.chunks(NAMES_PER_LINE).enumerate() {
                    (shared.log)(&format!(
                        "profile backgrounds: names under the full profile's view, part {}: [{}]",
                        i + 1,
                        part.join(", ")
                    ));
                }
            }
            // The view holds the card and no tabs were split from it: the deepest container
            // holding all the card's names met under the view is the card, else the view's own
            // first container.
            if let Some((path, said_how)) = common_card(&watch) {
                let len = path.len();
                let _ = LEARNED.try_with(|l| *l.borrow_mut() = Some(path));
                let _ = FROM_VIEW.try_with(|f| f.set(true));
                crate::hooks::element_rules::refresh::want_frame();
                said(SAID_CARD, || {
                    format!(
                        "profile backgrounds: the full profile's card taken as the deepest container holding its names ({said_how}), {len} containers deep: {}",
                        watch.common_said
                    )
                });
            } else if let (true, Some(root)) = (watch.card_in_view, watch.root) {
                let len = root.len();
                let _ = LEARNED.try_with(|l| *l.borrow_mut() = Some(root));
                crate::hooks::element_rules::refresh::want_frame();
                said(SAID_CARD, || {
                    format!(
                        "profile backgrounds: the full profile's card taken as its view's first container, {len} containers deep (its header met under the view, no card split from the tabs)"
                    )
                });
            }
        }
        Some(len) if !watch.met => said(SAID_UNMET, || {
            format!(
                "profile backgrounds: MISS, the full profile's card was found ({len} containers deep) but not laid out again on that path after a render (user {user}), or a theme's ::before is on it"
            )
        }),
        Some(_) => {}
    }
}

/// The card the names under the view make: the deepest container holding every container with
/// a name of [`CARD_CONTENT`], once two of them were met, deeper than the view's first
/// container. Its path and the names, for the log.
fn common_card(watch: &Watch) -> Option<(Vec<Key>, String)> {
    let common = watch.common.as_ref()?;
    let root = watch.root.as_ref().map_or(0, Vec::len);
    if watch.content.len() < 2 || common.len() <= root {
        return None;
    }
    Some((
        common.iter().map(|&(_, k)| k).collect(),
        names(&watch.content),
    ))
}

/// `names` for the log.
fn names(names: &[&[u8]]) -> String {
    names
        .iter()
        .map(|n| String::from_utf8_lossy(n).into_owned())
        .collect::<Vec<_>>()
        .join(" / ")
}

/// What [`container`] asks of the layout.
pub enum Asked {
    Nothing,
    /// Put this element among the container's children at this place (0 first, after a fill
    /// otherwise), as a `::before`.
    At([usize; ANY_ELEMENT_WORDS], usize),
    /// Make the container's own solid background clear.
    Clear,
}

/// The builders the picture is made with, once [`start`] set them.
pub fn builders() -> Option<&'static Builders> {
    SHARED.get().map(|shared| &shared.builders)
}

/// Run as the `Div` whose frame is `depth` begins its layout, its frame pushed and its style not
/// read yet: learns where the card is, and asks for the picture when this is the card of a user
/// with one and `may_draw` (no theme's `::before` goes there). `stack` is the window's ID stack
/// now.
///
/// # Safety
/// On the UI thread, from the element rules' layout hook: `div` is the live `Div`, which has
/// read neither its style nor its children.
pub unsafe fn container(div: usize, depth: usize, stack: Stack<'_>, may_draw: bool) -> Asked {
    let Some(shared) = SHARED.get() else {
        return Asked::Nothing;
    };
    if OFF.load(Ordering::Acquire) {
        return Asked::Nothing;
    }
    if depth == 0 {
        // A new layout: the old one's chains are done.
        let _ = PASS.try_with(|pass| pass.replace(Pass::default()));
        let _ = INSIDE.try_with(|inside| inside.set(None));
    }
    FRAMES
        .try_with(|frames| {
            let Ok(frames) = frames.try_borrow() else {
                return Asked::Nothing;
            };
            match frames.get(..=depth) {
                // SAFETY: forwarded.
                Some(chain) => unsafe { lay_out(shared, chain, div, depth, stack, may_draw) },
                None => Asked::Nothing,
            }
        })
        .unwrap_or(Asked::Nothing)
}

/// [`container`] with the frames from the outermost to the `Div`'s own.
///
/// # Safety
/// As [`container`].
unsafe fn lay_out(
    shared: &Shared,
    chain: &[Frame],
    div: usize,
    depth: usize,
    stack: Stack<'_>,
    may_draw: bool,
) -> Asked {
    watch_container(chain, depth, stack);
    // Inside the pictured card: its containers lose their own backgrounds, and the one with the
    // card's own fill gets the picture after it.
    if let Ok(Some((card_depth, card))) = INSIDE.try_with(Cell::get) {
        if depth > card_depth && chain[card_depth].div == card {
            // SAFETY: forwarded.
            if let Some(asked) = unsafe { fill_inside(shared, chain, div, depth, stack, may_draw) }
            {
                return asked;
            }
            if depth - card_depth <= CLEAR_LEVELS {
                said(SAID_CLEARED, || {
                    format!(
                        "profile backgrounds: the full profile's card lets its picture show through ({CLEAR_LEVELS} levels)"
                    )
                });
                say_cleared(chain, depth, stack, div);
                return Asked::Clear;
            }
            return Asked::Nothing;
        }
        let _ = INSIDE.try_with(|inside| inside.set(None));
    }
    note(chain, depth, stack);
    let learned = LEARNED.try_with(|l| {
        l.borrow()
            .as_ref()
            .is_some_and(|path| path.len() == depth + 1 && *path == keys(chain, stack))
    });
    if learned != Ok(true) {
        return Asked::Nothing;
    }
    if !may_draw {
        said(SAID_THEME, || {
            "profile backgrounds: the full profile's card has a theme's ::before, which wins".into()
        });
        return Asked::Nothing;
    }
    watch_met();
    let _ = INSIDE.try_with(|inside| inside.set(Some((depth, div))));
    // SAFETY: the caller's live `Div`, whose children are not laid out yet.
    let fills = unsafe { fills_of(div) };
    said(SAID_CARD_KIDS, || {
        format!(
            "profile backgrounds: the full profile's card's children: [{}]",
            // SAFETY: as above.
            unsafe { kinds_of(div) }
        )
    });
    let at = match mode() {
        Mode::Inner(_)
            if fills == 0 && FILL.try_with(|f| f.borrow().is_some()).unwrap_or(false) =>
        {
            // The picture goes into the container inside the card.
            return Asked::Nothing;
        }
        Mode::Inner(_) => fills,
        // SAFETY: the caller's live `Div`, its children not laid out yet.
        Mode::Card(at) => unsafe { card_place(div, fills, at) },
    };
    said(SAID_PLACE, || {
        format!(
            "profile backgrounds: the full profile's picture goes in the card at child {at} ({:?}; {MODE_VAR} picks another)",
            mode()
        )
    });
    // SAFETY: forwarded.
    match unsafe { picture(shared, div) } {
        Some(element) => Asked::At(element, at),
        None => Asked::Nothing,
    }
}

/// The variable that picks where the picture goes, for a live run without a new build:
/// `card` (the default: in the card, after its first child when that is an element of the
/// client's and not a `Div`, the box it paints the card's panel with), `card:N` (in the card at
/// child `N`), `inner` or `inner:N` (in the container under the card that holds the avatar, first
/// or at child `N`).
const MODE_VAR: &str = "PHOECORD_FULL_PROFILE_PICTURE";

/// Where the picture goes ([`MODE_VAR`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Card(Option<usize>),
    Inner(Option<usize>),
}

/// [`MODE_VAR`] read.
pub fn parse_mode(value: Option<&str>) -> Mode {
    let Some(value) = value.map(str::trim) else {
        return Mode::Card(None);
    };
    let (kind, at) = value
        .split_once(':')
        .map_or((value, None), |(k, n)| (k, n.trim().parse().ok()));
    match kind {
        "inner" => Mode::Inner(at),
        _ => Mode::Card(at),
    }
}

fn mode() -> Mode {
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| parse_mode(std::env::var(MODE_VAR).ok().as_deref()))
}

/// The child of the card at `div` the picture goes in at: after its fills, else `at`, else after
/// a first child that is not a `Div` (the box the client paints the card's panel with, live
/// 2026-12-31: a picture under it is hidden, one inside the content's container covers the
/// content), else first.
///
/// # Safety
/// `div` is a live `Div` whose children are not laid out yet.
unsafe fn card_place(div: usize, fills: usize, at: Option<usize>) -> usize {
    // SAFETY: the caller's live `Div`.
    let kids = unsafe { crate::hooks::element_rules::layout::children(div as *mut u8) };
    let len = kids.as_ref().map_or(0, |k| k.len());
    if fills > 0 {
        return fills;
    }
    if let Some(at) = at {
        return at.min(len);
    }
    // First: the client's element paints the card's panel and its content together (live
    // 2026-12-31, no child place works), so the picture goes under both and the panel's own
    // quad is made clear as it is painted ([`quad`]).
    let _ = kids;
    0
}

/// The alphas of the full profile picture's veil: the panel's veil's, a hair off, so its quad
/// tells the paint hook where the card's picture is ([`quad`]).
pub const MARK_TOP: f32 = 0.2003;
pub const MARK_BOTTOM: f32 = 0.4503;

/// The veil of the full profile's picture: the panel's, marked ([`MARK_TOP`]).
fn marked_veil() -> style::Gradient {
    style::Gradient {
        angle: 180.0,
        from: style::Hsla::rgb(0, MARK_TOP),
        to: style::Hsla::rgb(0, MARK_BOTTOM),
    }
}

/// The card's picture being painted: where its veil was painted, how many quads may still come
/// before the card's panel, how many panels were made clear.
#[derive(Clone, Copy)]
struct Armed {
    bounds: [f32; 4],
    left: u32,
    cleared: u8,
}

/// How many quads after the picture's veil the card's panel is looked for in.
const PANEL_WITHIN: u32 = 200;
/// How many panel quads one picture makes clear.
const PANELS: u8 = 2;
/// How many cleared panels the log names.
const SAID_PANELS: usize = 6;
static PANELS_SAID: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    static ARMED: Cell<Option<Armed>> = const { Cell::new(None) };
}

/// What the paint hook does with a quad.
#[derive(Debug, PartialEq, Eq)]
pub enum QuadVerdict {
    Pass,
    /// Paint it with no fill: the full profile card's own panel, which the client paints over
    /// the picture together with the card's content.
    Clear,
}

/// Run by the paint hook for each quad, before it is painted: `background` its `Background`'s
/// bytes (a tag word first, 0 for a solid colour), `solid` its solid colour, `bounds` its origin
/// and size. The picture's veil arms it; the next big filled quads inside the veil's bounds
/// (the card's panel, as wide as the card's column and nearly as tall as the card) are made
/// clear, up to [`PANELS`] within [`PANEL_WITHIN`] quads.
pub fn quad(background: &[u8], solid: [f32; 4], bounds: [f32; 4]) -> QuadVerdict {
    let gradient = background.get(..4).is_some_and(|tag| tag != [0; 4]);
    if gradient && marked(background) {
        let first = ARMED.try_with(|a| a.get().is_none()).unwrap_or(false);
        let _ = ARMED.try_with(|a| {
            a.set(Some(Armed {
                bounds,
                left: PANEL_WITHIN,
                cleared: 0,
            }))
        });
        if first {
            said(SAID_PANEL_ARMED, || {
                format!(
                    "profile backgrounds: the full profile's picture painted at {bounds:?}; its card's panel is looked for after it"
                )
            });
        }
        return QuadVerdict::Pass;
    }
    let Ok(Some(mut armed)) = ARMED.try_with(Cell::get) else {
        return QuadVerdict::Pass;
    };
    armed.left = armed.left.saturating_sub(1);
    let filled = gradient || solid[3] > 0.0;
    let verdict = if filled && is_panel(armed.bounds, bounds) {
        armed.cleared += 1;
        if PANELS_SAID.fetch_add(1, Ordering::AcqRel) < SAID_PANELS
            && let Some(shared) = SHARED.get()
        {
            (shared.log)(&format!(
                "profile backgrounds: the full profile's card panel made clear: bounds {bounds:?} (picture {:?}), colour {solid:?}{}",
                armed.bounds,
                if gradient { ", a gradient" } else { "" }
            ));
        }
        QuadVerdict::Clear
    } else {
        QuadVerdict::Pass
    };
    let next = (armed.left > 0 && armed.cleared < PANELS).then_some(armed);
    let _ = ARMED.try_with(|a| a.set(next));
    verdict
}

/// Whether `background`'s floats hold the marked veil's alphas.
fn marked(background: &[u8]) -> bool {
    let floats: Vec<f32> = background
        .as_chunks::<4>()
        .0
        .iter()
        .map(|w| f32::from_ne_bytes(*w))
        .collect();
    floats.contains(&MARK_TOP) && floats.contains(&MARK_BOTTOM)
}

/// Whether a quad at `bounds` is the card's panel under the picture at `picture` (origin and
/// size each): inside it, at least 30 % of its width and 70 % of its height.
pub fn is_panel(picture: [f32; 4], bounds: [f32; 4]) -> bool {
    let [px, py, pw, ph] = picture;
    let [x, y, w, h] = bounds;
    let slack = 2.0;
    x >= px - slack
        && y >= py - slack
        && x + w <= px + pw + slack
        && y + h <= py + ph + slack
        && w >= 0.3 * pw
        && h >= 0.7 * ph
}

/// How many levels below the card a container with the client's fill is looked for.
const FILL_LEVELS: usize = 8;
/// How many containers are looked at for a fill in a run before the search stops.
const MAX_FILL_SCANS: usize = 4000;

/// For a container `depth` deep inside the pictured card: the picture after its fill (Mana's
/// `SurfaceFill`, the card's opaque panel, which a cleared background does not reach) where it
/// is the container learned to hold it, and learns it when it is the first one met with a fill.
/// `None` for any other container.
///
/// # Safety
/// As [`container`].
unsafe fn fill_inside(
    shared: &Shared,
    chain: &[Frame],
    div: usize,
    depth: usize,
    stack: Stack<'_>,
    may_draw: bool,
) -> Option<Asked> {
    let card_depth = INSIDE.try_with(Cell::get).ok().flatten()?.0;
    if depth - card_depth > FILL_LEVELS {
        return None;
    }
    let learned = FILL
        .try_with(|f| {
            f.borrow()
                .as_ref()
                .map(|path| path.len() == depth + 1 && *path == keys(chain, stack))
        })
        .ok()
        .flatten();
    match learned {
        Some(true) => {
            // SAFETY: the caller's live `Div`.
            let mut fills = unsafe { fills_of(div) };
            if let Mode::Inner(Some(at)) = mode() {
                // SAFETY: as above.
                let len = unsafe { crate::hooks::element_rules::layout::children(div as *mut u8) }
                    .map_or(0, |kids| kids.len());
                fills = fills.max(at.min(len));
            }
            if !may_draw {
                return Some(Asked::Nothing);
            }
            // SAFETY: forwarded.
            Some(match unsafe { picture(shared, div) } {
                Some(element) => Asked::At(element, fills),
                None => Asked::Nothing,
            })
        }
        Some(false) => None,
        None => {
            // The container right under the card that holds its avatar: what paints the left
            // card's panel (no `Div` background, live 2026-12-31) is the element that renders it,
            // so the picture goes inside it, over that panel.
            let avatar = stack
                .names(
                    depth
                        .checked_sub(1)
                        .map_or(0, |parent| chain[parent].id_len.min(stack.len())),
                )
                .any(|n| n == AVATAR || n == b"profile-avatar");
            if avatar && depth > card_depth && matches!(mode(), Mode::Inner(_)) {
                let inner = &chain[..=card_depth + 1];
                let path = keys(inner, stack);
                let _ = FILL.try_with(|f| *f.borrow_mut() = Some(path));
                crate::hooks::element_rules::refresh::want_frame();
                (shared.log)(&format!(
                    "profile backgrounds: the full profile's picture goes into the container under the card that holds the avatar, from the next layout: {}; its children: [{}]",
                    describe(inner, stack),
                    // SAFETY: a live `Div` on the chain, whose layout is under way.
                    unsafe { kinds_of(inner[card_depth + 1].div) }
                ));
                return None;
            }
            let scans = FILL_SCANS
                .try_with(|n| {
                    n.set(n.get() + 1);
                    n.get()
                })
                .unwrap_or(usize::MAX);
            // SAFETY: the caller's live `Div`.
            if scans > MAX_FILL_SCANS || unsafe { fills_of(div) } == 0 {
                return None;
            }
            let path = keys(chain, stack);
            let _ = FILL.try_with(|f| *f.borrow_mut() = Some(path));
            crate::hooks::element_rules::refresh::want_frame();
            (shared.log)(&format!(
                "profile backgrounds: the full profile's card's own fill is {} levels below the card, at {}; children [{}]: the picture goes after it from the next layout",
                depth - card_depth,
                describe(chain, stack),
                // SAFETY: as above.
                unsafe { kinds_of(div) }
            ));
            None
        }
    }
}

/// Where the picture goes among the children of the `Div` at `div`: after its last fill, 0
/// without one.
///
/// # Safety
/// `div` is a live `Div` whose children are not laid out yet, on the UI thread.
unsafe fn fills_of(div: usize) -> usize {
    let memory = crate::hooks::ProcessMemory;
    // SAFETY: the caller's live `Div`.
    unsafe { crate::hooks::element_rules::layout::children(div as *mut u8) }.map_or(0, |kids| {
        kids.iter()
            .rposition(|k| super::profile_background::is_fill(&memory, k[1]))
            .map_or(0, |last| last + 1)
    })
}

/// What the children of the `Div` at `div` are, for the log: `fill`, `theme` or `?` each.
///
/// # Safety
/// As [`fills_of`].
unsafe fn kinds_of(div: usize) -> String {
    let memory = crate::hooks::ProcessMemory;
    // SAFETY: the caller's live `Div`.
    unsafe { crate::hooks::element_rules::layout::children(div as *mut u8) }.map_or_else(
        || "none read".into(),
        |kids| {
            kids.iter()
                .map(|k| {
                    let kind = super::profile_background::kind_of(&memory, k[1]);
                    let div = crate::hooks::element_rules::layout::is_div_element(k);
                    let name = super::profile_background::type_name_in(&memory, k[1])
                        .unwrap_or_else(|| "no type name".into());
                    format!(
                        "{kind} {} vtable {:#x} ({name})",
                        if div { "div" } else { "element" },
                        k[2]
                    )
                })
                .collect::<Vec<_>>()
                .join("; ")
        },
    )
}

/// Says each container inside the card whose background is cleared, once per path.
fn say_cleared(chain: &[Frame], depth: usize, stack: Stack<'_>, div: usize) {
    let Some(shared) = SHARED.get() else {
        return;
    };
    let path = keys(chain, stack);
    let new = CLEARED
        .try_with(|c| {
            let mut c = c.borrow_mut();
            if c.len() >= SAID_CLEARS || c.contains(&path) {
                return false;
            }
            c.push(path);
            true
        })
        .unwrap_or(false);
    if new {
        (shared.log)(&format!(
            "profile backgrounds: cleared in the full profile's card, {depth} deep: {}; its children: [{}]",
            describe(chain, stack),
            // SAFETY: the live `Div` being laid out, its children not laid out yet.
            unsafe { kinds_of(div) }
        ));
    }
}

/// Keeps what this container's names say of the avatar, the tabs and the column, and learns the
/// card's path once both chains are known.
fn note(chain: &[Frame], depth: usize, stack: Stack<'_>) {
    let since = depth
        .checked_sub(1)
        .map_or(0, |parent| chain[parent].id_len.min(stack.len()));
    let mut found = [false; 3];
    for name in stack.names(since) {
        found[0] |= CARD_SIDE.contains(&name);
        found[1] |= TABS_SIDE.contains(&name);
        found[2] |= name == COLUMN;
    }
    watch_landmarks(found[0], found[1]);
    // The card's side only under the full profile's view: a popout's or a panel's header
    // elsewhere in the window never makes a card of a container outside it. The tabs may be in a
    // view of their own beside it, laid out after it in the same layout.
    if !in_watched_view() {
        found[0] = false;
        found[2] = false;
    } else if found[0] {
        watch_card_in_view();
    }
    if found == [false; 3] {
        return;
    }
    let learned = PASS.try_with(|pass| {
        let mut pass = pass.borrow_mut();
        let with_keys = || {
            chain
                .iter()
                .map(|f| f.div)
                .zip(keys(chain, stack))
                .collect::<Vec<_>>()
        };
        if found[0] && pass.card_side.len() < CARD_CHAINS {
            pass.card_side.push(with_keys());
            pass.card_said.push(describe(chain, stack));
        }
        if found[1] && pass.tabs.is_none() {
            pass.tabs = Some(with_keys());
            pass.tabs_said = Some(describe(chain, stack));
        }
        if found[2] && pass.column.is_none() {
            pass.column = Some(keys(chain, stack));
        }
        if let Some(column) = &pass.column {
            return Some((column.clone(), "its name"));
        }
        let tabs = pass.tabs.as_ref()?;
        if pass.card_side.is_empty() {
            said(SAID_TABS_ALONE, || {
                format!(
                    "profile backgrounds: the full profile's tabs were laid out with no card's side under the view in the same layout (tabs: {})",
                    pass.tabs_said.as_deref().unwrap_or("")
                )
            });
            return None;
        }
        let divs = |c: &[(usize, Key)]| c.iter().map(|&(d, _)| d).collect::<Vec<_>>();
        let chains: Vec<Vec<usize>> = pass.card_side.iter().map(|c| divs(c)).collect();
        let tab_divs = divs(tabs);
        let Some((which, at)) = closest(&chains, &tab_divs) else {
            said(SAID_NO_SPLIT, || {
                let why: Vec<String> = chains
                    .iter()
                    .zip(&pass.card_said)
                    .map(|(chain, said)| {
                        let common = chain.iter().zip(&tab_divs).take_while(|(a, b)| a == b).count();
                        format!(
                            "[{} deep, {common} shared with the tabs, {}: {said}]",
                            chain.len(),
                            if common >= chain.len() { "the tabs hold it" } else { "it holds the tabs" }
                        )
                    })
                    .collect();
                format!(
                    "profile backgrounds: MISS, the full profile's card's side and tabs were met but no card split them: card side {}; tabs ({} deep): {}",
                    why.join(" "),
                    tab_divs.len(),
                    pass.tabs_said.as_deref().unwrap_or("")
                )
            });
            return None;
        };
        let card_said = pass.card_said.get(which).cloned().unwrap_or_default();
        let tabs_said = pass.tabs_said.clone().unwrap_or_default();
        said(SAID_ROOT, || {
            format!(
                "profile backgrounds: the full profile's card is container {at} of the card's side (card side: {card_said}; tabs: {tabs_said})"
            )
        });
        Some((
            pass.card_side[which][..=at]
                .iter()
                .map(|&(_, k)| k)
                .collect(),
            "the card's header and the tabs",
        ))
    });
    let Ok(Some((path, how))) = learned else {
        return;
    };
    let _ = FROM_VIEW.try_with(|f| f.set(false));
    let changed = LEARNED
        .try_with(|l| {
            let mut l = l.borrow_mut();
            let changed = l.as_ref() != Some(&path);
            *l = Some(path.clone());
            changed
        })
        .unwrap_or(false);
    if changed {
        // The card is drawn from the next layout on: ask for one.
        crate::hooks::element_rules::refresh::want_frame();
        said(SAID_CARD, || {
            let names: Vec<String> = stack
                .names(0)
                .map(|n| String::from_utf8_lossy(n).into_owned())
                .collect();
            format!(
                "profile backgrounds: the full profile's card found by {how}, {} containers deep (names on the way: {})",
                path.len(),
                names.join(" > ")
            )
        });
    }
}

/// The pinned picture of the full profile's user, for the card at `div`; `None` without a user,
/// a picture or what it is made with.
///
/// # Safety
/// As [`container`].
unsafe fn picture(shared: &Shared, div: usize) -> Option<[usize; ANY_ELEMENT_WORDS]> {
    let user = USER.load(Ordering::Acquire);
    if user == 0 {
        said(SAID_NO_USER, || {
            "profile backgrounds: the full profile's card is laid out with no user known".into()
        });
        return None;
    }
    let Some(url) = shared.pictures.profile(user) else {
        said(SAID_NO_PICTURE, || {
            format!("profile backgrounds: the full profile's user has no picture (user {user})")
        });
        return None;
    };
    let images = shared.builders.images?;
    let memory = crate::hooks::ProcessMemory;
    // SAFETY: the caller's live `Div`, on the UI thread.
    let corners = unsafe { shared.builders.style_of(&memory, div) }
        .and_then(|(_, bytes)| style::corners_in(&bytes));
    let app = APP.load(Ordering::Acquire);
    // SAFETY: on the UI thread during a layout; the picture is used once, right here.
    let image = unsafe { images.served_image_rounded(&url, Size::Fill, app, true, corners) }?;
    // SAFETY: as above; the element is made now and handed to the layout once.
    match unsafe {
        shared
            .builders
            .backdrop_child(image.element, marked_veil(), corners)
    } {
        Ok(Some(element)) => {
            said(SAID_DRAWN, || {
                format!(
                    "profile backgrounds: first picture drawn into the full profile's card (user {user}, {url})"
                )
            });
            Some(element)
        }
        Ok(None) => {
            said(SAID_NOT_DRAWN, || {
                "profile backgrounds: the full profile's picture was not made (no styling)".into()
            });
            None
        }
        Err(e) => {
            OFF.store(true, Ordering::Release);
            (shared.log)(&format!(
                "profile backgrounds: off in the full profile ({e:?})"
            ));
            None
        }
    }
}

/// Whether the window lays out inside a full profile card with a picture now (the banner's
/// colour is then made clear).
pub fn inside() -> bool {
    let Ok(Some((depth, card))) = INSIDE.try_with(Cell::get) else {
        return false;
    };
    let on = FRAMES
        .try_with(|frames| {
            frames
                .try_borrow()
                .is_ok_and(|frames| frames.get(depth).is_some_and(|f| f.div == card))
        })
        .unwrap_or(false);
    if on {
        said(SAID_BANNER, || {
            "profile backgrounds: a banner laid out in the full profile's pictured card".into()
        });
    }
    on
}

/// Which user id the full profile shows, from the words of its view: `(offset, value)`. The ids
/// are those that are snowflakes at `now_ms`; an id of the accounts' `own` is taken only when no
/// one else's is there. Among the others only one with a picture (`pictured`) is taken, the one
/// met most often (the first met on a tie); when there are others and none has a picture,
/// `None`, so the account's own picture never goes on someone else's card. With no account known
/// (`own` empty), only the id met most often of all is taken, and only with a picture.
pub fn choose(
    words: &[(usize, u64)],
    own: &[u64],
    now_ms: u64,
    pictured: &dyn Fn(u64) -> bool,
) -> Option<u64> {
    let mut seen: Vec<(u64, usize)> = Vec::new();
    for &(_, word) in words {
        if !super::profile::is_snowflake(word, now_ms) {
            continue;
        }
        match seen.iter_mut().find(|(id, _)| *id == word) {
            Some((_, count)) => *count += 1,
            None => seen.push((word, 1)),
        }
    }
    let best = |ids: &mut dyn Iterator<Item = (u64, usize)>| {
        ids.fold(None::<(u64, usize)>, |best, (id, count)| match best {
            Some((_, most)) if most >= count => best,
            _ => Some((id, count)),
        })
        .map(|(id, _)| id)
    };
    if own.is_empty() {
        return best(&mut seen.into_iter()).filter(|&id| pictured(id));
    }
    let others: Vec<(u64, usize)> = seen
        .iter()
        .copied()
        .filter(|(id, _)| !own.contains(id))
        .collect();
    if !others.is_empty() {
        return best(&mut others.into_iter().filter(|&(id, _)| pictured(id)));
    }
    best(&mut seen.into_iter().filter(|&(id, _)| pictured(id)))
}

/// The words of `len` bytes at `at`, as far as they read: at once, else a piece at a time.
fn words(memory: &dyn Memory, at: usize, len: usize) -> Vec<(usize, u64)> {
    const CHUNK: usize = 0x100;
    let mut whole = vec![0u8; len - len % 8];
    if memory.read(at, &mut whole) {
        return whole
            .chunks(8)
            .enumerate()
            .map(|(i, w)| (8 * i, u64::from_le_bytes(w.try_into().unwrap_or_default())))
            .collect();
    }
    let mut out = Vec::with_capacity(len / 8);
    let mut buf = [0u8; CHUNK];
    let mut offset = 0;
    while offset < len {
        if !memory.read(at + offset, &mut buf) {
            break;
        }
        for i in 0..CHUNK / 8 {
            let word = buf[8 * i..8 * i + 8].try_into().unwrap_or_default();
            out.push((offset + 8 * i, u64::from_le_bytes(word)));
        }
        offset += CHUNK;
    }
    out
}

/// Before the full profile's render: reads whose profile it is.
pub struct FullProfileUser<M> {
    pub memory: M,
}

impl<M: Memory + Send + Sync + 'static> ViewHook for FullProfileUser<M> {
    fn before(&self, call: &RenderCall) {
        let Some(shared) = SHARED.get() else {
            return;
        };
        say_watch(USER.load(Ordering::Acquire));
        let app = super::background::app_of(&self.memory, call);
        if app != 0 {
            APP.store(app, Ordering::Release);
        }
        let words = words(&self.memory, call.state, SCAN);
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        let own = (shared.own)();
        let user = choose(&words, &own, now, &|id| {
            shared.pictures.profile(id).is_some()
        });
        let before = USER.swap(user.unwrap_or(0), Ordering::AcqRel);
        if before != user.unwrap_or(0) {
            crate::hooks::element_rules::refresh::want_frame();
        }
        said(SAID_USER, || {
            let places: Vec<String> = words
                .iter()
                .filter(|&&(_, w)| super::profile::is_snowflake(w, now))
                .take(SAID_PLACES)
                .map(|&(at, w)| {
                    let whose = if own.contains(&w) { " (own)" } else { "" };
                    format!("+{at:#x}{whose}")
                })
                .collect();
            format!(
                "profile backgrounds: the full profile's view read ({} bytes): user ids at [{}], taken: {}",
                words.len() * 8,
                places.join(", "),
                user.map_or("none".into(), |u| u.to_string())
            )
        });
    }

    fn after(&self, _call: &RenderCall) {
        if SHARED.get().is_none() {
            return;
        }
        // The window lays the view's element out right after this, inside the containers that
        // hold it now.
        let depth = FRAMES
            .try_with(|frames| frames.try_borrow().map(|f| f.len()).ok())
            .ok()
            .flatten();
        if let Some(depth) = depth {
            watch_render(depth);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_800_000_000_000;
    /// Ids of 2020: snowflakes at [`NOW`].
    const A: u64 = 700_000_000_000_000_000;
    const B: u64 = 800_000_000_000_000_000;
    const ME: u64 = 900_000_000_000_000_000;

    fn at(values: &[u64]) -> Vec<(usize, u64)> {
        values
            .iter()
            .enumerate()
            .map(|(i, &v)| (8 * i, v))
            .collect()
    }

    #[test]
    fn someone_elses_id_with_a_picture_is_taken_over_the_accounts() {
        let words = at(&[ME, A, 5, A, 0x1234_5678]);
        assert_eq!(choose(&words, &[ME], NOW, &|_| true), Some(A));
    }

    #[test]
    fn someone_else_without_a_picture_gets_nothing_not_the_accounts_picture() {
        let words = at(&[ME, A, A]);
        assert_eq!(choose(&words, &[ME], NOW, &|id| id == ME), None);
    }

    #[test]
    fn the_accounts_own_profile_shows_its_picture() {
        let words = at(&[ME, 3, ME]);
        assert_eq!(choose(&words, &[ME], NOW, &|id| id == ME), Some(ME));
    }

    #[test]
    fn the_id_met_most_often_wins_and_the_first_on_a_tie() {
        let words = at(&[B, A, A]);
        assert_eq!(choose(&words, &[ME], NOW, &|_| true), Some(A));
        let tie = at(&[B, A]);
        assert_eq!(choose(&tie, &[ME], NOW, &|_| true), Some(B));
        assert_eq!(choose(&words, &[ME], NOW, &|id| id == B), Some(B));
    }

    #[test]
    fn with_no_account_known_only_the_most_frequent_id_is_taken() {
        let words = at(&[ME, A, A]);
        assert_eq!(choose(&words, &[], NOW, &|id| id == ME), None);
        assert_eq!(choose(&words, &[], NOW, &|_| true), Some(A));
    }

    #[test]
    fn pointers_and_small_numbers_are_no_ids() {
        let words = at(&[0, 1, 0x7ff6_1234_5678, u64::MAX]);
        assert_eq!(choose(&words, &[ME], NOW, &|_| true), None);
        assert_eq!(choose(&words, &[], NOW, &|_| true), None);
    }

    #[test]
    fn the_card_is_the_first_container_the_avatar_and_the_tabs_do_not_share() {
        assert_eq!(split(&[1, 2, 3, 4], &[1, 2, 5, 6]), Some(2));
        // One holds the other: no card.
        assert_eq!(split(&[1, 2], &[1, 2, 3]), None);
        assert_eq!(split(&[1, 2, 3], &[1, 2]), None);
    }

    #[test]
    fn the_card_closest_to_the_tabs_wins_over_a_panels_laid_out_before() {
        // A header under the window's root (1), then the full profile's header and tabs under its
        // frame (1, 7, 8). Only headers under the view are taken; among them the closest wins.
        let panel = vec![1, 2, 3];
        let card = vec![1, 7, 8, 9, 10];
        let tabs = vec![1, 7, 8, 20];
        assert_eq!(closest(&[panel.clone(), card.clone()], &tabs), Some((1, 3)));
        // The first on a tie, none when no chain splits from the tabs.
        assert_eq!(closest(&[card.clone(), card], &tabs), Some((0, 3)));
        assert_eq!(closest(&[vec![1, 7]], &tabs), None);
        assert_eq!(closest(&[], &tabs), None);
        assert_eq!(closest(&[panel], &tabs), Some((0, 1)));
    }

    #[test]
    fn the_card_from_the_view_is_deeper_than_its_first_container_and_needs_two_names() {
        let key = |n| Key {
            place: Some((n, 2)),
            name: None,
        };
        let root: Vec<Key> = (0..7).map(key).collect();
        let deeper: Vec<(usize, Key)> = (0..9).map(|n| (n as usize, key(n))).collect();
        let mut watch = Watch {
            root: Some(root),
            common: Some(deeper.clone()),
            content: vec![AVATAR],
            ..Watch::default()
        };
        // One name alone is a single container, not the card.
        assert!(common_card(&watch).is_none());
        watch.content.push(b"prof-msg");
        let (path, said) = common_card(&watch).unwrap();
        assert_eq!(path.len(), 9);
        assert!(said.contains("prof-msg"));
        // No deeper than the view's first container: the view's own fallback is used instead.
        watch.common = Some(deeper[..7].to_vec());
        assert!(common_card(&watch).is_none());
    }

    #[test]
    fn the_panel_is_a_big_quad_inside_the_picture() {
        let picture = [100.0, 100.0, 500.0, 400.0];
        // The left card: about 44 % wide, the full height.
        assert!(is_panel(picture, [101.0, 101.0, 222.0, 398.0]));
        // A game card on the right, a button, and something outside.
        assert!(!is_panel(picture, [360.0, 140.0, 240.0, 100.0]));
        assert!(!is_panel(picture, [120.0, 300.0, 60.0, 30.0]));
        assert!(!is_panel(picture, [0.0, 0.0, 300.0, 400.0]));
    }

    #[test]
    fn the_marked_veil_arms_and_the_panel_after_it_is_cleared_once_or_twice() {
        let mut veil = vec![0u8; 0x48];
        veil[0] = 1;
        veil[0x10..0x14].copy_from_slice(&MARK_TOP.to_ne_bytes());
        veil[0x30..0x34].copy_from_slice(&MARK_BOTTOM.to_ne_bytes());
        let solid = vec![0u8; 0x48];
        let picture = [0.0, 0.0, 500.0, 400.0];
        let dark = [0.6, 0.1, 0.1, 1.0];
        assert_eq!(
            quad(&solid, dark, [0.0, 0.0, 200.0, 400.0]),
            QuadVerdict::Pass
        );
        assert_eq!(quad(&veil, [0.0; 4], picture), QuadVerdict::Pass);
        assert_eq!(
            quad(&solid, dark, [10.0, 10.0, 50.0, 20.0]),
            QuadVerdict::Pass
        );
        assert_eq!(
            quad(&solid, dark, [0.0, 0.0, 220.0, 400.0]),
            QuadVerdict::Clear
        );
        assert_eq!(
            quad(&solid, dark, [0.0, 0.0, 220.0, 390.0]),
            QuadVerdict::Clear
        );
        // Two made clear: the rest is left.
        assert_eq!(
            quad(&solid, dark, [0.0, 0.0, 220.0, 390.0]),
            QuadVerdict::Pass
        );
    }

    #[test]
    fn the_place_variable_reads_card_and_inner_with_an_index() {
        assert_eq!(parse_mode(None), Mode::Card(None));
        assert_eq!(parse_mode(Some("card:2")), Mode::Card(Some(2)));
        assert_eq!(parse_mode(Some("inner")), Mode::Inner(None));
        assert_eq!(parse_mode(Some(" inner:0 ")), Mode::Inner(Some(0)));
        assert_eq!(parse_mode(Some("what")), Mode::Card(None));
    }

    #[test]
    fn the_landmarks_are_element_ids_of_both_sides() {
        assert!(CARD_SIDE.contains(&&b"profile-header"[..]));
        assert!(TABS_SIDE.contains(&&b"profile-tabs"[..]));
        assert!(CARD_SIDE.iter().all(|n| !TABS_SIDE.contains(n)));
    }

    #[test]
    fn the_views_words_are_read_whole_or_as_far_as_they_go() {
        struct Upto(usize);
        impl Memory for Upto {
            fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
                if addr + buf.len() > self.0 {
                    return false;
                }
                for (i, b) in buf.iter_mut().enumerate() {
                    *b = u8::from((addr + i).is_multiple_of(8)) * ((addr + i) / 8) as u8;
                }
                true
            }
        }
        let all = words(&Upto(usize::MAX), 0, 0x40);
        assert_eq!(all.len(), 8);
        assert_eq!(all[3], (0x18, 3));
        let part = words(&Upto(0x200), 0, 0x300);
        assert_eq!(part.len(), 0x200 / 8);
    }

    #[test]
    fn a_name_hashes_the_same_way_each_time() {
        assert_eq!(hash(COLUMN), hash(b"fp-card-column"));
        assert_ne!(hash(AVATAR), hash(TABS));
    }
}

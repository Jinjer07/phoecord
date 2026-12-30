//! Plugin buttons under Home in the server list (task 2.4.24): the entries plugins declare with
//! `MenuKind::ServerList` (`kind = "server_list"` in a package's `plugin.toml`), drawn in a
//! column under Home's element, at most [`MAX_BUTTONS`], asked of the [`MenuSink`] every few
//! seconds as the chat bar's are. A click delivers `UiEvent::ServerListAction` to the declaring
//! plugin on a thread of its own.
//!
//! Two detours, as the reference mod server list does (its own GPUI detour layer; found here by
//! `phoecord_sigs::locate::rail`, [`phoecord_sigs::targets::Rail`]):
//!
//! - on the function that draws the list's entry `index` (`fn(out, &Rail, index, ..) -> out`),
//!   which puts Home's element (entry 0) and the buttons in one root `div`;
//! - on the list's render (`fn(out, &Rail, window, cx) -> out`), which first makes the list
//!   measure its entries anew when the buttons came or went (the list keeps the height it
//!   measured for each entry, and Home is taller now). The measuring is skipped, to the next
//!   render, while the list's state is borrowed (the client would panic). The render also asks for
//!   itself to be drawn again every few seconds (one request at a time), so a button that appears later is drawn.
//!
//! Checked on Linux x86-64 Stable 2.0.101652: both buttons fit under Home, with the other
//! entries moved down. The Read All action itself was not invoked.

// The detours run where the client's functions are hooked; elsewhere they are never called. On macOS
// (#1657) they are there for BetterFolders, without plugin buttons.
#![cfg_attr(not(native_hooks), allow(dead_code))]

use crate::hooks::abi::Memory;
use crate::hooks::element::{Block, Builders, Child, Composed, intern};
use crate::hooks::frames::Frames;
use crate::hooks::hover_card::{self, Tip};
use crate::hooks::kit_draw::{KitDraw, surface_style};
use crate::hooks::menu_sink::{Item, MenuSink};
use crate::hooks::pending_redraw::PendingRedraws;
#[cfg(native_hooks)]
use crate::hooks::rail_parts::add_slotted;
use crate::hooks::style::{Edges, Length, Style};
use crate::ui::kit::{Axis, Hover, Node, Press, RAIL_BUTTON, RAIL_TAB, Size, Surface, Tone};
use phoecord_core::MenuKind;
use phoecord_transport::menu::MenuClick;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock, PoisonError, RwLock};
use std::time::Duration;

/// The click keys of the server list's buttons: past the chat bar's.
pub const RAIL_KEYS: usize = crate::hooks::click::ROUTED_KEYS + (7 << 20);

/// Buttons shown at most: the list has room for few under Home.
pub const MAX_BUTTONS: usize = 4;

/// How often the plugin buttons are asked for, and the rail drawn again.
const REFRESH: Duration = Duration::from_secs(3);

/// Home's index among the entries.
const HOME: usize = 0;

/// One plugin button.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Button {
    /// The declaring plugin's id.
    pub plugin: String,
    /// Its entry id, as the click event's `entry`.
    pub entry: String,
    /// Its label, already in the user's language (or the plugin's live text, [`Texts`]).
    pub label: String,
    /// The client icon it is drawn as, by name (`UserCircle`); `None`: its [`compact`] text.
    pub icon: Option<String>,
    /// Only a small tab hanging from Home ([`Tucked`]).
    pub tucked: bool,
}

/// The server list's plugin buttons among a sink's menu entries, in order, at most
/// [`MAX_BUTTONS`].
pub fn buttons_of(items: Vec<Item>) -> Vec<Button> {
    items
        .into_iter()
        .filter(|i| MenuKind::from_name(&i.menu) == Some(MenuKind::ServerList))
        .take(MAX_BUTTONS)
        .map(|i| Button {
            plugin: i.plugin,
            entry: i.entry,
            label: i.label,
            icon: i.icon,
            tucked: false,
        })
        .collect()
}

/// The text of a plugin button the loader can read: `(plugin, entry)` to `None` for its own
/// label, `Some(text)` for that text (ServerListIndicators' counts, 2.4.27). Called by the
/// refresh thread, never the UI thread.
pub type Texts = Box<dyn Fn(&str, &str) -> Option<String> + Send + Sync>;

/// Whether ReadAllNotificationsButton's button is tucked under Home (its `tucked`). Called by the
/// refresh thread, so a change shows within [`REFRESH`].
pub type Tucked = Box<dyn Fn() -> bool + Send + Sync>;

/// ReadAllNotificationsButton: an icon button, as Vencord's sits among the servers.
const READ_ALL: &str = "read_all_notifications_button";

/// The prefix of a button's tooltip hover group (the button's place follows).
const TIP_GROUP: &str = "phoecord-rail-tip";
/// The room between two buttons, and between Home and the first.
const RAIL_GAP: f32 = 8.0;
/// The tooltip's width: within the server list's.
const TIP_WIDTH: f32 = 72.0;

/// What a button too small for words shows of `label`: the first word of each line (`3 online`
/// is `3`), at most [`COMPACT_CHARS`] letters each, at most two lines.
pub fn compact(label: &str) -> Vec<String> {
    label
        .lines()
        .filter_map(|l| l.split_whitespace().next())
        .take(2)
        .map(|w| w.chars().take(COMPACT_CHARS).collect())
        .collect()
}

/// The letters of a [`compact`] line a round button has room for.
const COMPACT_CHARS: usize = 3;

/// The rail clips the tooltip to its width. Keep the counts on separate lines: the client's
/// text element does not wrap a comma-separated label.
fn tip_text(label: &str) -> String {
    label
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// The rail clips long text instead of wrapping it. Allow a 19 px line box per explicit
/// line plus the tooltip's padding and a gap above the button.
fn tip_top(text: &str) -> f32 {
    -(10.0 + 19.0 * text.lines().count().max(1) as f32)
}

/// Where the tooltip sits in a server row, whose edges cut off what reaches past them: over its
/// button.
fn row_tip_top(text: &str) -> f32 {
    (RAIL_BUTTON + tip_top(text)) / 2.0
}

/// Whether an entry is being drawn for the server list in a row ([`crate::hooks::server_row`]).
fn in_row() -> bool {
    #[cfg(all(native_hooks, target_arch = "x86_64"))]
    return crate::hooks::server_row::drawing();
    #[cfg(not(all(native_hooks, target_arch = "x86_64")))]
    false
}

/// The `index`th button as a kit node, and the name its tooltip shows. Every button is a
/// [`Surface::RailIcon`], as wide as the list's own icons, so none is wider than the list:
/// the plugin's icon when it names one (Read All has its own), else the first words of its text
/// ([`compact`]). The tooltip carries the full label. A tucked one is a [`Surface::RailTab`],
/// which turns to Home's blue under the pointer.
pub fn node(index: usize, b: &Button) -> (Node, Option<String>) {
    let press = Press {
        id: format!("server-list-{}-{}", b.plugin, b.entry),
        key: index,
    };
    let own = b.icon.as_deref().and_then(crate::ui::kit::icon_path);
    let icon = own.or((b.plugin == READ_ALL).then_some("icons/DoubleCheckmark.svg"));
    let mut inner = vec![match icon {
        Some(path) => Node::Icon {
            path,
            size: if b.tucked { 14.0 } else { 20.0 },
            color: crate::hooks::icon_colour::rest(),
            text: if b.plugin == READ_ALL {
                "\u{2713}\u{2713}".into()
            } else {
                crate::ui::kit::icon_fallback(&b.label)
            },
        },
        None => {
            let lines = compact(&b.label);
            let texts: Vec<Node> = if lines.is_empty() {
                vec![Node::text(
                    crate::ui::kit::icon_fallback(&b.label),
                    Tone::Text,
                    Size::Caption,
                )]
            } else {
                lines
                    .into_iter()
                    .map(|l| Node::text(l, Tone::Text, Size::Caption))
                    .collect()
            };
            Node::stack(Axis::Column, 0.0, texts)
        }
    }];
    // The tab names the group for its tooltip ([`decorate`]).
    if b.tucked
        && let Some(group) = intern(&format!("{TIP_GROUP}-{index}"))
    {
        let mut lit = inner[0].clone();
        if let Node::Icon { color, .. } = &mut lit {
            *color = 0x00ff_ffff;
        }
        inner.push(
            Node::stack(Axis::Row, 0.0, vec![lit])
                .surface(Surface::RailTabLit)
                .hover(Hover::Reveal { group, until: 0.0 }),
        );
    }
    let button = Node::stack(Axis::Row, 0.0, inner)
        .surface(if b.tucked {
            Surface::RailTab
        } else {
            Surface::RailIcon
        })
        .press(press);
    (button, Some(tip_text(&b.label)))
}

/// What the buttons read and do.
pub struct RailButtons {
    sink: Option<Arc<dyn MenuSink>>,
    texts: Texts,
    tucked: Tucked,
    buttons: RwLock<Vec<Button>>,
    /// Set when the buttons came or went since the list last measured its entries.
    remeasure: AtomicBool,
}

impl RailButtons {
    /// Buttons of `sink`'s entries (when set; call [`RailButtons::refresh`] or
    /// [`RailButtons::start`] to fill them).
    pub fn new(sink: Option<Arc<dyn MenuSink>>) -> Arc<RailButtons> {
        RailButtons::with(sink, Box::new(|_, _| None), Box::new(|| false))
    }

    /// [`RailButtons::new`] whose buttons can take their text from `texts`, and whose Read All
    /// button is tucked under Home while `tucked` says so.
    pub fn with(sink: Option<Arc<dyn MenuSink>>, texts: Texts, tucked: Tucked) -> Arc<RailButtons> {
        Arc::new(RailButtons {
            sink,
            texts,
            tucked,
            buttons: RwLock::new(Vec::new()),
            remeasure: AtomicBool::new(false),
        })
    }

    /// Asks the sink for the buttons. May block (IPC): never on the UI thread.
    pub fn refresh(&self) {
        let Some(sink) = &self.sink else { return };
        // A failed ask keeps what is shown, so the buttons do not blink.
        let Some(items) = sink.try_items() else {
            return;
        };
        let mut now = buttons_of(items);
        for b in &mut now {
            if let Some(text) = (self.texts)(&b.plugin, &b.entry).filter(|t| !t.is_empty()) {
                b.label = text;
            }
            b.tucked = b.plugin == READ_ALL && (self.tucked)();
        }
        // The tab hangs from Home, so it comes before the others.
        now.sort_by_key(|b| !b.tucked);
        let mut buttons = self.buttons.write().unwrap_or_else(PoisonError::into_inner);
        if *buttons != now {
            *buttons = now;
            self.remeasure.store(true, Ordering::Release);
        }
    }

    /// Refreshes the buttons now and every few seconds, on a thread of its own; `false` when it
    /// cannot start.
    pub fn start(self: &Arc<RailButtons>) -> bool {
        if self.sink.is_none() {
            return true;
        }
        let me = self.clone();
        std::thread::Builder::new()
            .name("phoecord-server-list".into())
            .spawn(move || {
                loop {
                    me.refresh();
                    std::thread::sleep(REFRESH);
                }
            })
            .is_ok()
    }

    /// The buttons now, `tuck`: a tucked one as such; a frame never waits for a refresh.
    fn now(&self, tuck: bool) -> Vec<(Node, Option<String>, bool)> {
        // The writer only swaps the list in, so a frame's wait is nothing.
        self.buttons
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .enumerate()
            .map(|(i, b)| {
                let tucked = tuck && b.tucked;
                let (node, tip) = node(
                    i,
                    &Button {
                        tucked,
                        ..b.clone()
                    },
                );
                (node, tip, tucked)
            })
            .collect()
    }

    /// Whether the list has to measure its entries anew; clears the flag.
    fn take_remeasure(&self) -> bool {
        self.remeasure.swap(false, Ordering::AcqRel)
    }

    /// Asks for the measuring again (it could not run now).
    fn remeasure_again(&self) {
        self.remeasure.store(true, Ordering::Release);
    }

    /// The click of `key` (less [`RAIL_KEYS`]): delivered to the plugin on a thread of its own.
    pub fn press(&self, key: usize) {
        let Some(button) = self
            .buttons
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(key)
            .cloned()
        else {
            return;
        };
        let Some(sink) = self.sink.clone() else {
            return;
        };
        // The plugin may take its time (kv store, IPC): never on the UI thread.
        let _ = std::thread::Builder::new()
            .name("phoecord-server-list-click".into())
            .spawn(move || sink.click(&button.plugin, &button.entry, MenuClick::ServerList));
    }

    /// Routes the buttons' clicks here.
    pub fn route(self: &Arc<RailButtons>) -> bool {
        let me = self.clone();
        crate::hooks::click::route(RAIL_KEYS, move |key, _app| {
            me.press(key);
            // The plugin may open a window from its own thread or from the proxy.
            // SAFETY: a click runs on the client's UI thread, outside a draw.
            unsafe { crate::hooks::modal::watch(0) };
        })
    }
}

/// Where the list keeps its state, and how it is made to measure again.
#[derive(Clone, Copy, Debug)]
pub struct ListState {
    /// Where `Rail` keeps its `ListState`: a pointer to the box of an `Rc<RefCell<_>>`.
    pub field: isize,
    /// Where that box keeps the `RefCell`'s borrow count.
    pub borrow: isize,
    /// `ListState::remeasure(&self)`, as an address in this process.
    pub remeasure: usize,
}

/// Whether the list's state at `rail` is free to be measured (not borrowed), read through
/// `memory`: the box is a pointer at `rail + field`, 8-aligned, whose borrow count is 0.
pub fn measurable(memory: &dyn Memory, rail: usize, state: &ListState) -> Option<usize> {
    let field = rail.checked_add_signed(state.field)?;
    let boxed = memory.word(field)?;
    if boxed == 0 || !boxed.is_multiple_of(std::mem::align_of::<usize>()) {
        return None;
    }
    let borrow = memory.word(boxed.checked_add_signed(state.borrow)?)?;
    (borrow == 0).then_some(field)
}

/// Home's element with the buttons under it, at `out` (Home's entry): a root `div` holding both.
/// `Ok(false)` and the element as it was when there is nothing to add or no way to add it.
///
/// # Safety
/// `builders` are the client's own functions (or stand-ins with their effects); `out` holds the
/// element the entry function just returned, on the thread that is drawing.
pub unsafe fn decorate(
    builders: &Builders,
    memory: &dyn Memory,
    buttons: &RailButtons,
    out: usize,
) -> bool {
    let row = in_row();
    // Beside Home, in a row, there is nothing to be tucked under.
    let nodes = buttons.now(!row);
    if nodes.is_empty() {
        return false;
    }
    let kit = KitDraw {
        builders,
        key_base: RAIL_KEYS,
        secondary: None,
    };
    let mut drawn = Vec::with_capacity(nodes.len());
    let tabbed = nodes.iter().any(|(_, _, tucked)| *tucked);
    for (index, (node, name, tucked)) in nodes.iter().enumerate() {
        // A group of its own: buttons sharing one name share the client's hover state, and one
        // button's tooltip answered for its neighbour's (as on the chat bar).
        let Some(group) = intern(&format!("{TIP_GROUP}-{index}")) else {
            continue;
        };
        // SAFETY: forwarded from the caller's contract.
        let Some(element) = (unsafe { kit.draw(node) }) else {
            continue;
        };
        let (side, height) = if *tucked {
            RAIL_TAB
        } else {
            (RAIL_BUTTON, RAIL_BUTTON)
        };
        drawn.push(match name {
            // Over the button, on what is painted before it: what follows would cover a tooltip
            // under it, and room kept for one would move the servers.
            // SAFETY: as above; the element is used once.
            Some(text) => unsafe {
                hover_card::tipped(
                    builders,
                    memory,
                    element,
                    &Tip {
                        group,
                        text,
                        width: TIP_WIDTH,
                        top: if row {
                            row_tip_top(text)
                        } else {
                            tip_top(text)
                        },
                        side,
                        height,
                        beside: false,
                    },
                )
            },
            None => element,
        });
    }
    let axis = if row { Axis::Row } else { Axis::Column };
    let column = Block {
        style: Style {
            width: (!row).then_some(Length::Fraction(1.0)),
            // The list's own gap between two icons; under the buttons the client leaves its own.
            padding: (!row && !tabbed).then_some(Edges {
                top: RAIL_GAP,
                ..Edges::all(0.0)
            }),
            // A pixel over Home's edge: no line of the list shows between the two.
            margin: tabbed.then_some(Edges {
                top: -1.0,
                ..Edges::all(0.0)
            }),
            ..surface_style(Surface::Centered, axis, RAIL_GAP)
        },
        children: &drawn,
        ..Block::default()
    };
    // SAFETY: as above.
    let children: Vec<Child> = unsafe { builders.block(&column) }
        .map(|built| built.element)
        .into_iter()
        .collect();
    #[cfg(all(native_hooks, target_arch = "x86_64"))]
    if row {
        let Some(Child::Ready(buttons)) = children.first() else {
            return false;
        };
        // SAFETY: the caller's element, and the buttons built just now.
        return unsafe { crate::hooks::server_row::beside_home(out, *buttons) };
    }
    let composed = Composed {
        below: &children,
        ..Composed::default()
    };
    // SAFETY: as above. A refusal leaves Home as the client drew it.
    matches!(
        unsafe { builders.compose(memory, out, &composed) },
        Ok(true)
    )
}

/// The one rail the detours serve.
struct Live {
    memory: Box<dyn Memory + Send + Sync>,
    builders: Builders,
    buttons: Arc<RailButtons>,
    state: ListState,
    frames: Option<Frames>,
    /// The redraw already asked for: other renders must not start chains of their own.
    asked: PendingRedraws,
}

impl Live {
    /// Asks for the list to be rendered again [`REFRESH`] from now, unless it is to be already.
    ///
    /// # Safety
    /// `window` and `cx` are the ones of the render that is running now, on the UI thread.
    unsafe fn ask_again(&self, window: usize, cx: usize) {
        if let Some(frames) = &self.frames {
            // SAFETY: forwarded from the caller's contract.
            let _ = unsafe {
                self.asked
                    .request_in(frames, self.memory.as_ref(), window, cx, REFRESH)
            };
        }
    }

    /// Asks for the list to be rendered again at the next frame: what its row shows changed.
    ///
    /// # Safety
    /// `window` is the live window being drawn, on the UI thread.
    #[cfg(native_hooks)]
    unsafe fn draw_again(&self, window: usize) {
        let entity = ENTITY.load(Ordering::Relaxed);
        if ROW_ASKED.swap(true, Ordering::Relaxed) {
            return;
        }
        let asked = self.frames.as_ref().is_some_and(|frames| {
            // SAFETY: forwarded from the caller's contract.
            unsafe { frames.request_entity(self.memory.as_ref(), window, entity) }.is_ok()
        });
        if !asked {
            // The next entry seen to change tries again; the list renders every few seconds too.
            ROW_ASKED.store(false, Ordering::Relaxed);
        }
    }
}

/// Whether the row already asked to be drawn again since its last render.
#[cfg(native_hooks)]
static ROW_ASKED: AtomicBool = AtomicBool::new(false);

static LIVE: OnceLock<Live> = OnceLock::new();
static ENTRY: AtomicUsize = AtomicUsize::new(0);
static RENDER: AtomicUsize = AtomicUsize::new(0);
static ENTITY: AtomicU64 = AtomicU64::new(0);

/// The entry function: `(out, &Rail, index, a3, a4, a5, a6, a7) -> out`. The small arguments
/// ride in whole registers or stack slots, so all pass through as `usize`; older builds never
/// read the extra last one.
type EntryFn =
    unsafe extern "C-unwind" fn(usize, usize, usize, usize, usize, usize, usize, usize) -> usize;

/// The list's render: `(out, &Rail, window, cx) -> out`.
type RenderFn = unsafe extern "C-unwind" fn(usize, usize, usize, usize) -> usize;

unsafe extern "C-unwind" fn entry_detour(
    out: usize,
    rail: usize,
    index: usize,
    a3: usize,
    a4: usize,
    a5: usize,
    a6: usize,
    a7: usize,
) -> usize {
    // SAFETY: `prepare` stored the trampoline before the detour could be installed; it has the
    // target's signature.
    let original: EntryFn = unsafe { std::mem::transmute(ENTRY.load(Ordering::Acquire)) };
    // The open server, for the member list's marks, when they read it here (nothing otherwise).
    if let Some(live) = LIVE.get() {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            crate::hooks::open_server::note(live.memory.as_ref(), rail);
        }));
        #[cfg(all(native_hooks, target_arch = "x86_64"))]
        crate::hooks::server_row::guard("reading an entry's badges", || {
            if crate::hooks::server_row::saw(index, a3, a4, a5, a6) {
                // SAFETY: the window the list is being drawn in, on the UI thread.
                unsafe { live.draw_again(a6) };
            }
        });
        // The same for the list in columns.
        #[cfg(native_hooks)]
        if std::panic::catch_unwind(|| crate::hooks::server_grid::saw(index, a3, a4, a5, a6))
            .unwrap_or_else(|_| {
                crate::hooks::server_grid::give_up("a panic while reading an entry's badges");
                false
            })
        {
            // SAFETY: as above.
            unsafe { live.draw_again(a6) };
        }
    }
    // An open folder is drawn as a closed one while its servers have a column.
    #[cfg(native_hooks)]
    // SAFETY: the live list, inside the drawer's call.
    let folder = unsafe { crate::hooks::folder_column::entry(rail, index, a3, a4) };
    #[cfg(native_hooks)]
    if let (Some((_, true)), Some(live)) = (&folder, LIVE.get()) {
        // SAFETY: the window the list is being drawn in, on the UI thread.
        unsafe { live.draw_again(a6) };
    }
    // SAFETY: the client's own call, with the arguments it made it with.
    let returned = unsafe { original(out, rail, index, a3, a4, a5, a6, a7) };
    #[cfg(native_hooks)]
    drop(folder);
    if index == HOME
        && returned != 0
        && let Some(live) = LIVE.get()
    {
        // A panic here must not unwind through the client's frame.
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            // SAFETY: what `prepare` requires of the builders; the element is the one just
            // returned, on the drawing thread.
            unsafe {
                decorate(
                    &live.builders,
                    live.memory.as_ref(),
                    &live.buttons,
                    returned,
                )
            }
        }));
    }
    returned
}

/// The list's render where it gives a UI node back: `(&Rail, window, cx) -> node` (Canary
/// 2.0.102293 on). Only what comes before the render is done: what the other shape does after it
/// works on the finished `Div`, which this one does not give.
type NodeRenderFn = unsafe extern "C-unwind" fn(usize, usize, usize) -> usize;

unsafe extern "C-unwind" fn node_render_detour(rail: usize, window: usize, cx: usize) -> usize {
    // SAFETY: the list, window and context of the render that is about to run.
    unsafe { before_render(rail, window, cx) };
    // SAFETY: `prepare` stored the trampoline before the detour could be installed.
    let original: NodeRenderFn = unsafe { std::mem::transmute(RENDER.load(Ordering::Acquire)) };
    // SAFETY: the client's own call, with the arguments it made it with.
    unsafe { original(rail, window, cx) }
}

/// What both shapes of the list's render do first: note the list's entity, make the list measure
/// its entries anew when the buttons changed, and ask for the next redraw.
///
/// # Safety
/// `rail`, `window` and `cx` are those of the server list's render about to run, on its thread.
unsafe fn before_render(rail: usize, window: usize, cx: usize) {
    if let Some(live) = LIVE.get() {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if let Some(entity) = crate::hooks::frames::entity_of(live.memory.as_ref(), cx) {
                ENTITY.store(entity, Ordering::Relaxed);
            }
            #[cfg(native_hooks)]
            // SAFETY: the list, window and context of the render that is about to run.
            if unsafe { crate::hooks::folder_column::follow(rail, window, cx) } {
                live.buttons.remeasure_again();
            }
            if rail != 0 && live.buttons.take_remeasure() {
                match measurable(live.memory.as_ref(), rail, &live.state) {
                    Some(field) => {
                        // SAFETY: `remeasure` is `ListState::remeasure(&self)` of the list at
                        // `field`, whose state is not borrowed (checked just now, on the thread
                        // that holds it).
                        let remeasure: unsafe extern "C-unwind" fn(usize) =
                            unsafe { std::mem::transmute(live.state.remeasure) };
                        unsafe { remeasure(field) };
                    }
                    None => live.buttons.remeasure_again(),
                }
            }
            // SAFETY: a render's own window and context, on the UI thread.
            unsafe { live.ask_again(window, cx) };
        }));
    }
}

unsafe extern "C-unwind" fn render_detour(
    out: usize,
    rail: usize,
    window: usize,
    cx: usize,
) -> usize {
    // SAFETY: the list, window and context of the render that is about to run.
    unsafe { before_render(rail, window, cx) };
    // SAFETY: `prepare` stored the trampoline before the detour could be installed.
    let original: RenderFn = unsafe { std::mem::transmute(RENDER.load(Ordering::Acquire)) };
    #[cfg(native_hooks)]
    let folders = crate::hooks::folder_column::list(rail);
    // SAFETY: the client's own call, with the arguments it made it with.
    let returned = unsafe { original(out, rail, window, cx) };
    #[cfg(native_hooks)]
    drop(folders);
    #[cfg(native_hooks)]
    if returned != 0 {
        ROW_ASKED.store(false, Ordering::Relaxed);
    }
    #[cfg(all(native_hooks, target_arch = "x86_64"))]
    if returned != 0 && crate::hooks::server_row::active() {
        crate::hooks::server_row::guard("building the row", || {
            // The row stands in for the list, so its entries get the buttons too.
            let draw = |index: usize, state: crate::hooks::server_row::State| {
                let [count, marked, media] = state.arguments();
                let mut slot = [0usize; 4];
                let at = slot.as_mut_ptr() as usize;
                // SAFETY: the drawer with the arguments the list hands it, the list's own render
                // running; it writes the whole element.
                let drawn =
                    unsafe { entry_detour(at, rail, index, count, marked, media, window, cx) };
                (drawn != 0).then_some(slot)
            };
            // SAFETY: the render's finished `Div`, on the drawing thread.
            unsafe { crate::hooks::server_row::wrap(returned, rail, window, draw) };
        });
        return returned;
    }
    #[cfg(native_hooks)]
    if returned != 0 {
        let draw = |index: usize, [count, marked, media]: [usize; 3]| {
            let mut slot = [0usize; 4];
            let at = slot.as_mut_ptr() as usize;
            // SAFETY: the drawer with the arguments the list hands it (a folder has no media
            // state, a null one), the list's own render running; it writes the whole element.
            let drawn = unsafe { entry_detour(at, rail, index, count, marked, media, window, cx) };
            (drawn != 0).then_some(slot)
        };
        // SAFETY: the render's finished `Div`, on the drawing thread.
        unsafe { crate::hooks::folder_column::wrap(returned, rail, window, draw) };
    }
    returned
}

/// Prepares both detours (not active until the set is installed). One rail per process.
///
/// # Safety
/// `entry` and `render` are the entry functions of the server list's entries and render in this
/// process ([`phoecord_sigs::targets::Rail`]), the render giving a node back when `node`,
/// `state.remeasure` its `ListState::remeasure`, and `builders` the client's own functions.
#[cfg(native_hooks)]
#[allow(clippy::too_many_arguments)]
pub unsafe fn prepare(
    set: &mut crate::hook::HookSet,
    entry: usize,
    render: usize,
    node: bool,
    memory: impl Memory + Send + Sync + 'static,
    builders: Builders,
    buttons: Arc<RailButtons>,
    state: ListState,
    frames: Option<Frames>,
) -> Result<(), String> {
    if LIVE
        .set(Live {
            memory: Box::new(memory),
            builders,
            buttons,
            state,
            frames,
            asked: PendingRedraws::new(),
        })
        .is_err()
    {
        return Err("the server list is already wrapped".into());
    }
    // SAFETY: forwarded from the caller's contract; each detour has its target's signature and
    // calls the original with the same arguments. Both return through a slot, but
    // for a render giving a node.
    let first = unsafe { add_slotted(set, entry, entry_detour as EntryFn as usize) }
        .map_err(|e| e.to_string())?;
    let detour = if node {
        node_render_detour as NodeRenderFn as *const ()
    } else {
        render_detour as RenderFn as *const ()
    };
    // SAFETY: as above.
    let second = unsafe {
        if node {
            set.add(render as *const (), detour)
                .map(|hook| hook.original() as usize)
        } else {
            add_slotted(set, render, detour as usize)
        }
    }
    .map_err(|e| e.to_string())?;
    // Both stored before the set is installed, so a detour never runs without them.
    ENTRY.store(first, Ordering::Release);
    RENDER.store(second, Ordering::Release);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn item(plugin: &str, entry: &str, menu: &str) -> Item {
        Item {
            plugin: plugin.into(),
            entry: entry.into(),
            label: format!("{plugin}-{entry}"),
            menu: menu.into(),
            icon: None,
            when: None,
        }
    }

    fn button(plugin: &str, label: &str, icon: Option<&str>) -> Button {
        Button {
            plugin: plugin.into(),
            entry: "e".into(),
            label: label.into(),
            icon: icon.map(Into::into),
            tucked: false,
        }
    }

    #[test]
    fn every_rail_button_is_an_icon_never_a_wide_pill() {
        for b in [
            button("friends", "Friend Requests", Some("UserCircle")),
            button("indicators", "12 online\n340 servers", None),
            button("rpc", "RPC", None),
            button("rpc", "Some very long name indeed", Some("../bad")),
            button(READ_ALL, "Read all", None),
        ] {
            let (node, tip) = node(0, &b);
            let Node::Box(boxed) = &node else {
                panic!("a box: {node:?}");
            };
            assert_eq!(boxed.surface, Surface::RailIcon, "{b:?}");
            assert!(tip.is_some(), "{b:?}");
            // Only icons and short texts inside: nothing that could widen the list.
            let shown = format!("{node:?}");
            assert!(!shown.contains("Friend Requests"), "{shown}");
            assert!(!shown.contains("Some very long name"), "{shown}");
        }
        let (node, tip) = node(0, &button("friends", "Friend Requests", Some("UserCircle")));
        assert!(format!("{node:?}").contains("icons/UserCircle.svg"));
        assert_eq!(tip.as_deref(), Some("Friend Requests"));
    }

    #[test]
    fn counts_show_their_numbers_and_the_tooltip_the_whole_text() {
        assert_eq!(compact("12 online\n340 servers"), ["12", "340"]);
        assert_eq!(compact("1234567 online"), ["123"]);
        assert!(compact("").is_empty());
        let (node, tip) = node(0, &button("i", "12 online\n340 servers", None));
        let shown = format!("{node:?}");
        assert!(
            shown.contains("\"12\"") && shown.contains("\"340\""),
            "{shown}"
        );
        assert!(!shown.contains("online"), "{shown}");
        assert_eq!(tip.as_deref(), Some("12 online\n340 servers"));
        assert!(tip_top("RPC") > tip_top("12 online\n340 servers"));
    }

    #[derive(Default)]
    struct Words(HashMap<usize, u64>);
    impl Memory for Words {
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            buf.chunks_mut(8).enumerate().all(|(i, chunk)| {
                self.0.get(&(addr + i * 8)).is_some_and(|w| {
                    chunk.copy_from_slice(&w.to_le_bytes()[..chunk.len()]);
                    true
                })
            })
        }
    }

    const STATE: ListState = ListState {
        field: 0x40,
        borrow: 0x10,
        remeasure: 0,
    };

    #[test]
    fn many_renders_within_the_refresh_leave_one_pending_request() {
        use crate::hooks::element::stand_in;
        use crate::hooks::frames::tests::{Direct, frames, setup};
        let (window, list, _items) = setup();
        let live = Live {
            memory: Box::new(Direct),
            builders: stand_in::BUILDERS,
            buttons: RailButtons::new(None),
            state: STATE,
            frames: Some(frames()),
            asked: PendingRedraws::new(),
        };
        let cx: [u32; 4] = [0, 0, 21, 1];
        for _ in 0..50 {
            // SAFETY: stand-ins and buffers of this test.
            unsafe { live.ask_again(window.0.as_ptr() as usize, cx.as_ptr() as usize) };
        }
        assert_eq!(list.len, 1);
    }

    #[test]
    fn only_the_server_list_entries_are_buttons_and_at_most_four() {
        let mut items = vec![item("a", "x", "chat_bar"), item("b", "y", "message")];
        items.extend((0..6).map(|i| item("c", &format!("e{i}"), "server_list")));
        let buttons = buttons_of(items);
        assert_eq!(buttons.len(), MAX_BUTTONS);
        assert!(buttons.iter().all(|b| b.plugin == "c"));
        assert_eq!(buttons[0].entry, "e0");
    }

    #[test]
    fn each_button_has_a_tooltip_group_of_its_own() {
        use crate::hooks::element::stand_in;
        use crate::hooks::frames::tests::Direct;
        struct Two;
        impl MenuSink for Two {
            fn items(&self) -> Vec<Item> {
                vec![item("a", "x", "server_list"), item("b", "y", "server_list")]
            }
            fn click(&self, _: &str, _: &str, _: MenuClick) {}
        }
        let bar = RailButtons::new(Some(Arc::new(Two)));
        bar.refresh();
        stand_in::take_looks();
        let mut out = [0x11usize, 0x22, 0x33, 0];
        // SAFETY: the stand-ins, and an element of this test.
        assert!(unsafe {
            decorate(
                &stand_in::BUILDERS,
                &Direct,
                &bar,
                out.as_mut_ptr() as usize,
            )
        });
        let mut groups: Vec<String> = stand_in::take_looks()
            .into_iter()
            .filter_map(|l| l.group)
            .filter(|g| g.starts_with(TIP_GROUP))
            .collect();
        groups.sort();
        assert_eq!(groups, [format!("{TIP_GROUP}-0"), format!("{TIP_GROUP}-1")]);
    }

    #[test]
    fn read_all_is_tucked_under_home_while_its_setting_is_on() {
        use crate::hooks::element::stand_in;
        use crate::hooks::frames::tests::Direct;
        struct Both;
        impl MenuSink for Both {
            fn items(&self) -> Vec<Item> {
                vec![
                    item("b", "y", "server_list"),
                    item(READ_ALL, "read_all", "server_list"),
                ]
            }
            fn click(&self, _: &str, _: &str, _: MenuClick) {}
        }
        static ON: AtomicBool = AtomicBool::new(true);
        let bar = RailButtons::with(
            Some(Arc::new(Both)),
            Box::new(|_, _| None),
            Box::new(|| ON.load(Ordering::Relaxed)),
        );
        bar.refresh();
        assert!(bar.take_remeasure());
        let tucked = |bar: &RailButtons, tuck| -> Vec<bool> {
            bar.now(tuck).into_iter().map(|(_, _, t)| t).collect()
        };
        assert_eq!(tucked(&bar, true), [true, false], "only Read All, first");
        assert_eq!(tucked(&bar, false), [false, false], "never in a row");
        stand_in::take_looks();
        let mut out = [0x11usize, 0x22, 0x33, 0];
        // SAFETY: the stand-ins, and an element of this test.
        assert!(unsafe {
            decorate(
                &stand_in::BUILDERS,
                &Direct,
                &bar,
                out.as_mut_ptr() as usize,
            )
        });
        let looks = stand_in::take_looks();
        let tabs = looks
            .iter()
            .filter(|l| l.layout.height.1 == RAIL_TAB.1 / 16.0)
            .count();
        assert_eq!(tabs, 2, "the tab and what holds its tooltip");
        let group = format!("{TIP_GROUP}-0");
        let waits = |l: &&stand_in::Look| l.group_hover.as_ref().is_some_and(|(g, _)| *g == group);
        assert_eq!(
            looks.iter().filter(waits).count(),
            2,
            "its blue and its tooltip"
        );
        ON.store(false, Ordering::Relaxed);
        bar.refresh();
        assert!(bar.take_remeasure(), "Home's entry is higher now");
        assert_eq!(tucked(&bar, true), [false, false]);
    }

    #[test]
    fn a_changed_list_asks_for_the_measuring_once() {
        struct Fixed(Vec<Item>);
        impl MenuSink for Fixed {
            fn items(&self) -> Vec<Item> {
                self.0.clone()
            }
            fn click(&self, _: &str, _: &str, _: MenuClick) {}
        }
        let bar = RailButtons::new(Some(Arc::new(Fixed(vec![item("a", "x", "server_list")]))));
        assert!(!bar.take_remeasure());
        bar.refresh();
        assert!(bar.take_remeasure());
        assert!(!bar.take_remeasure(), "taken");
        bar.refresh();
        assert!(!bar.take_remeasure(), "the same buttons");
        assert_eq!(bar.now(true).len(), 1);
    }

    #[test]
    fn a_click_reaches_the_declaring_plugin_with_the_server_list_menu() {
        use std::sync::Mutex;
        use std::sync::mpsc;
        struct Spy(Mutex<mpsc::Sender<(String, String, MenuClick)>>);
        impl MenuSink for Spy {
            fn items(&self) -> Vec<Item> {
                vec![item("a", "x", "server_list"), item("b", "y", "server_list")]
            }
            fn click(&self, plugin: &str, entry: &str, click: MenuClick) {
                let _ = self
                    .0
                    .lock()
                    .unwrap()
                    .send((plugin.into(), entry.into(), click));
            }
        }
        let (tx, rx) = mpsc::channel();
        let bar = RailButtons::new(Some(Arc::new(Spy(Mutex::new(tx)))));
        bar.refresh();
        bar.press(1);
        let (plugin, entry, click) = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!((plugin.as_str(), entry.as_str()), ("b", "y"));
        assert_eq!(click.kind(), MenuKind::ServerList);
        bar.press(9);
        assert!(rx.recv_timeout(Duration::from_millis(100)).is_err());
    }

    #[test]
    fn the_list_is_measured_only_while_its_state_is_not_borrowed() {
        let rail = 0x1000;
        let boxed = 0x2000;
        let mut w = Words::default();
        w.0.insert(rail + 0x40, boxed as u64);
        w.0.insert(boxed + 0x10, 0);
        assert_eq!(measurable(&w, rail, &STATE), Some(rail + 0x40));
        w.0.insert(boxed + 0x10, 1);
        assert_eq!(measurable(&w, rail, &STATE), None, "borrowed");
        w.0.insert(boxed + 0x10, 0);
        w.0.insert(rail + 0x40, (boxed + 1) as u64);
        assert_eq!(measurable(&w, rail, &STATE), None, "misaligned");
        w.0.insert(rail + 0x40, 0);
        assert_eq!(measurable(&w, rail, &STATE), None, "null");
        assert_eq!(
            measurable(&Words::default(), rail, &STATE),
            None,
            "unreadable"
        );
    }
}

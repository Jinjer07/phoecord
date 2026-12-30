//! CharacterCounter's draft and limit, and PreviewMessage's draft, on macOS (#1657).
//!
//! Elsewhere the draft's editor is looked for through the window's input handler
//! ([`super::input_handler`]), by type names that sit beside their ids; a macOS build keeps the
//! two apart. Here the button row's render is given the chat pane, and
//! `phoecord_sigs::locate::composer_draft` says where in it the editor's `Entity` is, what type
//! that `Entity` names and where the editor's state keeps its text. So before each draw of the
//! row its own pane's draft is read, and the row then shows that count, also with two panes open.
//! After frames the drafts of the last panes drawn are read again, and a changed one has its pane
//! drawn. Memory reads only; an `Entity` of another type, or one the entity map does not hold,
//! gives no count.
//!
//! The plugins run in the proxy, so the account's tier is not known here. The limit is the
//! client's own answer ([`super::send_limit::seen`]), which the message box asks for as it is
//! drawn; until then nothing is shown. With FakeNitro on it is the faked one.

use crate::hooks::abi::Memory;
use crate::hooks::character_counter::{Shown, composer_entity, set_composer_entity};
use crate::hooks::frames::{entity_of, has_come, now_ms};
use crate::hooks::guard::LogFn;
use crate::hooks::input_handler::{EntityRef, Slot, entity_slot, text_at};
use crate::hooks::view_wrap::{RenderCall, ViewHook};
use phoecord_plugins::character_counter::{Tone, count};
use phoecord_sigs::locate::composer_draft::ComposerDraft;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

/// How many panes' drafts are read after frames, and how often at most, in ms.
const PANES: usize = 4;
const EVERY: u32 = 50;

/// The row's window and context among its render's arguments, as `view_wrap::set_args` counts them:
/// arm64 passes the pane, a small struct of the row's own, the window and the context.
pub const ROW_WINDOW: usize = 3;
pub const ROW_CX: usize = 4;

/// Set once the counter's views are registered: `macos::entry` then prepares the limit.
pub static REGISTERED: AtomicBool = AtomicBool::new(false);

/// What the counter reads and where its count goes.
pub struct Source {
    pub place: ComposerDraft,
    pub effects: bool,
    /// The longest message the client allows, 0 while not known.
    pub limit: fn() -> usize,
    /// Takes the count for the row about to be drawn; whether it changed.
    pub show: fn(Option<Shown>) -> bool,
}

/// A pane whose row was drawn, and what its count was worked out from.
struct Pane {
    state: usize,
    /// The entity the row's render was given, 0 when none was read.
    owner: usize,
    editor: usize,
    text: String,
    limit: usize,
}

/// The hook on the button row's render: works the count out before the row is drawn.
pub struct PaneDrafts<M> {
    memory: M,
    source: Source,
    panes: Mutex<Vec<Pane>>,
    log: LogFn,
    /// What was logged already: a first count, no limit yet, no editor.
    told: [AtomicBool; 3],
    read_at: AtomicU32,
}

const COUNTED: usize = 0;
const NO_LIMIT: usize = 1;
const NO_EDITOR: usize = 2;

impl<M: Memory + Send + Sync + 'static> PaneDrafts<M> {
    pub fn new(memory: M, source: Source, log: LogFn) -> Arc<Self> {
        Arc::new(PaneDrafts {
            memory,
            source,
            panes: Mutex::default(),
            log,
            told: [const { AtomicBool::new(false) }; 3],
            read_at: AtomicU32::new(0),
        })
    }

    fn tell(&self, what: usize, line: impl FnOnce() -> String) {
        if !self.told[what].swap(true, Ordering::AcqRel) {
            (self.log)(&line());
        }
    }

    /// Reads the draft of the pane a row is drawn for and keeps it for [`Self::changed`].
    fn count(&self, call: &RenderCall) -> Option<Shown> {
        let app = self.memory.word(call.cx)?;
        let Some(editor) = editor_of(&self.memory, &self.source.place, call.state) else {
            self.tell(NO_EDITOR, || {
                "character counter: no text editor in the pane, nothing is counted".to_owned()
            });
            return None;
        };
        // One that cannot be read now counts as empty until the read after the frame.
        let text = text_of(&self.memory, &self.source.place, app, editor).unwrap_or_default();
        let limit = (self.source.limit)();
        let shown = shown(&text, limit, self.source.effects);
        if !text.is_empty() && limit == 0 {
            self.tell(NO_LIMIT, || {
                "character counter: the client has not said the limit yet".to_owned()
            });
        }
        if let Some((count, limit, ..)) = shown {
            self.tell(COUNTED, || {
                format!("character counter: first count, {count}/{limit}")
            });
        }
        if let Ok(mut panes) = self.panes.lock() {
            panes.retain(|pane| pane.editor != editor);
            if panes.len() == PANES {
                panes.remove(0);
            }
            panes.push(Pane {
                state: call.state,
                owner: entity_of(&self.memory, call.cx).unwrap_or(0) as usize,
                editor,
                text,
                limit,
            });
        }
        shown
    }

    /// Reads the kept panes' drafts again; the entities to draw for those that changed.
    fn changed(&self, app: usize) -> Vec<u64> {
        let limit = (self.source.limit)();
        let mut draw = Vec::new();
        let Ok(mut panes) = self.panes.try_lock() else {
            return draw;
        };
        panes.retain_mut(|pane| {
            let text = match text_of(&self.memory, &self.source.place, app, pane.editor) {
                Ok(text) => text,
                Err(gone) => return !gone,
            };
            if text != pane.text || limit != pane.limit {
                pane.text = text;
                pane.limit = limit;
                // The entity the row was drawn with, when it is that pane; else the composer
                // drawn last.
                let own = matches!(
                    entity_slot(&self.memory, app, pane.owner),
                    Slot::Live { state, .. } if state == pane.state
                );
                let entity = if own {
                    pane.owner as u64
                } else {
                    composer_entity()
                };
                if entity != 0 && !draw.contains(&entity) {
                    draw.push(entity);
                }
            }
            true
        });
        draw
    }

    /// The task after frames: at most every [`EVERY`] ms, draws the panes whose draft changed.
    pub fn after_frame(&self, app: usize) {
        let now = now_ms();
        let last = self.read_at.load(Ordering::Acquire);
        if last != 0 && !has_come(now, last.wrapping_add(EVERY)) {
            return;
        }
        self.read_at.store(now.max(1), Ordering::Release);
        for entity in self.changed(app) {
            // SAFETY: the watch chain runs after a frame on the client's UI thread with its app;
            // the ids are those renders were given.
            unsafe { crate::hooks::frames::notify(app, entity) };
        }
    }
}

/// The entity of the editor in the pane at `pane`, when it names the editor's type.
fn editor_of(memory: &impl Memory, place: &ComposerDraft, pane: usize) -> Option<usize> {
    let entity = EntityRef::read(memory, pane.checked_add(place.editor)?)?;
    let mut halves = [&entity.ty[..8], &entity.ty[8..]]
        .map(|half| u64::from_le_bytes(half.try_into().unwrap_or_default()));
    let mut want = place.type_id;
    halves.sort_unstable();
    want.sort_unstable();
    (halves == want).then_some(entity.id)
}

/// The text of `editor`; `Err(true)` when that entity is gone, `Err(false)` when its text cannot
/// be read now.
fn text_of(
    memory: &impl Memory,
    place: &ComposerDraft,
    app: usize,
    editor: usize,
) -> Result<String, bool> {
    match entity_slot(memory, app, editor) {
        Slot::Live { state, .. } => text_at(memory, state + place.text).map_err(|_| false),
        Slot::Busy => Err(false),
        Slot::Gone => Err(true),
    }
}

/// The message box of the button row drawn last, for PreviewMessage's click: a press on a button
/// of a row has that row drawn first, so with two panes open it is the one that was clicked.
/// Nothing of the text is read before the click.
pub struct LastRow {
    place: ComposerDraft,
    /// The app and the editor's entity, 0 when the row's pane had none.
    at: Mutex<(usize, usize)>,
}

static LAST_ROW: OnceLock<LastRow> = OnceLock::new();

impl LastRow {
    pub fn new(place: ComposerDraft) -> Self {
        LastRow {
            place,
            at: Mutex::new((0, 0)),
        }
    }

    fn drawn(&self, memory: &impl Memory, call: &RenderCall) {
        let seen = memory
            .word(call.cx)
            .zip(editor_of(memory, &self.place, call.state));
        if let Ok(mut at) = self.at.lock() {
            *at = seen.unwrap_or_default();
        }
    }

    /// The text in that message box now, or why there is none. On the client's UI thread only.
    fn text(&self, memory: &impl Memory) -> Result<String, &'static str> {
        let (app, editor) = self.at.lock().map(|at| *at).unwrap_or_default();
        if app == 0 || editor == 0 {
            return Err("no message box was drawn");
        }
        match text_of(memory, &self.place, app, editor) {
            Ok(text) if text.trim().is_empty() => Err("the message box is empty"),
            Ok(text) => Ok(text),
            Err(true) => Err("the message box is gone"),
            Err(false) => Err("the message box cannot be read now"),
        }
    }
}

/// Remembers the message box of each button row drawn, for [`clicked`]. The hook to register on
/// the row's render.
pub fn watch_rows<M: Memory + Send + Sync + 'static>(
    memory: M,
    place: ComposerDraft,
) -> RowSeen<M> {
    LAST_ROW.get_or_init(|| LastRow::new(place));
    RowSeen(memory)
}

/// The draft beside the button just clicked, read at this moment, or why there is none.
pub fn clicked(memory: &impl Memory) -> Result<String, &'static str> {
    LAST_ROW
        .get()
        .ok_or("the draft is not read here")?
        .text(memory)
}

/// See [`watch_rows`].
pub struct RowSeen<M>(M);

impl<M: Memory + Send + Sync + 'static> ViewHook for RowSeen<M> {
    fn before(&self, call: &RenderCall) {
        if let Some(last) = LAST_ROW.get() {
            last.drawn(&self.0, call);
        }
    }
}

/// The count of `text`; nothing for an empty one or without a limit.
fn shown(text: &str, limit: usize, effects: bool) -> Option<Shown> {
    let count = count(text);
    if count == 0 || limit == 0 {
        return None;
    }
    let parts = if count > limit {
        crate::hooks::send_limit::parts(text, limit).unwrap_or(0)
    } else {
        1
    };
    Some((count, limit, parts, Tone::of(count, limit, effects)))
}

/// [`PaneDrafts`] on the button row's render, before the row and the count beside it are drawn.
pub struct BeforeRow<M>(pub Arc<PaneDrafts<M>>);

impl<M: Memory + Send + Sync + 'static> ViewHook for BeforeRow<M> {
    fn before(&self, call: &RenderCall) {
        (self.0.source.show)(self.0.count(call));
    }
}

/// On the composer's render: remembers its entity, which a changed draft draws again when the
/// row's own is not known.
pub struct ComposerSeen<M>(pub M);

impl<M: Memory + Send + Sync + 'static> ViewHook for ComposerSeen<M> {
    fn before(&self, call: &RenderCall) {
        if let Some(entity) = entity_of(&self.0, call.cx) {
            set_composer_entity(entity);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::found::View;
    use std::sync::atomic::AtomicUsize;

    const TYPE: [u64; 2] = [0x8BF3_2E88_3A31_2C59, 0x9936_6005_F835_D561];
    const EDITOR: usize = 0x1_0000_0001;
    const PANE: usize = 0x2_0000_0001;

    /// Reads the test's own buffers.
    struct Own;

    impl Memory for Own {
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            if addr < 0x1_0000 {
                return false;
            }
            // SAFETY: the tests read only their own buffers.
            unsafe {
                std::ptr::copy_nonoverlapping(addr as *const u8, buf.as_mut_ptr(), buf.len())
            };
            true
        }
    }

    /// A client with one pane and its editor, laid out as `place` says.
    struct World {
        app: Box<[usize; 16]>,
        slots: Box<[usize; 9]>,
        pane: Box<[usize; 0x400]>,
        state: Box<[usize; 32]>,
        cx: Box<[usize; 4]>,
        text: String,
        place: ComposerDraft,
    }

    impl World {
        fn new(editor: usize, text: usize) -> World {
            let mut world = World {
                app: Box::new([0; 16]),
                slots: Box::new([0; 9]),
                pane: Box::new([0; 0x400]),
                state: Box::new([0; 32]),
                cx: Box::new([0; 4]),
                text: String::new(),
                place: ComposerDraft {
                    editor,
                    text,
                    // As the locator gives them: not in the order they are kept in.
                    type_id: [TYPE[1], TYPE[0]],
                },
            };
            let slot = |state: usize| [1 << 32, state, 0x1000];
            let (state, pane) = (world.state.as_ptr() as usize, world.pane.as_ptr() as usize);
            world.slots[3..6].copy_from_slice(&slot(state));
            world.slots[6..9].copy_from_slice(&slot(pane));
            // The entity map at `app + 0x28`: its slots' pointer and count.
            world.app[6] = world.slots.as_ptr() as usize;
            world.app[7] = 3;
            let map = world.app.as_ptr() as usize;
            world.pane[editor / 8..][..4].copy_from_slice(&[
                EDITOR,
                map,
                TYPE[0] as usize,
                TYPE[1] as usize,
            ]);
            // A context: the app, then its entity.
            world.cx[0] = world.app();
            world.cx[1] = PANE;
            world
        }

        fn app(&self) -> usize {
            self.app.as_ptr() as usize
        }

        fn types(&mut self, text: &str) {
            self.text = text.to_owned();
            self.state[self.place.text / 8] = self.text.as_ptr() as usize;
            self.state[self.place.text / 8 + 1] = self.text.len();
        }

        fn call(&self) -> RenderCall {
            RenderCall {
                view: View::ComposerButtons,
                out: 0,
                state: self.pane.as_ptr() as usize,
                window: 0x11,
                cx: self.cx.as_ptr() as usize,
            }
        }

        fn drafts(&self, limit: fn() -> usize) -> Arc<PaneDrafts<Own>> {
            let source = Source {
                place: self.place,
                effects: true,
                limit,
                show: |_| false,
            };
            PaneDrafts::new(Own, source, Arc::new(|_: &str| {}))
        }
    }

    #[test]
    fn the_panes_draft_is_counted_with_the_offsets_of_both_builds() {
        for (editor, text) in [(0x1a80, 0x38), (0x1b78, 0x58)] {
            let mut world = World::new(editor, text);
            let drafts = world.drafts(|| 4000);
            assert_eq!(drafts.count(&world.call()), None, "an empty message box");
            // UTF-16 units, as the client counts.
            world.types("h\u{e9}\u{1f600}");
            assert_eq!(
                drafts.count(&world.call()),
                Some((4, 4000, 1, Tone::Muted)),
                "editor {editor:#x}"
            );
            world.types(&"x".repeat(4001));
            assert_eq!(
                drafts.count(&world.call()).map(|s| (s.0, s.3)),
                Some((4001, Tone::Red))
            );
        }
    }

    #[test]
    fn nothing_is_counted_without_the_limit_or_the_editor() {
        let mut world = World::new(0x1b78, 0x58);
        world.types("hi");
        assert_eq!(world.drafts(|| 0).count(&world.call()), None);
        let drafts = world.drafts(|| 2000);
        assert!(drafts.count(&world.call()).is_some());
        // The editor is being updated, then dropped.
        world.slots[3] |= 1;
        assert_eq!(drafts.count(&world.call()), None);
        world.slots[3] = 2 << 32;
        assert_eq!(drafts.count(&world.call()), None);
        world.slots[3] = 1 << 32;
        assert!(drafts.count(&world.call()).is_some());
        // Something else is in its place.
        world.pane[0x1b78 / 8 + 2] ^= 1;
        assert_eq!(drafts.count(&world.call()), None);
    }

    #[test]
    fn a_click_reads_the_box_of_the_row_drawn_last_as_it_is_then() {
        let (mut left, mut right) = (World::new(0x1b78, 0x58), World::new(0x1b78, 0x58));
        let last = LastRow::new(left.place);
        assert_eq!(last.text(&Own), Err("no message box was drawn"));
        last.drawn(&Own, &left.call());
        last.drawn(&Own, &right.call());
        left.types("left");
        assert_eq!(last.text(&Own), Err("the message box is empty"));
        right.types("  \n");
        assert_eq!(last.text(&Own), Err("the message box is empty"));
        // Typed after the row was drawn.
        right.types("a *draft*");
        assert_eq!(last.text(&Own).as_deref(), Ok("a *draft*"));
        last.drawn(&Own, &left.call());
        assert_eq!(last.text(&Own).as_deref(), Ok("left"));
        // Being updated, then dropped.
        left.slots[3] |= 1;
        assert_eq!(last.text(&Own), Err("the message box cannot be read now"));
        left.slots[3] = 2 << 32;
        assert_eq!(last.text(&Own), Err("the message box is gone"));
        // A pane with something else in the editor's place takes no other pane's text.
        right.pane[0x1b78 / 8 + 2] ^= 1;
        last.drawn(&Own, &right.call());
        assert_eq!(last.text(&Own), Err("no message box was drawn"));
    }

    #[test]
    fn a_changed_draft_or_limit_draws_its_pane_once() {
        static LIMIT: AtomicUsize = AtomicUsize::new(0);
        let mut world = World::new(0x1a80, 0x38);
        world.types("hi");
        let drafts = world.drafts(|| LIMIT.load(Ordering::Relaxed));
        drafts.count(&world.call());
        let app = world.app();
        assert!(drafts.changed(app).is_empty());
        world.types("hi!");
        assert_eq!(drafts.changed(app), [PANE as u64]);
        assert!(drafts.changed(app).is_empty(), "told once");
        LIMIT.store(2000, Ordering::Relaxed);
        assert_eq!(drafts.changed(app), [PANE as u64]);
        // While the editor is updated the draft stays; a dropped one is forgotten.
        world.slots[3] |= 1;
        world.types("");
        assert!(drafts.changed(app).is_empty());
        assert_eq!(drafts.panes.lock().unwrap().len(), 1);
        world.slots[3] = 2 << 32;
        assert!(drafts.changed(app).is_empty());
        assert!(drafts.panes.lock().unwrap().is_empty());
    }

    /// The row's render as arm64 has it: what it makes returned through `x8`, the pane, two
    /// words of its own, the window and the context.
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    #[test]
    fn the_count_is_ready_before_the_row_is_drawn() {
        use crate::hooks::view_wrap::{ViewHooks, prepare, set_args};
        use std::hint::black_box;
        static SHOWN: Mutex<Option<Shown>> = Mutex::new(None);

        #[repr(C)]
        #[derive(Debug, PartialEq)]
        struct Row {
            given: [usize; 4],
            count: usize,
        }
        type Render = extern "C-unwind" fn(usize, usize, usize, usize) -> Row;
        #[inline(never)]
        extern "C-unwind" fn row(pane: usize, own: usize, window: usize, cx: usize) -> Row {
            Row {
                given: [pane, own, window, cx],
                count: SHOWN.lock().unwrap().map_or(0, |s| s.0),
            }
        }

        let mut world = World::new(0x1b78, 0x58);
        world.types("hello");
        let source = Source {
            place: world.place,
            effects: true,
            limit: || 2000,
            show: |value| {
                *SHOWN.lock().unwrap() = value;
                true
            },
        };
        let log: LogFn = Arc::new(|_: &str| {});
        let drafts = PaneDrafts::new(crate::hooks::ProcessMemory, source, log.clone());
        let mut hooks = ViewHooks::new();
        hooks.add(View::ComposerButtons, BeforeRow(drafts));
        set_args(View::ComposerButtons, ROW_WINDOW, ROW_CX);
        let mut set = crate::hook::HookSet::new();
        // SAFETY: the target is a function of this test in the shape of the client's render.
        let results = unsafe { prepare(&mut set, hooks, |_| Ok(row as Render as usize), &log) };
        assert_eq!(results, [(View::ComposerButtons, Ok(()))]);
        set.install_all().unwrap();
        let call = world.call();
        let drawn = black_box(row as Render)(call.state, 7, call.window, call.cx);
        assert_eq!(
            drawn,
            Row {
                given: [call.state, 7, call.window, call.cx],
                count: 5,
            }
        );
        set.uninstall_all().unwrap();
    }
}

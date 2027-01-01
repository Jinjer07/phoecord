//! The chat pane's rich-text entity and GPUI's borrowed-string edit.

use super::{Expr, Trace, current_view, render_window, trace, unique};
use crate::{
    Found,
    index::{Func, Index, Isa, Native, Op, Reg, Step, Value},
};

const RICH: &[u8] = b"mana_gpui::components::rich_text::state::RichTextState";

fn steps(ix: &Index<'_>, f: &Func<'_>) -> Vec<Step> {
    if ix.isa == Isa::Aarch64 {
        f.flat_steps()
    } else {
        f.steps()
    }
}

/// Mach-O outlines the register saves before calling `Any::type_id` through
/// its vtable. The callee-saved arguments survive that call.
fn callback_steps(ix: &Index<'_>, f: &Func<'_>) -> Vec<Step> {
    let mut result = Vec::new();
    for step in steps(ix, f) {
        if ix.isa == Isa::Aarch64
            && let Op::Call(target) = step.op
            && let Ok(stub) = ix.func(target)
            && stub.size() <= 48
        {
            let body = stub.steps();
            if let Some((last, setup)) = body.split_last()
                && let Native::Arm64(crate::arm64::Insn::Br { rn }) = last.native
                && setup.iter().any(
                    |s| matches!(s.op, Op::Load { reg, base: 2, offset: 24, size: 8 } if reg == rn),
                )
            {
                result.extend_from_slice(setup);
            }
        }
        result.push(step);
    }
    result
}

#[derive(Clone, Copy, Debug, serde::Deserialize, serde::Serialize)]
pub struct ComposerInput {
    /// The primary editor's `Entity<RichTextState>` in `ChatPaneView`.
    pub editor: usize,
    /// Window's `Rc<Cell<bool>>` observing OS window activation.
    pub active: usize,
    /// `fn(&Entity<RichTextState>, &mut App, &String)`.
    pub insert: usize,
    /// The render drawing the message box when the button row's render no
    /// longer does (2.0.101321), taking the same pane, channel, Window and
    /// Context.
    pub field: Option<usize>,
}

/// The render drawing the message box and the editor `Entity`'s offset in its
/// pane (CtrlEnterSend, P.87).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct MessageBox {
    pub render: usize,
    pub editor: usize,
    /// Whether that render is the button row's.
    pub bar: bool,
}

/// The caret observes both focus within the editor and window activation.
/// Before logging the pair it reads the activation cell inline or goes
/// through the active-window test and its tracked getter. The observer gets
/// the Window either through its boxed closure (Linux, and macOS from build
/// 100825) or directly as its second argument, and the App either as its
/// fourth argument or behind the Context in its third (Windows 100825).
fn active_window(ix: &Index<'_>) -> Found<usize> {
    let log = b"caret focus state changed";
    let f = ix.literal(log).one("rich-text caret focus change")?;
    let steps = steps(ix, &f);
    let before = steps
        .iter()
        .position(|step| {
            matches!(step.op, Op::Addr { target, .. }
      if ix.image.read(target, log.len()) == Some(log))
        })
        .ok_or("caret focus log")?;
    let windows = [parameter(ix, 0).field(0, 8).field(0, 8), parameter(ix, 1)];
    let apps = [parameter(ix, 3), parameter(ix, 2).field(0, 8)];
    let mut offsets = Vec::new();
    let mut checks = Vec::new();
    let cell = |step: &crate::index::Step, regs: &Trace, window: &Expr| {
        let Op::Load {
            base,
            offset: 16,
            size: 1,
            ..
        } = step.op
        else {
            return None;
        };
        let Expr::Field(owner, field, 8) = regs.get(base) else {
            return None;
        };
        (*owner == *window)
            .then(|| usize::try_from(field).ok())
            .flatten()
    };
    trace(ix, &steps[..before], |step, regs| {
        for window in &windows {
            offsets.extend(cell(step, regs, window));
        }
        if let Op::Call(target) = step.op
            && windows.contains(&argument(ix, regs, 0))
            && apps.contains(&argument(ix, regs, 1))
        {
            checks.push(target);
        }
    });
    for check in checks {
        let f = ix.func(check)?;
        let Some(getter) = f.calls().first().and_then(|&g| ix.func(g).ok()) else {
            continue;
        };
        trace(ix, &getter.steps(), |step, regs| {
            offsets.extend(cell(step, regs, &parameter(ix, 0)));
        });
    }
    unique(offsets, "rich-text window activation cell")
}

/// Where Discord's rich-text editors keep their focus and entity, for telling
/// a focused message box from other inputs while a key is dispatched.
#[derive(Clone, Copy, Debug, serde::Deserialize, serde::Serialize)]
pub struct RichTextFocus {
    /// The caret's focus observer, which runs on every focus change of its
    /// editor.
    pub observer: usize,
    pub args: ObserverArgs,
    /// Where [`Self::args`] keep the editor's entity id: the offset of the
    /// captures' `&WeakEntity<RichTextState>`, or of the Context's
    /// `WeakEntity`, whose entity id opens it as it opens an `Entity`.
    pub entity: usize,
    /// `RichTextState`'s `FocusHandle`, which opens with its 8-byte `FocusId`.
    pub handle: usize,
    /// `Window`'s focused `FocusId`, which reads 0 while nothing has focus.
    pub focused: usize,
}

/// The observer's arguments.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub enum ObserverArgs {
    /// GPUI's update callback with the observer inlined, `fn(&Captures, &mut
    /// RichTextState, _, &mut App)`, whose captures hold the window behind
    /// their first word.
    Captures,
    /// The observer itself, `fn(&mut RichTextState, &mut Window, &mut
    /// Context<RichTextState>)`, which Windows 100825 keeps out of two update
    /// callbacks.
    Context,
}

/// The caret observer clones its editor's `WeakEntity`, then tests
/// `FocusHandle::is_focused(&state.handle, window)`, which compares the
/// handle's id with the window's.
pub fn focus(ix: &Index<'_>) -> Found<RichTextFocus> {
    let observer = ix
        .literal(b"caret focus state changed")
        .one("rich-text caret focus change")?;
    let forms = [
        (
            ObserverArgs::Captures,
            parameter(ix, 1),
            parameter(ix, 0).field(0, 8).field(0, 8),
        ),
        (ObserverArgs::Context, parameter(ix, 0), parameter(ix, 1)),
    ];
    let mut clones = Vec::new();
    let mut tests = Vec::new();
    trace(ix, &steps(ix, &observer), |step, regs| {
        let Op::Call(target) = step.op else { return };
        let test = forms.iter().find_map(|(args, state, window)| {
            let Expr::Offset(base, handle) = argument(ix, regs, 0) else {
                return None;
            };
            (argument(ix, regs, 1) == *window && *base == *state)
                .then(|| Some((*args, usize::try_from(handle).ok()?, target)))
                .flatten()
        });
        if let Some(test) = test {
            tests.push(test);
        } else {
            clones.extend(captured_clone(ix, regs, target));
        }
    });
    let (args, handle, test) = unique(tests, "rich-text focus test")?;
    let (entity, clone, source) = match args {
        ObserverArgs::Captures => clones
            .first()
            .copied()
            .ok_or("rich-text weak entity clone")?,
        ObserverArgs::Context => context_entity(ix, &observer)?,
    };
    if !loads(ix, clone, source, 8) {
        return Err("the weak entity's id no longer opens it".into());
    }
    let mut focused = None;
    trace(ix, &steps(ix, &ix.func(test)?), |step, regs| {
        if focused.is_none()
            && let Op::Load {
                base,
                offset,
                size: 4,
                ..
            } = step.op
            && let Some(offset) = window_field(&regs.get(base), &parameter(ix, 1), offset)
        {
            focused = usize::try_from(offset).ok();
        }
    });
    Ok(RichTextFocus {
        observer: observer.start,
        args,
        entity,
        handle,
        focused: focused.ok_or("window focus read")?,
    })
}

/// The offset in `window` of what is `offset` bytes on from `base`. The focused id lies past what an
/// arm64 load reaches, which adds the high part to the window's address first.
fn window_field(base: &Expr, window: &Expr, offset: isize) -> Option<isize> {
    match base {
        Expr::Offset(of, high) if **of == *window => high.checked_add(offset),
        _ => (base == window).then_some(offset),
    }
}

/// A call to `target` cloning the `&WeakEntity` the captures in the first
/// parameter hold, as `(offset in the captures, target, the clone's source
/// argument)`. arm64 returns the clone through x8, so its source comes first.
fn captured_clone(ix: &Index<'_>, regs: &Trace, target: usize) -> Option<(usize, usize, usize)> {
    [0, 1].into_iter().find_map(|source| {
        let Expr::Field(captures, entity, 8) = argument(ix, regs, source) else {
            return None;
        };
        (*captures == parameter(ix, 0) && entity > 0)
            .then(|| Some((usize::try_from(entity).ok()?, target, usize::from(source))))
            .flatten()
    })
}

/// Where each update callback calling the observer `body` clones the
/// captured `WeakEntity` into the Context it passes, as `(offset in the
/// Context, clone, the clone's source argument)`.
fn context_entity(ix: &Index<'_>, body: &Func<'_>) -> Found<(usize, usize, usize)> {
    let mut found = Vec::new();
    for callback in body.callers().iter() {
        let mut clones = Vec::new();
        trace(ix, &steps(ix, callback), |step, regs| {
            let Op::Call(target) = step.op else { return };
            if target != body.start {
                if let Some((_, clone, source)) = captured_clone(ix, regs, target) {
                    clones.push((regs.get(ix.isa.sret()), clone, source));
                }
                return;
            }
            let Expr::Stack(cx) = argument(ix, regs, 2) else {
                return;
            };
            found.extend(clones.iter().filter_map(|(into, clone, source)| {
                let Expr::Stack(into) = *into else {
                    return None;
                };
                Some((usize::try_from(into - cx).ok()?, *clone, *source))
            }));
        });
    }
    unique(found, "rich-text context entity")
}

/// Whether `func` reads the word at `offset` of its argument `source`, where
/// a `WeakEntity` clone finds the `Weak` it counts.
fn loads(ix: &Index<'_>, func: usize, source: usize, offset: isize) -> bool {
    let Ok(func) = ix.func(func) else {
        return false;
    };
    let mut found = false;
    trace(ix, &steps(ix, &func), |step, regs| {
        found |= matches!(step.op, Op::Load { base, offset: at, size: 8, .. }
         if at == offset && regs.get(base) == parameter(ix, source));
    });
    found
}

fn parameter(ix: &Index<'_>, n: usize) -> Expr {
    ix.isa.arg(n).map_or(Expr::Unknown, Expr::Arg)
}

fn argument(ix: &Index<'_>, regs: &Trace, n: u8) -> Expr {
    ix.isa.arg(usize::from(n)).map_or_else(
        || regs.load(regs.get(ix.isa.sp()), isize::from(n) * 8, 8),
        |arg| regs.get(arg),
    )
}

struct Update {
    editor: Expr,
    app: Expr,
    capture: Expr,
    callback: usize,
    target: usize,
}

/// GPUI takes an App, an entity, its type name, and a borrowed `FnMut`. The
/// capture contains the user closure, entity, and completion flag.
fn updates(ix: &Index<'_>, f: &Func<'_>, mut visit: impl FnMut(Update)) {
    trace(ix, &steps(ix, f), |step, regs| {
        let Op::Call(target) = step.op else { return };
        let Expr::Imm(name) = argument(ix, regs, 2) else {
            return;
        };
        let Expr::Imm(vtable) = argument(ix, regs, 5) else {
            return;
        };
        let (Ok(name), Ok(vtable)) = (usize::try_from(name), usize::try_from(vtable)) else {
            return;
        };
        let Some(table) = ix.image.read(vtable, 40) else {
            return;
        };
        if ix.image.read(name, RICH.len()) != Some(RICH)
            || argument(ix, regs, 3) != Expr::Imm(RICH.len() as u64)
            || table[8..16] != 24_u64.to_le_bytes()
            || table[16..24] != 8_u64.to_le_bytes()
        {
            return;
        }
        let Some(callback) = ix.image.read_usize(vtable + 32) else {
            return;
        };
        let closure = argument(ix, regs, 4);
        let editor = argument(ix, regs, 1);
        if regs.load(closure.clone(), 8, 8) != editor {
            return;
        }
        visit(Update {
            editor,
            app: argument(ix, regs, 0),
            capture: regs.load(regs.load(closure, 0, 8), 0, 8),
            callback,
            target,
        });
    });
}

/// The author-mention action formats the mention, then inserts that string
/// into the pane's editor with `RichTextState::insert_text(state, ptr, len,
/// cx)`.
fn mention(ix: &Index<'_>) -> Found<(usize, usize, usize)> {
    let f = ix.source("chat/author_mention.rs").one("mention author")?;
    let mut found = Vec::new();
    updates(ix, &f, |update| {
        let Expr::Offset(pane, offset) = update.editor else {
            return;
        };
        if *pane != parameter(ix, 0) || update.app != parameter(ix, 3).field(0, 8) {
            return;
        }
        let Ok(offset) = usize::try_from(offset) else {
            return;
        };
        let Ok(callback) = ix.func(update.callback) else {
            return;
        };
        trace(ix, &callback_steps(ix, &callback), |step, regs| {
            if let Op::Call(insert) = step.op
                && argument(ix, regs, 0) == parameter(ix, 1)
                && let cx @ Expr::Stack(_) = argument(ix, regs, 3)
                && regs.load(cx, 0, 8) == parameter(ix, 3)
            {
                found.push((offset, update.target, insert));
            }
        });
    });
    unique(found, "author mention editor update")
}

/// The editable branch clones the editor from the saved pane argument, then
/// reads that clone as a `RichTextState` entity. The mode switch above it can
/// be an indirect jump table. x86 builds spill the saved pane to a frame slot
/// past that switch and reload it just before taking the editor's address.
fn draws_editor(ix: &Index<'_>, body: &[Step], editor: usize) -> bool {
    let (Some(pane), Some(slot)) = (ix.isa.slot_arg(0), ix.isa.slot()) else {
        return false;
    };
    let Ok(offset) = isize::try_from(editor) else {
        return false;
    };
    let mut saved = Vec::new();
    let mut homes = Vec::new();
    trace(ix, &body[..body.len().min(95)], |step, regs| {
        if let Op::Move { dst, src } = step.op
            && regs.get(src) == Expr::Arg(pane)
            && ix.isa.caller_saved() & (1 << dst) == 0
        {
            saved.push(Expr::Arg(dst).offset(offset));
            homes.push(dst);
        }
    });
    // Canary 2.0.101584 copies the saved pane once more, register to register,
    // into the one it takes the editor's address from.
    for step in body {
        if let Op::Move { dst, src } = step.op
            && homes.contains(&src)
            && !homes.contains(&dst)
            && ix.isa.caller_saved() & (1 << dst) == 0
            && dst != ix.isa.sp()
        {
            saved.push(Expr::Arg(dst).offset(offset));
            homes.push(dst);
        }
    }
    let frame = |base: Reg| {
        base == ix.isa.sp()
            || match ix.isa {
                Isa::Aarch64 => base == 29,
                Isa::Thumb2 => false,
                #[cfg(desktop_locators)]
                Isa::X86_64 { .. } => base == 5,
            }
    };
    let slots = body
        .iter()
        .filter_map(|step| match step.op {
            Op::Store {
                base,
                offset,
                size: 8,
                value: Value::Reg(reg),
            } if homes.contains(&reg) && frame(base) => Some((base, offset)),
            Op::StorePair {
                values: [first, second],
                base,
                offset,
                size: 8,
            } if frame(base) => {
                if homes.contains(&first) {
                    Some((base, offset))
                } else if homes.contains(&second) {
                    Some((base, offset + 8))
                } else {
                    None
                }
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    // arm64 reloads the spilled pane far above the offset, which it puts in a register of its own:
    // every register whose last write before `at` is such a reload.
    let reloads = |at: usize| {
        let mut seen = 0;
        body[..at]
            .iter()
            .rev()
            .filter_map(|step| {
                let fresh = step.writes & !seen;
                seen |= step.writes;
                match step.op {
                    Op::Load {
                        reg,
                        base,
                        offset: slot,
                        size: 8,
                    } if fresh & (1 << reg) != 0
                        && ix.isa.caller_saved() & (1 << reg) == 0
                        && slots.contains(&(base, slot)) =>
                    {
                        Some(Expr::Arg(reg).offset(offset))
                    }
                    _ => None,
                }
            })
            .collect::<Vec<_>>()
    };
    body.iter().enumerate().any(|(at, step)| {
        if !matches!(step.op, Op::Offset { offset: n, .. } if n == offset)
            && !matches!(step.op, Op::Imm { value, .. } if value == editor as u64)
        {
            return false;
        }
        let reloaded = match step.op {
            Op::Offset { base: pane, .. } => body[at.saturating_sub(3)..at]
                .iter()
                .rev()
                .find(|s| s.writes & (1 << pane) != 0)
                .and_then(|s| match s.op {
                    Op::Load {
                        reg,
                        base,
                        offset: slot,
                        size: 8,
                    } if reg == pane && slots.contains(&(base, slot)) => {
                        Some(Expr::Arg(pane).offset(offset))
                    }
                    _ => None,
                }),
            _ => None,
        };
        let reloads = match ix.isa {
            Isa::Aarch64 => reloads(at),
            _ => Vec::new(),
        };
        let window = &body[at..body.len().min(at + 20)];
        let mut clone = None;
        let mut cloned = None;
        let mut looked_up = false;
        let mut read = None;
        trace(ix, window, |s, regs| {
            if let Op::Call(target) = s.op {
                // The map is asked for the clone's own id, its two halves; another entity looked
                // up nearby says nothing of what is at the offset (macOS Stable 2.0.102170).
                looked_up |= cloned.as_ref().is_some_and(|out: &Expr| {
                    [0, 4].map(|at| regs.load(out.clone(), at, 4))
                        == [1, 2].map(|n| argument(ix, regs, n))
                });
                if let Some(out) = clone.take()
                    && argument(ix, regs, 0) == out
                {
                    read = Some(target);
                } else if saved.contains(&regs.get(pane))
                    || reloaded.as_ref() == Some(&regs.get(pane))
                    || reloads.contains(&regs.get(pane))
                    // Canary 2.0.102344 reloads the pane between the offset and the clone.
                    || ix.isa == Isa::Aarch64
                        && slots.iter().any(|&(base, at)| {
                            regs.load(regs.get(base), at, 8).offset(offset) == regs.get(pane)
                        })
                {
                    clone = Some(regs.get(slot));
                    cloned = clone.clone();
                }
            }
        });
        read.and_then(|target| ix.func(target).ok())
            .is_some_and(|get| names_rich(ix, &steps(ix, &get)))
            || cloned.is_some()
                && (looked_up || ix.isa != Isa::Aarch64)
                && reads_inline(ix, body, window)
    })
}

/// The largest offset looked at for an editor in a pane: 0x1b28 on Windows 2.0.102201.
const PANE_MAX: usize = 0x8000;

/// Every offset in its pane `body`, a render, draws a `RichTextState` entity from.
fn drawn_editors(ix: &Index<'_>, body: &[Step]) -> Vec<usize> {
    let mut offsets = body
        .iter()
        .filter_map(|step| match step.op {
            Op::Offset { offset, .. } => usize::try_from(offset).ok(),
            // arm64 puts an offset past `add`'s 12 bits in a register first.
            Op::Imm { value, .. } if ix.isa == Isa::Aarch64 => usize::try_from(value).ok(),
            _ => None,
        })
        .filter(|&at| (8..PANE_MAX).contains(&at) && at.is_multiple_of(8))
        .collect::<Vec<_>>();
    offsets.sort_unstable();
    offsets.dedup();
    offsets.retain(|&at| draws_editor(ix, body, at));
    offsets
}

/// Whether `run` loads the `RichTextState` type name.
fn names_rich(ix: &Index<'_>, run: &[Step]) -> bool {
    run.iter().any(|s| {
        matches!(s.op, Op::Addr { target, .. }
            if ix.image.read(target, RICH.len()) == Some(RICH))
    })
}

/// Whether `window` branches to a panic naming `RichTextState`, where builds
/// that inline `Entity::read` look the editor's clone up in place.
fn reads_inline(ix: &Index<'_>, body: &[Step], window: &[Step]) -> bool {
    window.iter().any(|s| {
        let Op::Branch(to) = s.op else { return false };
        body.iter()
            .position(|s| s.at == to)
            .is_some_and(|from| names_rich(ix, &body[from..body.len().min(from + 4)]))
    })
}

/// Whether `render` takes its Window as the fourth argument: the pane's channel comes before it.
fn takes_window(ix: &Index<'_>, render: &Func<'_>, view: usize) -> bool {
    render_window(ix, render.start, view).is_ok_and(|slot| slot == 3)
}

/// The render that draws the editor of the mention action: the button row's
/// where it still does, else the one that draws `composer-field`. The pane's
/// channel comes after it only while the Window is the fourth argument.
fn message_box_for(ix: &Index<'_>, editor: usize) -> Found<MessageBox> {
    let view = current_view(ix)?;
    let draws = |render: &Func<'_>| {
        takes_window(ix, render, view) && draws_editor(ix, &steps(ix, render), editor)
    };
    let bar = ix.func(crate::locate::composer::composer_buttons(ix)?)?;
    if draws(&bar) {
        return Ok(MessageBox {
            render: bar.start,
            editor,
            bar: true,
        });
    }
    let field = ix
        .literal(b"composer-field")
        .filter(draws)
        .one("message box render")?;
    Ok(MessageBox {
        render: field.start,
        editor,
        bar: false,
    })
}

/// The render that draws `composer-field`, and the editor it draws from its pane, read from that
/// render alone: Canary 2.0.102201 has no mention action any more. The one such render drawing
/// one `RichTextState` entity of its pane; two editors in it, or two such renders, are refused.
pub fn message_box_drawn(ix: &Index<'_>) -> Found<MessageBox> {
    let view = current_view(ix)?;
    let mut found = Vec::new();
    for render in ix.literal(b"composer-field").iter() {
        if takes_window(ix, render, view) {
            let editors = drawn_editors(ix, &steps(ix, render));
            found.extend(editors.into_iter().map(|editor| (render.start, editor)));
        }
    }
    match found[..] {
        [(render, editor)] => Ok(MessageBox {
            render,
            editor,
            bar: false,
        }),
        _ => Err(format!(
            "the message field draws {} editors of its pane: {found:x?}",
            found.len()
        )),
    }
}

/// The message box's render and editor offset, from the mention action's editor where the build
/// has that action, else from what the field's render draws.
pub fn message_box(ix: &Index<'_>) -> Found<MessageBox> {
    mention(ix)
        .and_then(|(editor, ..)| message_box_for(ix, editor))
        .or_else(|mention| message_box_drawn(ix).map_err(|drawn| format!("{mention}; {drawn}")))
}

/// The native update wrapper does all entity leasing and Context management.
///
/// Its only capture is its third argument, a borrowed String. Verify that
/// the callback reads exactly its pointer and length for the mention edit.
pub fn locate(ix: &Index<'_>) -> Found<ComposerInput> {
    let (editor, update_entity, insert_text) = mention(ix)?;
    let message_box = message_box_for(ix, editor)?;
    let mut wrappers = Vec::new();
    for site in ix.func(update_entity)?.flat_call_sites() {
        let Some(f) = ix.function(site) else { continue };
        if f.size() > 192 {
            continue;
        }
        let calls = steps(ix, &f)
            .into_iter()
            .take_while(|s| s.op != Op::Ret)
            .filter_map(|s| {
                if let Op::Call(t) = s.op {
                    Some(t)
                } else {
                    None
                }
            })
            .collect::<Vec<_>>();
        if calls != [update_entity] {
            continue;
        }
        updates(ix, &f, |update| {
            if update.editor != parameter(ix, 0)
                || update.app != parameter(ix, 1)
                || update.capture != parameter(ix, 2)
                || update.target != update_entity
            {
                return;
            }
            let Ok(callback) = ix.func(update.callback) else {
                return;
            };
            let string = parameter(ix, 0).field(0, 8).field(0, 8);
            trace(ix, &callback_steps(ix, &callback), |step, regs| {
                if step.op == Op::Call(insert_text)
                    && argument(ix, regs, 0) == parameter(ix, 1)
                    && argument(ix, regs, 1) == string.clone().field(8, 8)
                    && argument(ix, regs, 2) == string.clone().field(16, 8)
                {
                    wrappers.push(f.start);
                }
            });
        });
    }
    Ok(ComposerInput {
        editor,
        active: active_window(ix)?,
        insert: unique(wrappers, "borrowed composer insert")?,
        field: (!message_box.bar).then_some(message_box.render),
    })
}

#[cfg(all(test, desktop_locators))]
mod tests {
    use super::*;
    use crate::image::{DataHits, Format, Image, Pdata, Segment};
    use std::borrow::Cow;

    const BASE: usize = 0x1_4000_0000;
    const TEXT: usize = BASE + 0x1000;
    const NAME: usize = BASE + 0x8000;
    const PDATA: usize = BASE + 0x9000;
    const OTHER_NAME: usize = NAME + 0x100;

    /// `opcode rel32` at `code`'s end, reaching `target`.
    fn rel(code: &mut Vec<u8>, opcode: &[u8], target: usize) {
        code.extend(opcode);
        let next = TEXT + code.len() + 4;
        code.extend(&(target as i64 - next as i64).to_le_bytes()[..4]);
    }

    /// What a render (`fn(out, pane, ..)`) draws of its pane: for each `(offset, type name)`, the
    /// entity there cloned and looked up in place, with a panic naming its type.
    fn drawn(entities: &[(u32, usize)]) -> Vec<usize> {
        const CLONE: usize = TEXT + 0x800;
        // mov rsi, rdx
        let mut code = vec![0x48, 0x89, 0xD6];
        let mut jumps = Vec::new();
        for &(offset, name) in entities {
            // lea rdx, [rsi + offset]; lea rcx, [rsp + 0x40]; call clone; test rax, rax; je panic
            code.extend([0x48, 0x8D, 0x96]);
            code.extend(offset.to_le_bytes());
            code.extend([0x48, 0x8D, 0x4C, 0x24, 0x40]);
            rel(&mut code, &[0xE8], CLONE);
            code.extend([0x48, 0x85, 0xC0, 0x0F, 0x84]);
            jumps.push((code.len(), name));
            code.extend([0; 4]);
            // xor eax, eax: enough of them for the next entity to be past this one's window.
            code.extend([0x31, 0xC0].repeat(24));
        }
        code.push(0xC3);
        for (jump, name) in jumps {
            let to = code.len() - (jump + 4);
            code[jump..jump + 4].copy_from_slice(&(to as u32).to_le_bytes());
            // lea r8, [name]; xor eax, eax, four times; ud2
            rel(&mut code, &[0x4C, 0x8D, 0x05], name);
            code.extend([0x31, 0xC0].repeat(4));
            code.extend([0x0F, 0x0B]);
        }
        let size = code.len();
        code.resize(0x1000, 0xCC);
        let mut names = vec![0; 0x200];
        names[..RICH.len()].copy_from_slice(RICH);
        names[0x100..0x105].copy_from_slice(b"Other");
        let mut pdata = Vec::new();
        for (start, end) in [(TEXT, TEXT + size), (CLONE, CLONE + 0x10)] {
            pdata.extend(((start - BASE) as u32).to_le_bytes());
            pdata.extend(((end - BASE) as u32).to_le_bytes());
            pdata.extend(0u32.to_le_bytes());
        }
        let table = Pdata::new(0x8664, BASE, PDATA, pdata.len());
        let seg = |addr, bytes, executable| Segment {
            addr,
            bytes: Cow::Owned(bytes),
            executable,
            writable: false,
        };
        let image = Image {
            path: "mock.exe".into(),
            format: Format::Pe,
            build_id: None,
            segments: vec![
                seg(TEXT, code, true),
                seg(NAME, names, false),
                seg(PDATA, pdata, false),
            ],
            eh_frame_hdr: None,
            arm_exidx: None,
            pdata: table,
            pointer_width: 8,
            function_starts: None,
            data_hits: DataHits::default(),
        };
        let ix = Index::new(&image, Isa::X86_64 { win64: true });
        drawn_editors(&ix, &ix.func(TEXT).unwrap().steps())
    }

    /// Canary 2.0.102201: the editor is the one `RichTextState` entity the render draws from its
    /// pane, whatever else it draws from there.
    #[test]
    fn a_render_s_editors_are_the_rich_text_entities_of_its_pane() {
        assert_eq!(drawn(&[(0x1B28, NAME)]), [0x1B28]);
        assert_eq!(drawn(&[(0x1C00, OTHER_NAME), (0x1B28, NAME)]), [0x1B28]);
        assert!(drawn(&[(0x1C00, OTHER_NAME)]).is_empty());
        // Two of them: the caller cannot tell the message's, and refuses.
        assert_eq!(drawn(&[(0x1B28, NAME), (0x1C00, NAME)]), [0x1B28, 0x1C00]);
    }

    /// The editors an arm64 render draws that spills its pane, reloads it and clones the entity at
    /// 0x10 and the one at 0x1a80, each before a lookup of the id at `sp + looked_up`.
    fn drawn_arm64(looked_up: [u32; 2]) -> Vec<usize> {
        let saved = [
            0xAA00_03F9, // mov x25, x0
            0xF900_57F9, // str x25, [sp, #0xa8]
            0xAA1F_03F9, // mov x25, xzr
            0xF940_57F8, // ldr x24, [sp, #0xa8]
        ];
        let take = [
            vec![0x9100_4300],              // add x0, x24, #0x10
            vec![0x5283_5009, 0x8B09_0300], // mov w9, #0x1a80; add x0, x24, x9
        ];
        drawn_arm64_from(saved, take, looked_up)
    }

    /// [`drawn_arm64`] for a render that saves its pane with `saved` and takes the addresses of
    /// its two entities with `take`.
    fn drawn_arm64_from(saved: [u32; 4], take: [Vec<u32>; 2], looked_up: [u32; 2]) -> Vec<usize> {
        const NOP: u32 = 0xD503_201F;
        const CLONE: usize = 90;
        const PANIC: usize = 92;
        const NAME_AT: usize = 100;
        let mut words = saved.to_vec();
        for (take, id) in take.into_iter().zip(looked_up) {
            words.extend(take);
            words.push(0x9101_03E8); // add x8, sp, #0x40
            words.push(0x9400_0000 | (CLONE - words.len()) as u32);
            words.push(0xB940_03E1 | (id / 4) << 10); // ldr w1, [sp, #id]
            words.push(0xB940_03E2 | (id / 4 + 1) << 10); // ldr w2, [sp, #id + 4]
            words.push(0x9400_0000 | (CLONE - words.len()) as u32);
            words.push(0xB400_0000 | ((PANIC - words.len()) as u32) << 5); // cbz x0, panic
            // The next one is past this one's window.
            words.extend([NOP; 24]);
        }
        words.push(0xD65F_03C0); // ret
        words.resize(PANIC, NOP);
        // adrp x2, page; add x2, x2, name; brk
        words.extend([
            0x9000_0002,
            0x9100_0042 | (4 * NAME_AT as u32) << 10,
            0xD420_0020,
        ]);
        words.resize(NAME_AT, NOP);
        words.extend(RICH.chunks(4).map(|part| {
            let mut word = [0; 4];
            word[..part.len()].copy_from_slice(part);
            u32::from_le_bytes(word)
        }));
        let image = crate::index::test_image::arm64_image(&words, &[0]);
        let ix = Index::new(&image, Isa::Aarch64);
        let start = image.segments[0].addr;
        drawn_editors(&ix, &steps(&ix, &ix.func(start).unwrap()))
    }

    /// macOS Stable 2.0.102170: the pane comes back from its slot long before the editor's
    /// offset, and an entity cloned from 0x10 is followed by the lookup of another one.
    #[test]
    fn an_arm64_editor_is_the_entity_whose_own_id_is_looked_up() {
        assert_eq!(drawn_arm64([0x80, 0x40]), [0x1A80]);
        assert_eq!(drawn_arm64([0x40, 0x80]), [0x10]);
        assert!(drawn_arm64([0x80, 0x80]).is_empty());
    }

    /// Canary 2.0.102344: the pane is saved in a pair and reloaded, into a register calls do not
    /// keep, after the editor's offset.
    #[test]
    fn an_arm64_editor_is_found_when_its_pane_comes_back_after_the_offset() {
        let saved = |pair| {
            [
                0xAA00_03F9, // mov x25, x0
                pair,
                0xAA1F_03F9, // mov x25, xzr
                0xD503_201F, // nop
            ]
        };
        let take = [
            vec![0xF940_57E9, 0x9100_4120], // ldr x9, [sp, #0xa8]; add x0, x9, #0x10
            // mov w19, #0x1a80; ldr x9, [sp, #0xa8]; add x0, x9, x19
            vec![0x5283_5013, 0xF940_57E9, 0x8B13_0120],
        ];
        let drawn = |pair| drawn_arm64_from(saved(pair), take.clone(), [0x80, 0x40]);
        // stp x25, x26, [sp, #0xa8]; stp x26, x25, [sp, #0xa0]
        assert_eq!(drawn(0xA90A_EBF9), [0x1A80]);
        assert_eq!(drawn(0xA90A_67FA), [0x1A80]);
        // stp x26, x27, [sp, #0xa8]: something else's pair.
        assert!(drawn(0xA90A_EFFA).is_empty());
    }

    #[test]
    fn a_field_past_a_loads_reach_is_told_from_the_window() {
        let window = Expr::Arg(1);
        let high = |of: u8| Expr::Offset(Box::new(Expr::Arg(of)), 0x5000);
        assert_eq!(window_field(&window, &window, 0x748), Some(0x748));
        assert_eq!(window_field(&high(1), &window, 0x748), Some(0x5748));
        assert_eq!(window_field(&high(0), &window, 0x748), None);
    }
}

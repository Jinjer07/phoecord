//! Every GPUI view's render closure, by the view's type.
//!
//! GPUI's cached view helper (`gpui-pre/src/view.rs`, the one function
//! asserting "a cached view is entity-backed") takes the view's render closure
//! as a `&mut dyn FnMut(&mut Window, &mut App) -> AnyElement`, its last
//! argument, built in code generic over the cached type `T`. The closure's
//! `call_mut` is where the element comes from: it updates the `Entity<V>` or
//! renders the component in place, and returns the finished `AnyElement`
//! through the return slot.
//!
//! The same generic code hands `type_name::<T>()` to the placeholder GPUI
//! draws in its other branch, in the function calling the helper or in that
//! function's callers. A closure whose `call_mut` updates the entity names
//! `V` a second time through `Entity::update`, which every such closure must
//! agree with.

use std::collections::HashMap;

use iced_x86::{Decoder, DecoderOptions, Mnemonic, OpKind};

use crate::{
    Found,
    index::{
        Func, Index, Native, Op, Reg, Step, Value,
        flow::{self, Val},
    },
};

/// What `type_name::<Entity<V>>()` opens with.
const ENTITY: &str = "gpui::app::entity_map::Entity<";

/// How far past the stack pointer at a call its stack arguments reach.
const OUTGOING: isize = 0x100;

/// How long a wrapper around `Entity::update` runs.
const WRAPPER: usize = 0x200;

/// A view's render closure.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct ViewEntry {
    /// `type_name::<V>()` for an entity, like
    /// `discord_desktop::ui::user_panel_view::PanelView`, or the cached
    /// component's own type name.
    pub name: String,
    /// Whether the closure renders an `Entity<V>` rather than a component.
    pub entity: bool,
    /// The closure's `call_mut`, `fn(out: *mut AnyElement, closure: *mut u8,
    /// window, cx) -> *mut AnyElement`, which writes the element to the return
    /// slot and returns the slot.
    pub render: usize,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Views {
    /// The cached view helper taking the render closure.
    pub cached: usize,
    /// How many calls it has. A closure pushed from memory is in neither
    /// `entries` nor `unnamed`.
    pub calls: usize,
    /// The placeholder taking `type_name::<T>()` as `(ptr, len)` past the
    /// return slot.
    pub placeholder: usize,
    /// `Entity::update`, taking `type_name::<V>()` as its third and fourth
    /// arguments.
    pub update: usize,
    /// Named render closures, sorted by name. A type cached from two places has
    /// two.
    pub entries: Vec<ViewEntry>,
    /// How many entity views' closures update the entity they are built for,
    /// which every one that updates one must.
    pub checked: usize,
    /// Render closures no single name reaches, or more than one.
    pub unnamed: Vec<usize>,
}

/// `(callee, string)` for each call in `func` passing a string `(ptr, len)`
/// in registers `ptr` and `len`.
fn named_calls<'a>(
    ix: &'a Index<'_>,
    func: &Func<'_>,
    ptr: Option<Reg>,
    len: Option<Reg>,
) -> Vec<(usize, &'a str)> {
    let (Some(ptr), Some(len)) = (ptr, len) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    flow::walk(ix.isa, &func.steps(), |_, step, regs| {
        let Op::Call(callee) = step.op else {
            return;
        };
        let (Val::Addr(ptr), Val::Imm(len)) = (regs[usize::from(ptr)], regs[usize::from(len)])
        else {
            return;
        };
        let text = usize::try_from(len)
            .ok()
            .filter(|len| (1..0x400).contains(len))
            .and_then(|len| ix.image.read(ptr, len))
            .and_then(|bytes| std::str::from_utf8(bytes).ok());
        found.extend(text.map(|text| (callee, text)));
    });
    found
}

/// A Rust type path like `a::b::Type<..>`, which picks the callee taking type
/// names. Its other strings are type names too, `<impl ..>` spaces and all.
fn type_path(text: &str) -> bool {
    let plain = text.split('<').next().unwrap_or_default();
    plain.contains("::")
        && !plain.contains(' ')
        && plain
            .rsplit("::")
            .next()
            .is_some_and(|last| last.starts_with(|c: char| c.is_ascii_uppercase()))
}

/// The callee most `calls` hand a type path.
fn commonest<'a>(calls: impl IntoIterator<Item = &'a (usize, &'a str)>) -> Option<usize> {
    let mut tally = HashMap::<usize, usize>::new();
    for &(callee, text) in calls {
        if type_path(text) {
            *tally.entry(callee).or_default() += 1;
        }
    }
    tally
        .into_iter()
        .max_by_key(|&(callee, count)| (count, callee))
        .map(|(callee, _)| callee)
}

/// The distinct strings `calls` hand `callee`.
fn passed<'a>(calls: Option<&Vec<(usize, &'a str)>>, callee: usize) -> Vec<&'a str> {
    let mut names = calls
        .into_iter()
        .flatten()
        .filter(|&&(to, _)| to == callee)
        .map(|&(_, text)| text)
        .collect::<Vec<&str>>();
    names.sort_unstable();
    names.dedup();
    names
}

/// A call to the cached view helper and the `call_mut` of the closure it
/// passes.
struct Site<'ix> {
    func: Func<'ix>,
    /// Where the closure's vtable sits past the stack pointer at the call.
    slot: isize,
    call: usize,
}

/// The `&mut dyn FnMut` vtable passed last on the stack at each call to
/// `cached`, `[drop, size, align, call_once, call_mut]`. `call_once` calls
/// `call_mut` on Windows, inlines it on Linux, and is folded into it when the
/// two compile alike.
fn sites<'ix>(ix: &'ix Index<'ix>, cached: usize) -> Vec<Site<'ix>> {
    let width = ix.image.pointer_width;
    let word = |at: usize, slot: usize| ix.image.read_usize(at + slot * width);
    let vtable = |at: usize| {
        let (Some(size), Some(align), Some(once), Some(call)) =
            (word(at, 1), word(at, 2), word(at, 3), word(at, 4))
        else {
            return None;
        };
        (size < 0x1000
            && align.is_power_of_two()
            && ix.image.is_code(once)
            && ix.image.is_code(call))
        .then_some(call)
    };
    let sp = usize::from(ix.isa.sp());
    let mut calls = ix
        .call_sites(cached)
        .into_iter()
        .filter_map(|site| ix.function(site).map(|func| (func, site)))
        .collect::<Vec<_>>();
    calls.sort_unstable_by_key(|&(func, site)| (func.start, site));
    calls
        .into_iter()
        .filter_map(|(func, site)| {
            let mut stores = HashMap::<isize, Val>::new();
            let mut found = None;
            flow::walk(ix.isa, &func.steps(), |_, step, regs| {
                if step.at == site
                    && let Val::Stack(top) = regs[sp]
                {
                    found = stores
                        .iter()
                        .filter(|&(&at, _)| (top..top + OUTGOING).contains(&at))
                        .filter_map(|(&at, &val)| match val {
                            Val::Addr(table) => vtable(table).map(|call| (at - top, call)),
                            _ => None,
                        })
                        .max_by_key(|&(slot, _)| slot);
                }
                if let Op::Store {
                    value: Value::Reg(value),
                    base,
                    offset,
                    size: 8,
                } = step.op
                    && let Val::Stack(at) = regs[usize::from(base)]
                {
                    stores.insert(at + offset, regs[usize::from(value)]);
                }
                if matches!(step.native, Native::X86(Mnemonic::Push))
                    && let Val::Stack(top) = regs[sp]
                {
                    let value = pushed(ix, step).map_or(Val::Unknown, |reg| regs[usize::from(reg)]);
                    stores.insert(top - 8, value);
                }
            });
            found.map(|(slot, call)| Site { func, slot, call })
        })
        .collect()
}

/// The register an x86 `push` stores, which [`Op`] leaves unread.
fn pushed(ix: &Index<'_>, step: &Step) -> Option<Reg> {
    let code = ix.image.read(step.at, usize::from(step.len))?;
    let insn = Decoder::new(64, code, DecoderOptions::NONE).decode();
    let reg = insn.op0_register();
    (insn.op0_kind() == OpKind::Register && reg.is_gpr64())
        .then(|| Reg::try_from(reg.number()).ok())?
}

pub fn views(ix: &Index<'_>) -> Found<Views> {
    let cached = ix
        .literal(b"a cached view is entity-backed")
        .one("cached view helper")?;
    let mut sites = sites(ix, cached.start);
    // Every call passes the closure in the same argument.
    let mut slots = HashMap::<isize, usize>::new();
    for site in &sites {
        *slots.entry(site.slot).or_default() += 1;
    }
    let (&slot, _) = slots
        .iter()
        .max_by_key(|&(&slot, &count)| (count, slot))
        .ok_or_else(|| format!("no render closure passed to {cached:?}"))?;
    sites.retain(|site| site.slot == slot);

    // The placeholder's name, from the function calling the helper or else its
    // callers, where the generic code calling it was inlined.
    let named = |func: &Func<'_>| named_calls(ix, func, ix.isa.slot_arg(0), ix.isa.slot_arg(1));
    let mut own = HashMap::<usize, Vec<(usize, &str)>>::new();
    let mut outer = HashMap::<usize, Vec<(usize, &str)>>::new();
    for site in &sites {
        own.entry(site.func.start)
            .or_insert_with(|| named(&site.func));
        outer
            .entry(site.func.start)
            .or_insert_with(|| site.func.callers().iter().flat_map(named).collect());
    }
    let placeholder = commonest(own.values().chain(outer.values()).flatten())
        .ok_or("no type name passed near the closures")?;

    // The entity update, in the closure or in a short wrapper it calls (all of
    // them on Linux).
    let mut updates = HashMap::<usize, Vec<(usize, &str)>>::new();
    let named_update = |func: &Func<'_>| named_calls(ix, func, ix.isa.arg(2), ix.isa.arg(3));
    for site in &sites {
        updates.entry(site.call).or_insert_with(|| {
            let Ok(func) = ix.func(site.call) else {
                return Vec::new();
            };
            let own = named_update(&func);
            if !own.is_empty() {
                return own;
            }
            func.calls()
                .into_iter()
                .filter_map(|callee| ix.func(callee).ok())
                .filter(|callee| callee.size() < WRAPPER)
                .flat_map(|callee| named_update(&callee))
                .collect()
        });
    }
    let update =
        commonest(updates.values().flatten()).ok_or("no type name updated in the closures")?;

    let (mut entries, mut unnamed, mut checked) = (Vec::new(), Vec::new(), 0);
    for site in &sites {
        let mut built = passed(own.get(&site.func.start), placeholder);
        if built.is_empty() {
            built = passed(outer.get(&site.func.start), placeholder);
        }
        let [built] = built[..] else {
            unnamed.push(site.call);
            continue;
        };
        let view = built
            .strip_prefix(ENTITY)
            .and_then(|inner| inner.strip_suffix('>'));
        // A component renders in place and may update entities of its own.
        if let Some(view) = view
            && let updated = passed(updates.get(&site.call), update)
            && !updated.is_empty()
        {
            if !updated.contains(&view) {
                return Err(format!(
                    "render closure {:#x} is built for {view} but updates {updated:?}",
                    site.call
                ));
            }
            checked += 1;
        }
        entries.push(ViewEntry {
            name: view.unwrap_or(built).to_owned(),
            entity: view.is_some(),
            render: site.call,
        });
    }
    // Identical closures fold into one function: hooking it would patch every
    // type it renders, so it names none of them.
    entries.sort_unstable_by(|a, b| a.render.cmp(&b.render).then(a.name.cmp(&b.name)));
    entries.dedup_by(|a, b| a.render == b.render && a.name == b.name);
    let mut folded = entries
        .windows(2)
        .filter(|pair| pair[0].render == pair[1].render)
        .map(|pair| pair[0].render)
        .collect::<Vec<usize>>();
    folded.dedup();
    entries.retain(|entry| !folded.contains(&entry.render));
    unnamed.extend(folded);
    entries.sort_unstable_by(|a, b| a.name.cmp(&b.name).then(a.render.cmp(&b.render)));
    Ok(Views {
        cached: cached.start,
        calls: ix.call_sites(cached.start).len(),
        placeholder,
        update,
        entries,
        checked,
        unnamed,
    })
}

/// The render a view's `call_mut` wrapper calls: a callee past [`RENDER_MIN`] bytes whose
/// output slot (`out`, a frame address) is the element (`element`) of the
/// very next call, a small `into_any_element` (`Div`'s, `into_any`, or another element type's).
/// Other closures of the same code make the long call too, but hand its result to no
/// `into_any_element`.
pub(super) fn wrapped_render(
    ix: &Index<'_>,
    wrapper: &Func<'_>,
    into_any: usize,
    (out, element): (Reg, Reg),
    render_min: usize,
) -> Option<usize> {
    let steps = wrapper.steps();
    // The frame address last put in `reg` before step `at`.
    let slot = |at: usize, reg: Reg| {
        steps[..at].iter().rev().find_map(|step| match step.op {
            Op::Offset {
                reg: r,
                base,
                offset,
            } if r == reg => Some(Some((base, offset))),
            _ if step.writes & (1 << reg) != 0 => Some(None),
            _ => None,
        })?
    };
    let calls = steps
        .iter()
        .enumerate()
        .filter_map(|(at, step)| match step.op {
            Op::Call(callee) => Some((at, callee)),
            _ => None,
        })
        .collect::<Vec<_>>();
    calls.windows(2).find_map(|pair| {
        let ((at, render), (next_at, next)) = (pair[0], pair[1]);
        (callee_size(ix, render) > render_min
            && render != into_any
            && (next == into_any || callee_size(ix, next) <= INTO_ANY_MAX)
            && slot(at, out).is_some()
            && slot(at, out) == slot(next_at, element))
        .then_some(render)
    })
}

/// [`wrapped_render`] of a view whose render gives a UI node back (Canary 2.0.102272): the node, a
/// pointer in the return register, goes on as the next call's second argument, past its slot. On
/// arm64, whose slot has a register of its own, it is there already.
/// The render and that next call, the node's `into_any_element`.
fn wrapped_node_render(ix: &Index<'_>, wrapper: &Func<'_>) -> Option<(usize, usize)> {
    let node = ix.isa.slot_arg(0)?;
    let steps = wrapper.steps();
    let calls = steps
        .iter()
        .enumerate()
        .filter_map(|(at, step)| match step.op {
            Op::Call(callee) => Some((at, callee)),
            _ => None,
        })
        .collect::<Vec<_>>();
    calls.windows(2).find_map(|pair| {
        let ((at, render), (next_at, next)) = (pair[0], pair[1]);
        let last = steps[at + 1..next_at]
            .iter()
            .rfind(|step| step.writes & (1 << node) != 0);
        let handed_on = last.map_or(
            node == ix.isa.ret(),
            |last| matches!(last.op, Op::Move { dst, src } if dst == node && src == ix.isa.ret()),
        );
        (callee_size(ix, render) > RENDER_MIN && callee_size(ix, next) <= INTO_ANY_MAX && handed_on)
            // Past the lone jump macOS reaches a far function by.
            .then(|| (render, wrapper.through_outlined(next).unwrap_or(next)))
    })
}

/// The render of the view `type_name` where it gives a UI node back, and the function that makes
/// an element of that node: [`view_render`] for the other shape.
pub fn view_node_render(ix: &Index<'_>, type_name: &str) -> Found<(usize, usize)> {
    let of = |name: &[u8]| {
        closures(ix, name)
            .iter()
            .filter_map(|wrapper| wrapped_node_render(ix, wrapper))
            .collect::<Vec<_>>()
    };
    let mut found = of(type_name.as_bytes());
    if found.is_empty() {
        let moved = moved_names(ix, type_name.as_bytes());
        found = moved.iter().flat_map(|name| of(name)).collect();
    }
    found.sort_unstable();
    found.dedup();
    crate::only(found, &format!("{type_name} render of a node"))
}

/// A traced render is no longer than this: it only passes the body on.
const TRACED_MAX: usize = 0x40;

/// The render of the view `type_name` where it runs the view's body inside a tracing span named
/// after the view (Canary 2.0.102293 and 2.0.102295; on macOS a five-instruction stub that loads the
/// body and jumps on), for builds where [`view_render`]
/// finds none. The closure's `call_mut` calls a short function, `fn(out, view, window, cx) ->
/// out`, which hands its arguments and the body to code generic over the view (the one function
/// it calls, which loads the view's name for the span), and which returns an `AnyElement` through
/// `out`; the closure moves that on with `AnyElement`'s own `into_any_element`, a short copy. A
/// hook on this function finds the element itself in `out`, not the view's own element.
pub fn view_traced_render(ix: &Index<'_>, type_name: &[u8]) -> Found<usize> {
    let what = String::from_utf8_lossy(type_name).into_owned();
    let mut names = std::iter::once(type_name)
        .chain(
            RENAMED
                .iter()
                .filter(|(old, _)| old.as_bytes() == type_name)
                .map(|(_, new)| new.as_bytes()),
        )
        .map(<[u8]>::to_vec)
        .collect::<Vec<_>>();
    names.extend(moved_names(ix, type_name));
    names.sort_unstable();
    names.dedup();
    let mut found = names
        .iter()
        .flat_map(|name| {
            closures(ix, name)
                .iter()
                .filter_map(|wrapper| traced_call(ix, wrapper, name))
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    found.sort_unstable();
    found.dedup();
    crate::one(&format!("{what} traced render"), &found)
}

/// The traced render `wrapper` calls, made for the view `name`: a short callee writing to a slot
/// in the wrapper's frame, which the next call, a short `into_any_element`, takes where there is
/// one (Linux copies the element on inline).
fn traced_call(ix: &Index<'_>, wrapper: &Func<'_>, name: &[u8]) -> Option<usize> {
    let (out, element) = ix.isa.slot().zip(ix.isa.slot_arg(0))?;
    let steps = wrapper.steps();
    let slot = |at: usize, reg: Reg| {
        steps[..at].iter().rev().find_map(|step| match step.op {
            Op::Offset {
                reg: r,
                base,
                offset,
            } if r == reg => Some(Some((base, offset))),
            _ if step.writes & (1 << reg) != 0 => Some(None),
            _ => None,
        })?
    };
    let calls = steps
        .iter()
        .enumerate()
        .filter_map(|(at, step)| match step.op {
            Op::Call(callee) => Some((at, callee)),
            _ => None,
        })
        .collect::<Vec<_>>();
    calls.iter().enumerate().find_map(|(index, &(at, render))| {
        let handed_on = calls.get(index + 1).is_none_or(|&(next_at, next)| {
            slot(at, out) == slot(next_at, element) && callee_size(ix, next) <= INTO_ANY_MAX
                || ix.isa != crate::index::Isa::X86_64 { win64: true }
        });
        (slot(at, out).is_some() && handed_on && traces(ix, render, name)).then_some(render)
    })
}

/// Whether `render` is a traced render of the view `name`: a short function making one call, to
/// code that loads the view's name. Linux jumps there at its end, through the GOT.
fn traces(ix: &Index<'_>, render: usize, name: &[u8]) -> bool {
    let Ok(func) = ix.func(render) else {
        return false;
    };
    let size = callee_size(ix, render);
    if size == 0 || size > TRACED_MAX {
        return false;
    }
    let mut calls = func.steps().into_iter().filter_map(|step| match step.op {
        Op::Call(callee) => Some(callee),
        Op::Jump(target) if !(func.start..func.end).contains(&target) => Some(target),
        _ => None,
    });
    let (Some(generic), None) = (calls.next(), calls.next()) else {
        return false;
    };
    ix.text(name).into_iter().any(|hit| {
        ix.loaders(hit..hit + 1)
            .iter()
            .any(|func| func.start == generic)
    })
}

/// How long the function at `callee` is, 0 where there is none or where it only jumps on: such a
/// thunk has no unwind entry, so the size the index gives it reaches over the leaves after it
/// (Canary 2.0.101828 and 2.0.101917's second `into_any_element`, 5 bytes read as 0xc0).
fn callee_size(ix: &Index<'_>, callee: usize) -> usize {
    ix.func(callee).map_or(0, |func| {
        if jumps_on(&func.steps()) {
            0
        } else {
            func.size()
        }
    })
}

/// Whether a function of these `steps` does nothing but jump to another.
fn jumps_on(steps: &[Step]) -> bool {
    matches!(steps.first(), Some(step) if matches!(step.op, Op::Jump(_)))
}

/// A render is longer than this; the clone and type-id calls before it are shorter.
const RENDER_MIN: usize = 0x80;
/// A render that only dispatches (the composer's, whose body the compiler split off) is longer
/// than this; tried only when no render passes [`RENDER_MIN`].
const DISPATCH_MIN: usize = 0x30;
/// The same on arm64, where the composer's render is a field test and two tail calls of 0x2c bytes
/// (macOS Stable 2.0.102170 and Canary 2.0.102275).
const ARM64_DISPATCH_MIN: usize = 0x28;
/// Whether `file` is GPUI's own `app.rs`, in whatever directory the client keeps its copy: Canary
/// 2.0.101722 moved it from `gpui-pre` to `vendor/gpui`, and every view's render was lost with it.
fn gpui_app(file: &str) -> bool {
    let mut path = file.rsplit(['/', '\\']);
    path.next() == Some("app.rs")
        && path.next() == Some("src")
        && path.next().is_some_and(|dir| dir.starts_with("gpui"))
}
/// An element's `into_any_element` is a jump or a short copy.
const INTO_ANY_MAX: usize = 0x40;

/// A view's `Render::render`, from the view's type name (2.4.30), in place of a per-build AOB.
///
/// `cx.new(|cx| V::new(..))` and the `AnyView` it becomes keep the view's render behind a
/// closure: the generic code that names `V` (for a panic or a debug name) loads the closure's
/// vtable, `[drop (often none), size, align, call_once, call_mut]`, and `call_mut` is a wrapper
/// that borrows the entity and calls `V::render` right before `Div::into_any_element`
/// (`into_any`, the GPUI builders' `div_into_any`). The render is that call, the same from every
/// loader of the name.
pub fn view_render(ix: &Index<'_>, type_name: &[u8], into_any: usize) -> Found<usize> {
    view_render_of(ix, type_name, into_any, false)
}

/// [`view_render`], or on arm64 the code generic over the view that its closure calls in place of
/// it ([`takes_more_than_a_render`]): enough to read the view's fields through, not to hook (the
/// views of [`ARM64_GENERIC`] aside).
pub fn view_render_or_generic(ix: &Index<'_>, type_name: &[u8], into_any: usize) -> Found<usize> {
    view_render_of(ix, type_name, into_any, true)
}

fn view_render_of(
    ix: &Index<'_>,
    type_name: &[u8],
    into_any: usize,
    generic: bool,
) -> Found<usize> {
    let what = String::from_utf8_lossy(type_name).into_owned();
    if ix.isa == crate::index::Isa::Aarch64 && !ARM64_READ.contains(&what.as_str()) {
        return Err(format!("{what} render: not read on arm64 yet"));
    }
    let mut found = view_render_candidates(ix, type_name, into_any);
    if ix.isa == crate::index::Isa::Aarch64 && !generic && !found.is_empty() {
        let own = ARM64_GENERIC.contains(&what.as_str());
        found.retain(|&render| {
            !takes_more_than_a_render(ix, render) || own && made_for(ix, render, type_name)
        });
        if found.is_empty() {
            return Err(format!(
                "{what} render: the view's closure calls code generic over the view, which takes \
                 the render's body as an argument, not its render"
            ));
        }
    }
    if found.len() > 1
        && let Some((_, text)) = DRAWN.iter().find(|(name, _)| name.as_bytes() == type_name)
    {
        let loaders = ix
            .text(text)
            .into_iter()
            .flat_map(|hit| {
                ix.loaders(hit..hit + 1)
                    .iter()
                    .map(|func| func.start)
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        found.retain(|render| loaders.contains(render));
    }
    // macOS Canary 2.0.102359: the code naming `QuestBar` also makes the closure of the
    // `QuestBarBountyView` inside it.
    if found.len() > 1 {
        let others = crate_mates(&what)
            .map(|name| view_render_candidates(ix, name.as_bytes(), into_any))
            .collect::<Vec<_>>();
        found = without_others(found, &others);
    }
    if found.is_empty() && gone(ix, type_name) {
        return Err(format!("{what} {GONE}"));
    }
    crate::one(&format!("{what} render"), &found)
}

/// The other views of [`VIEW_TYPES`] in the crate of `type_name`.
fn crate_mates(type_name: &str) -> impl Iterator<Item = &'static str> {
    let home = type_name.split("::").next().unwrap_or_default();
    VIEW_TYPES
        .iter()
        .map(|&(_, name)| name)
        .filter(move |&name| name != type_name && name.split("::").next() == Some(home))
}

/// `found` without the renders that are another view's: the one candidate in an entry of `others`.
/// All of `found` where nothing would be left.
fn without_others(found: Vec<usize>, others: &[Vec<usize>]) -> Vec<usize> {
    let own = found
        .iter()
        .copied()
        .filter(|&render| !others.iter().any(|other| other[..] == [render]))
        .collect::<Vec<_>>();
    if own.is_empty() { found } else { own }
}

/// What a view's miss says where the build has no type of that name, in no crate.
/// The DM list's row view.
pub const DM_ROW_VIEW: &str =
    "discord_desktop_private_channels::ui::sidebar::dm_row_view::DmRowView";

pub const GONE: &str = "is not in this build";

/// Whether the build names the view `type_name` nowhere: neither the name, nor a later one
/// ([`RENAMED`]), nor its module and type in another crate. Canary 2.0.102293 has no
/// `ChannelListView`.
fn gone(ix: &Index<'_>, type_name: &[u8]) -> bool {
    ix.text(type_name).is_empty()
        && RENAMED
            .iter()
            .filter(|(old, _)| old.as_bytes() == type_name)
            .all(|(_, new)| ix.text(new.as_bytes()).is_empty())
        && moved_names(ix, type_name).is_empty()
}

/// Every `(wrapper, render)` pair [`view_render`] considers, for diagnostics.
#[must_use]
pub fn view_render_candidates(ix: &Index<'_>, type_name: &[u8], into_any: usize) -> Vec<usize> {
    let names = std::iter::once(type_name)
        .chain(
            RENAMED
                .iter()
                .filter(|(old, _)| old.as_bytes() == type_name)
                .map(|(_, new)| new.as_bytes()),
        )
        .collect::<Vec<_>>();
    let drawn_by = |names: &[&[u8]]| {
        let tiers: &[usize] = if ix.isa == crate::index::Isa::Aarch64 {
            &[RENDER_MIN, DISPATCH_MIN, ARM64_DISPATCH_MIN]
        } else {
            &[RENDER_MIN, DISPATCH_MIN]
        };
        for &render_min in tiers {
            let mut found = names
                .iter()
                .flat_map(|name| render_candidates(ix, name, into_any, render_min))
                .collect::<Vec<_>>();
            found.sort_unstable();
            found.dedup();
            if !found.is_empty() {
                return found;
            }
        }
        Vec::new()
    };
    let found = drawn_by(&names);
    if !found.is_empty() {
        return found;
    }
    // Discord moves its views to new crates every few builds, module and type kept.
    let moved = moved_names(ix, type_name);
    drawn_by(&moved.iter().map(Vec::as_slice).collect::<Vec<_>>())
}

/// The client's types whose path ends in the module and the type of `type_name`, whatever crate
/// they are in now: `discord_desktop_guild_rail_view::rail::tile_view::RailTileView` for
/// `discord_desktop_guild_rail::rail::tile_view::RailTileView`.
pub(super) fn moved_names(ix: &Index<'_>, type_name: &[u8]) -> Vec<Vec<u8>> {
    /// What the names of the client's own crates start with.
    const CLIENT: &[u8] = b"discord_desktop";
    const LONGEST: usize = 0x80;
    let Some(tail) = std::str::from_utf8(type_name)
        .ok()
        .and_then(|name| name.rmatch_indices("::").nth(1))
        .map(|(at, _)| &type_name[at..])
    else {
        return Vec::new();
    };
    let mut names = ix
        .text(tail)
        .into_iter()
        .filter_map(|hit| {
            let mut from = hit;
            let path = |byte: u8| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"_:".contains(&byte)
            };
            while hit - from < LONGEST && ix.image.read(from - 1, 1).is_some_and(|b| path(b[0])) {
                from -= 1;
            }
            // The pool runs strings together, so another one's end may stand before the crate.
            let before = ix.image.read(from, hit - from)?;
            let crate_at = before
                .windows(CLIENT.len())
                .rposition(|window| window == CLIENT)?;
            Some([&before[crate_at..], tail].concat())
        })
        .collect::<Vec<_>>();
    names.sort_unstable();
    names.dedup();
    names
}

/// Whether the function at `render` takes more arguments than a render's `(self, window, cx)`: it
/// keeps its fourth or fifth argument register before writing it. The code generic over a view
/// that some closures call in place of its render (on macOS Canary 2.0.102275 for
/// `GuildHeaderView`, `ChannelRowView<..>` and `TypingIndicator`: a tracing span named after the
/// view) takes the render's body and another function there; no render read on arm64 does.
fn takes_more_than_a_render(ix: &Index<'_>, render: usize) -> bool {
    /// How far into the function its arguments are kept.
    const HEAD: usize = 24;
    let extra = [3, 4].map(|n| ix.isa.arg(n));
    let Ok(func) = ix.func(render) else {
        return false;
    };
    let mut written = 0u32;
    for step in func.steps().iter().take(HEAD) {
        let kept = match step.op {
            Op::Move { src, .. } => Some(src),
            Op::Store {
                value: Value::Reg(reg),
                ..
            } => Some(reg),
            _ => None,
        };
        if kept.is_some_and(|reg| extra.contains(&Some(reg)) && written & 1 << reg == 0) {
            return true;
        }
        written |= step.writes;
    }
    false
}

/// The views whose render the search gives on arm64 is the code generic over the view, read to be
/// good to hook too: it takes the output in `x8` and the view, the window and the context first, as
/// a render does, and its two functions after them, which the loader's view wrap hands on
/// (`FullProfileView` on macOS Stable 2.0.102170 and Canary 2.0.102246 and 2.0.102275, the others
/// on that last Canary).
const ARM64_GENERIC: &[&str] = &[
    "discord_desktop_profile_view::full_profile::FullProfileView",
    "discord_desktop::ui::sidebar::banner::GuildHeaderView",
    "discord_desktop_channel_list::channel_row_view::ChannelRowView",
    "discord_desktop_chat::chat::typing::TypingIndicator",
];

/// Whether the generic code at `render` is the copy made for the view `type_name` alone: it loads
/// the view's name (for its tracing spans), and one closure calls it, or copies of one, which hand
/// it the same render's body (`TypingIndicator`'s two on macOS Canary 2.0.102275). A copy shared by
/// several views would run a hook of one of them for all.
fn made_for(ix: &Index<'_>, render: usize, type_name: &[u8]) -> bool {
    let named = |name: &[u8]| {
        ix.text(name).into_iter().any(|hit| {
            ix.loaders(hit..hit + 1)
                .iter()
                .any(|func| func.start == render)
        })
    };
    takes_one_body(ix, &ix.call_sites(render))
        && (named(type_name) || moved_names(ix, type_name).iter().any(|name| named(name)))
}

/// Whether the calls at `sites` are one, or all pass the same function as the fourth argument: the
/// render's body the generic code runs.
fn takes_one_body(ix: &Index<'_>, sites: &[usize]) -> bool {
    let body = |site: usize| {
        let fourth = ix.isa.arg(3)?;
        let steps = ix.function(site)?.steps();
        let before = steps.iter().take_while(|step| step.at < site);
        let set = before
            .filter(|step| step.writes & 1 << fourth != 0)
            .last()?;
        match set.op {
            Op::Addr { target, .. } => Some(target),
            _ => None,
        }
    };
    match sites {
        [] => false,
        [_] => true,
        [first, rest @ ..] => {
            body(*first).is_some_and(|known| rest.iter().all(|&site| body(site) == Some(known)))
        }
    }
}

/// The views whose find on arm64 was read in the client's code (macOS Stable 2.0.102170 and
/// Canary 2.0.102275): each render the search gives is called by the view's own `call_mut`
/// wrapper, and it or the body it calls panics at locations in the view's own source file
/// (`RowView`, `ProfileView`, `TypingIndicator` and on that Canary `QuestBarBountyView` render
/// through a short function calling the body; `ComposerView` tests a field and tail calls one of
/// two). `DiscordApp` stays out: there the search gives a helper of 0xa0 bytes the wrapper calls
/// first, and the root view is found by what it draws ([`super::app`]). Where a closure calls
/// code generic over the view in place of its render (on that Canary `GuildHeaderView`,
/// `ChannelRowView` and `TypingIndicator`), [`takes_more_than_a_render`] turns it away unless the
/// view is one of [`ARM64_GENERIC`]. A name goes in here once its function was read.
const ARM64_READ: &[&str] = &[
    "discord_desktop::ui::user_panel_view::PanelView",
    "discord_desktop::ui::sidebar::banner::GuildHeaderView",
    "discord_desktop::workspace::ChromeView",
    "discord_desktop_channel_list::channel_row_view::ChannelRowView",
    "discord_desktop_channel_list::channels::ChannelListView",
    "discord_desktop_chat::chat::pane_parts::ComposerView",
    "discord_desktop_chat::chat::row_view::RowView",
    "discord_desktop_chat::chat::typing::TypingIndicator",
    "discord_desktop_chat::voice_messages::player::VoiceMessageView",
    "discord_desktop_guild_rail::rail::tile_view::RailActionView",
    "discord_desktop_guild_rail::rail::tile_view::RailDmView",
    "discord_desktop_guild_rail::rail::tile_view::RailFolderView",
    "discord_desktop_guild_rail::rail::tile_view::RailTileView",
    "discord_desktop_guild_rail::rail::view::RailView",
    "discord_desktop_media_viewer::video::VideoView",
    "discord_desktop_media_viewer::view::Viewer",
    "discord_desktop_private_channels::ui::sidebar::dm_row_view::DmRowView",
    "discord_desktop_profile::nav::profile::ProfileView",
    "discord_desktop_profile_view::full_profile::FullProfileView",
    "discord_desktop_quests::nav::quest_bar::QuestBar",
    "discord_desktop_quests::nav::quest_bar_bounty::QuestBarBountyView",
    "discord_desktop_workspace::nav::layer_host::LayerHost",
];

/// Views whose closures call another function the same way as their render, with a text only the
/// render loads: `(the name in [`VIEW_TYPES`], the text)`. From Canary 2.0.101584 a helper building
/// part of the video's element is called like that too.
const DRAWN: &[(&str, &[u8])] = &[(
    "discord_desktop_media_viewer::video::VideoView",
    b"video-view-drawn",
)];

/// Views whose type a later build moved: `(the name in [`VIEW_TYPES`], the later name)`.
const RENAMED: &[(&str, &str)] = &[
    // 2.0.x.
    (
        "discord_desktop::ui::user_panel_view::PanelView",
        "discord_desktop::ui::user_panel::PanelView",
    ),
    // Canary 2.0.101722 split the workspace and the channel list's views into their own crates.
    (
        "discord_desktop::ui::user_panel_view::PanelView",
        "discord_desktop_workspace::frame_regions::user_panel::PanelView",
    ),
    (
        "discord_desktop::workspace::ChromeView",
        "discord_desktop_workspace::frame_regions::ChromeView",
    ),
    (
        "discord_desktop::ui::sidebar::banner::GuildHeaderView",
        "discord_desktop_workspace::ui::sidebar::banner::GuildHeaderView",
    ),
    (
        "discord_desktop_channel_list::channel_row_view::ChannelRowView",
        "discord_desktop_channel_list_view::channel_row_view::ChannelRowView",
    ),
    // Canary 2.0.101917.
    (
        "discord_desktop_media_viewer::video::VideoView",
        "discord_desktop_media_viewer_view::video::VideoView",
    ), // Stable 2.0.101989 moved the rail's tile views into their own crate.
    (
        "discord_desktop_guild_rail::rail::tile_view::RailActionView",
        "discord_desktop_guild_rail_view::rail::tile_view::RailActionView",
    ),
    (
        "discord_desktop_guild_rail::rail::tile_view::RailDmView",
        "discord_desktop_guild_rail_view::rail::tile_view::RailDmView",
    ),
    (
        "discord_desktop_guild_rail::rail::tile_view::RailFolderView",
        "discord_desktop_guild_rail_view::rail::tile_view::RailFolderView",
    ),
    (
        "discord_desktop_guild_rail::rail::tile_view::RailTileView",
        "discord_desktop_guild_rail_view::rail::tile_view::RailTileView",
    ),
    // Canary 2.0.102028 moved the server header into the channel list's view crate.
    (
        "discord_desktop::ui::sidebar::banner::GuildHeaderView",
        "discord_desktop_channel_list_view::ui::sidebar::banner::GuildHeaderView",
    ),
    // Canary 2.0.102299 moved the typing line into the composer's view crate, in a module of its
    // own name.
    (
        "discord_desktop_chat::chat::typing::TypingIndicator",
        "discord_desktop_chat_composer_view::typing_indicator::TypingIndicator",
    ),
];

fn render_candidates(
    ix: &Index<'_>,
    type_name: &[u8],
    into_any: usize,
    render_min: usize,
) -> Vec<usize> {
    let mut found = Vec::<(usize, bool)>::new();
    for wrapper in closures(ix, type_name) {
        // The return slot and the element: the first two arguments on x86-64, `x8` and `x0` on
        // arm64.
        if let Some(render) = ix
            .isa
            .slot()
            .zip(ix.isa.slot_arg(0))
            .and_then(|regs| wrapped_render(ix, &wrapper, into_any, regs, render_min))
        {
            found.push((render, plain(ix, &wrapper, render_min)));
        }
    }
    found.sort_unstable();
    found.dedup_by_key(|(render, _)| *render);
    // A closure that does more than render the view (the message list's, which calls the row's
    // render-sized helpers several times) gives way to the plain ones, which call one.
    if found.len() > 1 && found.iter().any(|&(_, plain)| plain) {
        found.retain(|&(_, plain)| plain);
    }
    found.into_iter().map(|(render, _)| render).collect()
}

/// The `call_mut` of every closure built by code that names `type_name` and borrowing an entity as
/// `Entity::update` does.
fn closures<'a>(ix: &'a Index<'a>, type_name: &[u8]) -> Vec<Func<'a>> {
    let image = ix.image;
    let mut found = Vec::new();
    for hit in ix.text(type_name) {
        // Only the name itself, not a longer one it starts (`…::DmRowView` in `…::DmRowViewModel`).
        // 2.0.x pools names without a NUL, so a name followed by another is taken where its
        // loader passes the name's own length.
        let longer = image
            .read(hit + type_name.len(), 1)
            .is_some_and(|next| next[0].is_ascii_alphanumeric() || next[0] == b'_');
        for (site, _) in ix.loads_of(hit..hit + 1) {
            let Some(func) = ix.function(site) else {
                continue;
            };
            if longer && !passes_len(&func, site, type_name.len()) {
                continue;
            }
            for vtable in func.loads() {
                let read = |at: usize| image.read_usize(vtable.checked_add(at)?);
                let (Some(size), Some(align), Some(wrapper)) = (read(8), read(16), read(32)) else {
                    continue;
                };
                if !(1..0x1000).contains(&size)
                    || !align.is_power_of_two()
                    || align > 16
                    || !image.is_function(wrapper)
                {
                    continue;
                }
                let Ok(wrapper) = ix.func(wrapper) else {
                    continue;
                };
                // `Entity::update` borrows the entity; its two panics are GPUI `app.rs`
                // locations the wrapper loads. Other closures the same code builds load none.
                let borrows = wrapper
                    .loads()
                    .into_iter()
                    .filter_map(|at| ix.location_at(at))
                    .filter(|loc| gpui_app(ix.str_of(loc.file)))
                    .count();
                if wrapper.size() > WRAPPER || borrows < 2 {
                    continue;
                }
                found.push(wrapper);
            }
        }
    }
    found
}

/// Whether `func` sets `len` as an immediate within a few steps of the load at `site`.
fn passes_len(func: &Func<'_>, site: usize, len: usize) -> bool {
    const NEAR: usize = 6;
    let steps = func.steps();
    let Some(at) = steps.iter().position(|step| step.at == site) else {
        return false;
    };
    let len = len as u64;
    steps[at.saturating_sub(NEAR)..steps.len().min(at + NEAR)]
        .iter()
        .any(|step| match step.op {
            Op::Imm { value, .. } => value == len,
            Op::Store {
                value: Value::Imm(value),
                ..
            } => value == len,
            _ => false,
        })
}

/// Whether `wrapper` calls one render-sized function and nothing else that size.
fn plain(ix: &Index<'_>, wrapper: &Func<'_>, render_min: usize) -> bool {
    let mut big = wrapper
        .calls()
        .into_iter()
        .filter(|&callee| callee_size(ix, callee) > render_min)
        .collect::<Vec<_>>();
    big.sort_unstable();
    big.dedup();
    big.len() == 1
}

/// The loader's view render names (`signatures/phoenix.toml`) and the type of the view each
/// renders, for [`view_render`] (2.4.30). A name missing here stays an AOB-only target.
pub const VIEW_TYPES: &[(&str, &str)] = &[
    (
        "account_panel_render",
        "discord_desktop::ui::user_panel_view::PanelView",
    ),
    ("app_render", "discord_desktop::app::DiscordApp"),
    (
        "channel_list_render",
        "discord_desktop_channel_list::channels::ChannelListView",
    ),
    (
        "channel_row_render",
        "discord_desktop_channel_list::channel_row_view::ChannelRowView",
    ),
    (
        "composer_render",
        "discord_desktop_chat::chat::pane_parts::ComposerView",
    ),
    (
        "dm_row_render",
        "discord_desktop_private_channels::ui::sidebar::dm_row_view::DmRowView",
    ),
    (
        "full_profile_render",
        "discord_desktop_profile_view::full_profile::FullProfileView",
    ),
    (
        "guild_header_render",
        "discord_desktop::ui::sidebar::banner::GuildHeaderView",
    ),
    (
        "layer_host_render",
        "discord_desktop_workspace::nav::layer_host::LayerHost",
    ),
    (
        "media_viewer_render",
        "discord_desktop_media_viewer::view::Viewer",
    ),
    (
        "member_row_render",
        "discord_desktop_channel_members::member_row_view::MemberRowView",
    ),
    (
        "message_row_render",
        "discord_desktop_chat::chat::row_view::RowView",
    ),
    (
        "profile_render",
        "discord_desktop_profile::nav::profile::ProfileView",
    ),
    (
        "quest_bar_bounty_render",
        "discord_desktop_quests::nav::quest_bar_bounty::QuestBarBountyView",
    ),
    (
        "quest_bar_render",
        "discord_desktop_quests::nav::quest_bar::QuestBar",
    ),
    (
        "rail_action_render",
        "discord_desktop_guild_rail::rail::tile_view::RailActionView",
    ),
    (
        "rail_dm_render",
        "discord_desktop_guild_rail::rail::tile_view::RailDmView",
    ),
    (
        "rail_folder_render",
        "discord_desktop_guild_rail::rail::tile_view::RailFolderView",
    ),
    (
        "rail_tile_render",
        "discord_desktop_guild_rail::rail::tile_view::RailTileView",
    ),
    (
        "rail_view_render",
        "discord_desktop_guild_rail::rail::view::RailView",
    ),
    (
        "typing_render",
        "discord_desktop_chat::chat::typing::TypingIndicator",
    ),
    (
        "video_player_render",
        "discord_desktop_features_ui::features_ui::discord_video_player::DiscordVideoPlayer",
    ),
    (
        "video_view_render",
        "discord_desktop_media_viewer::video::VideoView",
    ),
    (
        "voice_message_render",
        "discord_desktop_chat::voice_messages::player::VoiceMessageView",
    ),
    (
        "window_chrome_render",
        "discord_desktop::workspace::ChromeView",
    ),
];

#[cfg(test)]
mod tests {
    use std::borrow::Cow;

    use super::*;
    use crate::{
        image::{Format, FunctionStarts, Segment},
        index::{
            Isa, op,
            test_image::{BASE, image},
        },
    };

    /// macOS Canary 2.0.102359's quest bar: the second render is the bounty card's inside it.
    #[test]
    fn a_render_another_view_of_the_crate_has_alone_is_left_out() {
        let (bar, bounty) = (0x104c_e0454, 0x104c_d4598);
        assert_eq!(without_others(vec![bounty, bar], &[vec![bounty]]), [bar]);
        // Not where the other view is not told itself, nor where nothing would be left.
        let both = vec![bounty, bar];
        assert_eq!(
            without_others(both.clone(), std::slice::from_ref(&both)),
            both
        );
        assert_eq!(
            without_others(both.clone(), &[vec![bounty], vec![bar]]),
            both
        );
        let mates =
            crate_mates("discord_desktop_quests::nav::quest_bar::QuestBar").collect::<Vec<_>>();
        assert_eq!(
            mates,
            ["discord_desktop_quests::nav::quest_bar_bounty::QuestBarBountyView"]
        );
    }

    #[test]
    fn only_a_function_starting_with_its_jump_is_a_thunk() {
        let jumps = |code: &[u8]| {
            let img = image(Format::Pe, code.to_vec());
            let isa = Isa::X86_64 { win64: true };
            jumps_on(&op::decode(&img, isa, BASE, BASE + code.len()))
        };
        // Canary 2.0.101917's second `into_any_element`: `jmp`, padding, then the next leaf.
        let mut thunk = vec![0xE9, 0x0B, 0, 0, 0];
        thunk.resize(0x10, 0xCC);
        thunk.extend([0x48, 0x8B, 0x49, 0x08, 0xC3]); // mov rcx, [rcx+8]; ret
        assert!(jumps(&thunk));
        // `Div::into_any_element` itself: work first, then a tail jump.
        assert!(!jumps(&[0x48, 0x8B, 0x49, 0x08, 0xE9, 0, 0, 0, 0]));
        assert!(!jumps(&[0xC3]));
        assert!(!jumps(&[]));
    }

    #[test]
    fn gpui_is_known_wherever_its_copy_is_kept() {
        assert!(gpui_app("external/gpui-pre/src/app.rs"));
        assert!(gpui_app("third_party\\vendor\\gpui\\src\\app.rs"));
        assert!(gpui_app("vendor/gpui-1.2/src/app.rs"));
        assert!(!gpui_app("crates/mana_gpui/src/app.rs"));
        assert!(!gpui_app("vendor/gpui/src/window.rs"));
        assert!(!gpui_app("desktop/src/app.rs"));
    }

    #[test]
    fn a_view_moved_to_another_crate_keeps_its_module_and_type() {
        let tail = "::tile_view::RailTileView";
        let moved = format!("discord_desktop_guild_rail_view::rail{tail}");
        // The string before runs into the crate's name, and one of another library is not it.
        let pool = format!("\0entity released{moved}Tile\0taffy::rail{tail}\0{moved}");
        let img = image(Format::Pe, pool.into_bytes());
        let ix = Index::new(&img, Isa::X86_64 { win64: true });
        let old = format!("discord_desktop_guild_rail::rail{tail}");
        assert_eq!(moved_names(&ix, old.as_bytes()), [moved.into_bytes()]);
        let other = b"discord_desktop_guild_rail::rail::view::RailView";
        assert!(moved_names(&ix, other).is_empty());
    }

    #[test]
    fn arm64_answers_only_for_the_views_read_there() {
        for read in ARM64_READ {
            assert!(VIEW_TYPES.iter().any(|(_, view)| view == read), "{read}");
        }
        crate::index::test_image::arm64(&[0xD65F_03C0], |ix| {
            let asked = |name: &str| view_render(ix, name.as_bytes(), BASE).unwrap_err();
            assert!(asked("discord_desktop::app::DiscordApp").ends_with("not read on arm64 yet"));
            let dm_row = "discord_desktop_private_channels::ui::sidebar::dm_row_view::DmRowView";
            // The image names no view at all.
            assert!(asked(dm_row).ends_with(GONE));
        });
    }

    #[test]
    fn code_keeping_a_fourth_or_fifth_argument_is_no_render() {
        let more = |words: &[u32]| {
            crate::index::test_image::arm64(words, |ix| takes_more_than_a_render(ix, BASE))
        };
        // macOS Canary 2.0.102275's code generic over a view: `mov x26, x3`, `str x4, [sp, #0x28]`.
        assert!(more(&[0xAA03_03FA, 0xD65F_03C0]));
        assert!(more(&[0xF900_17E4, 0xD65F_03C0]));
        // The composer's render sets `x3` for the call it ends in, and keeps nothing there.
        assert!(!more(&[0xAA01_03E3, 0xAA03_03FA, 0xD65F_03C0]));
    }

    #[test]
    fn generic_code_is_a_views_own_by_its_name_and_the_one_body_it_runs() {
        const RENDER: usize = 0x20;
        const NAME: usize = 0x800;
        let view = ARM64_GENERIC[0].as_bytes();
        // `x3` set to a function, `bl render` and `ret`, twice.
        let calls = |second_set: u32, second_call: u32| {
            [
                0x9000_0003, // adrp x3, the page
                0x9100_0063, // add x3, x3, #0
                0x9400_0006,
                0xD65F_03C0,
                0x9000_0003,
                second_set,
                second_call,
                0xD65F_03C0,
            ]
        };
        let own = |calls: [u32; RENDER / 4], asked: &[u8]| {
            let mut words = calls.to_vec();
            words.extend([
                0x9000_0000, // adrp x0, the page
                0x9120_0000, // add x0, x0, the name in it
                0xD65F_03C0,
            ]);
            let bytes = words.iter().flat_map(|word| word.to_le_bytes()).collect();
            let mut img = image(Format::MachO, bytes);
            img.function_starts = Some(FunctionStarts::new(BASE + 0x400, 3, BASE - 1));
            img.segments.push(Segment {
                addr: BASE + 0x400,
                bytes: Cow::Owned(vec![1, 0x10, 0x10]),
                executable: false,
                writable: false,
            });
            img.segments.push(Segment {
                addr: BASE + NAME,
                bytes: Cow::Owned(view.to_vec()),
                executable: false,
                writable: false,
            });
            made_for(&Index::new(&img, Isa::Aarch64), BASE + RENDER, asked)
        };
        const NOP: u32 = 0xD503_201F;
        const CALL: u32 = 0x9400_0002;
        const SAME: u32 = 0x9100_0063;
        assert!(own(calls(SAME, NOP), view));
        // A copy of the closure hands over the same body.
        assert!(own(calls(SAME, CALL), view));
        // Another body (`add x3, x3, #0x10`), and one not known (`mov x3, x19`).
        assert!(!own(calls(0x9100_4063, CALL), view));
        assert!(!own(calls(0xAA13_03E3, CALL), view));
        // No caller, and another view's name.
        let mut none = calls(SAME, NOP);
        none[2] = NOP;
        assert!(!own(none, view));
        let other = b"discord_desktop_chat::chat::typing::TypingIndicator";
        assert!(!own(calls(SAME, NOP), other));
        for generic in ARM64_GENERIC {
            assert!(ARM64_READ.contains(generic), "{generic}");
        }
    }

    #[test]
    fn every_moved_view_is_one_of_the_view_types() {
        for (old, new) in RENAMED {
            assert!(VIEW_TYPES.iter().any(|(_, name)| name == old), "{old}");
            assert_ne!(old, new);
        }
        for (name, _) in DRAWN {
            assert!(VIEW_TYPES.iter().any(|(_, view)| view == name), "{name}");
        }
    }

    #[test]
    fn arm64_leaves_the_node_where_the_next_call_takes_it() {
        const RENDER: usize = 0x20;
        const INTO: usize = RENDER + RENDER_MIN + 4;
        let read = |between: u32| {
            let mut words = vec![
                0xB400_0020, // cbz x0, the next one
                0x9400_0007, // bl render
                between,
                0x9400_0026, // bl into_any
                0xD65F_03C0, // ret
            ];
            words.resize(RENDER / 4, 0xD503_201F);
            words.push(0xB400_0020); // render: no outlined code, by its branch
            words.resize(INTO / 4 - 1, 0xD503_201F);
            words.push(0xD65F_03C0);
            words.push(0xB400_0020); // into_any
            words.push(0xD65F_03C0);
            let bytes = words.iter().flat_map(|word| word.to_le_bytes()).collect();
            let mut img = image(Format::MachO, bytes);
            img.function_starts = Some(FunctionStarts::new(BASE + 0x400, 4, BASE - 1));
            img.segments.push(Segment {
                addr: BASE + 0x400,
                bytes: Cow::Owned(vec![1, RENDER as u8, 0x84, 1]),
                executable: false,
                writable: false,
            });
            let ix = Index::new(&img, Isa::Aarch64);
            wrapped_node_render(&ix, &ix.func(BASE).unwrap())
        };
        // add x8, sp, #0x8: the slot of the element
        assert_eq!(read(0x9100_23E8), Some((BASE + RENDER, BASE + INTO)));
        // mov x0, x19: the next call takes something else
        assert_eq!(read(0xAA13_03E0), None);
    }
}

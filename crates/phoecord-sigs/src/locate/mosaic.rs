//! The message's media mosaic (NoMosaic, task 2.4.15): the function that lays a message's
//! pictures and videos out as one grid, and what a detour needs to call it once per item.
//!
//! `phoecord-recon` (`re-2-4-15-theme-plugins-2026-12-07.md`, a live probe on 0.1.0.2498) reads
//! the chain from the chat model's `mosaic.rs`, innermost first:
//!
//! ```text
//! height:  the one function with a panic location in `mosaic.rs` (a row's height)
//! caller:  its one caller
//! rows:    its one caller, the grid's rows: `imul r, len, STRIDE` over the items
//! mosaic:  `fn(this, model, cx) -> *Div`, null for no element: the caller of `rows` that loads
//!          the model's item count from its second argument and compares it with 1 (one item
//!          has a path of its own, the item at its natural size)
//! child:   the callee `mosaic` calls most, `fn(parent: *Div, child: *Div) -> *Div`, which adds
//!          each tile and row to the mosaic's own column
//! ```
//!
//! The stride is checked against the item: it must be larger than the farthest field `mosaic`
//! reads through the item pointer it loads from the model ([`item_reach`]). On Stable 2.0.101652
//! the one callee with a stride walks another list of the model (`+0x80`, items of 0x238 bytes),
//! while the items are 0x2d8 bytes (the one-item path reads `+0x2d2`): the detour then handed
//! the client a pointer into the middle of an item, and Discord aborted on the garbage there
//! (crash 0xC0000409 when a message with several pictures was drawn, 2026-12-16). The items'
//! own stride is the one in their slice's end, `ptr + len * STRIDE`, two calls down from
//! `mosaic` ([`slice_stride`]).
//!
//! macOS on arm64 (read on Stable 2.0.102170 and Canary 2.0.102275) has the same functions with
//! the same model and items: `mosaic` takes `x0` to `x2` and returns the element in `x0`, the
//! rows' `mov w8, #STRIDE; madd x1, x2, x8, x1` is the items' slice end, and `child` is the callee
//! that boxes its second argument behind a zero tag. [`arm64`] reads these signs there.
//!
//! After the pictures `mosaic` adds the message's other files, a second `Vec` of the model, so
//! one call per item would show them once per item. Its count is the word an empty mosaic still
//! looks at (`files_len`), read on arm64 only so far.

use crate::{
    Found,
    index::{Func, Index, Isa, Native, Op},
};
use iced_x86::{Decoder, DecoderOptions, Mnemonic, OpKind};

/// What the NoMosaic detour reads and calls, as addresses (the caller makes them RVAs).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Mosaic {
    /// `mosaic(this, model: &MosaicModel, cx) -> *mut Div`.
    pub func: usize,
    /// `child(parent: *mut Div, child: *mut Div) -> *mut Div`.
    pub child: usize,
    /// In the model: the items' pointer and count (a `Vec`'s second and third words).
    pub items_ptr: usize,
    pub items_len: usize,
    /// Bytes per item.
    pub stride: usize,
    /// In the model: the count of the files `mosaic` shows under the pictures. Read on arm64 only.
    #[serde(default)]
    pub files_len: Option<usize>,
}

/// The most steps of `mosaic`'s head searched for the count's load and its compare with 1.
const HEAD: usize = 80;

pub fn mosaic(ix: &Index<'_>) -> Found<Mosaic> {
    let model = ix.isa.arg(1).ok_or("no second argument register")?;
    let (func, items_len, strides) = match by_height(ix, model) {
        Ok((func, items_len, stride)) => (func, items_len, vec![stride]),
        Err(why) => by_tile(ix, model).map_err(|tile| format!("{why}; {tile}"))?,
    };
    let items_ptr = items_len - 8;
    let reach = item_reach(ix, &func, items_ptr)?;
    let stride = match strides
        .iter()
        .filter(|&&stride| stride > reach)
        .collect::<Vec<_>>()[..]
    {
        [&stride] => stride,
        _ => slice_stride(ix, &func, reach).map_err(|why| {
            format!(
                "the strides {strides:x?} do not cover the item's fields (up to {reach:#x}) once; \
                 {why}"
            )
        })?,
    };
    let child = child(ix, &func)?;
    let mut files_len = None;
    if ix.isa == Isa::Aarch64 {
        // The detour passes on three words and nothing else.
        super::floats::no_floats(ix, func.start)?;
        if let Some(args) = super::stack_arity(ix, &func) {
            return Err(format!("mosaic {func:?} takes {args} arguments, not three"));
        }
        files_len = Some(
            arm64::files_len(&func.steps())
                .ok_or_else(|| format!("mosaic {func:?} looks at no files when it is empty"))?,
        );
    }
    Ok(Mosaic {
        func: func.start,
        child,
        items_ptr,
        items_len,
        stride,
        files_len,
    })
}

/// Up from the row height, the one function with a panic location in `mosaic.rs`.
fn by_height<'ix>(ix: &'ix Index<'ix>, model: u8) -> Found<(Func<'ix>, usize, usize)> {
    let height = ix.source("mosaic.rs").one("mosaic.rs height")?;
    let caller = height.callers().one("caller of the mosaic height")?;
    let rows = caller.callers().one("mosaic rows")?;
    let stride = stride(ix, &rows)?;
    let found = rows
        .callers()
        .iter()
        .filter_map(|func| count_field(func, model).map(|len| (*func, len)))
        .collect::<Vec<_>>();
    let [(func, items_len)] = found.as_slice() else {
        return Err(format!(
            "mosaic elements among the rows' callers: {found:x?}"
        ));
    };
    Ok((*func, *items_len, stride))
}

/// 2.0.x has no bounds check left in `mosaic.rs`: the mosaic is the caller of a
/// `media-tile-{}-{}` tile (the one item at its natural size) that loads the count and compares
/// it with 1, and whose callees with an item stride include the rows. Up to Stable 2.0.101652
/// one callee had a stride, of another list of the model; since Canary 2.0.101828 a second
/// callee walks the items themselves (0x2d8 bytes there), so every stride is handed on and
/// [`mosaic`] keeps the one that covers the item.
fn by_tile<'ix>(ix: &'ix Index<'ix>, model: u8) -> Found<(Func<'ix>, usize, Vec<usize>)> {
    let mut found = ix
        .text(b"media-tile-")
        .into_iter()
        .flat_map(|hit| ix.loaders(hit..hit + 1).iter().copied().collect::<Vec<_>>())
        .flat_map(|tile| tile.callers().iter().copied().collect::<Vec<_>>())
        .filter_map(|func| {
            let len = count_field(&func, model)?;
            let mut strides = func
                .calls()
                .into_iter()
                .filter_map(|callee| stride(ix, &ix.func(callee).ok()?).ok())
                .collect::<Vec<_>>();
            strides.sort_unstable();
            strides.dedup();
            (!strides.is_empty()).then_some((func, len, strides))
        })
        .collect::<Vec<_>>();
    found.sort_unstable_by_key(|(func, ..)| func.start);
    found.dedup_by_key(|(func, ..)| func.start);
    match <[_; 1]>::try_from(found) {
        Ok([only]) => Ok(only),
        Err(found) => Err(format!(
            "media tile callers that are a mosaic matched {} times",
            found.len()
        )),
    }
}

/// The `imul r, r, STRIDE` of the rows' function: one stride, of an item larger than 0x100 bytes.
fn stride(ix: &Index<'_>, rows: &Func<'_>) -> Found<usize> {
    let mut found = Vec::new();
    if ix.isa == Isa::Aarch64 {
        found = arm64::strides(&rows.steps());
    }
    for step in rows.steps() {
        if !matches!(step.native, Native::X86(Mnemonic::Imul)) {
            continue;
        }
        let Some(code) = ix.image.read(step.at, usize::from(step.len)) else {
            continue;
        };
        let insn = Decoder::with_ip(64, code, step.at as u64, DecoderOptions::NONE).decode();
        if insn.op_count() == 3
            && matches!(
                insn.op2_kind(),
                OpKind::Immediate32 | OpKind::Immediate32to64 | OpKind::Immediate8to64
            )
        {
            let imm = insn.immediate(2) as usize;
            if (0x100..0x10_000).contains(&imm) && !found.contains(&imm) {
                found.push(imm);
            }
        }
    }
    match found[..] {
        [stride] => Ok(stride),
        _ => Err(format!("mosaic item strides in {rows:?}: {found:x?}")),
    }
}

/// How far into an item `func` reads: the end of the farthest memory operand based on a register
/// loaded from `[model + items_ptr]` (the item pointer), while that register holds it. A straight
/// pass over the body, which is enough for the one-item path's field reads.
fn item_reach(ix: &Index<'_>, func: &Func<'_>, items_ptr: usize) -> Found<usize> {
    if ix.isa == Isa::Aarch64 {
        return arm64::reach(&func.steps(), items_ptr)
            .ok_or_else(|| format!("mosaic {func:?} reads no field of its items"));
    }
    let code = ix
        .image
        .read(func.start, func.size())
        .ok_or_else(|| format!("mosaic {func:?} is not readable"))?;
    let mut decoder = Decoder::with_ip(64, code, func.start as u64, DecoderOptions::NONE);
    let mut items: Vec<iced_x86::Register> = Vec::new();
    let mut reach = 0usize;
    while decoder.can_decode() {
        let insn = decoder.decode();
        let has_memory = (0..insn.op_count()).any(|i| insn.op_kind(i) == OpKind::Memory);
        let loads_items = insn.mnemonic() == Mnemonic::Mov
            && insn.op0_kind() == OpKind::Register
            && insn.op1_kind() == OpKind::Memory
            && insn.memory_size().size() == 8
            && insn.memory_base() != iced_x86::Register::None
            && insn.memory_index() == iced_x86::Register::None
            && insn.memory_displacement64() == items_ptr as u64;
        if has_memory && items.contains(&insn.memory_base().full_register()) {
            let end = insn.memory_displacement64() as usize + insn.memory_size().size();
            if end < 0x10_000 {
                reach = reach.max(end);
            }
        }
        if insn.op0_kind() == OpKind::Register
            && !matches!(
                insn.mnemonic(),
                Mnemonic::Cmp | Mnemonic::Test | Mnemonic::Push
            )
        {
            let written = insn.op0_register().full_register();
            items.retain(|&r| r != written);
            if loads_items {
                items.push(written);
            }
        }
    }
    if reach == 0 {
        return Err(format!("mosaic {func:?} reads no field of its items"));
    }
    Ok(reach)
}

/// The items' stride from their slice's end, `imul r, len, STRIDE; add r, ptr`, at the head of a
/// function `func`'s callees call (or of a callee itself): the one stride larger than `reach`.
fn slice_stride(ix: &Index<'_>, func: &Func<'_>, reach: usize) -> Found<usize> {
    if ix.isa == Isa::Aarch64 {
        // The rows' own function has it there, so there is no second place to look in.
        return Err(format!("no single item stride past {reach:#x}"));
    }
    let mut targets: Vec<usize> = Vec::new();
    for callee in func.calls() {
        targets.push(callee);
        if let Ok(f) = ix.func(callee) {
            targets.extend(f.calls());
        }
    }
    let mut found: Vec<usize> = targets
        .into_iter()
        .filter_map(|target| {
            let code = ix.image.read(target, 16)?;
            let mut decoder = Decoder::with_ip(64, code, target as u64, DecoderOptions::NONE);
            let imul = decoder.decode();
            let add = decoder.decode();
            let len = imul.op0_register();
            (imul.mnemonic() == Mnemonic::Imul
                && imul.op_count() == 3
                && imul.op0_kind() == OpKind::Register
                && imul.op1_kind() == OpKind::Register
                && imul.op1_register() == len
                && add.mnemonic() == Mnemonic::Add
                && add.op0_kind() == OpKind::Register
                && add.op0_register() == len
                && add.op1_kind() == OpKind::Register)
                .then(|| imul.immediate(2) as usize)
        })
        .filter(|&stride| stride > reach && stride < 0x10_000)
        .collect();
    found.sort_unstable();
    found.dedup();
    match found[..] {
        [stride] => Ok(stride),
        _ => Err(format!("item slice strides past {reach:#x}: {found:x?}")),
    }
}

/// The offset of the item count `func` loads from its `model` argument and compares with 1 in its
/// head, when it does; its pointer is the word before it (a `Vec`'s `ptr, len`).
fn count_field(func: &Func<'_>, model: u8) -> Option<usize> {
    let head = func.head(HEAD);
    let (reg, offset) = head.iter().find_map(|step| match step.op {
        Op::Load {
            reg,
            base,
            offset,
            size: 8,
        } if base == model && offset >= 8 => Some((reg, offset)),
        _ => None,
    })?;
    let compares = head
        .iter()
        .any(|step| matches!(step.op, Op::Cmp { reg: r, value: 1 } if r == reg));
    let loads_ptr = head
        .iter()
        .any(|step| matches!(step.op, Op::Load { offset: o, size: 8, .. } if o == offset - 8));
    (compares && loads_ptr).then_some(offset.unsigned_abs())
}

/// The callee `func` calls most often (at least three times) among the short ones that box their
/// second argument as a child element: `[slot] = 0; [slot + 8] = arg 1; r8 = &vtable; call push`.
/// Thunks (`jmp`) to the builders `func` also calls a lot have no body of their own and are
/// skipped.
///
/// 101441 shares this helper between two pushes in one call (an element and its sibling it adds
/// together), so it is twice the size and makes two calls, not one, and it never reloads the
/// vtable itself: it only forwards its own third argument untouched into both inner calls.
/// Either sign of the vtable still counts: a fresh load (the older pattern) or the register
/// simply never written in the helper's own body (passed straight through).
///
/// A Linux build keeps the helper's cleanup after a panic (its landing pads: drops,
/// `_Unwind_Resume`) inside its range, after the body, where Windows has separate funclets. Only
/// the body before the first pad is measured and read, so the same helper passes on both.
fn child(ix: &Index<'_>, func: &Func<'_>) -> Found<usize> {
    /// Twice the one-push helper's old limit, since 101441 folds two pushes into one body.
    const MAX_SIZE: usize = 0x80;
    let arg = ix.isa.arg(1).ok_or("no second argument register")?;
    let vtable = ix.isa.arg(2).ok_or("no third argument register")?;
    let boxes = |callee: usize| {
        let Some(f) = ix.function(callee) else {
            return false;
        };
        let pads = ix.image.landing_pads(callee);
        let end = pads.first().map_or(f.end, |&pad| pad.min(f.end));
        if ix.isa == Isa::Aarch64 {
            return f.start == callee && arm64::boxes(&f.steps(), MAX_SIZE);
        }
        if f.start != callee || end - f.start > MAX_SIZE {
            return false;
        }
        let mut steps = f.steps();
        steps.retain(|step| step.at < end);
        let stores_arg = steps.iter().any(|s| {
            matches!(s.op, Op::Store { value: crate::index::Value::Reg(r), offset: 8, size: 8, .. } if r == arg)
        });
        let loads_vtable = steps
            .iter()
            .any(|s| matches!(s.op, Op::Addr { reg, .. } if reg == vtable));
        let forwards_vtable = steps.iter().all(|s| s.writes & (1 << vtable) == 0);
        let calls = steps.iter().filter(|s| matches!(s.op, Op::Call(_))).count();
        stores_arg && (loads_vtable || forwards_vtable) && (1..=2).contains(&calls)
    };
    let mut counted: Vec<(usize, usize)> = Vec::new();
    for callee in func.calls() {
        match counted.iter_mut().find(|(c, _)| *c == callee) {
            Some((_, n)) => *n += 1,
            None => counted.push((callee, 1)),
        }
    }
    counted.retain(|&(callee, n)| n >= 3 && boxes(callee));
    counted.sort_by_key(|a| std::cmp::Reverse(a.1));
    match counted[..] {
        [(callee, n), ..] if counted.get(1).is_none_or(|&(_, next)| next < n) => Ok(callee),
        _ => Err(format!("child functions in {func:?}: {counted:x?}")),
    }
}

/// The signs of the functions on arm64.
mod arm64 {
    use crate::{
        arm64::Insn,
        index::{Isa, Native, Op, Reg, Step, Value, flow},
    };
    use std::collections::HashMap;

    const ISA: Isa = Isa::Aarch64;

    /// The constants of `0x100` bytes and more that `steps` multiply by: `mov w8, #K`, then a
    /// `madd` or `mul` of that register.
    pub fn strides(steps: &[Step]) -> Vec<usize> {
        let mut set = [None::<usize>; 32];
        let mut found = Vec::new();
        for step in steps {
            // `madd xd, xn, xm, xa`; `mul` is the one with `xzr` for `xa`.
            if let Native::Arm64(Insn::Other(word)) = step.native
                && word & 0xFFE0_8000 == 0x9B00_0000
            {
                for reg in [word >> 5 & 0x1F, word >> 16 & 0x1F] {
                    if let Some(by) = set[reg as usize]
                        && (0x100..0x10_000).contains(&by)
                        && !found.contains(&by)
                    {
                        found.push(by);
                    }
                }
            }
            let lost = written(step);
            for (reg, value) in set.iter_mut().enumerate() {
                if lost & (1 << reg) != 0 {
                    *value = None;
                }
            }
            if let Op::Imm { reg, value } = step.op {
                set[usize::from(reg)] = usize::try_from(value).ok();
            }
        }
        found
    }

    /// The end of the farthest field read through the item pointer, the word at `items_ptr` of the
    /// second argument. The path of one item may come after that of several, which reuses the
    /// register, so what the registers hold is carried along forward jumps.
    pub fn reach(steps: &[Step], items_ptr: usize) -> Option<usize> {
        /// The registers holding the model and those holding the items' pointer, a bit each.
        type Held = (u32, u32);
        let (mut model, mut items): Held = (1 << ISA.arg(1)?, 0);
        let mut arriving: HashMap<usize, Held> = HashMap::new();
        let mut reach = 0;
        for step in steps {
            if let Some((more, item)) = arriving.remove(&step.at) {
                model |= more;
                items |= item;
            }
            let holds = |set: u32, reg: Reg| set & (1 << reg) != 0;
            let (read, new): (_, Held) = match step.op {
                Op::Load {
                    reg,
                    base,
                    offset,
                    size,
                } => {
                    let item =
                        holds(model, base) && size == 8 && usize::try_from(offset) == Ok(items_ptr);
                    (
                        Some((base, offset + isize::from(size))),
                        (0, u32::from(item) << reg),
                    )
                }
                Op::LoadPair {
                    base, offset, size, ..
                } => (Some((base, offset + 2 * isize::from(size))), (0, 0)),
                Op::Move { dst, src } => (
                    None,
                    (
                        u32::from(holds(model, src)) << dst,
                        u32::from(holds(items, src)) << dst,
                    ),
                ),
                _ => (None, (0, 0)),
            };
            if let Some((base, end)) = read
                && holds(items, base)
            {
                reach = reach.max(usize::try_from(end).unwrap_or(0));
            }
            let kept = !written(step);
            model = model & kept | new.0;
            items = items & kept | new.1;
            if let Op::Branch(to) | Op::Jump(to) = step.op {
                let there = arriving.entry(to).or_default();
                there.0 |= model;
                there.1 |= items;
            }
            if matches!(step.op, Op::Jump(_) | Op::Ret) {
                (model, items) = (0, 0);
            }
        }
        (reach != 0).then_some(reach)
    }

    /// Whether a function boxes its second argument as a child: `str wzr, [sp, #n]`, `str x1,
    /// [sp, #n + 8]` and the two calls that push it, in at most `most` bytes. Its cleanup after a
    /// panic comes after the `ret`.
    pub fn boxes(steps: &[Step], most: usize) -> bool {
        let Some(end) = steps.iter().position(|step| step.op == Op::Ret) else {
            return false;
        };
        let body = &steps[..end];
        let short = body
            .first()
            .is_some_and(|first| steps[end].at - first.at < most);
        let calls = body
            .iter()
            .filter(|step| matches!(step.op, Op::Call(_)))
            .count();
        let boxed = body.iter().any(|step| {
            let Op::Store {
                value: Value::Reg(reg),
                base,
                offset,
                size: 8,
            } = step.op
            else {
                return false;
            };
            ISA.arg(1) == Some(reg)
                && body.iter().any(|tag| {
                    matches!(tag.op, Op::Store { value, base: b, offset: o, size: 4 }
                        if ISA.is_zero(value) && b == base && o == offset - 8)
                })
        });
        short && boxed && (1..=2).contains(&calls)
    }

    /// The registers `step` leaves with something else in them.
    fn written(step: &Step) -> u32 {
        if flow::calls(step) {
            step.writes | ISA.caller_saved()
        } else {
            step.writes
        }
    }

    /// The offset of the files' count in the model: a mosaic without items goes on only when it
    /// has files, `cbz items, empty` and there `ldr x8, [model, #COUNT]; cbnz x8`. The word before
    /// is the files' pointer, which the function reads too.
    pub fn files_len(steps: &[Step]) -> Option<usize> {
        let arg = ISA.arg(1)?;
        let model = |reg: Reg| {
            reg == arg
                || steps.iter().any(
                    |step| matches!(step.op, Op::Move { dst, src } if dst == reg && src == arg),
                )
        };
        let zero = |step: &Step, want: bool| match step.native {
            Native::Arm64(Insn::Cbz {
                rt,
                nonzero,
                target,
            }) if nonzero == want => Some((rt, target)),
            _ => None,
        };
        let (_, empty) = steps.iter().find_map(|step| zero(step, false))?;
        let at = steps.iter().position(|step| step.at == empty)?;
        let Op::Load {
            reg,
            base,
            offset,
            size: 8,
        } = steps[at].op
        else {
            return None;
        };
        let checked = zero(steps.get(at + 1)?, true).is_some_and(|(rt, _)| rt == reg);
        let pointer = steps.iter().any(|step| {
            matches!(step.op, Op::Load { base: b, offset: o, size: 8, .. }
                if model(b) && o == offset - 8)
        });
        (model(base) && checked && pointer)
            .then(|| usize::try_from(offset).ok())
            .flatten()
    }
}

#[cfg(all(test, desktop_locators))]
mod tests {
    use super::*;
    use crate::{
        image::{DataHits, Format, Image, Segment},
        index::Isa,
    };

    const TEXT: usize = 0x1000;
    const EH: usize = 0x4000;
    const HELPER: usize = TEXT + 0x100;
    const PUSH: usize = TEXT + 0x200;

    fn call(code: &mut Vec<u8>, base: usize, to: usize) {
        let next = base + code.len() + 5;
        code.push(0xE8);
        code.extend((to as i32 - next as i32).to_le_bytes());
    }

    /// A made-up Linux image: a function calling [`HELPER`] three times, and the helper, whose
    /// body boxes its second argument and whose cleanup lands `pad` bytes in.
    fn found(pad: usize) -> Found<usize> {
        let mut text = vec![0x90_u8; 0x300];
        let mut func = Vec::new();
        for _ in 0..3 {
            call(&mut func, TEXT, HELPER);
        }
        func.push(0xC3);
        text[..func.len()].copy_from_slice(&func);
        // mov [rax+8], rsi; call PUSH; call PUSH; nops; ret
        let mut helper = vec![0x48, 0x89, 0x70, 0x08];
        call(&mut helper, HELPER, PUSH);
        call(&mut helper, HELPER, PUSH);
        helper.resize(pad - 1, 0x90);
        helper.push(0xC3);
        // The pad: two drops and a resume, three more calls than the body may make.
        for _ in 0..3 {
            call(&mut helper, HELPER, PUSH);
        }
        text[0x100..0x100 + helper.len()].copy_from_slice(&helper);
        text[0x200] = 0xC3;
        let funcs = [
            (TEXT, TEXT + 0x20, None),
            (HELPER, HELPER + pad.max(0x60) + 0x30, Some(HELPER + pad)),
            (PUSH, PUSH + 1, None),
        ];
        let seg = |addr, bytes: Vec<u8>, executable| Segment {
            addr,
            bytes: std::borrow::Cow::Owned(bytes),
            executable,
            writable: false,
        };
        let image = Image {
            path: String::new(),
            format: Format::Elf,
            build_id: None,
            segments: vec![
                seg(TEXT, text, true),
                seg(EH, crate::image::test_eh_frame(EH, &funcs), false),
            ],
            eh_frame_hdr: Some(EH),
            arm_exidx: None,
            pdata: None,
            pointer_width: 8,
            function_starts: None,
            data_hits: DataHits::default(),
        };
        let ix = Index::new(&image, Isa::X86_64 { win64: false });
        child(&ix, &ix.func(TEXT)?)
    }

    #[test]
    fn the_child_helper_is_measured_without_its_landing_pads() {
        assert_eq!(found(0x54), Ok(HELPER));
        // A body past the limit is still not the helper.
        assert!(found(0x90).is_err());
    }
}

#[cfg(all(test, desktop_locators))]
mod arm64_tests {
    use super::*;
    use crate::{
        image::Segment,
        index::test_image::{BASE, DATA, arm64_image},
    };

    /// The words at which the made-up functions start: the mosaic, the rows, a walk over another
    /// list, the tile, `child` and its push. The tile's text is at [`DATA`]. Each makes a call: a
    /// short one without is read as a piece of its caller.
    const STARTS: [usize; 6] = [0, 28, 32, 36, 40, 49];

    /// A made-up mosaic of items of 0x1f8 bytes, the last field it reads ending at 0x1f3, with
    /// files of 0x140 bytes.
    const WORDS: [u32; 51] = [
        0xA9BF_7BFD, // stp x29, x30, [sp, #-16]!
        0xAA01_03F5, // mov x21, x1
        0xF940_0838, // ldr x24, [x1, #0x10]
        0xB400_02D8, // cbz x24, empty
        0xF940_06B6, // more: ldr x22, [x21, #8]
        0xF100_071F, // cmp x24, #1
        0x5400_0100, // b.eq single
        0xAA16_03E1, // mov x1, x22
        0xAA18_03E2, // mov x2, x24
        0x9400_0013, // bl rows
        0x9400_0016, // bl other
        0xAA00_03F6, // mov x22, x0
        0x9400_001C, // bl child
        0x1400_0004, // b files
        0x3947_CAC8, // single: ldrb w8, [x22, #0x1f2]
        0x9400_0015, // bl tile
        0x9400_0018, // bl child
        0xF940_16B7, // files: ldr x23, [x21, #0x28]
        0xB400_00B7, // cbz x23, out
        0xF940_12A8, // ldr x8, [x21, #0x20]
        0x5280_2809, // mov w9, #0x140
        0x9B09_22E9, // madd x9, x23, x9, x8
        0x9400_0012, // bl child
        0xA8C1_7BFD, // out: ldp x29, x30, [sp], #16
        0xD65F_03C0, // ret
        0xF940_16A8, // empty: ldr x8, [x21, #0x28]
        0xB5FF_FD48, // cbnz x8, more
        0x17FF_FFFC, // b out
        0x5280_3F08, // rows: mov w8, #0x1f8
        0x9B08_0441, // madd x1, x2, x8, x1
        0x9400_0013, // bl push
        0xD65F_03C0, // ret
        0x5280_3008, // other: mov w8, #0x180
        0x9B08_7C41, // mul x1, x2, x8
        0x9400_000F, // bl push
        0xD65F_03C0, // ret
        0xB000_0000, // tile: adrp x0, DATA
        0x9100_4000, // add x0, x0, #0x10
        0x9400_000B, // bl push
        0xD65F_03C0, // ret
        0xD100_C3FF, // child: sub sp, sp, #0x30
        0xF900_13FE, // str x30, [sp, #0x20]
        0xB900_0BFF, // str wzr, [sp, #8]
        0xF900_0BE1, // str x1, [sp, #0x10]
        0x9400_0005, // bl push
        0x9400_0004, // bl push
        0xF940_13FE, // ldr x30, [sp, #0x20]
        0x9100_C3FF, // add sp, sp, #0x30
        0xD65F_03C0, // ret
        0x9400_0000, // push: bl push
        0xD65F_03C0, // ret
    ];

    /// What the search answers with word `at` of the image changed.
    fn with(at: usize, word: u32) -> Found<Mosaic> {
        let mut words = WORDS;
        words[at] = word;
        let mut image = arm64_image(&words, &STARTS);
        image.segments.push(Segment {
            addr: DATA,
            bytes: b"................media-tile-{}".into(),
            executable: false,
            writable: false,
        });
        mosaic(&Index::new(&image, Isa::Aarch64))
    }

    #[test]
    fn the_arm64_mosaic_its_items_and_its_files_are_found() {
        assert_eq!(
            with(0, WORDS[0]),
            Ok(Mosaic {
                func: BASE,
                child: BASE + 4 * STARTS[4],
                items_ptr: 8,
                items_len: 0x10,
                stride: 0x1f8,
                files_len: Some(0x28),
            })
        );
    }

    #[test]
    fn an_arm64_mosaic_that_does_not_fit_is_refused() {
        const NOP: u32 = 0xD503_201F;
        for (at, word, why) in [
            // The count is compared with 2.
            (5, 0xF100_0B1F, "that are a mosaic matched 0"),
            // A field past the stride is read, at +0x232.
            (14, 0x3948_CAC8, "no single item stride past 0x233"),
            // The rows' stride is the other list's.
            (28, 0x5280_3008, "no single item stride past 0x1f3"),
            (26, NOP, "looks at no files"),
            // No zero tag beside the child.
            (42, NOP, "child functions"),
            // `child` is called twice only.
            (22, NOP, "child functions"),
        ] {
            let found = with(at, word);
            assert!(
                found.as_ref().is_err_and(|e| e.contains(why)),
                "{at}: {found:x?}"
            );
        }
    }
}

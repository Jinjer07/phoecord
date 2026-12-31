//! Where a `DmRowView` keeps the id of its DM channel.
//!
//! The DM row names its frame `("dm-row-frame", id)`, an `ElementId::NamedInteger` whose integer
//! is the row's channel id (the same word names its close button, its avatar and its name box).
//! The row reads that word from the DM's item, a struct of the view's that it is handed a copy of
//! ([`DmChannel::item`] is the word's offset there):
//! - up to Canary 2.0.102280 the view's render clones the item into its frame and hands the row a
//!   pointer to that copy;
//! - from Canary 2.0.102293 on the render boxes a component of its own (the row's props, a
//!   `RenderOnce` drawn later) and copies the item into those props.
//!
//! Either way the copies are followed back from the frame to the view: a clone of one of the
//! view's fields, then `memcpy`s ([`back_to_view`]).
//!
//! x86-64 Windows and Linux; arm64 keeps the row's props apart and is not read here.

use crate::{
    Found,
    index::{Func, Index, Isa, Op, Reg, Step, Value, flow::Val},
    locate::{arg_offset, regs_of, seeded_steps},
};

/// Why there is no [`DmChannel`] on arm64, where `phoecord sigs` lists no line for it.
pub const NOT_X86: &str = "the DM row's channel is read on x86-64 only";

/// The integer's name of the row's frame.
const FRAME: &[u8] = b"dm-row-frame";
/// `ElementId::NamedInteger`'s tag, stored right below the integer.
const NAMED_INTEGER: u64 = 5;
/// How many steps from the name's address its stores may be.
const NEAR: usize = 12;
/// The most bytes a field the view's render clones into its frame may span.
const CLONED: usize = 0x400;
/// Where a boxed `FnOnce`'s vtable keeps `call_once`, `call_mut` and `call`.
const VTABLE_CALLS: [usize; 3] = [0x18, 0x20, 0x28];
/// The largest offset a view's field has.
const VIEW_SIZE: usize = 0x1000;
/// How far apart the row's seeded arguments point: more than any struct it reads.
const APART: isize = 1 << 24;
/// The row's arguments that may hand it the item: the view (or props) and the item's copy.
const HANDED: [usize; 2] = [1, 2];

/// Where the DM row's channel id is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DmChannel {
    /// In the `DmRowView` the loader's render hook is handed (`RenderCall::state`).
    pub view: usize,
    /// In the item the row reads it from.
    pub item: usize,
}

/// Locates [`DmChannel`]. `render` is `DmRowView`'s plain render where a build has one: it calls
/// the row itself. Without it the row's props are followed back to the view.
pub fn dm_channel(ix: &Index<'_>, render: Option<usize>) -> Found<DmChannel> {
    if !matches!(ix.isa, Isa::X86_64 { .. }) {
        return Err(NOT_X86.to_owned());
    }
    let row = super::rows::dm_row_func(ix)?;
    let (handed, item) = frame_integer(ix, &row)?;
    let place = isize::try_from(item).map_err(|e| e.to_string())?;
    let view = match render {
        Some(render) => {
            let render = ix.func(render)?;
            let index = HANDED[handed];
            from_view(ix, &render, 1, |callee| callee == row.start, index, place)?
        }
        None => {
            if handed != 0 {
                return Err("the DM row's props hand it no item".to_owned());
            }
            let boxer = boxer_of(ix, &row)?;
            let render = ix
                .func(boxer)?
                .flat_callers()
                .one("the DM row's props boxer's caller")?;
            from_view(ix, &render, 0, |callee| callee == boxer, 3, place)?
        }
    };
    if view >= VIEW_SIZE || !view.is_multiple_of(8) {
        return Err(format!(
            "the DM row's channel maps to {view:#x} in the view"
        ));
    }
    Ok(DmChannel { view, item })
}

/// Which of [`HANDED`] the integer of the row's `dm-row-frame` id is read through, and at what
/// offset.
fn frame_integer(ix: &Index<'_>, row: &Func<'_>) -> Found<(usize, usize)> {
    let seeds = HANDED
        .iter()
        .zip(0..)
        .map(|(&index, n)| Some((ix.isa.arg(index)?, n * APART)))
        .collect::<Option<Vec<_>>>()
        .ok_or("no argument registers")?;
    let names = ix.text(FRAME);
    let steps = forward_spills(ix, seeded_steps(ix, row.flat_steps(), &seeds));
    let regs = regs_of(ix, &steps);
    let addr = |at: usize, base: Reg, offset: isize| match regs[at][usize::from(base)] {
        Val::Stack(slot) => Some(slot + offset),
        _ => None,
    };
    let mut found = Vec::new();
    for (at, step) in steps.iter().enumerate() {
        let Op::Addr { reg, target } = step.op else {
            continue;
        };
        if !names.contains(&target) {
            continue;
        }
        let near = at.saturating_sub(NEAR)..steps.len().min(at + NEAR);
        // `[id + 0x18]` gets the name's pointer.
        let Some(name) = (at + 1..near.end).find_map(|n| match steps[n].op {
            Op::Store {
                value: Value::Reg(value),
                base,
                offset,
                size: 8,
            } if value == reg => addr(n, base, offset),
            _ => None,
        }) else {
            continue;
        };
        let id = name - 0x18;
        let tagged = near.clone().any(|n| match steps[n].op {
            Op::Store {
                value,
                base,
                offset,
                size: 1,
            } => {
                addr(n, base, offset) == Some(id)
                    && crate::index::flow::imm_of(value, &regs[n]) == Some(NAMED_INTEGER)
            }
            _ => false,
        });
        let integer = near.clone().find_map(|n| match steps[n].op {
            Op::Store {
                value: Value::Reg(value),
                base,
                offset,
                size: 8,
            } if addr(n, base, offset) == Some(id + 8) => Some((n, value)),
            _ => None,
        });
        if let (true, Some((n, value))) = (tagged, integer) {
            found.extend(props_word(&steps, &regs, n, value));
        }
    }
    found.sort_unstable();
    found.dedup();
    let word = match found.as_slice() {
        [one] => *one,
        [] => return Err("the DM row's frame id is not made of a word it is handed".to_owned()),
        many => return Err(format!("the DM row's frame id has {} words", many.len())),
    };
    let handed = word.div_euclid(APART);
    let offset = word.rem_euclid(APART);
    Ok((
        usize::try_from(handed).map_err(|e| e.to_string())?,
        usize::try_from(offset).map_err(|e| e.to_string())?,
    ))
}

/// `steps` where a reload of a frame slot that is stored once, with a pointer [`seeded_steps`]
/// seeded, gives that pointer again: Win64 keeps an argument it reads late in its frame.
fn forward_spills(ix: &Index<'_>, mut steps: Vec<Step>) -> Vec<Step> {
    let regs = regs_of(ix, &steps);
    let slot = |at: usize, base: Reg, offset: isize| match regs[at][usize::from(base)] {
        Val::Stack(slot) => Some(slot + offset),
        _ => None,
    };
    let mut stores = std::collections::HashMap::<isize, Vec<Val>>::new();
    for (at, step) in steps.iter().enumerate() {
        if let Op::Store {
            value,
            base,
            offset,
            ..
        } = step.op
            && let Some(slot) = slot(at, base, offset)
        {
            let held = match value {
                Value::Reg(reg) => regs[at][usize::from(reg)],
                Value::Imm(_) => Val::Unknown,
            };
            stores.entry(slot).or_default().push(held);
        }
    }
    let sp = ix.isa.sp();
    for (at, step) in steps.iter_mut().enumerate() {
        let Op::Load {
            reg,
            base,
            offset,
            size: 8,
        } = step.op
        else {
            continue;
        };
        let Some(held) = slot(at, base, offset) else {
            continue;
        };
        let (Some([Val::Stack(pointer)]), Val::Stack(now)) = (
            stores.get(&held).map(Vec::as_slice),
            regs[at][usize::from(sp)],
        ) else {
            continue;
        };
        if arg_offset(Val::Stack(*pointer)).is_some() {
            step.op = Op::Offset {
                reg,
                base: sp,
                offset: pointer - now,
            };
        }
    }
    steps
}

/// Where in what the row is handed the word `value` holds at `steps[at]` comes from (as a seeded
/// offset): loaded from it, or reloaded from a frame slot such a word was stored to.
fn props_word(
    steps: &[Step],
    regs: &[crate::index::flow::Regs],
    at: usize,
    value: Reg,
) -> Option<isize> {
    let props = |val: Val| match val {
        Val::Spilled { slot, bias: 0 } => arg_offset(Val::Stack(slot)),
        _ => None,
    };
    let held = regs[at][usize::from(value)];
    if let Some(offset) = props(held) {
        return Some(offset);
    }
    let Val::Spilled { slot, bias: 0 } = held else {
        return None;
    };
    // The last store of a props word to that slot before the reload.
    steps[..at].iter().enumerate().rev().find_map(|(n, step)| {
        let Op::Store {
            value: Value::Reg(stored),
            base,
            offset,
            size: 8,
        } = step.op
        else {
            return None;
        };
        let Val::Stack(base) = regs[n][usize::from(base)] else {
            return None;
        };
        (base + offset == slot)
            .then(|| props(regs[n][usize::from(stored)]))
            .flatten()
    })
}

/// A region of the view's render's frame and where its bytes came from.
#[derive(Clone, Copy, Debug)]
struct Copied {
    at: isize,
    len: isize,
    from: From,
}

#[derive(Clone, Copy, Debug)]
enum From {
    /// The view, at this offset.
    View(isize),
    /// Another place in the frame.
    Frame(isize),
}

/// The view's offset of the word at `place` in what `render` (taking the view as its argument
/// `view`) hands the call that `target` picks as its argument `index`: the view itself, or a place
/// in the frame its fields were copied to.
fn from_view(
    ix: &Index<'_>,
    render: &Func<'_>,
    view: usize,
    target: impl Fn(usize) -> bool,
    index: usize,
    place: isize,
) -> Found<usize> {
    let view = ix.isa.arg(view).ok_or("no argument registers")?;
    let handed = ix.isa.arg(index).ok_or("no such argument register")?;
    let steps = seeded_steps(ix, render.flat_steps(), &[(view, 0)]);
    let regs = regs_of(ix, &steps);
    let arg = |n: usize, index: usize| {
        let reg = ix.isa.arg(index)?;
        Some(regs[n][usize::from(reg)])
    };
    let mut copied: Vec<Copied> = Vec::new();
    for (n, step) in steps.iter().enumerate() {
        let callee = match step.op {
            Op::Call(callee) => Some(callee),
            _ => None,
        };
        if callee.is_some_and(&target) {
            let at = match regs[n][usize::from(handed)] {
                Val::Stack(at) => at + place,
                _ => return Err("the DM row is handed no place the render knows".to_owned()),
            };
            if let Some(offset) = arg_offset(Val::Stack(at)) {
                return usize::try_from(offset).map_err(|e| e.to_string());
            }
            return back_to_view(&copied, at)
                .and_then(|offset| usize::try_from(offset).ok())
                .ok_or_else(|| "the DM row's channel is not copied from the view".to_owned());
        }
        let (Some(Val::Stack(dst)), Some(src)) = (arg(n, 0), arg(n, 1)) else {
            continue;
        };
        if arg_offset(Val::Stack(dst)).is_some() {
            continue;
        }
        if super::clickable::copies_block(ix, step) {
            let (Some(Val::Imm(len)), Val::Stack(src)) = (arg(n, 2), src) else {
                continue;
            };
            let len = isize::try_from(len).map_err(|e| e.to_string())?;
            let from = match arg_offset(Val::Stack(src)) {
                Some(offset) => From::View(offset),
                None => From::Frame(src),
            };
            copied.push(Copied { at: dst, len, from });
        } else if callee.is_some()
            && let Some(offset) = arg_offset(src)
        {
            // A clone of a field of the view into the frame.
            copied.push(Copied {
                at: dst,
                len: CLONED as isize,
                from: From::View(offset),
            });
        }
    }
    Err("the render does not call the DM row's way".to_owned())
}

/// Where in the view the frame's byte at `place` came from, the latest copy first.
fn back_to_view(copied: &[Copied], mut place: isize) -> Option<isize> {
    let mut before = copied.len();
    loop {
        let index = copied[..before]
            .iter()
            .rposition(|c| (c.at..c.at + c.len).contains(&place))?;
        let c = copied[index];
        match c.from {
            From::View(offset) => return Some(offset + place - c.at),
            From::Frame(src) => {
                place = src + place - c.at;
                before = index;
            }
        }
    }
}

/// The function boxing the row's props: it loads the vtable of the boxed `FnOnce` whose call runs
/// the row's caller.
fn boxer_of(ix: &Index<'_>, row: &Func<'_>) -> Found<usize> {
    let mut called = Vec::new();
    for caller in row.flat_callers().iter() {
        called.push(caller.start);
        called.extend(caller.flat_callers().iter().map(|thunk| thunk.start));
    }
    let mut boxers = Vec::new();
    for func in called {
        for slot in ix.image.pointers_to(func) {
            for at in VTABLE_CALLS {
                let Some(vtable) = slot.checked_sub(at) else {
                    continue;
                };
                boxers.extend(ix.loaders(vtable..vtable + 1).iter().map(|f| f.start));
            }
        }
    }
    boxers.sort_unstable();
    boxers.dedup();
    crate::one("the DM row's props boxer", &boxers)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_word_is_followed_through_two_copies_to_the_view() {
        // The view's field at 0x148 cloned to -0x50, copied to 0x58, then into the props at 0x1f8.
        let copied = [
            Copied {
                at: -0x50,
                len: CLONED as isize,
                from: From::View(0x148),
            },
            Copied {
                at: 0x58,
                len: 0xa8,
                from: From::Frame(-0x50),
            },
            Copied {
                at: 0x1f8,
                len: 0xa8,
                from: From::Frame(0x58),
            },
        ];
        // The props start at 0x1c0: their 0x90 is the view's 0x1a0.
        assert_eq!(back_to_view(&copied, 0x1c0 + 0x90), Some(0x1a0));
        assert_eq!(back_to_view(&copied, -0x100), None, "not copied");
    }

    #[test]
    fn a_later_copy_over_the_same_place_wins() {
        let copied = [
            Copied {
                at: 0,
                len: 0x10,
                from: From::View(0x100),
            },
            Copied {
                at: 0,
                len: 0x10,
                from: From::View(0x200),
            },
        ];
        assert_eq!(back_to_view(&copied, 8), Some(0x208));
    }
}

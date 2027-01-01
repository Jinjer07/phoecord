//! What a node in the member list needs to have a tooltip and a click of its own (Discord 2.0.x,
//! Windows x86-64 and macOS arm64): the calls of the row's own crown and of the row's own click.
//!
//! A node takes no closure for a click. It holds a message, an `Rc<dyn Any>`, and the list has a
//! function that reads its own type out of it and panics on any other. So whoever puts another
//! message on a node has to take it out in every function that hands a message to that reader
//! ([`RowMark::clicks`]); where one of them could not be followed, nothing is found.

use super::mention_avatars::{matches_arity, takes_args};
use crate::{
    Found,
    index::{Func, Index, Isa, Op, Step, Value, flow, op},
    one, only,
};
use crate::{
    arm64::Insn,
    index::{Native, Reg},
};

/// The type of the member list's messages, in the panic of the function that reads them.
const MESSAGE: &[u8] = b"discord_desktop_channel_members_view::dom_list::Msg";
/// The size of a boxed tooltip with its two counts.
const TOOLTIP_BOX: u64 = 0x60;
/// The largest function that only fills in a tooltip's defaults.
const SHORT: usize = 0x40;
/// `sp` on arm64, whose slots are no node's.
const STACK: Reg = 31;
/// The largest `type_id`.
const TYPE_ID: usize = 0x20;
/// The largest function that boxes one thing and puts it on a node.
const SETTER: usize = 0x200;
/// The `movk`s of a 64-bit constant.
const KEPT_PARTS: u8 = 0b1110;

/// The node calls, as addresses, and where a node keeps its click.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RowMark {
    /// `tooltip(node, &text, 0: u8, 0: usize, 0: u32) -> node`, moving a 24-byte `SmolStr` in;
    /// the zeros are the defaults the row's crown gives.
    pub tooltip: usize,
    /// `string(out, ptr, len) -> out`: a `SmolStr` of any length, `out` in `x8` on arm64.
    pub string: usize,
    /// `node_mut(&mut node) -> *mut Node`, a copy of its own where the node is shared.
    pub node_mut: usize,
    /// Where the node keeps its click message, an `Option<Rc<dyn Any>>`: data, then vtable.
    pub message: usize,
    /// The vtable of the list's own messages: drop, size, alignment, `type_id`.
    pub vtable: usize,
    /// Every function that takes a message of the list and reads it: a click on a node goes
    /// through one of them.
    pub clicks: Vec<Taker>,
}

impl RowMark {
    /// The same with every address, not the offset, through `to`.
    #[must_use]
    pub fn map(self, to: impl Fn(usize) -> usize) -> RowMark {
        RowMark {
            tooltip: to(self.tooltip),
            string: to(self.string),
            node_mut: to(self.node_mut),
            message: self.message,
            vtable: to(self.vtable),
            clicks: (self.clicks.into_iter())
                .map(|taker| Taker {
                    func: to(taker.func),
                    ..taker
                })
                .collect(),
        }
    }
}

/// A function that takes a message, an `&Rc<dyn Any>`, as its argument `arg` (from 0), one of its
/// first four, and returns nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Taker {
    pub func: usize,
    pub arg: usize,
}

/// Finds them from the member row's name `builder` and the client's `svg_new`.
pub fn row_mark(ix: &Index<'_>, builder: usize, svg_new: usize) -> Found<RowMark> {
    if !matches!(ix.isa, Isa::X86_64 { win64: true } | Isa::Aarch64) {
        return Err("a node's tooltip and click are not read on Linux".to_owned());
    }
    let rows = ix.func(builder)?.flat_callers();
    let reader = ix
        .literal(MESSAGE)
        .one("the reader of the member list's messages")?;
    let id = compared(ix, &reader).ok_or("the member list's message type is not compared")?;
    let mut called: Vec<usize> = rows
        .iter()
        .flat_map(|row| row.flat_steps())
        .filter_map(|step| match step.op {
            Op::Call(target) => Some(target),
            _ => None,
        })
        .collect();
    called.sort_unstable();
    called.dedup();
    let called: Vec<Func<'_>> = called
        .into_iter()
        .filter_map(|at| ix.func(at).ok())
        .collect();
    let setters = called
        .iter()
        .filter_map(|func| click_setter(ix, func, &id))
        .collect::<Vec<_>>();
    let (node_mut, message, vtable) = only(setters, "the member row's click")?;
    // The crown is a node built by a function of the row's, which boxes the tooltip through a
    // function filling in the defaults, or itself (Canary 2.0.102242).
    let direct = called.iter().flat_map(Func::calls).collect::<Vec<_>>();
    let behind = direct
        .iter()
        .filter_map(|&at| ix.func(at).ok())
        .filter(|short| short.size() <= SHORT)
        .flat_map(|short| short.calls())
        .collect::<Vec<_>>();
    let mut tooltips = [direct, behind].concat();
    tooltips.sort_unstable();
    tooltips.dedup();
    tooltips.retain(|&at| boxes_tooltip(ix, at, node_mut));
    let tooltip = one("a node's tooltip", &tooltips)?;
    let clicks = takers(ix, &reader, &id)?;
    if !takes(ix, &ix.func(tooltip)?, 5) {
        return Err(format!(
            "the tooltip {tooltip:#x} does not take five arguments"
        ));
    }
    let strings = ix.func(svg_new)?.calls();
    let string = one("the string of a node's icon", &strings)?;
    Ok(RowMark {
        tooltip,
        string,
        node_mut,
        message,
        vtable,
        clicks,
    })
}

/// Whether `func` takes `count` arguments; on arm64, where four and fewer look alike on the stack,
/// that it reads the last one.
fn takes(ix: &Index<'_>, func: &Func<'_>, count: usize) -> bool {
    if ix.isa == Isa::Aarch64 {
        takes_args(ix, func, count, false)
    } else {
        matches_arity(ix, func, count)
    }
}

/// The 64-bit constants arm64 code puts together from a `movz` and three `movk`s, with where each
/// is whole.
fn constants(steps: &[Step]) -> Vec<(usize, u64)> {
    let mut open: [Option<(u64, u8)>; 32] = [None; 32];
    let mut whole = Vec::new();
    for step in steps {
        match step.native {
            Native::Arm64(Insn::MovZ {
                rd,
                imm,
                wide: true,
            }) if imm <= 0xFFFF => open[usize::from(rd & 31)] = Some((imm, 0)),
            Native::Arm64(Insn::MovK {
                rd,
                imm,
                shift,
                wide: true,
            }) => {
                let slot = &mut open[usize::from(rd & 31)];
                if let Some((value, parts)) = slot {
                    *value |= u64::from(imm) << shift;
                    *parts |= 1 << (shift / 16);
                    if *parts == KEPT_PARTS {
                        whole.push((step.at, *value));
                        *slot = None;
                    }
                }
            }
            _ => {}
        }
    }
    whole
}

/// The 16 bytes at `at` as a type's id. On arm64 they are compared as two constants in no order
/// worth following, so the smaller half comes first there.
fn id_at(ix: &Index<'_>, at: usize) -> Option<Vec<u8>> {
    let bytes = ix.image.read(at, 16)?;
    if ix.isa != Isa::Aarch64 {
        return Some(bytes.to_vec());
    }
    let (low, high) = bytes.split_at(8);
    Some(id_of(
        u64::from_le_bytes(low.try_into().ok()?),
        u64::from_le_bytes(high.try_into().ok()?),
    ))
}

fn id_of(a: u64, b: u64) -> Vec<u8> {
    [a.min(b).to_le_bytes(), a.max(b).to_le_bytes()].concat()
}

/// Every place where code compares with, or loads, the type `id`.
fn id_sites(ix: &Index<'_>, id: &[u8]) -> Vec<usize> {
    let (one, other) = id.split_at(id.len() / 2);
    let mut texts = ix.text(id);
    if ix.isa == Isa::Aarch64 {
        texts.extend(ix.text(&[other, one].concat()));
    }
    let mut sites: Vec<usize> = texts
        .into_iter()
        .flat_map(|at| ix.loads_of(at..at + 1))
        .map(|(site, _)| site)
        .collect();
    if ix.isa == Isa::Aarch64
        && let Ok(half) = one.try_into()
    {
        sites.extend(constant_sites(ix, u64::from_le_bytes(half)));
    }
    sites
}

/// Where arm64 code puts the second 16 bits of `value` in a register already holding its others,
/// whatever the register.
fn constant_sites(ix: &Index<'_>, value: u64) -> Vec<usize> {
    /// The instructions around one part that hold the others.
    const AROUND: usize = 8;
    let word = 0xF2A0_0000_u32 | ((value >> 16) as u32 & 0xFFFF) << 5;
    let bytes = word.to_le_bytes();
    let parts = ix.image.find_bytes(&bytes[1..]).into_iter();
    parts
        .filter_map(|at| at.checked_sub(1))
        .filter(|&at| {
            at.is_multiple_of(4)
                && ix.image.is_code(at)
                && ix.image.read_u32(at).is_some_and(|w| w & !31 == word)
        })
        .filter(|&at| {
            // As far as the code goes on both sides.
            let code = |n: &usize| ix.image.read_u32(*n).is_some() && ix.image.is_code(*n);
            let start = (1..=AROUND).map_while(|n| at.checked_sub(4 * n).filter(code));
            let end = (1..=AROUND).map(|n| at + 4 * n).take_while(code);
            let (start, end) = (start.last().unwrap_or(at), end.last().unwrap_or(at) + 4);
            constants(&op::decode(ix.image, ix.isa, start, end))
                .iter()
                .any(|&(_, made)| made == value)
        })
        .collect()
}

/// The `TypeId` a function compares with: the one it loads from a fixed address, or on arm64 the
/// two constants it makes.
fn compared(ix: &Index<'_>, func: &Func<'_>) -> Option<Vec<u8>> {
    if ix.isa == Isa::Aarch64 {
        return match constants(&func.flat_steps())[..] {
            [(_, a), (_, b)] => Some(id_of(a, b)),
            _ => None,
        };
    }
    let mut ids = func
        .flat_steps()
        .into_iter()
        .filter_map(|step| match step.op {
            Op::Global {
                target,
                store: false,
            } if !flow::calls(&step) => ix.image.read(target, 16).map(<[u8]>::to_vec),
            _ => None,
        });
    ids.next().filter(|_| ids.next().is_none())
}

/// `(node_mut, field, vtable)` of a function that boxes a message of the type `id` and stores it
/// in the node `node_mut` gives.
fn click_setter(ix: &Index<'_>, func: &Func<'_>, id: &[u8]) -> Option<(usize, usize, usize)> {
    if func.size() > SETTER {
        return None;
    }
    let steps = func.flat_steps();
    let vtable = steps.iter().find_map(|step| match step.op {
        Op::Addr { target, .. } if type_of(ix, target).as_deref() == Some(id) => Some(target),
        _ => None,
    })?;
    // The box is made first, then the node is asked for.
    let made = steps
        .iter()
        .position(|step| matches!(step.op, Op::Addr { target, .. } if target == vtable))?;
    let asked = made + steps[made..].iter().position(flow::calls)?;
    let Op::Call(node_mut) = steps[asked].op else {
        return None;
    };
    // The box and its vtable go into two words of the node itself, side by side. The other events
    // are kept in a part of the node that a second call gives.
    let mut stores = Vec::new();
    flow::follow(
        ix.isa,
        &steps[asked + 1..],
        ix.isa.ret(),
        |step, holds| match step.op {
            Op::Store {
                value: Value::Reg(_),
                base,
                offset,
                size: 8,
            } if holds(base) => stores.push(offset),
            Op::StorePair {
                base,
                offset,
                size: 8,
                ..
            } if holds(base) && base != STACK => stores.extend([offset, offset + 8]),
            _ => {}
        },
    );
    let mut fields = stores
        .windows(2)
        .filter(|pair| pair[1] == pair[0] + 8)
        .map(|pair| pair[0]);
    // A landing pad stores the same two again.
    let field = fields
        .next()
        .filter(|first| fields.all(|other| other == *first))?;
    Some((node_mut, usize::try_from(field).ok()?, vtable))
}

/// What the `type_id` of the vtable at `vtable` gives.
fn type_of(ix: &Index<'_>, vtable: usize) -> Option<Vec<u8>> {
    let type_id = ix.image.read_usize(vtable.checked_add(0x18)?)?;
    if !ix.image.is_code(type_id) {
        return None;
    }
    let steps = op::decode_head(ix.image, ix.isa, type_id, type_id + TYPE_ID, 4);
    let loaded = steps.iter().find_map(|step| match step.op {
        Op::Global {
            target,
            store: false,
        } => Some(target),
        _ => None,
    });
    // `adrp; add; ldr q0, [x9]; str q0, [x8]` on arm64: the page comes first, then the address.
    let made = || {
        steps.iter().rev().find_map(|step| match step.op {
            Op::Addr { target, .. } if ix.isa == Isa::Aarch64 => Some(target),
            _ => None,
        })
    };
    id_at(ix, loaded.or_else(made)?)
}

/// Whether the function at `at` boxes a tooltip and puts it on a node: only the allocation's size
/// is told by the box, so the function is short too.
fn boxes_tooltip(ix: &Index<'_>, at: usize, node_mut: usize) -> bool {
    ix.func(at).is_ok_and(|func| {
        let steps = func.flat_steps();
        func.size() <= SETTER
            && steps.iter().any(|step| {
                matches!(
                    step.op,
                    Op::Imm {
                        value: TOOLTIP_BOX,
                        ..
                    }
                )
            })
            && steps
                .iter()
                .any(|step| matches!(step.op, Op::Call(to) if to == node_mut))
    })
}

/// The functions that hand a message of their own to `reader`, the one place that looks at the
/// type `id`. Fails where a message could reach it past them.
fn takers(ix: &Index<'_>, reader: &Func<'_>, id: &[u8]) -> Found<Vec<Taker>> {
    // Whoever else compares the type lets any other message pass (Canary 2.0.102242 turns the
    // list's own into its parent's), or is a `type_id`, too short to compare anything.
    let elsewhere = id_sites(ix, id)
        .into_iter()
        .filter_map(|site| Some((site, ix.function(site)?)))
        .filter(|(_, func)| func.start != reader.start && func.size() > TYPE_ID);
    for (site, func) in elsewhere {
        if !passes_others(&func.flat_steps(), site) {
            return Err(format!(
                "{:#x} reads the member list's messages too",
                func.start
            ));
        }
    }
    let (mut takers, mut others) = (Vec::new(), Vec::new());
    for func in reader.flat_callers().iter() {
        match (0..4).find(|&arg| hands_on(ix, func, arg, reader.start)) {
            Some(arg) => takers.push(Taker {
                func: func.start,
                arg,
            }),
            None => others.push(func.start),
        }
    }
    // One that reads a message out of something it is given is fine behind one that takes it.
    let mut seen = others.clone();
    while let Some(at) = others.pop() {
        let callers = ix.func(at)?.flat_callers();
        if callers.iter().next().is_none() || !ix.image.pointers_to(at).is_empty() {
            return Err(format!("a message reaches {at:#x} by a way of its own"));
        }
        for caller in callers.iter().map(|func| func.start) {
            if !takers.iter().any(|taker| taker.func == caller) && !seen.contains(&caller) {
                seen.push(caller);
                others.push(caller);
            }
        }
    }
    if let Some(taker) =
        (takers.iter()).find(|taker| !ix.func(taker.func).is_ok_and(|f| takes(ix, &f, 4)))
    {
        return Err(format!("{:#x} does not take four arguments", taker.func));
    }
    if takers.is_empty() {
        return Err("nothing hands the member list a message".to_owned());
    }
    Ok(takers)
}

/// Whether the function `steps` of a comparison at `site` only returns when the types differ.
fn passes_others(steps: &[Step], site: usize) -> bool {
    /// The steps from the comparison to its branch, and from there to the return.
    const NEAR: usize = 16;
    let Some(at) = steps.iter().position(|step| step.at == site) else {
        return false;
    };
    let differ = steps[at..]
        .iter()
        .take(NEAR)
        .find_map(|step| match step.op {
            Op::Branch(target) => Some(target),
            _ => None,
        });
    let Some(from) = differ.and_then(|to| steps.iter().position(|step| step.at == to)) else {
        return false;
    };
    let rest = &steps[from..steps.len().min(from + NEAR)];
    rest.iter()
        .position(|step| matches!(step.op, Op::Ret))
        .is_some_and(|end| !rest[..end].iter().any(flow::calls))
}

/// Whether `func` gives `callee` its own argument `arg` as the first.
fn hands_on(ix: &Index<'_>, func: &Func<'_>, arg: usize, callee: usize) -> bool {
    let (Some(own), Some(first)) = (ix.isa.arg(arg), ix.isa.arg(0)) else {
        return false;
    };
    let mut hands = false;
    flow::follow(ix.isa, &func.flat_steps(), own, |step, holds| {
        hands |= matches!(step.op, Op::Call(to) if to == callee) && holds(first);
    });
    hands
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::test_image::arm64;

    /// `movz x{reg}` and three `movk`s of `value`.
    fn load(reg: u32, value: u64) -> [u32; 4] {
        std::array::from_fn(|i| {
            let part = (value >> (16 * i)) as u32 & 0xFFFF;
            let op = if i == 0 { 0xD280_0000 } else { 0xF280_0000 };
            op | (i as u32) << 21 | part << 5 | reg
        })
    }

    #[test]
    fn a_type_id_made_of_constants_is_read_in_any_order_and_register() {
        const A: u64 = 0xC805_C380_25C8_FFAE;
        const B: u64 = 0x208C_70F2_4E05_E670;
        for (first, second) in [((10, A), (10, B)), ((9, B), (3, A))] {
            let words = [load(first.0, first.1), load(second.0, second.1)].concat();
            let (id, sites) = arm64(&words, |ix| {
                let start = crate::index::test_image::BASE;
                let steps = op::decode(ix.image, ix.isa, start, start + 4 * words.len());
                let id = match constants(&steps)[..] {
                    [(_, a), (_, b)] => id_of(a, b),
                    _ => Vec::new(),
                };
                (id, constant_sites(ix, A))
            });
            assert_eq!(id, id_of(A, B));
            assert_eq!(sites.len(), 1, "the one place that makes this half");
        }
    }

    #[test]
    fn half_a_constant_is_none() {
        let words = &load(8, 0x1122_3344_5566_7788)[..3];
        let found = arm64(words, |ix| {
            let start = crate::index::test_image::BASE;
            constants(&op::decode(ix.image, ix.isa, start, start + 12))
        });
        assert_eq!(found, []);
    }
}

//! Chat reactions on x86-64 and on macOS arm64 are cached views. The bar captures an ID in each button's
//! render closure. That closure builds a tree of UI nodes, NOT the ordinary GPUI
//! reaction element. Find the helper that finishes the emoji/count row, before the
//! outer node gets its listeners. All addresses returned here are RVAs.

use super::{
    header,
    mention_avatars::{matches_arity, takes_args},
};
use crate::{
    Found,
    arm64::Insn,
    image::Format,
    index::{Func, Index, Isa, Native, Op, Reg, Step, Value},
    only,
};
use iced_x86::{Decoder, DecoderOptions, Mnemonic, OpKind, Register};

/// The client's image leaf for node-based UI (not GPUI `Img` or `ImageElement`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NodeImage {
    /// `SmolStr::from(out, ptr, len)`, also used for the SVG path.
    pub string: usize,
    /// `new(out, &url, side: f32, round: bool)` moves the string into the leaf.
    pub new: usize,
    /// `push(node, &leaf) -> node`, consuming the leaf.
    pub push: usize,
}

/// Maximum checked leaf size, used for the loader’s aligned buffer.
pub const IMAGE_BYTES: usize = 168;

/// Verified capture/parts/leaf layouts for the native reaction shapes.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub enum Layout {
    Original,
    Expanded,
    /// Since Canary 2.0.102250: the button is made by a function of its own, which takes the
    /// capture, and the parts no longer hold it.
    Split,
}

impl Layout {
    pub const fn key(self) -> usize {
        match self {
            Self::Original => 0x270,
            Self::Expanded => 0x2a0,
            Self::Split => 0x298,
        }
    }

    pub const fn message(self) -> usize {
        self.key() + 0x68
    }

    /// Where the parts keep the capture; `None` where they do not.
    pub const fn parts_state(self) -> Option<usize> {
        match self {
            Self::Original => Some(2 * 0x160),
            Self::Expanded => Some(2 * 0x168),
            Self::Split => None,
        }
    }

    const fn image_bytes(self) -> usize {
        match self {
            Self::Original => 160,
            Self::Expanded | Self::Split => IMAGE_BYTES,
        }
    }
}

/// How many steps after its load the call through a vtable comes at most.
const NEAR: usize = 8;

/// Offsets into the cached view and its boxed `Fn` (after the two Rc counts).
pub const DRAW: usize = 24;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ReactionNodes {
    /// `render(out, view, window, cx) -> out` of the hosted button.
    pub render: usize,
    /// Only the normal chat renderer's closure is supported, never other buttons.
    pub vtable: usize,
    pub layout: Layout,
    /// `contents(row, &parts) -> row`.
    pub contents: usize,
    /// `button(message, &capture, &parts) -> node`, which calls `contents` ([`Layout::Split`]).
    #[serde(default)]
    pub button: Option<usize>,
    pub image: NodeImage,
}

pub fn locate(ix: &Index<'_>, rva: &dyn Fn(usize) -> usize) -> Found<ReactionNodes> {
    let arm64 = ix.isa == Isa::Aarch64;
    if arm64 != (ix.image.format == Format::MachO) {
        return Err("reaction nodes need Windows or Linux x86-64, or macOS arm64".into());
    }
    let bar = ix
        .literal(b"reaction-count-{}-{}")
        .and(&ix.literal(b"reaction-bar"))
        .and(&ix.source("chat/accessories/reactions.rs"))
        .one("chat reaction bar")?;
    let header = header::message_header(ix)?;
    let svg = header.svg?;
    let render = ix
        .source("burst.rs")
        .filter(|f| hosted(ix, f))
        .one("hosted reaction button")?;
    let (vtable, (button, contents), layout) = only(
        bar.loads()
            .into_iter()
            .filter_map(|table| {
                let (callback, layout) = closure(ix, table)?;
                let inner = callback
                    .calls()
                    .into_iter()
                    .filter_map(|target| {
                        let f = ix.func(target).ok()?;
                        if arm64 && layout != Layout::Split {
                            return Some((
                                None,
                                parts_contents(ix, &f, header.child_node, layout)?,
                            ));
                        }
                        if layout == Layout::Split {
                            let inner = split_contents(ix, &f, header.child_node)?;
                            return Some((Some(target), inner));
                        }
                        Some((None, contents(ix, &f, header.child_node, layout)?))
                    })
                    .collect();
                Some((table, only(inner, "reaction contents").ok()?, layout))
            })
            .collect(),
        "chat reaction closure",
    )?;
    Ok(ReactionNodes {
        render: rva(render.start),
        vtable: rva(vtable),
        contents: rva(contents),
        button: button.map(rva),
        layout,
        image: node_image(ix, &svg, layout, rva)?,
    })
}

fn hosted(ix: &Index<'_>, f: &Func<'_>) -> bool {
    let steps = f.steps();
    let Some(view) = ix.isa.slot_arg(0) else {
        return false;
    };
    // The saved view owns a RefCell: load the render environment and its vtable
    // together after the borrow word. The virtual call is Fn::call, not FnOnce.
    let Some(cell) = steps.iter().take(12).find_map(|s| match s.op {
        Op::Load {
            reg,
            base,
            offset: 0,
            size: 8,
        } if base == view => Some(reg),
        _ => None,
    }) else {
        return false;
    };
    let pair = steps.windows(2).take(24).any(|w| {
        matches!((w[0].op, w[1].op), (
            Op::Load { base: a, offset: x, size: 8, .. },
            Op::Load { base: b, offset: y, size: 8, .. }
        ) if a == cell && b == cell && x == DRAW as isize && y == x + 8)
    });
    if ix.isa == Isa::Aarch64 {
        // The environment and its vtable are one `ldp`; the call through the vtable comes after
        // the element's own setters.
        let pair = steps.iter().take(24).any(|s| {
            matches!(s.op, Op::LoadPair { base, offset, size: 8, .. }
                if base == cell && offset == DRAW as isize)
        });
        let called = steps.windows(NEAR).any(|w| {
            matches!(
                w[0].op,
                Op::Load {
                    offset: 40,
                    size: 8,
                    ..
                }
            ) && w
                .iter()
                .any(|s| matches!(s.native, Native::Arm64(Insn::Blr { .. })))
        });
        return pair && called && takes_args(ix, f, 4, true);
    }
    pair && matches_arity(ix, f, 4)
        && steps.iter().any(|s| {
            // Control Flow Guard: the target is loaded first and called through the guard.
            if ix.isa == (Isa::X86_64 { win64: true }) {
                return matches!(
                    s.op,
                    Op::Load {
                        offset: 40,
                        size: 8,
                        ..
                    }
                );
            }
            if !matches!(s.native, Native::X86(Mnemonic::Call)) || !matches!(s.op, Op::Other) {
                return false;
            }
            let Some(bytes) = ix.image.read(s.at, s.len as usize) else {
                return false;
            };
            let i = Decoder::new(64, bytes, DecoderOptions::NONE).decode();
            i.op0_kind() == OpKind::Memory
                && i.memory_base() != Register::RIP
                && i.memory_displacement64() == 40
        })
}

fn closure<'a>(ix: &'a Index<'a>, table: usize) -> Option<(Func<'a>, Layout)> {
    // The vtable holds drop, size, alignment, call_once, call_mut and call.
    let word = |n| ix.image.read_usize(table.checked_add(n)?);
    let layout = match word(8)? {
        0x2f0 => Layout::Original,
        0x320 => Layout::Expanded,
        0x318 => Layout::Split,
        _ => return None,
    };
    if word(16)? != 8 || word(32)? != word(40)? {
        return None;
    }
    let f = ix.func(word(40)?).ok()?;
    let steps = f.steps();
    let capture = ix.isa.slot_arg(0)?;
    let saved = steps.iter().take(32).find_map(|s| match s.op {
        Op::Move { dst, src } if src == capture => Some(dst),
        _ => None,
    })?;
    // Two consecutive SmolStr fields (the element key and emoji label) use
    // the Arc tag. The same closure separately reads the message snowflake.
    let reads = |offset| {
        steps.iter().any(|s| match s.op {
            Op::CmpMem {
                base,
                offset: o,
                size: 1,
                value: 25,
            } => base == saved && o == offset,
            // arm64 loads the tag first.
            Op::Load {
                base,
                offset: o,
                size: 1,
                ..
            } => ix.isa == Isa::Aarch64 && base == saved && o == offset,
            _ => false,
        })
    };
    let message = steps.iter().any(|s| {
        matches!(s.op,
        Op::Load { base, offset, size: 8, .. } if base == saved && offset == layout.message() as isize)
    });
    (reads(layout.key() as isize)
        && reads((layout.key() + 24) as isize)
        && message
        && takes_args(ix, &f, 4, true))
    .then_some((f, layout))
}

/// The calls of `f` without the block copies, which Windows builds call directly.
fn own_calls(ix: &Index<'_>, f: &Func<'_>) -> Vec<usize> {
    let mut calls = f.calls();
    calls.retain(|&at| !ix.is_block_copy(at));
    calls
}

fn contents(ix: &Index<'_>, f: &Func<'_>, child: usize, layout: Layout) -> Option<usize> {
    let calls = own_calls(ix, f);
    // A run of decorations, emoji and count, another run, the outer wrapper,
    // then a final run. The same vector consumer handles all three runs.
    let [.., before, inner, after, _, _, wrap, last, _] = calls.as_slice() else {
        return None;
    };
    if before != after || before != last || *wrap != child {
        return None;
    }
    let row = ix.func(*inner).ok()?;
    let parts = own_calls(ix, &row);
    let [_, emoji, count, alternative, _, _, nested, append] = parts.as_slice() else {
        return None;
    };
    if *append != child || emoji != count || emoji != alternative || emoji != nested {
        return None;
    }
    let state = row
        .head(16)
        .iter()
        .any(|s| matches!(s.op,Op::Load{base,offset,size:8,..} if Some(base)==ix.isa.arg(1) && layout.parts_state().is_some_and(|at| offset == at as isize)));
    (state && matches_arity(ix, &row, 2) && matches_arity(ix, f, 3)).then_some(*inner)
}

/// Whether `row` takes the row and its parts alone. On arm64 it may take the avatar's size in `s0`
/// besides, and loads floats before its first call, which [`takes_args`] cannot tell from reads
/// of a further argument.
fn takes_row(ix: &Index<'_>, row: &Func<'_>) -> bool {
    if ix.isa != Isa::Aarch64 {
        return matches_arity(ix, row, 2);
    }
    let head = row.head(48);
    let uses = |n: usize| {
        let Some(reg) = ix.isa.arg(n) else {
            return false;
        };
        head.iter()
            .take_while(|s| !matches!(s.op, Op::Call(_)) && s.writes & (1 << reg) == 0)
            .any(|s| match s.op {
                Op::Move { src, .. } => src == reg,
                Op::Load { base, .. } | Op::LoadPair { base, .. } | Op::Offset { base, .. } => {
                    base == reg
                }
                Op::Store { value, base, .. } => base == reg || value == Value::Reg(reg),
                Op::StorePair { values, base, .. } => base == reg || values.contains(&reg),
                _ => false,
            })
    };
    uses(0) && uses(1) && !(2..8).any(uses)
}

/// [`contents`] for [`Layout::Split`]: `button(message, &capture, &parts)` makes the row's box, has
/// it filled by the function returned here, puts it in the button and ends with a run of
/// decorations. The row is filled between two such runs of its own.
fn split_contents(ix: &Index<'_>, f: &Func<'_>, child: usize) -> Option<usize> {
    let calls = own_calls(ix, f);
    let inner = calls.windows(3).find_map(|w| {
        let [inner, wrap, run] = *w else { return None };
        (wrap == child && run != child).then_some((inner, run))
    });
    let (inner, run) = inner?;
    let row = ix.func(inner).ok()?;
    let runs = row.calls().iter().filter(|&&call| call == run).count();
    (runs == 2 && takes_row(ix, &row) && takes_args(ix, f, 3, false)).then_some(inner)
}

/// [`contents`] on arm64, where the button has a function of its own in every layout: the one
/// callee that reads the capture out of its parts, between two runs of decorations.
fn parts_contents(ix: &Index<'_>, f: &Func<'_>, child: usize, layout: Layout) -> Option<usize> {
    let state = layout.parts_state()? as isize;
    let parts = ix.isa.arg(1)?;
    let calls = f.calls();
    let found: Vec<usize> = calls
        .windows(2)
        .filter_map(|w| {
            let [inner, run] = *w else { return None };
            let row = ix.func(inner).ok()?;
            let reads = row.head(16).iter().any(|s| {
                matches!(s.op, Op::Load { base, offset, size: 8, .. }
                    if base == parts && offset == state)
            });
            (reads
                && row.calls().contains(&child)
                && calls.iter().filter(|&&call| call == run).count() == 3
                && takes_row(ix, &row))
            .then_some(inner)
        })
        .collect();
    (calls.contains(&child) && takes_args(ix, f, 3, false))
        .then(|| only(found, "reaction contents").ok())?
}

/// Find the image node through the same push used by reaction emoji. A different
/// widget supplies the square, roundable constructor. Verify the whole leaf size
/// again in its boxing helper; matching a shape setter alone is not sufficient.
fn node_image(
    ix: &Index<'_>,
    svg: &header::NodeSvg,
    layout: Layout,
    rva: &dyn Fn(usize) -> usize,
) -> Found<NodeImage> {
    let calls = ix.func(svg.new)?.calls();
    let [string] = calls.as_slice() else {
        return Err("node string constructor changed".into());
    };
    let candidates = ix.literal(b"reaction-emoji").filter(|f| {
        // Forum upsells also use that name. The actual reaction widget
        // distinguishes normal reactions from bursts in the same function.
        let loads = f.loads();
        let has = |s: &[u8]| {
            loads
                .iter()
                .any(|&at| ix.image.read(at, s.len()) == Some(s))
        };
        // They are apart since the button has its own function.
        layout == Layout::Split || (has(b"burst") && has(b"normal"))
    });
    let (node, leaf) = ix
        .isa
        .arg(0)
        .zip(ix.isa.arg(1))
        .ok_or("no argument registers")?;
    let called: Vec<usize> = candidates.iter().flat_map(|f| f.calls()).collect();
    let is_new = |at: usize| ix.func(at).is_ok_and(|new| square_image(ix, &new, layout));
    let is_push = |at: usize| pushes_image(ix, at, node, leaf, layout);
    // Whoever makes that image hands it over in the next call, a copy of the struct aside. The
    // reaction widget calls the one or the other itself.
    let pairs_of = |at: usize| -> Vec<(usize, usize)> {
        let Ok(f) = ix.func(at) else {
            return Vec::new();
        };
        f.callers()
            .iter()
            .flat_map(|caller| {
                own_calls(ix, caller)
                    .windows(2)
                    .map(|w| (w[0], w[1]))
                    .collect::<Vec<_>>()
            })
            .filter(|&(new, push)| (new == at || push == at) && is_new(new) && is_push(push))
            .collect()
    };
    let mut pairs: Vec<(usize, usize)> = called
        .into_iter()
        .filter(|&at| is_new(at) || is_push(at))
        .flat_map(pairs_of)
        .collect();
    pairs.sort_unstable();
    pairs.dedup();
    // The compiler may keep several equal copies of the push, but there is one image.
    let &(new, push) = pairs.first().ok_or("no square image node and push")?;
    if pairs.iter().any(|&(other, _)| other != new) {
        return Err("several square image nodes".into());
    }
    Ok(NodeImage {
        string: rva(*string),
        new: rva(new),
        push: rva(push),
    })
}

/// `push(node, &mut leaf) -> node`: boxes the leaf and appends it.
fn pushes_image(ix: &Index<'_>, push: usize, node: Reg, leaf: Reg, layout: Layout) -> bool {
    let Ok(p) = ix.func(push) else { return false };
    if p.size() > 192 {
        return false;
    }
    let callees = p.calls();
    // arm64 lists the landing pad's calls too.
    let boxed = match callees.as_slice() {
        [boxed, _] => boxed,
        [boxed, _, ..] if ix.isa == Isa::Aarch64 => boxed,
        _ => return false,
    };
    let Ok(boxed) = ix.func(*boxed) else {
        return false;
    };
    // The push forwards the second argument untouched to the boxing
    // helper. It is not read before that call, unlike matches_arity's case.
    let head = p.head(12);
    let Some(first) = head.iter().position(|s| matches!(s.op, Op::Call(_))) else {
        return false;
    };
    // arm64's copy of the leaf is longer.
    boxed.size() <= if ix.isa == Isa::Aarch64 { 320 } else { 256 }
        && boxes_image(ix.isa, &boxed.steps(), layout.image_bytes())
        && head[..first].iter().all(|s| s.writes & (1 << leaf) == 0)
        && matches!(head[first].op, Op::Call(target) if target == boxed.start)
        && head[..first]
            .iter()
            .any(|s| matches!(s.op, Op::Move { src, .. } if src == node))
}

fn boxes_image(isa: Isa, steps: &[Step], bytes: usize) -> bool {
    let len = isa.arg(2);
    let arm64 = isa == Isa::Aarch64;
    let imm = |n, reg: &dyn Fn(Reg) -> bool| {
        steps
            .iter()
            .any(|s| matches!(s.op, Op::Imm { reg: to, value } if value == n && reg(to)))
    };
    // arm64 copies the leaf in place, sixteen bytes at a time, and has the tag in a register.
    (arm64 || imm(bytes as u64, &|reg| Some(reg) == len))
        && imm((bytes + 16) as u64, &|_| true)
        && (arm64 && imm(7, &|_| true)
            || steps.iter().any(|s| {
                matches!(
                    s.op,
                    Op::Store {
                        value: Value::Imm(7),
                        offset: 0,
                        size: 4,
                        ..
                    }
                )
            }))
}

fn square_image(ix: &Index<'_>, f: &Func<'_>, layout: Layout) -> bool {
    if f.size() > 192 {
        return false;
    }
    let steps = f.steps();
    if ix.isa == Isa::Aarch64 {
        return square_image_arm64(ix, f, &steps, layout);
    }
    // On Win64 the float takes the third argument's place, so the flag is the fourth.
    let win64 = ix.isa == (Isa::X86_64 { win64: true });
    let Some(shape) = ix.isa.arg(if win64 { 3 } else { 2 }) else {
        return false;
    };
    // Win64 needs its first argument's register for the text, so it writes through rax.
    let out = if win64 { 0 } else { 7 };
    let (round, tail, tail_size) = match layout {
        Layout::Original => (0x97, 0x9c, 4),
        Layout::Expanded | Layout::Split => (0x99, 0x9c, 8),
    };
    let flag = steps.iter().any(|s| {
        matches!(
            s.op,
            Op::Store {
                value: Value::Reg(value),
                base,
                offset,
                size: 1
            } if value == shape && base == out && offset == round
        )
    });
    let end = steps.iter().any(|s| {
        matches!(
            s.op,
            Op::Store {
                value: Value::Imm(0),
                base,
                offset,
                size
            } if base == out && offset == tail && size == tail_size
        )
    });
    if !flag || !end || !matches_arity(ix, f, 3) || !f.calls().is_empty() {
        return false;
    }
    let Some(bytes) = ix.image.read(f.start, f.size()) else {
        return false;
    };
    let (out, side) = if win64 {
        (Register::RAX, Register::XMM2)
    } else {
        (Register::RDI, Register::XMM0)
    };
    square_fields(bytes, layout.image_bytes(), out, side)
}

/// [`square_image`] on arm64: `new(&url, side: s0, round: w1) -> leaf in x8`.
fn square_image_arm64(ix: &Index<'_>, f: &Func<'_>, steps: &[Step], layout: Layout) -> bool {
    /// The leaf's address as a result register.
    const OUT: Reg = 8;
    /// `stp s0, s0, [x8, #0x88]`: one side for both axes.
    const SIDES: u32 = 0x2D11_0100;
    let (Some(shape), Some(zero)) = (ix.isa.arg(1), ix.isa.zero()) else {
        return false;
    };
    let word = |s: &Step| {
        let bytes = ix.image.read(s.at, 4)?;
        Some(u32::from_le_bytes(bytes.try_into().ok()?))
    };
    let mut flag = false;
    let mut end = false;
    let mut sides = false;
    for s in steps {
        sides |= word(s) == Some(SIDES);
        if let Op::Store {
            value,
            base: OUT,
            offset,
            size,
        } = s.op
        {
            // Nothing past the last field there is room for.
            if offset < 0 || offset as usize + usize::from(size) > layout.image_bytes() {
                return false;
            }
            flag |= value == Value::Reg(shape) && offset == 0x99 && size == 1;
            let none = value == Value::Imm(0) || value == Value::Reg(zero);
            end |= none && offset == 0x9c && size == 8;
        }
    }
    flag && end && sides && layout != Layout::Original && f.calls().is_empty()
}

fn square_fields(bytes: &[u8], capacity: usize, out: Register, side: Register) -> bool {
    let mut decoder = Decoder::new(64, bytes, DecoderOptions::NONE);
    let mut sides = Vec::new();
    for i in decoder.iter() {
        if i.is_invalid() || i.mnemonic() == Mnemonic::Call {
            return false;
        }
        if i.op0_kind() != OpKind::Memory {
            continue;
        }
        // The leaf is built in our buffer. No indexed writes, and no extension
        // of the constructor past the last field we have room for.
        let end = i
            .memory_displacement64()
            .checked_add(i.memory_size().size() as u64);
        if i.memory_base() != out
            || i.memory_index() != Register::None
            || end.is_none_or(|end| end > capacity as u64)
        {
            return false;
        }
        if i.mnemonic() == Mnemonic::Movss && i.op1_register() == side {
            sides.push(i.memory_displacement64());
        }
    }
    sides == [0x88, 0x8c]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_arm64_leaf_needs_its_side_shape_and_end() {
        // Synthetic stores into the result, not client code.
        const SIDES: u32 = 0x2D11_0100; // stp s0, s0, [x8, #0x88]
        const ROUND: u32 = 0x3902_6501; // strb w1, [x8, #0x99]
        const END: u32 = 0xF809_C11F; // stur xzr, [x8, #0x9c]
        const FAR: u32 = 0xF900_591F; // str xzr, [x8, #0xb0]
        const RET: u32 = 0xD65F_03C0;
        let square = |words: &[u32], layout| {
            crate::index::test_image::arm64(words, |ix| {
                let f = ix.func(crate::index::test_image::BASE).unwrap();
                square_image(ix, &f, layout)
            })
        };
        for layout in [Layout::Expanded, Layout::Split] {
            assert!(square(&[SIDES, ROUND, END, RET], layout));
            assert!(!square(&[ROUND, END, RET], layout));
            assert!(!square(&[SIDES, END, RET], layout));
            assert!(!square(&[SIDES, ROUND, RET], layout));
            assert!(
                !square(&[SIDES, ROUND, END, FAR, RET], layout),
                "past the leaf"
            );
        }
    }

    #[test]
    fn a_leaf_needs_one_side_for_both_axes_and_must_fit() {
        // Synthetic movss stores into the output buffer, not client code.
        let store = |src: u8, at: u32| {
            let mut bytes = vec![0xf3, 0x0f, 0x11, 0x87 | (src << 3)];
            bytes.extend(at.to_le_bytes());
            bytes
        };
        for layout in [Layout::Original, Layout::Expanded, Layout::Split] {
            let cap = layout.image_bytes();
            let width = store(0, 0x88);
            let mut square = [width.clone(), store(0, 0x8c)].concat();
            assert!(square_fields(&square, cap, Register::RDI, Register::XMM0));
            assert!(!square_fields(
                &[width, store(1, 0x8c)].concat(),
                cap,
                Register::RDI,
                Register::XMM0
            ));
            square.extend(store(1, cap as u32 - 2));
            assert!(!square_fields(&square, cap, Register::RDI, Register::XMM0));
        }
    }
}

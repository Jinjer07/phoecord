//! The user panel's height as the client keeps it, for the room the channel list and the server
//! list leave under them (x86-64 and arm64).
//!
//! The panel stack (`user-panels-host`, [`crate::locate::user_panel`]) floats over the foot of
//! the sidebar. The sidebar's `#channels` box is padded by a height kept in an
//! `Rc<Cell<Pixels>>` that the root view and the panel's view share. The client does not measure
//! the stack for it: it measures the `user-panels` card inside, and what lies above the card in
//! the stack is a number the panel's render works out itself. On each render it refills an
//! `Rc<RefCell<_>>` with, among others, a clone of the shared height and that extra; the
//! handler of the card's bounds then sets `height = bounds.height / scale + extra`.
//!
//! So whatever else is put into the stack has to be added to `extra` (and to the height, since
//! the handler runs only when the card's own bounds change). This reads where both are from the
//! refill itself, which the render inlines:
//!
//! ```text
//! mov  rax, [args + shared]      ; the shared height's Rc
//! inc  [rax]
//! mov  [t], rax
//! lea  rcx, [KEY] ; call SCALE   ; the zoom, a thread local
//! mov  rax, [stack argument]     ; &Rc<RefCell<State>>
//! divss xmm2, xmm0
//! movss [s + e], xmm2            ; State::extra
//! mov  [s + h], t                ; State::height
//! mov  rax, [rax]
//! cmp  [rax + 10h], 0            ; borrow_mut
//! mov  [rax + 10h], -1
//! lea  rcx, [rax + 18h]
//! lea  rsi, [s] ; mov ecx, n ; rep movsq
//! ```
//!
//! That is the Windows code, its locals behind `rbp`. The Linux builds (2.0.101989 to 2.0.102198)
//! have the same refill with the locals behind `rsp`, the key in `rdi`, and the state's pointer
//! come in a register, which the render keeps in a local ([`given`]).
//!
//! The macOS arm64 builds (Stable 2.0.102170, Canary 2.0.102275) have it too, with the locals
//! behind `sp` and the state's value written by `stur`s ([`arm64`]):
//!
//! ```text
//! ldr  x24, [sp, #args]           ; the render's first argument, kept
//! ldr  x8, [x24, #78h]!           ; the shared height's Rc
//! ldr  x9, [x8]; adds; str x9, [x8]
//! str  x8, [sp, #t]
//! adrp x0, KEY; add x0, x0, #k; bl SCALE
//! ldr  s1, [sp, #..]; fdiv s0, s1, s0
//! ldr  x9, [sp, #t]; str x9, [sp, #h]
//! str  s0, [sp, #e]
//! ldr  x8, [sp, #state]; ldr x23, [x8]
//! ldr  x8, [x23, #10h]; cbnz x8   ; borrow_mut
//! mov  x8, #-1; str x8, [x23, #10h]
//! add  x0, x23, #18h; bl DROP
//! ...; ldr x8, [sp, #e]; stur x8, [x23, #extra]
//! ```

use iced_x86::{Decoder, DecoderOptions, Instruction, Mnemonic, OpKind, Register};

use crate::{
    Found,
    index::{Index, Isa},
};

/// Where the panel's render keeps the height above.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PanelHeight {
    /// The render's argument, not counting the return slot, that points at the state's `Rc`,
    /// from 1. Where the render gives a UI node back ([`panel_height_of_node`]) it has no return
    /// slot, and its first argument is 1.
    pub state_arg: usize,
    /// In the state's `RcBox`: the `f32` added to the card's own height, in unzoomed pixels.
    pub extra: usize,
    /// In the state's `RcBox`: the shared height's `Rc` (its `f32` at [`HEIGHT`]).
    pub height: usize,
    /// The same `Rc` in the struct the render's first argument points at, for the runtime to
    /// compare.
    pub shared: usize,
    /// `LocalKey<Cell<f32>>::get`, which returns Discord's zoom when given [`Self::scale_key`].
    pub scale: usize,
    pub scale_key: usize,
}

/// The value in the shared height's `RcBox`, after the two counts.
pub const HEIGHT: usize = 0x10;
/// The borrow flag in the state's `RcBox`, after the two counts.
pub const BORROW: usize = 0x10;
/// The state itself, after the flag.
const VALUE: usize = 0x18;
/// How many instructions before the borrow the refill's values are made in, and after it the copy.
const BEFORE: usize = 60;
const AFTER: usize = 30;
/// The size of `LocalKey::get` at most.
const SCALE_SIZE: usize = 0x40;

/// [`PanelHeight`] in the panel render at `render` (`user_panel::UserPanel::render`).
pub fn panel_height(ix: &Index<'_>, render: usize) -> Found<PanelHeight> {
    read_render(ix, render, false)
}

/// [`panel_height`] in a render that gives a UI node back and takes no return slot (Canary
/// 2.0.102293 on, x86-64): its first argument holds the shared height's `Rc`, and the state may
/// come in an argument register, which Windows spills to the frame.
pub fn panel_height_of_node(ix: &Index<'_>, render: usize) -> Found<PanelHeight> {
    read_render(ix, render, true)
}

fn read_render(ix: &Index<'_>, render: usize, node: bool) -> Found<PanelHeight> {
    let win64 = match ix.isa {
        Isa::X86_64 { win64 } => win64,
        Isa::Aarch64 => return arm64::panel_height(ix, render),
        Isa::Thumb2 => return Err("read on x86-64 and arm64 only".to_owned()),
    };
    let func = ix.func(render)?;
    let code = decode(ix, func.start, func.end);
    // The Linux builds call through slots, whose targets the index knows.
    let calls = func.calls_at();
    let through = |site: usize| calls.iter().find(|c| c.0 == site).map(|c| c.1);
    let found = refill(&code, win64, node, through)?;
    // The scale's getter: short, and it returns the `f32` it read.
    let getter = decode(ix, found.scale, found.scale + SCALE_SIZE);
    let ret = getter
        .iter()
        .position(|i| i.mnemonic() == Mnemonic::Ret)
        .ok_or("the scale's getter does not return")?;
    if !getter[..ret].iter().any(|i| {
        i.mnemonic() == Mnemonic::Movss
            && i.op0_register() == Register::XMM0
            && i.op1_kind() == OpKind::Memory
            && i.memory_base() == Register::RAX
            && i.memory_displacement64() == 0
    }) {
        return Err("the scale's getter returns no float".to_owned());
    }
    Ok(found)
}

fn decode(ix: &Index<'_>, start: usize, end: usize) -> Vec<Instruction> {
    let Some(bytes) = ix.image.read(start, end.saturating_sub(start)) else {
        return Vec::new();
    };
    Decoder::with_ip(64, bytes, start as u64, DecoderOptions::NONE)
        .into_iter()
        .take_while(|i| !i.is_invalid())
        .collect()
}

/// `(base, displacement)` of a plain `[base + displacement]` operand.
fn mem(i: &Instruction) -> Option<(Register, i64)> {
    (i.memory_index() == Register::None
        && i.memory_base() != Register::None
        && !i.is_ip_rel_memory_operand())
    .then(|| (i.memory_base(), i.memory_displacement64() as i64))
}

/// `mov reg, [base + d]`, 8 bytes: `(reg, base, d)`.
fn load(i: &Instruction) -> Option<(Register, Register, i64)> {
    (i.mnemonic() == Mnemonic::Mov
        && i.op0_kind() == OpKind::Register
        && i.op0_register().is_gpr64()
        && i.op1_kind() == OpKind::Memory)
        .then(|| mem(i))
        .flatten()
        .map(|(base, d)| (i.op0_register(), base, d))
}

/// `mov [base + d], reg`, 8 bytes: `(base, d, reg)`.
fn store(i: &Instruction) -> Option<(Register, i64, Register)> {
    (i.mnemonic() == Mnemonic::Mov
        && i.op0_kind() == OpKind::Memory
        && i.op1_kind() == OpKind::Register
        && i.op1_register().is_gpr64())
    .then(|| mem(i))
    .flatten()
    .map(|(base, d)| (base, d, i.op1_register()))
}

/// `lea reg, [base + d]`: `(reg, base, d)`.
fn lea(i: &Instruction) -> Option<(Register, Register, i64)> {
    (i.mnemonic() == Mnemonic::Lea)
        .then(|| mem(i))
        .flatten()
        .map(|(base, d)| (i.op0_register(), base, d))
}

/// `movss [base + d], xmm`: `(base, d, xmm)`.
fn store_float(i: &Instruction) -> Option<(Register, i64, Register)> {
    (i.mnemonic() == Mnemonic::Movss && i.op0_kind() == OpKind::Memory)
        .then(|| mem(i))
        .flatten()
        .map(|(base, d)| (base, d, i.op1_register()))
}

/// The last instruction of `code` that writes `reg` as its first operand.
fn last_write(code: &[Instruction], reg: Register) -> Option<usize> {
    code.iter().rposition(|i| {
        i.op0_kind() == OpKind::Register
            && i.op0_register().full_register() == reg.full_register()
            && !matches!(
                i.mnemonic(),
                Mnemonic::Cmp | Mnemonic::Test | Mnemonic::Ucomiss
            )
    })
}

/// `reg` moved on by a constant, `lea reg, [base + d]` or `add reg, d`: `(base, d)`.
fn moved_on(i: &Instruction) -> Option<(Register, i64)> {
    let add = i.mnemonic() == Mnemonic::Add
        && i.op0_kind() == OpKind::Register
        && i.op0_register().is_gpr64();
    match lea(i) {
        Some((_, base, d)) => Some((base, d)),
        None if add => Some((i.op0_register(), i.try_immediate(1).ok()? as i64)),
        None => None,
    }
}

/// The register the render addresses its locals by and how far that is from the stack pointer at
/// entry.
fn locals(code: &[Instruction], win64: bool) -> Found<(Register, i64)> {
    if win64 {
        let frame = frame(code).ok_or("the render's frame is not read")?;
        return Ok((Register::RBP, frame));
    }
    // Pushes and `sub rsp, n`, a page at a time with a store to each.
    let (mut sp, mut body) = (0i64, 0);
    for i in code {
        let probe = i.mnemonic() == Mnemonic::Mov
            && i.op1_kind() == OpKind::Immediate32to64
            && mem(i) == Some((Register::RSP, 0));
        match i.mnemonic() {
            Mnemonic::Push => sp -= 8,
            Mnemonic::Sub if i.op0_register() == Register::RSP => {
                sp -= i
                    .try_immediate(1)
                    .map_err(|_| "the render's frame is not read")? as i64;
            }
            _ if probe => {}
            _ => break,
        }
        body += 1;
    }
    // One `[rsp + d]` is one local only while the stack pointer stays.
    let moves = code[body..].iter().any(|i| {
        i.mnemonic() == Mnemonic::Push
            || i.mnemonic() == Mnemonic::Sub && i.op0_register() == Register::RSP
    });
    if moves {
        return Err("the render moves its stack pointer past its opening".to_owned());
    }
    Ok((Register::RSP, sp))
}

/// System V's integer argument registers, the return slot's first.
const ARGS: [Register; 6] = [
    Register::RDI,
    Register::RSI,
    Register::RDX,
    Register::RCX,
    Register::R8,
    Register::R9,
];

/// Which argument of a System V function waits in its local at `[rsp + slot]`: the local is
/// written once, from a register a call keeps, itself set once from an argument register before
/// anything changes that.
fn given(code: &[Instruction], slot: i64) -> Option<usize> {
    let mut writes = code.iter().enumerate().filter(|(_, i)| {
        i.op0_kind() == OpKind::Memory
            && !matches!(i.mnemonic(), Mnemonic::Cmp | Mnemonic::Test)
            && mem(i).is_some_and(|(base, d)| {
                base == Register::RSP
                    && d < slot + 8
                    && slot < d + (i.memory_size().size() as i64).max(1)
            })
    });
    let (at, write) = writes.next()?;
    if writes.next().is_some() {
        return None;
    }
    let (_, d, reg) = store(write)?;
    let kept = [
        Register::RBX,
        Register::RBP,
        Register::R12,
        Register::R13,
        Register::R14,
        Register::R15,
    ];
    if d != slot || !kept.contains(&reg) {
        return None;
    }
    let from = last_write(&code[..at], reg)?;
    let set = &code[from];
    if set.mnemonic() != Mnemonic::Mov || set.op1_kind() != OpKind::Register {
        return None;
    }
    let arg = ARGS.iter().position(|&arg| arg == set.op1_register())?;
    let untouched = last_write(&code[..from], ARGS[arg]).is_none()
        && code[..from].iter().all(|i| i.mnemonic() != Mnemonic::Call);
    untouched.then_some(arg)
}

/// Which argument of a render of nodes, from 1 (no return slot), holds the state: a stack argument
/// (`argument` from the stack pointer at entry), or on Windows a register the prologue spills to
/// `[rbp + kept]` before any call, or on System V what [`given`] says.
fn node_arg(
    code: &[Instruction],
    win64: bool,
    local_base: Register,
    kept: i64,
    argument: i64,
) -> Option<usize> {
    const WIN64_ARGS: [Register; 4] = [Register::RCX, Register::RDX, Register::R8, Register::R9];
    if !win64 {
        return given(code, kept).map(|arg| arg + 1);
    }
    if argument >= 0x28 && argument % 8 == 0 && argument < 0x28 + 4 * 8 {
        return Some(5 + ((argument - 0x28) / 8) as usize);
    }
    // The one store to that local, early, of an argument register nothing wrote before.
    let mut spills = code
        .iter()
        .enumerate()
        .filter(|(_, i)| store(i).is_some_and(|(base, d, _)| base == local_base && d == kept));
    let (at, spill) = spills.next()?;
    if spills.next().is_some() || at >= 60 {
        return None;
    }
    let (_, _, reg) = store(spill)?;
    let arg = WIN64_ARGS.iter().position(|&r| r == reg)?;
    last_write(&code[..at], reg).is_none().then_some(arg + 1)
}

/// How far `[rbp + d]` is from the stack pointer at entry, less `d`, read off the prologue:
/// pushes, `sub rsp, n` (or `mov eax, n; call __chkstk; sub rsp, rax`), `lea rbp, [rsp + m]`.
fn frame(code: &[Instruction]) -> Option<i64> {
    let (mut sp, mut probe) = (0i64, None);
    for i in code.iter().take(20) {
        match i.mnemonic() {
            Mnemonic::Push => sp -= 8,
            Mnemonic::Mov
                if i.op0_register() == Register::EAX && i.op1_kind() == OpKind::Immediate32 =>
            {
                probe = Some(i64::from(i.immediate32()));
            }
            Mnemonic::Sub if i.op0_register() == Register::RSP => {
                sp -= if i.op1_kind() == OpKind::Register {
                    probe?
                } else {
                    i.immediate(1) as i64
                };
            }
            Mnemonic::Lea if i.op0_register() == Register::RBP => {
                return lea(i)
                    .filter(|&(_, base, _)| base == Register::RSP)
                    .map(|(_, _, d)| sp + d);
            }
            _ => {}
        }
    }
    None
}

/// The refill in the render's `code`, as the module docs show it.
/// `through` is what the call at an address reaches when it goes through a slot.
fn refill(
    code: &[Instruction],
    win64: bool,
    node: bool,
    through: impl Fn(usize) -> Option<usize>,
) -> Found<PanelHeight> {
    let (local_base, frame) = locals(code, win64)?;
    // `borrow_mut`: the flag tested, then set to -1.
    let borrows: Vec<(usize, Register)> = code
        .iter()
        .enumerate()
        .filter(|(_, i)| {
            i.mnemonic() == Mnemonic::Mov
                && i.op0_kind() == OpKind::Memory
                && i.op1_kind() == OpKind::Immediate32to64
                && i.immediate(1) == u64::MAX
        })
        .filter_map(|(at, i)| {
            mem(i)
                .filter(|&(_, d)| d == BORROW as i64)
                .map(|(b, _)| (at, b))
        })
        .collect();
    let [(at, state)] = borrows[..] else {
        return Err(format!("{} borrows in the render, not 1", borrows.len()));
    };
    let before = &code[at.saturating_sub(BEFORE)..at];
    let after = &code[at..code.len().min(at + AFTER)];

    // The state: `mov r, [stack argument]; mov r, [r]`.
    let deref = last_write(before, state).ok_or("the borrowed state is not loaded")?;
    let (_, holder, 0) = load(&before[deref]).ok_or("the borrowed state is not a pointer")? else {
        return Err("the borrowed state is not what the argument points at".to_owned());
    };
    let kept = last_write(&before[..deref], holder)
        .and_then(|i| load(&before[i]))
        .filter(|&(_, base, _)| base == local_base)
        .map(|(_, _, d)| d)
        .ok_or("the state's pointer is not on the stack")?;
    let argument = kept + frame;
    let state_arg = if node {
        node_arg(code, win64, local_base, kept, argument)
            .ok_or_else(|| format!("the state is not an argument ({argument:#x})"))?
    } else if win64 {
        // Win64: the return address and 32 bytes of home space, then the fifth argument, which is
        // the fourth after the return slot.
        if argument < 0x28 || argument % 8 != 0 || argument >= 0x28 + 4 * 8 {
            return Err(format!("the state is not a stack argument ({argument:#x})"));
        }
        4 + ((argument - 0x28) / 8) as usize
    } else {
        given(code, kept)
            .filter(|&arg| arg != 0)
            .ok_or_else(|| format!("the state is not an argument ({argument:#x})"))?
    };

    // The copy over the state's value: its source and length.
    if !after
        .iter()
        .any(|i| lea(i).is_some_and(|(_, base, d)| base == state && d == VALUE as i64))
    {
        return Err("the state's value is not taken after the borrow".to_owned());
    }
    let copy = after
        .iter()
        .position(|i| i.mnemonic() == Mnemonic::Movsq && i.has_rep_prefix())
        .ok_or("the state is not refilled by a copy")?;
    let source = last_write(&after[..copy], Register::RSI)
        .and_then(|i| lea(&after[i]))
        .filter(|&(_, base, _)| base == local_base)
        .map(|(_, _, d)| d)
        .ok_or("the refill's source is not a local")?;
    let length = last_write(&after[..copy], Register::RCX)
        .filter(|&i| {
            after[i].mnemonic() == Mnemonic::Mov && after[i].op1_kind() == OpKind::Immediate32
        })
        .map(|i| i64::from(after[i].immediate32()) * 8)
        .ok_or("the refill's length is not read")?;
    let local = source..source + length;

    // The one float of it: a length over the scale.
    let floats: Vec<(usize, i64, Register)> = before
        .iter()
        .enumerate()
        .filter_map(|(i, ins)| store_float(ins).map(|(base, d, xmm)| (i, base, d, xmm)))
        .filter(|(_, base, d, _)| *base == local_base && local.contains(d))
        .map(|(i, _, d, xmm)| (i, d, xmm))
        .collect();
    let [(put, extra, xmm)] = floats[..] else {
        return Err(format!("{} floats in the state, not 1", floats.len()));
    };
    let divided = last_write(&before[..put], xmm)
        .filter(|&i| {
            before[i].mnemonic() == Mnemonic::Divss && before[i].op1_register() == Register::XMM0
        })
        .ok_or("the state's float is not divided by the scale")?;
    let call = before[..divided]
        .iter()
        .rposition(|i| i.mnemonic() == Mnemonic::Call)
        .ok_or("the scale is not from a call")?;
    let scale = if before[call].op0_kind() == OpKind::NearBranch64 {
        Some(before[call].near_branch_target() as usize)
    } else {
        through(before[call].ip() as usize)
    }
    .ok_or("the scale is not from a call")?;
    if last_write(&before[call + 1..divided], Register::XMM0).is_some() {
        return Err("the divisor is not the call's result".to_owned());
    }
    let (first, second) = if win64 {
        (Register::RCX, Register::RDX)
    } else {
        (Register::RDI, Register::RSI)
    };
    // The render's first argument after the return slot, or its very first where it has none.
    let kept_arg = if node { first } else { second };
    let key = last_write(&before[..call], first)
        .filter(|&i| before[i].mnemonic() == Mnemonic::Lea && before[i].is_ip_rel_memory_operand())
        .ok_or("the scale's key is not read")?;

    // The shared height: a clone of an `Rc` the first argument's struct holds.
    let args = code
        .iter()
        .take(60)
        .take_while(|i| win64 || i.mnemonic() != Mnemonic::Call)
        .find_map(|i| store(i).filter(|&(b, _, r)| b == local_base && r == kept_arg))
        .map(|(_, d, _)| d)
        .ok_or("the render does not keep its first argument")?;
    let mut heights = Vec::new();
    for (i, ins) in before.iter().enumerate() {
        let Some((base, to, reg)) = store(ins) else {
            continue;
        };
        if base != local_base || !local.contains(&to) {
            continue;
        }
        let args = (local_base, args);
        let Some(field) = cloned_from(&before[..i], reg, args) else {
            continue;
        };
        if read_as_float(code, args, field) {
            heights.push((to, field));
        }
    }
    let [(height, shared)] = heights[..] else {
        return Err(format!(
            "{} shared heights in the state, not 1",
            heights.len()
        ));
    };
    let field = |d: i64| VALUE + (d - source) as usize;
    Ok(PanelHeight {
        state_arg,
        extra: field(extra),
        height: field(height),
        shared: usize::try_from(shared).map_err(|_| "the shared height's field is negative")?,
        scale,
        scale_key: before[key].ip_rel_memory_address() as usize,
    })
}

/// The field of the struct whose address waits in the local `args` (its base and displacement)
/// that `reg` is a clone of at the end of `code`: `mov p, [args]; mov r, [p + field]; inc [r]`, by
/// way of one local.
fn cloned_from(code: &[Instruction], reg: Register, args: (Register, i64)) -> Option<i64> {
    let from = last_write(code, reg)?;
    let (_, base, slot) = load(&code[from])?;
    if base != args.0 {
        return None;
    }
    let kept = code[..from]
        .iter()
        .rposition(|i| store(i).is_some_and(|(b, d, _)| (b, d) == (base, slot)))?;
    let (_, _, rc) = store(&code[kept])?;
    let loaded = last_write(&code[..kept], rc)?;
    let (_, holder, field) = load(&code[loaded])?;
    let counted = code[loaded + 1..kept]
        .iter()
        .any(|i| i.mnemonic() == Mnemonic::Inc && mem(i) == Some((rc, 0)));
    let held = last_write(&code[..loaded], holder).and_then(|i| load(&code[i]))?;
    (counted && (held.1, held.2) == args).then_some(field)
}

/// Whether the render reads `field` of the struct the local `args` points at as an
/// `Rc<Cell<f32>>`: `mov p, [args]; lea a, [p + field]; mov r, [a]; movss xmm, [r + 10h]`.
fn read_as_float(code: &[Instruction], args: (Register, i64), field: i64) -> bool {
    code.iter().enumerate().any(|(at, i)| {
        let float = i.mnemonic() == Mnemonic::Movss && i.op0_kind() == OpKind::Register;
        let Some((rc, _)) = mem(i).filter(|&(_, d)| float && d == HEIGHT as i64) else {
            return false;
        };
        let code = &code[at.saturating_sub(8)..at];
        let Some((loaded, (_, base, d))) =
            last_write(code, rc).and_then(|l| Some((l, load(&code[l])?)))
        else {
            return false;
        };
        // The field's address may be taken first, to be used again.
        let code = &code[..loaded];
        let taken = last_write(code, base).and_then(|l| Some((l, moved_on(&code[l])?)));
        let (code, holder, d) = match taken {
            Some((l, (holder, by))) => (&code[..l], holder, d + by),
            None => (code, base, d),
        };
        d == field
            && last_write(code, holder)
                .and_then(|l| load(&code[l]))
                .is_some_and(|(_, b, slot)| (b, slot) == args)
    })
}

/// The same refill in an arm64 render (macOS). Everything is read from the words themselves: an
/// instruction the decoder does not name is taken to write its destination register.
mod arm64 {
    use super::{BORROW, HEIGHT, PanelHeight, SCALE_SIZE, VALUE};
    use crate::{
        Found,
        arm64::{Insn, decode},
        index::Index,
    };

    /// `sp` as a base, `xzr` as a value.
    const SP: u8 = 31;
    /// How many instructions before the borrow the refill's values are made in, and after it the
    /// state is written in.
    const BEFORE: usize = 60;
    const AFTER: usize = 30;
    /// The opening's length at most: saved pairs, then `sub sp` a page at a time.
    const OPENING: usize = 40;
    /// `ldr s0, [x0]`: what the scale's getter returns.
    const LDR_S0_X0: u32 = 0xBD40_0000;

    /// One instruction: its word, and what the decoder made of it.
    #[derive(Clone, Copy, Debug)]
    pub(super) struct Step {
        pub word: u32,
        pub insn: Insn,
    }

    /// The instructions of `code`, the first at `start`.
    pub(super) fn steps(code: &[u8], start: usize) -> Vec<Step> {
        code.as_chunks::<4>()
            .0
            .iter()
            .enumerate()
            .map(|(i, &w)| {
                let word = u32::from_le_bytes(w);
                let at = start + 4 * i;
                Step {
                    word,
                    insn: decode(word, at),
                }
            })
            .collect()
    }

    fn read(ix: &Index<'_>, start: usize, end: usize) -> Vec<Step> {
        ix.image
            .read(start, end.saturating_sub(start))
            .map(|code| steps(code, start))
            .unwrap_or_default()
    }

    /// [`PanelHeight`] in the arm64 panel render at `render`.
    pub fn panel_height(ix: &Index<'_>, render: usize) -> Found<PanelHeight> {
        let func = ix.func(render)?;
        let found = refill(&read(ix, func.start, func.end))?;
        let getter = read(ix, found.scale, found.scale + SCALE_SIZE);
        let ret = getter
            .iter()
            .position(|s| s.insn == Insn::Ret)
            .ok_or("the scale's getter does not return")?;
        if !getter[..ret].iter().any(|s| s.word == LDR_S0_X0) {
            return Err("the scale's getter returns no float".to_owned());
        }
        Ok(found)
    }

    fn rd(word: u32) -> u8 {
        (word & 31) as u8
    }

    fn rn(word: u32) -> u8 {
        ((word >> 5) & 31) as u8
    }

    /// Whether `s` moves the stack pointer: `sub sp, sp, #n`, `add sp, sp, #n`, or a load or store
    /// that writes its `sp` base back.
    fn moves_sp(s: &Step) -> bool {
        let pair_back = s.word & 0x3A00_0000 == 0x2800_0000 && matches!((s.word >> 23) & 3, 1 | 3);
        s.word & 0xFF80_03FF == 0xD100_03FF
            || matches!(s.insn, Insn::AddImm { rd: SP, rn: SP, .. })
            || matches!(s.insn, Insn::Writeback { rn: SP, .. })
            || pair_back && rn(s.word) == SP
    }

    /// Whether `s` belongs to an opening: registers saved in pairs, the frame pointer set, the
    /// stack pointer moved down and each new page touched (`ldr xzr, [sp]`; macOS Canary
    /// 2.0.102295's node render moves down the rest of the frame with the last touch, `ldr xzr,
    /// [sp], #-n`).
    fn opens(s: &Step) -> bool {
        let pair_store = s.word & 0x3A00_0000 == 0x2800_0000 && (s.word >> 22) & 1 == 0;
        pair_store && rn(s.word) == SP
            || s.word & 0xFF80_03FF == 0xD100_03FF
            || matches!(s.insn, Insn::AddImm { rd: 29, rn: SP, .. })
            || matches!(
                s.insn,
                Insn::Load {
                    rt: SP,
                    rn: SP,
                    offset: 0,
                    ..
                } | Insn::Writeback {
                    rt: SP,
                    rn: SP,
                    load: true,
                    ..
                }
            )
    }

    /// Whether an instruction the decoder left as a word may write the integer register `reg`.
    fn other_writes(word: u32, reg: u8) -> bool {
        // Loads and stores.
        if word & 0x0A00_0000 == 0x0800_0000 {
            let pair = (word >> 27) & 7 == 0b101;
            let exclusive = (word >> 27) & 7 == 0b001;
            let simd = (word >> 26) & 1 == 1;
            let back = pair && matches!((word >> 23) & 3, 1 | 3);
            if back && rn(word) == reg {
                return true;
            }
            if exclusive {
                return rd(word) == reg || ((word >> 16) & 31) as u8 == reg;
            }
            let load = if pair {
                (word >> 22) & 1 == 1
            } else {
                (word >> 22) & 3 != 0
            };
            return load && !simd && (rd(word) == reg || pair && ((word >> 10) & 31) as u8 == reg);
        }
        // Branches and system instructions: only `mrs` writes a register.
        if word & 0x1C00_0000 == 0x1400_0000 {
            return word & 0xFFF0_0000 == 0xD530_0000 && rd(word) == reg;
        }
        // Floating point and SIMD: only a move or conversion to a general register writes one.
        if word & 0x0E00_0000 == 0x0E00_0000 {
            return word & 0x5F20_FC00 == 0x1E20_0000 && rd(word) == reg;
        }
        rd(word) == reg
    }

    /// Whether `s` may write the integer register `reg` (a call: every register it may change).
    fn writes(s: &Step, reg: u8) -> bool {
        match s.insn {
            Insn::Adrp { rd, .. }
            | Insn::Adr { rd, .. }
            | Insn::AddImm { rd, .. }
            | Insn::MovZ { rd, .. }
            | Insn::MovK { rd, .. }
            | Insn::MovN { rd, .. }
            | Insn::Bic { rd, .. }
            | Insn::MovReg { rd, .. }
            | Insn::Cset { rd, .. }
            | Insn::Csinc { rd, .. } => rd == reg,
            Insn::Load { rt, .. } | Insn::LoadReg { rt, .. } | Insn::LdAdd { rt, .. } => rt == reg,
            Insn::Writeback { rt, rn, load, .. } => {
                rn == reg || load && (s.word >> 26) & 1 == 0 && rt == reg
            }
            Insn::Bl { .. } | Insn::Blr { .. } => reg <= 18 || reg == 30,
            Insn::Other(word) => other_writes(word, reg),
            _ => false,
        }
    }

    /// Whether `s` may write the float register `reg` (`s`/`d`/`q` of that number).
    fn writes_float(s: &Step, reg: u8) -> bool {
        let w = s.word;
        let simd_load = w & 0x0A00_0000 == 0x0800_0000
            && (w >> 26) & 1 == 1
            && (w >> 22) & 1 == 1
            && (rd(w) == reg || (w >> 27) & 7 == 0b101 && ((w >> 10) & 31) as u8 == reg);
        let data = w & 0x0E00_0000 == 0x0E00_0000
            && w & 0x1C00_0000 != 0x1400_0000
            && w & 0x0A00_0000 != 0x0800_0000
            && rd(w) == reg;
        let call = matches!(s.insn, Insn::Bl { .. } | Insn::Blr { .. }) && (reg <= 7 || reg >= 16);
        simd_load || data || call
    }

    fn last_write(code: &[Step], reg: u8) -> Option<usize> {
        code.iter().rposition(|s| writes(s, reg))
    }

    /// `(base, from, length)` of the memory `s` stores to, for every integer and SIMD store form.
    fn stored(s: &Step) -> Option<(u8, isize, usize)> {
        if let Insn::Store {
            rn, offset, size, ..
        } = s.insn
        {
            return Some((rn, offset as isize, size));
        }
        let w = s.word;
        let simd = (w >> 26) & 1 == 1;
        let scale = w >> 30;
        // stur and the SIMD str (unsigned offset): a store when bit 22 is clear.
        if w & 0x3B20_0C00 == 0x3800_0000 && (w >> 22) & 1 == 0 {
            let size = if simd && (w >> 23) & 1 == 1 {
                16
            } else {
                1 << scale
            };
            let imm = ((((w >> 12) & 0x1FF) << 23).cast_signed() >> 23) as isize;
            return Some((rn(w), imm, size));
        }
        if w & 0x3B00_0000 == 0x3900_0000 && simd && (w >> 22) & 1 == 0 {
            let size = if (w >> 23) & 1 == 1 { 16 } else { 1 << scale };
            return Some((rn(w), (((w >> 10) & 0xFFF) as usize * size) as isize, size));
        }
        // stp, `[rn, #imm]`, pre- and post-indexed.
        if w & 0x3A00_0000 == 0x2800_0000 && (w >> 22) & 1 == 0 && (w >> 23) & 3 != 0 {
            let size = if simd {
                4 << scale
            } else if scale == 2 {
                8
            } else {
                4
            };
            let imm = ((((w >> 15) & 0x7F) << 25).cast_signed() >> 25) as isize * size as isize;
            let from = if (w >> 23) & 3 == 1 { 0 } else { imm };
            return Some((rn(w), from, 2 * size));
        }
        None
    }

    /// Which argument register (`x0` to `x7`) is in the local at `[sp + slot]` while the render
    /// runs: after the opening the local is written once, from a register set once from that
    /// argument before anything changes it.
    fn given(code: &[Step], opening: usize, slot: usize) -> Option<u8> {
        let mut writes_to = code.iter().enumerate().skip(opening + 1).filter(|(_, s)| {
            stored(s).is_some_and(|(base, from, len)| {
                base == SP && from < slot as isize + 8 && (slot as isize) < from + len as isize
            })
        });
        let (at, write) = writes_to.next()?;
        if writes_to.next().is_some() {
            return None;
        }
        let Insn::Store {
            rt,
            offset,
            size: 8,
            ..
        } = write.insn
        else {
            return None;
        };
        if offset != slot {
            return None;
        }
        let from = last_write(&code[..at], rt)?;
        let Insn::MovReg { rm, wide: true, .. } = code[from].insn else {
            return None;
        };
        let untouched = rm < 8 && last_write(&code[..from], rm).is_none();
        untouched.then_some(rm)
    }

    /// The `sp` local `s` loads `reg` from.
    fn local_load(s: &Step, reg: u8) -> Option<usize> {
        match s.insn {
            Insn::Load {
                rt,
                rn: SP,
                offset,
                size: 8,
            } if rt == reg => Some(offset),
            _ => None,
        }
    }

    /// The single-precision `fdiv`: `(rd, rn, rm)`.
    fn fdiv(word: u32) -> Option<(u8, u8, u8)> {
        (word & 0xFFE0_FC00 == 0x1E20_1800).then(|| (rd(word), rn(word), ((word >> 16) & 31) as u8))
    }

    /// `str s<reg>, [sp, #n]`: `n`.
    fn float_local(word: u32, reg: u8) -> Option<usize> {
        (word & 0xFFC0_0000 == 0xBD00_0000 && rd(word) == reg && rn(word) == SP)
            .then(|| ((word >> 10) & 0xFFF) as usize * 4)
    }

    /// The refill in the render's `code`, as the module docs show it.
    pub(super) fn refill(code: &[Step]) -> Found<PanelHeight> {
        let opening = code
            .iter()
            .take(OPENING)
            .take_while(|s| opens(s))
            .collect::<Vec<_>>()
            .iter()
            .rposition(|s| moves_sp(s))
            .ok_or("the render's frame is not read")?;
        // `borrow_mut`: the flag set to -1, tested just before.
        let borrows: Vec<(usize, u8)> = code
            .windows(2)
            .enumerate()
            .filter_map(|(i, w)| match (w[0].insn, w[1].insn) {
                (
                    Insn::MovN {
                        rd,
                        imm: 0,
                        wide: true,
                    },
                    Insn::Store {
                        rt,
                        rn,
                        offset,
                        size: 8,
                    },
                ) if rt == rd && offset == BORROW => Some((i + 1, rn)),
                _ => None,
            })
            .collect();
        let [(at, state)] = borrows[..] else {
            return Err(format!("{} borrows in the render, not 1", borrows.len()));
        };
        let tested = code[at.saturating_sub(5)..at].iter().any(|s| {
            matches!(s.insn, Insn::Load { rn, offset, size: 8, .. } if rn == state && offset == BORROW)
        });
        if !tested {
            return Err("the borrow's flag is not tested".to_owned());
        }
        let end = code.len().min(at + AFTER);
        if at <= opening || code[opening + 1..end].iter().any(moves_sp) {
            return Err("the render moves its stack pointer past its opening".to_owned());
        }
        let before = &code[at.saturating_sub(BEFORE).max(opening + 1)..at];
        let after = &code[at..end];

        // The state: `ldr h, [sp, #state]; ldr s, [h]`, the local holding an argument.
        let deref = last_write(before, state).ok_or("the borrowed state is not loaded")?;
        let Insn::Load {
            rn: holder,
            offset: 0,
            size: 8,
            ..
        } = before[deref].insn
        else {
            return Err("the borrowed state is not what the argument points at".to_owned());
        };
        let kept = last_write(&before[..deref], holder)
            .and_then(|i| local_load(&before[i], holder))
            .ok_or("the state's pointer is not on the stack")?;
        let state_arg = given(code, opening, kept)
            .filter(|&reg| reg != 0)
            .map(|reg| usize::from(reg) + 1)
            .ok_or_else(|| format!("the state is not an argument ({kept:#x})"))?;
        if !after
            .iter()
            .any(|s| matches!(s.insn, Insn::AddImm { rn, imm, .. } if rn == state && imm == VALUE))
        {
            return Err("the state's value is not taken after the borrow".to_owned());
        }

        // The one float of it: a length over the scale, kept in a local.
        let mut floats = Vec::new();
        for (div, s) in before.iter().enumerate() {
            let Some((d, _, 0)) = fdiv(s.word) else {
                continue;
            };
            let Some(call) = before[..div]
                .iter()
                .rposition(|s| matches!(s.insn, Insn::Bl { .. } | Insn::Blr { .. }))
            else {
                continue;
            };
            if before[call + 1..div].iter().any(|s| writes_float(s, 0)) {
                continue;
            }
            let Some(put) = before[div + 1..]
                .iter()
                .position(|s| float_local(s.word, d).is_some() || writes_float(s, d))
            else {
                continue;
            };
            if let Some(local) = float_local(before[div + 1 + put].word, d) {
                floats.push((call, local));
            }
        }
        let [(call, local)] = floats[..] else {
            return Err(format!("{} floats over the scale, not 1", floats.len()));
        };
        let Insn::Bl { target: scale } = before[call].insn else {
            return Err("the scale is not from a call".to_owned());
        };
        let key = last_write(&before[..call], 0)
            .filter(|&i| i > 0)
            .and_then(|i| match (before[i - 1].insn, before[i].insn) {
                (Insn::Adrp { rd: 0, page }, Insn::AddImm { rd: 0, rn: 0, imm }) => {
                    Some(page + imm)
                }
                _ => None,
            })
            .ok_or("the scale's key is not read")?;
        // Where that local goes in the state.
        let extra = after
            .iter()
            .enumerate()
            .find_map(|(i, s)| {
                let t = match s.insn {
                    Insn::Load { rt, .. } if local_load(s, rt) == Some(local) => rt,
                    _ => return None,
                };
                let put = after[i + 1..]
                    .iter()
                    .position(|s| stored(s).is_some_and(|(b, _, _)| b == state) || writes(s, t))?;
                let s = &after[i + 1 + put];
                let (_, offset, 8) = stored(s)? else {
                    return None;
                };
                let from = match s.insn {
                    Insn::Store { rt, .. } => rt,
                    Insn::Other(w) if w & 0xFFE0_0C00 == 0xF800_0000 => rd(w),
                    _ => return None,
                };
                (from == t).then_some(offset)
            })
            .and_then(|offset| usize::try_from(offset).ok())
            .filter(|&e| e >= VALUE)
            .ok_or("the float is not written into the state")?;
        // The state's value is a copy of the locals below that one.
        let base = local
            .checked_sub(extra - VALUE)
            .ok_or("the state's locals are not read")?;

        // The shared height: a counted clone of an `Rc` in the first argument's struct, read
        // elsewhere as a float.
        let mut heights = Vec::new();
        for (i, s) in before.iter().enumerate() {
            let Insn::Writeback {
                rt: rc,
                rn: args,
                imm,
                load: true,
            } = s.insn
            else {
                continue;
            };
            if (s.word >> 26) & 1 == 1 || imm <= 0 {
                continue;
            }
            let shared = imm.unsigned_abs();
            let Some(held) = last_write(&before[..i], args)
                .and_then(|l| local_load(&before[l], args))
                .filter(|&slot| given(code, opening, slot) == Some(0))
            else {
                continue;
            };
            let next = &before[i + 1..before.len().min(i + 5)];
            let counted = next
                .iter()
                .any(|s| matches!(s.insn, Insn::Load { rn, offset: 0, .. } if rn == rc))
                && next
                    .iter()
                    .any(|s| matches!(s.insn, Insn::Store { rn, offset: 0, .. } if rn == rc));
            if !counted || !read_as_float(code, held, shared) {
                continue;
            }
            for h in moved_locals(&before[i + 1..], rc) {
                // In the copied locals, below the float.
                if (base..local).contains(&h) && (h - base).is_multiple_of(8) {
                    heights.push((h, shared));
                }
            }
        }
        heights.dedup();
        let [(height_local, shared)] = heights[..] else {
            return Err(format!(
                "{} shared heights in the state, not 1",
                heights.len()
            ));
        };
        let height = VALUE + (height_local - base);
        let covered = after.iter().any(|s| {
            stored(s).is_some_and(|(b, from, len)| {
                b == state && from <= height as isize && height as isize + 8 <= from + len as isize
            })
        });
        if !covered {
            return Err("the shared height is not written into the state".to_owned());
        }
        Ok(PanelHeight {
            state_arg,
            extra,
            height,
            shared,
            scale,
            scale_key: key,
        })
    }

    /// The locals `rc` ends up in through `code`: stored there, or loaded back from such a local
    /// and stored again, while the register still holds it.
    fn moved_locals(code: &[Step], rc: u8) -> Vec<usize> {
        let mut locals: Vec<usize> = Vec::new();
        let mut holding = vec![rc];
        for s in code {
            if let Insn::Store {
                rt,
                rn: SP,
                offset,
                size: 8,
            } = s.insn
                && holding.contains(&rt)
            {
                locals.push(offset);
                continue;
            }
            if let Insn::Load { rt, .. } = s.insn
                && local_load(s, rt).is_some_and(|l| locals.contains(&l))
            {
                holding.retain(|&r| r != rt);
                holding.push(rt);
                continue;
            }
            holding.retain(|&r| !writes(s, r));
        }
        locals
    }

    /// Whether the render reads the `Rc` at `shared` in the struct the local `[sp + held]` points
    /// at as an `Rc<Cell<f32>>`: `ldr a, [sp, #held]; ldr r, [a, #shared]!` (or without the
    /// write back), then `ldr r, [a]` where it was moved, and `ldr s, [r, #10h]`.
    fn read_as_float(code: &[Step], held: usize, shared: usize) -> bool {
        code.iter().enumerate().any(|(at, s)| {
            let w = s.word;
            // ldr s<n>, [r, #10h]
            if w & 0xFFFF_FC00 != 0xBD40_0000 | ((HEIGHT as u32 / 4) << 10) {
                return false;
            }
            let rc = rn(w);
            let Some(loaded) = last_write(&code[..at], rc) else {
                return false;
            };
            let (from, d) = match code[loaded].insn {
                Insn::Load {
                    rn,
                    offset,
                    size: 8,
                    ..
                } => (rn, offset),
                _ => return false,
            };
            let Some(moved) = last_write(&code[..loaded], from) else {
                return false;
            };
            // The field's address may have been taken by a write back, to be used again.
            let (holder, field) = match code[moved].insn {
                Insn::Writeback {
                    rn,
                    imm,
                    load: true,
                    ..
                } if rn == from && d == 0 && imm > 0 => (rn, imm.unsigned_abs()),
                _ => (from, d),
            };
            let at_holder = if holder == from && field != d {
                last_write(&code[..moved], holder)
            } else {
                Some(moved)
            };
            field == shared && at_holder.is_some_and(|l| local_load(&code[l], holder) == Some(held))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A render in the shape the module docs show, written for this test: the prologue, the
    /// height read as a float, then the refill.
    #[rustfmt::skip]
    const RENDER: &[u8] = &[
        0x55, // push rbp
        0x56, // push rsi
        0xB8, 0x78, 0x10, 0x00, 0x00, // mov eax, 0x1078
        0xE8, 0x00, 0x00, 0x00, 0x00, // call 0xc
        0x48, 0x29, 0xC4, // sub rsp, rax
        0x48, 0x8D, 0xAC, 0x24, 0x80, 0x00, 0x00, 0x00, // lea rbp, [rsp + 0x80]
        0x48, 0x89, 0x95, 0x00, 0x08, 0x00, 0x00, // mov [rbp + 0x800], rdx
        0x48, 0x8B, 0x85, 0x00, 0x08, 0x00, 0x00, // mov rax, [rbp + 0x800]
        0x4C, 0x8D, 0x68, 0x78, // lea r13, [rax + 0x78]
        0x49, 0x8B, 0x45, 0x00, // mov rax, [r13]
        0xF3, 0x0F, 0x10, 0x70, 0x10, // movss xmm6, [rax + 0x10]
        0x48, 0x8B, 0x85, 0x00, 0x08, 0x00, 0x00, // mov rax, [rbp + 0x800]
        0x48, 0x8B, 0x40, 0x78, // mov rax, [rax + 0x78]
        0x48, 0xFF, 0x00, // inc [rax]
        0x48, 0x89, 0x85, 0x00, 0x07, 0x00, 0x00, // mov [rbp + 0x700], rax
        0x48, 0x8D, 0x0D, 0x00, 0x20, 0x00, 0x00, // lea rcx, [rip + 0x2000] 
        0xE8, 0x00, 0x01, 0x00, 0x00, // call 0x153
        0x48, 0x8B, 0x85, 0x30, 0x10, 0x00, 0x00, // mov rax, [rbp + 0x1030]
        0xF3, 0x0F, 0x10, 0x95, 0x10, 0x07, 0x00, 0x00, // movss xmm2, [rbp + 0x710]
        0xF3, 0x0F, 0x5E, 0xD0, // divss xmm2, xmm0
        0x48, 0x8B, 0x8D, 0x00, 0x07, 0x00, 0x00, // mov rcx, [rbp + 0x700]
        0x48, 0x89, 0x8D, 0x40, 0x06, 0x00, 0x00, // mov [rbp + 0x640], rcx
        0xF3, 0x0F, 0x11, 0x95, 0x48, 0x06, 0x00, 0x00, // movss [rbp + 0x648], xmm2
        0x48, 0x8B, 0x00, // mov rax, [rax]
        0x48, 0x83, 0x78, 0x10, 0x00, // cmp [rax + 0x10], 0x0
        0x0F, 0x85, 0x00, 0x02, 0x00, 0x00, // jne 0x28a
        0x48, 0xC7, 0x40, 0x10, 0xFF, 0xFF, 0xFF, 0xFF, // mov [rax + 0x10], -0x1
        0x48, 0x8D, 0x48, 0x18, // lea rcx, [rax + 0x18]
        0x48, 0x89, 0x8D, 0x20, 0x07, 0x00, 0x00, // mov [rbp + 0x720], rcx
        0x48, 0x8D, 0xB5, 0x00, 0x06, 0x00, 0x00, // lea rsi, [rbp + 0x600]
        0xB9, 0x0B, 0x00, 0x00, 0x00, // mov ecx, 0xb
        0x48, 0x8B, 0xBD, 0x20, 0x07, 0x00, 0x00, // mov rdi, [rbp + 0x720]
        0xF3, 0x48, 0xA5, // rep movsq [rdi], [rsi]
        0xC3, // ret
    ];

    /// The same render as a Linux one: the locals behind `rsp`, the state's pointer in `r8`.
    #[rustfmt::skip]
    const SYSV: &[u8] = &[
        0x41, 0x56, // push r14
        0x48, 0x81, 0xEC, 0x00, 0x10, 0x00, 0x00, // sub rsp, 0x1000
        0x48, 0xC7, 0x04, 0x24, 0x00, 0x00, 0x00, 0x00, // mov [rsp], 0x0
        0x48, 0x81, 0xEC, 0x00, 0x08, 0x00, 0x00, // sub rsp, 0x800
        0x4D, 0x89, 0xC6, // mov r14, r8
        0x48, 0x89, 0x74, 0x24, 0x60, // mov [rsp + 0x60], rsi
        0xE8, 0x00, 0x00, 0x00, 0x00, // call the next instruction
        0x4C, 0x89, 0xB4, 0x24, 0x70, 0x03, 0x00, 0x00, // mov [rsp + 0x370], r14
        0x48, 0x8B, 0x44, 0x24, 0x60, // mov rax, [rsp + 0x60]
        0x48, 0x83, 0xC0, 0x78, // add rax, 0x78
        0x48, 0x8B, 0x00, // mov rax, [rax]
        0xF3, 0x0F, 0x10, 0x40, 0x10, // movss xmm0, [rax + 0x10]
        0x48, 0x8B, 0x44, 0x24, 0x60, // mov rax, [rsp + 0x60]
        0x48, 0x8B, 0x40, 0x78, // mov rax, [rax + 0x78]
        0x48, 0xFF, 0x00, // inc [rax]
        0x48, 0x89, 0x84, 0x24, 0x08, 0x04, 0x00, 0x00, // mov [rsp + 0x408], rax
        0x48, 0x8D, 0x3D, 0x00, 0x20, 0x00, 0x00, // lea rdi, [rip + 0x2000]
        0xFF, 0x15, 0x00, 0x01, 0x00, 0x00, // call [rip + 0x100]: the scale
        0xF3, 0x0F, 0x10, 0x94, 0x24, 0xFC, 0x00, 0x00, 0x00, // movss xmm2, [rsp + 0xFC]
        0xF3, 0x0F, 0x5E, 0xD0, // divss xmm2, xmm0
        0x48, 0x8B, 0x84, 0x24, 0x08, 0x04, 0x00, 0x00, // mov rax, [rsp + 0x408]
        0x48, 0x89, 0x84, 0x24, 0x48, 0x06, 0x00, 0x00, // mov [rsp + 0x648], rax
        0xF3, 0x0F, 0x11, 0x94, 0x24, 0x50, 0x06, 0x00, 0x00, // movss [rsp + 0x650], xmm2
        0x48, 0x8B, 0x84, 0x24, 0x70, 0x03, 0x00, 0x00, // mov rax, [rsp + 0x370]
        0x4C, 0x8B, 0x30, // mov r14, [rax]
        0x49, 0xC7, 0x46, 0x10, 0xFF, 0xFF, 0xFF, 0xFF, // mov [r14 + 0x10], -0x1
        0x49, 0x8D, 0x5E, 0x18, // lea rbx, [r14 + 0x18]
        0x48, 0x8D, 0xB4, 0x24, 0x00, 0x06, 0x00, 0x00, // lea rsi, [rsp + 0x600]
        0xB9, 0x0B, 0x00, 0x00, 0x00, // mov ecx, 0xb
        0x48, 0x89, 0xDF, // mov rdi, rbx
        0xF3, 0x48, 0xA5, // rep movsq [rdi], [rsi]
        0xC3, // ret
    ];

    /// What a call through a slot reaches here.
    const SCALE: usize = 0x5000;

    fn found(code: &[u8]) -> Found<PanelHeight> {
        found_on(code, true)
    }

    fn found_on(code: &[u8], win64: bool) -> Found<PanelHeight> {
        let code: Vec<Instruction> = Decoder::with_ip(64, code, 0x1000, DecoderOptions::NONE)
            .into_iter()
            .collect();
        refill(&code, win64, false, |_| Some(SCALE))
    }

    /// [`RENDER`] with the bytes `from`, there once, made `to`.
    fn with(from: &[u8], to: &[u8]) -> Vec<u8> {
        with_in(RENDER, from, to)
    }

    fn with_in(code: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
        assert_eq!(from.len(), to.len());
        let mut code = code.to_vec();
        let at: Vec<usize> = (0..code.len())
            .filter(|&i| code[i..].starts_with(from))
            .collect();
        assert_eq!(at.len(), 1);
        code[at[0]..at[0] + to.len()].copy_from_slice(to);
        code
    }

    #[test]
    fn the_refill_gives_the_state_and_its_fields() {
        let height = found(RENDER).unwrap();
        assert_eq!(
            (height.state_arg, height.extra, height.height, height.shared),
            (4, 0x60, 0x58, 0x78)
        );
        assert_eq!((height.scale, height.scale_key), (0x1153, 0x304E));
    }

    #[test]
    fn a_state_that_is_no_stack_argument_is_refused() {
        // mov rax, [rbp+1030h] made a local.
        let local = with(
            &[0x48, 0x8B, 0x85, 0x30, 0x10, 0, 0],
            &[0x48, 0x8B, 0x85, 0x30, 0x02, 0, 0],
        );
        assert!(found(&local).unwrap_err().contains("stack argument"));
    }

    #[test]
    fn a_float_not_over_the_scale_is_refused() {
        // divss xmm2, xmm0 made mulss.
        let other = with(&[0xF3, 0x0F, 0x5E, 0xD0], &[0xF3, 0x0F, 0x59, 0xD0]);
        assert!(found(&other).unwrap_err().contains("not divided"));
    }

    #[test]
    fn an_rc_not_read_as_a_float_is_not_the_height() {
        // movss xmm6, [rax+10h] made [rax+20h].
        let other = with(
            &[0xF3, 0x0F, 0x10, 0x70, 0x10],
            &[0xF3, 0x0F, 0x10, 0x70, 0x20],
        );
        assert!(found(&other).unwrap_err().contains("0 shared heights"));
    }

    #[test]
    fn the_refill_is_read_on_linux_too() {
        let height = found_on(SYSV, false).unwrap();
        assert_eq!(
            (height.state_arg, height.extra, height.height, height.shared),
            (4, 0x68, 0x60, 0x78)
        );
        assert_eq!(height.scale, SCALE);
        assert!(found_on(SYSV, true).is_err(), "not Windows code");
    }

    #[test]
    fn a_linux_state_that_may_be_another_pointer_is_refused() {
        // mov r14, r8 made mov r14, rax: no argument.
        let other = with_in(SYSV, &[0x4D, 0x89, 0xC6], &[0x49, 0x89, 0xC6]);
        assert!(
            found_on(&other, false)
                .unwrap_err()
                .contains("not an argument")
        );
        // divss's operand, [rsp+0FCh], stored to the state's local instead of read.
        let again = with_in(
            SYSV,
            &[0xF3, 0x0F, 0x10, 0x94, 0x24, 0xFC, 0x00, 0x00, 0x00],
            &[0xF3, 0x0F, 0x11, 0x94, 0x24, 0x74, 0x03, 0x00, 0x00],
        );
        assert!(
            found_on(&again, false)
                .unwrap_err()
                .contains("not an argument")
        );
        // sub rsp, 800h later on: [rsp+n] is no longer one local.
        let mut moved = SYSV.to_vec();
        moved.extend([0x48, 0x81, 0xEC, 0x00, 0x08, 0x00, 0x00]);
        assert!(
            found_on(&moved, false)
                .unwrap_err()
                .contains("stack pointer")
        );
    }

    /// arm64 words for the tests, written by hand.
    mod a64 {
        pub fn ldr(rt: u32, rn: u32, off: u32) -> u32 {
            0xF940_0000 | (off / 8) << 10 | rn << 5 | rt
        }
        pub fn str(rt: u32, rn: u32, off: u32) -> u32 {
            0xF900_0000 | (off / 8) << 10 | rn << 5 | rt
        }
        pub fn ldr_pre(rt: u32, rn: u32, imm: u32) -> u32 {
            0xF840_0C00 | (imm & 0x1FF) << 12 | rn << 5 | rt
        }
        pub fn stur(rt: u32, rn: u32, imm: u32) -> u32 {
            0xF800_0000 | (imm & 0x1FF) << 12 | rn << 5 | rt
        }
        pub fn adds(rd: u32, rn: u32, imm: u32) -> u32 {
            0xB100_0000 | imm << 10 | rn << 5 | rd
        }
        pub fn add(rd: u32, rn: u32, imm: u32) -> u32 {
            0x9100_0000 | imm << 10 | rn << 5 | rd
        }
        pub fn mov(rd: u32, rm: u32) -> u32 {
            0xAA00_03E0 | rm << 16 | rd
        }
        pub fn minus_one(rd: u32) -> u32 {
            0x9280_0000 | rd
        }
        pub fn ldr_s(rt: u32, rn: u32, off: u32) -> u32 {
            0xBD40_0000 | (off / 4) << 10 | rn << 5 | rt
        }
        pub fn str_s(rt: u32, rn: u32, off: u32) -> u32 {
            0xBD00_0000 | (off / 4) << 10 | rn << 5 | rt
        }
        pub fn fdiv(rd: u32, rn: u32, rm: u32) -> u32 {
            0x1E20_1800 | rm << 16 | rn << 5 | rd
        }
        pub fn sub_sp(imm: u32) -> u32 {
            0xD100_03FF | imm << 10
        }
        pub fn add_sp(imm: u32) -> u32 {
            0x9100_03FF | imm << 10
        }
        pub const SAVE: u32 = 0xA9BF_7BFD; // stp x29, x30, [sp, #-0x10]!
        pub const RESTORE: u32 = 0xA8C1_7BFD; // ldp x29, x30, [sp], #0x10
        pub const NOP: u32 = 0xD503_201F;
        pub const RET: u32 = 0xD65F_03C0;
    }

    /// Where the arm64 render below starts, its scale getter and the key's page.
    const A64: usize = 0x1_0000;
    const A64_SCALE: usize = 0x3_0000;
    const A64_PAGE: usize = 0x9_0000;

    /// A render in the shape of the macOS builds, written for this test: `[(word or a call)]`.
    fn arm64_render() -> Vec<u32> {
        use a64::*;
        let mut code = vec![
            SAVE,
            sub_sp(0x800),
            mov(20, 3), // the state's holder: the fourth argument
            mov(13, 0), // the render's first argument
            str(13, 31, 0x78),
            str(20, 31, 0x20),
            0, // bl: something else
            ldr(24, 31, 0x78),
            ldr_pre(8, 24, 0x78), // the shared height's Rc
            ldr(9, 8, 0),
            adds(9, 9, 1),
            str(9, 8, 0),
            str(8, 31, 0x330),
            1, // adrp x0, page
            add(0, 0, 0x9e0),
            2, // bl scale
            ldr_s(1, 31, 0x18),
            fdiv(0, 1, 0),
            ldr(9, 31, 0x330),
            str(9, 31, 0x5a8),
            str_s(0, 31, 0x5b0),
            ldr(8, 31, 0x20),
            ldr(23, 8, 0),
            ldr(8, 23, 0x10),
            0xB500_0000 | (0x40 << 5) | 8, // cbnz x8
            minus_one(8),
            str(8, 23, 0x10),
            add(0, 23, 0x18),
            0, // bl drop
            ldr(9, 31, 0x5a8),
            stur(9, 23, 0x60),
            ldr(8, 31, 0x5b0),
            stur(8, 23, 0x68),
            ldr(8, 24, 0), // the height read as a float
            ldr_s(8, 8, 0x10),
        ];
        code.extend([NOP; 30]);
        code.extend([add_sp(0x800), RESTORE, RET]);
        code
    }

    fn arm64_steps(code: &[u32]) -> Vec<arm64::Step> {
        let bytes: Vec<u8> = code
            .iter()
            .enumerate()
            .flat_map(|(i, &w)| {
                let at = A64 + 4 * i;
                let w = match w {
                    0 => 0x9400_0000 | (((0x2_0000 - at) / 4) as u32 & 0x3FF_FFFF),
                    1 => crate::arm64::adrp(at, A64_PAGE, 0).unwrap(),
                    2 => 0x9400_0000 | (((A64_SCALE - at) / 4) as u32 & 0x3FF_FFFF),
                    w => w,
                };
                w.to_le_bytes()
            })
            .collect();
        arm64::steps(&bytes, A64)
    }

    fn arm64_with(from: u32, to: u32) -> Vec<arm64::Step> {
        let mut code = arm64_render();
        let at: Vec<usize> = (0..code.len()).filter(|&i| code[i] == from).collect();
        assert_eq!(at.len(), 1);
        code[at[0]] = to;
        arm64_steps(&code)
    }

    #[test]
    fn the_refill_is_read_on_arm64_too() {
        let height = arm64::refill(&arm64_steps(&arm64_render())).unwrap();
        assert_eq!(
            (height.state_arg, height.extra, height.height, height.shared),
            (4, 0x68, 0x60, 0x78)
        );
        assert_eq!(
            (height.scale, height.scale_key),
            (A64_SCALE, A64_PAGE + 0x9e0)
        );
    }

    #[test]
    fn an_arm64_render_that_is_not_the_refill_is_refused() {
        use a64::*;
        // The state's holder from a register no argument is in.
        let other = arm64_with(mov(20, 3), mov(20, 9));
        assert!(
            arm64::refill(&other)
                .unwrap_err()
                .contains("not an argument")
        );
        // The float multiplied, not divided by the scale.
        let other = arm64_with(fdiv(0, 1, 0), 0x1E20_0800 | 1 << 5);
        assert!(arm64::refill(&other).unwrap_err().contains("0 floats"));
        // The Rc never read as a float.
        let other = arm64_with(ldr_s(8, 8, 0x10), ldr_s(8, 8, 0x20));
        assert!(
            arm64::refill(&other)
                .unwrap_err()
                .contains("0 shared heights")
        );
        // The clone kept outside the state's locals.
        let other = arm64_with(str(9, 31, 0x5a8), str(9, 31, 0x400));
        assert!(
            arm64::refill(&other)
                .unwrap_err()
                .contains("0 shared heights")
        );
        // A second write of the state's local.
        let mut code = arm64_render();
        code.insert(21, str(9, 31, 0x20));
        assert!(
            arm64::refill(&arm64_steps(&code))
                .unwrap_err()
                .contains("not an argument")
        );
        // The stack pointer moved on before the refill.
        let mut code = arm64_render();
        code.insert(7, sub_sp(0x10));
        assert!(
            arm64::refill(&arm64_steps(&code))
                .unwrap_err()
                .contains("stack pointer")
        );
    }
}

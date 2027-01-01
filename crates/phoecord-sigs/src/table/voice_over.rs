//! The layer Discord's new channel list (`mana_list`) lays over each voice user's row, which
//! CallTimer's hover card is drawn on (task P.25, x86-64 Windows and arm64 macOS).
//!
//! The row itself is made of nodes, not GPUI elements, and its builder returns a node: nothing of
//! PhoeCord's can go over it. The row's last child is one of the GPUI views hosted in it though,
//! `vu-over`, as large as the row (position absolute, insets 0) and there for the click, the drag
//! and the menu. `render(out, self, window, cx) -> out` makes it a `Div` of that id and the row's
//! user, turned into an `AnyElement` last. Read on Stable 2.0.102170; on arm64 `out` is in `x8` and
//! [`arm64`] reads the same.

use iced_x86::{Instruction, Mnemonic, OpKind, Register};
use std::collections::{BTreeMap, BTreeSet};

use super::voice::code as code_of;
use crate::{
    Found,
    index::{Index, Isa},
    locate, one,
};

/// The id of the layer's element, the user's id beside it.
const OVER: &[u8] = b"vu-over";
/// The hover group it names, as the classic list's row does.
const GROUP: &[u8] = b"voice-user";

/// The layer's render.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct VoiceRowOver {
    /// `render(out, self, window, cx) -> out`, `out` in `x8` on arm64; an RVA in
    /// [`super::Layouts`].
    pub render: usize,
    /// Where `self` keeps the row's user id.
    pub user: usize,
}

/// The render of the layer over a voice row: the one function loading both its id and its group's
/// name, taken only with four arguments, when the one function it gives its own `out` leaves an
/// `AnyElement` there ([`leaves_element`]) and when the id beside its name is read
/// from a field of `self`.
pub fn voice_row_over(ix: &Index<'_>) -> Found<VoiceRowOver> {
    if ix.isa != (Isa::X86_64 { win64: true }) && ix.isa != Isa::Aarch64 {
        return Err("the layer over a voice row is read on Windows and macOS only".to_owned());
    }
    let func = ix
        .literal(OVER)
        .and(&ix.literal(GROUP))
        .one("the layer over the new channel list's voice row")?;
    let render = func.start;
    if ix.isa == Isa::Aarch64 {
        return arm64::over(ix, &func);
    }
    if let Some(args) = locate::stack_arity(ix, &func) {
        return Err(format!(
            "the voice row's layer {render:#x} takes {args} arguments, not four"
        ));
    }
    let code = code_of(ix, render)?;
    // Canary 2.0.102293 on: one branch makes the element of a UI node, with the call the user
    // panel's stack has its element made by.
    let node = locate::user_panel::user_panels(ix)
        .ok()
        .and_then(|panel| panel.node)
        .map(|node| node.into_any);
    let made = made_of(&code, node)
        .ok_or_else(|| format!("what makes the voice row's layer {render:#x} is not known"))?;
    let made = past_jump(ix, made);
    if !leaves_element(&code_of(ix, made)?) {
        return Err(format!(
            "the voice row's layer {render:#x} is made by {made:#x}, which leaves no element"
        ));
    }
    let names: Vec<u64> = ix.text(OVER).iter().map(|&at| at as u64).collect();
    let user = one("the voice row layer's user", &ids_beside(&code, &names))?;
    Ok(VoiceRowOver {
        render,
        user: user as usize,
    })
}

/// Where a function that is only a jump goes; any other one itself.
fn past_jump(ix: &Index<'_>, at: usize) -> usize {
    let first = ix.image.read(at, 5).and_then(|bytes| {
        let mut decoder =
            iced_x86::Decoder::with_ip(64, bytes, at as u64, iced_x86::DecoderOptions::NONE);
        decoder.iter().next()
    });
    match first {
        Some(jump)
            if jump.mnemonic() == Mnemonic::Jmp && jump.op0_kind() == OpKind::NearBranch64 =>
        {
            jump.near_branch_target() as usize
        }
        _ => at,
    }
}

/// What a word of the render's is known to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Is {
    /// The first argument, where the element goes.
    Out,
    /// The second argument plus this many bytes.
    This(u64),
    /// The word at that offset of the second argument.
    Field(u64),
    /// The address of the layer's id.
    Name,
    /// The address of something else in the image.
    Static,
    /// The address `[rbp + n]`.
    Slot(i64),
}

/// The registers and frame slots of a Win64 function whose words are known, followed down the code
/// in address order.
struct Words {
    regs: Vec<(Register, Is)>,
    slots: BTreeMap<i64, Is>,
}

impl Words {
    fn new() -> Words {
        Words {
            regs: vec![(Register::RCX, Is::Out), (Register::RDX, Is::This(0))],
            slots: BTreeMap::new(),
        }
    }

    fn reg(&self, reg: Register) -> Option<Is> {
        self.regs.iter().find(|(r, _)| *r == reg).map(|(_, is)| *is)
    }

    /// Where `insn`'s memory operand points: a place in the frame or in the second argument.
    fn place(&self, insn: &Instruction) -> Option<Is> {
        if insn.memory_index() != Register::None {
            return None;
        }
        let by = insn.memory_displacement64();
        if insn.memory_base() == Register::RBP {
            return Some(Is::Slot(by as i64));
        }
        match self.reg(insn.memory_base())? {
            Is::This(at) => Some(Is::This(at.wrapping_add(by))),
            Is::Slot(at) => Some(Is::Slot(at + by as i64)),
            _ => None,
        }
    }

    /// Takes the effect of `insn`; `names` are the addresses of the layer's id.
    fn step(&mut self, insn: &Instruction, names: &[u64]) {
        if insn.mnemonic() == Mnemonic::Call {
            const KEPT: [Register; 7] = [
                Register::RBX,
                Register::RSI,
                Register::RDI,
                Register::R12,
                Register::R13,
                Register::R14,
                Register::R15,
            ];
            self.regs.retain(|(reg, _)| KEPT.contains(reg));
            return;
        }
        let whole = insn.mnemonic() == Mnemonic::Mov;
        if insn.op0_kind() == OpKind::Memory {
            if matches!(insn.mnemonic(), Mnemonic::Cmp | Mnemonic::Test) {
                return;
            }
            if let Some(Is::Slot(at)) = self.place(insn) {
                let end = at + (insn.memory_size().size() as i64).max(1);
                self.slots.retain(|kept, _| end <= *kept || kept + 8 <= at);
                let from = (whole && insn.op1_kind() == OpKind::Register)
                    .then(|| self.reg(insn.op1_register()))
                    .flatten();
                if let Some(is) = from {
                    self.slots.insert(at, is);
                }
            }
            return;
        }
        let reads_only = matches!(
            insn.mnemonic(),
            Mnemonic::Cmp | Mnemonic::Test | Mnemonic::Push
        );
        if insn.op0_kind() != OpKind::Register || reads_only {
            return;
        }
        let to = insn.op0_register();
        let is = match insn.mnemonic() {
            Mnemonic::Lea if insn.is_ip_rel_memory_operand() => {
                Some(if names.contains(&insn.ip_rel_memory_address()) {
                    Is::Name
                } else {
                    Is::Static
                })
            }
            Mnemonic::Lea => self.place(insn),
            Mnemonic::Mov if insn.op1_kind() == OpKind::Register => self.reg(insn.op1_register()),
            Mnemonic::Mov if insn.op1_kind() == OpKind::Memory => match self.place(insn) {
                Some(Is::This(at)) => Some(Is::Field(at)),
                Some(Is::Slot(at)) => self.slots.get(&at).copied(),
                _ => None,
            },
            _ => None,
        };
        self.regs.retain(|(reg, _)| *reg != to.full_register());
        self.regs
            .extend(is.filter(|_| to.is_gpr64()).map(|is| (to, is)));
    }
}

/// The offsets in `self` of the ids `code` hands to a call beside the layer's name: three words in
/// its frame, the name's address, its length and the id.
fn ids_beside(code: &[Instruction], names: &[u64]) -> Vec<u64> {
    let mut words = Words::new();
    let mut found = BTreeSet::new();
    for insn in code {
        if insn.mnemonic() == Mnemonic::Call {
            for (at, _) in words.slots.iter().filter(|(_, is)| **is == Is::Name) {
                if let Some(Is::Field(id)) = words.slots.get(&(at + 0x10)) {
                    found.insert(*id);
                }
            }
        }
        words.step(insn, names);
    }
    found.into_iter().collect()
}

/// What `code` calls last with its own `out` as the first argument, when that is the one such call
/// besides calls of `node`, which makes the element of a UI node.
fn made_of(code: &[Instruction], node: Option<usize>) -> Option<usize> {
    let mut words = Words::new();
    let mut calls = Vec::new();
    for insn in code {
        if insn.mnemonic() == Mnemonic::Call
            && words.reg(Register::RCX) == Some(Is::Out)
            && !(node.is_some()
                && insn.op0_kind() == OpKind::NearBranch64
                && Some(insn.near_branch_target() as usize) == node)
        {
            calls.push(insn);
        }
        words.step(insn, &[]);
    }
    match calls[..] {
        [call] if call.op0_kind() == OpKind::NearBranch64 => {
            Some(call.near_branch_target() as usize)
        }
        _ => None,
    }
}

/// Whether `code` leaves an `AnyElement` in its first argument, as the hooks read one
/// (`hooks::element::holds_element`): four words, the third the address of a vtable, the last 0.
fn leaves_element(code: &[Instruction]) -> bool {
    let mut words = Words::new();
    let mut left: BTreeMap<u64, bool> = BTreeMap::new();
    for insn in code {
        if insn.mnemonic() == Mnemonic::Mov
            && insn.op0_kind() == OpKind::Memory
            && insn.memory_index() == Register::None
            && words.reg(insn.memory_base()) == Some(Is::Out)
        {
            let at = insn.memory_displacement64();
            let right = insn.memory_size().size() == 8
                && match at {
                    0x10 => words.reg(insn.op1_register()) == Some(Is::Static),
                    0x18 => matches!(insn.try_immediate(1), Ok(0)),
                    _ => insn.op1_kind() == OpKind::Register,
                };
            *left.entry(at).or_insert(true) &= right;
        }
        words.step(insn, &[]);
    }
    left.into_iter()
        .eq([(0, true), (8, true), (0x10, true), (0x18, true)])
}

/// The same of an arm64 render, `render(self, window, cx) -> x8`.
mod arm64 {
    use super::{OVER, VoiceRowOver};
    use crate::{
        Found,
        index::{Func, Index, Op, Reg, Step, Value},
        locate::{
            mention_avatars::takes_args,
            user_panel::{past_islands, user_panels},
        },
        one,
    };
    use std::collections::{BTreeMap, BTreeSet};

    /// The register of a large result's slot.
    const SLOT: Reg = 8;
    const FP: Reg = 29;
    /// `sp` as a base, `xzr` as a value.
    const STACK: Reg = 31;
    /// The registers a call leaves as they were, `x19` to `x28`.
    const KEPT: std::ops::RangeInclusive<Reg> = 19..=28;

    /// What a word is known to be.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Is {
        /// The render's own `x8`.
        Out,
        /// The first argument plus this many bytes.
        This(isize),
        /// The word at that offset of the first argument.
        Field(isize),
        /// An address in the image.
        Static(usize),
    }

    /// The registers and frame slots whose words are known, down the code in address order.
    struct Words {
        regs: BTreeMap<Reg, Is>,
        slots: BTreeMap<(Reg, isize), Is>,
    }

    impl Words {
        fn new() -> Words {
            Words {
                regs: [(SLOT, Is::Out), (0, Is::This(0))].into(),
                slots: BTreeMap::new(),
            }
        }

        fn reg(&self, reg: Reg) -> Option<Is> {
            self.regs.get(&reg).copied()
        }

        /// Where `offset` past what `base` holds is, when that is in the first argument.
        fn field(&self, base: Reg, offset: isize) -> Option<isize> {
            match self.reg(base)? {
                Is::This(at) => Some(at + offset),
                _ => None,
            }
        }

        fn store(&mut self, base: Reg, offset: isize, size: u8, is: Option<Is>) {
            if base != FP && base != STACK {
                return;
            }
            let end = offset + isize::from(size);
            self.slots
                .retain(|&(b, at), _| b != base || end <= at || at + 8 <= offset);
            if let Some(is) = is.filter(|_| size == 8) {
                self.slots.insert((base, offset), is);
            }
        }

        fn step(&mut self, step: &Step) {
            let made = match step.op {
                Op::Call(_) => {
                    self.regs.retain(|reg, _| KEPT.contains(reg));
                    return;
                }
                Op::Store {
                    value,
                    base,
                    offset,
                    size,
                } => {
                    let is = match value {
                        Value::Reg(reg) => self.reg(reg),
                        _ => None,
                    };
                    self.store(base, offset, size, is);
                    None
                }
                Op::StorePair {
                    values,
                    base,
                    offset,
                    size,
                } => {
                    for (reg, at) in values.into_iter().zip([0, isize::from(size)]) {
                        self.store(base, offset + at, size, self.reg(reg));
                    }
                    None
                }
                Op::Move { dst, src } => self.reg(src).map(|is| (dst, is)),
                Op::Addr { reg, target } => Some((reg, Is::Static(target))),
                Op::Offset { reg, base, offset } => {
                    self.field(base, offset).map(|at| (reg, Is::This(at)))
                }
                Op::Load {
                    reg,
                    base,
                    offset,
                    size: 8,
                } => self.field(base, offset).map(|at| (reg, Is::Field(at))),
                _ => None,
            };
            self.regs.retain(|reg, _| step.writes >> reg & 1 == 0);
            if let Some((reg, _)) = step.writeback {
                self.regs.remove(&reg);
            }
            self.regs.extend(made);
        }
    }

    pub(super) fn over(ix: &Index<'_>, func: &Func<'_>) -> Found<VoiceRowOver> {
        let render = func.start;
        if !takes_args(ix, func, 4, true) {
            return Err(format!(
                "the voice row's layer {render:#x} does not take four arguments"
            ));
        }
        let steps = func.steps();
        // Canary 2.0.102293 on: one branch makes the element of a UI node.
        let node = user_panels(ix)
            .ok()
            .and_then(|panel| panel.node)
            .map(|node| node.into_any);
        let made = made_of(&steps)
            .into_iter()
            .map(|target| {
                past_islands(ix, target)
                    .ok_or_else(|| format!("the call of {target:#x} reaches no function"))
            })
            .collect::<Result<BTreeSet<_>, _>>()?;
        let made: Vec<usize> = made.into_iter().filter(|at| Some(*at) != node).collect();
        let made = one("what makes the voice row's layer", &made)?;
        let maker = ix.func(made)?;
        if !leaves_element(&maker.steps()) {
            return Err(format!(
                "the voice row's layer {render:#x} is made by {made:#x}, which leaves no element"
            ));
        }
        let user = ids_beside(&steps, &ix.text(OVER));
        let user = one("the voice row layer's user", &user)?;
        let user = usize::try_from(user).map_err(|e| e.to_string())?;
        Ok(VoiceRowOver { render, user })
    }

    /// The offsets in `self` of the ids handed to a call beside one of `names`, the addresses of
    /// the layer's name: three words in the frame, the address, the length and the id.
    fn ids_beside(steps: &[Step], names: &[usize]) -> Vec<isize> {
        let mut words = Words::new();
        let mut found = BTreeSet::new();
        for step in steps {
            if matches!(step.op, Op::Call(_)) {
                for (&(base, at), is) in &words.slots {
                    if let Is::Static(name) = is
                        && names.contains(name)
                        && let Some(Is::Field(id)) = words.slots.get(&(base, at + 0x10))
                    {
                        found.insert(*id);
                    }
                }
            }
            words.step(step);
        }
        found.into_iter().collect()
    }

    /// What is called with the render's own slot in `x8`.
    fn made_of(steps: &[Step]) -> BTreeSet<usize> {
        let mut words = Words::new();
        let mut calls = BTreeSet::new();
        for step in steps {
            if let Op::Call(target) = step.op
                && words.reg(SLOT) == Some(Is::Out)
            {
                calls.insert(target);
            }
            words.step(step);
        }
        calls
    }

    /// Whether `steps` leave an `AnyElement` in the slot: four words written once, the third an
    /// address in the image, the last 0.
    fn leaves_element(steps: &[Step]) -> bool {
        let mut words = Words::new();
        let mut left: BTreeMap<isize, bool> = BTreeMap::new();
        for step in steps {
            let stored: Vec<(isize, u8, Value)> = match step.op {
                Op::Store {
                    value,
                    base,
                    offset,
                    size,
                } if words.reg(base) == Some(Is::Out) => vec![(offset, size, value)],
                Op::StorePair {
                    values: [a, b],
                    base,
                    offset,
                    size,
                } if words.reg(base) == Some(Is::Out) => vec![
                    (offset, size, Value::Reg(a)),
                    (offset + isize::from(size), size, Value::Reg(b)),
                ],
                _ => Vec::new(),
            };
            for (at, size, value) in stored {
                let zero = matches!(value, Value::Reg(STACK) | Value::Imm(0));
                let right = size == 8
                    && match at {
                        0x10 => match value {
                            Value::Reg(reg) => matches!(words.reg(reg), Some(Is::Static(_))),
                            _ => false,
                        },
                        0x18 => zero,
                        _ => !zero,
                    };
                *left.entry(at).or_insert(true) &= right;
            }
            words.step(step);
        }
        left.into_iter()
            .eq([(0, true), (8, true), (0x10, true), (0x18, true)])
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::index::test_image::{BASE, arm64};

        /// `render` in short; `id` is the load of the user's id, `between` stands before the call
        /// that takes the name.
        fn render(id: u32, between: u32) -> Vec<u32> {
            vec![
                0xAA00_03F5, // mov x21, x0
                0xAA08_03F3, // mov x19, x8
                0x9101_C2B9, // add x25, x21, #0x70
                0x9100_23E8, // add x8, sp, #8
                0x9400_0010, // bl
                id,
                0x9000_0009, // adrp x9, this page
                0x9103_C129, // add x9, x9, #0xf0
                0x5280_00EA, // mov w10, #7
                0xA938_2BA9, // stp x9, x10, [x29, #-0x80]
                0xF819_03A8, // stur x8, [x29, #-0x70]
                between,
                0x9400_0010, // bl
                0xAA13_03E8, // mov x8, x19
                0x9400_0020, // bl: makes the element
                0xD65F_03C0, // ret
            ]
        }

        const NAME: usize = BASE + 0xF0;
        /// `ldr x8, [x25]` and `ldur x8, [x21, #0x70]`.
        const IDS: [u32; 2] = [0xF940_0328, 0xF847_02A8];
        const NOP: u32 = 0xD503_201F;

        fn read<T>(code: &[u32], read: impl Fn(&[Step]) -> T) -> T {
            arm64(code, |ix| read(&ix.func(BASE).unwrap().steps()))
        }

        #[test]
        fn the_user_is_the_field_beside_the_layers_name() {
            for id in IDS {
                let ids = |names: &[usize]| read(&render(id, NOP), |s| ids_beside(s, names));
                assert_eq!(ids(&[NAME]), [0x70]);
                assert_eq!(ids(&[NAME + 1]), [0isize; 0], "no name");
                // stur x19, [x29, #-0x70] and stur w8, [x29, #-0x6c]: another word, part of one.
                for over in [0xF819_03B3, 0xB819_43A8] {
                    let ids = read(&render(id, over), |s| ids_beside(s, &[NAME]));
                    assert_eq!(ids, [0isize; 0], "{over:#x}");
                }
            }
        }

        #[test]
        fn the_element_is_made_by_the_call_given_the_slot() {
            assert_eq!(
                read(&render(IDS[0], NOP), made_of),
                [BASE + 4 * (14 + 0x20)].into()
            );
            // mov x19, x0: the slot is gone.
            assert!(read(&render(IDS[0], 0xAA00_03F3), made_of).is_empty());
        }

        #[test]
        fn an_element_is_four_words_with_a_vtable_and_a_zero() {
            let made = |vtable: u32, last: u32| {
                let code = [
                    0xAA08_03F3, // mov x19, x8
                    0x9400_0010, // bl
                    0xA900_2274, // stp x20, x8, [x19]
                    vtable,
                    last,
                    0xD65F_03C0, // ret
                ];
                read(&code, leaves_element)
            };
            let adrp = 0x9000_0008; // adrp x8, this page
            assert!(made(adrp, 0xA901_7E68)); // stp x8, xzr, [x19, #0x10]
            assert!(!made(adrp, 0xA901_5268), "the last word is x20");
            assert!(!made(NOP, 0xA901_7E68), "no vtable");
            assert!(!made(adrp, 0xF900_0A68), "three words"); // str x8, [x19, #0x10]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced_x86::{Decoder, DecoderOptions};

    const AT: u64 = 0x1000;
    const NAME: u64 = 0x9000;

    fn insns(bytes: &[u8]) -> Vec<Instruction> {
        Decoder::with_ip(64, bytes, AT, DecoderOptions::NONE)
            .into_iter()
            .collect()
    }

    /// The render in short, `between` standing before the call that takes the id.
    fn render(between: &[u8]) -> Vec<Instruction> {
        let mut code = vec![
            0x48, 0x89, 0xd3, // mov rbx, rdx
            0x48, 0x89, 0xce, // mov rsi, rcx
            0x48, 0x83, 0xc2, 0x38, // add rdx, 0x38
            0x48, 0x8d, 0x8d, 0x30, 0x01, 0, 0, // lea rcx, [rbp + 0x130]
            0xe8, 0, 0, 0, 0, // call
            0x4c, 0x8d, 0x73, 0x70, // lea r14, [rbx + 0x70]
            0x49, 0x8b, 0x06, // mov rax, [r14]
        ];
        let next = AT + code.len() as u64 + 7;
        code.extend([0x48, 0x8d, 0x0d]); // lea rcx, [rip + name]
        code.extend(((NAME - next) as u32).to_le_bytes());
        code.extend([
            0x4c, 0x8d, 0x45, 0xb0, // lea r8, [rbp - 0x50]
            0x49, 0x89, 0x08, // mov [r8], rcx
            0x49, 0xc7, 0x40, 0x08, 0x07, 0, 0, 0, // mov qword [r8 + 8], 7
            0x49, 0x89, 0x40, 0x10, // mov [r8 + 0x10], rax
        ]);
        code.extend(between);
        code.extend([
            0x48, 0x8d, 0x4d, 0x10, // lea rcx, [rbp + 0x10]
            0xe8, 0, 0, 0, 0, // call
            0x48, 0x89, 0xf1, // mov rcx, rsi
            0xe8, 0, 0, 0, 0, // call
        ]);
        insns(&code)
    }

    #[test]
    fn the_user_is_the_field_beside_the_layers_name() {
        assert_eq!(ids_beside(&render(&[]), &[NAME]), [0x70]);
        assert_eq!(ids_beside(&render(&[]), &[NAME + 1]), [0u64; 0], "no name");
        // mov [rbp - 0x40], rbx: the id's word is another one by the time of the call.
        let other = render(&[0x48, 0x89, 0x5d, 0xc0]);
        assert_eq!(ids_beside(&other, &[NAME]), [0u64; 0]);
        // mov [rbp - 0x3c], eax: a part of it is.
        let part = render(&[0x89, 0x45, 0xc4]);
        assert_eq!(ids_beside(&part, &[NAME]), [0u64; 0]);
    }

    #[test]
    fn the_element_is_made_by_the_one_call_given_the_out_slot() {
        let code = render(&[]);
        let last = code.last().map(|call| call.near_branch_target() as usize);
        assert_eq!(made_of(&code, None), last);
        // mov rcx, rsi; call: a second one, so which makes the element is not known.
        let twice = render(&[0x48, 0x89, 0xf1, 0xe8, 0, 0, 0, 0]);
        assert_eq!(made_of(&twice, None), None);
        // Unless that one (the second call of all) makes the element of a UI node.
        let node = twice
            .iter()
            .filter(|insn| insn.mnemonic() == Mnemonic::Call)
            .map(|insn| insn.near_branch_target() as usize)
            .nth(1);
        let twice_last = twice.last().map(|call| call.near_branch_target() as usize);
        assert_eq!(made_of(&twice, node), twice_last);
        // mov esi, eax: `rsi` is no longer the slot.
        assert_eq!(made_of(&render(&[0x89, 0xc6]), None), None);
    }

    #[test]
    fn an_element_is_four_words_with_a_vtable_and_a_zero() {
        let made = |last: u8, vtable: &[u8]| {
            let mut code = vec![
                0x48, 0x89, 0xce, // mov rsi, rcx
                0xe8, 0, 0, 0, 0, // call
                0x48, 0x89, 0x0e, // mov [rsi], rcx
                0x48, 0x89, 0x46, 0x08, // mov [rsi + 8], rax
            ];
            code.extend(vtable);
            code.extend([
                0x48, 0x89, 0x46, 0x10, // mov [rsi + 0x10], rax
                0x48, 0xc7, 0x46, 0x18, last, 0, 0, 0, // mov qword [rsi + 0x18], last
            ]);
            leaves_element(&insns(&code))
        };
        let vtable = [0x48, 0x8d, 0x05, 0, 0x10, 0, 0]; // lea rax, [rip + 0x1000]
        assert!(made(0, &vtable));
        assert!(!made(1, &vtable), "the last word is not zero");
        assert!(!made(0, &[]), "no vtable");
        // mov [rsi + 0x20], rax: something longer.
        let longer = [&vtable[..], &[0x48, 0x89, 0x46, 0x20]].concat();
        assert!(!made(0, &longer));
    }
}

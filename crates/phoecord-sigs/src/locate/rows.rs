//! The member and DM list rows, where `phoenix.ui.addMemberDecoration` draws.
//!
//! x86 hooks the `Div::child` calls adding the name through islands, arm64
//! the name closure and the DM row at their entries.

use crate::arm64::Insn;
use iced_x86::{Decoder, DecoderOptions, Instruction, Mnemonic, OpKind, Register};

use crate::{
    Found,
    index::{
        Func, Index, Isa, Native, Op, Reg, Step, Value,
        flow::{self, Regs, Val},
    },
    locate::{Frame, regs_of},
};

const MEMBER_ID: &[u8] = b"member-{}-{}";
/// The group a member's name with a gradient is hovered by, which the name builder names.
const NAME_GROUP: &[u8] = b"member-role-name-gradient";
/// The tooltip of the crown a member row draws.
const OWNER: &[u8] = b"Server Owner";
const DM_NAME_BOX: &[u8] = b"dm-name-bounds";
const DM_STATUS: &[u8] = b"dm-status";
/// How many steps before a call its arguments are set.
const NEAR: usize = 12;
/// How many steps before the `member-{}-{}` template [`name_builder`]'s fallback looks for the
/// id's load, where the row hashes the id into an `ElementId` first (Canary 2.0.101441).
const ID_REACH: usize = 0x80;
/// How far into the row's own start its id argument's home slot can be, when it is never simply
/// reloaded close to the template at all (`member_row_in`'s fallback).
const HEAD: usize = 32;
const CALL_REACH: usize = 40;
const CHILD_REACH: usize = 400;
const ENV_REACH: isize = 0x80;
/// The callee-saved registers a System V closure keeps its environment in.
const SAVED: [(Reg, Register); 5] = [
    (3, Register::RBX),
    (12, Register::R12),
    (13, Register::R13),
    (14, Register::R14),
    (15, Register::R15),
];

/// The member list's row renderer, the function formatting `member-{}-{}`,
/// or with [`MemberName::Builder`] the function building the member's name.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct MemberRow {
    pub func: usize,
    pub name: MemberName,
    /// Integer argument index for the outer row's Window, verified at `current_view`.
    pub window: Option<usize>,
}

/// Where the member's name joins its row.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum MemberName {
    /// The name closure's `Div::child(sret, div, &name)` calls, one per branch.
    /// `[frame+closure_slot]` holds the environment, or `frame` is it, and
    /// `[env+env]` points at the member's user id.
    Calls {
        sites: Vec<usize>,
        frame: Frame,
        closure_slot: Option<usize>,
        env: usize,
    },
    /// The name closure, `(sret: x8, row: x0, env: x1) -> Div`, whose
    /// `[env+env]` points at the member's user id.
    Closure { closure: usize, env: usize },
    /// Every call to the row's name builder, `(user id, ..) -> node`, which
    /// reads `stack_args` words of arguments from the stack, and after each the
    /// call adding its node to the row, `(row, &parts) -> row`.
    Builder {
        sites: Vec<usize>,
        stack_args: usize,
        adds: Vec<usize>,
        /// The builder's other copies: macOS arm64 keeps two of the same code, one of them for
        /// one kind of row alone. `sites` and `adds` are those of every copy.
        copies: Vec<usize>,
    },
}

/// The DM list's row renderer and its call adding the name box. The
/// recipient is an `Option<UserId>`, `[some]` its tag and `[user]` its id.
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct DmRow {
    pub func: usize,
    pub site: usize,
    pub some: usize,
    pub user: usize,
    pub recipient: Recipient,
    /// x86 offset of the Window spill in the frame handed to the name hook.
    pub window: Option<usize>,
    /// Where the row is built of UI nodes (Canary 2.0.102293 on): `site` is then the call adding
    /// the name box's node to its parent, `child_node(parent, child) -> parent`, and this the
    /// function it calls.
    pub node: Option<usize>,
}

/// What [`DmRow`]'s `some` and `user` are offsets into.
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub enum Recipient {
    /// The frame the island at the call hands the detour.
    Frame(Frame),
    /// The row's props, its second argument (`arg` 1; the first, `arg` 0, where the row is built
    /// of UI nodes, macOS Canary 2.0.102295 on). `child` is `Div::child::<AnyElement>`, or on a
    /// row of nodes `child_node`, matched by its return to the call.
    Props {
        child: usize,
        #[serde(default = "second_argument")]
        arg: usize,
    },
}

/// [`Recipient::Props`]' argument where an older answer names none.
const fn second_argument() -> usize {
    1
}

/// A function's steps with the registers before each.
struct Code {
    steps: Vec<Step>,
    regs: Vec<Regs>,
}

impl Code {
    fn new(ix: &Index<'_>, steps: Vec<Step>) -> Self {
        let regs = regs_of(ix, &steps);
        Self { steps, regs }
    }

    /// Where `[base+offset]` is at `steps[at]`, from the stack pointer at entry.
    fn stack(&self, at: usize, base: Reg, offset: isize) -> Option<isize> {
        match self.regs[at][usize::from(base)] {
            Val::Stack(addr) => Some(addr + offset),
            _ => None,
        }
    }

    /// `arg`'s own home slot: Win64 spills every register argument to one right at entry, found
    /// by its store within the function's first `head` steps. The fallback for a template built
    /// too far from where the argument last moves for [`Code::stack`]'s own usual reach to see.
    fn entry_slot(&self, arg: Reg, head: usize) -> Option<isize> {
        self.steps
            .iter()
            .enumerate()
            .take(head)
            .find_map(|(at, step)| {
                let (value, base, offset) = store(step)?;
                (value == arg).then(|| self.stack(at, base, offset))?
            })
    }
}

/// Locates [`MemberRow`]: the row stores the address of the id slot it
/// formats `member-{}-{}` from in the environment of the closure adding the
/// name.
pub fn member_row(ix: &Index<'_>) -> Found<MemberRow> {
    let isa = ix.isa;
    let (Some(env_arg), Some(id_arg)) = (isa.slot_arg(1), isa.slot_arg(2)) else {
        return Err("no argument registers".to_owned());
    };
    // `ix.literal_bases`, not `ix.text`: the compiler can pack `MEMBER_ID` right after another
    // literal's own start, so nothing loads `MEMBER_ID`'s own address directly, only that
    // earlier one's (seen live on Canary 2.0.101441: `"mbmember-{}-{}me…"` holds it at `+2`).
    // `member_row_in`'s own template search checks a loaded address against `anchors`, so this
    // has to give the address something actually loads, not `MEMBER_ID`'s own occurrence.
    let anchors = ix.literal_bases(MEMBER_ID);
    // Other views format the same id, but only the list's row hands it to the
    // closure adding the name.
    crate::locate::one_decoded("member row", loaders(ix, &anchors), |func| {
        member_row_in(ix, func, &anchors, env_arg, id_arg)
    })
    .or_else(|err| name_builder(ix, &anchors).map_err(|builder| format!("{err}; {builder}")))
}

/// Locates [`MemberName::Builder`]: each row loads its user id from a frame
/// slot next to formatting `member-{}-{}`, itself or through a helper, and
/// hands the same slot to one name builder as its first argument.
///
/// macOS arm64 hands the id on to more functions than that, and keeps two copies of the builder:
/// there they are told by the name group they alone name ([`arm64_builders`]).
fn name_builder(ix: &Index<'_>, anchors: &[usize]) -> Found<MemberRow> {
    let first = ix.isa.arg(0).ok_or("no argument registers")?;
    let formatters = loaders(ix, anchors);
    let starts = formatters.iter().map(|func| func.start).collect::<Vec<_>>();
    let mut rows = formatters
        .iter()
        .flat_map(|func| func.flat_callers().iter().copied().collect::<Vec<_>>())
        .chain(formatters.iter().copied())
        .collect::<Vec<_>>();
    rows.sort_unstable_by_key(|func| func.start);
    rows.dedup_by_key(|func| func.start);
    // `only_rows`: keep only a builder nothing but the rows handing it the id calls.
    let most_handed = |reach: usize, only_rows: bool| {
        let mut builders = rows
            .iter()
            .flat_map(|row| handed_id(ix, row, anchors, &starts, first, reach))
            .collect::<Vec<_>>();
        builders.sort_unstable();
        let mut counts = builders
            .chunk_by(|a, b| a == b)
            .map(|run| (run.len(), run[0]))
            .filter(|&(rows, builder)| {
                !only_rows
                    || ix
                        .func(builder)
                        .is_ok_and(|f| f.flat_call_sites().len() == rows)
            })
            .collect::<Vec<_>>();
        counts.sort_unstable_by(|a, b| b.cmp(a));
        match counts[..] {
            [(rows, builder), ..]
                if rows >= 2 && counts.get(1).is_none_or(|&(next, _)| next < rows) =>
            {
                Ok(builder)
            }
            _ => Err(format!(
                "member name builder matched {} times",
                counts.len()
            )),
        }
    };
    // Canary 2.0.101441 no longer formats `member-{}-{}` with the id: it names an `ElementId`
    // with it and hashes the id in first, loading the id's slot some 60 steps before the
    // template instead of right next to it. Only when the close look finds no builder does the
    // wider one run, so a build the close look already settles keeps its answer. The wider
    // window also sees the slots of the row's other parts, whose shared helpers every row calls
    // too (an element's `child`, a string's clone), so there the builder must also be called by
    // nothing but those rows, one call each, as the name builder is on every build read so far.
    let builders = if ix.isa == Isa::Aarch64 {
        arm64_builders(ix, &rows, anchors, &starts, first)?
    } else {
        let handed =
            most_handed(NEAR, false).or_else(|err| most_handed(ID_REACH, true).map_err(|_| err));
        // Linux Canary 2.0.102293 on hands the id to a string helper of many callers more often
        // than to the builder: there the one function naming the name group that the rows alone
        // call, and hand the id, is taken.
        match handed {
            Ok(builder) if names_group(ix, builder) => vec![builder],
            handed => match named_builder(ix, &rows, anchors, &starts, first) {
                Some(named) => vec![named],
                None => vec![handed?],
            },
        }
    };
    let (builder, copies) = (builders[0], builders[1..].to_vec());
    let func = ix.func(builder)?;
    let mut sites = Vec::new();
    let mut named = Vec::new();
    for &builder in &builders {
        let func = ix.func(builder)?;
        sites.extend(func.flat_call_sites());
        named.extend(func.flat_callers().iter().map(|row| (*row, builder)));
    }
    let mut adds = Vec::new();
    for (row, builder) in named {
        let read = |steps: Vec<Step>| {
            let code = Code::new(ix, steps);
            (0..code.steps.len())
                .filter(|&at| callee(&code.steps[at]) == Some(builder))
                .map(|built| {
                    adds_name(ix.isa, &code, built)
                        .or_else(|| adds_kept_name(ix.isa, &code, built))
                        .map(|add| (code.steps[add].at, callee(&code.steps[add])))
                        .ok_or_else(|| {
                            format!(
                                "no row adds the member name built at {:#x}",
                                code.steps[built].at
                            )
                        })
                })
                .collect::<Found<Vec<_>>>()
        };
        // Since 2.0.102170 a small function the macOS rows call on the way, read in place of its
        // call, saves and reloads the frame pointer the node is spilled by.
        let added = read(row.flat_steps()).or_else(|err| {
            if ix.isa == Isa::Aarch64 {
                read(row.steps()).map_err(|_| err)
            } else {
                Err(err)
            }
        })?;
        for (site, add) in added {
            // arm64 hooks the adds at their entries.
            if let Some(target) = add {
                super::entry_hookable(ix, target)?;
            }
            adds.push(site);
        }
    }
    if matches!(ix.isa, Isa::X86_64 { .. })
        && let Some(site) = sites
            .iter()
            .chain(&adds)
            .find(|&&site| !matches!(ix.image.read(site, 2), Some([0xE8, _] | [0xFF, 0x15])))
    {
        return Err(format!("member name call at {site:#x} cannot be hooked"));
    }
    for &builder in &builders {
        super::entry_hookable(ix, builder)?;
    }
    let registers = (0..16).take_while(|&n| ix.isa.arg(n).is_some()).count();
    let stack_args = super::stack_arity(ix, &func).map_or(0, |args| args - registers);
    Ok(MemberRow {
        func: builder,
        name: MemberName::Builder {
            sites,
            stack_args,
            adds,
            copies,
        },
        window: None,
    })
}

/// The member name builder and its copies on macOS arm64, the one most rows call first.
///
/// It takes what the one on Windows does, `(user id: x0, name: x1, x2, x3, x4, bool: w5) -> node:
/// x0`, all in registers, and the call adding the node `(row: x0, &parts: x1) -> row: x0`. The
/// arguments between the name and the flag are pointers into the row's frame.
///
/// A builder names [`NAME_GROUP`], and nothing calls it but rows, once each, with the member's id.
/// A second one counts as a copy only when it is the same code ([`alike`]), or takes the same
/// arguments and makes the same calls ([`same_calls`]).
fn arm64_builders(
    ix: &Index<'_>,
    rows: &[Func<'_>],
    anchors: &[usize],
    formatters: &[usize],
    first: Reg,
) -> Found<Vec<usize>> {
    let handed = rows
        .iter()
        .flat_map(|row| handed_id(ix, row, anchors, formatters, first, ID_REACH))
        .collect::<Vec<_>>();
    let mut builders = loaders(ix, &ix.literal_bases(NAME_GROUP))
        .iter()
        .map(|func| {
            let given = handed.iter().filter(|&&to| to == func.start).count();
            (given, func.start, func.flat_call_sites().len())
        })
        .filter(|&(given, _, calls)| given > 0 && given == calls)
        .collect::<Vec<_>>();
    builders.sort_unstable_by_key(|&(given, start, _)| (std::cmp::Reverse(given), start));
    let builders = builders.iter().map(|found| found.1).collect::<Vec<_>>();
    match builders[..] {
        [builder] => Ok(vec![builder]),
        [builder, copy] if is_copy(ix, builder, copy) => Ok(builders),
        // macOS Canary 2.0.102295 has a third copy, for a fifth row.
        [builder, ref copies @ ..]
            if copies.len() == 2 && copies.iter().all(|&copy| is_copy(ix, builder, copy)) =>
        {
            Ok(builders)
        }
        _ => Err(format!(
            "member name builder matched {} times",
            builders.len()
        )),
    }
}

/// On x86-64, the function naming [`NAME_GROUP`] that the rows alone call and hand the id, where
/// one is handed it by more rows than any other (Linux Canary 2.0.102293: three rows, beside two
/// helpers of one row each).
fn named_builder(
    ix: &Index<'_>,
    rows: &[Func<'_>],
    anchors: &[usize],
    formatters: &[usize],
    first: Reg,
) -> Option<usize> {
    let handed = rows
        .iter()
        .flat_map(|row| handed_id(ix, row, anchors, formatters, first, ID_REACH))
        .collect::<Vec<_>>();
    let mut named = loaders(ix, &ix.literal_bases(NAME_GROUP))
        .iter()
        .map(|func| {
            let given = handed.iter().filter(|&&to| to == func.start).count();
            (given, func.start, func.flat_call_sites().len())
        })
        .filter(|&(given, _, calls)| given > 0 && given == calls)
        .collect::<Vec<_>>();
    named.sort_unstable_by_key(|&(given, start, _)| (std::cmp::Reverse(given), start));
    match named[..] {
        [(most, builder, _), ref rest @ ..] if most >= 2 && rest.iter().all(|r| r.0 < most) => {
            Some(builder)
        }
        _ => None,
    }
}

/// Whether `builder` loads [`NAME_GROUP`].
fn names_group(ix: &Index<'_>, builder: usize) -> bool {
    loaders(ix, &ix.literal_bases(NAME_GROUP))
        .iter()
        .any(|func| func.start == builder)
}

/// Whether the builder at `copy` is the one at `builder` compiled once more.
fn is_copy(ix: &Index<'_>, builder: usize, copy: usize) -> bool {
    alike(ix, builder, copy) || same_calls(ix, builder, copy)
}

/// How many calls two functions must share to be told the same by them. A builder makes 53 on macOS
/// Canary 2.0.102348.
const SAME_CALLS: usize = 16;

/// Whether two arm64 functions keep the same arguments before their first call and then call the
/// same functions in the same order, where a function one of them calls may have a copy of its own
/// that stands for it at every call of the other.
///
/// macOS Canary 2.0.102348 compiles one copy of the name builder with a larger frame (it keeps `d8`
/// and `d9` too), so its registers and slots differ from the others' all along.
fn same_calls(ix: &Index<'_>, first: usize, second: usize) -> bool {
    let read = |start: usize| {
        let steps = ix.func(start).ok()?.steps();
        let call = steps.iter().position(|s| matches!(s.op, Op::Call(_)))?;
        let args = (0..8)
            .filter_map(|n| ix.isa.arg(n))
            .filter(|&arg| {
                steps[..call]
                    .iter()
                    .take_while(|s| s.writes & (1 << arg) == 0)
                    .any(|s| matches!(s.op, Op::Move { src, .. } if src == arg))
            })
            .collect::<Vec<_>>();
        let calls = steps
            .iter()
            .filter_map(|step| match step.op {
                Op::Call(callee) => Some(callee),
                _ => None,
            })
            .collect::<Vec<_>>();
        Some((args, calls))
    };
    let (Some((args, calls)), Some((other_args, other_calls))) = (read(first), read(second)) else {
        return false;
    };
    let mut pairs = calls
        .iter()
        .copied()
        .zip(other_calls.iter().copied())
        .collect::<Vec<_>>();
    pairs.sort_unstable();
    pairs.dedup();
    let one_each = |of: fn(&(usize, usize)) -> usize| {
        let mut callees = pairs.iter().map(of).collect::<Vec<_>>();
        callees.sort_unstable();
        callees.windows(2).all(|two| two[0] != two[1])
    };
    args == other_args
        && !args.is_empty()
        && calls.len() == other_calls.len()
        && calls.len() >= SAME_CALLS
        && pairs.iter().any(|(a, b)| a == b)
        && one_each(|pair| pair.0)
        && one_each(|pair| pair.1)
}

/// Whether two arm64 functions run the same instructions, whatever addresses those reach: a copy's
/// calls may go to copies of their own.
fn alike(ix: &Index<'_>, first: usize, second: usize) -> bool {
    let body = |start: usize| {
        let func = ix.func(start).ok()?;
        func.steps()
            .iter()
            .map(|step| match step.op {
                Op::Call(_) => Some((0, 0)),
                Op::Jump(_) => Some((1, 0)),
                Op::Addr { reg, .. } => Some((2, u32::from(reg))),
                Op::Global { store, .. } => Some((3, u32::from(store))),
                // What an `add` or a load after an `adrp` reaches is in `op`, not here.
                _ => Some((4, ix.image.read_u32(step.at)?)),
            })
            .collect::<Option<Vec<_>>>()
    };
    body(first).is_some_and(|steps| Some(steps) == body(second))
}

/// What a member row's renderer reads off the row item it is handed as its second argument, as
/// offsets into that item (Windows x86-64).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RowPhone {
    /// The renderer.
    pub func: usize,
    /// The member's user id.
    pub user: usize,
    /// Whether the member is on a phone: the status mark on the avatar is then a phone.
    pub mobile: usize,
    /// Whether the member owns the server: the row then has the client's crown, with its tooltip.
    pub owner: Option<usize>,
}

/// [`RowPhone`] of each function calling the member name builder at `builder` that has it; empty
/// where none does (the large servers' and small servers' lists are different functions).
///
/// A renderer copies the item's fields into its frame as it opens. The member's id is the slot
/// handed to the name builder; the phone flag is the one packed with the status for the avatar;
/// the owner flag is the one tested before the call building the crown.
pub fn row_phones(ix: &Index<'_>, builder: usize) -> Vec<RowPhone> {
    if ix.isa != (Isa::X86_64 { win64: true }) {
        return Vec::new();
    }
    let Ok(func) = ix.func(builder) else {
        return Vec::new();
    };
    let crowns: Vec<usize> = ix.literal(OWNER).iter().map(|func| func.start).collect();
    let callers = func.flat_callers();
    let mut found = callers
        .iter()
        .filter(|row| super::entry_hookable(ix, row.start).is_ok())
        .filter_map(|row| phone_in(ix, row, builder, &crowns))
        .collect::<Vec<_>>();
    // The renderers take one kind of item, so they agree where its fields are.
    let at = |row: &RowPhone| (row.user, row.mobile);
    if found.iter().any(|row| at(row) != at(&found[0])) {
        return Vec::new();
    }
    // A list that was not read would be left with no crown at all.
    if found.len() != callers.len() || found.iter().any(|row| row.owner != found[0].owner) {
        found.iter_mut().for_each(|row| row.owner = None);
    }
    found
}

/// One renderer's [`RowPhone`]; `crowns` are the functions that may build the owner's crown.
fn phone_in(ix: &Index<'_>, row: &Func<'_>, builder: usize, crowns: &[usize]) -> Option<RowPhone> {
    let isa = ix.isa;
    let code = Code::new(ix, row.flat_steps());
    let steps = &code.steps;
    // Each field of the item copied into the frame: (slot, size) -> offset.
    let mut fields: Vec<((isize, u8), usize)> = Vec::new();
    let mut held: Vec<(Reg, u8, usize)> = Vec::new();
    // Each byte of the item moved on from the register it was read into: (step, field).
    let mut moved: Vec<(usize, usize)> = Vec::new();
    let mut at = 0;
    flow::follow(isa, steps, isa.arg(1)?, |step, holds| {
        let index = at;
        at += 1;
        if let Op::Store {
            value: Value::Reg(value),
            base,
            offset,
            size,
        } = step.op
            && let Some(&(_, _, field)) = held.iter().find(|h| h.0 == value && h.1 == size)
            && let Some(slot) = code.stack(index, base, offset)
        {
            fields.push(((slot, size), field));
        }
        if let Op::Move { src, .. } = step.op
            && let Some(&(_, _, field)) = held.iter().find(|h| h.0 == src && h.1 == 1)
        {
            moved.push((index, field));
        }
        let mut lost = step.writes;
        if flow::calls(step) {
            lost |= isa.caller_saved();
        }
        held.retain(|h| lost & 1 << h.0 == 0);
        if let Op::Load {
            reg,
            base,
            offset,
            size,
        } = step.op
            && holds(base)
            && let Ok(field) = usize::try_from(offset)
        {
            held.push((reg, size, field));
        }
    });
    let field = |slot: isize, size: u8| {
        let mut found = fields.iter().filter(|f| f.0 == (slot, size)).map(|f| f.1);
        found.next().filter(|_| found.next().is_none())
    };
    let argument = |at: usize, n: usize| match code.regs[at][usize::from(isa.arg(n)?)] {
        Val::Spilled { slot, bias: 0 } => field(slot, 8),
        _ => None,
    };
    let named = steps
        .iter()
        .position(|step| callee(step) == Some(builder))?;
    // The avatar takes the status and the phone flag in one word, the flag in its second byte. The
    // flag is read back from the frame, or kept in a register (Canary 2.0.102222).
    let mut phones = (1..steps.len()).filter_map(|at| {
        let insn = matches!(steps[at].native, Native::X86(Mnemonic::Shl))
            .then(|| decode(ix, &steps[at]))
            .flatten()?;
        if insn.op1_kind() != OpKind::Immediate8 || insn.immediate8() != 8 {
            return None;
        }
        let shifted = Reg::try_from(insn.op0_register().full_register().number()).ok()?;
        (at.saturating_sub(NEAR)..at)
            .rev()
            .find_map(|from| match steps[from].op {
                Op::Load {
                    reg,
                    base,
                    offset,
                    size: 1,
                } if reg == shifted => field(code.stack(from, base, offset)?, 1),
                Op::Move { dst, .. } if dst == shifted => {
                    moved.iter().find(|m| m.0 == from).map(|m| m.1)
                }
                _ => None,
            })
    });
    let mobile = phones.next().filter(|_| phones.next().is_none())?;
    let mut crowned = (0..steps.len())
        .filter(|&at| callee(&steps[at]).is_some_and(|target| crowns.contains(&target)));
    let crown = crowned.next().filter(|_| crowned.next().is_none());
    let owner = crown
        .and_then(|crown| asked_before(steps, crown))
        .and_then(|(at, base, offset)| field(code.stack(at, base, offset)?, 1))
        .filter(|&owner| owner != mobile);
    Some(RowPhone {
        func: row.start,
        user: argument(named, 0)?,
        mobile,
        owner,
    })
}

/// What a member row's renderer reads off the row item on macOS arm64, as offsets into that item:
/// what ForceOwnerCrown needs of [`RowPhone`], which is read there from other code.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RowOwner {
    /// The renderer, `(slot: x8, item: x0, ..)`, the item by value: a copy made for this call.
    pub func: usize,
    /// The member's user id.
    pub user: usize,
    /// Whether the member owns the server: the row then has the client's crown, with its tooltip.
    pub owner: usize,
}

/// [`RowOwner`] of every function calling one of the member name `builders` (macOS arm64). All or
/// none: a list left out would be one with no crown. The renderers do not agree on the offsets, as
/// one kind of row has a smaller item.
///
/// Seen on Stable 2.0.102170 and Canary 2.0.102275: `ldrb w25, [x0, #0x29e]` as the renderer
/// opens, kept in the register or the frame until `cbz w25, <past the crown>; tbz w8, #0, <past
/// the crown>; ..; bl <crown>`, and further on the id's word handed to the name builder in `x0`.
pub fn row_owners(ix: &Index<'_>, builders: &[usize]) -> Found<Vec<RowOwner>> {
    let crowns: Vec<usize> = ix.literal(OWNER).iter().map(|func| func.start).collect();
    let mut found = Vec::new();
    for &builder in builders {
        for row in ix.func(builder)?.flat_callers().iter() {
            super::entry_hookable(ix, row.start)?;
            let code = Code::new(ix, row.steps());
            let (user, owner) = owner_in(ix.isa, &code, builder, &crowns)
                .ok_or_else(|| format!("the member row at {:#x} keeps no owner flag", row.start))?;
            found.push(RowOwner {
                func: row.start,
                user,
                owner,
            });
        }
    }
    if found.is_empty() {
        return Err("no member row calls the name builder".to_owned());
    }
    Ok(found)
}

/// The `(user id, owner flag)` offsets of one renderer's item. The fields are followed from the
/// item through registers and frame slots, step by step in the order of the code; anything
/// written over is forgotten, so what is left at the crown and at the builder is what was loaded.
fn owner_in(isa: Isa, code: &Code, builder: usize, crowns: &[usize]) -> Option<(usize, usize)> {
    let steps = &code.steps;
    let mut calls = (0..steps.len())
        .filter(|&at| callee(&steps[at]).is_some_and(|target| crowns.contains(&target)));
    let crown = calls.next().filter(|_| calls.next().is_none())?;
    // What holds which field of the item: `(offset, size)`.
    let mut held: [Option<(usize, u8)>; 32] = [None; 32];
    let mut kept: Vec<(isize, (usize, u8))> = Vec::new();
    let (mut user, mut owners) = (Vec::new(), Vec::new());
    let mut at = 0;
    flow::follow(isa, steps, isa.arg(0)?, |step, holds| {
        let index = at;
        at += 1;
        if callee(step) == Some(builder)
            && let Some(id) = isa.arg(0)
        {
            user.push(held[usize::from(id)].filter(|field| field.1 == 8));
        }
        if (crown.saturating_sub(CALL_REACH)..crown).contains(&index)
            && matches!(step.op, Op::Branch(to) if to > steps[crown].at)
            && let Native::Arm64(Insn::Cbz {
                rt, nonzero: false, ..
            }) = step.native
            && let Some((field, 1)) = held[usize::from(rt)]
        {
            owners.push(field);
        }
        // Stores first: they read the registers as they are before the step.
        let stored: &[(Option<Reg>, isize)] = match step.op {
            Op::Store { value, offset, .. } => &[(
                match value {
                    Value::Reg(reg) => Some(reg),
                    Value::Imm(_) => None,
                },
                offset,
            )],
            Op::StorePair {
                values: [first, second],
                offset,
                size,
                ..
            } => &[
                (Some(first), offset),
                (Some(second), offset + isize::from(size)),
            ],
            _ => &[],
        };
        if let Op::Store { base, size, .. } | Op::StorePair { base, size, .. } = step.op {
            for &(value, offset) in stored {
                let Some(slot) = code.stack(index, base, offset) else {
                    continue;
                };
                kept.retain(|&(other, field)| {
                    other + isize::from(field.1.max(4)) <= slot || slot + isize::from(size) <= other
                });
                if let Some(field) = value.and_then(|reg| held.get(usize::from(reg)).copied()?)
                    && size >= field.1
                {
                    kept.push((slot, field));
                }
            }
        }
        let mut read: Vec<(Reg, Option<(usize, u8)>)> = Vec::new();
        let mut load = |reg: Reg, base: Reg, offset: isize, size: u8| {
            let field = if holds(base) {
                usize::try_from(offset).ok().map(|field| (field, size))
            } else {
                code.stack(index, base, offset).and_then(|slot| {
                    let from = kept.iter().find(|(other, _)| *other == slot)?;
                    (size >= from.1.1).then_some(from.1)
                })
            };
            read.push((reg, field));
        };
        match step.op {
            Op::Load {
                reg,
                base,
                offset,
                size,
            } => load(reg, base, offset, size),
            Op::LoadPair {
                regs: [first, second],
                base,
                offset,
                size,
            } => {
                load(first, base, offset, size);
                load(second, base, offset + isize::from(size), size);
            }
            Op::Move { dst, src } => read.push((dst, held[usize::from(src)])),
            _ => {}
        }
        let mut lost = step.writes;
        if flow::calls(step) {
            lost |= isa.caller_saved();
        }
        for (reg, field) in held.iter_mut().enumerate() {
            if lost & 1 << reg != 0 {
                *field = None;
            }
        }
        for (reg, field) in read {
            held[usize::from(reg)] = field;
        }
    });
    match (&user[..], &owners[..]) {
        (&[Some((user, _))], &[owner]) => Some((user, owner)),
        _ => None,
    }
}

/// The flag that decides whether the call at `steps[call]` runs: the nearest byte before it
/// compared with 0, where the very next step jumps past the call when it is 0. The step of the
/// compare and the flag's place.
fn asked_before(steps: &[Step], call: usize) -> Option<(usize, Reg, isize)> {
    let (at, base, offset) = (call.saturating_sub(CALL_REACH)..call)
        .rev()
        .find_map(|at| match steps[at].op {
            Op::CmpMem {
                base,
                offset,
                size: 1,
                value: 0,
            } => Some((at, base, offset)),
            _ => None,
        })?;
    let jump = steps.get(at + 1)?;
    let past = matches!(jump.op, Op::Branch(to) if to > steps[call].at)
        && matches!(jump.native, Native::X86(Mnemonic::Je));
    past.then_some((at, base, offset))
}

/// The functions `row` calls with the id it formats `member-{}-{}` from, by
/// value as their first argument, apart from the formatting itself.
fn handed_id(
    ix: &Index<'_>,
    row: &Func<'_>,
    anchors: &[usize],
    formatters: &[usize],
    first: Reg,
    reach: usize,
) -> Vec<usize> {
    let code = Code::new(ix, row.flat_steps());
    let uses = code
        .steps
        .iter()
        .enumerate()
        .filter(|(_, step)| {
            loaded(step).is_some_and(|target| anchors.contains(&target))
                || callee(step).is_some_and(|target| formatters.contains(&target))
        })
        .map(|(at, _)| at)
        .collect::<Vec<_>>();
    let formats = |at: usize| {
        uses.iter()
            .any(|&used| at + reach >= used && at <= used + NEAR)
    };
    let ids = (0..code.steps.len())
        .filter(|&at| formats(at))
        .filter_map(|at| {
            let (_, base, offset) = load(&code.steps[at])?;
            code.stack(at, base, offset)
        })
        .collect::<Vec<_>>();
    let mut called = code
        .steps
        .iter()
        .enumerate()
        .filter(|&(at, _)| !formats(at))
        .filter_map(|(at, step)| {
            let target = callee(step).filter(|target| !formatters.contains(target))?;
            match code.regs[at][usize::from(first)] {
                Val::Spilled { slot, bias: 0 } if ids.contains(&slot) => Some(target),
                _ => None,
            }
        })
        .collect::<Vec<_>>();
    called.sort_unstable();
    called.dedup();
    called
}

/// The call adding the node the builder call at `built` returned to the row:
/// the row spills the node, copies it into a frame struct, and hands the
/// struct's address to the next call as its second argument. Linux
/// 2.0.100825 keeps the node in a callee-saved register instead, storing it
/// into the struct straight from there.
fn adds_name(isa: Isa, code: &Code, built: usize) -> Option<usize> {
    let second = isa.arg(1)?;
    let end = code.steps.len();
    let stored_within = |from: usize, reach: usize, reg: Reg| {
        (from + 1..end.min(from + reach))
            .take_while(|&at| at == from + 1 || code.steps[at - 1].writes & 1 << reg == 0)
            .find_map(|at| {
                let (value, base, offset) = store(&code.steps[at])?;
                (value == reg)
                    .then(|| code.stack(at, base, offset))
                    .flatten()
                    .map(|slot| (at, slot))
            })
    };
    let stored = |from: usize, reg: Reg| stored_within(from, NEAR, reg);
    let reloaded = || {
        let (spilled, slot) = stored(built, isa.ret())?;
        (spilled + 1..end.min(spilled + CHILD_REACH)).find_map(|at| {
            let (reg, base, offset) = load(&code.steps[at])?;
            (code.stack(at, base, offset) == Some(slot)).then_some((at, reg))
        })
    };
    let held = || {
        (built + 1..end.min(built + NEAR)).find_map(|at| match code.steps[at].op {
            Op::Move { dst, src }
                if src == isa.ret() && SAVED.iter().any(|&(reg, _)| reg == dst) =>
            {
                Some((at, dst))
            }
            _ => None,
        })
    };
    let (copied, field) = reloaded()
        .and_then(|(loaded, reg)| stored(loaded, reg))
        .or_else(|| {
            let (moved, reg) = held()?;
            stored_within(moved, CHILD_REACH, reg)
        })?;
    (copied + 1..end.min(copied + CALL_REACH))
      .find(|&at| callee(&code.steps[at]).is_some())
      .filter(|&at| {
         matches!(code.regs[at][usize::from(second)], Val::Stack(start) if (0..0x40).contains(&(field - start)))
      })
}

/// [`adds_name`] where macOS 2.0.100825 keeps the node in a callee-saved
/// register instead of spilling it, and copies it from there into the parts.
fn adds_kept_name(isa: Isa, code: &Code, built: usize) -> Option<usize> {
    if isa != Isa::Aarch64 {
        return None;
    }
    let second = isa.arg(1)?;
    let end = code.steps.len();
    let (moved, kept) =
        (built + 1..end.min(built + NEAR)).find_map(|at| match code.steps[at].op {
            Op::Move { dst, src } if src == isa.ret() && (19..=28).contains(&dst) => {
                Some((at, dst))
            }
            _ => None,
        })?;
    let mut field = None;
    for at in moved + 1..end.min(moved + CHILD_REACH) {
        if let Some((value, base, offset)) = store(&code.steps[at])
            && value == kept
            && let Some(slot) = code.stack(at, base, offset)
        {
            field = Some((at, slot));
            break;
        }
        if code.steps[at].writes & 1 << kept != 0 {
            return None;
        }
    }
    let (copied, field) = field?;
    (copied + 1..end.min(copied + CALL_REACH))
      .find(|&at| callee(&code.steps[at]).is_some())
      .filter(|&at| {
         matches!(code.regs[at][usize::from(second)], Val::Stack(start) if (0..0x40).contains(&(field - start)))
      })
}

/// [`member_row`] in one function loading the id template.
fn member_row_in(
    ix: &Index<'_>,
    func: Func<'_>,
    anchors: &[usize],
    env_arg: Reg,
    id_arg: Reg,
) -> Found<MemberRow> {
    let isa = ix.isa;
    let code = Code::new(ix, func.flat_steps());
    let template = code
        .steps
        .iter()
        .position(|step| loaded(step).is_some_and(|target| anchors.contains(&target)))
        .ok_or("member row template load not found")?;
    let id = (template.saturating_sub(NEAR)..template)
        .rev()
        .find(|&at| code.steps[at].writes & 1 << id_arg != 0)
        .and_then(|at| {
            let (reg, base, offset) = load(&code.steps[at])?;
            code.stack(at, base, offset).filter(|_| reg == id_arg)
        })
        // The row's own id argument is reloaded from its home slot close to the template on
        // every build this was written against, but a newer `format_args!` codegen (seen live on
        // Canary 2.0.101441) builds the template through hashing far from where the id last
        // moves, past `NEAR`. [`Code::entry_slot`] finds the same home slot directly instead.
        .or_else(|| code.entry_slot(id_arg, HEAD))
        .ok_or("member row id slot not found")?;
    let mut found = Vec::new();
    for (at, step) in code.steps.iter().enumerate() {
        let Some((value, base, offset)) = store(step) else {
            continue;
        };
        let Some(field) = code.stack(at, base, offset) else {
            continue;
        };
        // A newer build (seen live, Canary 2.0.101441) reloads the id through its home slot
        // before this store instead of taking its address directly: the reload tracks as
        // `Val::Spilled` (the slot's own value), not `Val::Stack` (the slot's own address), even
        // though it is carrying the same id either way.
        if !matches!(
            code.regs[at][usize::from(value)],
            Val::Stack(at) if at == id
        ) && !matches!(
            code.regs[at][usize::from(value)],
            Val::Spilled { slot, bias: 0 } if slot == id
        ) {
            continue;
        }
        found.extend(
            (at + 1..code.steps.len().min(at + CALL_REACH)).find_map(|call| {
                let closure = callee(&code.steps[call])?;
                // `env_arg`'s own register can hold a different call's own argument by the call
                // site itself (seen live, 2.4.32): read it where it is still this field's own
                // base, right at the store that found it, not at the call it leads to.
                let env = field - code.stack(at, env_arg, 0)?;
                (1..=ENV_REACH)
                    .contains(&env)
                    .then_some((closure, env.cast_unsigned()))
            }),
        );
    }
    found.sort_unstable();
    found.dedup();
    let mut rows = found
        .into_iter()
        .filter_map(|(closure, env)| {
            let name = match isa {
                Isa::X86_64 { win64 } => name_calls(ix, closure, win64, env).ok()?,
                _ => {
                    reads_user(ix, closure, env).then_some(MemberName::Closure { closure, env })?
                }
            };
            Some(MemberRow {
                func: func.start,
                name,
                window: None,
            })
        })
        .collect::<Vec<_>>();
    match rows.len() {
        1 => {
            let mut row = rows.remove(0);
            row.window = super::entry_hookable(ix, func.start)
                .and_then(|()| super::gpui::current_view(ix))
                .ok()
                .and_then(|view| super::gpui::direct_arg(ix, &code.steps, view));
            Ok(row)
        }
        count => Err(format!("member name closure matched {count} times")),
    }
}

/// The closure's `Div::child` calls adding the element its name row was
/// returned into, in every branch. Styled names first wrap the name from the
/// environment with the same `Div::child`, which those calls skip.
fn name_calls(ix: &Index<'_>, closure: usize, win64: bool, env: usize) -> Found<MemberName> {
    let isa = ix.isa;
    let env_arg = isa.slot_arg(1).ok_or("no argument registers")?;
    let (frame_reg, frame) = x86_frame(win64);
    let code = Code::new(ix, ix.func(closure)?.steps());
    let (saved, held, frame, closure_slot) = code
        .steps
        .iter()
        .enumerate()
        .take(NEAR + 4)
        .find_map(|(at, step)| {
            if let Op::Move { dst, src } = step.op
                && src == env_arg
            {
                let &(_, register) = SAVED.iter().find(|&&(reg, _)| reg == dst)?;
                return Some((at, Some(dst), Frame::Reg(register), None));
            }
            let (value, base, offset) = store(step)?;
            let slot = usize::try_from(offset).ok()?;
            (value == env_arg && base == frame_reg).then_some((at, None, frame, Some(slot)))
        })
        .ok_or("member name closure keeps no environment")?;
    let calls = (0..code.steps.len())
        .filter_map(|at| Some((at, callee(&code.steps[at])?, code.stack(at, env_arg, 0)?)))
        .filter(|&(at, _, slot)| {
            // macOS copies each half as two 8-byte stores.
            let copied = |half: isize| {
                (at.saturating_sub(NEAR)..at).any(|copy| {
                    let stored = match (vector(ix, &code.steps[copy]), store(&code.steps[copy])) {
                        (Some((false, _, base, offset)), _) | (_, Some((_, base, offset))) => {
                            code.stack(copy, base, offset)
                        }
                        _ => None,
                    };
                    stored == Some(slot + half)
                })
            };
            copied(0) && copied(16)
        })
        .collect::<Vec<_>>();
    let &(_, child, _) = calls.first().ok_or("member name adds no element")?;
    let sites = calls
        .iter()
        .filter(|&&(at, target, slot)| {
            (target == child || same_code(ix, target, child))
                && hookable(ix, &code.steps[at])
                && returned_into(ix, &code, 0, at, slot, false).is_some()
        })
        .map(|&(at, ..)| at)
        .collect::<Vec<_>>();
    let &last = sites.last().ok_or("member name calls not found")?;
    if let Some(reg) = held {
        let between = code
            .steps
            .get(saved + 1..last)
            .ok_or("member name calls precede the environment save")?;
        if between.iter().any(|step| step.writes & 1 << reg != 0) {
            return Err("member name closure overwrites its environment".to_owned());
        }
    }
    Ok(MemberName::Calls {
        sites: sites.into_iter().map(|at| code.steps[at].at).collect(),
        frame,
        closure_slot,
        env,
    })
}

/// Whether `closure`, of 100 instructions or more, reads the user id behind
/// `[x1+env]`.
fn reads_user(ix: &Index<'_>, closure: usize, env: usize) -> bool {
    let Ok(func) = ix.func(closure) else {
        return false;
    };
    let steps = func.flat_steps();
    let mut reads = false;
    let mut index = 0;
    flow::follow(ix.isa, &steps, 1, |step, holds| {
        index += 1;
        let Some((ptr, base, offset)) = load(step) else {
            return;
        };
        if !holds(base) || offset.cast_unsigned() != env {
            return;
        }
        for next in steps[index..].iter().take(4) {
            if matches!(load(next), Some((_, base, 0)) if base == ptr) {
                reads = true;
            }
            if next.writes & 1 << ptr != 0 || flow::calls(next) {
                break;
            }
        }
    });
    func.size() / 4 >= 100 && reads
}

struct DmRender<'ix> {
    row: Func<'ix>,
    name_box: Func<'ix>,
    boxes: Vec<usize>,
    status: Vec<usize>,
    inlined: bool,
}

fn dm_render<'ix>(ix: &'ix Index<'_>) -> Found<DmRender<'ix>> {
    let boxes = ix.text(DM_NAME_BOX);
    let name_box = one_loader(ix, &boxes, "DM name box")?;
    let status = ix
        .text(DM_STATUS)
        .into_iter()
        .flat_map(|anchor| ix.loads_of(anchor..anchor + 1))
        .map(|(site, _)| site)
        .collect::<Vec<_>>();
    let loads_status = |func: &Func<'_>| {
        status
            .iter()
            .any(|site| (func.start..func.end).contains(site))
    };
    let inlined = loads_status(&name_box);
    let row = if inlined {
        name_box
    } else {
        name_box.flat_callers().one("DM row")?
    };
    if !loads_status(&row) {
        return Err("DM row does not load dm-status".to_owned());
    }
    Ok(DmRender {
        row,
        name_box,
        boxes,
        status,
        inlined,
    })
}

/// The DM row's renderer: the function loading `dm-status`.
pub(super) fn dm_row_func<'ix>(ix: &'ix Index<'_>) -> Found<Func<'ix>> {
    dm_render(ix).map(|render| render.row)
}

pub(super) fn dm_app_accessor(ix: &Index<'_>) -> Option<usize> {
    super::gpui::context_app_accessor(ix, &dm_render(ix).ok()?.row)
}

/// Locates [`DmRow`]: the call adding the box built around the recipient's
/// name to the row, which loads `dm-status` for the presence dot. ELF builds
/// inline the box into the row.
pub fn dm_row(ix: &Index<'_>) -> Found<DmRow> {
    let isa = ix.isa;
    let element = isa.slot_arg(1).ok_or("no argument registers")?;
    let DmRender {
        row,
        name_box,
        boxes,
        status,
        inlined,
    } = dm_render(ix)?;
    let code = Code::new(ix, row.flat_steps());
    let box_steps = name_box.flat_steps();
    let anchor = code
        .steps
        .iter()
        .position(|step| {
            if inlined {
                loaded(step).is_some_and(|target| boxes.contains(&target))
            } else {
                callee(step) == Some(name_box.start)
            }
        })
        .ok_or("DM name box not found in its row")?;
    let child = (anchor + 1..code.steps.len().min(anchor + 1 + CHILD_REACH))
        .find_map(|at| {
            let target = callee(&code.steps[at])?;
            returned_into(ix, &code, anchor, at, code.stack(at, element, 0)?, false)?;
            let inner = if inlined {
                &code.steps[anchor..at]
            } else {
                &box_steps[..]
            };
            let in_box = inner
                .iter()
                .filter_map(callee)
                .any(|other| other == target || same_code(ix, other, target));
            (in_box && is_child(ix, target)).then_some((at, target))
        })
        .ok_or("DM name child call not found");
    let (call, child) = match child {
        Ok(found) => found,
        Err(why) => return dm_node_row(ix, &row, &status).map_err(|node| format!("{why}; {node}")),
    };
    let in_row = |step: &&Step| (row.start..row.end).contains(&step.at);
    let site = match Some(&code.steps[call]).filter(in_row) {
        Some(step) => step.at,
        None => {
            code.steps[..call]
                .iter()
                .rfind(in_row)
                .ok_or("DM name child call is outlined")?
                .at
                + 4
        }
    };
    let (some, user, recipient, window) = if let Isa::X86_64 { win64 } = isa {
        if !hookable(ix, &code.steps[call]) {
            return Err("DM name child call cannot be hooked".to_owned());
        }
        let (base, frame) = x86_frame(win64);
        let at = code.steps.iter().position(|step| status.contains(&step.at));
        let (some, user) = at
            .and_then(|at| option_user(ix, &code.steps, at, base))
            .ok_or_else(|| format!("DM recipient slots not decoded in {:#x}", row.start))?;
        let window = isa
            .slot_arg(2)
            .filter(|_| super::gpui::context_app_accessor(ix, &row).is_some())
            .and_then(|incoming| {
                super::gpui::argument_spill(ix, &code.steps, call, base, incoming)
            });
        (some, user, Recipient::Frame(frame), window)
    } else {
        let (some, user) = dm_props(isa, &code.steps, 1)
            .ok_or_else(|| format!("DM recipient props not decoded in {:#x}", row.start))?;
        (some, user, Recipient::Props { child, arg: 1 }, None)
    };
    Ok(DmRow {
        func: row.start,
        site,
        some,
        user,
        recipient,
        window,
        node: None,
    })
}

/// [`DmRow`] where the row is built of UI nodes: the name box is a node with the `dm-name-box` id,
/// built on by calls that take it first and give it back, until a `child_node` call adds it to
/// its parent ([`node_site`]). The recipient is read from the frame as on the `Div` rows.
///
/// On arm64 (macOS Canary 2.0.102295 on) the recipient stays in the row's props, which come in
/// its first argument there: the runtime hooks the row's entry and `child_node`'s, and tells the
/// box's add by where it returns to.
fn dm_node_row(ix: &Index<'_>, row: &Func<'_>, status: &[usize]) -> Found<DmRow> {
    let steps = row.flat_steps();
    let (at, child_node) = node_site(ix, &steps)?;
    let step = &steps[at];
    let Isa::X86_64 { win64 } = ix.isa else {
        if ix.isa != Isa::Aarch64 || !(row.start..row.end).contains(&step.at) {
            return Err("the DM name box's add cannot be hooked".to_owned());
        }
        let (arg, (some, user)) = [0, 1]
            .into_iter()
            .find_map(|arg| Some((arg, dm_props(ix.isa, &steps, arg)?)))
            .ok_or_else(|| format!("DM recipient props not decoded in {:#x}", row.start))?;
        return Ok(DmRow {
            func: row.start,
            site: step.at,
            some,
            user,
            recipient: Recipient::Props {
                child: child_node,
                arg: usize::from(arg),
            },
            window: None,
            node: Some(child_node),
        });
    };
    if !(row.start..row.end).contains(&step.at) || !hookable(ix, step) {
        return Err("the DM name box's add cannot be hooked".to_owned());
    }
    let (base, frame) = x86_frame(win64);
    let anchor = steps.iter().position(|step| status.contains(&step.at));
    let (some, user) = anchor
        .and_then(|anchor| option_user(ix, &steps, anchor, base))
        .ok_or_else(|| format!("DM recipient slots not decoded in {:#x}", row.start))?;
    Ok(DmRow {
        func: row.start,
        site: step.at,
        some,
        user,
        recipient: Recipient::Frame(frame),
        window: None,
        node: Some(child_node),
    })
}

/// The id of the DM row's name box, a node from Canary 2.0.102293 on.
const DM_NAME_BOX_ID: &[u8] = b"dm-name-box";
/// `ElementId::NamedInteger`'s tag.
const NAMED_INTEGER: u64 = 5;
/// How many steps past the name box's id the call adding the box may be.
const NODE_REACH: usize = 600;

/// The step of the `child_node` call that adds the DM name box to its parent, and its callee.
fn node_site(ix: &Index<'_>, steps: &[Step]) -> Found<(usize, usize)> {
    let regs = regs_of(ix, steps);
    let addr = |at: usize, base: Reg, offset: isize| match regs[at][usize::from(base)] {
        Val::Stack(slot) => Some(slot + offset),
        _ => None,
    };
    let names = ix.text(DM_NAME_BOX_ID);
    let ret = ix.isa.ret();
    let (first, second) = (
        ix.isa.arg(0).ok_or("no argument registers")?,
        ix.isa.arg(1).ok_or("no argument registers")?,
    );
    let saved = callee_saved(ix.isa);
    let mut found = Vec::new();
    for (at, step) in steps.iter().enumerate() {
        let Op::Addr { reg, target } = step.op else {
            continue;
        };
        if !names.contains(&target) {
            continue;
        }
        // The id `(name, integer)`: its name's pointer at `+0x18`, its tag at `+0`.
        let Some(id) = steps[at + 1..steps.len().min(at + NEAR)]
            .iter()
            .enumerate()
            .find_map(|(n, step)| match step.op {
                Op::Store {
                    value: Value::Reg(value),
                    base,
                    offset,
                    size: 8,
                } if value == reg => addr(at + 1 + n, base, offset - 0x18),
                _ => None,
            })
        else {
            continue;
        };
        let tagged = steps[at.saturating_sub(NEAR)..steps.len().min(at + NEAR)]
            .iter()
            .enumerate()
            .any(|(n, step)| match step.op {
                Op::Store {
                    value,
                    base,
                    offset,
                    size: 1,
                } => {
                    let n = at.saturating_sub(NEAR) + n;
                    addr(n, base, offset) == Some(id)
                        && flow::imm_of(value, &regs[n]) == Some(NAMED_INTEGER)
                }
                _ => false,
            });
        if !tagged {
            continue;
        }
        // The call taking the node and that id gives the box back.
        let end = steps.len().min(at + NODE_REACH);
        let Some(named) = (at + 1..end).find(|&n| {
            flow::calls(&steps[n])
                && matches!(regs[n][usize::from(second)], Val::Stack(slot) if slot == id)
        }) else {
            continue;
        };
        let mut regs_held: u32 = 1 << ret;
        let mut slots: Vec<isize> = Vec::new();
        for (n, step) in steps.iter().enumerate().take(end).skip(named + 1) {
            let held = |reg: Reg| regs_held & 1 << reg != 0;
            if flow::calls(step) {
                // On arm64 the first argument is also what a call gives back, so a call taking
                // nothing seems to take the box when it stays in `x0` from the call before; the
                // box's own `child_node` gets it second and its parent first.
                let parent = ix.isa != Isa::Aarch64 || !held(first);
                if held(second)
                    && parent
                    && let Op::Call(callee) = step.op
                    && super::header::is_child_node(ix, callee)
                {
                    found.push((n, callee));
                    break;
                }
                let gives_back = held(first);
                regs_held &= saved;
                if gives_back {
                    regs_held |= 1 << ret;
                }
                continue;
            }
            match step.op {
                Op::Move { dst, src } => {
                    if held(src) {
                        regs_held |= 1 << dst;
                    } else {
                        regs_held &= !(1 << dst);
                    }
                }
                Op::Load {
                    reg,
                    base,
                    offset,
                    size: 8,
                } => {
                    if addr(n, base, offset).is_some_and(|slot| slots.contains(&slot)) {
                        regs_held |= 1 << reg;
                    } else {
                        regs_held &= !(1 << reg);
                    }
                }
                Op::Store {
                    value,
                    base,
                    offset,
                    ..
                } => {
                    if let Some(slot) = addr(n, base, offset) {
                        let from = matches!(value, Value::Reg(reg) if held(reg));
                        slots.retain(|&s| s != slot);
                        if from {
                            slots.push(slot);
                        }
                    }
                    regs_held &= !step.writes;
                }
                _ => regs_held &= !step.writes,
            }
        }
    }
    found.sort_unstable();
    found.dedup();
    match found.as_slice() {
        [one] => Ok(*one),
        [] => Err("the DM name box's node is added nowhere".to_owned()),
        many => Err(format!(
            "the DM name box's node is added {} times",
            many.len()
        )),
    }
}

/// The registers a call keeps, a bit per [`Reg`]: `rbx`, `rbp`, `r12` to `r15`, and on Win64
/// `rsi` and `rdi`; on arm64 `x19` to `x29`.
const fn callee_saved(isa: Isa) -> u32 {
    let common = 1 << 3 | 1 << 5 | 1 << 12 | 1 << 13 | 1 << 14 | 1 << 15;
    match isa {
        Isa::X86_64 { win64: true } => common | 1 << 6 | 1 << 7,
        Isa::Aarch64 => 0x3FF8_0000,
        _ => common,
    }
}

/// Whether `target` can be `Div::child::<AnyElement>`, which on arm64 keeps
/// `x0` and `x8` and converts the child. Windows spills `x0` to the frame.
fn is_child(ix: &Index<'_>, target: usize) -> bool {
    ix.isa != Isa::Aarch64
        || ix.func(target).is_ok_and(|child| {
            let head = child.head(10);
            let keeps = |reg| {
                head.iter().any(|step| match step.op {
                    Op::Move { src, .. } => src == reg,
                    Op::Store {
                        value: Value::Reg(value),
                        base: 29,
                        size: 8,
                        ..
                    } => value == reg,
                    _ => false,
                })
            };
            child.size() / 4 <= 64 && keeps(0) && keeps(8)
        })
}

/// The frame slots after the `dm-status` load at `anchor`: the row copies the
/// option from its props, `mov rax, [r]; mov [frame+some], rax; mov rax,
/// [r+8]; mov [frame+user], rax`, and tests `cmp qword ptr [frame+some], 0`.
fn option_user(ix: &Index<'_>, steps: &[Step], anchor: usize, base: Reg) -> Option<(usize, usize)> {
    // `(register, frame offset)`. The copies go through `rax` up to build 2383,
    // which uses `rcx`.
    let frame_slot = |found: Option<(Reg, Reg, isize)>| match found? {
        (reg, from, offset) if from == base => Some((reg, offset)),
        _ => None,
    };
    let (_, user) = steps
        .get(anchor..)?
        .iter()
        .take(8)
        .find_map(|step| frame_slot(load(step)))?;
    let at = steps
        .iter()
        .position(|step| frame_slot(store(step)).is_some_and(|(_, at)| at == user))?;
    let (user_reg, _) = frame_slot(store(&steps[at]))?;
    // The id is the option's second word: at `+8` of the props up to Canary 2.0.102280, deeper in
    // them where the row is built of nodes (`+0x40`, Canary 2.0.102293).
    let (id, from, id_at) = load(steps.get(at.checked_sub(1)?)?)?;
    let tag_offset = id_at.checked_sub(8).filter(|&offset| offset >= 0)?;
    if id != user_reg {
        return None;
    }
    // The tag's load from the props sits just above the id's; 2.0.3 keeps it
    // in a callee-saved register and spills it to the frame later.
    let tag_at = (at.saturating_sub(NEAR)..at - 1).rev().find(|&before| {
        matches!(load(&steps[before]), Some((_, base, offset)) if base == from && offset == tag_offset)
    })?;
    let (tag, props, _) = load(&steps[tag_at])?;
    let spill = steps[tag_at + 1..]
        .iter()
        .take_while(|step| step.writes & 1 << tag == 0)
        .position(|step| frame_slot(store(step)).is_some_and(|(reg, _)| reg == tag))?
        + tag_at
        + 1;
    let (_, some) = frame_slot(store(&steps[spill]))?;
    // The tag is tested in its frame slot; Stable 2.0.101989 keeps it in a callee-saved register
    // (`r12`) and tests the register right before it spills it (`test r12, r12`, then the
    // spill, then `je` past the recipient's part).
    let tested = steps.iter().any(|step| {
        step.op
            == Op::CmpMem {
                base,
                offset: some,
                size: 8,
                value: 0,
            }
    }) || steps[spill.saturating_sub(TESTED_BEFORE_SPILL)..spill]
        .iter()
        .any(|step| tests_itself(ix, step, tag));
    (props == from && tested).then_some((usize::try_from(some).ok()?, usize::try_from(user).ok()?))
}

/// How many steps before the tag's spill its register may be tested.
const TESTED_BEFORE_SPILL: usize = 2;

/// Whether `step` is x86's `test reg, reg` on `reg` itself.
fn tests_itself(ix: &Index<'_>, step: &Step, reg: Reg) -> bool {
    if !matches!(step.native, Native::X86(Mnemonic::Test)) {
        return false;
    }
    let Some(code) = ix.image.read(step.at, usize::from(step.len)) else {
        return false;
    };
    let insn = Decoder::with_ip(64, code, step.at as u64, DecoderOptions::NONE).decode();
    insn.op0_kind() == OpKind::Register
        && insn.op1_kind() == OpKind::Register
        && insn.op0_register() == insn.op1_register()
        && insn.op0_register().is_gpr64()
        && insn.op0_register().number() == usize::from(reg)
}

/// The recipient's `Option<UserId>` in the props the row takes in `x<arg>`: the
/// first pair loaded from them whose first word is tested as the tag.
fn dm_props(isa: Isa, steps: &[Step], arg: Reg) -> Option<(usize, usize)> {
    let mut found = None;
    let mut index = 0;
    flow::follow(isa, steps, arg, |step, holds| {
        index += 1;
        let Op::LoadPair {
            regs: [some, _],
            base,
            offset,
            size: 8,
        } = step.op
        else {
            return;
        };
        if found.is_some() || !holds(base) {
            return;
        }
        found = tested(steps, index, some)
            .then(|| usize::try_from(offset).ok())
            .flatten();
    });
    found.map(|offset| (offset, offset + 8))
}

/// Whether `reg` is tested as an `Option` tag within 4 steps of `from`, or
/// of its reload after a spill to the stack while it lives (macOS keeps it in a
/// callee-saved register and spills it long after, Windows spills it below
/// `x29`), or through a register copy while one lives (Windows 2.0.100825
/// keeps it in a callee-saved register and tests a copy 280 steps later).
fn tested(steps: &[Step], from: usize, reg: Reg) -> bool {
    /// Past the 280 steps Windows 2.0.100825 keeps the copy.
    const KEPT: usize = 0x200;
    let within = |from: usize, reg: Reg| {
        for step in steps.iter().skip(from).take(4) {
            if matches!(step.native, Native::Arm64(Insn::Tbz { rt, bit: 0, .. } | Insn::Cbz { rt, .. }) if rt == reg)
            {
                return true;
            }
            if step.writes & 1 << reg != 0 || flow::calls(step) {
                return false;
            }
        }
        false
    };
    let live = |step: &&Step| {
        step.writes & 1 << reg == 0
            && !(flow::calls(step) && Isa::Aarch64.caller_saved() & 1 << reg != 0)
    };
    // Windows 2.0.3 also spills through `x19`, set to `sp` in the prologue.
    let sp_copies = steps
        .iter()
        .take(NEAR * 2)
        .filter_map(|step| match step.op {
            Op::Offset { reg, base: 31, .. } | Op::Move { dst: reg, src: 31 } => Some(reg),
            _ => None,
        })
        .collect::<Vec<_>>();
    let frame = |base: Reg| base == 31 || base == 29 || sp_copies.contains(&base);
    let spill =
        steps
            .iter()
            .skip(from)
            .take_while(live)
            .find_map(|step| match (store(step), step.op) {
                (Some((value, base, offset)), _) if value == reg && frame(base) => {
                    Some((base, offset))
                }
                (
                    _,
                    Op::StorePair {
                        values: [first, second],
                        base: 31,
                        offset,
                        size: 8,
                    },
                ) => (first == reg)
                    .then_some((31, offset))
                    .or_else(|| (second == reg).then_some((31, offset + 8))),
                _ => None,
            });
    let copied = || {
        let mut held = 1u32 << reg;
        for step in steps.iter().skip(from).take(KEPT) {
            if let Native::Arm64(Insn::Tbz { rt, bit: 0, .. } | Insn::Cbz { rt, .. }) = step.native
                && held & 1 << rt != 0
            {
                return true;
            }
            let moved = match step.op {
                Op::Move { dst, src } if held & 1 << src != 0 => Some(dst),
                _ => None,
            };
            held &= !step.writes;
            if flow::calls(step) {
                held &= !Isa::Aarch64.caller_saved();
            }
            if let Some(dst) = moved {
                held |= 1 << dst;
            }
            if held == 0 {
                return false;
            }
        }
        false
    };
    within(from, reg)
        || spill.is_some_and(|spill| {
            steps.iter().enumerate().skip(from).any(|(at, step)| {
                matches!(load(step), Some((loaded, base, offset))
               if (base, offset) == spill && within(at + 1, loaded))
            })
        })
        || copied()
}

/// The call from `from` on whose return slot holds what is at the stack
/// address `slot` at `steps[at]`, directly or copied through a vector
/// register once, or on macOS through a general register.
fn returned_into(
    ix: &Index<'_>,
    code: &Code,
    from: usize,
    at: usize,
    slot: isize,
    copied: bool,
) -> Option<usize> {
    let sret = ix.isa.slot()?;
    for index in (from..at).rev() {
        let step = &code.steps[index];
        if flow::calls(step) && code.stack(index, sret, 0) == Some(slot) {
            return Some(index);
        }
        if let Some((false, vreg, base, offset)) = vector(ix, step)
            && code.stack(index, base, offset) == Some(slot)
        {
            if copied {
                return None;
            }
            let (load, source) = (from..index).rev().find_map(|earlier| {
                match vector(ix, &code.steps[earlier])? {
                    (true, loaded, base, offset) if loaded == vreg => {
                        Some((earlier, code.stack(earlier, base, offset)?))
                    }
                    _ => None,
                }
            })?;
            return returned_into(ix, code, from, load, source, true);
        }
        if let Op::Store {
            value,
            base,
            offset,
            ..
        } = step.op
            && code.stack(index, base, offset) == Some(slot)
        {
            let Value::Reg(held) = value else {
                return None;
            };
            if copied || store(step).is_none() {
                return None;
            }
            let (copy, source) =
                (from..index)
                    .rev()
                    .find_map(|earlier| match load(&code.steps[earlier])? {
                        (loaded, base, offset) if loaded == held => {
                            Some((earlier, code.stack(earlier, base, offset)?))
                        }
                        _ => None,
                    })?;
            return returned_into(ix, code, from, copy, source, true);
        }
    }
    None
}

/// A 16-byte vector load or store, `movaps`/`movups` or `ldr`/`str`/`ldp`/`stp`
/// of `q` registers: whether it loads, the vector register, base and offset.
fn vector(ix: &Index<'_>, step: &Step) -> Option<(bool, usize, Reg, isize)> {
    match step.native {
        Native::Arm64(Insn::Other(word)) => {
            let (load, offset) = match word & 0xFFC0_0000 {
                0x3D80_0000 => (false, ((word >> 10) & 0xFFF).cast_signed() as isize * 16),
                0x3DC0_0000 => (true, ((word >> 10) & 0xFFF).cast_signed() as isize * 16),
                0xAD00_0000 | 0xAD40_0000 => {
                    let imm = (((word >> 15) & 0x7F) << 25).cast_signed() >> 25;
                    (word & 0x40_0000 != 0, imm as isize * 16)
                }
                _ => return None,
            };
            Some((
                load,
                (word & 31) as usize,
                ((word >> 5) & 31) as Reg,
                offset,
            ))
        }
        Native::X86(Mnemonic::Movaps | Mnemonic::Movups) => {
            let insn = decode(ix, step)?;
            let load = insn.op0_kind() == OpKind::Register;
            let (xmm, mem) = if load {
                (insn.op0_register(), 1)
            } else {
                (insn.op1_register(), 0)
            };
            let base = insn.memory_base();
            if insn.op_kind(mem) != OpKind::Memory
                || insn.memory_index() != Register::None
                || !base.is_gpr64()
            {
                return None;
            }
            let offset = isize::try_from(insn.memory_displacement64().cast_signed()).ok()?;
            Some((
                load,
                xmm.number(),
                Reg::try_from(base.number()).ok()?,
                offset,
            ))
        }
        _ => None,
    }
}

/// The one function loading any of `anchors`, an arm64 outlined stub's
/// callers in its place.
fn one_loader<'ix>(ix: &'ix Index<'_>, anchors: &[usize], what: &str) -> Found<Func<'ix>> {
    let funcs = loaders(ix, anchors);
    match funcs[..] {
        [func] => Ok(func),
        _ => Err(format!("{what} matched {} times", funcs.len())),
    }
}

/// The functions loading any of `anchors`, an arm64 outlined stub's callers in
/// its place.
fn loaders<'ix>(ix: &'ix Index<'_>, anchors: &[usize]) -> Vec<Func<'ix>> {
    let mut funcs = anchors
        .iter()
        .flat_map(|&anchor| {
            ix.flat_loaders(anchor..anchor + 1)
                .iter()
                .copied()
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    funcs.sort_unstable_by_key(|func| func.start);
    funcs.dedup_by_key(|func| func.start);
    funcs
}

/// Whether functions `first` and `second` run the same instructions up to
/// their first `ret`. ELF builds keep a copy of `Div::child` per crate.
pub(crate) fn same_code(ix: &Index<'_>, first: usize, second: usize) -> bool {
    if ix.isa == Isa::Aarch64 {
        return same_code_arm64(ix, first, second);
    }
    let body = |start: usize| {
        let func = ix.func(start).ok()?;
        let steps = func.head(0x100);
        let end = steps.iter().position(|step| step.op == Op::Ret)?;
        let local = func.start..func.end;
        let shape = |step: &Step| match step.op {
            Op::Branch(target) | Op::Jump(target) if local.contains(&target) => {
                (Op::Branch(target - func.start), None)
            }
            Op::Other => (Op::Other, decode(ix, step)),
            op => (op, None),
        };
        Some(steps[..end].iter().map(shape).collect::<Vec<_>>())
    };
    matches!(ix.isa, Isa::X86_64 { .. })
        && body(first).is_some_and(|steps| Some(steps) == body(second))
}

/// [`same_code`] on arm64: the same words, but for what an instruction reaches relative to itself,
/// which has to be the same address. One without a `ret` may end by jumping on to another.
fn same_code_arm64(ix: &Index<'_>, first: usize, second: usize) -> bool {
    let body = |start: usize| {
        let func = ix.func(start).ok()?;
        let steps = func.head(0x100);
        let local = func.start..func.end;
        let leaves = |step: &Step| matches!(step.op, Op::Jump(target) if !local.contains(&target));
        let end = steps
            .iter()
            .position(|step| step.op == Op::Ret)
            .or_else(|| {
                let whole = steps.len() * 4 == func.size() && steps.last().is_some_and(leaves);
                whole.then_some(steps.len())
            })?;
        steps[..end]
            .iter()
            .map(|step| match step.op {
                Op::Call(_) | Op::Addr { .. } | Op::Global { .. } => Some((step.op, 0)),
                Op::Jump(target) if !local.contains(&target) => Some((step.op, 0)),
                _ => Some((Op::Other, ix.image.read_u32(step.at)?)),
            })
            .collect::<Option<Vec<_>>>()
    };
    body(first).is_some_and(|steps| Some(steps) == body(second))
}

fn decode(ix: &Index<'_>, step: &Step) -> Option<Instruction> {
    let code = ix.image.read(step.at, usize::from(step.len))?;
    let insn = Decoder::with_ip(64, code, step.at as u64, DecoderOptions::NONE).decode();
    (!insn.is_invalid()).then_some(insn)
}

/// Whether `Image::hook_call` can redirect the x86 call `step`.
pub(crate) fn hookable(ix: &Index<'_>, step: &Step) -> bool {
    if ix.isa == Isa::Aarch64 {
        // A direct `bl` (opcode `100101`) is one four-byte instruction the writer can overwrite
        // whole, the same way the x86 call opcodes below are. An indirect `blr` cannot be.
        return step.len == 4
            && ix
                .image
                .read_u32(step.at)
                .is_some_and(|word| word & 0xFC00_0000 == 0x9400_0000);
    }
    match ix.image.read(step.at, 2) {
        Some([0xE8, _]) => step.len == 5,
        Some([0xFF, 0x15]) => step.len == 6,
        _ => false,
    }
}

/// The register x86 frame slots are addressed from, `rbp` on Win64.
const fn x86_frame(win64: bool) -> (Reg, Frame) {
    if win64 {
        (5, Frame::Reg(Register::RBP))
    } else {
        (4, Frame::Stack)
    }
}

const fn loaded(step: &Step) -> Option<usize> {
    match step.op {
        Op::Addr { target, .. } | Op::Global { target, .. } => Some(target),
        _ => None,
    }
}

const fn callee(step: &Step) -> Option<usize> {
    match step.op {
        Op::Call(target) => Some(target),
        _ => None,
    }
}

/// `(reg, base, offset)` of an 8-byte load.
const fn load(step: &Step) -> Option<(Reg, Reg, isize)> {
    match step.op {
        Op::Load {
            reg,
            base,
            offset,
            size: 8,
        } => Some((reg, base, offset)),
        _ => None,
    }
}

/// `(value, base, offset)` of an 8-byte register store.
const fn store(step: &Step) -> Option<(Reg, Reg, isize)> {
    match step.op {
        Op::Store {
            value: Value::Reg(value),
            base,
            offset,
            size: 8,
        } => Some((value, base, offset)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(at: usize, native: Mnemonic, op: Op) -> Step {
        Step {
            at,
            len: 2,
            op,
            writeback: None,
            writes: 0,
            native: Native::X86(native),
        }
    }

    /// `cmp byte [rbp + 8], 0`, `jump` to `to`, a move and a call at 0x16.
    fn asked(jump: Mnemonic, to: usize) -> [Step; 4] {
        let flag = Op::CmpMem {
            base: 5,
            offset: 8,
            size: 1,
            value: 0,
        };
        [
            step(0x10, Mnemonic::Cmp, flag),
            step(0x12, jump, Op::Branch(to)),
            step(0x14, Mnemonic::Mov, Op::Move { dst: 1, src: 6 }),
            step(0x16, Mnemonic::Call, Op::Call(0x900)),
        ]
    }

    #[test]
    fn a_flag_that_skips_the_call_when_unset_is_the_owners() {
        assert_eq!(asked_before(&asked(Mnemonic::Je, 0x40), 3), Some((0, 5, 8)));
    }

    /// A macOS row renderer calling its crown (word 11) and its name builder (word 12), with
    /// `keep` after the owner flag's load into `w25` and `asked` before the crown.
    fn arm64_owner(keep: u32, asked: [u32; 2]) -> Option<(usize, usize)> {
        let words = [
            0xD101_03FF, // sub sp, sp, #0x40
            0x394A_7819, // ldrb w25, [x0, #0x29e]
            keep,
            0xF941_3808, // ldr x8, [x0, #0x270]
            0xF900_0BE8, // str x8, [sp, #0x10]
            asked[0],
            asked[1],
            0x9400_0004, // bl <crown>
            0xF940_0BE0, // ldr x0, [sp, #0x10]
            0x9400_0003, // bl <builder>
            0xD65F_03C0,
            0xD65F_03C0,
            0xD65F_03C0,
        ];
        crate::index::test_image::arm64_functions(&words, &[0, 11, 12], |ix| {
            let at = |word: usize| crate::index::test_image::BASE + word * 4;
            let code = Code::new(ix, ix.func(at(0)).unwrap().steps());
            owner_in(ix.isa, &code, at(12), &[at(11)])
        })
    }

    #[test]
    fn arm64_reads_the_owner_flag_and_the_id_a_row_keeps() {
        const NOP: u32 = 0xD503_201F;
        const OTHER: u32 = 0x3600_0048; // tbz w8, #0, <past the crown>
        let read = Some((0x270, 0x29E));
        // cbz w25, <past the crown>
        assert_eq!(arm64_owner(NOP, [0x3400_0079, OTHER]), read);
        // str w25, [sp, #0x18]; ldr w9, [sp, #0x18]; cbz w9, <past the crown>
        assert_eq!(arm64_owner(0xB900_1BF9, [0xB940_1BE9, 0x3400_0049]), read);
        // mov w25, #1 in between: no longer the item's.
        assert_eq!(arm64_owner(0x5280_0039, [0x3400_0079, OTHER]), None);
        // cbnz w25: the crown is for who is not the owner.
        assert_eq!(arm64_owner(NOP, [0x3500_0079, OTHER]), None);
        // cbz w25, <the crown>: it runs either way.
        assert_eq!(arm64_owner(NOP, [0x3400_0059, OTHER]), None);
        // Nothing of the item is asked.
        assert_eq!(arm64_owner(NOP, [NOP, OTHER]), None);
    }

    #[test]
    fn a_flag_that_does_not_decide_about_the_call_is_refused() {
        // It skips only what comes before the call.
        assert_eq!(asked_before(&asked(Mnemonic::Je, 0x14), 3), None);
        assert_eq!(asked_before(&asked(Mnemonic::Je, 0x16), 3), None);
        // The call runs when it is unset.
        assert_eq!(asked_before(&asked(Mnemonic::Jne, 0x40), 3), None);
        // Something else comes between the compare and the jump.
        let mut apart = asked(Mnemonic::Je, 0x40);
        apart.swap(1, 2);
        assert_eq!(asked_before(&apart, 3), None);
    }
}

#[cfg(test)]
mod props_tests {
    use super::{Isa, dm_props};
    use crate::index::test_image::{BASE, arm64};

    /// The recipient's pair is read from the argument asked for: the second on a `Div` row, the
    /// first on macOS Canary 2.0.102295's row of nodes.
    #[test]
    fn arm64_reads_the_recipient_from_the_props_argument() {
        let read = |keep: u32, arg| {
            let words = [
                keep,
                0xA943_A728, // ldp x8, x9, [x25, #0x38]
                0x3600_0048, // tbz w8, #0, +8
                0xA901_2BE9, // stp x9, x10, [sp, #0x10]
                0xD65F_03C0, // ret
            ];
            arm64(&words, |ix| {
                dm_props(Isa::Aarch64, &ix.func(BASE).unwrap().flat_steps(), arg)
            })
        };
        let (first, second) = (0xAA00_03F9, 0xAA01_03F9); // mov x25, x0; mov x25, x1
        assert_eq!(read(first, 0), Some((0x38, 0x40)));
        assert_eq!(read(first, 1), None);
        assert_eq!(read(second, 1), Some((0x38, 0x40)));
        assert_eq!(read(second, 0), None);
    }
}

#[cfg(test)]
mod copy_tests {
    use super::{SAME_CALLS, alike, is_copy, same_code};
    use crate::index::test_image::{BASE, arm64_functions};

    /// `mov x2, #0x4f8; bl <callee>; cbz x0, +8; nop; ret` at word `at`.
    fn body(at: u32, callee: u32) -> [u32; 5] {
        let by = callee.wrapping_sub(at + 1) & 0x03FF_FFFF;
        [
            0xD280_9F02,
            0x9400_0000 | by,
            0xB400_0040,
            0xD503_201F,
            0xD65F_03C0,
        ]
    }

    #[test]
    fn arm64_copies_call_the_same_functions() {
        // Three functions: the first two call the one at word 15, the third the one at 25.
        let mut words = [body(0, 15), body(5, 15), body(10, 25)].concat();
        words.extend([0xD503_201F; 9]);
        words.push(0xD65F_03C0);
        words.extend([0xD503_201F; 9]);
        words.push(0xD65F_03C0);
        arm64_functions(&words, &[0, 5, 10, 15, 25], |ix| {
            assert!(same_code(ix, BASE, BASE + 5 * 4));
            assert!(!same_code(ix, BASE, BASE + 10 * 4));
        });
    }

    #[test]
    fn arm64_code_is_alike_whatever_it_calls() {
        let mut words = [body(0, 15), body(5, 25), body(10, 15)].concat();
        words[10] = 0xD280_A002; // mov x2, #0x500
        words.extend([0xD503_201F; 9]);
        words.push(0xD65F_03C0);
        words.extend([0xD503_201F; 9]);
        words.push(0xD65F_03C0);
        arm64_functions(&words, &[0, 5, 10, 15, 25], |ix| {
            assert!(alike(ix, BASE, BASE + 5 * 4));
            assert!(!alike(ix, BASE, BASE + 10 * 4));
        });
    }

    /// macOS Canary 2.0.102348: one copy of the name builder has a frame of its own.
    #[test]
    fn arm64_copies_with_frames_of_their_own_are_told_by_their_calls() {
        const LEN: u32 = 24;
        const SHARED: u32 = 3 * LEN;
        const KEEPS: u32 = 0xAA00_03F4; // mov x20, x0
        // A function at word `at`, its frame `frame`, that calls `SHARED` and its own helper by
        // turns; `swap` is a call it makes to the other instead.
        let function = |at: u32, frame: u32, keeps: u32, helper: u32, swap: Option<u32>| {
            let mut words = vec![0xD503_201F; LEN as usize];
            words[0] = frame;
            words[1] = keeps;
            for n in 0..SAME_CALLS as u32 {
                let shared = (n % 2 == 0) != (swap == Some(n));
                let to = if shared { SHARED } else { helper };
                words[2 + n as usize] = 0x9400_0000 | (to - (at + 2 + n));
            }
            words[LEN as usize - 1] = 0xD65F_03C0;
            words
        };
        let same = |keeps: u32, swap: Option<u32>| {
            let mut words = function(0, 0xD101_03FF, KEEPS, SHARED + 2, None);
            words.extend(function(LEN, 0xD102_03FF, keeps, SHARED + 4, swap));
            words.resize(SHARED as usize + 6, 0xD65F_03C0);
            let starts = [0, LEN, SHARED, SHARED + 2, SHARED + 4].map(|n| n as usize);
            arm64_functions(&words, &starts, |ix| {
                let (first, second) = (BASE, BASE + 4 * LEN as usize);
                assert!(!alike(ix, first, second));
                is_copy(ix, first, second)
            })
        };
        assert!(same(KEEPS, None));
        // Another argument kept, or one call of another function.
        assert!(!same(0xAA01_03F4, None)); // mov x20, x1
        assert!(!same(KEEPS, Some(4)));
        assert!(!same(KEEPS, Some(5)));
    }

    #[test]
    fn arm64_copies_without_a_return_jump_on_to_the_same_function() {
        // `mov x0, #n; b <there>`: the first two go to word 6, the third to word 7.
        let jumps = |at: u32, to: u32| [0xD280_0020, 0x1400_0000 | (to - at - 1)];
        let mut words = [jumps(0, 6), jumps(2, 6), jumps(4, 7)].concat();
        words.extend([0xD65F_03C0; 2]);
        arm64_functions(&words, &[0, 2, 4, 6, 7], |ix| {
            assert!(same_code(ix, BASE, BASE + 2 * 4));
            assert!(!same_code(ix, BASE, BASE + 4 * 4));
        });
    }
}

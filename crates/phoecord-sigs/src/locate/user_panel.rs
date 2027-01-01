//! The user area's panel stack, where `phoenix.ui.addUserPanel` draws.
//!
//! `discord-desktop/src/ui/user_panel.rs` renders the stack that holds the
//! voice, activity and account panels above the channel list's foot, a div it
//! names `user-panels` (labelled "User status and settings"). The runtime marks
//! that render and catches the name through its `Div::id` detour, which puts
//! the plugin panels first among the stack's children. The stack's background
//! is a later child that would paint over them, so the runtime also takes the
//! render's last call, which wraps the finished stack into the element it
//! returns, and moves them to just before the account row there.
//!
//! Canary 2.0.101917 (Windows) returns the stack `Div` itself: the render's
//! last call is `Div::child`, straight into the return slot. There is nothing
//! to wrap, and the stack is reached in the slot once the render is back. So do macOS builds
//! (seen on 2.0.102170, 2.0.102253 and 2.0.102263), whose render takes `x0` to `x5` and the slot
//! in `x8`.
//!
//! Canary 2.0.102293 on (Windows and Linux) builds the stack of UI nodes: the render (the one
//! loading `user-panels-host`) takes no return slot and gives a node back, which its one caller,
//! the account panel's render, turns into an element with the next call, `into_any(out, node) ->
//! out`. That call is where the runtime reaches the stack ([`NodeCall`]): it wraps the element in
//! a `Div` of its own and draws on that. macOS Canary 2.0.102295 on does the same on arm64: the
//! node comes back in `x0` and `into_any` makes the element through `x8`.

use crate::{
    Found,
    index::{Func, Index, Isa, Op, Reg, Step, Value, flow},
};

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct UserPanel {
    /// The render, which takes five arguments and returns its element through
    /// the return slot.
    pub render: usize,
    /// The call that wraps the finished stack, or `None` when the render
    /// returns the stack `Div` as it is.
    pub wrap: Option<Wrap>,
    /// Where the render gives a UI node back: the call making an element of it.
    #[serde(default)]
    pub node: Option<NodeCall>,
}

/// The call in the render's one caller that makes the element of the node the render gave back.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NodeCall {
    /// The `call` itself (a `call rel32`, or on Linux `call [rip + slot]`), which the runtime
    /// redirects; on arm64 the `bl`, whose return address tells it at `into_any`'s entry.
    pub call: usize,
    /// What it reaches: `into_any(out: &mut AnyElement, node) -> out`; on arm64 past a branch
    /// island, `out` in `x8` and the node in `x0`.
    pub into_any: usize,
}

/// The literal only the stack's render loads.
const HOST: &[u8] = b"user-panels-host";
/// How many steps after the render's call the caller makes the element.
const NODE_REACH: usize = 6;

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct Wrap {
    /// The render's call that wraps the finished stack `Div` into the returned
    /// element, which x86 builds redirect.
    pub call: usize,
    /// What that call reaches, which arm64 builds hook and tell this call from
    /// the others by its return address.
    pub wrapper: usize,
}

/// The user panel render: the one function naming the `user-panels` stack
/// with one caller (the user panel view), so a shared helper is never taken,
/// and the wrap call below. Stable 2.0.101321 also sets the `user-panels` id
/// and label in two small builder helpers the render reaches, which make no
/// such call.
pub fn user_panels(ix: &Index<'_>) -> Found<UserPanel> {
    let loaders = ix.literal(b"user-panels");
    if loaders.is_empty() {
        return Err("user panel render matched 0 times".to_owned());
    }
    let mut found = Vec::new();
    let mut why = Vec::new();
    for render in loaders.iter() {
        match render_parts(ix, render) {
            Ok(panel) => found.push(panel),
            Err(err) => match node_parts(ix, render) {
                Ok(Some(panel)) => found.push(panel),
                Ok(None) => why.push(err),
                Err(node) => why.push(format!("{err}; as a node: {node}")),
            },
        }
    }
    match found[..] {
        [panel] => Ok(panel),
        [] => Err(why.join("; ")),
        _ => Err(format!("user panel render matched {} times", found.len())),
    }
}

/// The render's wrap call and what it reaches, if `render` is the render.
fn render_parts(ix: &Index<'_>, render: &Func<'_>) -> Found<UserPanel> {
    let count = render.callers().iter().count();
    if count != 1 {
        return Err(format!(
            "user panel render {render:?} has {count} callers, not 1"
        ));
    }
    let steps = render.flat_steps();
    let last = last_call(ix.isa, &steps, DivFrom::Setup)
        .map(|found| (found, false))
        .or_else(|err| {
            last_call(ix.isa, &steps, DivFrom::Earlier)
                .map(|found| (found, true))
                .map_err(|_| err)
        });
    let ((call, target), returned) =
        last.map_err(|err| format!("user panel render {render:?}: {err}"))?;
    let wrapper = render
        .through_outlined(target)
        .ok_or_else(|| format!("the wrap call at {call:#x} reaches no function"))?;
    // Only a call known to leave a `Div` in the slot lets the runtime write there. arm64 sets
    // `Div::child`'s arguments up right before it as it would the wrapper's, so there what the
    // call reaches tells.
    let child = is_child(ix.isa, &ix.func(wrapper)?.steps());
    if returned && !child {
        return Err(format!(
            "user panel render {render:?}: the last call at {call:#x} is not Div::child"
        ));
    }
    let returned = returned || ix.isa == Isa::Aarch64 && child;
    Ok(UserPanel {
        render: render.start,
        wrap: (!returned).then_some(Wrap { call, wrapper }),
        node: None,
    })
}

/// The render as it gives a node back, if `render` loads [`HOST`] (`Ok(None)` when it does not):
/// its one caller's next call takes a local's address first and the node the render returned
/// second, set up right before it.
fn node_parts(ix: &Index<'_>, render: &Func<'_>) -> Found<Option<UserPanel>> {
    if !ix.literal(HOST).iter().any(|f| f.start == render.start) {
        return Ok(None);
    }
    if ix.isa == Isa::Aarch64 {
        return node_parts_arm64(ix, render).map(Some);
    }
    let caller = render.callers().one("user panel render's caller")?;
    let steps = caller.steps();
    let at = steps
        .iter()
        .position(|step| step.op == Op::Call(render.start))
        .ok_or("the caller's call of the render is outlined")?;
    let (Some(out), Some(node)) = (ix.isa.arg(0), ix.isa.arg(1)) else {
        return Err("no argument registers".to_owned());
    };
    let ret = ix.isa.ret();
    let next = steps[at + 1..]
        .iter()
        .take(NODE_REACH)
        .position(|step| matches!(step.op, Op::Call(_)))
        .map(|i| at + 1 + i)
        .ok_or("no call makes an element of the node")?;
    let setup = &steps[at + 1..next];
    let last = |reg: Reg| {
        setup
            .iter()
            .rfind(|step| step.writes & 1 << reg != 0)
            .map(|step| step.op)
    };
    let local =
        matches!(last(out), Some(Op::Offset { base, .. }) if base == RBP || base == ix.isa.sp());
    let given = last(node)
        == Some(Op::Move {
            dst: node,
            src: ret,
        })
        && !setup.iter().any(|step| step.writes & 1 << ret != 0);
    let Op::Call(into_any) = steps[next].op else {
        unreachable!("found as a call");
    };
    if !(local && given) {
        return Err(format!(
            "the call at {:#x} after the render is not into_any(local, node)",
            steps[next].at
        ));
    }
    if !CALL_LENS.contains(&steps[next].len) {
        return Err(format!(
            "the call at {:#x} cannot be redirected",
            steps[next].at
        ));
    }
    Ok(Some(UserPanel {
        render: render.start,
        wrap: None,
        node: Some(NodeCall {
            call: steps[next].at,
            into_any,
        }),
    }))
}

/// [`node_parts`] on arm64 (macOS Canary 2.0.102295 on): the render gives the node back in `x0`,
/// and the caller's next call makes the element of it through `x8`, `into_any(node) -> x8`, with
/// `x0` left as the render gave it and `x8` a local's address. [`NodeCall::into_any`] is then the
/// function that call reaches past a branch island, whose entry the runtime hooks and tells this
/// call from the others by where it returns to.
fn node_parts_arm64(ix: &Index<'_>, render: &Func<'_>) -> Found<UserPanel> {
    let caller = render.callers().one("user panel render's caller")?;
    let steps = caller.steps();
    let at = steps
        .iter()
        .position(|step| step.op == Op::Call(render.start))
        .ok_or("the caller's call of the render is outlined")?;
    let (Some(out), Some(node)) = (ix.isa.slot(), ix.isa.arg(0)) else {
        return Err("no argument registers".to_owned());
    };
    let next = steps[at + 1..]
        .iter()
        .take(NODE_REACH)
        .position(|step| matches!(step.op, Op::Call(_)))
        .map(|i| at + 1 + i)
        .ok_or("no call makes an element of the node")?;
    let setup = &steps[at + 1..next];
    let local = matches!(
        setup.iter().rfind(|step| step.writes & 1 << out != 0).map(|step| step.op),
        Some(Op::Offset { base, .. }) if base == ix.isa.sp() || base == FP
    );
    let given = !setup.iter().any(|step| step.writes & 1 << node != 0);
    let Op::Call(target) = steps[next].op else {
        unreachable!("found as a call");
    };
    if !(local && given) {
        return Err(format!(
            "the call at {:#x} after the render is not into_any(node) -> local",
            steps[next].at
        ));
    }
    let into_any = past_islands(ix, target)
        .ok_or_else(|| format!("the call at {:#x} reaches no function", steps[next].at))?;
    Ok(UserPanel {
        render: render.start,
        wrap: None,
        node: Some(NodeCall {
            call: steps[next].at,
            into_any,
        }),
    })
}

/// The function `target` reaches past lone `b` branch islands (two on macOS Canary 2.0.102295),
/// `None` past [`ISLANDS`] of them.
pub(crate) fn past_islands(ix: &Index<'_>, mut target: usize) -> Option<usize> {
    for _ in 0..ISLANDS {
        let head = crate::index::op::decode_head(ix.image, ix.isa, target, target + 4, 1);
        match head.first().map(|step| step.op) {
            Some(Op::Jump(next)) if next != target => target = next,
            Some(_) => return Some(target),
            None => return None,
        }
    }
    None
}

/// `steps` with each call of a branch island as a call of the function it leads to. Which calls go
/// through an island depends on how far the linker put the two apart, so it changes from build to
/// build.
pub(crate) fn steps_past_islands(ix: &Index<'_>, mut steps: Vec<Step>) -> Vec<Step> {
    if ix.isa == Isa::Aarch64 {
        for step in &mut steps {
            if let Op::Call(target) = step.op
                && let Some(reached) = past_islands(ix, target)
            {
                step.op = Op::Call(reached);
            }
        }
    }
    steps
}

/// How many branch islands [`past_islands`] follows.
const ISLANDS: usize = 4;

/// arm64's frame pointer.
const FP: Reg = 29;

/// Where a `Div` keeps its children.
const CHILDREN: isize = 0x40;

/// Whether `steps` are `Div::child(self, element) -> Div`, which pushes onto
/// the children of the `Div` it was handed before anything else.
fn is_child(isa: Isa, steps: &[Step]) -> bool {
    let (Some(div), Some(first)) = (isa.slot_arg(0), isa.arg(0)) else {
        return false;
    };
    let Some(call) = steps.iter().position(|step| matches!(step.op, Op::Call(_))) else {
        return false;
    };
    let mut children = false;
    flow::follow(isa, &steps[..call], div, |step, holds| {
        if let Op::Offset { reg, base, offset } = step.op
            && reg == first
        {
            children = offset == CHILDREN && holds(base);
        } else if step.writes & 1 << first != 0 {
            children = false;
        }
    });
    children
}

/// Where the last call's `Div` argument gets its address.
#[derive(Clone, Copy, PartialEq, Eq)]
enum DivFrom {
    /// Among the steps that set the call up.
    Setup,
    /// Earlier in the render, kept in a callee-saved register since: Windows
    /// Canary 2.0.101917.
    Earlier,
}

/// The frame pointer Windows builds address the render's locals from, where
/// ELF builds use the stack pointer.
const RBP: Reg = 5;
/// How many steps into the render the prologue saves the return slot. Newer
/// macOS builds save it 252 steps in, counting the stubs they outline.
const PROLOGUE: usize = 320;
/// The same on arm64, where 2.0.102170 keeps the slot in a callee-saved register until the
/// render first needs that one, some 610 steps in.
const PROLOGUE_ARM64: usize = 800;
/// A `call rel32` or `call [rip + slot]`, the calls `hook_call` redirects.
const CALL_LENS: [u8; 2] = [5, 6];
/// How many steps before the wrap call set up its arguments.
const SETUP: usize = 8;

/// The one call that takes the render's return slot (reloaded from where the
/// prologue saved it) and two of the render's locals, the stack `Div` and the
/// `Rc`, as its arguments, set up by the steps just before it.
fn last_call(isa: Isa, steps: &[Step], div: DivFrom) -> Result<(usize, usize), String> {
    let (Some(slot_reg), Some(div_reg), Some(rc_reg)) =
        (isa.slot(), isa.slot_arg(0), isa.slot_arg(1))
    else {
        return Err("no argument registers".to_owned());
    };
    // The prologue keeps the slot in the frame, on arm64 by way of a
    // callee-saved register. Windows arm64 frames over a page address their
    // locals from a copy of `sp` taken after `__chkstk`.
    let reach = if isa == Isa::Aarch64 {
        PROLOGUE_ARM64
    } else {
        PROLOGUE
    };
    let prologue = &steps[..steps.len().min(reach)];
    let sp_copy = prologue.iter().find_map(|step| match step.op {
        Op::Move { dst, src } if src == isa.sp() && isa == Isa::Aarch64 => Some(dst),
        _ => None,
    });
    let mut saves = Vec::new();
    flow::follow(isa, prologue, slot_reg, |step, holds| {
        let (reg, base, offset) = match step.op {
            Op::Store {
                value: Value::Reg(reg),
                base,
                offset,
                size: 8,
            } => (reg, base, offset),
            // macOS 2.0.102253 saves the slot along with another argument.
            Op::StorePair {
                values: [first, second],
                base,
                offset,
                size: 8,
            } => {
                if holds(first) {
                    (first, base, offset)
                } else {
                    (second, base, offset + 8)
                }
            }
            _ => return,
        };
        if holds(reg)
            && (base == isa.sp()
                || Some(base) == sp_copy
                || isa == (Isa::X86_64 { win64: true }) && base == RBP)
        {
            saves.push((base, offset));
        }
    });
    let [(frame, slot)] = saves[..] else {
        return Err(format!("{} saves of the return slot, not 1", saves.len()));
    };
    // The steps setting up the call at `at`: those after the previous call.
    let setup = |at: usize| {
        let from = at.saturating_sub(SETUP);
        let after = steps[from..at]
            .iter()
            .rposition(|step| matches!(step.op, Op::Call(_)))
            .map_or(from, |call| from + call + 1);
        &steps[after..at]
    };
    // What last wrote `reg` among `steps`.
    let last_write = |steps: &[Step], reg: Reg| {
        steps
            .iter()
            .rposition(|step| step.writes & 1 << reg != 0)
            .map(|at| (at, steps[at].op))
    };
    // Whether `reg` holds the address of one of the frame's locals, which
    // arm64 forms in two adds past 4 KB.
    let local = |steps: &[Step], reg: Reg| {
        let mut steps = steps;
        loop {
            match last_write(steps, reg) {
                Some((_, Op::Offset { base, .. })) if base == frame => return true,
                Some((at, Op::Offset { base, .. })) if base == reg => steps = &steps[..at],
                _ => return false,
            }
        }
    };
    // Whether the setup leaves `reg` reloaded from the saved slot, directly or
    // through a callee-saved register reloaded earlier: Windows arm64, and
    // x86 Stable 2.0.101321 (`rsi`, some 300 instructions before the call).
    let reloads = |before: &[Step], setup: &[Step], reg: Reg| {
        let reload = |reg| Op::Load {
            reg,
            base: frame,
            offset: slot,
            size: 8,
        };
        match last_write(setup, reg).map(|(_, op)| op) {
            Some(op) if op == reload(reg) => true,
            Some(Op::Move { src, .. }) => {
                last_write(before, src).map(|(_, op)| op) == Some(reload(src))
            }
            _ => false,
        }
    };
    let div_local = |before: &[Step], setup: &[Step]| match div {
        DivFrom::Setup => local(setup, div_reg),
        DivFrom::Earlier => match last_write(setup, div_reg) {
            Some((_, Op::Move { src, .. })) => local(before, src),
            _ => false,
        },
    };
    let sites = steps
        .iter()
        .enumerate()
        .filter(|&(at, call)| {
            let setup = setup(at);
            matches!(call.op, Op::Call(_))
                && (isa == Isa::Aarch64 || CALL_LENS.contains(&call.len))
                && reloads(&steps[..at], setup, slot_reg)
                && div_local(&steps[..at], setup)
                && local(setup, rc_reg)
        })
        .filter_map(|(_, call)| match call.op {
            Op::Call(target) => Some((call.at, target)),
            _ => None,
        })
        .collect::<Vec<_>>();
    match sites[..] {
        [site] => Ok(site),
        _ => Err(format!("{} wrap calls, not 1", sites.len())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        image::Format,
        index::{
            op,
            test_image::{BASE, image},
        },
    };

    const WIN64: Isa = Isa::X86_64 { win64: true };

    fn steps(code: &[u8]) -> Vec<Step> {
        // Room after the code, so a `call +0` ending it still lands in the image.
        let mut bytes = code.to_vec();
        bytes.resize(code.len() + 0x10, 0x90);
        let img = image(Format::Pe, bytes);
        op::decode(&img, WIN64, BASE, BASE + code.len())
    }

    /// A render as Canary 2.0.101917 ends it: the slot saved by the prologue, the `Div`'s
    /// address taken into `rsi` before another call, then the last call.
    fn render(div_from_rsi: &[u8]) -> Vec<u8> {
        let mut code = vec![0x48, 0x89, 0x8D, 0x80, 0, 0, 0]; // mov [rbp+80h], rcx
        code.extend(div_from_rsi);
        code.extend([0xE8, 0, 0, 0, 0]); // call, the one before
        code.extend([0x4C, 0x8D, 0x85, 0, 1, 0, 0]); // lea r8, [rbp+100h]
        code.extend([0x48, 0x8B, 0x8D, 0x80, 0, 0, 0]); // mov rcx, [rbp+80h]
        code.extend([0x48, 0x89, 0xF2]); // mov rdx, rsi
        code.extend([0xE8, 0, 0, 0, 0]);
        code
    }

    #[test]
    fn the_last_call_is_found_when_its_div_waits_in_a_saved_register() {
        let code = render(&[0x48, 0x8D, 0xB5, 0, 2, 0, 0]); // lea rsi, [rbp+200h]
        let steps = steps(&code);
        let last = BASE + code.len() - 5;
        assert!(last_call(WIN64, &steps, DivFrom::Setup).is_err());
        assert_eq!(
            last_call(WIN64, &steps, DivFrom::Earlier),
            Ok((last, BASE + code.len()))
        );
    }

    #[test]
    fn a_saved_register_holding_no_local_is_not_the_div() {
        let code = render(&[0x48, 0x89, 0xC6]); // mov rsi, rax
        assert!(last_call(WIN64, &steps(&code), DivFrom::Earlier).is_err());
    }

    /// As macOS 2.0.102263 ends its render: the slot saved beside another argument and taken
    /// back into a register long before the last call.
    #[test]
    fn arm64_saves_the_slot_in_a_pair() {
        let read = |save: u32| {
            let code = [
                0xAA08_03F5, // mov x21, x8
                save,
                0x9400_0008, // bl
                0xF940_0FF8, // ldr x24, [sp, #0x18]
                0x9400_0006, // bl
                0x9100_83E0, // add x0, sp, #0x20
                0x9101_03E1, // add x1, sp, #0x40
                0xAA18_03E8, // mov x8, x24
                0x9400_0002, // bl
                0xD65F_03C0, // ret
                0xD65F_03C0, // ret
            ];
            crate::index::test_image::arm64(&code, |ix| {
                let steps = op::decode(ix.image, ix.isa, BASE, BASE + 4 * 9);
                last_call(Isa::Aarch64, &steps, DivFrom::Setup)
            })
        };
        let last = Ok((BASE + 4 * 8, BASE + 4 * 10));
        assert_eq!(read(0xA901_57F3), last); // stp x19, x21, [sp, #0x10]
        assert!(read(0xA901_53F3).is_err()); // stp x19, x20, [sp, #0x10]
    }

    #[test]
    fn only_a_push_onto_the_divs_own_children_is_div_child() {
        // mov [rbp-8], rdx; lea rcx, [rdx+40h]; mov rdx, r8; call
        let child = [
            0x48, 0x89, 0x55, 0xF8, 0x48, 0x8D, 0x4A, 0x40, 0x4C, 0x89, 0xC2, 0xE8, 0, 0, 0, 0,
        ];
        assert!(is_child(WIN64, &steps(&child)));
        let mut other_field = child;
        other_field[7] = 0x48;
        assert!(!is_child(WIN64, &steps(&other_field)));
        // The wrapper of the builds before: lea rcx, [rbp-28h]; call
        let wrapper = [0x48, 0x8D, 0x4D, 0xD8, 0xE8, 0, 0, 0, 0];
        assert!(!is_child(WIN64, &steps(&wrapper)));
    }

    #[test]
    fn a_call_of_a_branch_island_is_a_call_of_the_function_it_leads_to() {
        let code = [
            0x9400_0004, // bl an island
            0x9400_0007, // bl the function
            0xD65F_03C0, // ret
            0xD503_201F, // nop
            0x1400_0002, // b the next island
            0xD503_201F, // nop
            0x1400_0002, // b the function
            0xD503_201F, // nop
            0xD65F_03C0, // the function: ret
        ];
        let calls = crate::index::test_image::arm64_functions(&code, &[0, 4, 6, 8], |ix| {
            steps_past_islands(ix, ix.func(BASE).unwrap().steps())
                .iter()
                .filter_map(|step| match step.op {
                    Op::Call(target) => Some(target),
                    _ => None,
                })
                .collect::<Vec<_>>()
        });
        assert_eq!(calls, [BASE + 4 * 8; 2]);
    }

    /// macOS Canary 2.0.102295: the node comes back in `x0`, and the next call makes an element of
    /// it at a local, through two branch islands.
    #[test]
    fn arm64_makes_the_element_of_the_node_the_render_gives() {
        let read = |slot: u32, between: u32| {
            let code = [
                0x9400_0006, // bl render
                slot,
                between,
                0x9400_0005, // bl an island
                0xD65F_03C0, // ret
                0xD503_201F, // nop
                0xD65F_03C0, // render: ret
                0xD503_201F, // nop
                0x1400_0002, // b the next island
                0xD503_201F, // nop
                0x1400_0002, // b into_any
                0xD503_201F, // nop
                0xB400_0020, // into_any: cbz x0, +4
                0xD65F_03C0, // ret
            ];
            let starts = [0, 6, 8, 10, 12];
            crate::index::test_image::arm64_functions(&code, &starts, |ix| {
                node_parts_arm64(ix, &ix.func(BASE + 4 * 6).unwrap())
                    .map(|panel| (panel.render, panel.wrap.is_none(), panel.node))
            })
        };
        const NOP: u32 = 0xD503_201F;
        let found = Ok((
            BASE + 4 * 6,
            true,
            Some(NodeCall {
                call: BASE + 4 * 3,
                into_any: BASE + 4 * 12,
            }),
        ));
        assert_eq!(read(0xD100_83A8, NOP), found); // sub x8, x29, #0x20
        assert_eq!(read(0x9101_03E8, NOP), found); // add x8, sp, #0x40
        assert!(read(0xAA13_03E8, NOP).is_err()); // mov x8, x19: no local
        assert!(read(0x9101_03E8, 0xAA13_03E0).is_err()); // mov x0, x19: not the node
    }
}

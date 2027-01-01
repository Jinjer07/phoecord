//! The node ABI of the hover bar on macOS arm64 (P.96), read from the decoded steps as on System V.
//! The nodes are laid out as there. What differs is how they are handed over: a component comes
//! back through the slot in `x8`, so its constructor's own arguments start at `x0`.

use super::{COMPONENT_SIZE, STATE_MESSAGE};
use crate::{
    arm64::Insn,
    index::{Func, Index, Native, Op, Reg, Step, Value, flow},
    locate::favorite_media::returning_calls,
};

/// The slot a value returns through.
const SLOT: Reg = 8;
/// The bytes of a node with its two counts.
const NODE: u64 = 0x110;
/// A component's tag in the list of a node's children, and its fallback's when that is a node.
const COMPONENT: u64 = 10;
const FALLBACK_NODE: u64 = 5;
/// The largest component constructor or push: 0xc0 bytes on 2.0.102170.
const SMALL: usize = 0x140;

/// The node constructor and both name setters, `HoverBar::mount`, if both branches of the builder
/// and the child list are as the loader takes them.
pub(super) fn mount(
    ix: &Index<'_>,
    build: usize,
    wrap: usize,
    append: usize,
    set_id: usize,
) -> Option<[usize; 3]> {
    let wrapper = ix.func(wrap).ok()?;
    let calls = returning_calls(wrapper);
    let [new, name, test, ..] = calls[..] else {
        return None;
    };
    if test != set_id || name == set_id || calls.last() != Some(&append) {
        return None;
    }
    let branch = wrapper.callers().iter().find(|f| f.start != build)?.start;
    let builder = ix.func(build).ok()?;
    let goes_to_branch = builder
        .steps()
        .iter()
        .any(|s| matches!(s.op, Op::Jump(to) | Op::Call(to) if to == branch));
    let [_, push] = returning_calls(ix.func(append).ok()?)[..] else {
        return None;
    };
    (makes_a_node(ix, new)
        && reads_message(ix, build)
        && reads_message(ix, branch)
        && goes_to_branch
        && keeps_opacity(&wrapper)
        && grows_the_list(&ix.func(push).ok()?)
        && sets_id(&ix.func(set_id).ok()?)
        && marks_name(&ix.func(name).ok()?))
    .then_some([new, name, test])
}

/// The component constructor that takes a node as its fallback and the push of what it makes,
/// `HoverBar::node_component`. The client compiles several copies of either; the first stands for
/// them all, as they are read to do the same.
pub(super) fn component(ix: &Index<'_>, append: usize, name: usize) -> Option<[usize; 2]> {
    let common = returning_calls(ix.func(append).ok()?);
    let [_, child] = common[..] else {
        return None;
    };
    let push = small_callers(ix, child).find(|f| {
        // Moved into the frame, boxed, then exactly what `append` does.
        let steps = f.steps();
        let sets = |wanted: u64| {
            steps
                .iter()
                .any(|s| matches!(s.op, Op::Imm { value, .. } if value == wanted))
        };
        let calls = returning_calls(*f);
        calls.ends_with(&common)
            && calls.len() > common.len()
            && sets(COMPONENT_SIZE as u64)
            && sets(COMPONENT)
    })?;
    // The key is made as the node's name setter makes the name.
    let key = *ix.func(name).ok()?.calls().first()?;
    let make = small_callers(ix, key).find(|f| makes_component(f, key) && renders(ix, f.start))?;
    Some([make.start, push.start])
}

fn small_callers<'ix>(ix: &'ix Index<'_>, callee: usize) -> impl Iterator<Item = Func<'ix>> {
    ix.funcs(ix.call_sites(callee))
        .iter()
        .copied()
        .filter(|f| f.size() <= SMALL)
        .collect::<Vec<_>>()
        .into_iter()
}

/// What each register holds after `head`: the argument moved into it.
fn moved(head: &[Step]) -> impl Fn(Reg) -> Option<Reg> {
    let mut held: [Option<Reg>; 32] =
        std::array::from_fn(|r| (r <= usize::from(SLOT)).then_some(r as Reg));
    for step in head {
        let from = match step.op {
            Op::Move { dst, src } => Some((dst, held[usize::from(src)])),
            _ => None,
        };
        for (reg, value) in held.iter_mut().enumerate().take(31) {
            if step.writes & 1 << reg != 0 {
                *value = None;
            }
        }
        if let Some((dst, value)) = from {
            held[usize::from(dst)] = value;
        }
    }
    move |reg| held[usize::from(reg)]
}

/// Whether `func` is `fn(key, key_len, data, vtable, node) -> component`: the closure's two words
/// at `+8`, the node boxed as the fallback at `+0x28`, no style and an empty list behind the key.
fn makes_component(func: &Func<'_>, key: usize) -> bool {
    let steps = func.steps();
    let Some(call) = steps.iter().position(flow::calls) else {
        return false;
    };
    let arg = moved(&steps[..call]);
    // The key's own words are still where they came.
    let key_first =
        steps[call].op == Op::Call(key) && steps[..call].iter().all(|s| s.writes & 0b11 == 0);
    let end = steps
        .iter()
        .position(|s| s.op == Op::Ret)
        .unwrap_or(steps.len());
    let Some(body) = steps.get(call..end) else {
        // It returns before it calls anything.
        return false;
    };
    let imm = |at: usize, reg: Reg| {
        body[..at]
            .iter()
            .rev()
            .find(|s| s.writes & 1 << reg != 0)
            .and_then(|s| match s.op {
                Op::Imm { value, .. } => Some(value),
                _ => None,
            })
    };
    let pair = |at: isize, first: &dyn Fn(usize, Reg) -> bool, second: Option<Reg>| {
        body.iter().enumerate().any(|(n, s)| {
            matches!(s.op, Op::StorePair { values: [a, b], base, offset, size: 8 }
                if offset == at && arg(base) == Some(SLOT) && first(n, a)
                    && second.map_or(b == 31, |wanted| arg(b) == Some(wanted)))
        })
    };
    let vtable = body.iter().any(|s| {
        matches!(s.op, Op::Store { value: Value::Reg(v), base, offset: 0x10, size: 8 }
            if arg(base) == Some(SLOT) && arg(v) == Some(3))
    });
    let unstyled = body.iter().enumerate().any(|(n, s)| {
        matches!(s.op, Op::Store { value: Value::Reg(v), base, offset: 0x140, size: 1 }
            if arg(base) == Some(SLOT) && imm(n, v) == Some(0xff))
    });
    key_first
        && pair(0, &|_, a| a == 31, Some(2))
        && vtable
        && pair(0x28, &|n, a| imm(n, a) == Some(FALLBACK_NODE), Some(4))
        && unstyled
        && pair(0x158, &|n, a| imm(n, a) == Some(8), None)
}

/// Whether a closure the client hands the constructor at `make` renders into the slot in `x8` with
/// its captures in `x0`: the sixth word of its vtable, as the loader's own has it.
fn renders(ix: &Index<'_>, make: usize) -> bool {
    const VTABLE: Reg = 3;
    const RENDER: usize = 40;
    ix.call_sites(make).into_iter().any(|site| {
        let Some(func) = ix.function(site) else {
            return false;
        };
        let steps = func.steps();
        let Some(at) = steps.iter().position(|s| s.at == site) else {
            return false;
        };
        let vtable = steps[..at]
            .iter()
            .rev()
            .find(|s| s.writes & 1 << VTABLE != 0);
        let Some(Op::Addr { target, .. }) = vtable.map(|s| s.op) else {
            return false;
        };
        let render = ix.image.read_usize(target + RENDER);
        render.and_then(|at| ix.func(at).ok()).is_some_and(|f| {
            let head = f.head(16);
            let keeps_slot = head
                .iter()
                .any(|s| matches!(s.op, Op::Move { src: SLOT, .. }));
            let reads_captures = head.iter().any(|s| {
                matches!(
                    s.op,
                    Op::Load { base: 0, .. } | Op::LoadPair { base: 0, .. }
                )
            });
            keeps_slot && reads_captures
        })
    })
}

/// Whether `func` takes nothing, tries its pool first and otherwise allocates a node.
fn makes_a_node(ix: &Index<'_>, func: usize) -> bool {
    let Ok(func) = ix.func(func) else {
        return false;
    };
    let steps = func.steps();
    let pooled = steps.iter().position(flow::calls).is_some_and(|call| {
        matches!(
            steps.get(call + 1).map(|s| s.native),
            Some(Native::Arm64(Insn::Cbz {
                rt: 0,
                nonzero: true,
                ..
            }))
        )
    });
    pooled
        && crate::locate::header::takes_nothing(ix, func.start)
        && steps.iter().any(|s| {
            matches!(
                s.op,
                Op::Imm {
                    reg: 0,
                    value: NODE
                }
            )
        })
}

/// Whether the builder at `start` opens by reading the message's id from its state.
fn reads_message(ix: &Index<'_>, start: usize) -> bool {
    ix.func(start).is_ok_and(|f| {
        f.head(24).iter().take_while(|s| !flow::calls(s)).any(|s| {
            matches!(
                s.op,
                Op::Load {
                    base: 0,
                    offset: STATE_MESSAGE,
                    size: 8,
                    ..
                }
            )
        })
    })
}

/// Whether `func` keeps its first float argument before it calls anything: `mov.16b v8, v0`.
fn keeps_opacity(func: &Func<'_>) -> bool {
    func.steps().iter().take_while(|s| !flow::calls(s)).any(
        |s| matches!(s.native, Native::Arm64(Insn::Other(word)) if word & !0x1F == 0x4EA0_1C00),
    )
}

/// Whether `push` puts its child, 32 bytes, into the list at `+0xb0` of the node: its length or
/// capacity is read at `+0xd0`, by a load that moves its base there, and the list is `0x20` below.
fn grows_the_list(push: &Func<'_>) -> bool {
    let steps = push.steps();
    let Some(end) = steps.iter().find_map(|s| match s.native {
        Native::Arm64(Insn::Writeback {
            rn,
            imm: 0xd0,
            load: true,
            ..
        }) => Some(rn),
        _ => None,
    }) else {
        return false;
    };
    let list = steps
        .iter()
        .any(|s| matches!(s.op, Op::Offset { base, offset: -0x20, .. } if base == end));
    // `add xd, xn, xm, lsl #5`.
    let child = steps.iter().any(|s| {
        matches!(s.native, Native::Arm64(Insn::Other(word)) if word & 0xFFE0_FC00 == 0x8B00_1400)
    });
    list && child
}

/// Whether `func(node, id, id_len)` sets the element id: both words at `+0x70` of the node's boxed
/// style (Stable 2.0.102170), or a tagged id built on the stack and moved whole to `+0x60`, since
/// 2.0.102272 `+0xa0`, or since 2.0.102349 `+0x248` (Canary), whose address it keeps first.
fn sets_id(func: &Func<'_>) -> bool {
    let steps = func.steps();
    let call = steps.iter().position(flow::calls).unwrap_or(steps.len());
    let arg = moved(&steps[..call]);
    let words = |s: &Step, held: &dyn Fn(Reg) -> Option<Reg>| match s.op {
        Op::StorePair {
            values: [id, len],
            base,
            offset,
            size: 8,
        } if held(id) == Some(1) && held(len) == Some(2) => Some((base, offset)),
        _ => None,
    };
    let direct = steps[call..]
        .iter()
        .any(|s| words(s, &arg).is_some_and(|(base, at)| at == 0x70 && base != 31));
    let tagged = steps[..call].iter().any(|s| {
        words(s, &arg).is_some_and(|(base, at)| {
            base == 31
                && steps[..call].iter().any(|s| {
                    matches!(s.op, Op::Store { base: 31, offset, size: 1, .. } if offset == at - 8)
                })
        })
    }) && steps[call..].iter().any(|s| {
        matches!(
            s.op,
            Op::Offset {
                reg: 0,
                offset: 0x60 | 0xa0,
                ..
            } | Op::Offset {
                base: 0,
                offset: 0x248,
                ..
            }
        )
    });
    direct || tagged
}

/// Whether `func` clears the node's flag at `+0xfc` that tells its name is its own, as every setter
/// of a name does: loaded, masked and stored.
fn marks_name(func: &Func<'_>) -> bool {
    let steps = func.steps();
    let loaded = steps.iter().position(|s| {
        matches!(
            s.op,
            Op::Load {
                offset: 0xfc,
                size: 1,
                ..
            }
        )
    });
    loaded.is_some_and(|at| {
        steps[at..].iter().take(4).any(|s| {
            matches!(
                s.op,
                Op::Store {
                    offset: 0xfc,
                    size: 1,
                    ..
                }
            )
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::test_image::{BASE, arm64_functions};

    const NOP: u32 = 0xD503_201F;
    const RET: u32 = 0xD65F_03C0;
    /// The word where the called function starts, longer than an outlined stub.
    const CALLED: usize = 64;

    /// `read` on the function of `words`, whose word `at`, if any, calls another function.
    fn on<T>(words: &[u32], at: Option<usize>, read: impl Fn(&Func<'_>) -> T) -> T {
        let mut code = words.to_vec();
        if let Some(at) = at {
            code[at] = 0x9400_0000 | u32::try_from(CALLED - at).unwrap();
        }
        code.resize(CALLED + 8, NOP);
        code.push(RET);
        arm64_functions(&code, &[0, CALLED], |ix| read(&ix.func(BASE).unwrap()))
    }

    /// Stable 2.0.102170's constructor, its call of the key's at word 11.
    const MAKE: [u32; 31] = [
        0xD101_83FF, // sub sp, sp, #0x60
        0xA903_57F6, // stp x22, x21, [sp, #0x30]
        0xA904_4FF4, // stp x20, x19, [sp, #0x40]
        0xA905_7BFD, // stp x29, x30, [sp, #0x50]
        0x9101_43FD, // add x29, sp, #0x50
        0xAA04_03F4, // mov x20, x4
        0xAA03_03F6, // mov x22, x3
        0xAA02_03F3, // mov x19, x2
        0xAA08_03F5, // mov x21, x8
        0xA900_8FE2, // stp x2, x3, [sp, #8]
        0x9100_63E8, // add x8, sp, #0x18
        NOP,         // bl
        0x9104_A2A8, // add x8, x21, #0x128
        0xF940_17E9, // ldr x9, [sp, #0x28]
        0xF900_9EA9, // str x9, [x21, #0x138]
        0x3CC1_83E0, // ldur q0, [sp, #0x18]
        0x3D80_0100, // str q0, [x8]
        NOP,
        0xA900_4EBF, // stp xzr, x19, [x21]
        0xF900_0AB6, // str x22, [x21, #0x10]
        0x5280_00A8, // mov w8, #5
        0xA902_D2A8, // stp x8, x20, [x21, #0x28]
        0x5280_1FE8, // mov w8, #0xff
        0x3905_02A8, // strb w8, [x21, #0x140]
        0x5280_0108, // mov w8, #8
        0xA915_FEA8, // stp x8, xzr, [x21, #0x158]
        0xA945_7BFD, // ldp x29, x30, [sp, #0x50]
        0xA944_4FF4, // ldp x20, x19, [sp, #0x40]
        0xA943_57F6, // ldp x22, x21, [sp, #0x30]
        0x9101_83FF, // add sp, sp, #0x60
        RET,
    ];

    #[test]
    fn a_component_is_made_of_a_closure_and_a_node() {
        let makes = |change: Option<(usize, u32)>| {
            let mut words = MAKE;
            if let Some((at, word)) = change {
                words[at] = word;
            }
            on(&words, Some(11), |f| makes_component(f, BASE + 4 * CALLED))
        };
        assert!(makes(None));
        // Another fallback than a node, the third argument in the vtable's place, and a key that
        // is not the first argument.
        assert!(!makes(Some((20, 0x5280_00C8)))); // mov w8, #6
        assert!(!makes(Some((6, 0xAA02_03F6)))); // mov x22, x2
        assert!(!makes(Some((10, 0xAA02_03E0)))); // mov x0, x2
        assert!(!on(&MAKE, None, |f| makes_component(f, BASE)));
    }

    #[test]
    fn a_child_is_32_bytes_in_the_list_at_b0() {
        let grows = |end: u32, child: u32| {
            on(
                &[
                    end,         // ldr x8, [x22, #at]!
                    0xD100_82D4, // sub x20, x22, #0x20
                    child,
                    RET,
                ],
                None,
                grows_the_list,
            )
        };
        assert!(grows(0xF84D_0EC8, 0x8B09_1508)); // #0xd0, add x8, x8, x9, lsl #5
        assert!(!grows(0xF84D_0EC8, 0x8B09_1108)); // lsl #4
        assert!(!grows(0xF84C_0EC8, 0x8B09_1508)); // #0xc0
    }

    #[test]
    fn an_id_is_set_in_place_or_moved_whole() {
        // Stable 2.0.102170: the two words where the style has them.
        let direct = |store: u32| {
            let words = [
                0xAA02_03F3, // mov x19, x2
                0xAA01_03F4, // mov x20, x1
                NOP,         // bl
                store,
                RET,
            ];
            on(&words, Some(2), sets_id)
        };
        assert!(direct(0xA907_4C14)); // stp x20, x19, [x0, #0x70]
        assert!(!direct(0xA907_5013)); // stp x19, x20, [x0, #0x70]
        assert!(!direct(0xA908_4C14)); // #0x80
        // Canary 2.0.102275: a tagged id, moved to +0xa0.
        let tagged = |to: u32| {
            let words = [
                0x5280_0308,            // mov w8, #0x18
                0x3900_43E8,            // strb w8, [sp, #0x10]
                0xA901_8BE1,            // stp x1, x2, [sp, #0x18]
                NOP,                    // bl
                0x9100_0260 | to << 10, // add x0, x19, #to
                RET,
            ];
            on(&words, Some(3), sets_id)
        };
        assert!(tagged(0xa0));
        assert!(tagged(0x60));
        assert!(!tagged(0x70));
        // Canary 2.0.102349: to +0x248, whose address goes into a kept register.
        let kept = |to: u32| {
            let words = [
                0x5280_0308,            // mov w8, #0x18
                0x3900_43E8,            // strb w8, [sp, #0x10]
                0xA901_8BE1,            // stp x1, x2, [sp, #0x18]
                NOP,                    // bl
                0x9100_0013 | to << 10, // add x19, x0, #to
                RET,
            ];
            on(&words, Some(3), sets_id)
        };
        assert!(kept(0x248));
        assert!(!kept(0x240));
    }

    #[test]
    fn a_moved_argument_is_followed_until_it_is_written() {
        let words = [
            0xAA02_03F3, // mov x19, x2
            0xAA13_03F4, // mov x20, x19
            0x5280_00B3, // mov w19, #5
            RET,
        ];
        on(&words, None, |f| {
            let steps = f.steps();
            let held = moved(&steps);
            assert_eq!((held(20), held(19), held(1)), (Some(2), None, Some(1)));
        });
    }
}

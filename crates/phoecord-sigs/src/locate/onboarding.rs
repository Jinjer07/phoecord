//! The two 3-second waits of a server's onboarding page, which NoOnboardingDelay
//! cuts to nothing.
//!
//! Each is an async block in `nav/member/onboarding.rs` (from Canary 2.0.101722
//! on in the view crate's `onboarding_flow.rs`) that awaits a
//! `Duration::from_secs(3)` timer and then updates the page (Vencord's
//! NoOnboardingDelay turns the web client's `3e3` delay into `0`). The timer
//! helper answers ready at once for a zero duration. The patch changes just
//! the low byte of the seconds argument: `push 3` or, since Stable 2.0.101652,
//! `mov r8d, 3` on Win64, and `mov edx, 3` on Linux x86-64. On macOS arm64 it
//! changes the whole instruction, `mov w1, #3`. There, from Canary 2.0.102347 on, one of the two
//! hands its seconds to a helper of the page's own that starts a task awaiting the timer
//! ([`task_timer`]): `mov w2, #3`.

use crate::{
    Found,
    image::Format,
    index::{Index, Isa, Op, Reg, Step, Value, flow},
    locate::CodePatch,
};

/// The page's file, older and newer. `Index::source` matches `/` against either
/// path separator.
const SOURCES: [&str; 2] = [
    "nav/member/onboarding.rs",
    "discord-desktop-onboarding-view/src/onboarding_flow.rs",
];

/// A 3-second `Duration` handed to the timer helper on Win64, up to the call's
/// `rel32`, and where the `3` is in it.
const WAITS: [(&[u8], usize); 2] = [
    // `push 3; pop r8; xor r9d, r9d; call rel32`.
    (&[0x6A, 0x03, 0x41, 0x58, 0x45, 0x31, 0xC9, 0xE8], 1),
    // `mov r8d, 3; xor r9d, r9d; call rel32`.
    (&[0x41, 0xB8, 0x03, 0, 0, 0, 0x45, 0x31, 0xC9, 0xE8], 2),
];

/// `test r8, r8`.
const TESTS_SECS: [u8; 3] = [0x4D, 0x85, 0xC0];

/// `test rdx, rdx; sete al; test ecx, ecx; sete dil; test al, dil; je ...`:
/// the helper skips scheduling only when both seconds and nanos are zero.
const SYSV_ZERO: &[u8] = &[
    0x48, 0x85, 0xd2, 0x0f, 0x94, 0xc0, 0x85, 0xc9, 0x40, 0x0f, 0x94, 0xc7, 0x40, 0x84, 0xf8, 0x74,
];

/// On macOS: `mov w0, #3` and `mov w0, #0`; the register is in the low five bits. The timer takes
/// the seconds in `w1` and the nanos in `w2`, and the patch makes the first instruction the second.
const ARM64_SECS: u32 = 0x5280_0060;
const ARM64_NONE: u32 = 0x5280_0000;

/// The register of the timer's seconds on arm64, and of the seconds of the helper that starts a
/// task for the wait.
const TIMER_SECS: u32 = 1;
const TASK_SECS: u32 = 2;

/// How many instructions may follow the two arguments up to the helper's call.
const TASK_REACH: usize = 6;

/// Where the function that polls a future is in its vtable, after its drop, size and alignment.
const POLL: usize = 0x18;

/// `cbnz x1, wait; cbnz w2, wait; mov w9, #0x100; strh w9, [x8]; ret`: the timer that is ready at
/// once.
const ARM64_ZERO: &[u8] = &[
    0xA1, 0, 0, 0xB5, 0x82, 0, 0, 0x35, 0x09, 0x20, 0x80, 0x52, 0x09, 0x01, 0, 0x79, 0xC0, 0x03,
    0x5F, 0xD6,
];

/// Both three-second waits made immediate, in address order.
pub fn delay_patches(ix: &Index<'_>) -> Found<[CodePatch; 2]> {
    let (head_len, zero_test): (usize, &[u8]) = match (ix.isa, ix.image.format) {
        (Isa::X86_64 { win64: true }, _) => (16, &TESTS_SECS),
        (Isa::X86_64 { win64: false }, Format::Elf) => (32, SYSV_ZERO),
        (Isa::Aarch64, Format::MachO) => (ARM64_ZERO.len(), ARM64_ZERO),
        _ => return Err("the onboarding delay needs Windows, Linux x86-64 or macOS arm64".into()),
    };
    let mut sites = Vec::new();
    for source in SOURCES {
        for func in ix.source(source).iter() {
            if ix.isa == Isa::Aarch64 {
                sites.extend(arm64_waits(ix, &func.steps()));
                continue;
            }
            let steps = func.steps();
            if ix.isa == (Isa::X86_64 { win64: false }) {
                sites.extend(sysv_waits(ix, &steps));
            } else if let Some(code) = ix.image.read(func.start, func.end - func.start) {
                sites.extend(waits(code, func.start));
            }
            sites.extend(x86_task_waits(ix, &steps, head_len, zero_test));
        }
    }
    patches(ix, sites, head_len, zero_test)
}

/// The patches of `sites`: where each wait's seconds are, which become none, and the timer helper
/// it ends in.
fn patches(
    ix: &Index<'_>,
    mut sites: Vec<(usize, usize)>,
    head_len: usize,
    zero_test: &[u8],
) -> Found<[CodePatch; 2]> {
    sites.sort_unstable();
    sites.dedup();
    let [(first, timer), (second, other)] = sites[..] else {
        return Err(format!(
            "onboarding page: {} 3-second waits, not 2",
            sites.len()
        ));
    };
    if timer != other {
        return Err(format!(
            "onboarding waits call two helpers ({timer:#x}, {other:#x})"
        ));
    }
    let head = ix
        .image
        .read(timer, head_len)
        .ok_or_else(|| format!("timer helper {timer:#x} is unmapped"))?;
    if memchr::memmem::find(head, zero_test).is_none() {
        return Err(format!(
            "timer helper {timer:#x} does not test the duration first"
        ));
    }
    Ok([no_seconds(ix, first)?, no_seconds(ix, second)?])
}

/// The patch of the seconds at `site`: their low byte, and on arm64 the whole instruction, in the
/// register it sets.
fn no_seconds(ix: &Index<'_>, site: usize) -> Found<CodePatch> {
    if ix.isa != Isa::Aarch64 {
        return CodePatch::at(ix, site, &[0]);
    }
    let word = ix
        .image
        .read_u32(site)
        .ok_or_else(|| format!("{site:#x} is unmapped"))?;
    CodePatch::at(ix, site, &(ARM64_NONE | word & 31).to_le_bytes())
}

/// Linux Stable 2.0.101652: `mov edx, 3; xor ecx, ecx`, two spills, then the
/// timer via the GOT. Only accept stack stores between the arguments and
/// the resolved call. Check the encoding as the patch writes its second byte.
fn sysv_waits(ix: &Index<'_>, steps: &[Step]) -> Vec<(usize, usize)> {
    steps
        .windows(5)
        .filter_map(|w| {
            let Op::Call(timer) = w[4].op else {
                return None;
            };
            let spill = |s: &Step| {
                matches!(
                    s.op,
                    Op::Store {
                        base: 4,
                        value: Value::Reg(_),
                        size: 8,
                        ..
                    }
                )
            };
            (ix.image.read(w[0].at, 5)? == [0xba, 3, 0, 0, 0]
                && w[0].len == 5
                && w[1].op == Op::Imm { reg: 1, value: 0 }
                && w[2..4].iter().all(spill))
            .then_some((w[0].at + 1, timer))
        })
        .collect()
}

/// macOS 2.0.102170 and 2.0.102275: the seconds, the nanos and the call, one after the other.
fn arm64_waits(ix: &Index<'_>, steps: &[Step]) -> Vec<(usize, usize)> {
    let is = |step: &Step, word: u32| ix.image.read_u32(step.at) == Some(word);
    let asks = |at: usize, secs: u32| {
        is(&steps[at], ARM64_SECS | secs) && is(&steps[at + 1], ARM64_NONE | (secs + 1))
    };
    (0..steps.len().saturating_sub(2))
        .filter_map(|at| {
            let after = &steps[at + 2..];
            if asks(at, TIMER_SECS) {
                let Op::Call(timer) = after[0].op else {
                    return None;
                };
                return Some((steps[at].at, timer));
            }
            if !asks(at, TASK_SECS) {
                return None;
            }
            let call = after.iter().take(TASK_REACH).position(flow::calls)?;
            let kept = after[..call]
                .iter()
                .all(|s| s.writes & (0b11 << TASK_SECS) == 0);
            let Op::Call(helper) = after[call].op else {
                return None;
            };
            Some((steps[at].at, task_timer(ix, helper).filter(|_| kept)?))
        })
        .collect()
}

/// The timer the task started by `helper` awaits for the seconds `helper` is given: `helper` keeps
/// its third argument in its frame and names the vtable of a future whose poll calls one function
/// that answers at once for no time at all ([`ARM64_ZERO`]), with seconds it loads (macOS Canary
/// 2.0.102347: helper `0x106bb9184`, vtable `0x11ce03d40`, poll `0x106c76750`).
fn task_timer(ix: &Index<'_>, helper: usize) -> Option<usize> {
    let func = ix.func(helper).ok().filter(|f| f.start == helper)?;
    let steps = func.steps();
    let secs = TASK_SECS as Reg;
    let set = steps.iter().position(|s| s.writes & (1 << secs) != 0);
    let keeps = steps[..set.unwrap_or(steps.len())].iter().any(|s| {
        matches!(s.op, Op::Store { value: Value::Reg(value), base, size: 8, .. }
            if value == secs && base == ix.isa.sp())
    });
    if !keeps {
        return None;
    }
    let mut timers = steps
        .iter()
        .filter_map(|s| match s.op {
            Op::Addr { target, .. } if !ix.image.is_code(target) => {
                ix.image.read_usize(target + POLL)
            }
            _ => None,
        })
        .filter(|&poll| ix.image.is_code(poll))
        .filter_map(|poll| awaited(ix, &ix.func(poll).ok()?.steps()))
        .collect::<Vec<_>>();
    timers.sort_unstable();
    timers.dedup();
    match timers[..] {
        [timer] => Some(timer),
        _ => None,
    }
}

/// The one timer a future's poll calls, with the seconds it loads.
fn awaited(ix: &Index<'_>, poll: &[Step]) -> Option<usize> {
    let mut timers = poll.iter().enumerate().filter_map(|(at, step)| {
        let Op::Call(timer) = step.op else {
            return None;
        };
        (ix.image.read(timer, ARM64_ZERO.len()) == Some(ARM64_ZERO)).then_some((at, timer))
    });
    let (at, timer) = timers.next()?;
    let secs = poll[..at]
        .iter()
        .rfind(|s| s.writes & (1 << TIMER_SECS) != 0)?;
    let loaded = matches!(secs.op, Op::Load { .. } | Op::LoadPair { .. });
    (timers.next().is_none() && loaded).then_some(timer)
}

/// The seconds and the nanos of a wait on x86-64: `r8` and `r9` on Win64, `rdx` and `rcx` in
/// the System V ABI. The helper that starts a task for the wait takes them in the same registers
/// as the timer.
const fn x86_secs(isa: Isa) -> (Reg, Reg) {
    match isa {
        Isa::X86_64 { win64: true } => (8, 9),
        _ => (2, 1),
    }
}

/// x86-64 Canary 2.0.102348: one wait hands its seconds to a helper that starts a task awaiting
/// the timer, as on macOS from 2.0.102347 on ([`task_timer`]). The seconds are a `mov r32, 3`
/// (`mov r8d, 3` on Win64, `mov edx, 3` on Linux) and the nanos a zero, then a call within
/// [`TASK_REACH`] instructions that keeps both. A call of the timer itself is the plain wait the
/// other searches find.
fn x86_task_waits(
    ix: &Index<'_>,
    steps: &[Step],
    head_len: usize,
    zero_test: &[u8],
) -> Vec<(usize, usize)> {
    let (secs, nanos) = x86_secs(ix.isa);
    let both = 1 << secs | 1 << nanos;
    (0..steps.len())
        .filter_map(|at| {
            let step = &steps[at];
            if step.op
                != (Op::Imm {
                    reg: secs,
                    value: 3,
                })
            {
                return None;
            }
            // `mov r32, imm32` ends in its immediate: the patch writes its low byte.
            let site = step.at + usize::from(step.len).checked_sub(4)?;
            if ix.image.read(site, 4)? != [3, 0, 0, 0] {
                return None;
            }
            let after = steps.get(at + 1..)?;
            let call = after.iter().take(TASK_REACH).position(flow::calls)?;
            let zeroed = after[..call].iter().any(|s| {
                s.op == Op::Imm {
                    reg: nanos,
                    value: 0,
                }
            });
            let kept = after[..call].iter().all(|s| {
                s.writes & both == 0
                    || s.op
                        == Op::Imm {
                            reg: nanos,
                            value: 0,
                        }
            });
            let Op::Call(helper) = after[call].op else {
                return None;
            };
            if !(zeroed && kept) || is_timer(ix, helper, head_len, zero_test) {
                return None;
            }
            Some((site, x86_task_timer(ix, helper, head_len, zero_test)?))
        })
        .collect()
}

/// Whether `func` opens with the timer's test for no time at all.
fn is_timer(ix: &Index<'_>, func: usize, head_len: usize, zero_test: &[u8]) -> bool {
    ix.image
        .read(func, head_len)
        .is_some_and(|head| memchr::memmem::find(head, zero_test).is_some())
}

/// The timer the task `helper` starts awaits, on x86-64: `helper` keeps its seconds in its frame
/// and names the vtable of a future whose poll calls one timer with seconds it loads (Windows
/// Canary 2.0.102348: helper `0x1482d9ea0`, vtable `0x15986fa90`, poll `0x1483d6230`).
fn x86_task_timer(
    ix: &Index<'_>,
    helper: usize,
    head_len: usize,
    zero_test: &[u8],
) -> Option<usize> {
    let (secs, _) = x86_secs(ix.isa);
    let func = ix.func(helper).ok().filter(|f| f.start == helper)?;
    let steps = func.steps();
    let set = steps.iter().position(|s| s.writes & (1 << secs) != 0);
    let mut keeps = false;
    flow::walk(
        ix.isa,
        &steps[..set.unwrap_or(steps.len())],
        |_, step, regs| {
            if let Op::Store {
                value: Value::Reg(value),
                base,
                size: 8,
                ..
            } = step.op
            {
                keeps |= value == secs && matches!(regs[usize::from(base)], flow::Val::Stack(_));
            }
        },
    );
    if !keeps {
        return None;
    }
    let mut timers = steps
        .iter()
        .filter_map(|s| match s.op {
            Op::Addr { target, .. } if !ix.image.is_code(target) => {
                ix.image.read_usize(target + POLL)
            }
            _ => None,
        })
        .filter(|&poll| ix.image.is_code(poll))
        .filter_map(|poll| ix.func(poll).ok())
        .flat_map(|poll| x86_awaited(ix, &poll.steps(), head_len, zero_test))
        .collect::<Vec<_>>();
    timers.sort_unstable();
    timers.dedup();
    match timers[..] {
        [timer] => Some(timer),
        _ => None,
    }
}

/// The timers a future's poll calls on x86-64 with seconds it loads just before.
fn x86_awaited(ix: &Index<'_>, poll: &[Step], head_len: usize, zero_test: &[u8]) -> Vec<usize> {
    let (secs, _) = x86_secs(ix.isa);
    poll.iter()
        .enumerate()
        .filter_map(|(at, step)| {
            let Op::Call(timer) = step.op else {
                return None;
            };
            let set = poll[..at].iter().rfind(|s| s.writes & (1 << secs) != 0)?;
            (matches!(set.op, Op::Load { .. }) && is_timer(ix, timer, head_len, zero_test))
                .then_some(timer)
        })
        .collect()
}

/// Each 3-second wait in `code`, which starts at `start`: the address of its seconds byte and the
/// helper it calls.
fn waits(code: &[u8], start: usize) -> Vec<(usize, usize)> {
    WAITS
        .iter()
        .flat_map(|&(wait, secs)| {
            memchr::memmem::find_iter(code, wait).filter_map(move |at| {
                let rel = code.get(at + wait.len()..at + wait.len() + 4)?;
                let rel = i32::from_le_bytes(rel.try_into().ok()?);
                let next = start + at + wait.len() + 4;
                Some((start + at + secs, next.wrapping_add_signed(rel as isize)))
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait(rel: i32) -> Vec<u8> {
        let mut code = WAITS[0].0.to_vec();
        code.extend(rel.to_le_bytes());
        code
    }

    #[test]
    fn a_wait_is_found_with_the_helper_it_calls() {
        let mut code = vec![0x90; 4];
        code.extend(wait(0x100));
        code.extend([0x90; 3]);
        code.extend(wait(-0x20));
        let start = 0x1000;
        let first = start + 4;
        let second = first + 12 + 3;
        assert_eq!(
            waits(&code, start),
            vec![
                (first + 1, first + 12 + 0x100),
                (second + 1, second + 12 - 0x20)
            ]
        );
    }

    #[test]
    fn a_wait_moved_into_r8d_is_found_at_its_seconds_byte() {
        // Stable 2.0.101652's first wait, at 0x1425c4e42.
        let code = [
            0x41, 0xB8, 0x03, 0, 0, 0, 0x45, 0x31, 0xC9, 0xE8, 0x80, 0x74, 0x0C, 0x08,
        ];
        assert_eq!(
            waits(&code, 0x1425_C4E42),
            vec![(0x1425_C4E44, 0x14A6_8C2D0)]
        );
    }

    #[test]
    fn other_durations_and_a_cut_call_are_no_wait() {
        let mut two = wait(0);
        two[1] = 2;
        assert!(waits(&two, 0).is_empty());
        let mut nanos = wait(0);
        nanos[5] = 0x33;
        assert!(waits(&nanos, 0).is_empty());
        let cut = &wait(0)[..10];
        assert!(waits(cut, 0).is_empty());
    }

    #[test]
    fn linux_requires_both_waits_and_the_same_zero_duration_helper() {
        use crate::index::{
            op,
            test_image::{BASE, image},
        };
        let mut code = Vec::new();
        let timer = BASE + 0x80;
        for offset in [0x18, 0x10] {
            code.extend([0xba, 3, 0, 0, 0, 0x31, 0xc9]); // seconds and nanos
            code.extend([0x4c, 0x89, 0x6c, 0x24, 8, 0x48, 0x89, 0x6c, 0x24, offset]);
            code.push(0xe8);
            code.extend(((timer - BASE - code.len() - 4) as i32).to_le_bytes());
        }
        let end = BASE + code.len();
        code.resize(0x80, 0x90);
        code.extend(SYSV_ZERO);
        code.resize(0xa0, 0x90);
        let check = |bytes: Vec<u8>| {
            let img = image(Format::Elf, bytes);
            let isa = Isa::X86_64 { win64: false };
            let ix = Index::new(&img, isa);
            let steps = op::decode(&img, isa, BASE, end);
            patches(&ix, sysv_waits(&ix, &steps), 32, SYSV_ZERO)
        };
        let pair = check(code.clone()).unwrap();
        assert_eq!(pair.map(|p| p.site), [BASE + 1, BASE + 23]);
        assert!(
            pair.iter()
                .all(|p| p.len == 1 && p.shipped[0] == 3 && p.patched[0] == 0)
        );
        for at in [1, 6, 9, 18, 0x80] {
            let mut wrong = code.clone();
            wrong[at] ^= 1;
            assert!(check(wrong).is_err(), "byte {at}");
        }
    }

    /// Canary 2.0.102347: one wait's seconds go to a helper, which starts a task whose poll calls
    /// the timer.
    #[test]
    fn a_macos_wait_in_a_task_of_its_own_is_found_at_its_seconds() {
        use crate::{
            image::Segment,
            index::test_image::{BASE, arm64_image},
        };
        const NOP: u32 = 0xD503_201F;
        const RET: u32 = 0xD65F_03C0;
        const TIMER: usize = 24;
        const DATA: usize = BASE + 0x1000;
        let mut words = vec![NOP; 32];
        words[..8].copy_from_slice(&[
            ARM64_SECS | TASK_SECS,
            ARM64_NONE | (TASK_SECS + 1),
            0xAA14_03E5, // mov x5, x20
            0x9400_0005, // bl helper
            ARM64_SECS | TIMER_SECS,
            ARM64_NONE | (TIMER_SECS + 1),
            0x9400_0012, // bl timer
            RET,
        ]);
        words[8..12].copy_from_slice(&[
            0xF900_27E2, // helper: str x2, [sp, #0x48]
            0xB000_0002, // adrp x2, DATA
            0x9101_0042, // add x2, x2, #0x40: the task's vtable
            RET,
        ]);
        words[16..20].copy_from_slice(&[
            0xA94C_066A, // poll: ldp x10, x1, [x19, #0xc0]
            0xB940_D262, // ldr w2, [x19, #0xd0]
            0x9400_0006, // bl timer
            RET,
        ]);
        for (n, word) in ARM64_ZERO.chunks(4).enumerate() {
            words[TIMER + n] = u32::from_le_bytes(word.try_into().unwrap());
        }
        let patches_of = |words: &[u32]| {
            let mut image = arm64_image(words, &[0, 8, 16, TIMER]);
            let mut data = vec![0; 0x80];
            data[0x40 + POLL..][..8].copy_from_slice(&(BASE + 4 * 16).to_le_bytes());
            image.segments.push(Segment {
                addr: DATA,
                bytes: data.into(),
                executable: false,
                writable: false,
            });
            let ix = Index::new(&image, Isa::Aarch64);
            let sites = arm64_waits(&ix, &ix.func(BASE).unwrap().steps());
            patches(&ix, sites, ARM64_ZERO.len(), ARM64_ZERO)
        };
        let pair = patches_of(&words).unwrap();
        assert_eq!(pair.map(|p| p.site), [BASE, BASE + 16]);
        // Each in the register it sets: `mov w2, #0` and `mov w1, #0`.
        let patched = pair.map(|p| p.patched[..p.len].to_vec());
        assert_eq!(
            patched,
            [0x5280_0002_u32, 0x5280_0001].map(|word| word.to_le_bytes().to_vec())
        );
        for (at, word) in [
            (0, 0x5280_0042),  // mov w2, #2: another time
            (1, 0x5280_0023),  // mov w3, #1: a nanosecond more
            (2, 0xAA14_03E2),  // mov x2, x20: other seconds
            (8, NOP),          // the helper keeps no seconds
            (10, 0x9100_0042), // it names another table
            (16, 0x5280_0021), // mov w1, #1: the poll has a time of its own
            (18, NOP),         // the poll calls no timer
        ] {
            let mut wrong = words.clone();
            wrong[at] = word;
            assert!(patches_of(&wrong).is_err(), "word {at}");
        }
    }

    #[test]
    fn macos_waits_become_a_zero_duration() {
        use crate::index::test_image::{BASE, arm64_functions};
        const TIMER: u32 = 16;
        const SECS: u32 = ARM64_SECS | TIMER_SECS;
        const NANOS: u32 = ARM64_NONE | (TIMER_SECS + 1);
        let bl = |at: u32| 0x9400_0000 | (TIMER - at);
        let mut words = vec![0xD503_201F; 32];
        // The page: a wait, one of a second, and the other wait.
        words[..9].copy_from_slice(&[
            SECS,
            NANOS,
            bl(2),
            0x5280_0021, // mov w1, #1
            NANOS,
            bl(5),
            SECS,
            NANOS,
            bl(8),
        ]);
        words[9] = 0xD65F_03C0; // ret
        for (n, word) in ARM64_ZERO.chunks(4).enumerate() {
            words[TIMER as usize + n] = u32::from_le_bytes(word.try_into().unwrap());
        }
        let check = |words: &[u32]| {
            arm64_functions(words, &[0, TIMER as usize], |ix| {
                let steps = ix.func(BASE).unwrap().steps();
                let sites = arm64_waits(ix, &steps);
                patches(ix, sites, ARM64_ZERO.len(), ARM64_ZERO)
            })
        };
        let pair = check(&words).unwrap();
        assert_eq!(pair.map(|p| p.site), [BASE, BASE + 24]);
        for p in pair {
            assert_eq!(p.shipped[..p.len], SECS.to_le_bytes());
            assert_eq!(p.patched[..p.len], (ARM64_NONE | 1).to_le_bytes());
        }
        // Another time, a third wait or a timer that does not ask for zero.
        for (at, word) in [(0, 0x5280_0041), (3, SECS), (16, 0xD503_201F)] {
            let mut wrong = words.clone();
            wrong[at] = word;
            assert!(check(&wrong).is_err(), "word {at}");
        }
    }

    /// Linux Canary 2.0.102348: one wait's seconds go to a helper, which starts a task whose poll
    /// calls the timer.
    #[test]
    fn an_x86_wait_in_a_task_of_its_own_is_found_at_its_seconds() {
        use crate::index::test_image::{BASE, DATA, call, rip, x86_functions};
        const PAGE: usize = 0;
        const HELPER: usize = 0x100;
        const POLLS: usize = 0x200;
        const TIMER: usize = 0x300;
        const VTABLE: usize = 0x40;
        let page = |secs: u8, nanos: u8| {
            let mut code = vec![0xBA, secs, 0, 0, 0, 0x4C, 0x89, 0xFF, 0x31, nanos];
            code.extend(call(BASE + PAGE + code.len(), BASE + HELPER));
            // The plain wait: `mov edx, 3; xor ecx, ecx`, two spills and the timer.
            code.extend([0xBA, 3, 0, 0, 0, 0x31, 0xC9]);
            code.extend([0x4C, 0x89, 0x6C, 0x24, 0x08, 0x48, 0x89, 0x6C, 0x24, 0x18]);
            code.extend(call(BASE + PAGE + code.len(), BASE + TIMER));
            code.push(0xC3);
            code
        };
        let helper = |keeps: bool| {
            // `sub rsp, 0x40; mov [rsp + 8], rdx` (or `rbx`), the task's vtable, `add rsp, 0x40`.
            let mut code = vec![0x48, 0x83, 0xEC, 0x40, 0x48, 0x89];
            code.extend([if keeps { 0x54 } else { 0x5C }, 0x24, 0x08]);
            code.extend(rip(
                &[0x48, 0x8D, 0x05],
                BASE + HELPER + code.len(),
                DATA + VTABLE,
            ));
            code.extend([0x48, 0x83, 0xC4, 0x40, 0xC3]);
            code
        };
        let poll = |loads: bool| {
            // `mov rdx, [rdi + 0xc8]` (or `mov edx, 1`), `mov ecx, [rdi + 0xd0]`, the timer.
            let mut code = if loads {
                vec![0x48, 0x8B, 0x97, 0xC8, 0, 0, 0]
            } else {
                vec![0xBA, 1, 0, 0, 0]
            };
            code.extend([0x8B, 0x8F, 0xD0, 0, 0, 0]);
            code.extend(call(BASE + POLLS + code.len(), BASE + TIMER));
            code.push(0xC3);
            code
        };
        let mut timer = SYSV_ZERO.to_vec();
        timer.extend([0, 0xC3]);
        let mut data = vec![0; 0x80];
        data[VTABLE + POLL..][..8].copy_from_slice(&(BASE + POLLS).to_le_bytes());
        let check = |page: Vec<u8>, helper: Vec<u8>, poll: Vec<u8>| {
            let functions = [
                (PAGE, page),
                (HELPER, helper),
                (POLLS, poll),
                (TIMER, timer.clone()),
            ];
            x86_functions(&functions, &data, |ix| {
                let steps = ix.func(BASE + PAGE).unwrap().steps();
                let mut sites = sysv_waits(ix, &steps);
                sites.extend(x86_task_waits(ix, &steps, 32, SYSV_ZERO));
                patches(ix, sites, 32, SYSV_ZERO).map(|pair| pair.map(|p| p.site))
            })
        };
        assert_eq!(
            check(page(3, 0xC9), helper(true), poll(true)),
            Ok([BASE + PAGE + 1, BASE + PAGE + 16])
        );
        for (page, helper, poll) in [
            (page(2, 0xC9), helper(true), poll(true)),  // another time
            (page(3, 0xC0), helper(true), poll(true)),  // `xor eax, eax`: nanos not zeroed
            (page(3, 0xC9), helper(false), poll(true)), // the helper keeps no seconds
            (page(3, 0xC9), helper(true), poll(false)), // the poll has a time of its own
        ] {
            assert!(check(page, helper, poll).is_err());
        }
    }
}

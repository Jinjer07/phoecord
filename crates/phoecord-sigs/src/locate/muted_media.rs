//! Where a muted server loses its activity badge on the server list, which
//! MutedServersActivityBadge takes away.
//!
//! The client sums up what goes on in a server (voice, streams, a stage, activities) in one
//! function, the source of the badge on its server list icon. It asks whether the server is muted
//! and, if it is, answers with nothing: the counterpart of the `isMuted` call Vencord's
//! MutedServersActivityBadge turns into `false` in `GuildMediaStateStore`.
//!
//! The mute check is found from the server tooltip, which asks the same question before it writes
//! "Muted": it is the tooltip's one callee that looks up a server's settings (kind 1) and tail-jumps
//! into the mute test. Of that check's callers, the summary is the one that tells a stage channel
//! (type 13) apart. The patch turns the `test al, al` behind the call into `xor al, al`, so the
//! branch that leaves a muted server is never taken. Seen on Stable 2.0.101989.
//!
//! The Linux build has the same three functions, with the kind in System V's second argument, the
//! calls through the GOT and the check's last jump too. Read on 2.0.101989 to 2.0.102198.
//!
//! So has macOS arm64 (2.0.102170 and 2.0.102275), where the summary goes on past the empty answer
//! with `tbz w0, #0` right behind the call. The patch makes that branch a plain `b`.

use crate::{
    Found,
    index::{Func, Index, Isa},
    locate::{CodePatch, server_tooltip},
    one,
};

/// The most bytes the mute check itself takes (77 on Stable 2.0.101989).
const CHECK_MOST: usize = 0x80;
/// `mov edx, 1` on Windows, `mov esi, 1` on Linux: the settings are a server's.
const GUILD_KIND: [u8; 5] = [0xBA, 1, 0, 0, 0];
const GUILD_KIND_SYSV: [u8; 5] = [0xBE, 1, 0, 0, 0];
/// `jmp qword ptr [rip + rel32]`, how the Linux build leaves for a function in another crate.
const SLOT_JUMP: [u8; 2] = [0xFF, 0x25];
/// `ChannelType::GuildStageVoice`.
const STAGE: u8 = 13;
/// How far behind the call its `test al, al; jne` may be: the registers of the empty answer are
/// set in between.
const BRANCH_WITHIN: usize = 0x40;
/// `test al, al; jne rel32`.
const BRANCH: [u8; 4] = [0x84, 0xC0, 0x0F, 0x85];
/// `xor al, al`, which leaves `al` zero and `ZF` set.
const NEVER: [u8; 2] = [0x30, 0xC0];

/// The patch that makes a muted server's activity count like any other's.
pub fn muted_patch(ix: &Index<'_>) -> Found<CodePatch> {
    let win64 = match ix.isa {
        Isa::X86_64 { win64 } => win64,
        Isa::Aarch64 => return arm64_patch(ix),
        _ => return Err("the muted activity badge is only located on x86-64 and arm64".into()),
    };
    let tooltip = server_tooltip::render(ix)?;
    let code = |func: &Func<'_>| ix.image.read(func.start, func.size());

    let mut checks: Vec<usize> = tooltip
        .calls()
        .into_iter()
        .filter(|&callee| {
            ix.func(callee).ok().is_some_and(|f| {
                f.size() <= CHECK_MOST && code(&f).is_some_and(|code| is_mute_check(code, win64))
            })
        })
        .collect();
    checks.sort_unstable();
    checks.dedup();
    let check = ix.func(one("the server mute check", &checks)?)?;

    let mut summaries: Vec<usize> = check
        .callers()
        .iter()
        .filter(|f| code(f).is_some_and(compares_a_stage))
        .map(|f| f.start)
        .collect();
    summaries.sort_unstable();
    summaries.dedup();
    let summary = ix.func(one("the server activity summary", &summaries)?)?;

    let sites: Vec<usize> = summary
        .calls_at()
        .into_iter()
        .filter(|&(_, callee)| callee == check.start)
        .filter_map(|(site, _)| {
            let after = site + call_len(ix.image.read(site, 2)?)?;
            let tail = ix
                .image
                .read(after, BRANCH_WITHIN.min(summary.end - after))?;
            branch(tail).map(|at| after + at)
        })
        .collect();
    let site = one("the muted server branch", &sites)?;
    CodePatch::at(ix, site, &NEVER)
}

/// [`muted_patch`] on arm64.
fn arm64_patch(ix: &Index<'_>) -> Found<CodePatch> {
    let words = |func: &Func<'_>| {
        let code = ix.image.read(func.start, func.size()).unwrap_or_default();
        code.as_chunks::<4>()
            .0
            .iter()
            .map(|&word| u32::from_le_bytes(word))
            .collect::<Vec<_>>()
    };
    let mut checks = server_tooltip::render(ix)?.calls();
    checks.sort_unstable();
    checks.dedup();
    checks.retain(|&callee| {
        ix.func(callee)
            .is_ok_and(|f| f.size() <= CHECK_MOST && arm64_mute_check(&words(&f)))
    });
    let check = ix.func(one("the server mute check", &checks)?)?;
    let summary = check
        .flat_callers()
        .filter(|f| arm64_compares_a_stage(&words(f)))
        .one("the server activity summary")?;
    let code = words(&summary);
    let sites: Vec<(usize, u32)> = summary
        .calls_at()
        .into_iter()
        .filter(|&(_, callee)| callee == check.start)
        .filter_map(|(site, _)| {
            let next = (site - summary.start) / 4 + 1;
            let (at, patched) = arm64_branch(code.get(next..)?)?;
            Some((site + 4 + 4 * at, patched))
        })
        .collect();
    let (site, patched) = one("the muted server branch", &sites)?;
    CodePatch::at(ix, site, &patched.to_le_bytes())
}

/// [`is_mute_check`] on arm64: `mov w1, #1` before a call, `cbz x0` right behind it, then a `b`.
fn arm64_mute_check(code: &[u32]) -> bool {
    let call = |word: u32| word >> 26 == 0b10_0101;
    code.iter()
        .position(|&word| word == 0x5280_0021)
        .and_then(|kind| {
            let at = kind + code[kind..].iter().position(|&word| call(word))?;
            let found = code.get(at + 1)? & 0xFF00_001F == 0xB400_0000;
            Some(found && code[at + 2..].iter().any(|word| word >> 26 == 0b00_0101))
        })
        .unwrap_or(false)
}

/// [`compares_a_stage`] on arm64: `cmp wN, #13` soon after a `ldrh wN`.
fn arm64_compares_a_stage(code: &[u32]) -> bool {
    code.windows(6).any(|w| {
        w[0] & 0xFFC0_0000 == 0x7940_0000
            && w[1..].contains(&(0x7100_001F | u32::from(STAGE) << 10 | (w[0] & 0x1F) << 5))
    })
}

/// The `tbz w0, #0` that skips the empty answer, at most three instructions into what follows the
/// call, and the `b` to the same place.
fn arm64_branch(tail: &[u32]) -> Option<(usize, u32)> {
    let at = tail
        .iter()
        .take(3)
        .position(|word| word & 0xFFF8_001F == 0x3600_0000)?;
    let to = tail[at] >> 5 & 0x3FFF;
    // Forward only.
    (to & 0x2000 == 0).then_some((at, 0x1400_0000 | to))
}

/// Whether `code` is the check: a server's settings looked up and, where there are any, a jump
/// into the mute test.
fn is_mute_check(code: &[u8], win64: bool) -> bool {
    let (kind, jumps) = if win64 {
        (GUILD_KIND, code.contains(&0xE9))
    } else {
        let slot = memchr::memmem::find(code, &SLOT_JUMP).is_some();
        (GUILD_KIND_SYSV, slot || code.contains(&0xE9))
    };
    memchr::memmem::find(code, &kind).is_some()
        && code
            .windows(4)
            .any(|w| w[..3] == [0x48, 0x85, 0xC0] && w[3] == 0x74)
        && jumps
}

/// The length of the call `code` starts with: `call rel32`, or `call qword ptr [rip + rel32]`.
fn call_len(code: &[u8]) -> Option<usize> {
    match code {
        [0xE8, ..] => Some(5),
        [0xFF, 0x15, ..] => Some(6),
        _ => None,
    }
}

/// Whether `code` compares a 16-bit field with a stage channel's type: `cmp word ptr
/// [reg + disp32], 13`.
fn compares_a_stage(code: &[u8]) -> bool {
    code.windows(8).any(|w| {
        w[0] == 0x66 && w[1] == 0x83 && w[2] & 0xF8 == 0xB8 && w[2] != 0xBC && w[7] == STAGE
    })
}

/// Where the first `test al, al; jne rel32` of `tail` starts.
fn branch(tail: &[u8]) -> Option<usize> {
    memchr::memmem::find(tail, &BRANCH)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Stable 2.0.101989's check, 77 bytes at `0xcd9a350`.
    const CHECK: &str = "5657534883ec204889d74889cbe8deb508034889c64881c3b8c00000ba01000000\
                         4889d94989f8e881c5f3024885c074124889c14889f24883c4205b5f5ee9b774f302\
                         31c04883c4205b5f5ec3";

    fn bytes(hex: &str) -> Vec<u8> {
        (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn the_mute_check_is_told_by_its_shape() {
        let code = bytes(CHECK);
        assert!(is_mute_check(&code, true));
        assert!(!is_mute_check(&code, false), "the kind is Win64's");
        let mut other_kind = code;
        let at = memchr::memmem::find(&other_kind, &GUILD_KIND).unwrap();
        other_kind[at + 1] = 0;
        assert!(!is_mute_check(&other_kind, true));
        assert!(!is_mute_check(&[0xC3], true));
    }

    #[test]
    fn a_system_v_mute_check_leaves_through_a_slot() {
        // mov esi, 1; call [rip]; test rax, rax; je +9; mov rdi, rax; jmp [rip]; xor eax, eax; ret
        let mut code = bytes("be01000000ff15000000004885c074094889c7ff250000000031c0c3");
        assert!(is_mute_check(&code, false));
        assert!(!is_mute_check(&code, true), "the kind is System V's");
        // The same answer given back instead of asked on: no jump out.
        let jump = memchr::memmem::find(&code, &SLOT_JUMP).unwrap();
        code[jump..jump + 6].fill(0x90);
        assert!(!is_mute_check(&code, false));
    }

    /// The check of macOS 2.0.102170.
    const CHECK_ARM64: [u32; 19] = [
        0xA9BD_57F6,
        0xA901_4FF4,
        0xA902_7BFD,
        0x9100_83FD,
        0xAA01_03F4,
        0xAA00_03F5,
        0x9408_7897, // bl, the time
        0xAA00_03F3,
        0x5298_1708,
        0x8B08_02A0,
        0x5280_0021, // mov w1, #1
        0xAA14_03E2,
        0x9403_6F2D, // bl, the settings
        0xB400_00C0, // cbz x0
        0xAA13_03E1,
        0xA942_7BFD,
        0xA941_4FF4,
        0xA8C3_57F6,
        0x1403_60D0, // b, the mute test
    ];

    #[test]
    fn the_arm64_check_is_told_by_its_shape() {
        assert!(arm64_mute_check(&CHECK_ARM64));
        // Another kind, the lookup's answer not asked for, no jump out.
        for (at, word) in [(10, 0x5280_0001), (13, 0xB500_00C0), (18, 0xD65F_03C0)] {
            let mut other = CHECK_ARM64;
            other[at] = word;
            assert!(!arm64_mute_check(&other), "word {at}");
        }
        assert!(!arm64_mute_check(&[0x5280_0021]));
    }

    #[test]
    fn an_arm64_stage_compare_reads_the_same_register() {
        // `ldrh w8, [x0, #0xbc]; nop; cmp w8, #13`, then with another register and another type.
        let code = |cmp| [0x7941_7808, 0xD503_201F, cmp, 0, 0, 0];
        assert!(arm64_compares_a_stage(&code(0x7100_351F)));
        assert!(!arm64_compares_a_stage(&code(0x7100_353F)));
        assert!(!arm64_compares_a_stage(&code(0x7100_091F)));
    }

    #[test]
    fn the_arm64_branch_past_the_empty_answer_is_always_taken() {
        // `mov x22, #0; tbz w0, #0, +0x1c`, as in both builds.
        let tail = [0xD280_0016, 0x3600_00E0, 0x5280_0017];
        assert_eq!(arm64_branch(&tail), Some((1, 0x1400_0007)));
        // `tbnz`, another register, a branch back, or one too far on.
        for word in [0x3700_0100, 0x3600_0101, 0x3607_FF00] {
            assert_eq!(arm64_branch(&[word]), None, "{word:#x}");
        }
        assert_eq!(arm64_branch(&[0, 0, 0, 0x3600_0100]), None);
    }

    #[test]
    fn a_calls_length_is_told_by_its_opcode() {
        assert_eq!(call_len(&[0xE8, 0]), Some(5));
        assert_eq!(call_len(&[0xFF, 0x15]), Some(6));
        assert_eq!(call_len(&[0xFF, 0xD0]), None, "call rax");
    }

    #[test]
    fn a_stage_compare_is_told_from_other_compares() {
        // `cmp word ptr [rax + 0xbc], 0xd`.
        assert!(compares_a_stage(&[0x66, 0x83, 0xB8, 0xBC, 0, 0, 0, 0x0D]));
        assert!(!compares_a_stage(&[0x66, 0x83, 0xB8, 0xBC, 0, 0, 0, 0x02]));
        assert!(!compares_a_stage(&[0x83, 0xB8, 0xBC, 0, 0, 0, 0x0D, 0x90]));
    }

    #[test]
    fn the_branch_behind_the_check_is_found_past_the_empty_answer() {
        // `mov bl, 1; xor r13d, r13d; test al, al; jne`.
        let tail = [
            0xB3, 1, 0x45, 0x31, 0xED, 0x84, 0xC0, 0x0F, 0x85, 0, 1, 0, 0,
        ];
        assert_eq!(branch(&tail), Some(5));
        assert_eq!(branch(&[0x84, 0xC0, 0x74, 0x10]), None);
    }
}

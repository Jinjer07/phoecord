//! The two 3-second waits of a server's onboarding page, which NoOnboardingDelay
//! cuts to nothing.
//!
//! Each is an async block in `nav/member/onboarding.rs` that awaits a
//! `Duration::from_secs(3)` timer and then updates the page (Vencord's
//! NoOnboardingDelay turns the web client's `3e3` delay into `0`). The timer
//! helper takes the duration as `secs` in `r8` and `nanos` in `r9d` and answers
//! ready at once for a zero duration, so each patch turns the `push 3` that
//! loads `secs` into `push 0`.

use crate::{
    Found,
    index::{Index, Isa},
    locate::CodePatch,
};

/// The source file the waits are written in, as Windows builds name it.
const SOURCE: &str = "nav\\member\\onboarding.rs";

/// `push 3; pop r8; xor r9d, r9d; call rel32`: a 3-second `Duration` handed to
/// the timer helper. The `3` is the byte at offset 1.
const WAIT: [u8; 8] = [0x6A, 0x03, 0x41, 0x58, 0x45, 0x31, 0xC9, 0xE8];

/// `test r8, r8`.
const TESTS_SECS: [u8; 3] = [0x4D, 0x85, 0xC0];

/// Both waits' `push 3` made `push 0`, in address order.
pub fn delay_patches(ix: &Index<'_>) -> Found<[CodePatch; 2]> {
    if !matches!(ix.isa, Isa::X86_64 { win64: true }) {
        return Err("the onboarding delay is patched on Windows x86-64 only".into());
    }
    let mut sites = Vec::new();
    for func in ix.source(SOURCE).iter() {
        let Some(code) = ix.image.read(func.start, func.end - func.start) else {
            continue;
        };
        sites.extend(waits(code, func.start));
    }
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
    // The helper tests `secs` first (`test r8, r8`): a zero duration is ready at once.
    let head = ix
        .image
        .read(timer, 16)
        .ok_or_else(|| format!("timer helper {timer:#x} is unmapped"))?;
    if memchr::memmem::find(head, &TESTS_SECS).is_none() {
        return Err(format!(
            "timer helper {timer:#x} does not test the duration first"
        ));
    }
    Ok([
        CodePatch::at(ix, first + 1, &[0])?,
        CodePatch::at(ix, second + 1, &[0])?,
    ])
}

/// Each 3-second wait in `code`, which starts at `start`: its address and the helper it calls.
fn waits(code: &[u8], start: usize) -> Vec<(usize, usize)> {
    memchr::memmem::find_iter(code, &WAIT)
        .filter_map(|at| {
            let rel = code.get(at + WAIT.len()..at + WAIT.len() + 4)?;
            let rel = i32::from_le_bytes(rel.try_into().ok()?);
            let next = start + at + WAIT.len() + 4;
            Some((start + at, next.wrapping_add_signed(rel as isize)))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait(rel: i32) -> Vec<u8> {
        let mut code = WAIT.to_vec();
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
            vec![(first, first + 12 + 0x100), (second, second + 12 - 0x20)]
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
}

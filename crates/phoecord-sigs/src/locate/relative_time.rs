//! Relative timestamps ("8 years ago", `<t:…:R>`) rounded down, for DontRoundMyTimestamps.
//!
//! Phoenix ports moment.js' `relativeTime` (`libdiscord/crates/intl/src/relative.rs`): it rounds
//! the seconds, minutes, hours, days, months and years with the C runtime's `round`, six calls in
//! one function. Next to it, the function that says when the label next changes takes
//! `round(x / unit) + 0.5` units. Vencord's plugin sets moment's `relativeTimeRounding` to
//! `Math.floor`; here the seven calls to `round` are pointed at the runtime's `floor` and the
//! `0.5` read at `1.0`, so the label changes when the floored value does.

use crate::{
    Found,
    index::{Index, Isa, Op},
    locate::CodePatch,
};

/// The source file both functions are written in, as Windows builds name it.
const SOURCE: &str = "intl/src\\relative.rs";
/// `addsd xmm0, [rip + disp32]`.
const ADDSD_XMM0_RIP: [u8; 4] = [0xF2, 0x0F, 0x58, 0x05];
/// The `floor` dispatcher's SSE4.1 body: `roundsd xmm0, xmm0, 9` (toward −∞, inexact
/// suppressed), `ret`.
const FLOOR_SSE41: [u8; 7] = [0x66, 0x0F, 0x3A, 0x0B, 0xC0, 0x09, 0xC3];
/// How far from `round` the runtime's other rounding functions sit.
const RUNTIME_REACH: usize = 0x2_0000;
/// The rounds in `relativeTime`: seconds, minutes, hours, days, months, years.
const ROUNDS: usize = 6;

/// The relative time functions as found: what the patches are written from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RelativeTime {
    /// The runtime's `round` and `floor`.
    pub round: usize,
    pub floor: usize,
    /// moment's `relativeTime`, which rounds each unit.
    pub relative: usize,
    /// The `call round` in the next-change function, and its `addsd xmm0, [half]` right after.
    pub next_round: usize,
    pub next_addsd: usize,
}

/// Eight patches, in this order: the six `call round` of `relativeTime` and the next-change
/// function's one made `call floor`, then its `0.5` read at a `1.0`.
pub fn floor_patches(ix: &Index<'_>) -> Found<[CodePatch; 8]> {
    let found = relative_time(ix)?;
    let rounds = round_calls(ix, found.relative, found.round)?;
    let call = |site: usize| CodePatch::at(ix, site + 1, &rel32(site + 5, found.floor)?);
    let one = one_near(ix, found.next_addsd)?;
    let addsd_disp = rel32(found.next_addsd + 8, one)?;
    Ok([
        call(rounds[0])?,
        call(rounds[1])?,
        call(rounds[2])?,
        call(rounds[3])?,
        call(rounds[4])?,
        call(rounds[5])?,
        call(found.next_round)?,
        CodePatch::at(ix, found.next_addsd + 4, &addsd_disp)?,
    ])
}

/// The functions and sites [`floor_patches`] rewrites.
pub fn relative_time(ix: &Index<'_>) -> Found<RelativeTime> {
    if !matches!(ix.isa, Isa::X86_64 { win64: true }) {
        return Err("relative timestamps are patched on Windows x86-64 only".into());
    }
    let mut found = Vec::new();
    for func in ix.source(SOURCE).iter() {
        let calls = func.calls_at();
        for &(site, callee) in &calls {
            let addsd = site + 5;
            let Some(bytes) = ix.image.read(addsd, 8) else {
                continue;
            };
            if bytes[..4] != ADDSD_XMM0_RIP {
                continue;
            }
            let disp = i32::from_le_bytes(bytes[4..8].try_into().expect("4 bytes"));
            let constant = (addsd + 8).wrapping_add_signed(disp as isize);
            if read_f64(ix, constant) != Some(0.5) {
                continue;
            }
            let Some(&(_, relative)) = calls.first() else {
                continue;
            };
            found.push(RelativeTime {
                round: callee,
                floor: 0,
                relative,
                next_round: site,
                next_addsd: addsd,
            });
        }
    }
    found.dedup();
    let [mut found] = found[..] else {
        return Err(format!(
            "relative time: {} `round(x) + 0.5` sites, not 1",
            found.len()
        ));
    };
    found.floor = floor_near(ix, found.round)?;
    Ok(found)
}

/// The `call round` sites of `relativeTime`, exactly [`ROUNDS`] of them.
fn round_calls(ix: &Index<'_>, relative: usize, round: usize) -> Found<[usize; ROUNDS]> {
    let func = ix
        .function(relative)
        .filter(|f| f.start == relative)
        .ok_or_else(|| format!("relativeTime {relative:#x} is no function start"))?;
    let sites = func
        .steps()
        .iter()
        .filter(|step| matches!(step.op, Op::Call(target) if target == round))
        .map(|step| step.at)
        .collect::<Vec<_>>();
    sites.try_into().map_err(|sites: Vec<usize>| {
        format!(
            "relativeTime {relative:#x} rounds {} times, not {ROUNDS}",
            sites.len()
        )
    })
}

/// The runtime's `floor` near its `round`: the one dispatcher whose SSE4.1 path is
/// [`FLOOR_SSE41`] (`cmp [isa_available], 2; jge sse41`).
fn floor_near(ix: &Index<'_>, round: usize) -> Found<usize> {
    let from = round.saturating_sub(RUNTIME_REACH);
    let code = ix
        .image
        .read(from, 2 * RUNTIME_REACH)
        .ok_or_else(|| format!("the runtime around round {round:#x} is unmapped"))?;
    let found = dispatchers(code, from)
        .into_iter()
        .filter(|&(_, sse41)| ix.image.read(sse41, FLOOR_SSE41.len()) == Some(&FLOOR_SSE41[..]))
        .map(|(dispatcher, _)| dispatcher)
        .collect::<Vec<_>>();
    match found[..] {
        [floor] => Ok(floor),
        _ => Err(format!(
            "{} floor dispatchers near round {round:#x}, not 1",
            found.len()
        )),
    }
}

/// Each `cmp dword [rip + x], 2; jge rel32` in `code` (which starts at `start`): its address
/// and the `jge` target.
fn dispatchers(code: &[u8], start: usize) -> Vec<(usize, usize)> {
    (0..code.len().saturating_sub(13))
        .filter(|&at| {
            code[at..at + 2] == [0x83, 0x3D]
                && code[at + 6] == 0x02
                && code[at + 7..at + 9] == [0x0F, 0x8D]
        })
        .map(|at| {
            let rel = i32::from_le_bytes(code[at + 9..at + 13].try_into().expect("4 bytes"));
            (
                start + at,
                (start + at + 13).wrapping_add_signed(rel as isize),
            )
        })
        .collect()
}

/// An 8-aligned `1.0` in read-only data (not code, not writable), the nearest to `site`.
fn one_near(ix: &Index<'_>, site: usize) -> Found<usize> {
    ix.image
        .find_data(&1.0f64.to_le_bytes())
        .into_iter()
        .filter(|&at| at % 8 == 0 && read_only_data(ix, at))
        .filter(|&at| i32::try_from(at as i64 - (site + 8) as i64).is_ok())
        .min_by_key(|&at| at.abs_diff(site))
        .ok_or_else(|| format!("no read-only 1.0 within reach of {site:#x}"))
}

/// Whether `addr` is in a segment that is neither code nor writable.
fn read_only_data(ix: &Index<'_>, addr: usize) -> bool {
    ix.image
        .segments
        .iter()
        .any(|s| !s.executable && !s.writable && (s.addr..s.addr + s.bytes.len()).contains(&addr))
}

fn read_f64(ix: &Index<'_>, addr: usize) -> Option<f64> {
    let bytes = ix.image.read(addr, 8)?;
    Some(f64::from_le_bytes(bytes.try_into().ok()?))
}

/// The `rel32` at an instruction ending at `next` that reaches `to`.
fn rel32(next: usize, to: usize) -> Found<[u8; 4]> {
    i32::try_from(to as i64 - next as i64)
        .map(i32::to_le_bytes)
        .map_err(|_| format!("{to:#x} is out of rel32 reach from {next:#x}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dispatchers_are_read_with_their_sse41_target() {
        let mut code = vec![0xCC; 4];
        // cmp dword [rip+0x11223344], 2; jge +0x100
        code.extend([0x83, 0x3D, 0x44, 0x33, 0x22, 0x11, 0x02, 0x0F, 0x8D]);
        code.extend(0x100i32.to_le_bytes());
        code.extend([0xCC; 4]);
        // a compare with 3 is no dispatcher
        code.extend([0x83, 0x3D, 0, 0, 0, 0, 0x03, 0x0F, 0x8D, 0, 0, 0, 0]);
        code.extend([0xCC; 16]);
        let start = 0x5000;
        assert_eq!(
            dispatchers(&code, start),
            vec![(start + 4, start + 4 + 13 + 0x100)]
        );
    }

    #[test]
    fn rel32_reaches_both_ways_and_refuses_far_targets() {
        assert_eq!(rel32(0x1000, 0x1010), Ok(0x10i32.to_le_bytes()));
        assert_eq!(rel32(0x1010, 0x1000), Ok((-0x10i32).to_le_bytes()));
        assert!(rel32(0, 0x1_0000_0000).is_err());
    }
}

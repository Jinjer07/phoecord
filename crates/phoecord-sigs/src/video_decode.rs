//! SoftwareVideoDecode's place in Phoenix's media engine, `discord_media_core.dll` (2.0.x): where
//! a received video stream's decoder is given its chain of hardware decoders.
//!
//! The engine opens one decoder for each video it receives (a stream or a camera). That decoder
//! is first built with the software decoder of the stream's codec alone; then, when the engine
//! has hardware decoders for the codec (Media Foundation on the graphics card, DXVA, NVDEC), the
//! chain of them is attached, and the decoder opens on the chain's first one, keeping software
//! for when a hardware one fails. When the engine has no hardware decoder for the codec, the
//! chain is `None` and the decoder is returned as it was built: it decodes in software.
//!
//! The site is the test of that `Option` right after the decoder is built (read from Stable
//! 2.0.102170 and Canary 2.0.102280):
//!
//! ```text
//! call   build_software_decoder      ; (out, config, ...)
//! mov    edi, [rsi+8]                ; the chain's tag
//! cmp    edi, -2                     ; None
//! je     return                      ; -> add rsp, ...; pop ...; ret
//! lea    rcx, [rsp+...]
//! mov    r8d, 0x310                  ; the decoder's size (0x308 on Stable)
//! mov    rdx, r15
//! call   memcpy                      ; then the chain is cloned and attached
//! ```
//!
//! Turning the `je` into a `jmp` returns every decoder the way the engine returns one for a codec
//! without hardware: software only. Nothing else changes; the engine's log says which decoder
//! each stream opened on ("Video decoder selected").
//!
//! Like [`crate::media_gain`], it reads raw sections, not an [`crate::index::Index`]: the library
//! is over 80 MB and is read while it loads. Registers and frame offsets are not compared.
//!
//! H265 has a second hardware path the chain does not hold: the engine's own "direct" DXVA HEVC
//! decoder (`libdiscord.log`: `video playback: backend=native(dxva)`, then `Video decoder
//! selected` with `dxva h265`). The engine adds it to its decoders unless the environment
//! variable [`DIRECT_HEVC`] says `0`, `off` or `false` (read from Stable 2.0.102170 and Canary
//! 2.0.102348: unset means on); then it logs `the direct DXVA HEVC decoder is off: HEVC decodes
//! on Media Foundation alone`. [`names_direct_hevc`] says whether a build reads that variable.

use crate::{Found, media_gain::Span};
use iced_x86::{Code, Decoder, DecoderOptions, Instruction, Mnemonic, OpKind, Register};

/// The decoder's size the engine copies right after the test lies in this range (0x308 and
/// 0x310 on the builds read).
const SIZE: std::ops::RangeInclusive<u64> = 0x200..=0x400;

/// The test that skips the hardware chain when there is none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChainTest {
    /// The `je rel32` (`0F 84`, six bytes).
    pub branch: usize,
    /// Where it jumps: the end of the function, with the decoder built in software.
    pub target: usize,
    /// The decoder's size in bytes, as the copy after the test says.
    pub size: u32,
}

impl ChainTest {
    /// The six bytes that make the test always jump: `jmp rel32; nop`.
    pub fn always(&self) -> [u8; 6] {
        let rel = self.target as i64 - (self.branch as i64 + 5);
        let rel = (rel as i32).to_le_bytes();
        [0xE9, rel[0], rel[1], rel[2], rel[3], 0x90]
    }

    /// The six bytes the engine has there: `je rel32`.
    pub fn original(&self) -> [u8; 6] {
        let rel = self.target as i64 - (self.branch as i64 + 6);
        let rel = (rel as i32).to_le_bytes();
        [0x0F, 0x84, rel[0], rel[1], rel[2], rel[3]]
    }
}

/// The engine's switch for its direct DXVA HEVC decoder, read when the engine builds its decoders.
pub const DIRECT_HEVC: &str = "LIBDISCORD_MEDIA_DIRECT_HEVC_DECODE";

/// Whether the library's data names [`DIRECT_HEVC`], so that setting it turns the direct DXVA HEVC
/// decoder off.
pub fn names_direct_hevc(spans: &[Span<'_>]) -> bool {
    let finder = memchr::memmem::Finder::new(DIRECT_HEVC.as_bytes());
    spans
        .iter()
        .filter(|s| !s.executable)
        .any(|s| finder.find(s.bytes).is_some())
}

/// Finds the test in the module's sections, or says how many places looked like it.
pub fn chain_test(spans: &[Span<'_>]) -> Found<ChainTest> {
    let image = Image { spans };
    let mut found = Vec::new();
    for span in spans.iter().filter(|s| s.executable) {
        // `cmp r32, -2` (with or without REX.B) right before `je rel32`.
        for at in memchr::memmem::find_iter(span.bytes, b"\xFE\x0F\x84") {
            let Some(cmp) = at.checked_sub(2) else {
                continue;
            };
            let start = if cmp > 0 && span.bytes[cmp - 1] == 0x41 {
                cmp - 1
            } else {
                cmp
            };
            if let Some(test) = image.test_at(span.addr + start) {
                found.push(test);
            }
        }
    }
    crate::one("test of the hardware decoder chain", &found)
}

struct Image<'s, 'a> {
    spans: &'s [Span<'a>],
}

impl Image<'_, '_> {
    fn insn(&self, addr: usize) -> Option<Instruction> {
        let span = self
            .spans
            .iter()
            .find(|s| s.executable && addr >= s.addr && addr - s.addr < s.bytes.len())?;
        let at = addr - span.addr;
        let end = (at + 15).min(span.bytes.len());
        let mut decoder =
            Decoder::with_ip(64, &span.bytes[at..end], addr as u64, DecoderOptions::NONE);
        let insn = decoder.decode();
        (insn.code() != Code::INVALID).then_some(insn)
    }

    fn after(&self, addr: usize, count: usize) -> Vec<Instruction> {
        let mut out = Vec::with_capacity(count);
        let mut at = addr;
        while out.len() < count {
            let Some(insn) = self.insn(at) else { break };
            at = insn.next_ip() as usize;
            out.push(insn);
        }
        out
    }

    /// The instruction that ends right at `addr` and starts at most `most` bytes before it.
    fn ending_at(
        &self,
        addr: usize,
        most: usize,
        pred: impl Fn(&Instruction) -> bool,
    ) -> Option<Instruction> {
        (1..=most).find_map(|len| {
            self.insn(addr.checked_sub(len)?)
                .filter(|i| i.next_ip() as usize == addr && pred(i))
        })
    }

    /// The whole shape around a `cmp r32, -2` at `cmp`, or `None`.
    fn test_at(&self, cmp: usize) -> Option<ChainTest> {
        let next = self.after(cmp, 6);
        let [cmp_i, je, lea, size, src, copy] = next.as_slice() else {
            return None;
        };
        // cmp r32, -2
        if cmp_i.mnemonic() != Mnemonic::Cmp
            || cmp_i.op0_kind() != OpKind::Register
            || !cmp_i.op0_register().is_gpr32()
            || !matches!(
                cmp_i.op1_kind(),
                OpKind::Immediate8to32 | OpKind::Immediate32
            )
            || cmp_i.immediate(1) as i64 != -2
        {
            return None;
        }
        let tag = cmp_i.op0_register();
        // je rel32 to an epilogue
        if je.code() != Code::Je_rel32_64 || je.len() != 6 {
            return None;
        }
        let target = je.near_branch_target() as usize;
        let epilogue = self.insn(target)?;
        if epilogue.mnemonic() != Mnemonic::Add || epilogue.op0_register() != Register::RSP {
            return None;
        }
        // lea rcx, [rsp+..]; mov r8d, size; mov rdx, r64; call
        if lea.mnemonic() != Mnemonic::Lea
            || lea.op0_register() != Register::RCX
            || lea.memory_base() != Register::RSP
        {
            return None;
        }
        if size.mnemonic() != Mnemonic::Mov
            || size.op0_register() != Register::R8D
            || size.op1_kind() != OpKind::Immediate32
            || !SIZE.contains(&size.immediate(1))
        {
            return None;
        }
        if src.mnemonic() != Mnemonic::Mov
            || src.op0_register() != Register::RDX
            || src.op1_kind() != OpKind::Register
        {
            return None;
        }
        if copy.mnemonic() != Mnemonic::Call || copy.op0_kind() != OpKind::NearBranch64 {
            return None;
        }
        // mov tag, [r64+8], right after the call that builds the decoder.
        let load = self.ending_at(cmp, 7, |i| {
            i.mnemonic() == Mnemonic::Mov
                && i.op0_kind() == OpKind::Register
                && i.op0_register() == tag
                && i.op1_kind() == OpKind::Memory
                && i.memory_displacement64() == 8
                && i.memory_index() == Register::None
                && i.memory_base().is_gpr64()
        })?;
        self.ending_at(load.ip() as usize, 5, |i| {
            i.mnemonic() == Mnemonic::Call && i.op0_kind() == OpKind::NearBranch64
        })?;
        Some(ChainTest {
            branch: je.ip() as usize,
            target,
            size: size.immediate32(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shape as Canary 2.0.102280 has it, at 0x1000, with padding around.
    fn sample(size: u32) -> Vec<u8> {
        let mut code = vec![0xCCu8; 0x10];
        // call +0 (the builder)
        code.extend([0xE8, 0, 0, 0, 0]);
        // mov edi, [rsi+8]
        code.extend([0x8B, 0x7E, 0x08]);
        // cmp edi, -2
        code.extend([0x83, 0xFF, 0xFE]);
        // je +0x20 (to the epilogue below)
        code.extend([0x0F, 0x84, 0x20, 0, 0, 0]);
        // lea rcx, [rsp+0xf8]
        code.extend([0x48, 0x8D, 0x8C, 0x24, 0xF8, 0, 0, 0]);
        // mov r8d, size
        code.extend([0x41, 0xB8]);
        code.extend(size.to_le_bytes());
        // mov rdx, r15
        code.extend([0x4C, 0x89, 0xFA]);
        // call +0 (the copy)
        code.extend([0xE8, 0, 0, 0, 0]);
        code.resize(0x10 + 5 + 3 + 3 + 6 + 0x20, 0x90);
        // add rsp, 0x408; ret
        code.extend([0x48, 0x81, 0xC4, 0x08, 0x04, 0, 0, 0xC3]);
        code.extend([0xCC; 0x10]);
        code
    }

    fn find(code: &[u8]) -> Found<ChainTest> {
        chain_test(&[Span {
            addr: 0x1000,
            bytes: code,
            executable: true,
        }])
    }

    #[test]
    fn the_test_and_its_epilogue_are_found() {
        let code = sample(0x310);
        let found = find(&code).unwrap();
        let branch = 0x1000 + 0x10 + 5 + 3 + 3;
        assert_eq!(found.branch, branch);
        assert_eq!(found.target, branch + 6 + 0x20);
        assert_eq!(found.size, 0x310);
        assert_eq!(&code[branch - 0x1000..][..6], &found.original());
        // The jump lands on the same place.
        let always = found.always();
        assert_eq!(always[0], 0xE9);
        let rel = i32::from_le_bytes([always[1], always[2], always[3], always[4]]);
        assert_eq!(branch as i64 + 5 + i64::from(rel), found.target as i64);
        assert_eq!(always[5], 0x90);
    }

    #[test]
    fn another_size_or_target_is_not_it() {
        assert!(find(&sample(0x40)).is_err());
        let mut code = sample(0x310);
        // The jump goes somewhere that is not an epilogue.
        let at = code.len() - 0x10 - 8;
        code[at] = 0x90;
        assert!(find(&code).is_err());
    }

    #[test]
    fn the_hevc_switch_is_named_in_data_only() {
        let mut data = b"...video decodersLIBDISCORD_MEDIA_DIRECT_HEVC_DECODE\xa0:^".to_vec();
        let with = [Span {
            addr: 0x2000,
            bytes: &data,
            executable: false,
        }];
        assert!(names_direct_hevc(&with));
        let in_code = [Span {
            addr: 0x2000,
            bytes: &data,
            executable: true,
        }];
        assert!(!names_direct_hevc(&in_code));
        data.truncate(30);
        let cut = [Span {
            addr: 0x2000,
            bytes: &data,
            executable: false,
        }];
        assert!(!names_direct_hevc(&cut));
    }

    #[test]
    fn two_places_are_a_miss() {
        let mut code = sample(0x310);
        code.extend(sample(0x308));
        assert!(find(&code).unwrap_err().contains("2 times"));
    }
}

//! Voice and audio (task 2.3.16), the pure parts. So far VolumeBooster (Vencord: VolumeBooster,
//! by Nuckyz, sadan and Vendicated, GPL-3.0-or-later): a higher ceiling for a user's and a
//! stream's volume.
//!
//! Phoenix has the 200 % ceiling (an `f32` in percent) in several places: the clamps of the
//! client and of its voice driver, the volume slider of the menus and the stream volume button's
//! own slider. Each is an instruction with a `[rip+disp32]` operand reading one shared literal
//! ([`crate::found::VolumeSite`]). The literal is shared by many other places, so it is never
//! changed: the hook (`hooks::volume`) points those instructions at a value of PhoeCord's own.
//!
//! ```toml
//! [plugins.volume_booster]
//! enabled = true
//! multiplier = 2   # 1 to 10: the ceiling is 200 % times this
//! ```
//!
//! On 2.0.x the audio engine (`discord_media_core.dll`) caps the gain at 200 % once more; that
//! cap is raised too (`hooks::media_gain`). On macOS (arm64) the ceilings stand in the instructions
//! themselves (`macos::volume`, [`percent_word`], [`gain_word`]). **Not checked live.**

use phoecord_transport::config::Config;

/// The plugin's table in `config.toml`.
pub const ID: &str = "volume_booster";
/// The client's own ceiling, in percent.
pub const NATIVE_CEILING: f32 = 200.0;
/// Vencord's default multiplier.
pub const DEFAULT_MULTIPLIER: f64 = 2.0;
/// The owner's limit for the feature: ten times the client's ceiling.
pub const MAX_MULTIPLIER: f64 = 10.0;

/// The ceiling the user asked for, in percent: `None` unless the plugin is on and the ceiling
/// would be above the client's own.
pub fn ceiling(cfg: &Config) -> Option<f32> {
    if !cfg.is_enabled(ID) {
        return None;
    }
    let multiplier = cfg
        .plugins
        .get(ID)
        .and_then(|t| t.get("multiplier"))
        .and_then(|v| v.as_float().or_else(|| v.as_integer().map(|i| i as f64)))
        .filter(|m| m.is_finite())
        .unwrap_or(DEFAULT_MULTIPLIER)
        .clamp(1.0, MAX_MULTIPLIER);
    let ceiling = NATIVE_CEILING * multiplier as f32;
    (ceiling > NATIVE_CEILING).then_some(ceiling)
}

/// arm64: `movz wN, #0x4348, lsl #16`, the client's 200.0, with `ceiling` in its place, `None`
/// when `word` is another instruction. An immediate holds the upper half of the `f32`, so a
/// ceiling is rounded down to one with nothing below it (less than 1 %; every whole multiplier
/// is exact), and one that is 200 again is `None` too.
pub fn percent_word(word: u32, ceiling: f32) -> Option<u32> {
    const MOVZ: u32 = 0x52A0_0000;
    let upper = |value: f32| value.to_bits() >> 16;
    (word & !0x1F == MOVZ | upper(NATIVE_CEILING) << 5 && upper(ceiling) > upper(NATIVE_CEILING))
        .then(|| MOVZ | upper(ceiling) << 5 | word & 0x1F)
}

/// arm64: `fmov sN, #2.0`, the engine's highest gain, with at least `gain` in its place, `None`
/// when `word` is another instruction or `gain` is out of its reach (31). The immediate has four
/// bits after the leading one; rounded up, since the volume was capped before.
pub fn gain_word(word: u32, gain: f32) -> Option<u32> {
    const FMOV_2: u32 = 0x1E20_1000;
    if word & !0x1F != FMOV_2 {
        return None;
    }
    // The immediates from 0 on are 2.0, 2.125, ... 31.0 in order.
    let value = |imm: u32| (1.0 + (imm & 0xF) as f32 / 16.0) * (2u32 << (imm >> 4)) as f32;
    (0..0x40)
        .find(|&imm| value(imm) >= gain)
        .map(|imm| word | imm << 13)
}

/// The whole instruction: four bytes of opcode and `disp32`.
pub const INSTRUCTION_LEN: usize = 8;

/// The address the operand is read from, if `code` at address `at` is the instruction `opcode`
/// starts, with a RIP-relative operand.
pub fn loaded_from(code: [u8; INSTRUCTION_LEN], opcode: [u8; 4], at: usize) -> Option<usize> {
    if code[..4] != opcode {
        return None;
    }
    let disp = i32::from_le_bytes([code[4], code[5], code[6], code[7]]);
    (at + INSTRUCTION_LEN).checked_add_signed(disp as isize)
}

/// The `disp32` that makes the instruction at `at` load from `value_at`, if it is in reach.
pub fn displacement(at: usize, value_at: usize) -> Option<[u8; 4]> {
    let next = at.checked_add(INSTRUCTION_LEN)?;
    let delta = (value_at as i128) - (next as i128);
    i32::try_from(delta).ok().map(i32::to_le_bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(multiplier: Option<&str>, enabled: bool) -> Config {
        let mut text = format!("[plugins.volume_booster]\nenabled = {enabled}\n");
        if let Some(m) = multiplier {
            text.push_str(&format!("multiplier = {m}\n"));
        }
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.toml");
        std::fs::write(&file, text).unwrap();
        Config::load(&file).unwrap()
    }

    #[test]
    fn off_until_enabled_then_twice_the_client_ceiling() {
        assert_eq!(ceiling(&Config::default()), None);
        assert_eq!(ceiling(&config(Some("5"), false)), None);
        assert_eq!(ceiling(&config(None, true)), Some(400.0));
    }

    #[test]
    fn the_multiplier_is_bounded() {
        assert_eq!(ceiling(&config(Some("5"), true)), Some(1000.0));
        assert_eq!(ceiling(&config(Some("1.5"), true)), Some(300.0));
        assert_eq!(ceiling(&config(Some("1000"), true)), Some(2000.0));
        // Nothing to lift.
        assert_eq!(ceiling(&config(Some("1"), true)), None);
        assert_eq!(ceiling(&config(Some("-3"), true)), None);
        // Not a number: the default.
        assert_eq!(ceiling(&config(Some("\"loud\""), true)), Some(400.0));
        assert_eq!(ceiling(&config(Some("nan"), true)), Some(400.0));
    }

    #[test]
    fn arm64_makes_the_ceiling_in_the_instruction() {
        // movz w8, #0x43c8, lsl #16; movz w9, #0x44fa, lsl #16.
        assert_eq!(percent_word(0x52A8_6908, 400.0), Some(0x52A8_7908));
        assert_eq!(percent_word(0x52A8_6909, 2000.0), Some(0x52A8_9F49));
        // Steps of 2 between 256 and 512.
        let word = percent_word(0x52A8_6908, 333.3).unwrap();
        assert_eq!(f32::from_bits((word >> 5 & 0xFFFF) << 16), 332.0);
        // Nothing above 200 left; 100.0; another instruction.
        assert_eq!(percent_word(0x52A8_6908, 200.5), None);
        assert_eq!(percent_word(0x52A8_5908, 400.0), None);
        assert_eq!(percent_word(0xD503_201F, 400.0), None);
    }

    #[test]
    fn arm64_makes_the_gain_in_the_instruction() {
        // fmov s1, #4.0; fmov s0, #10.0; fmov s0, #20.0.
        assert_eq!(gain_word(0x1E20_1001, 4.0), Some(0x1E22_1001));
        assert_eq!(gain_word(0x1E20_1000, 10.0), Some(0x1E24_9000));
        assert_eq!(gain_word(0x1E20_1000, 20.0), Some(0x1E26_9000));
        // 3.333 is rounded up to 3.375.
        assert_eq!(gain_word(0x1E20_1000, 3.333), Some(0x1E21_7000));
        assert_eq!(gain_word(0x1E20_1000, 32.0), None);
        // fmov s0, #1.0.
        assert_eq!(gain_word(0x1E2E_1000, 4.0), None);
    }

    #[test]
    fn the_load_is_recognised_and_repointed() {
        let at = 0x1000usize;
        let mut code = [0xF3, 0x0F, 0x10, 0x35, 0x10, 0, 0, 0];
        let load = [0xF3, 0x0F, 0x10, 0x35];
        assert_eq!(loaded_from(code, load, at), Some(0x1018));
        code[4..].copy_from_slice(&displacement(at, 0x800).unwrap());
        assert_eq!(loaded_from(code, load, at), Some(0x800));
        // Another register, another instruction.
        code[3] = 0x05;
        assert_eq!(loaded_from(code, load, at), None);
        #[cfg(target_pointer_width = "64")]
        assert_eq!(displacement(at, 0x1_0000_0000), None);
    }
}

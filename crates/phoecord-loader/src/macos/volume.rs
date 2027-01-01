//! VolumeBooster on macOS (arm64, #1657): the counterpart of `hooks::volume` and
//! `hooks::media_gain`.
//!
//! arm64 makes the client's 200 % in a register (`movz wN, #0x4348, lsl #16`) instead of loading
//! it from a constant, so the ceiling is written into that one instruction
//! ([`voice::percent_word`]) and no memory of PhoeCord's own is needed. Each is checked to be the
//! client's before anything is written, and places that only work together go all or none.
//!
//! The media engine (`libdiscord_media_core.dylib`) caps the gain once more. dyld tells of every
//! image it loads before that image's code runs, and the engine is patched there. Where the
//! client runs its engine in a process of its own (`Discord Helper (Media Engine)`), PhoeCord is
//! not in that process and what is heard stays at 200 %.

use super::{detour, mach, memory::ProcessMemory};
use crate::found::{Scan, VolumeSite as Site};
use crate::log::Logger;
use crate::ui::voice;
use phoecord_sigs::media_gain::{GainSites, VOLUME_CEILING};
use phoecord_sigs::media_gain_arm64::{MODULE, gain_sites};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Instant;

/// The ceiling in percent; set once, before dyld is asked to tell of images.
static CEILING: OnceLock<f32> = OnceLock::new();
/// The engine library is patched (or was tried) once per process.
static DONE: AtomicBool = AtomicBool::new(false);

/// VolumeBooster, if the user switched it on: the client's clamps and sliders, then the engine.
/// Out until a live test (`skip::not_run_on_mac`).
pub fn install(log: &Logger, scan: &Scan<'_>, base: usize) {
    use crate::hooks::skip;
    use phoecord_transport::config::{Config, Paths};
    let id = voice::ID;
    if skip::skipped("patches") {
        return;
    }
    let Some(ceiling) = Config::load(&Paths::resolve().config)
        .ok()
        .and_then(|cfg| voice::ceiling(&cfg))
    else {
        return;
    };
    if let Some(why) = skip::not_run_on_mac(id) {
        return log.log(&format!("{id}: off ({why})"));
    }
    // The stream slider's three places only make sense together.
    let groups: [(&str, &[Site]); 5] = [
        ("user", &[Site::UserClamp]),
        ("stream", &[Site::StreamClamp]),
        ("engine", &[Site::EngineClamp]),
        ("menu slider", &[Site::MenuSliderMax]),
        (
            "stream slider",
            &[Site::StreamDrag, Site::StreamFill, Site::StreamKeys],
        ),
    ];
    let mut on = Vec::new();
    for (name, sites) in groups {
        let raised = located(scan, sites)
            .map(|rvas| {
                rvas.into_iter()
                    .map(|rva| (base + rva as usize, Raise::Percent(ceiling)))
                    .collect::<Vec<_>>()
            })
            // SAFETY: each address is the unique match of its locator in this image, mapped for
            // the life of the process.
            .and_then(|places| unsafe { raise_all(&places) });
        match raised {
            Ok(()) => on.push(name),
            Err(e) => log.log(&format!("{id}: {name} stays at 200 % ({e})")),
        }
    }
    if on.is_empty() {
        return;
    }
    log.log(&format!(
        "{id}: ceiling {ceiling} % ({}), not run on a Mac before",
        on.join(", ")
    ));
    watch_engine(log, ceiling);
}

/// Where the client makes the ceiling of `sites`. With the menus' slider come the places that
/// make it again at 200 % when its volume changed elsewhere, on a build that has them.
fn located(scan: &Scan<'_>, sites: &[Site]) -> Result<Vec<u32>, String> {
    let mut rvas = Vec::new();
    for &site in sites {
        rvas.push(scan.volume_load(site).map_err(|e| e.to_string())?.rva);
        if site == Site::MenuSliderMax {
            let renewal = scan.volume_menu_renewal().map_err(|e| e.to_string())?;
            rvas.extend(renewal.into_iter().flatten());
        }
    }
    Ok(rvas)
}

/// What an instruction that makes a ceiling is to make instead.
#[derive(Clone, Copy, Debug)]
enum Raise {
    /// In place of 200 (%).
    Percent(f32),
    /// In place of a gain of 2.
    Gain(f32),
}

impl Raise {
    fn word(self, shipped: u32) -> Option<u32> {
        match self {
            Raise::Percent(ceiling) => voice::percent_word(shipped, ceiling),
            Raise::Gain(gain) => voice::gain_word(shipped, gain),
        }
    }
}

/// Raises every place, or none: all are read before one is written, and those written are put
/// back when a later one is refused.
///
/// # Safety
/// Every address is an instruction of an image that stays mapped, found by its locator.
unsafe fn raise_all(places: &[(usize, Raise)]) -> Result<(), String> {
    let mut words = Vec::with_capacity(places.len());
    for &(at, raise) in places {
        let mut live = [0u8; 4];
        if !ProcessMemory.read(at, &mut live) {
            return Err(format!("{at:#x} is not readable"));
        }
        let raised = raise
            .word(u32::from_le_bytes(live))
            .ok_or_else(|| format!("{at:#x} does not make the client's ceiling"))?;
        words.push((at, live, raised.to_le_bytes()));
    }
    for (written, (at, _, raised)) in words.iter().enumerate() {
        // SAFETY: one whole instruction, replaced by the same one with another number;
        // `patch_code` keeps every other thread out of it.
        if let Err(e) = unsafe { detour::patch_code(*at, raised) } {
            for (at, shipped, _) in &words[..written] {
                // SAFETY: as above. A refused restore leaves that one raised; the error of the
                // patch is the one to report.
                let _ = unsafe { detour::patch_code(*at, shipped) };
            }
            return Err(format!("{at:#x}: {e}"));
        }
    }
    Ok(())
}

/// Raises the engine's own cap when dyld loads the library, or now if it is there.
fn watch_engine(log: &Logger, ceiling: f32) {
    let _ = CEILING.set(ceiling);
    log.log(&format!("{}: engine gain: waiting for {MODULE}", voice::ID));
    // SAFETY: a callback that lives for the process. dyld calls it for each image already loaded
    // before this returns, then for each new one.
    unsafe { mach::_dyld_register_func_for_add_image(on_image) };
}

/// Runs for every image the process loads, before its code does; only the engine is looked at.
unsafe extern "C" fn on_image(header: *const libc::c_void, slide: isize) {
    if DONE.load(Ordering::Acquire) {
        return;
    }
    // A panic must not unwind into dyld.
    let _ = std::panic::catch_unwind(|| {
        // SAFETY: dyld hands the header of an image it just mapped, and its slide.
        let Some((addr, code)) = (unsafe { engine_image(header, slide) }) else {
            return;
        };
        if DONE.swap(true, Ordering::AcqRel) {
            return;
        }
        let Some(&ceiling) = CEILING.get() else {
            return;
        };
        let started = Instant::now();
        let raised = gain_sites(addr, code)
            .map_err(|e| format!("not located: {e}"))
            // SAFETY: the locator's own sites in that code.
            .and_then(|sites| unsafe { raise_all(&engine_places(&sites, ceiling)) });
        Logger::from_env().log(&match raised {
            Ok(()) => format!(
                "{}: engine gain ceiling {ceiling} % in {MODULE} (user and stream volume; {} ms)",
                voice::ID,
                started.elapsed().as_millis()
            ),
            Err(e) => format!("{}: engine gain unchanged ({e})", voice::ID),
        });
    });
}

/// The engine's four sites: the volume in percent, the rest as a gain.
fn engine_places(sites: &GainSites, ceiling: f32) -> [(usize, Raise); 4] {
    sites.loads().map(|(at, shipped)| {
        let raise = if shipped == VOLUME_CEILING {
            Raise::Percent(ceiling)
        } else {
            Raise::Gain(ceiling / 100.0)
        };
        (at, raise)
    })
}

/// The address and the bytes of `__text`, when the image dyld tells of is the engine library.
///
/// # Safety
/// `header` is null or the header of a mapped image, which dyld slid by `slide`.
pub(super) unsafe fn engine_image(
    header: *const libc::c_void,
    slide: isize,
) -> Option<(usize, &'static [u8])> {
    if header.is_null() {
        return None;
    }
    // SAFETY: the caller's contract: the load commands follow the header.
    let (addr, len) = engine_code(unsafe { load_commands(header.cast()) })?;
    let addr = addr.wrapping_add_signed(slide);
    // SAFETY: the library's `__text`, mapped where dyld slid it; the client never unloads it
    // while its voice engine is there.
    Some((addr, unsafe {
        std::slice::from_raw_parts(addr as *const u8, len)
    }))
}

/// The import slots (`__got`) of the engine library whose `__text` is mapped at `code`.
///
/// # Safety
/// `code` is the address [`engine_image`] gave, of an image that stays loaded.
pub(super) unsafe fn import_slots(code: usize) -> Option<&'static [AtomicUsize]> {
    let mut info = std::mem::MaybeUninit::<libc::Dl_info>::zeroed();
    // SAFETY: a place for the answer; an address of no image gives 0. What it names as the
    // image's base is its mapped header.
    let image = unsafe {
        if libc::dladdr(code as *const _, info.as_mut_ptr()) == 0 {
            return None;
        }
        load_commands(info.assume_init().dli_fbase.cast::<u8>().cast_const())
    };
    let (text, _) = engine_code(image)?;
    let (addr, len) = section(image, b"__DATA_CONST", b"__got")?;
    let at = code.checked_sub(text)?.checked_add(addr)?;
    // SAFETY: the section, mapped where dyld slid the image; read and written as atomic words.
    at.is_multiple_of(8)
        .then(|| unsafe { std::slice::from_raw_parts(at as *const AtomicUsize, len / 8) })
}

/// Bytes of a 64-bit Mach header.
const HEADER: usize = 32;

/// The Mach header at `header` with its load commands.
///
/// # Safety
/// `header` is the header of a mapped image.
unsafe fn load_commands<'a>(header: *const u8) -> &'a [u8] {
    // SAFETY: the header is 32 bytes, `sizeofcmds` at 20 counts the commands mapped after it.
    unsafe {
        let len = header.add(20).cast::<u32>().read_unaligned() as usize;
        std::slice::from_raw_parts(header, HEADER + len)
    }
}

const LC_ID_DYLIB: u32 = 0xD;
const LC_SEGMENT_64: u32 = 0x19;

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(*bytes.get(at..)?.first_chunk()?))
}

/// The load commands of `image`, a header with its load commands, and their kinds; `None` in the
/// place of one that is cut off, the last.
fn commands(image: &[u8]) -> impl Iterator<Item = Option<(u32, &[u8])>> {
    let mut rest = image.get(HEADER..).unwrap_or_default();
    std::iter::from_fn(move || {
        let (kind, size) = (u32_at(rest, 0)?, u32_at(rest, 4)? as usize);
        let command = rest.get(..size).filter(|c| c.len() >= 8);
        rest = command.map_or(&[], |_| &rest[size..]);
        Some(command.map(|c| (kind, c)))
    })
}

/// The link address and length of a section of `image`, a header with its load commands.
fn section(image: &[u8], segment: &[u8], name: &[u8]) -> Option<(usize, usize)> {
    /// Bytes of a segment command before its sections, and of a section.
    const SEGMENT: usize = 72;
    const SECTION: usize = 80;
    let u64_at = |b: &[u8], at: usize| Some(u64::from_le_bytes(*b.get(at..)?.first_chunk()?));
    let named = |b: &[u8], name: &[u8]| b.split(|&c| c == 0).next() == Some(name);
    let mut found = None;
    for command in commands(image) {
        let (kind, command) = command?;
        if kind != LC_SEGMENT_64 {
            continue;
        }
        for one in command.get(SEGMENT..)?.as_chunks::<SECTION>().0 {
            if named(&one[..16], name) && named(&one[16..32], segment) {
                found = Some((u64_at(one, 32)? as usize, u64_at(one, 40)? as usize));
            }
        }
    }
    found
}

/// The link address and length of `__text` when `image`, a header with its load commands, is the
/// engine library's (by the name it was linked with).
fn engine_code(image: &[u8]) -> Option<(usize, usize)> {
    let (_, id) = commands(image).find_map(|c| c.filter(|(kind, _)| *kind == LC_ID_DYLIB))?;
    let name = id.get(u32_at(id, 8)? as usize..)?;
    let name = name.split(|&c| c == 0).next()?;
    if name.rsplit(|&c| c == b'/').next() != Some(MODULE.as_bytes()) {
        return None;
    }
    section(image, b"__TEXT", b"__text")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `movz w8, #0x4348, lsl #16; fmov s0, w8; ret` and `fmov s0, #2.0; ret`.
    const PERCENT: [u32; 3] = [0x52A8_6908, 0x1E27_0100, 0xD65F_03C0];
    const GAIN: [u32; 2] = [0x1E20_1000, 0xD65F_03C0];

    fn place(words: &[u32]) -> usize {
        let code: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        detour::place_code(&code).unwrap()
    }

    fn call(at: usize) -> f32 {
        // SAFETY: one of the two functions above, which take nothing and return an `f32`.
        let f: extern "C" fn() -> f32 = unsafe { std::mem::transmute(at) };
        std::hint::black_box(f)()
    }

    #[test]
    fn the_running_code_makes_the_new_ceilings() {
        let (percent, gain) = (place(&PERCENT), place(&GAIN));
        assert_eq!((call(percent), call(gain)), (200.0, 2.0));
        let places = [(percent, Raise::Percent(500.0)), (gain, Raise::Gain(5.0))];
        // SAFETY: the two functions above, which stay mapped.
        unsafe { raise_all(&places) }.unwrap();
        assert_eq!((call(percent), call(gain)), (500.0, 5.0));
        // Raised once, they are no longer the client's.
        // SAFETY: as above.
        assert!(unsafe { raise_all(&places) }.is_err());
        assert_eq!((call(percent), call(gain)), (500.0, 5.0));
    }

    #[test]
    fn a_group_is_raised_whole_or_not_at_all() {
        let (percent, gain) = (place(&PERCENT), place(&GAIN));
        // The second is no percent.
        let places = [
            (percent, Raise::Percent(500.0)),
            (gain, Raise::Percent(500.0)),
        ];
        // SAFETY: as above.
        assert!(unsafe { raise_all(&places) }.is_err());
        assert_eq!((call(percent), call(gain)), (200.0, 2.0));
    }

    /// A header with an `LC_ID_DYLIB` of `name` and a `__TEXT` segment with one section.
    fn library(name: &str) -> Vec<u8> {
        let mut image = vec![0u8; HEADER];
        let mut id = vec![0u8; 24];
        id.extend(name.as_bytes());
        id.resize(id.len().next_multiple_of(8) + 8, 0);
        let len = id.len() as u32;
        id[..4].copy_from_slice(&0xDu32.to_le_bytes());
        id[4..8].copy_from_slice(&len.to_le_bytes());
        id[8..12].copy_from_slice(&24u32.to_le_bytes());
        let mut segment = vec![0u8; 72 + 80];
        segment[..4].copy_from_slice(&0x19u32.to_le_bytes());
        segment[4..8].copy_from_slice(&152u32.to_le_bytes());
        segment[72..78].copy_from_slice(b"__text");
        segment[88..94].copy_from_slice(b"__TEXT");
        segment[104..112].copy_from_slice(&0x4000u64.to_le_bytes());
        segment[112..120].copy_from_slice(&0x1234u64.to_le_bytes());
        image.extend(segment);
        image.extend(id);
        image
    }

    #[test]
    fn only_the_engine_library_is_read() {
        let engine = library("@rpath/libdiscord_media_core.dylib");
        assert_eq!(engine_code(&engine), Some((0x4000, 0x1234)));
        assert_eq!(engine_code(&library("/usr/lib/libc++.1.dylib")), None);
        assert_eq!(
            engine_code(&library("@rpath/xlibdiscord_media_core.dylib")),
            None
        );
        assert_eq!(engine_code(&engine[..HEADER]), None);
        assert_eq!(section(&engine, b"__DATA_CONST", b"__got"), None);
        // Cut off in the middle of a command.
        assert_eq!(engine_code(&engine[..engine.len() - 4]), None);
    }

    /// The real library as a file, not loaded: `PHOECORD_MEDIA_DYLIB` names it. Its `__TEXT`
    /// starts the file at address 0, so an offset in it is an address.
    #[test]
    #[ignore = "needs PHOECORD_MEDIA_DYLIB"]
    fn the_real_engine_library_has_the_four_places() {
        let path = std::env::var("PHOECORD_MEDIA_DYLIB").expect("PHOECORD_MEDIA_DYLIB");
        let file = std::fs::read(path).unwrap();
        // SAFETY: a whole Mach-O file starts with its header and load commands.
        let (addr, len) = engine_code(unsafe { load_commands(file.as_ptr()) }).unwrap();
        // Where VoicePing's three import slots are (`macos::voice_flow`).
        // SAFETY: as above.
        let got = section(
            unsafe { load_commands(file.as_ptr()) },
            b"__DATA_CONST",
            b"__got",
        );
        println!("__got {got:x?}");
        assert!(got.is_some_and(|(at, len)| at % 8 == 0 && len >= 24));
        let started = Instant::now();
        let sites = gain_sites(addr, &file[addr..addr + len]).unwrap();
        println!("{sites:x?} in {} ms", started.elapsed().as_millis());
        for (at, raise) in engine_places(&sites, 400.0) {
            let shipped = u32::from_le_bytes(*file[at..].first_chunk().unwrap());
            assert!(raise.word(shipped).is_some(), "{at:#x}");
        }
    }
}

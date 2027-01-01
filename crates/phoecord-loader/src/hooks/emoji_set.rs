//! EmojiSet: Discord's standard emoji drawn from a ZIP of pictures the user picked.
//!
//! Third-party code (EUPL-1.2): see LICENSES/.
//!
//! The client reads a standard emoji's SVG by its name through one function
//! (`phoecord_sigs::locate::emoji_art`): `fn(out, name, len) -> out`, `out` an `Option<Vec<u8>>`.
//! A detour answers there from the ZIP and passes every other name on to the client. The emoji
//! picker prefers ready sheets of many emoji and draws single pictures only when it finds none, so
//! while a set is on the names of its sheets in the client's asset table are given length 0: no
//! sheet is found and the picker draws the same single pictures as the chat.
//!
//! The ZIP stays compressed in memory; a picture is unpacked the first time the client asks for it
//! and kept for the run. No name from the ZIP ever becomes a path. Limits: 64 MiB for the file,
//! 1 MiB for one picture, 1024 pixels per side for a PNG, 16384 entries. A picture that does not
//! read keeps Discord's own. A PNG is handed over inside an SVG, which is what the client draws.
//!
//! `[plugins.emoji_set]`, off by default; `zip` is the file. Read once when the loader starts.
//! Windows and Linux x86-64; on macOS out until a live test (`skip::not_run_on_mac`).

// Without hooks only the reading of the ZIP and the log are used.
#![cfg_attr(not(native_hooks), allow(dead_code))]

use crate::log::Logger;
use std::collections::HashMap;
use std::io::{Cursor, Read};
use std::sync::{Arc, Mutex, PoisonError};

/// The plugin's table in `config.toml`.
pub const ID: &str = phoecord_plugins::emoji_set::PLUGIN_ID;

/// The largest ZIP read.
const MAX_FILE: u64 = 64 << 20;
/// The largest picture in it.
const MAX_ENTRY: u64 = 1 << 20;
/// The most entries a ZIP may have.
const MAX_ENTRIES: usize = 16_384;
/// The longest side of a PNG.
const MAX_SIDE: u32 = 1024;
/// The longest emoji name looked at.
const MAX_NAME: usize = 128;

/// Why a ZIP was not used.
#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    Unreadable(String),
    TooBig,
    TooManyEntries,
    EntryTooBig,
    SameEmojiTwice,
    NoEmoji,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refused::Unreadable(why) => write!(f, "the ZIP could not be read ({why})"),
            Refused::TooBig => write!(f, "the ZIP is larger than 64 MiB"),
            Refused::TooManyEntries => write!(f, "the ZIP has more than {MAX_ENTRIES} entries"),
            Refused::EntryTooBig => write!(f, "a picture in the ZIP is larger than 1 MiB"),
            Refused::SameEmojiTwice => write!(f, "the ZIP has two pictures for the same emoji"),
            Refused::NoEmoji => write!(
                f,
                "no standard emoji found in the ZIP (name the pictures like 1f600.svg or emoji_u1f600.png)"
            ),
        }
    }
}

/// The characters a file stem names, as the key both sides are matched by: the case of the hex
/// digits, the separator and leading zeroes do not count, and the emoji presentation selector
/// (U+FE0F), which some sets keep and others drop, is left out.
pub fn key(stem: &str) -> Option<String> {
    if stem.len() > MAX_NAME {
        return None;
    }
    let mut key = String::new();
    for part in stem
        .strip_prefix("emoji_u")
        .unwrap_or(stem)
        .split(['-', '_'])
    {
        if part.is_empty() || part.len() > 6 || !part.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let c = char::from_u32(u32::from_str_radix(part, 16).ok()?)?;
        if c != '\u{fe0f}' {
            key.push(c);
        }
    }
    (!key.is_empty()).then_some(key)
}

/// Whether the text ends as an SVG does: its root closed, and only comments and spaces after.
fn whole_svg(svg: &str) -> bool {
    let mut rest = svg.trim_end();
    while let Some(at) = rest.strip_suffix("-->").and_then(|rest| rest.rfind("<!--")) {
        rest = rest[..at].trim_end();
    }
    let last = rest.rfind('<').map(|at| &rest[at..]);
    last.is_some_and(|tag| {
        tag.ends_with('>') && tag.starts_with("</svg")
            || tag.ends_with("/>") && tag.starts_with("<svg")
    })
}

/// A PNG of at most [`MAX_SIDE`] pixels a side that decodes to its end.
fn good_png(png: &[u8]) -> bool {
    if !png.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR") {
        return false;
    }
    for offset in [16, 20] {
        let Some(side) = png.get(offset..offset + 4) else {
            return false;
        };
        let side = u32::from_be_bytes([side[0], side[1], side[2], side[3]]);
        if !(1..=MAX_SIDE).contains(&side) {
            return false;
        }
    }
    image::load_from_memory_with_format(png, image::ImageFormat::Png).is_ok()
}

/// The SVG the client gets for a PNG.
fn png_in_svg(png: &[u8]) -> Vec<u8> {
    use base64::Engine;
    let mut svg = String::from(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 36 36"><image width="36" height="36" href="data:image/png;base64,"#,
    );
    base64::engine::general_purpose::STANDARD.encode_string(png, &mut svg);
    svg.push_str("\"/></svg>");
    svg.into_bytes()
}

/// A ZIP matched against the client's emoji names.
pub struct Pack {
    zip: Mutex<zip::ZipArchive<Cursor<Vec<u8>>>>,
    /// By the client's name: the entry and whether it is a PNG.
    pictures: HashMap<String, (usize, bool)>,
    /// What was unpacked, by name; `None` for one that did not read.
    ready: Mutex<HashMap<String, Option<Arc<[u8]>>>>,
}

impl Pack {
    /// Reads the file at `path`.
    pub fn read(path: &std::path::Path, names: &[String]) -> Result<Pack, Refused> {
        let file = std::fs::File::open(path).map_err(|e| Refused::Unreadable(e.to_string()))?;
        let mut bytes = Vec::new();
        file.take(MAX_FILE + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| Refused::Unreadable(e.to_string()))?;
        if bytes.len() as u64 > MAX_FILE {
            return Err(Refused::TooBig);
        }
        Pack::open(bytes, names)
    }

    /// Matches the ZIP `bytes` against the client's `names`.
    pub fn open(bytes: Vec<u8>, names: &[String]) -> Result<Pack, Refused> {
        let mut zip = zip::ZipArchive::new(Cursor::new(bytes))
            .map_err(|e| Refused::Unreadable(e.to_string()))?;
        if zip.len() > MAX_ENTRIES {
            return Err(Refused::TooManyEntries);
        }
        let mut entries = HashMap::new();
        for i in 0..zip.len() {
            let entry = zip
                .by_index(i)
                .map_err(|e| Refused::Unreadable(e.to_string()))?;
            if entry.size() > MAX_ENTRY {
                return Err(Refused::EntryTooBig);
            }
            if entry.is_dir() || entry.size() == 0 {
                continue;
            }
            let path = entry
                .name()
                .map_err(|e| Refused::Unreadable(e.to_string()))?
                .into_owned();
            let Some((stem, ext)) = path
                .rsplit(['/', '\\'])
                .next()
                .and_then(|s| s.rsplit_once('.'))
            else {
                continue;
            };
            let png = ext.eq_ignore_ascii_case("png");
            if !png && !ext.eq_ignore_ascii_case("svg") {
                continue;
            }
            if let Some(name) = key(stem)
                && entries.insert(name, (i, png)).is_some()
            {
                return Err(Refused::SameEmojiTwice);
            }
        }
        // Matched once against the client's own list, so a ZIP of other pictures turns nothing
        // off and the detour needs no parsing.
        let pictures = names
            .iter()
            .filter_map(|name| Some((name.clone(), *entries.get(&key(name)?)?)))
            .collect::<HashMap<_, _>>();
        if pictures.is_empty() {
            return Err(Refused::NoEmoji);
        }
        Ok(Pack {
            zip: Mutex::new(zip),
            pictures,
            ready: Mutex::default(),
        })
    }

    /// How many of the client's emoji the ZIP has.
    pub fn count(&self) -> usize {
        self.pictures.len()
    }

    /// The SVG for the client's emoji `name`, when the ZIP has one that reads.
    pub fn picture(&self, name: &str) -> Option<Arc<[u8]>> {
        let &(index, png) = self.pictures.get(name)?;
        let mut ready = self.ready.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(known) = ready.get(name) {
            return known.clone();
        }
        let made = self.unpack(index, png).map(Arc::from);
        ready.insert(name.to_owned(), made.clone());
        made
    }

    fn unpack(&self, index: usize, png: bool) -> Option<Vec<u8>> {
        let mut zip = self.zip.lock().unwrap_or_else(PoisonError::into_inner);
        let entry = zip.by_index(index).ok()?;
        let size = usize::try_from(entry.size()).ok()?;
        let mut data = Vec::with_capacity(size);
        entry.take(MAX_ENTRY + 1).read_to_end(&mut data).ok()?;
        if data.len() != size {
            return None;
        }
        if png {
            return good_png(&data).then(|| png_in_svg(&data));
        }
        let svg = std::str::from_utf8(&data).ok()?;
        // A file cut short would leave a hole where Discord's picture could be.
        (svg.contains("<svg") && whole_svg(svg)).then_some(data)
    }
}

/// The set in use, once [`start`] read it.
static PACK: Mutex<Option<Arc<Pack>>> = Mutex::new(None);

fn pack() -> Option<Arc<Pack>> {
    PACK.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

/// The ZIP's path from the plugin's settings, when it is on and names one.
fn wanted() -> Option<std::path::PathBuf> {
    use phoecord_transport::config::{Config, Paths, same_setting};
    let config = Config::load(&Paths::resolve().config).ok()?;
    if !config.is_enabled(ID) {
        return None;
    }
    let path = config.plugins.get(ID)?.iter().find_map(|(key, value)| {
        same_setting(key, phoecord_plugins::emoji_set::ZIP)
            .then(|| value.as_str())
            .flatten()
    })?;
    let path = path.trim().trim_matches('"');
    (!path.is_empty()).then(|| std::path::PathBuf::from(path))
}

/// Reads the set, when the plugin is on, and puts the detour in; `base` is the client's image.
pub fn start(log: &Logger, base: usize) {
    if crate::hooks::skip::skipped("emoji_set") {
        return;
    }
    let Some(path) = wanted() else {
        return;
    };
    #[cfg(target_os = "macos")]
    if let Some(why) = crate::hooks::skip::not_run_on_mac("emoji_set") {
        return log.log(&format!("emoji set: off ({why})"));
    }
    #[cfg(native_hooks)]
    install::start(log, base, &path);
    #[cfg(not(native_hooks))]
    {
        let _ = (base, path);
        log.log("emoji set: not drawn (no hooks for this system)");
    }
}

#[cfg(native_hooks)]
mod install {
    use super::{MAX_NAME, PACK, Pack, pack};
    use crate::hook::{HookError, HookSet};
    use crate::hooks::out_first;
    use crate::log::Logger;
    use phoecord_sigs::locate::emoji_art::EmojiArt;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::sync::{Arc, OnceLock, PoisonError};

    /// `Option<Vec<u8>>` as the reader returns it; only `Some` is written here.
    #[repr(C)]
    struct Loaded {
        cap: usize,
        ptr: *mut u8,
        len: usize,
    }

    /// `(out, name, len) -> out`.
    type ReadFn = unsafe extern "C-unwind" fn(*mut Loaded, *const u8, usize) -> *mut Loaded;
    type AllocFn = unsafe extern "C-unwind" fn(usize, usize) -> *mut u8;

    static READ: OnceLock<ReadFn> = OnceLock::new();
    static ALLOC: OnceLock<AllocFn> = OnceLock::new();

    /// The client's emoji names, read from its running image.
    fn names(art: &EmojiArt) -> Option<Vec<String>> {
        let read_u32 = |addr: usize| {
            // SAFETY: an address inside the index the locator found in the client's image, which
            // is mapped for the life of the process; read unaligned.
            Some(unsafe { (addr as *const u32).read_unaligned() })
        };
        let read = |addr: usize, len: usize| {
            (len <= MAX_NAME).then(|| {
                // SAFETY: a name inside the text the locator found, `len` bytes of it.
                unsafe { std::slice::from_raw_parts(addr as *const u8, len) }.to_vec()
            })
        };
        (0..art.count)
            .map(|i| art.name_of(i, read_u32, read))
            .collect()
    }

    pub(super) fn start(log: &Logger, base: usize, path: &std::path::Path) {
        let found = crate::structural::current()
            .ok_or_else(|| "no structural locators on this build".to_owned())
            .and_then(|s| {
                let art = s.targets.emoji_art.as_ref().map_err(Clone::clone)?;
                let allocator = s.targets.allocator.as_ref().map_err(Clone::clone)?;
                Ok((art.moved(|rva| base + rva), base + allocator.alloc))
            });
        let (art, alloc) = match found {
            Ok(found) => found,
            Err(why) => return log.log(&format!("emoji set: off on this build ({why})")),
        };
        let Some(names) = names(&art) else {
            return log.log("emoji set: off (the client's emoji names do not read)");
        };
        let pack = match Pack::read(path, &names) {
            Ok(pack) => pack,
            Err(why) => return log.log(&format!("emoji set: off ({why})")),
        };
        let count = pack.count();
        *PACK.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(pack));
        let installed = match crate::hook::global().lock() {
            Ok(mut set) => set.install_new(|set| prepare(set, art.func, alloc)),
            Err(_) => return log.log("emoji set: off (hook set poisoned)"),
        };
        if let Err(why) = installed {
            *PACK.lock().unwrap_or_else(PoisonError::into_inner) = None;
            return log.log(&format!("emoji set: off ({why})"));
        }
        let sheets = match blank_sheets(&art.sheets) {
            Ok(()) => "the picker draws single pictures",
            Err(why) => {
                log.log(&format!(
                    "emoji set: the picker keeps Discord's sheets ({why})"
                ));
                "the picker keeps its sheets"
            }
        };
        log.log(&format!(
            "emoji set: {count} of {} standard emoji drawn from the ZIP, {sheets}",
            names.len()
        ));
    }

    /// Gives each sheet's name length 0, so the picker finds none.
    fn blank_sheets(slots: &[usize]) -> Result<(), String> {
        for &slot in slots {
            if slot % std::mem::align_of::<usize>() != 0 {
                return Err(format!("a sheet's length at {slot:#x} is not aligned"));
            }
            // SAFETY: the aligned length word of a `&'static str` in the client's asset table; a
            // name of length 0 is still a valid slice, and a word is written whole.
            unsafe { write_word(slot, 0) }?;
        }
        Ok(())
    }

    /// # Safety
    /// `at` is an aligned word of the client's read-only data.
    #[cfg(windows)]
    unsafe fn write_word(at: usize, value: usize) -> Result<(), String> {
        use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};
        let size = std::mem::size_of::<usize>();
        let mut old = 0;
        // SAFETY: the caller's contract; read-write while written, its protection put back.
        unsafe {
            if VirtualProtect(at as *const _, size, PAGE_READWRITE, &mut old) == 0 {
                return Err("its page cannot be written".to_owned());
            }
            (*(at as *const std::sync::atomic::AtomicUsize))
                .store(value, std::sync::atomic::Ordering::Release);
            let mut ignored = 0;
            VirtualProtect(at as *const _, size, old, &mut ignored);
        }
        Ok(())
    }

    /// # Safety
    /// `at` is an aligned word of the client's read-only data.
    #[cfg(target_os = "linux")]
    unsafe fn write_word(at: usize, value: usize) -> Result<(), String> {
        // SAFETY: the caller's contract; an aligned word written whole.
        unsafe { crate::linux::memory::write_protected(at, &value.to_ne_bytes()) }
    }

    /// # Safety
    /// `at` is an aligned word of the client's read-only data.
    #[cfg(target_os = "macos")]
    unsafe fn write_word(at: usize, value: usize) -> Result<(), String> {
        // SAFETY: the caller's contract; an aligned word written whole.
        if unsafe { crate::macos::memory::write_data(at, &value.to_ne_bytes()) } {
            Ok(())
        } else {
            Err("its page cannot be written".to_owned())
        }
    }

    fn prepare(set: &mut HookSet, func: usize, alloc: usize) -> Result<(), HookError> {
        // SAFETY: the client's `__rust_alloc`, as the structural locator found it.
        let _ = ALLOC.set(unsafe { std::mem::transmute::<usize, AllocFn>(alloc) });
        // SAFETY: the entry of the one function the locator found, checked to be hookable; the
        // detour has its signature.
        let original = unsafe { out_first::add(set, func, detour as ReadFn as usize)? };
        // SAFETY: the relocated original of that function, taking its result's slot first.
        let _ = READ.set(unsafe { std::mem::transmute::<usize, ReadFn>(original) });
        Ok(())
    }

    /// The set's picture for `name`, in the client's memory.
    fn serve(name: &[u8]) -> Option<Loaded> {
        let name = std::str::from_utf8(name).ok()?;
        let svg = pack()?.picture(name)?;
        let alloc = *ALLOC.get()?;
        // SAFETY: the client's allocator; the size is not zero (an empty entry is skipped).
        let ptr = unsafe { alloc(svg.len(), 1) };
        if ptr.is_null() {
            return None;
        }
        // SAFETY: `ptr` holds `svg.len()` fresh bytes.
        unsafe { std::ptr::copy_nonoverlapping(svg.as_ptr(), ptr, svg.len()) };
        Some(Loaded {
            cap: svg.len(),
            ptr,
            len: svg.len(),
        })
    }

    /// # Safety
    /// The client's own call of its emoji reader.
    unsafe extern "C-unwind" fn detour(
        out: *mut Loaded,
        name: *const u8,
        len: usize,
    ) -> *mut Loaded {
        if !name.is_null() && (1..=MAX_NAME).contains(&len) {
            let ours = catch_unwind(AssertUnwindSafe(|| {
                // SAFETY: the reader takes a `&str`, valid for this call.
                serve(unsafe { std::slice::from_raw_parts(name, len) })
            }));
            if let Ok(Some(loaded)) = ours {
                // SAFETY: `out` is the reader's return slot, three words.
                unsafe { out.write(loaded) };
                return out;
            }
        }
        match READ.get() {
            // SAFETY: the original, with the client's arguments.
            Some(original) => unsafe { original(out, name, len) },
            // Set before the hook goes in.
            None => out,
        }
    }

    #[cfg(all(test, target_os = "macos"))]
    mod tests {
        use super::*;

        #[test]
        fn a_sheet_s_name_in_read_only_data_loses_its_length() {
            static SHEET: [&str; 2] = ["spritesheet-people", "https://example.org"];
            let len = &raw const SHEET[0] as usize + std::mem::size_of::<usize>();
            let word = || {
                // SAFETY: the length word of the first text, aligned and mapped.
                unsafe { std::ptr::read_volatile(len as *const usize) }
            };
            assert_eq!(word(), "spritesheet-people".len());
            blank_sheets(&[len]).unwrap();
            assert_eq!(word(), 0);
            assert!(blank_sheets(&[len + 1]).is_err());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn archive(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for &(name, data) in entries {
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|n| (*n).to_owned()).collect()
    }

    #[test]
    fn names_match_whatever_case_separator_and_selector() {
        let svg = b"<svg/>";
        let zip = archive(&[
            ("folder/1F600.svg", svg),
            ("emoji_u1f468_1f3fd_200d_1f4bb.SVG", svg),
            ("0023-FE0F-20E3.svg", svg),
            ("2764.svg", svg),
            ("readme.txt", b"hello"),
        ]);
        let names = names(&[
            "1f600",
            "1f468-1f3fd-200d-1f4bb",
            "23-20e3",
            "2764-fe0f",
            "1f468-200d-1f4bb",
        ]);
        let pack = Pack::open(zip, &names).unwrap();
        assert_eq!(pack.count(), 4);
        for name in &names[..4] {
            assert_eq!(
                pack.picture(name).as_deref(),
                Some(&b"<svg/>"[..]),
                "{name}"
            );
        }
        assert!(pack.picture(&names[4]).is_none());
        for bad in ["1f600-", "110000", "d800", "fe0f", "+23", "1f600--fe0f", ""] {
            assert!(key(bad).is_none(), "{bad}");
        }
    }

    fn png(side: u32) -> Vec<u8> {
        let mut out = Vec::new();
        image::RgbaImage::from_pixel(side, side, image::Rgba([127, 0, 0, 255]))
            .write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    #[test]
    fn a_broken_picture_keeps_discords_and_the_rest_still_draw() {
        let good = png(8);
        let big = png(MAX_SIDE + 1);
        let cut = &good[..good.len() - 20];
        let entries: [(&str, &[u8], bool); 9] = [
            ("1f600.png", b"not PNG", false),
            ("1f601.png", &good, true),
            ("1f602.png", cut, false),
            ("1f603.png", &big, false),
            ("1f604.svg", b"<svg/>", true),
            (
                "1f605.svg",
                b"<svg><path/></svg >\n<!-- by hand -->\n",
                true,
            ),
            ("1f606.svg", b"<svg><path d=", false),
            ("1f607.svg", b"<svg><!-- </svg> -->", false),
            ("1f608.svg", b"<g></g>", false),
        ];
        let names: Vec<String> = entries.iter().map(|(f, ..)| f[..5].to_owned()).collect();
        let zip = archive(&entries.map(|(f, d, _)| (f, d)));
        let pack = Pack::open(zip, &names).unwrap();
        for (file, _, drawn) in entries {
            assert_eq!(pack.picture(&file[..5]).is_some(), drawn, "{file}");
        }
        let svg = pack.picture("1f601").unwrap();
        assert!(svg.starts_with(b"<svg") && svg.ends_with(b"\"/></svg>"));
    }

    #[test]
    fn broken_empty_and_ambiguous_zips_are_refused() {
        let names = names(&["1f600"]);
        let bad = |zip: Vec<u8>| Pack::open(zip, &names).err().unwrap();
        assert!(matches!(bad(b"not a ZIP".to_vec()), Refused::Unreadable(_)));
        assert_eq!(bad(archive(&[])), Refused::NoEmoji);
        assert_eq!(bad(archive(&[("face.svg", b"<svg/>")])), Refused::NoEmoji);
        assert_eq!(
            bad(archive(&[("1f600.png", &vec![0; (1 << 20) + 1])])),
            Refused::EntryTooBig
        );
        assert_eq!(
            bad(archive(&[("1f600.svg", b"a"), ("other/1F600.png", b"b")])),
            Refused::SameEmojiTwice
        );
    }
}

//! A theme's `@font-face`s: font files handed to GPUI's text system, and Discord's own families
//! made to stand for another.
//!
//! The files a `url()` names are read when the theme is applied, from the theme's folder or
//! PhoeCord's `themes` folder and nowhere else, and kept for the process: GPUI keeps the bytes
//! without copying them. They are handed to `TextSystem::add_fonts` on Discord's UI thread, at the
//! next layout of the outermost container ([`super::layout::enter_div`]), on the `TextSystem` the
//! `resolve_font` detour last saw. That detour also rewrites a `gg sans` (or `ABC Ginto`) family
//! to the theme's main family and `gg sans mono` to its code family before the lookup, so a
//! change shows once text is laid out again.
//!
//! Discord also keeps the widths it measured of display names (the member list's, up to 4096, for
//! the process), by the name, the family, the size and the weights. The family there is the one
//! Discord asked for, so a name measured under one theme was drawn in the next one's font at the
//! old width, its last letters cut. The second detour, on what picks a name's font, names the
//! theme's family there too: names measured in different fonts are kept apart.
//!
//! Each window also keeps what `resolve_font` answered, by the font asked for, until the text
//! system is given fonts: some of a window's text stayed in the font from before a theme (all of
//! it drawn before the hooks went in at a start), and a name could be measured in one and drawn in
//! the other. So a change of families is handed over like a file, by an `add_fonts` of none.
//!
//! Until then both detours keep to the families from before, so nothing is measured in a stand-in
//! for a font the text system does not have yet, nor kept under the wrong family.
//!
//! Third-party code (EUPL-1.2): see LICENSES/.

use crate::hook::{Hook as Detour, HookError, HookSet};
use crate::log::Logger;
use crate::theme::elements::{Face, Src};
use phoecord_core::FontUpdate;
use phoecord_transport::config::Paths;
use phoecord_transport::fonts::{FONT_PLUGIN_ID, FontCache, FontSink, cache_root, families_in};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::SystemTime;

/// The largest font file read. Noto Sans CJK, a collection of every CJK language, is about 20 MB.
const LARGEST: u64 = 64 << 20;

/// The active main and code families applied by detours, `""` keeping Discord's.
static THEME: RwLock<(&'static str, &'static str)> = RwLock::new(("", ""));
/// The families requested by the active theme's `@font-face` rules.
static THEME_TARGET: Mutex<(&'static str, &'static str)> = Mutex::new(("", ""));
/// The families requested by the font loader plugin, overriding [`THEME_TARGET`] per slot.
static OVERRIDE_TARGET: Mutex<(&'static str, &'static str)> = Mutex::new(("", ""));
/// Serializes [`LoaderFontSink::apply`] against [`LoaderFontSink::clear`] so disable cannot be resurrected.
static SINK_LOCK: Mutex<()> = Mutex::new(());
type LoadedFont = (PathBuf, u64, Option<SystemTime>, Vec<String>);

/// Font files read this run, tracked with size and mtime so overwritten paths reload.
static LOADED: Mutex<Vec<LoadedFont>> = Mutex::new(Vec::new());
/// Font files read and not yet handed to the text system.
static PENDING: Mutex<Vec<&'static [u8]>> = Mutex::new(Vec::new());
/// Whether [`PENDING`] holds any or the families changed, read without the lock.
static WAITING: AtomicBool = AtomicBool::new(false);
/// The `TextSystem` Discord last looked a font up in.
static SYSTEM: AtomicUsize = AtomicUsize::new(0);
/// `resolve_font`'s relocated original, once hooked.
static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
/// `add_fonts`, once located.
static ADD: AtomicUsize = AtomicUsize::new(0);
/// `resolve_font`'s address, once located.
static RESOLVE: AtomicUsize = AtomicUsize::new(0);
/// The address of what picks a display name's font, once located.
static NAME: AtomicUsize = AtomicUsize::new(0);
/// Its relocated original, once hooked.
static NAME_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static HOOK: Mutex<Option<(HookSet, Arc<Detour>)>> = Mutex::new(None);

/// `TextSystem::resolve_font(&self, &Font) -> FontId`, the family the `Font`'s first field.
type ResolveFn = unsafe extern "C" fn(usize, usize) -> usize;
/// What picks a display name's font: `(out, style, size, cx) -> out`, `out`'s first field the
/// family.
type NameFn = unsafe extern "C" fn(usize, usize, usize, usize) -> usize;
/// `TextSystem::add_fonts(&self, Vec<Cow<'static, [u8]>>)`, the `Vec` by pointer: an
/// `anyhow::Error` or null.
type AddFn = unsafe extern "C" fn(usize, *mut [usize; 3]) -> usize;

/// Discord's two families a face can stand for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Role {
    Main,
    Mono,
}

impl Role {
    fn of(family: &str) -> Option<Self> {
        let family = family.trim().to_ascii_lowercase();
        if family.starts_with("gg sans mono") {
            Some(Self::Mono)
        } else if family.starts_with("gg sans") || family.starts_with("abc ginto") {
            Some(Self::Main)
        } else {
            None
        }
    }
}

/// Finds `resolve_font`, `add_fonts` and what picks a display name's font (RVAs of the structural
/// targets) in the image at `base`.
pub(super) fn start(base: usize, log: &Logger) {
    let Some(targets) = crate::structural::current().map(|s| &s.targets) else {
        return;
    };
    match &targets.resolve_font {
        Ok(rva) => RESOLVE.store(base.wrapping_add(*rva), Ordering::Release),
        Err(why) => log.log(&format!("element rules: @font-face families off ({why})")),
    }
    match &targets.add_fonts {
        Ok(rva) => ADD.store(base.wrapping_add(*rva), Ordering::Release),
        Err(why) => log.log(&format!("element rules: @font-face files off ({why})")),
    }
    match &targets.name_font {
        Ok(rva) => NAME.store(base.wrapping_add(*rva), Ordering::Release),
        Err(why) => log.log(&format!(
            "element rules: names keep the widths of the font they were first drawn in ({why})"
        )),
    }
}

/// Whether font files, or a change of families, wait for the text system.
pub(crate) fn waiting() -> bool {
    WAITING.load(Ordering::Acquire)
}

fn pick(over: &'static str, theme: &'static str) -> &'static str {
    if !over.is_empty() { over } else { theme }
}

fn effective_target() -> (&'static str, &'static str) {
    let theme = *THEME_TARGET.lock().unwrap_or_else(PoisonError::into_inner);
    let over = *OVERRIDE_TARGET
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    (pick(over.0, theme.0), pick(over.1, theme.1))
}

/// Keeps font hooks active until resets finish flushing GPUI's cache inside `hand_over`.
fn hook_wanted() -> bool {
    effective_target() != ("", "") || waiting()
}

fn can_hand_over() -> bool {
    ADD.load(Ordering::Acquire) != 0 && super::FOUND.get().is_some()
}

fn apply_target(hand_over_ready: bool, log: &Logger) {
    let effective = effective_target();
    if !hand_over_ready {
        // No `add_fonts`, or no container layout to call it in: the families change at once.
        *THEME.write().unwrap_or_else(PoisonError::into_inner) = effective;
    } else if *THEME.read().unwrap_or_else(PoisonError::into_inner) != effective {
        WAITING.store(true, Ordering::Release);
    }
    if let Err(why) = hook(hook_wanted()) {
        log.log(&format!("element rules: @font-face off ({why})"));
    }
}

/// Sets plugin font overrides (`None` reverts that slot to the active theme family).
/// Validates and stages both slots under the plugin font cache before mutating global state.
pub(crate) fn set_override(
    main: Option<(&str, &[PathBuf])>,
    mono: Option<(&str, &[PathBuf])>,
    log: &Logger,
) -> Result<(), String> {
    set_override_with(
        main,
        mono,
        &cache_root(&Paths::resolve().data),
        can_hand_over(),
        log,
    )
}

fn set_override_with(
    main: Option<(&str, &[PathBuf])>,
    mono: Option<(&str, &[PathBuf])>,
    cache_dir: &Path,
    hand_over_ready: bool,
    log: &Logger,
) -> Result<(), String> {
    let mut staged = Vec::new();
    let mut stage_slot =
        |slot: Option<(&str, &[PathBuf])>, label: &str| -> Result<&'static str, String> {
            let Some((family, paths)) = slot else {
                return Ok("");
            };
            let family = family.trim();
            if family.is_empty() {
                return Ok("");
            }
            let mut slot_fonts = Vec::with_capacity(paths.len());
            for path in paths {
                slot_fonts.push(stage_from_cache(path, cache_dir)?);
            }
            let interned = crate::hooks::element::intern(family)
                .ok_or_else(|| format!("{label} font family {family:?} could not be interned"))?;
            staged.extend(slot_fonts);
            Ok(interned)
        };
    let next = (stage_slot(main, "main")?, stage_slot(mono, "mono")?);
    commit_fonts(staged);
    *OVERRIDE_TARGET
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = next;
    apply_target(hand_over_ready, log);
    Ok(())
}

/// Clears plugin overrides and returns whether element-rule hooks need syncing.
fn clear_override(log: &Logger) -> bool {
    let had_override = {
        let mut over = OVERRIDE_TARGET
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let had = *over != ("", "");
        *over = ("", "");
        had
    };
    if !had_override && !waiting() {
        // Still reconcile detours if hooks stayed in after a prior reset flush.
        if let Err(why) = hook(hook_wanted()) {
            log.log(&format!("element rules: @font-face off ({why})"));
        }
        return false;
    }
    apply_target(can_hand_over(), log);
    true
}

/// Loader-side [`FontSink`] backed by the plugin font cache and GPUI font hooks.
pub struct LoaderFontSink {
    /// The engine's FontLoader toggle counter; odd means on.
    toggle: Arc<AtomicU64>,
}

impl LoaderFontSink {
    pub fn new(toggle: Arc<AtomicU64>) -> Self {
        Self { toggle }
    }
}

impl FontSink for LoaderFontSink {
    fn has_cached(&self, plugin: &str, slug: &str) -> bool {
        plugin == FONT_PLUGIN_ID && FontCache::new(cache_root(&Paths::resolve().data)).has(slug)
    }

    fn apply(&self, plugin: &str, update: FontUpdate) -> Result<(), String> {
        if plugin != FONT_PLUGIN_ID {
            return Err(format!("plugin {plugin:?} cannot apply fonts"));
        }
        if let Some(why) = super::unusable() {
            return Err(format!("element rules unavailable ({why})"));
        }
        if RESOLVE.load(Ordering::Acquire) == 0 {
            return Err("resolve_font was not located".to_owned());
        }
        if ADD.load(Ordering::Acquire) == 0 {
            return Err("add_fonts was not located".to_owned());
        }
        let _op = SINK_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        // Under the lock: `Engine::apply` publishes the toggle before clearing,
        // so an apply racing a disable cannot put the font back.
        if self.toggle.load(Ordering::Acquire) % 2 == 0 {
            return Err("font_loader is off".into());
        }
        let cache = FontCache::new(cache_root(&Paths::resolve().data));
        let resolve_slot = |pack: Option<phoecord_core::FontPack>| {
            let Some(pack) = pack else {
                return Ok(None);
            };
            let cached = if pack.files.is_empty() {
                cache.read(&pack.slug)?
            } else {
                cache.write(&pack)?
            };
            let paths = cache.paths(&cached)?;
            Ok::<_, String>(Some((cached.family, paths)))
        };
        let main = resolve_slot(update.main)?;
        let mono = resolve_slot(update.mono)?;
        let log = Logger::from_env();
        set_override(
            main.as_ref().map(|(f, p)| (f.as_str(), p.as_slice())),
            mono.as_ref().map(|(f, p)| (f.as_str(), p.as_slice())),
            &log,
        )?;
        super::sync_fonts(&log);
        Ok(())
    }

    fn clear(&self, plugin: &str) {
        if plugin != FONT_PLUGIN_ID {
            return;
        }
        let _op = SINK_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let log = Logger::from_env();
        if clear_override(&log) {
            super::sync_fonts(&log);
        }
    }
}

/// Reads the files of `faces` and sets the families they make Discord's stand for: `local()`
/// names a family, a `url()` face named for one of Discord's families stands for the one family
/// in its file. `dir` is the theme file's folder.
pub(super) fn apply(faces: &[Face], dir: Option<&Path>, log: &Logger) {
    let themes = Paths::resolve().data.join("themes");
    let roots = [dir.map(Path::to_path_buf), Some(themes)];
    let mut theme = ("", "");
    for face in faces {
        let family = match &face.src {
            Src::Local(family) => family.clone(),
            Src::Url(url) => match load(url, &roots) {
                Ok(families) => match families.as_slice() {
                    _ if families
                        .iter()
                        .any(|f| f.eq_ignore_ascii_case(&face.family)) =>
                    {
                        continue;
                    }
                    [only] if Role::of(&face.family).is_some() => only.clone(),
                    _ => {
                        log.log(&format!(
                            "element rules: line {}: {url} holds {}, not {}",
                            face.line,
                            families.join(", "),
                            face.family
                        ));
                        continue;
                    }
                },
                Err(why) => {
                    log.log(&format!("element rules: line {}: {why}", face.line));
                    continue;
                }
            },
        };
        let slot = match Role::of(&face.family) {
            Some(Role::Main) => &mut theme.0,
            Some(Role::Mono) => &mut theme.1,
            None => {
                log.log(&format!(
                    "element rules: line {}: @font-face for {}: only Discord's families (gg sans, \
                     gg sans mono) take another",
                    face.line, face.family
                ));
                continue;
            }
        };
        if slot.is_empty() {
            *slot = crate::hooks::element::intern(family.trim()).unwrap_or("");
        }
    }
    *THEME_TARGET.lock().unwrap_or_else(PoisonError::into_inner) = theme;
    apply_target(can_hand_over(), log);
}

/// Puts the `resolve_font` detour and the names' in or takes them out.
fn hook(wanted: bool) -> Result<(), String> {
    let target = RESOLVE.load(Ordering::Acquire);
    let mut made = HOOK.lock().unwrap_or_else(PoisonError::into_inner);
    let enabled = made.as_ref().is_some_and(|(_, h)| h.is_enabled());
    if enabled == wanted {
        return Ok(());
    }
    if target == 0 {
        return Err("resolve_font was not located".to_owned());
    }
    if made.is_none() {
        let mut set = HookSet::new();
        // SAFETY: `resolve_font` as the structural locator found it, `(self, &Font) -> FontId`,
        // which the detour takes and passes on unchanged but for the family.
        let hook = unsafe { set.add(target as *const (), on_resolve_font as *const ()) }
            .map_err(|e| e.to_string())?;
        ORIGINAL.store(hook.original() as usize, Ordering::Release);
        let name = NAME.load(Ordering::Acquire);
        if name != 0 {
            // SAFETY: the function as the structural locator found it, `(style, size, cx)` with a
            // return slot, as `NameFn` says.
            match unsafe { add_name_font(&mut set, name) } {
                Ok(original) => NAME_ORIGINAL.store(original, Ordering::Release),
                Err(why) => crate::log::Logger::from_env().log(&format!(
                    "element rules: names keep the widths of the font they were first drawn in \
                     ({why})"
                )),
            }
        }
        *made = Some((set, hook));
    }
    let (set, _) = made.as_ref().ok_or("no hook")?;
    if wanted {
        set.install_all()
    } else {
        set.uninstall_all()
    }
    .map_err(|e| e.to_string())
}

/// Adds [`on_name_font`]'s detour on `name` to `set` and gives the original as a [`NameFn`].
///
/// arm64 passes the return slot in `x8` and the style in `x0`, so there both go through a stub
/// that moves them ([`crate::macos::call`]).
///
/// # Safety
/// `name` is what picks a display name's font, of [`NameFn`]'s arguments and result.
unsafe fn add_name_font(set: &mut HookSet, name: usize) -> Result<usize, HookError> {
    let detour = on_name_font as *const () as usize;
    #[cfg(target_os = "macos")]
    let detour = crate::macos::call::sret_entry(detour).map_err(HookError::from)?;
    // SAFETY: the caller's function, whose arguments the detour takes and passes on unchanged.
    let hook = unsafe { set.add(name as *const (), detour as *const ()) }?;
    let original = hook.original() as usize;
    #[cfg(target_os = "macos")]
    let original = crate::macos::call::sret_thunk(original).map_err(HookError::from)?;
    Ok(original)
}

/// Reads the font file `url`, inside one of `roots`, reloading if size or mtime changed.
fn load(url: &str, roots: &[Option<PathBuf>]) -> Result<Vec<String>, String> {
    // Before anything looks for the file: looking is what reaches the other computer.
    if crate::theme::is_network_path(url) {
        return Err(format!("{url} is on another computer"));
    }
    let path = roots
        .iter()
        .flatten()
        .find_map(|root| {
            let root = std::fs::canonicalize(root).ok()?;
            let path = std::fs::canonicalize(root.join(url)).ok()?;
            path.starts_with(&root).then_some(path)
        })
        .ok_or_else(|| {
            format!("no font file {url} next to the theme or in PhoeCord's themes folder")
        })?;
    load_at(path)
}

struct StagedFont {
    path: PathBuf,
    size: u64,
    mtime: Option<SystemTime>,
    families: Vec<String>,
    bytes: Option<Vec<u8>>,
}

fn is_symlink_or_reparse(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| {
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
            meta.is_symlink() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
        }
        #[cfg(not(windows))]
        {
            meta.is_symlink()
        }
    })
}

/// Strips the `\\?\` verbatim prefix only before a drive letter (`\\?\C:\...` → `C:\...`).
/// `\\?\UNC\...` is a network share: left untouched so the network check still refuses it.
fn strip_verbatim_drive(path: &str) -> &str {
    let rest = path.strip_prefix(r"\\?\").unwrap_or(path);
    let is_drive = rest.as_bytes().get(1).is_some_and(|&b| b == b':')
        && rest
            .as_bytes()
            .first()
            .is_some_and(|b| b.is_ascii_alphabetic());
    if is_drive { rest } else { path }
}

fn stage_from_cache(path: &Path, cache_dir: &Path) -> Result<StagedFont, String> {
    // Callers hand over `canonicalize()` results, which on Windows carry the
    // `\\?\` prefix. Strip only a drive-letter prefix before the network
    // check, so a local cached font is not refused as another computer.
    let lossy = path.to_string_lossy();
    let raw: std::borrow::Cow<str> = strip_verbatim_drive(&lossy).into();
    let path = Path::new(raw.as_ref());
    if crate::theme::is_network_path(&raw) {
        return Err(format!("{raw} is on another computer"));
    }
    if is_symlink_or_reparse(path) {
        return Err(format!("{} must not be a symlink", path.display()));
    }
    if let Some(parent) = path.parent()
        && parent != cache_dir
        && is_symlink_or_reparse(parent)
    {
        return Err(format!("{} must not be a symlink", parent.display()));
    }
    let root =
        std::fs::canonicalize(cache_dir).map_err(|e| format!("{}: {e}", cache_dir.display()))?;
    let canon = std::fs::canonicalize(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if !canon.starts_with(&root) || !canon.is_file() {
        return Err(format!("{} is outside the font cache", path.display()));
    }
    read_font_at(canon)
}

fn read_font_at(path: PathBuf) -> Result<StagedFont, String> {
    let failed = |err: &dyn std::fmt::Display| format!("{}: {err}", path.display());
    let meta = std::fs::metadata(&path).map_err(|e| failed(&e))?;
    let size = meta.len();
    let mtime = meta.modified().ok();
    let known = LOADED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .find(|(known, known_size, known_mtime, _)| {
            *known == path && *known_size == size && *known_mtime == mtime
        })
        .map(|(_, _, _, families)| families.clone());
    if let Some(families) = known {
        return Ok(StagedFont {
            path,
            size,
            mtime,
            families,
            bytes: None,
        });
    }
    if size > LARGEST {
        return Err(failed(&format_args!("larger than {} MiB", LARGEST >> 20)));
    }
    let bytes = std::fs::read(&path).map_err(|e| failed(&e))?;
    let families = families_in(&bytes);
    if families.is_empty() {
        return Err(failed(&"not a font file"));
    }
    Ok(StagedFont {
        path,
        size,
        mtime,
        families,
        bytes: Some(bytes),
    })
}

fn commit_fonts(staged: Vec<StagedFont>) {
    let mut loaded = LOADED.lock().unwrap_or_else(PoisonError::into_inner);
    let mut new_bytes = Vec::new();
    for font in staged {
        let Some(bytes) = font.bytes else {
            continue;
        };
        if loaded.iter().any(|(known, size, mtime, _)| {
            *known == font.path && *size == font.size && *mtime == font.mtime
        }) {
            continue;
        }
        if let Some(entry) = loaded
            .iter_mut()
            .find(|(known, _, _, _)| *known == font.path)
        {
            entry.1 = font.size;
            entry.2 = font.mtime;
            entry.3 = font.families;
        } else {
            loaded.push((font.path, font.size, font.mtime, font.families));
        }
        new_bytes.push(Box::leak(bytes.into_boxed_slice()) as &'static [u8]);
    }
    drop(loaded);
    if !new_bytes.is_empty() {
        PENDING
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend(new_bytes);
        WAITING.store(true, Ordering::Release);
    }
}

fn load_at(path: PathBuf) -> Result<Vec<String>, String> {
    let staged = read_font_at(path)?;
    let families = staged.families.clone();
    commit_fonts(vec![staged]);
    Ok(families)
}

/// Hands the files [`load`] read to the text system: on Discord's UI thread, which owns it, once
/// `resolve_font` saw it. As borrowed `Cow`s, in a `Vec` from Discord's allocator, which the text
/// system frees; an empty one when only the families changed, for the caches it clears.
pub(crate) fn hand_over() {
    /// `Cow::Borrowed`, in the capacity word of `Cow::Owned`'s `Vec`.
    const BORROWED: usize = 1 << 63;
    let (system, add) = (SYSTEM.load(Ordering::Acquire), ADD.load(Ordering::Acquire));
    if system == 0 {
        return;
    }
    let mut fonts = PENDING.lock().unwrap_or_else(PoisonError::into_inner);
    WAITING.store(false, Ordering::Release);
    *THEME.write().unwrap_or_else(PoisonError::into_inner) = effective_target();
    let alloc = super::layout::builders()
        .and_then(|b| b.styling)
        .map(|s| s.alloc);
    // SAFETY: Discord's own allocator, an entry of three words for each font.
    let buffer = alloc
        .filter(|_| add != 0 && !fonts.is_empty())
        .map(|alloc| unsafe { alloc(fonts.len() * 24, 8) })
        .filter(|&buffer| buffer != 0);
    if buffer.is_none() && !fonts.is_empty() {
        Logger::from_env()
            .log("element rules: a theme's font files are left out (no add_fonts or allocator)");
        fonts.clear();
    }
    if add == 0 {
        return;
    }
    let count = fonts.len();
    // An empty `Vec` owns no buffer: its pointer is its entries' alignment.
    let buffer = buffer.unwrap_or(8);
    for (index, font) in fonts.drain(..).enumerate() {
        // SAFETY: `buffer` holds `count` entries of three words.
        unsafe {
            ((buffer + index * 24) as *mut [usize; 3]).write_unaligned([
                BORROWED,
                font.as_ptr() as usize,
                font.len(),
            ]);
        }
    }
    drop(fonts);
    let mut list = [count, buffer, count];
    // SAFETY: `add_fonts` as located, on the `TextSystem` `resolve_font` was handed on this
    // thread, given a `Vec` it owns from here on; the borrowed bytes live for the process.
    let error = unsafe { std::mem::transmute::<usize, AddFn>(add)(system, &raw mut list) };
    let log = Logger::from_env();
    if error != 0 {
        // The `anyhow::Error` is left alone: its vtable is Discord's.
        log.log("element rules: Discord's text system refused a theme's font files");
    } else if count == 0 {
        log.log("element rules: the theme's font families changed; fonts are looked up again");
    } else {
        log.log(&format!(
            "element rules: handed {count} font file(s) to the text system"
        ));
    }
    // What was drawn meanwhile is in the fonts from before.
    super::refresh::want();
}

/// `resolve_font(self, font)`: notes the text system, maps the family, looks it up.
unsafe extern "C" fn on_resolve_font(system: usize, font: usize) -> usize {
    SYSTEM.store(system, Ordering::Release);
    // SAFETY: `resolve_font` received a live `&Font` whose family `SharedString` starts it.
    unsafe { stand_in(font) };
    let original = ORIGINAL.load(Ordering::Acquire);
    // SAFETY: the relocated original, set before the detour went in, with Discord's arguments.
    unsafe { std::mem::transmute::<usize, ResolveFn>(original)(system, font) }
}

/// The display names' font: Discord's choice, its family the one it is measured and drawn in.
unsafe extern "C" fn on_name_font(out: usize, style: usize, size: usize, cx: usize) -> usize {
    let original = NAME_ORIGINAL.load(Ordering::Acquire);
    // SAFETY: the relocated original, set before the detour went in, with Discord's arguments.
    let font = unsafe { std::mem::transmute::<usize, NameFn>(original)(out, style, size, cx) };
    // SAFETY: the original wrote `out`, whose family `SharedString` starts it.
    unsafe { stand_in(out) };
    font
}

/// Names the theme's family in the `SharedString` at `family` if Discord's there stands for it.
///
/// # Safety
/// `family` is null or a live `SharedString` the caller may write.
unsafe fn stand_in(family: usize) {
    let theme = *THEME.read().unwrap_or_else(PoisonError::into_inner);
    // A panic must not unwind into Discord.
    let _ = std::panic::catch_unwind(|| {
        if theme == ("", "") || family == 0 {
            return;
        }
        // SAFETY: the caller's `SharedString`.
        let Some((_, ptr, len)) = (unsafe { super::path::shared_text(family as *const u8) }) else {
            return;
        };
        if len > 256 {
            return;
        }
        // SAFETY: the family's own bytes, live with its `SharedString`.
        let bytes = unsafe { std::slice::from_raw_parts(ptr as *const u8, len) };
        let Some(role) = std::str::from_utf8(bytes).ok().and_then(Role::of) else {
            return;
        };
        let to = match role {
            Role::Main => theme.0,
            Role::Mono => theme.1,
        };
        if to.is_empty() {
            return;
        }
        // SAFETY: the caller's `SharedString` outlives the call, and a static string needs no
        // drop. An `Arc` family overwritten keeps one count it never gives back, so its bytes
        // live on, bounded by Discord's few families.
        unsafe {
            (family as *mut [usize; 3]).write_unaligned([0x18, to.as_ptr() as usize, to.len()])
        };
    });
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn set_waiting(value: bool) {
        WAITING.store(value, Ordering::Release);
    }

    #[test]
    fn discords_families_are_known_by_their_start() {
        assert_eq!(Role::of("gg sans"), Some(Role::Main));
        assert_eq!(Role::of("GG Sans Mono"), Some(Role::Mono));
        assert_eq!(Role::of("ABC Ginto Nord"), Some(Role::Main));
        assert_eq!(Role::of("Figtree"), None);
    }

    /// The name font's detour puts the theme's family in what the original wrote.
    #[test]
    fn a_names_font_is_the_themes() {
        let _guard = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        unsafe extern "C" fn discords(out: usize, _: usize, _: usize, _: usize) -> usize {
            let family = "gg sans";
            // SAFETY: the test's `out`.
            unsafe {
                (out as *mut [usize; 3]).write([0x18, family.as_ptr() as usize, family.len()]);
            }
            out
        }
        let named = || {
            let mut out = [0_usize; 3];
            let at = &raw mut out as usize;
            // SAFETY: `out` holds a `SharedString`, which `discords` writes.
            assert_eq!(unsafe { on_name_font(at, 0, 0, 0) }, at);
            // SAFETY: the static string either wrote.
            unsafe { std::str::from_utf8(std::slice::from_raw_parts(out[1] as *const u8, out[2])) }
                .unwrap()
        };
        NAME_ORIGINAL.store(discords as *const () as usize, Ordering::Release);
        assert_eq!(named(), "gg sans");
        *THEME.write().unwrap() = ("DM Mono", "");
        assert_eq!(named(), "DM Mono");
        *THEME.write().unwrap() = ("", "");
        assert_eq!(named(), "gg sans");
    }

    /// On arm64 the font comes back through `x8` and the style is the first argument: the real
    /// detour, on a function of that shape, hands every argument on and writes where the caller
    /// asked.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_names_font_is_the_themes_on_arm64_too() {
        #[repr(C)]
        #[derive(Clone, Copy)]
        struct Font {
            family: [usize; 3],
            rest: [usize; 3],
        }
        #[inline(never)]
        extern "C" fn discords(style: usize, size: usize, cx: usize) -> Font {
            let family = std::hint::black_box("gg sans");
            Font {
                family: [0x18, family.as_ptr() as usize, family.len()],
                rest: [style, size, cx],
            }
        }
        let _guard = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let call = std::hint::black_box(discords as extern "C" fn(usize, usize, usize) -> Font);
        let asked = || {
            let font = call(5, 16, 0x77);
            let [_, ptr, len] = font.family;
            // SAFETY: the static string `discords` or the detour wrote.
            let family = unsafe {
                std::str::from_utf8(std::slice::from_raw_parts(ptr as *const u8, len)).unwrap()
            };
            (family, font.rest)
        };
        let mut set = HookSet::new();
        // SAFETY: `discords` has the arguments and the return slot of `NameFn`.
        let original = unsafe { add_name_font(&mut set, call as usize) }.unwrap();
        NAME_ORIGINAL.store(original, Ordering::Release);
        set.install_all().unwrap();
        *THEME.write().unwrap() = ("DM Mono", "");
        let themed = asked();
        *THEME.write().unwrap() = ("", "");
        let plain = asked();
        set.uninstall_all().unwrap();
        assert_eq!(themed, ("DM Mono", [5, 16, 0x77]));
        assert_eq!(plain, ("gg sans", [5, 16, 0x77]));
    }

    #[test]
    fn a_font_file_outside_the_theme_folders_is_not_read() {
        let dir = tempfile::tempdir().unwrap();
        let theme = dir.path().join("theme");
        std::fs::create_dir_all(&theme).unwrap();
        std::fs::write(dir.path().join("outside.ttf"), b"x").unwrap();
        let roots = [Some(theme.clone())];
        assert!(load("../outside.ttf", &roots).is_err());
        std::fs::write(theme.join("inside.ttf"), b"not a font").unwrap();
        let why = load("inside.ttf", &roots).unwrap_err();
        assert!(why.ends_with("not a font file"), "{why}");
    }

    /// A face's typographic family wins over its family, English over other languages, and a
    /// file cut short holds none.
    #[test]
    fn a_font_file_holds_the_families_its_name_table_says() {
        let utf16 = |text: &str| {
            text.encode_utf16()
                .flat_map(u16::to_be_bytes)
                .collect::<Vec<_>>()
        };
        let names = [
            (3_u16, 1_u16, 0x407_u16, 16_u16, utf16("Deutsch")),
            (3, 1, 0x409, 1, utf16("Plain")),
            (3, 1, 0x409, 16, utf16("Typo")),
            (1, 0, 0, 1, b"Mac".to_vec()),
        ];
        let mut file = vec![0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        file.extend(b"name");
        file.extend([0; 4]);
        file.extend(28_u32.to_be_bytes());
        file.extend([0; 4]);
        let count = u16::try_from(names.len()).expect("count");
        file.extend([0, 0]);
        file.extend(count.to_be_bytes());
        file.extend((6 + 12 * count).to_be_bytes());
        let mut strings = Vec::<u8>::new();
        for (platform, encoding, language, id, text) in &names {
            let fields = [*platform, *encoding, *language, *id];
            let at = u16::try_from(strings.len()).expect("offset");
            let len = u16::try_from(text.len()).expect("len");
            file.extend(
                fields
                    .into_iter()
                    .chain([len, at])
                    .flat_map(u16::to_be_bytes),
            );
            strings.extend(text);
        }
        file.extend(strings);
        assert_eq!(families_in(&file), ["Typo"]);
        assert_eq!(families_in(&file[..40]), Vec::<String>::new());
    }

    pub(crate) static LOCK: Mutex<()> = Mutex::new(());

    fn reset_state() {
        *THEME.write().unwrap_or_else(PoisonError::into_inner) = ("", "");
        *THEME_TARGET.lock().unwrap_or_else(PoisonError::into_inner) = ("", "");
        *OVERRIDE_TARGET
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = ("", "");
        LOADED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        PENDING
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        WAITING.store(false, Ordering::Release);
        ADD.store(0, Ordering::Release);
        RESOLVE.store(0, Ordering::Release);
    }

    fn sfnt_with_family(family: &str) -> Vec<u8> {
        let text: Vec<u8> = family.encode_utf16().flat_map(u16::to_be_bytes).collect();
        let mut file = vec![0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        file.extend(b"name");
        file.extend([0; 4]);
        file.extend(28_u32.to_be_bytes());
        file.extend([0; 4]);
        file.extend([0, 0, 0, 1]);
        file.extend(18_u16.to_be_bytes());
        let len = u16::try_from(text.len()).expect("len");
        for field in [3_u16, 1, 0x409, 1, len, 0] {
            file.extend(field.to_be_bytes());
        }
        file.extend(text);
        file
    }

    #[test]
    fn plugin_override_layers_over_theme_and_reverts_on_clear() {
        let _guard = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        reset_state();
        let log = Logger::from_env();
        let cache_dir = tempfile::tempdir().unwrap();

        *THEME_TARGET.lock().unwrap() = ("Figtree", "DM Mono");
        apply_target(true, &log);
        assert_eq!(effective_target(), ("Figtree", "DM Mono"));
        assert!(waiting());
        *THEME.write().unwrap() = effective_target();
        WAITING.store(false, Ordering::Release);

        set_override_with(Some(("Inter", &[])), None, cache_dir.path(), true, &log).unwrap();
        assert_eq!(effective_target(), ("Inter", "DM Mono"));
        assert!(waiting());
        *THEME.write().unwrap() = effective_target();
        WAITING.store(false, Ordering::Release);

        set_override_with(
            Some(("Inter", &[])),
            Some(("Inter", &[])),
            cache_dir.path(),
            true,
            &log,
        )
        .unwrap();
        assert_eq!(effective_target(), ("Inter", "Inter"));
        assert!(waiting());
        *THEME.write().unwrap() = effective_target();
        WAITING.store(false, Ordering::Release);

        set_override_with(None, None, cache_dir.path(), true, &log).unwrap();
        assert_eq!(effective_target(), ("Figtree", "DM Mono"));
        assert!(waiting());
        *THEME.write().unwrap() = effective_target();
        WAITING.store(false, Ordering::Release);

        *THEME_TARGET.lock().unwrap() = ("", "");
        apply_target(true, &log);
        assert_eq!(effective_target(), ("", ""));
        assert!(waiting());
        reset_state();
    }

    #[test]
    fn loaded_cache_reloads_when_file_size_or_mtime_changes_but_not_when_unchanged() {
        let _guard = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        reset_state();
        let dir = tempfile::tempdir().unwrap();
        let font_path = dir.path().join("face.ttf");
        std::fs::write(&font_path, sfnt_with_family("Alpha")).unwrap();
        let roots = [Some(dir.path().to_path_buf())];

        assert_eq!(load("face.ttf", &roots).unwrap(), vec!["Alpha"]);
        assert_eq!(PENDING.lock().unwrap().len(), 1);

        // Unchanged file must not be read or leaked again.
        assert_eq!(load("face.ttf", &roots).unwrap(), vec!["Alpha"]);
        assert_eq!(PENDING.lock().unwrap().len(), 1);

        // Different size triggers reload.
        std::fs::write(&font_path, sfnt_with_family("AlphaWide")).unwrap();
        assert_eq!(load("face.ttf", &roots).unwrap(), vec!["AlphaWide"]);
        assert_eq!(PENDING.lock().unwrap().len(), 2);

        // Same size with newer mtime triggers reload.
        let same_size = sfnt_with_family("Beta_Wide");
        assert_eq!(same_size.len(), sfnt_with_family("AlphaWide").len());
        std::fs::write(&font_path, same_size).unwrap();
        let file = std::fs::File::options()
            .write(true)
            .open(&font_path)
            .unwrap();
        file.set_modified(SystemTime::now() + std::time::Duration::from_secs(5))
            .unwrap();
        drop(file);
        assert_eq!(load("face.ttf", &roots).unwrap(), vec!["Beta_Wide"]);
        assert_eq!(PENDING.lock().unwrap().len(), 3);
        reset_state();
    }

    #[test]
    fn reset_keeps_resolve_hook_until_hand_over_flushes_cache() {
        let _guard = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        reset_state();
        assert!(!hook_wanted());

        *THEME_TARGET.lock().unwrap() = ("Inter", "");
        assert!(hook_wanted());

        // Reset leaves WAITING set until hand_over clears it after flushing GPUI's cache.
        *THEME_TARGET.lock().unwrap() = ("", "");
        WAITING.store(true, Ordering::Release);
        assert!(hook_wanted());

        WAITING.store(false, Ordering::Release);
        assert!(!hook_wanted());
        reset_state();
    }

    #[test]
    fn loader_font_sink_refuses_foreign_plugin_and_unready_hooks() {
        let _guard = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        reset_state();
        let sink = LoaderFontSink::new(Arc::new(AtomicU64::new(0)));
        assert!(!sink.has_cached("other_plugin", "inter-reg-v1"));
        assert!(sink.apply("other_plugin", FontUpdate::default()).is_err());
        assert!(sink.apply(FONT_PLUGIN_ID, FontUpdate::default()).is_err());
        assert_eq!(effective_target(), ("", ""));
        assert!(!waiting());
        reset_state();
    }

    #[test]
    fn set_override_is_atomic_on_bad_second_file() {
        let _guard = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        reset_state();
        let dir = tempfile::tempdir().unwrap();
        let pack = dir.path().join("inter");
        std::fs::create_dir_all(&pack).unwrap();
        let good = pack.join("Inter-400.ttf");
        let bad = pack.join("Inter-700.ttf");
        std::fs::write(&good, sfnt_with_family("Inter")).unwrap();
        std::fs::write(&bad, b"not a font").unwrap();
        let log = Logger::from_env();

        let err = set_override_with(Some(("Inter", &[good, bad])), None, dir.path(), true, &log);
        assert!(err.is_err());
        assert!(LOADED.lock().unwrap().is_empty());
        assert!(PENDING.lock().unwrap().is_empty());
        assert!(!waiting());
        assert_eq!(
            *OVERRIDE_TARGET
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
            ("", "")
        );
        reset_state();
    }

    #[test]
    fn clear_is_noop_when_override_is_empty_and_not_waiting() {
        let _guard = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        reset_state();
        let log = Logger::from_env();
        let before = super::super::generation();
        assert!(!clear_override(&log));
        LoaderFontSink::new(Arc::new(AtomicU64::new(0))).clear(FONT_PLUGIN_ID);
        assert_eq!(super::super::generation(), before);
        assert!(!waiting());
        reset_state();
    }

    #[test]
    fn loader_font_sink_clear_waits_for_sink_lock_and_does_not_resurrect() {
        use std::sync::mpsc;
        use std::time::Duration;

        let _guard = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        reset_state();

        let op_guard = SINK_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let (started_tx, started_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        let clear_thread = std::thread::spawn(move || {
            started_tx.send(()).unwrap();
            LoaderFontSink::new(Arc::new(AtomicU64::new(0))).clear(FONT_PLUGIN_ID);
            done_tx.send(()).unwrap();
        });
        started_rx.recv().unwrap();
        assert!(
            done_rx.recv_timeout(Duration::from_millis(50)).is_err(),
            "clear must wait while apply holds SINK_LOCK"
        );

        *OVERRIDE_TARGET
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = ("Inter", "");
        drop(op_guard);
        done_rx.recv().unwrap();
        clear_thread.join().unwrap();

        assert_eq!(
            *OVERRIDE_TARGET
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
            ("", "")
        );
        assert_eq!(effective_target(), ("", ""));
        reset_state();
    }

    #[test]
    fn stage_from_cache_accepts_a_verbatim_prefixed_local_path() {
        // `FontCache::contained_file` and `fonts_feed::validate_slot` hand over
        // `canonicalize()` results, which on Windows carry the `\\?\` prefix.
        // That is a local path, not a UNC share: staging must not refuse it.
        let _guard = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        reset_state();
        let dir = tempfile::tempdir().unwrap();
        let real_dir = dir.path().join("roboto-reg-v1");
        std::fs::create_dir_all(&real_dir).unwrap();
        let real_file = real_dir.join("Roboto-400.ttf");
        std::fs::write(&real_file, sfnt_with_family("Roboto")).unwrap();
        let canon = std::fs::canonicalize(&real_file).unwrap();
        let staged = stage_from_cache(&canon, dir.path()).unwrap();
        assert_eq!(staged.families, vec!["Roboto".to_string()]);
        reset_state();
    }

    #[test]
    fn strip_verbatim_drive_only_before_a_drive_letter() {
        // Drive-letter verbatim paths lose the prefix; UNC stays a network path.
        assert_eq!(
            strip_verbatim_drive(r"\\?\C:\Users\fonts\x.ttf"),
            r"C:\Users\fonts\x.ttf"
        );
        assert_eq!(
            strip_verbatim_drive(r"\\?\d:\fonts\x.ttf"),
            r"d:\fonts\x.ttf"
        );
        assert_eq!(
            strip_verbatim_drive(r"\\?\UNC\server\share\x.ttf"),
            r"\\?\UNC\server\share\x.ttf"
        );
        assert_eq!(
            strip_verbatim_drive(r"C:\Users\fonts\x.ttf"),
            r"C:\Users\fonts\x.ttf"
        );
        assert_eq!(
            strip_verbatim_drive(r"\\server\share\x.ttf"),
            r"\\server\share\x.ttf"
        );
    }

    #[test]
    fn stage_from_cache_refuses_a_unc_verbatim_path() {
        // `\\?\UNC\...` must reach the network check as a UNC path, not become
        // `UNC\...` after a blind prefix strip.
        let _guard = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        reset_state();
        let dir = tempfile::tempdir().unwrap();
        let err = match stage_from_cache(Path::new(r"\\?\UNC\server\share\font.ttf"), dir.path()) {
            Ok(_) => panic!("UNC verbatim path must be refused"),
            Err(e) => e,
        };
        assert!(err.contains("another computer"), "{err}");
        reset_state();
    }

    #[test]
    fn stage_from_cache_rejects_symlinks_and_junctions() {
        let _guard = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        reset_state();
        let dir = tempfile::tempdir().unwrap();
        let real_dir = dir.path().join("real");
        std::fs::create_dir_all(&real_dir).unwrap();
        let real_file = real_dir.join("Inter-400.ttf");
        std::fs::write(&real_file, sfnt_with_family("Inter")).unwrap();

        let alias_dir = dir.path().join("alias");
        #[cfg(unix)]
        let dir_redirect_created = true;
        #[cfg(windows)]
        let mut dir_redirect_created = false;
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&real_dir, &alias_dir).unwrap();
        }
        #[cfg(windows)]
        {
            match std::os::windows::fs::symlink_dir(&real_dir, &alias_dir) {
                Ok(()) => dir_redirect_created = true,
                Err(err) if err.raw_os_error() == Some(1314) => {
                    if std::process::Command::new("cmd")
                        .args([
                            "/C",
                            "mklink",
                            "/J",
                            alias_dir.to_str().unwrap(),
                            real_dir.to_str().unwrap(),
                        ])
                        .status()
                        .is_ok_and(|status| status.success())
                    {
                        dir_redirect_created = true;
                    }
                }
                Err(err) => panic!("unexpected symlink_dir error: {err}"),
            }
        }
        if dir_redirect_created {
            assert!(stage_from_cache(&alias_dir.join("Inter-400.ttf"), dir.path()).is_err());
            let _ = std::fs::remove_dir(&alias_dir);
        }

        let alias_file = real_dir.join("Link-400.ttf");
        #[cfg(unix)]
        let file_symlink_created = true;
        #[cfg(windows)]
        let mut file_symlink_created = false;
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&real_file, &alias_file).unwrap();
        }
        #[cfg(windows)]
        {
            match std::os::windows::fs::symlink_file(&real_file, &alias_file) {
                Ok(()) => file_symlink_created = true,
                Err(err) if err.raw_os_error() == Some(1314) => {}
                Err(err) => panic!("unexpected symlink_file error: {err}"),
            }
        }
        if file_symlink_created {
            assert!(stage_from_cache(&alias_file, dir.path()).is_err());
            let _ = std::fs::remove_file(&alias_file);
        }
        reset_state();
    }
}

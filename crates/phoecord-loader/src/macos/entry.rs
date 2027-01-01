//! The macOS loader's entry (P.89): a `__mod_init_func` constructor and the worker thread.
//!
//! dyld runs an inserted library's initializers before the program's own, with the process
//! single-threaded, as `.init_array` on Linux. The constructor ([`init`]) decides whether this is
//! the client ([`super::start`]) and starts the worker; it does not log. The worker reads where
//! dyld put the image, identifies the build from the file, has the structural locators run (or
//! reads their cached result), logs what they found and reports to the proxy over the socket.
//! Then the on-screen hooks whose arm64 entries are written go in: the settings section so far.
//!
//! Every step runs under `catch_unwind`; a failure is a log line and the client goes on as if the
//! loader were not there.

use super::{locate, mach, start};
use crate::{
    choice::Launched,
    ipc::{self, Msg},
    log::Logger,
    pipe, version,
};
use std::time::{Duration, Instant};

/// The constructor, in the library's `__mod_init_func`.
#[used]
#[unsafe(link_section = "__DATA,__mod_init_func")]
static INIT: extern "C" fn() = init;

/// When the constructor ran, for the worker's first line.
static STARTED: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();

extern "C" fn init() {
    // A panic must never unwind into dyld.
    let _ = std::panic::catch_unwind(constructor);
}

fn constructor() {
    // Safe mode: before anything reads the config.
    crate::safe_mode::enter_from_env();
    let exe = std::env::current_exe().ok();
    let args: Vec<String> = std::env::args().collect();
    let start::Start::Run {
        gate_only,
        launched,
    } = start::decide(exe.as_deref().and_then(|p| p.to_str()), &args, |k| {
        std::env::var(k).ok()
    })
    else {
        return;
    };
    let _ = STARTED.set(Instant::now());
    let _ = std::thread::Builder::new()
        .name("phoecord-loader".into())
        .spawn(move || {
            let _ = std::panic::catch_unwind(|| worker(gate_only, launched));
        });
}

/// The writes that must land before the client's `main` (it copies the static slots then):
/// HideNitroClutter's rows. Placed from the cached structural result of this build by the
/// bundle's version (hashing the code takes too long here); without a cache, or with the plugin
/// off, nothing is written. Runs in the constructor, so the process is single-threaded.
fn early(exe: Option<&std::path::Path>) -> Vec<String> {
    use phoecord_transport::config::{Config, Paths};
    let paths = Paths::resolve();
    let Some(config) = paths
        .config
        .is_file()
        .then(|| Config::load(&paths.config).ok())
        .flatten()
    else {
        return Vec::new();
    };
    let wanted = crate::hooks::hide_nitro_clutter::wanted(&config);
    if wanted.is_empty() {
        return Vec::new();
    }
    let Some(version) = exe.and_then(locate::bundle_version) else {
        return vec!["early writes off: the bundle's version is unknown".to_owned()];
    };
    let Some(cache) = crate::log::data_dir_from_env().map(|d| d.join(locate::CACHE_FILE)) else {
        return vec!["early writes off: no data folder".to_owned()];
    };
    let Some(targets) = crate::structural::Cache::load(&cache)
        .get_by_version(&version, phoecord_sigs::SOURCE)
        .cloned()
    else {
        return vec![format!(
            "early writes off: nothing located for build {version} yet (the first start locates; \
             the next one hides the rows)"
        )];
    };
    let Some(header) = main_header() else {
        return vec!["early writes off: the client's image is not in dyld's list".to_owned()];
    };
    let Ok(len) = image_len(header) else {
        return vec!["early writes off: the client's image is not readable".to_owned()];
    };
    crate::hooks::hide_nitro_clutter::install_rows_macos(
        header,
        header..header + len,
        &targets.tweaks,
        &wanted,
    )
}

/// What the worker tells the proxy.
struct Report {
    version: version::ClientVersion,
    detect_ms: u64,
    ui: bool,
    reason: Option<String>,
}

/// The main image's Mach header in memory: where `__TEXT` was loaded. The image whose header says
/// `MH_EXECUTE`: with `DYLD_INSERT_LIBRARIES` set, image 0 is not always the program.
fn main_header() -> Option<usize> {
    const MH_EXECUTE: usize = 2;
    let mem = crate::macos::memory::ProcessMemory;
    // SAFETY: dyld's own bookkeeping, read while it holds the images.
    let count = unsafe { mach::_dyld_image_count() };
    (0..count).find_map(|i| {
        // SAFETY: `i` is below the count dyld gave.
        let header = unsafe { mach::_dyld_get_image_header(i) } as usize;
        let filetype = mem.word(header + 12)? & 0xFFFF_FFFF;
        (header != 0 && filetype == MH_EXECUTE).then_some(header)
    })
}

/// Whether `[phoenix] access_gate` is on (the default when there is no readable config).
fn access_gate_enabled() -> bool {
    use phoecord_transport::config::{Config, Paths};
    let paths = Paths::resolve();
    if !paths.config.is_file() {
        return true;
    }
    Config::load(&paths.config).map_or(true, |c| c.phoenix.access_gate)
}

/// Carries macOS Phoenix's sign-in path past the access screen (P.89). Unlike Windows, where a
/// gated account's read is hooked from `DllMain` before the client starts, macOS Phoenix shows the
/// same screen (found live by P.93, with and without PhoeCord) yet the worker assumed there was
/// none. Both reads are patched here, once the structural scan has their RVAs:
///
/// - `ClientAccessGate`'s read to [`NO_GATE`] (`mov w0, #2; ret`), so the path always sees "no
///   gate";
/// - `client_access::enforced` to [`RETURN_FALSE`] (`mov w0, #0; ret`), so a gated account past
///   the screen still gets its message alerts, which that function drops while it is true.
///
/// Both are whole-function overwrites, not detours: each reads no argument and its result is all
/// its caller sees, so a self-contained constant is a complete stand-in. The sign-in path re-reads
/// the gate on every render, so a patch landing after the first render still flips the screen.
/// `[phoenix] access_gate = false` leaves both as they are.
fn patch_access(log: &Logger, base: usize, targets: &phoecord_sigs::targets::Targets) {
    use phoecord_sigs::locate::{NO_GATE, RETURN_FALSE};
    if !access_gate_enabled() {
        return log.log("access_gate: left as it is ([phoenix] access_gate = false)");
    }
    // Before the return below: a build with no read to answer still holds alerts back.
    message_alerts(log, base, targets);
    // Stable 2.0.101652 and later have no read to stand in for; the locator gives a `cmp w, #2` of
    // the view instead. Making it always equal brings up "Build expired" on an account that has
    // Phoenix (a user's Mac, 2.0.101989 and 2.0.102170; gone with `access_gate = false`), so
    // neither is touched there.
    let compare = targets.access_gate.as_ref().is_ok_and(|&rva| {
        let mut word = [0u8; 4];
        let read = crate::macos::memory::ProcessMemory.read(base + rva, &mut word);
        let (mask, value) = phoecord_sigs::locate::CMP_NO_GATE_MASK;
        read && u32::from_le_bytes(word) & mask == value
    });
    if compare {
        return log.log("access_gate: left as it is (this build has no read that can be answered)");
    }
    patch_const(
        log,
        "access_gate",
        "no gate",
        base,
        &targets.access_gate,
        &NO_GATE,
    );
    // Stable 2.0.101652 inlines `enforced` into its callers: each copy reads the flag and
    // inverts it, so the flag's read becomes `mov w, #1` and the copy answers false.
    if targets.access_enforced.is_err()
        && let Ok(sites) = &targets.access_enforced_inlined
    {
        for &rva in sites {
            let mut word = [0u8; 4];
            let patch = crate::macos::memory::ProcessMemory
                .read(base + rva, &mut word)
                .then(|| phoecord_sigs::locate::flag_set(u32::from_le_bytes(word)))
                .flatten();
            match patch {
                Some(bytes) => patch_const(
                    log,
                    "access_enforced",
                    "not enforced (an inlined copy's flag always set)",
                    base,
                    &Ok(rva),
                    &bytes,
                ),
                None => log.log(&format!("access_enforced: rva {rva:#x} is no flag read")),
            }
        }
        return;
    }
    patch_const(
        log,
        "access_enforced",
        "not enforced",
        base,
        &targets.access_enforced,
        &RETURN_FALSE,
    );
}

/// Lets message alerts through on an account the client holds them back for (#1096), as Windows
/// and Linux do: the access module's "are alerts held?" (`Targets::alert_hold`) is overwritten with
/// [`RETURN_FALSE`], its answer 0, "not held". It is asked before the user's settings, mutes and Do
/// Not Disturb, which stay as they are. A build where not exactly one function is the hold is left
/// alone, and the log says why. `PHOECORD_SKIP=message_alerts` leaves it too.
fn message_alerts(log: &Logger, base: usize, targets: &phoecord_sigs::targets::Targets) {
    if crate::hooks::skip::skipped("message_alerts") {
        return log.log("message_alerts: left as they are (PHOECORD_SKIP)");
    }
    if let Some(why) = crate::hooks::skip::not_run_on_mac("message_alerts") {
        return log.log(&format!("message_alerts: left as they are ({why})"));
    }
    patch_const(
        log,
        "message_alerts",
        "no alert held",
        base,
        &targets.alert_hold,
        &phoecord_sigs::locate::RETURN_FALSE,
    );
}

/// `[phoenix] no_expiry` (off by default): Discord stops a Phoenix build 14 days after its stamp
/// ("Build expired"). On, the "not expiring" tail the build already has is copied over the entry of
/// its expiry state, which reads nothing relative to where it runs (`locate::build_expiry`).
fn patch_expiry(log: &Logger, base: usize, targets: &phoecord_sigs::targets::Targets) {
    use phoecord_transport::config::{Config, Paths};
    let paths = Paths::resolve();
    let on =
        paths.config.is_file() && Config::load(&paths.config).is_ok_and(|c| c.phoenix.no_expiry);
    if !on {
        return;
    }
    let found = match &targets.build_expiry {
        Ok(found) => *found,
        Err(e) => return log.log(&format!("no_expiry: off (not found: {e})")),
    };
    let mut tail = vec![0u8; found.len];
    if found.len == 0
        || found.len > 64
        || !crate::macos::memory::ProcessMemory.read(base + found.tail, &mut tail)
    {
        return log.log("no_expiry: off (the build's \"not expiring\" tail cannot be read)");
    }
    if let Err(e) = unsafe { crate::macos::detour::patch_code(base + found.state, &tail) } {
        return log.log(&format!(
            "no_expiry: off (cannot patch rva {:#x}: {e:?})",
            found.state
        ));
    }
    let mut back = vec![0u8; found.len];
    let verified =
        crate::macos::memory::ProcessMemory.read(base + found.state, &mut back) && back == tail;
    log.log(&format!(
        "no_expiry: build expiry off (rva {:#x}{})",
        found.state,
        if verified {
            ""
        } else {
            ", but the entry does not read back as the patch"
        }
    ));
}

/// Overwrites the function at `base + rva` with `bytes` (a self-contained `mov w0, #k; ret`) and
/// reads it back so the log shows the patch landed, not only that the write returned `Ok` — a
/// mismatch (the page not writable after all, the icache stale) is the one silent failure.
fn patch_const(
    log: &Logger,
    name: &str,
    answer: &str,
    base: usize,
    rva: &Result<usize, String>,
    bytes: &[u8],
) {
    let rva = match rva {
        Ok(rva) => *rva,
        Err(e) => return log.log(&format!("{name}: off (not found: {e})")),
    };
    let at = base + rva;
    // SAFETY: `at` is the entry of the function the structural locator found in this image; `bytes`
    // is a self-contained `mov w0, #k; ret` that reads no argument and returns the value the
    // function's callers already expect, so overwriting the entry with it is a complete
    // replacement of the function.
    if let Err(e) = unsafe { crate::macos::detour::patch_code(at, bytes) } {
        return log.log(&format!("{name}: off (cannot patch rva {rva:#x}: {e:?})"));
    }
    let mut buf = [0u8; 8];
    let back = &mut buf[..bytes.len().min(8)];
    let verified = crate::macos::memory::ProcessMemory.read(at, back) && back == bytes;
    log.log(&format!(
        "{name}: read patched to \"{answer}\" (rva {rva:#x}{})",
        if verified {
            ""
        } else {
            ", but the entry does not read back as the patch"
        }
    ));
}

/// The 2.4.23 plugins' client patches on macOS arm64 (P.89), the same the Windows and Linux
/// `install_tweaks` apply: for each switch the user turned on in `config.toml` whose locators found
/// their sites on this build, the function's entry is overwritten with a self-contained stand-in
/// (as `patch_access` does the gate), checked against the shipped bytes first and read back after.
///
/// AlwaysAnimate's three getters and hover gate, NoAnimations' two message-fade call sites (a `bl` that becomes
/// `mov w0, #1`), ShowAllRoles' read and `csel`, NoOnboardingDelay's two durations,
/// ShowAllMessageButtons' `bic`, MutedServersActivityBadge's branch, MediaPlaybackSpeed's two
/// controls and PermissionFreeWill's two branches in Discord's permission editor are located on
/// arm64 so far;
/// any other switch's patches are `Err` on this build and it is logged off and skipped, so porting a
/// locator later turns its switch on here with no change. Every site of a switch is checked for
/// its shipped bytes before any is written, so a switch whose sites have moved is left whole.
fn patch_tweaks(log: &Logger, base: usize, targets: &phoecord_sigs::targets::Targets) {
    use crate::hooks::tweaks;
    use phoecord_transport::config::{Config, Paths};
    let paths = Paths::resolve();
    if !paths.config.is_file() {
        return;
    }
    let wanted = match Config::load(&paths.config) {
        Ok(cfg) => tweaks::wanted(&cfg),
        Err(e) => {
            return log.log(&format!(
                "tweaks: off ({} not readable: {e:#})",
                paths.config.display()
            ));
        }
    };
    for switch in wanted {
        let part = match switch {
            tweaks::Switch::ExpandRoles => "expand_roles",
            tweaks::Switch::NoOnboardingDelay => "onboarding_delay",
            tweaks::Switch::MessageButtons => "message_buttons",
            tweaks::Switch::MutedBadge => "muted_badge",
            tweaks::Switch::AnimateHover => "animate_hover",
            tweaks::Switch::VideoSpeed => "video_speed",
            tweaks::Switch::VoiceSpeed => "voice_speed",
            tweaks::Switch::MoreAccounts(_) => "more_accounts",
            tweaks::Switch::PfwLockout | tweaks::Switch::PfwOnboarding => "permission_editor",
            _ => "",
        };
        if let Some(why) = crate::hooks::skip::not_run_on_mac(part) {
            log.log(&format!(
                "{}: {} off ({why})",
                switch.plugin(),
                switch.label()
            ));
            continue;
        }
        let patches = match switch.patches(&targets.tweaks) {
            Ok(patches) => patches,
            Err(e) => {
                log.log(&format!(
                    "{}: {} off ({e})",
                    switch.plugin(),
                    switch.label()
                ));
                continue;
            }
        };
        if let Some(e) = patches
            .iter()
            .find_map(|patch| shipped_at(base, patch).err())
        {
            log.log(&format!(
                "{}: {} off ({e})",
                switch.plugin(),
                switch.label()
            ));
            continue;
        }
        let mut sites = Vec::new();
        let mut failed = None;
        for (n, patch) in patches.iter().enumerate() {
            if let Err(e) = apply_tweak(base, patch) {
                failed = Some(e);
                // A switch is all or none: the patches written before this one go back.
                for done in patches[..n].iter().rev() {
                    let back = phoecord_sigs::targets::Patch {
                        shipped: done.patched,
                        patched: done.shipped,
                        ..*done
                    };
                    let _ = apply_tweak(base, &back);
                }
                break;
            }
            sites.push(format!("{:#x}", patch.site));
        }
        match failed {
            None => log.log(&format!(
                "{}: {} on (rva {})",
                switch.plugin(),
                switch.label(),
                sites.join(", ")
            )),
            Some(e) => log.log(&format!(
                "{}: {} off ({e})",
                switch.plugin(),
                switch.label()
            )),
        }
    }
}

/// Whether `base + site` still holds the shipped bytes the locator saw.
fn shipped_at(base: usize, patch: &phoecord_sigs::targets::Patch) -> Result<(), String> {
    let len = patch.shipped().len();
    let mut live = [0u8; 8];
    if len > live.len()
        || !crate::macos::memory::ProcessMemory.read(base + patch.site, &mut live[..len])
    {
        return Err(format!("rva {:#x} unreadable", patch.site));
    }
    if &live[..len] != patch.shipped() {
        return Err(format!("rva {:#x} is not the shipped bytes", patch.site));
    }
    Ok(())
}

/// Writes one tweak patch at `base + site`, after checking the entry still holds the shipped bytes
/// the locator saw, and reads it back. `patch_code` writes with every other thread held and none
/// inside the bytes, so a patch may lie across a cache line.
fn apply_tweak(base: usize, patch: &phoecord_sigs::targets::Patch) -> Result<(), String> {
    let at = base + patch.site;
    let (want, len) = (patch.patched(), patch.patched().len());
    let mut live = [0u8; 8];
    if !crate::macos::memory::ProcessMemory.read(at, &mut live[..len]) {
        return Err(format!("rva {:#x} unreadable", patch.site));
    }
    if &live[..len] != patch.shipped() {
        return Err(format!("rva {:#x} is not the shipped bytes", patch.site));
    }
    // SAFETY: `at` is the entry of the getter the structural locator found in this image, holding
    // the shipped bytes just checked; `want` is a self-contained `mov w0, #k; ret` of the same
    // length that reads no argument and returns a value the getter's callers already expect, so it
    // is a complete stand-in for the function. At a call site (the message fades) it is a `mov
    // w0, #1` over the `bl`, the answer its caller branches on, with the call's clobbers skipped.
    // At an onboarding wait it is another constant in the same register, in the hover bar's flags
    // a `mvn` of one of the two registers the `bic` read, and at a muted server's badge a `b` to
    // where the `tbz` there went. MediaPlaybackSpeed's are a constant or a mask in the same
    // register, words of two lists of floats, and the voice button's check, whole, as
    // `playback_speed::voice` builds it.
    unsafe { crate::macos::detour::patch_code(at, want) }
        .map_err(|e| format!("rva {:#x}: {e:?}", patch.site))?;
    let mut back = [0u8; 8];
    if !crate::macos::memory::ProcessMemory.read(at, &mut back[..len]) || back[..len] != *want {
        return Err(format!(
            "rva {:#x} did not read back as the patch",
            patch.site
        ));
    }
    Ok(())
}

fn worker(gate_only: bool, launched: Option<Launched>) {
    let log = Logger::from_env();
    log.begin_session();
    crate::ui::safe_mode::start(&log);
    let exe = std::env::current_exe().unwrap_or_default();
    log.log(&format!(
        "phoecord-loader {} started in {} (macOS, DYLD_INSERT_LIBRARIES; constructor {} ms ago)",
        env!("CARGO_PKG_VERSION"),
        exe.display(),
        STARTED.get().map_or(0, |t| t.elapsed().as_millis())
    ));
    // The constructor cannot do this: its lookups wait on a lock dyld holds while it runs
    // initializers. From the worker the rows land as soon as the image is readable; if the
    // client already copied its static slots, they show at the next start of the list.
    for line in early(Some(&exe)) {
        log.log(&line);
    }
    match &launched {
        Some(l) => log.log(&format!("launched with transport {}", l.mode.name())),
        None => log.log("no transport from phoecord launch: DYLD_INSERT_LIBRARIES was set by hand"),
    }
    if gate_only {
        log.log("gate-only asked, ignored: macOS Phoenix has no access screen; a full start");
    }
    crate::chat_bar::apply(&log);
    crate::voice_flow::start(&log, false);
    let Some(header) = main_header() else {
        return log.log("cannot find the client's image in dyld's list");
    };
    log.log(&format!("image: {} loaded at {header:#x}", exe.display()));
    let started = Instant::now();
    let data = crate::log::data_dir_from_env();
    let cache = data.as_deref().map(|d| d.join(locate::CACHE_FILE));
    let (v, targets, cached) = match locate::cached_or_located(cache.as_deref(), &exe) {
        Ok(found) => found,
        Err(e) => {
            log.log(&format!("cannot identify the client build: {e}"));
            return;
        }
    };
    let detect_ms = started.elapsed().as_millis() as u64;
    let build = v.file_version.clone().unwrap_or_else(|| "unknown".into());
    log.log(&format!(
        "client build: version {build} code sha256 {} (structural locators {} in {detect_ms} ms, \
         source {})",
        v.text_hash,
        if cached { "read from the cache" } else { "ran" },
        phoecord_sigs::SOURCE
    ));
    if let Some(line) =
        crate::supported::mismatch_line(Some(&build), &crate::supported::Manifest::builtin())
    {
        log.log(&line);
    }
    crate::lost_hooks::start(Some(&build), &log);
    let s = crate::structural::Structural { targets };
    for line in s.report() {
        log.log(&line);
    }
    let access = s.targets.clone();
    crate::structural::set_current(s, &build);
    patch_access(&log, header, &access);
    patch_expiry(&log, header, &access);
    patch_tweaks(&log, header, &access);
    let image_len = match image_len(header) {
        Ok(len) => len,
        Err(e) => {
            log.log(&format!(
                "cannot read the client's load commands ({e}); no hook goes in"
            ));
            return report_to_proxy(
                &log,
                &Report {
                    version: v,
                    detect_ms,
                    ui: false,
                    reason: Some("macOS: the client's image is not readable".into()),
                },
            );
        }
    };
    crate::hooks::set_image(header..header + image_len);
    // The element ID recorder waits for `phoecord theme elements record on`.
    crate::hooks::element_ids::start(&log, header, image_len, v.file_version.clone());
    crate::hooks::element_rules::start(&log, header, image_len);
    crate::hooks::plugin_parts::start(&log);
    crate::hooks::icon_pack::start(&log, header);
    crate::hooks::emoji_set::start(&log, header);
    // SAFETY: the client's code, mapped read-execute by dyld for the life of the process.
    let text = unsafe {
        std::slice::from_raw_parts(
            (header + v.text_rva as usize) as *const u8,
            v.text_len as usize,
        )
    };
    let scan = crate::found::Scan {
        sigs: &[],
        text,
        text_rva: v.text_rva,
        image_len: u32::try_from(image_len).unwrap_or(u32::MAX),
        structural: crate::structural::current(),
        build: &build,
    };
    let ui = install_ui(&log, &scan, header, header + image_len);
    crate::macos::volume::install(&log, &scan, header);
    crate::macos::microphone::install(&log);
    // In a window of its own: the pictures do not depend on any on-screen hook.
    let ui = install_picture_urls(&log, &scan, header) || ui;
    report_to_proxy(
        &log,
        &Report {
            version: v,
            detect_ms,
            ui,
            reason: (!ui).then(|| "macOS: no on-screen hook went in".into()),
        },
    );
}

/// The span of the image whose Mach header is at `header`, from `__TEXT` to the end of its last
/// segment, read from its load commands in memory.
fn image_len(header: usize) -> Result<usize, String> {
    use crate::macos::memory::ProcessMemory;
    const MH_MAGIC_64: usize = 0xFEED_FACF;
    const LC_SEGMENT_64: usize = 0x19;
    let mem = ProcessMemory;
    let word = |at: usize| {
        mem.word(at)
            .ok_or_else(|| format!("{at:#x} is not readable"))
    };
    let word32 = |at: usize| word(at).map(|w| w & 0xFFFF_FFFF);
    let magic = word32(header)?;
    if magic != MH_MAGIC_64 {
        return Err(format!("magic {magic:#x} at {header:#x}"));
    }
    let commands = word32(header + 16)?;
    let mut at = header + 32;
    let (mut text, mut end) = (None, 0usize);
    for _ in 0..commands {
        let (cmd, size) = (word32(at)?, word32(at + 4)?);
        if cmd == LC_SEGMENT_64 {
            let (addr, len) = (word(at + 24)?, word(at + 32)?);
            let file = word(at + 40)?;
            let name = word(at + 8)?;
            // `__TEXT` holds the header: its file offset is 0 and it has a size.
            if text.is_none() && file == 0 && len != 0 && name != 0 && addr != 0 {
                text = Some(addr);
            }
            if addr != 0 {
                end = end.max(addr + len);
            }
        }
        if size < 8 {
            return Err(format!("a load command of {size} bytes"));
        }
        at += size;
    }
    let text = text.ok_or("no __TEXT segment")?;
    end.checked_sub(text)
        .ok_or_else(|| "segments end before __TEXT".to_owned())
}

/// The on-screen hooks of macOS: prepared first, then installed in one window with the other
/// threads held. So far the overlay's view wrap, the theme, the settings section and the context
/// menus (P.89). Whether any went in.
fn install_ui(log: &Logger, scan: &crate::found::Scan<'_>, base: usize, image_end: usize) -> bool {
    let Ok(mut set) = crate::hook::global().lock() else {
        log.log("UI hooks: off (hook set poisoned)");
        return false;
    };
    let before = set.len();
    let views = crate::worker::prepare_macos_views(log, &mut set, scan, base);
    let theme = prepare_theme(log, &mut set, scan, base);
    let settings = if crate::hooks::skip::skipped("settings") {
        None
    } else {
        crate::worker::prepare_macos_settings(log, &mut set, scan, base, image_end)
    };
    let menus = if crate::hooks::skip::skipped("menus") {
        None
    } else {
        crate::worker::prepare_unix_menus(log, &mut set, scan, base)
    };
    let calls = prepare_no_accidental_calls(log, &mut set, scan, base);
    // Before the plugins that read the open server off the same function.
    let folders = prepare_server_list(log, &mut set, scan, base);
    let voice = prepare_voice_join(log, &mut set, scan, base);
    let [enter, unmask] = prepare_message_keys(log, &mut set, scan, base);
    let pins = prepare_pin_dms(log, &mut set, scan, base);
    let crown = prepare_owner_crown(log, &mut set, scan, base);
    let members = prepare_member_rows(log, &mut set, scan, base, crown.is_some());
    let dms = prepare_dm_badge(log, &mut set, scan, base);
    let rows = views.contains(&crate::hooks::found::View::MessageRow.signature());
    let colours = prepare_name_colours(log, &mut set, scan, base, rows);
    prepare_profile_server(log, &mut set, scan, base);
    let gifs = prepare_gif_picker(log, &mut set, scan, base);
    let quotes = prepare_loading_quotes(log, &mut set, base);
    let split = prepare_split_messages(log, &mut set, base);
    prepare_counter_limit(log, &mut set, base);
    let search = prepare_search_menu(log, &mut set, scan, base);
    let viewer = prepare_avatar_viewer(log, &mut set, base);
    let reply_ping = prepare_reply_ping(log, &mut set, base);
    let emojis = prepare_no_server_emojis(log, &mut set, base);
    let codecs = prepare_stream_codecs(log, &mut set, base);
    let gif_paste = prepare_gif_paste(log, &mut set, base);
    let upload = prepare_upload_button(log, &mut set, base);
    let column = prepare_no_mosaic(log, &mut set, base);
    let headers = prepare_role_headers(log, &mut set, scan, base);
    let voices = prepare_voice_colours(log, &mut set, scan, base);
    let friends = prepare_friends_page(log, &mut set, base);
    let switcher = prepare_quick_switcher(log, &mut set, base);
    let edit_last = prepare_edit_last(log, &mut set, base);
    let own_deleted = prepare_pending_delete(log, &mut set, base);
    let pictures = prepare_attachment_size(log, &mut set, scan, base);
    let whole = prepare_message_whole(log, &mut set, base);
    let reactors = prepare_reaction_buttons(log, &mut set, scan, base);
    let call_card = prepare_call_card(log, &mut set, scan, base);
    let ping_cards = prepare_ping_cards(log, &mut set, scan, base, call_card);
    let badges = prepare_badge_play(log, &mut set, base);
    let trust = prepare_always_trust(log, &mut set, scan, base);
    let jump = prepare_jump_to_blocked(log, &mut set, scan, base);
    let burst = prepare_super_reaction(log, &mut set, base);
    let plain = prepare_plain_folder_icon(log, &mut set, base);
    let format = prepare_format_bar(log, &mut set, scan, base);
    let organized = prepare_settings_menu(log, &mut set, base);
    let mentions = prepare_mention_avatars(log, &mut set, scan, base);
    let widths = prepare_sidebar_widths(log, &mut set, base);
    let roles = prepare_role_menus(log, &mut set, scan, base);
    if views.is_empty()
        && settings.is_none()
        && theme.is_none()
        && menus.is_none()
        && !calls
        && voice.is_none()
        && !enter
        && !unmask
        && pins.is_none()
        && crown.is_none()
        && !members.any()
        && dms.is_none()
        && colours.is_none()
        && !gifs
        && quotes.is_none()
        && split.is_none()
        && search.is_none()
        && viewer.is_none()
        && !reply_ping
        && emojis.is_none()
        && gif_paste.is_none()
        && upload.is_none()
        && codecs.is_none()
        && column.is_none()
        && headers.is_none()
        && voices.is_none()
        && friends.is_none()
        && switcher.is_none()
        && edit_last.is_none()
        && own_deleted.is_none()
        && pictures.is_none()
        && whole.is_none()
        && !reactors
        && !call_card
        && !ping_cards
        && badges.is_none()
        && trust.is_none()
        && jump.is_none()
        && burst.is_none()
        && plain.is_none()
        && format.is_none()
        && organized.is_none()
        && mentions.is_none()
        && widths.is_none()
        && roles.is_none()
        && folders.is_none()
    {
        log.log("UI hooks: none went in; the client runs untouched");
        return false;
    }
    let started = Instant::now();
    match set.install_all() {
        Ok(()) => {
            log.log(&format!(
                "hooks: installed in {} ms with the other threads held",
                started.elapsed().as_millis()
            ));
            if !views.is_empty() {
                log.log(&format!("view wrap: on ({})", views.join(", ")));
            }
            if views.contains(&"hover_bar") {
                crate::hooks::toolbar::activate();
                log.log("translate: button in the message toolbar, not run on a Mac before");
            }
            // A plugin may open a window (QuestMaster's title bar button) only once the root
            // view's render is wrapped, as on Linux.
            if views.contains(&crate::hooks::found::View::App.signature()) {
                crate::ui::modal::set_available(true);
            }
            // As on Windows and Linux: the row hands MessageLogger's red text and earlier versions
            // to the message's body only once a closure that draws it is wrapped.
            if crate::hooks::message_body::VIEWS
                .iter()
                .any(|view| views.contains(&view.signature()))
            {
                crate::hooks::message_body::set_on();
            }
            if calls {
                log.log("no_accidental_calls: the DM header's call buttons are left out");
            }
            if let Some(joins) = voice {
                log.log(&format!(
                    "{}: hooked {joins} join(s)",
                    crate::hooks::voice_join::ID
                ));
            }
            if enter {
                log.log(&format!(
                    "{}: Enter starts a new line and Ctrl+Enter sends in the message box",
                    crate::hooks::ctrl_enter::ID
                ));
            }
            if unmask {
                log.log(&format!(
                    "{}: a link pasted over selected text in the message box goes in plain",
                    crate::hooks::no_masked_url_paste::ID
                ));
            }
            if let Some(sync) = pins {
                crate::hooks::lists::mac::enable(sync);
                crate::worker::watch_pins();
                log.log(&format!(
                    "pin_dms: pinned DMs first in the DM list (forced sync: {sync}), not run on a Mac before"
                ));
            }
            if let Some(rows) = crown {
                log.log(&format!(
                    "{CROWN}: the client's own crown in the member list ({rows} kinds of row), not run on a Mac before"
                ));
            }
            if let Some(authors) = colours {
                crate::hooks::header_nodes::set_on();
                log.log(&format!(
                    "{IRC}: names coloured in the message headers ({authors}), not run on a Mac before"
                ));
            }
            if let Some(m) = mentions {
                crate::hooks::mention_avatars::installed(log, m);
                log.log(&format!(
                    "{}: not run on a Mac before",
                    crate::hooks::mention_avatars::ID
                ));
            }
            if widths.is_some() {
                crate::hooks::sidebar_widths::installed();
            }
            if roles.is_some() {
                crate::hooks::role_menu::set_in_place();
                crate::hooks::role_feed::start_menus();
            }
            if folders.is_some() {
                crate::hooks::folder_column::installed();
                crate::hooks::folder_column::report(log);
                crate::hooks::server_row::installed(log);
                crate::hooks::server_row::report(log);
            }
            if headers.is_some() {
                crate::hooks::role_feed::start();
            }
            if voices.is_some() {
                crate::hooks::role_feed::start_voices();
            }
            if switcher.is_some() {
                crate::hooks::quick_switcher::feed();
            }
            if own_deleted.is_some() {
                // Told to the proxy's MessageLogger with the marks' subscription, which starts below.
                crate::hooks::pending_delete::KEEPS_OWN
                    .store(true, std::sync::atomic::Ordering::Release);
            }
            if reactors {
                crate::hooks::reaction_nodes::now_installed();
            }
            if ping_cards {
                super::voice_flow::note_voices();
                log.log("voice ping: members' cards in the channel list, not run on a Mac before");
            }
            if call_card {
                log.log("call timer: hover card in the channel list, not run on a Mac before");
            }
            if whole.is_some() {
                crate::hooks::message_whole::activate();
            }
            if friends.is_some() {
                crate::hooks::friends_page::feed();
            }
            for on in [
                quotes,
                split,
                search,
                viewer,
                emojis,
                gif_paste,
                upload,
                codecs,
                column,
                headers,
                voices,
                friends,
                switcher,
                edit_last,
                own_deleted,
                pictures,
                whole,
                badges,
                trust,
                jump,
                burst,
                plain,
                format,
                organized,
                widths,
                roles,
                folders,
            ]
            .into_iter()
            .flatten()
            {
                log.log(&format!("{on}, not run on a Mac before"));
            }
            if gifs {
                log.log(&format!(
                    "{}: the GIF picker opens on the favourites, not run on a Mac before",
                    crate::hooks::gif_picker_start::ID
                ));
            }
            if members.voice || dms.is_some() {
                crate::hooks::voice_feed::start();
            }
            if let Some(line) = dms {
                log.log(&line);
            }
            if members.voice {
                log.log(&format!(
                    "{VOICE}: voice badges in the member list, not run on a Mac before"
                ));
            }
            if members.hints {
                crate::hooks::row_mark::ready();
                log.log(&format!(
                    "{HINTS}: hint and click on the voice badges, not run on a Mac before"
                ));
            }
            if members.marks != Default::default() {
                let marks = members.marks;
                log.log(&format!(
                    "{MARKS}: marks in the member list (timeouts: {}, platforms: {}, staff tags: \
                     {}), not run on a Mac before",
                    marks.timeouts, marks.platforms, marks.staff
                ));
            }
            // The plugins run in the proxy: the rows draw its MessageLogger's marks
            // (`logger.sub`), so the proxy stops writing the history into the messages' text,
            // as on Linux.
            if views.contains(&crate::hooks::found::View::MessageRow.signature())
                && crate::hooks::message_row::rows_known()
                && phoecord_transport::config::Config::load(
                    &phoecord_transport::config::Paths::resolve().config,
                )
                .is_ok_and(|cfg| cfg.is_enabled("message_logger"))
            {
                crate::hooks::logger_marks::start();
            }
            if views.contains(&crate::hooks::found::View::MessageRow.signature())
                && crate::hooks::message_row::rows_known()
                && phoecord_transport::config::Config::load(
                    &phoecord_transport::config::Paths::resolve().config,
                )
                .is_ok_and(|cfg| cfg.is_enabled("translate"))
            {
                crate::hooks::translations::start();
            }
            if views.contains(&crate::hooks::found::View::MessageRow.signature()) {
                crate::ui::restart::message_rows_are_in();
                crate::hooks::fake_pictures::start();
            }
            if let Some((line, path, config, theme)) = theme {
                log.log(&line);
                // Nothing is on the screen of it yet: the live reload follows once something is.
                crate::backdrop::start(&config, theme.background.as_ref(), log);
                crate::worker::apply_background(&theme, false, log);
                crate::worker::watch_theme(path, config, theme);
            }
            if let Some(settings) = settings {
                log.log("settings page: hooked (render, title; the sidebar's list call next)");
                crate::worker::start_macos_settings(log, settings);
            }
            if let Some(names) = menus {
                log.log(&format!(
                    "context menu: hooked ({names}); plugin entries show there"
                ));
            }
            true
        }
        Err(e) => {
            let _ = set.roll_back(before);
            log.log(&format!(
                "UI hooks: not installed ({e}); the client runs untouched"
            ));
            false
        }
    }
}

/// NoAccidentalCalls, if the user switched it on, from the structural `calls` target. Whether
/// its detour is prepared.
fn prepare_no_accidental_calls(
    log: &Logger,
    set: &mut crate::hook::HookSet,
    scan: &crate::found::Scan<'_>,
    base: usize,
) -> bool {
    use crate::hooks::calls;
    use phoecord_transport::config::{Config, Paths};
    let id = calls::ID;
    if crate::hooks::skip::skipped("patches") {
        return false;
    }
    let Ok(cfg) = Config::load(&Paths::resolve().config) else {
        return false;
    };
    if !calls::wanted(&cfg) {
        return false;
    }
    let found = scan.structural.map(|s| &s.targets.calls);
    let target = match found {
        Some(Ok(target)) => target,
        Some(Err(e)) => {
            log.log(&format!("{id}: off ({e})"));
            return false;
        }
        None => {
            log.log(&format!("{id}: off (no structural locators on this build)"));
            return false;
        }
    };
    // SAFETY: the target is the unique match of its locator in this image.
    match unsafe { calls::prepare(set, base + target.func, target.video) } {
        Ok(()) => true,
        Err(e) => {
            log.log(&format!("{id}: not installed ({e})"));
            false
        }
    }
}

/// The picture URL hook (USRBG, Decor, EditUsers' pictures, StickerServerIcons, AlwaysAnimate),
/// if a plugin that needs it is on. Out until a live test (`skip::not_run_on_mac`). Whether it
/// went in.
fn install_picture_urls(log: &Logger, scan: &crate::found::Scan<'_>, base: usize) -> bool {
    use crate::hooks::{cdn, skip};
    use phoecord_transport::config::{Config, Paths};
    if skip::skipped("patches")
        || !Config::load(&Paths::resolve().config).is_ok_and(|cfg| cdn::wanted(&cfg))
    {
        return false;
    }
    if let Some(why) = skip::not_run_on_mac("picture_urls") {
        log.log(&format!("{}: off ({why})", cdn::ID));
        return false;
    }
    crate::worker::install_picture_hook(log, scan, base)
}

/// The message box's keys, from the structural `ctrl_enter` target (#1657): CtrlEnterSend and
/// NoMaskedUrlPaste, those the user switched on. Which of the two are prepared, with the four
/// detours they share. Each is out until a live test (`skip::not_run_on_mac`).
fn prepare_message_keys(
    log: &Logger,
    set: &mut crate::hook::HookSet,
    scan: &crate::found::Scan<'_>,
    base: usize,
) -> [bool; 2] {
    use crate::hooks::{ctrl_enter, no_masked_url_paste, skip};
    use phoecord_transport::config::{Config, Paths};
    const OFF: [bool; 2] = [false; 2];
    if skip::skipped("patches") {
        return OFF;
    }
    let Ok(cfg) = Config::load(&Paths::resolve().config) else {
        return OFF;
    };
    let wanted = |id: &str| {
        cfg.is_enabled(id)
            && skip::not_run_on_mac(id)
                .map(|why| log.log(&format!("{id}: off ({why})")))
                .is_none()
    };
    let enter = wanted(ctrl_enter::ID);
    let unmask = wanted(no_masked_url_paste::ID);
    if !enter && !unmask {
        return OFF;
    }
    let ids = [(enter, ctrl_enter::ID), (unmask, no_masked_url_paste::ID)]
        .into_iter()
        .filter_map(|(on, id)| on.then_some(id))
        .collect::<Vec<_>>()
        .join(", ");
    let Some(targets) = scan.structural.map(|s| &s.targets) else {
        log.log(&format!(
            "{ids}: off (no structural locators on this build)"
        ));
        return OFF;
    };
    let found = match &targets.ctrl_enter {
        Ok(found) => found,
        Err(e) => {
            log.log(&format!("{ids}: off ({e})"));
            return OFF;
        }
    };
    if found.bar {
        // As on Windows: that render is the chat bar's to wrap.
        log.log(&format!(
            "{ids}: off (this build draws the message box in the button row's render)"
        ));
        return OFF;
    }
    let unmask = match (unmask, &targets.text_selection, &targets.composer_draft) {
        (false, ..) => None,
        (true, Ok(layout), Ok(draft)) => Some(no_masked_url_paste::Unmask::new(
            *layout,
            draft.text,
            std::sync::Arc::new(|l: &str| Logger::from_env().log(l)),
        )),
        (true, Err(e), _) | (true, _, Err(e)) => {
            log.log(&format!("{}: off ({e})", no_masked_url_paste::ID));
            None
        }
    };
    if !enter && unmask.is_none() {
        return OFF;
    }
    let prepared = [enter, unmask.is_some()];
    // SAFETY: each target is the unique match of its locator in this image, at `base`.
    match unsafe { ctrl_enter::prepare(set, base, found, enter, unmask) } {
        Ok(()) => prepared,
        Err(e) => {
            log.log(&format!("{ids}: not installed ({e})"));
            OFF
        }
    }
}

/// PinDMs' order of the DM list, if the user switched it on (#1657): the detour on the list's ids
/// and, where found, the one that makes the list take a new order at once. `Some(sync)` when
/// prepared. Out until a live test (`skip::not_run_on_mac`).
fn prepare_pin_dms(
    log: &Logger,
    set: &mut crate::hook::HookSet,
    scan: &crate::found::Scan<'_>,
    base: usize,
) -> Option<bool> {
    use crate::hooks::{lists::mac, skip};
    if skip::skipped("patches") || !crate::worker::lists_on().pin_dms {
        return None;
    }
    if let Some(why) = skip::not_run_on_mac("pin_dms") {
        log.log(&format!("pin_dms: off ({why})"));
        return None;
    }
    let before = set.len();
    let order = scan.dm_list_ids().map_err(|e| e.to_string());
    // SAFETY: the target is the unique match of its locator in this image, at `base`.
    let order = order.and_then(|found| {
        unsafe { mac::prepare_order(set, base + found.rva as usize) }.map_err(|e| e.to_string())
    });
    if let Err(e) = order {
        let _ = set.roll_back(before);
        log.log(&format!("pin_dms: DM order off ({e})"));
        return None;
    }
    let before = set.len();
    let sync = scan.dm_list_sync().map_err(|e| e.to_string());
    // SAFETY: as above.
    let sync = sync.and_then(|found| {
        unsafe { mac::prepare_sync(set, base + found.rva as usize) }.map_err(|e| e.to_string())
    });
    if let Err(e) = &sync {
        let _ = set.roll_back(before);
        log.log(&format!("pin_dms: forced DM list sync off ({e})"));
    }
    crate::worker::seed_pins(log);
    Some(sync.is_ok())
}

/// IrcColors' id, also its name in `skip::NOT_RUN_ON_MAC`.
const IRC: &str = "irc_colors";

/// Prepares the hooks that give the author's name in a message's header IrcColors' colour, when
/// the plugin is on at start: the message body's builder says which message is built
/// (`hooks::body_tint`), the name producers take the colour (`hooks::header_nodes`). `rows`: the
/// message rows' render is wrapped, which reads the authors. Where those are read, when prepared.
fn prepare_name_colours(
    log: &Logger,
    set: &mut crate::hook::HookSet,
    scan: &crate::found::Scan<'_>,
    base: usize,
    rows: bool,
) -> Option<String> {
    use crate::hooks::{body_tint, header_nodes, open_server, row_ui, skip};
    use phoecord_plugins::irc_colors::{Options, shared_options};
    use phoecord_transport::config::{Config, Paths};
    if ["patches", "header_nodes", "body_tint"]
        .iter()
        .any(|part| skip::skipped(part))
    {
        return None;
    }
    let config = Config::load(&Paths::resolve().config).ok()?;
    if !config.is_enabled(IRC) {
        return None;
    }
    let off = |why: &str| {
        log.log(&format!("{IRC}: off ({why})"));
        None
    };
    if let Some(why) = skip::not_run_on_mac(IRC) {
        return off(&why);
    }
    if !rows || !crate::hooks::message_row::rows_known() {
        return off("the message rows are not hooked");
    }
    let Some(targets) = scan.structural.map(|s| &s.targets) else {
        return off("no structural locators on this build");
    };
    let layouts = &targets.layouts;
    let (nodes, body) = match (&layouts.header_nodes, &layouts.body_colors) {
        (Ok(nodes), Ok(body)) => (nodes, body),
        (Err(e), _) | (_, Err(e)) => return off(e),
    };
    if nodes.name_color.is_empty() {
        return off("no name producer takes a colour");
    }
    let authors = match crate::worker::header_authors(layouts) {
        Ok(authors) => authors,
        Err(e) => return off(&e),
    };
    // The plugin runs in the proxy: its settings are read here, once.
    let table = config.plugins.get(IRC);
    let options = Options::of(|key| {
        let value = serde_json::to_value(table?.get(key)?).ok()?;
        Some(phoecord_core::Val::from_json(value))
    });
    shared_options().start_with(options);
    let plugins = row_ui::Plugins {
        voice: false,
        latency: false,
        platforms: false,
        role_colors: false,
        irc_colors: true,
        edit_users: false,
        staff_tags: false,
    };
    let decorate: header_nodes::Decorate = Box::new(move |message| {
        // A message of a server's history names no server, as a DM's does, and nobody tells this
        // process whose channel it is: the server list says whether the DMs are open.
        if options.only_in_dms && open_server::at_home() != Some(true) {
            return header_nodes::Decor::default();
        }
        let color = row_ui::RowSource::header_color(&plugins, message);
        header_nodes::Decor {
            tint: color.tint,
            keep_client_color: color.keep_client_color,
            pieces: Vec::new(),
            author: color.author,
        }
    });
    let found = header_nodes::Found {
        producers: nodes.name_color.iter().map(|at| base + at).collect(),
        color_arg: nodes.name_color_arg,
    };
    let layout = body_tint::Layout {
        message_id: body.message_id,
        row_colors: body.row_colors,
    };
    let say: crate::hooks::guard::LogFn =
        std::sync::Arc::new(|line: &str| Logger::from_env().log(line));
    let before = set.len();
    let prepare = || -> Result<(), String> {
        // ForceOwnerCrown may read the server list already.
        if options.only_in_dms && !open_server::reading() {
            let open = targets.open_server.as_ref().map_err(Clone::clone)?;
            open_server::configure(open.field, say.clone());
            // SAFETY: the structural locator's answer for this image, at `base`.
            unsafe { open_server::prepare(set, base + open.item) }?;
        }
        // SAFETY: as above, with the layout decoded from that builder.
        unsafe { body_tint::prepare(set, base + body.build, layout, None) }
            .map_err(|e| e.to_string())?;
        // SAFETY: as above, for the name producers.
        unsafe { header_nodes::prepare(set, &found, decorate, say) }.map_err(|e| e.to_string())?;
        Ok(())
    };
    match prepare() {
        Ok(()) => Some(authors),
        Err(e) => {
            let _ = set.roll_back(before);
            off(&e)
        }
    }
}

/// Prepares UserVoiceShow's badge after the recipient's name in the DM list (#1657,
/// `hooks::dm_name`), if the plugin draws in lists. What to log once the detours are installed; who
/// is in voice then has to be asked for (`hooks::voice_feed`). Out until a live test
/// (`skip::not_run_on_mac`).
fn prepare_dm_badge(
    log: &Logger,
    set: &mut crate::hook::HookSet,
    scan: &crate::found::Scan<'_>,
    base: usize,
) -> Option<String> {
    use crate::hooks::{dm_name, name_marks::NameMark, voice_feed::IN_VOICE};
    if crate::hooks::skip::skipped("patches") {
        return None;
    }
    let (found, builders, icons) = crate::worker::dm_name_parts(scan, base, log)?;
    let Some(entries) = found.entries else {
        log.log("dm name: off (the DM row's functions are not known)");
        return None;
    };
    let at = dm_name::Entries {
        row: base + entries.row,
        child: base + entries.child,
        site: base + found.site,
        some: found.some,
        user: found.user,
        props: entries.props,
    };
    let marks: dm_name::Marks = Box::new(|user| {
        IN_VOICE
            .badge_of(user)
            .map(NameMark::from)
            .into_iter()
            .collect()
    });
    let hook_log = std::sync::Arc::new(|line: &str| Logger::from_env().log(line));
    let before = set.len();
    // A row of UI nodes (Canary 2.0.102295 on): the marks are nodes too, made with the member
    // list's functions.
    let prepared = if found.node.is_some() {
        let fns = match scan.structural.map(|s| &s.targets.layouts.member_nodes) {
            Some(Ok(nodes)) => dm_name::NodeFns {
                node_new: base + nodes.node_new,
                text_color: base + nodes.text_color,
                push_text: base + nodes.push_text,
                style: nodes.style.map(|at| base + at),
                svg: nodes
                    .svg
                    .map(|svg| [base + svg.new, base + svg.push, svg.color, svg.size]),
            },
            Some(Err(e)) => {
                log.log(&format!("dm name: off (no node functions: {e})"));
                return None;
            }
            None => {
                log.log("dm name: off (no node functions)");
                return None;
            }
        };
        // SAFETY: the addresses and offsets are the structural locator's answer for this image,
        // at `base`, and the node functions the client's own (the member list's).
        unsafe { dm_name::prepare_nodes(set, at, fns, marks, hook_log) }
    } else {
        // SAFETY: the addresses and offsets are the structural locator's answer for this image,
        // at `base`, and the builders are the client's own.
        unsafe { dm_name::prepare(set, at, builders, marks, hook_log) }
    };
    let nodes = if found.node.is_some() {
        ", as nodes"
    } else {
        ""
    };
    match prepared {
        Ok(()) => Some(format!(
            "dm name: voice badges in the DM list (icons: {icons}{nodes}), not run on a Mac before"
        )),
        Err(e) => {
            let _ = set.roll_back(before);
            log.log(&format!("dm name: off ({e})"));
            None
        }
    }
}

/// UserVoiceShow's id, also its name in `skip::NOT_RUN_ON_MAC`.
const VOICE: &str = "user_voice_show";
/// The name in `skip::NOT_RUN_ON_MAC` of the marks after a name besides the voice badge:
/// ShowHiddenThings' timeout mark, PlatformIndicators' platforms and StaffTags' tag.
const MARKS: &str = "member_marks";

/// The name in `skip::NOT_RUN_ON_MAC` of the voice badge's hint and click.
const HINTS: &str = "voice_marks";

/// The link the client opens the voice channel `place` by.
fn link_to(place: &crate::ipc::WirePlace) -> phoecord_core::client_link::ClientLink {
    phoecord_core::client_link::ClientLink {
        guild: Some(place.guild),
        channel: place.channel,
        message: None,
    }
}

/// What the member list's rows were prepared to draw.
#[derive(Clone, Copy, Default)]
struct MemberRows {
    /// UserVoiceShow's badge; who is in voice then has to be asked for (`hooks::voice_feed`).
    voice: bool,
    /// The other marks, drawn from the proxy's answers (`hooks::member_facts`).
    marks: crate::hooks::member_nodes::RowFlags,
    /// The badge's hint and click (`hooks::row_mark`).
    hints: bool,
}

impl MemberRows {
    fn any(self) -> bool {
        self.voice || self.marks != Default::default()
    }
}

/// Prepares the hooks that put PhoeCord's marks after a name in the member list
/// (`hooks::member_nodes`), for the plugins drawing there that are on at start: UserVoiceShow's
/// badge and the [`MARKS`], one set of detours for all of them. The timeout mark and the staff tag
/// also need the open server, so the server list is read for them if nothing reads it yet.
/// `crowned`: ForceOwnerCrown's hooks are in, so the owner's row gets no tag.
fn prepare_member_rows(
    log: &Logger,
    set: &mut crate::hook::HookSet,
    scan: &crate::found::Scan<'_>,
    base: usize,
    crowned: bool,
) -> MemberRows {
    use crate::hooks::member_nodes::{self, NodeFns, RowFlags, SvgFns};
    use crate::hooks::{member_facts, open_server, skip, voice_feed::IN_VOICE};
    use phoecord_plugins::staff_tags;
    use phoecord_transport::config::{Config, Paths};
    let none = MemberRows::default();
    if skip::skipped("patches") {
        return none;
    }
    let Ok(config) = Config::load(&Paths::resolve().config) else {
        return none;
    };
    let flag = |plugin, key| {
        config.is_enabled(plugin) && crate::worker::plugin_flag(&config, plugin, key, true)
    };
    let off = |part: &str, why: &str| {
        log.log(&format!("{part}: nothing in the member list ({why})"));
    };
    let held = |part: &str| {
        let why = skip::not_run_on_mac(part);
        why.inspect(|why| off(part, why)).is_some()
    };
    let mut rows = MemberRows {
        voice: flag(VOICE, "showInMemberList"),
        marks: RowFlags {
            timeouts: config.is_enabled("show_hidden_things"),
            platforms: flag("platform_indicators", "list"),
            staff: config.is_enabled(staff_tags::PLUGIN_ID),
        },
        hints: false,
    };
    rows.voice = rows.voice && !held(VOICE);
    if rows.marks != RowFlags::default() && held(MARKS) {
        rows.marks = RowFlags::default();
    }
    if !rows.any() {
        return none;
    }
    let parts = match (rows.voice, rows.marks != RowFlags::default()) {
        (true, true) => format!("{VOICE} and {MARKS}"),
        (true, false) => VOICE.to_owned(),
        _ => MARKS.to_owned(),
    };
    let fail = |why: &str| {
        off(&parts, why);
        none
    };
    let nodes = match scan.structural.map(|s| &s.targets.layouts.member_nodes) {
        Some(Ok(nodes)) => nodes,
        Some(Err(e)) => return fail(e),
        None => return fail("no structural locators on this build"),
    };
    if nodes.stack_args > 0 {
        return fail("the name builder takes stack arguments");
    }
    if nodes.add_funcs.is_empty() {
        return fail("the functions adding a name to its row cannot be hooked");
    }
    let builders: Vec<usize> = std::iter::once(&nodes.builder)
        .chain(&nodes.copies)
        .map(|at| base + at)
        .collect();
    let adds: Vec<usize> = nodes.add_funcs.iter().map(|at| base + at).collect();
    let fns = NodeFns {
        child_node: base + nodes.child_node,
        node_new: base + nodes.node_new,
        text_color: base + nodes.text_color,
        push_text: base + nodes.push_text,
        style: nodes.style.map(|at| base + at),
        svg: nodes.svg.map(|svg| SvgFns {
            new: base + svg.new,
            push: base + svg.push,
            color: svg.color,
            size: svg.size,
        }),
    };
    let before = set.len();
    let wants_hints = rows.voice && !skip::skipped(HINTS);
    let why = skip::not_run_on_mac(HINTS).or_else(|| {
        let none = || "the calls are not found on this build".to_owned();
        (nodes.mark.is_none() || fns.svg.is_none()).then(none)
    });
    if wants_hints && let Some(why) = &why {
        log.log(&format!("{HINTS}: no hint or click on the badge ({why})"));
    }
    rows.hints = wants_hints && why.is_none();
    let asked = if rows.marks == RowFlags::default() && !rows.hints {
        None
    } else {
        match member_facts::start() {
            Ok(asked) => Some(asked),
            Err(e) => return fail(&format!("no thread to ask the proxy: {e}")),
        }
    };
    if rows.hints
        && let (Some(mark), Some(asked)) = (&nodes.mark, asked.clone())
    {
        let clicked = Box::new(move |user| {
            let guild = open_server::current().unwrap_or(0);
            // The last answer: they may have moved since the row was drawn.
            let place = asked.get((guild, user), Instant::now());
            let place = place.and_then(|row| row.place);
            let opened = place
                .ok_or_else(|| "not in a channel you see".to_owned())
                .and_then(|place| crate::client_link::open(VOICE, link_to(&place)));
            Logger::from_env().log(&match opened {
                Ok(()) => "voice badge: clicked".to_owned(),
                Err(e) => format!("voice badge: clicked, not opened ({e})"),
            });
        });
        let mark = mark.clone().map(|at| base + at);
        // SAFETY: the structural locator's answer for this image, as absolute addresses.
        if let Err(e) = unsafe { crate::hooks::row_mark::prepare(set, &mark, clicked) } {
            let _ = set.roll_back(before);
            rows.hints = false;
            log.log(&format!("{HINTS}: no hint or click on the badge ({e})"));
        }
    }
    let MemberRows {
        voice,
        marks,
        hints,
    } = rows;
    let badge = move |user| IN_VOICE.badge_of(user).filter(|_| voice);
    // SAFETY: each address is the structural locators' answer for this image, at `base`.
    let prepared = unsafe {
        member_nodes::prepare_entries(
            set,
            &builders,
            &adds,
            fns,
            Box::new(move |user| {
                // Nothing but the badge until the proxy's first answer.
                let guild = open_server::current().unwrap_or(0);
                let badge = badge(user);
                // For the hint alone, only who has a badge is asked about.
                let row = asked
                    .as_ref()
                    .filter(|_| marks != RowFlags::default() || badge.is_some())
                    .and_then(|asked| asked.get((guild, user), Instant::now()))
                    .unwrap_or_default();
                let place = row.place.as_ref().filter(|_| hints);
                let hint = place.map(|place| member_nodes::Hint {
                    text: place.label.clone(),
                    user,
                });
                let badge = badge.map(|badge| (badge, hint));
                member_nodes::row_pieces(&row, marks, badge, crowned)
            }),
            Box::new(move |user| {
                let voice = if badge(user).is_some() {
                    "in voice"
                } else {
                    "no voice badge"
                };
                match open_server::current() {
                    Some(guild) => format!("{voice}, server {guild}"),
                    None => format!("{voice}, no open server known"),
                }
            }),
            std::sync::Arc::new(|line: &str| Logger::from_env().log(line)),
        )
    };
    if let Err(e) = prepared {
        let _ = set.roll_back(before);
        return fail(&e.to_string());
    }
    // ForceOwnerCrown may read the server list already.
    if (marks.timeouts || marks.staff) && !skip::skipped("open_server") && !open_server::reading() {
        let mut read = || -> Result<(), String> {
            let targets = &scan.structural.ok_or("no structural locators")?.targets;
            let open = targets.open_server.as_ref().map_err(Clone::clone)?;
            open_server::configure(
                open.field,
                std::sync::Arc::new(|line: &str| Logger::from_env().log(line)),
            );
            // SAFETY: the structural locator's answer for this image, at `base`.
            unsafe { open_server::prepare(set, base + open.item) }
        };
        if let Err(e) = read() {
            log.log(&format!(
                "{MARKS}: no timeout mark or staff tag, the open server is not read ({e})"
            ));
        }
    }
    rows
}

/// BetterGifPicker, if the user switched it on (#1657): the detour that opens the GIF picker on the
/// favourites. Whether it is prepared. Out until a live test (`skip::not_run_on_mac`).
fn prepare_gif_picker(
    log: &Logger,
    set: &mut crate::hook::HookSet,
    scan: &crate::found::Scan<'_>,
    base: usize,
) -> bool {
    use crate::hooks::{gif_picker_start, skip};
    use phoecord_transport::config::{Config, Paths};
    /// Its name in `PHOECORD_SKIP` and `skip::NOT_RUN_ON_MAC`.
    const PART: &str = "gif_picker_start";
    let id = gif_picker_start::ID;
    if ["patches", PART].iter().any(|part| skip::skipped(part))
        || !Config::load(&Paths::resolve().config).is_ok_and(|cfg| cfg.is_enabled(id))
    {
        return false;
    }
    let off = |why: &str| {
        log.log(&format!("{id}: off ({why})"));
        false
    };
    if let Some(why) = skip::not_run_on_mac(PART) {
        return off(&why);
    }
    let found = match scan.structural.map(|s| &s.targets.layouts.gif_picker_start) {
        Some(Ok(found)) => found,
        Some(Err(e)) => return off(e),
        None => return off("no structural locators on this build"),
    };
    let before = set.len();
    // SAFETY: the target is its structural locator's answer for this image, at `base`, and the
    // mode byte comes from the picker's own render.
    let prepared =
        unsafe { gif_picker_start::prepare(set, base + found.new, found.mode, found.favorites) };
    match prepared {
        Ok(()) => true,
        Err(e) => {
            let _ = set.roll_back(before);
            off(&e.to_string())
        }
    }
}

/// LoadingQuotes, if the user switched it on (#1657): the detour that gives the connecting screen a
/// quote for its tip. What to log once it is installed. Out until a live test
/// (`skip::not_run_on_mac`).
fn prepare_loading_quotes(
    log: &Logger,
    set: &mut crate::hook::HookSet,
    base: usize,
) -> Option<String> {
    use crate::hooks::{loading_tip, skip};
    use phoecord_transport::config::{Config, Paths};
    let config = Config::load(&Paths::resolve().config).ok()?;
    if skip::skipped("patches") || !config.is_enabled(loading_tip::ID) {
        return None;
    }
    if let Some(why) = skip::not_run_on_mac("loading_tip") {
        log.log(&format!("{}: off ({why})", loading_tip::ID));
        return None;
    }
    // SAFETY: the structural locators ran on the client's image, which is at `base`.
    unsafe { loading_tip::prepare_configured(log, set, base, &config) }
}

/// BetterFolders and HorizontalServerList, if the user switched them on (#1657): the server list's
/// own detours and theirs (`worker::rail_surface`). The open server is read by them from then on, for
/// the plugins that ask for it. What to log once they are installed. Out until a live test, each by
/// itself (`skip::not_run_on_mac`).
fn prepare_server_list(
    log: &Logger,
    set: &mut crate::hook::HookSet,
    scan: &crate::found::Scan<'_>,
    base: usize,
) -> Option<String> {
    use crate::hooks::{folder_column, open_server, server_row, skip};
    use phoecord_transport::config::{Config, Paths};
    let config = Config::load(&Paths::resolve().config).ok()?;
    if skip::skipped("patches") || skip::skipped("server_list") {
        return None;
    }
    let mut wanted = Vec::new();
    for (id, part, says) in [
        (
            folder_column::PLUGIN,
            folder_column::PLUGIN,
            folder_column::PLUGIN,
        ),
        (server_row::PLUGIN, "server_row", "server row"),
    ] {
        if !config.is_enabled(id) {
            continue;
        }
        match skip::not_run_on_mac(part) {
            Some(why) => log.log(&format!("{says}: off ({why})")),
            None => wanted.push(says),
        }
    }
    if wanted.is_empty() {
        return None;
    }
    let before = set.len();
    if !crate::worker::rail_surface(set, scan, base, log) {
        for says in wanted {
            log.log(&format!("{says}: off (the server list is not hooked)"));
        }
        return None;
    }
    if !folder_column::prepared() && !server_row::prepared() {
        // Why is in the log already; the list's detours are there for these two alone.
        let _ = set.roll_back(before);
        return None;
    }
    if let Some(Ok(open)) = scan.structural.map(|s| &s.targets.open_server) {
        open_server::configure(
            open.field,
            std::sync::Arc::new(|line: &str| Logger::from_env().log(line)),
        );
    }
    // Also where it was not found: nothing else may detour the list's entries.
    open_server::watched();
    Some(format!("{}: the server list is hooked", wanted.join(", ")))
}

/// What sizes the server and channel lists, if CollapsibleUI or BetterFolders is on (#1657): the
/// detours that let CollapsibleUI hide the two lists and give BetterFolders' columns their room.
/// What to log once they are installed. Out until a live test (`skip::not_run_on_mac`), of their own
/// or of BetterFolders, which needs them.
fn prepare_sidebar_widths(
    log: &Logger,
    set: &mut crate::hook::HookSet,
    base: usize,
) -> Option<String> {
    use crate::hooks::{sidebar_widths, skip};
    use phoecord_transport::config::{Config, Paths};
    let config = Config::load(&Paths::resolve().config).ok()?;
    let wanted = [
        phoecord_plugins::collapsible_ui::PLUGIN_ID,
        phoecord_plugins::better_folders::PLUGIN_ID,
    ];
    if !wanted.iter().any(|id| config.is_enabled(id)) {
        return None;
    }
    let folders = phoecord_plugins::better_folders::PLUGIN_ID;
    let for_folders = config.is_enabled(folders) && skip::not_run_on_mac(folders).is_none();
    if let Some(why) = skip::not_run_on_mac("sidebar_widths").filter(|_| !for_folders) {
        log.log(&format!("sidebar widths: off ({why})"));
        return None;
    }
    // SAFETY: the structural locators ran on the client's image, which is at `base`.
    unsafe { sidebar_widths::prepare_configured(log, set, base, &config) }
}

/// SplitLargeMessages, if the user switched it on (#1657): the detours that let a text over the
/// limit through the message box's check; the proxy cuts it. What to log once they are installed.
/// Out until a live test (`skip::not_run_on_mac`).
fn prepare_split_messages(
    log: &Logger,
    set: &mut crate::hook::HookSet,
    base: usize,
) -> Option<String> {
    use crate::hooks::{send_limit, skip};
    use phoecord_transport::config::{Config, Paths};
    let config = Config::load(&Paths::resolve().config).ok()?;
    if skip::skipped("patches") || !config.is_enabled(send_limit::ID) {
        return None;
    }
    if let Some(why) = skip::not_run_on_mac("send_limit") {
        log.log(&format!("{}: off ({why})", send_limit::ID));
        return None;
    }
    // SAFETY: the structural locators ran on the client's image, which is at `base`.
    unsafe { send_limit::prepare_configured(log, set, base, &config) }
}

/// BetterSearch's filters in the search box's menu, if the user switched the plugin on (#1657).
/// What to log once the detours are installed; the filters can be typed without them. Out until a
/// live test (`skip::not_run_on_mac`).
fn prepare_search_menu(
    log: &Logger,
    set: &mut crate::hook::HookSet,
    scan: &crate::found::Scan<'_>,
    base: usize,
) -> Option<String> {
    use crate::hooks::{search_menu, skip};
    use phoecord_transport::config::{Config, Paths};
    let id = search_menu::ID;
    let config = Config::load(&Paths::resolve().config).ok()?;
    if skip::skipped("patches") || skip::skipped("search_menu") || !config.is_enabled(id) {
        return None;
    }
    let off = |why: &str| {
        log.log(&format!("{id}: its filters are not in the menu ({why})"));
        None
    };
    if let Some(why) = skip::not_run_on_mac("search_menu") {
        return off(&why);
    }
    let found = match crate::structural::layouts().map(|l| &l.search_menu) {
        Some(Ok(found)) => *found,
        Some(Err(e)) => return off(e),
        None => return off("no structural locators on this build"),
    };
    let allocator = match scan.allocator() {
        Ok(a) => (base + a.rva as usize, base + a.target.dealloc_rva as usize),
        Err(e) => return off(&e.to_string()),
    };
    let parts = search_menu::Parts {
        rows: base + found.rows,
        draw: base + found.draw,
        choose: base + found.choose,
        free: base + found.free,
        allocator,
    };
    let say = std::sync::Arc::new(|line: &str| Logger::from_env().log(line));
    let before = set.len();
    // SAFETY: every function is the unique match of its locator in the image at `base`, and the
    // allocator is that image's own.
    match unsafe { search_menu::prepare(set, parts, say) } {
        Ok(()) => Some(format!(
            "{id}: its filters are in the search menu ({found:x?})"
        )),
        Err(e) => {
            let _ = set.roll_back(before);
            off(&e.to_string())
        }
    }
}

/// NoReplyMention's detour on what starts a reply (`hooks::reply_ping`), if the plugin is on.
/// Whether it is prepared. Out until a live test (`skip::not_run_on_mac`).
fn prepare_reply_ping(log: &Logger, set: &mut crate::hook::HookSet, base: usize) -> bool {
    use crate::hooks::{reply_ping, skip};
    let part = reply_ping::PART;
    if skip::skipped("patches") {
        return false;
    }
    let Some(rva) = reply_ping::wanted_at(|line| log.log(line)) else {
        return false;
    };
    let off = |why: &str| {
        log.log(&format!("{part}: off ({why})"));
        false
    };
    if let Some(why) = skip::not_run_on_mac(part) {
        return off(&why);
    }
    // SAFETY: the target is the client's function the locator found in this image.
    match unsafe { reply_ping::prepare(set, base + rva) } {
        Ok(()) => {
            log.log(&format!("{part}: prepared, not run on a Mac before"));
            true
        }
        Err(e) => off(&e.to_string()),
    }
}

/// The entries of BetterRoleContext, BetterRoleDot and PermissionsViewer in the client's own role
/// menus, if one of them is on (#1657). What to log once the detours are installed; the proxy is
/// asked for the roles then. Out until a live test (`skip::not_run_on_mac`).
fn prepare_role_menus(
    log: &Logger,
    set: &mut crate::hook::HookSet,
    scan: &crate::found::Scan<'_>,
    base: usize,
) -> Option<String> {
    use crate::hooks::{role_menu, skip};
    use phoecord_transport::config::{Config, Paths};
    let id = role_menu::ID;
    let config = Config::load(&Paths::resolve().config).ok()?;
    if skip::skipped("patches") || skip::skipped("role_menu") || !role_menu::wanted(&config) {
        return None;
    }
    let off = |why: &str| {
        log.log(&format!("{id}: the role menus stay the client's ({why})"));
        None
    };
    if let Some(why) = skip::not_run_on_mac(role_menu::PART) {
        return off(&why);
    }
    let Some(layouts) = crate::structural::layouts() else {
        return off("no structural locators on this build");
    };
    let (found, size, icon) = match (
        &layouts.role_menus,
        &layouts.menu_item_size,
        &layouts.menu_icon,
    ) {
        (Ok(found), Ok(size), Ok(icon)) => (*found, *size, icon.clone()),
        (Err(e), ..) | (_, Err(e), _) | (.., Err(e)) => return off(e),
    };
    let allocator = match scan.allocator() {
        Ok(a) => (base + a.rva as usize, base + a.target.dealloc_rva as usize),
        Err(e) => return off(&e.to_string()),
    };
    let parts = role_menu::Parts {
        copy_id: base + found.copy_id,
        open: base + found.open,
        mention: base + found.mention,
        settings: base + found.settings,
        workspace: found.workspace.map(|w| role_menu::Workspace {
            update: base + w.update,
            type_id: base + w.type_id,
        }),
        allocator,
        size,
        icons: crate::ui::context_menu::IconFields::of(&icon),
        icon: Box::new(move |name| icon.id(name).unwrap_or(icon.none)),
    };
    let say = std::sync::Arc::new(|line: &str| Logger::from_env().log(line));
    let before = set.len();
    // SAFETY: every function is the unique match of its locator in the image at `base`, the
    // record's size and icon field were read from its own menus, and the allocator is that image's.
    match unsafe { role_menu::prepare(set, parts, say) } {
        Ok(()) => Some(format!("{id}: on in the role menus ({found:x?})")),
        Err(e) => {
            let _ = set.roll_back(before);
            off(&e.to_string())
        }
    }
}

/// ViewIcons' copy and save of an avatar in the client's own viewer, if the user switched the
/// plugin on (#1657). What to log once the detour is installed. Out until a live test
/// (`skip::not_run_on_mac`).
fn prepare_avatar_viewer(
    log: &Logger,
    set: &mut crate::hook::HookSet,
    base: usize,
) -> Option<String> {
    use crate::hooks::{avatar_viewer, skip};
    use phoecord_transport::config::{Config, Paths};
    const NAME: &str = "view_icons viewer";
    let config = Config::load(&Paths::resolve().config).ok()?;
    if skip::skipped("patches") || !avatar_viewer::wanted(&config) {
        return None;
    }
    let off = |why: &str| {
        log.log(&format!("{NAME}: off ({why})"));
        None
    };
    if let Some(why) = skip::not_run_on_mac("avatar_viewer") {
        return off(&why);
    }
    let v = match crate::structural::current().map(|s| &s.targets.avatar_viewer) {
        Some(Ok(v)) => *v,
        Some(Err(e)) => return off(e),
        None => return off("no structural locators on this build"),
    };
    let layout = avatar_viewer::Layout {
        items: v.items,
        hide_options: v.hide_options,
        copy: v.copy,
        save: v.save,
        size: v.size,
    };
    let before = set.len();
    // SAFETY: the builder is the unique match of the structural locator in the image at `base`,
    // and the layout is what it read for the `ViewerStart` it builds.
    match unsafe { avatar_viewer::prepare(set, base + v.build, layout, true, None) } {
        Ok(()) => Some(format!(
            "{NAME}: patched (items +{:#x}, hide options +{:#x}, copy +{:#x}, save +{:#x})",
            v.items, v.hide_options, v.copy, v.save
        )),
        Err(e) => {
            let _ = set.roll_back(before);
            off(&e.to_string())
        }
    }
}

/// NoServerEmojis, if the user switched it on (#1657): server emoji are left out of the `:`
/// autocomplete. What to log once the detours are installed. Out until a live test
/// (`skip::not_run_on_mac`).
fn prepare_no_server_emojis(
    log: &Logger,
    set: &mut crate::hook::HookSet,
    base: usize,
) -> Option<String> {
    use crate::hooks::no_server_emojis::{self as hook, Keep, Shown};
    use crate::hooks::{emoji_feed, open_server, skip};
    use phoecord_transport::config::{Config, Paths};
    let id = hook::ID;
    let config = Config::load(&Paths::resolve().config).ok()?;
    if skip::skipped("patches") {
        return None;
    }
    let shown = hook::wanted(&config)?;
    let off = |why: &str| {
        log.log(&format!("{id}: off ({why})"));
        None
    };
    if shown == Shown::All {
        return off("shownEmojis = all keeps every emoji");
    }
    if let Some(why) = skip::not_run_on_mac(id) {
        return off(&why);
    }
    let Some(targets) = crate::structural::current().map(|s| &s.targets) else {
        return off("no structural locators on this build");
    };
    let found = match &targets.autocomplete {
        Ok(found) => found,
        Err(e) => return off(e),
    };
    let before = set.len();
    let mut prepare = || -> Result<(), String> {
        let hide: Keep = if shown == Shown::CurrentServer {
            // ForceOwnerCrown or IrcColors may read the server list already.
            if !open_server::reading() {
                if skip::skipped("open_server") {
                    return Err("the open server is not read, open_server is skipped".into());
                }
                let open = targets.open_server.as_ref().map_err(Clone::clone)?;
                open_server::configure(
                    open.field,
                    std::sync::Arc::new(|line: &str| Logger::from_env().log(line)),
                );
                // SAFETY: the structural locator's answer for this image, at `base`.
                unsafe { open_server::prepare(set, base + open.item) }?;
            }
            emoji_feed::keep(
                || open_server::at_home().map(|_| open_server::current()),
                |ask| crate::pipe::request(&crate::pipe::current_pipe_name().ok()?, ask).ok(),
            )
            .map_err(|e| format!("no thread to ask the proxy: {e}"))?
        } else {
            Box::new(|_| false)
        };
        let wanted = hook::Wanted {
            hide: Some(hide),
            favorites: false,
        };
        // SAFETY: the target is the unique match of its locator in the image at `base`, the `:`
        // collect step under the autocomplete builder, and the offsets come from its own loop and
        // the emoji id helper its converter calls.
        unsafe { hook::prepare(set, base + found.collect, found.into(), wanted) }
            .map_err(|e| e.to_string())
    };
    match prepare() {
        Ok(()) => {
            let kept = match shown {
                Shown::CurrentServer => " but the current server's",
                _ => "",
            };
            Some(format!(
                "{id}: server emoji{kept} are left out of the emoji autocomplete"
            ))
        }
        Err(e) => {
            let _ = set.roll_back(before);
            off(&e)
        }
    }
}

/// StreamCodecSelector, if the user switched it on and its choices change something (#1657): the
/// codec list a voice connection advertises. What to log once the detour is installed. Out until a
/// live test (`skip::not_run_on_mac`).
fn prepare_stream_codecs(
    log: &Logger,
    set: &mut crate::hook::HookSet,
    base: usize,
) -> Option<String> {
    use crate::hooks::{codecs, skip};
    use phoecord_sigs::locate::codecs::CodecList;
    use phoecord_transport::config::{Config, Paths};
    const PART: &str = "stream_codecs";
    let config = Config::load(&Paths::resolve().config).ok()?;
    let table = config.plugins.get(codecs::ID);
    let preferences =
        codecs::Preferences::from_table(table.filter(|_| config.is_enabled(codecs::ID)))?;
    if skip::skipped("patches") || skip::skipped(PART) {
        return None;
    }
    let off = |why: &str| {
        log.log(&format!("stream codecs: off ({why})"));
        None
    };
    if let Some(why) = skip::not_run_on_mac(PART) {
        return off(&why);
    }
    let found = match crate::structural::layouts().map(|l| &l.codec_list) {
        Some(Ok(found)) => *found,
        Some(Err(e)) => return off(e),
        None => return off("no structural layouts"),
    };
    let at = CodecList {
        serialize: base + found.serialize,
        ..found
    };
    let before = set.len();
    // SAFETY: the serializer is the unique match of its structural locator in the image at `base`,
    // with the codec layout read from the client's own serializer.
    match unsafe { codecs::prepare(set, at, preferences) } {
        Ok(()) => Some(format!(
            "stream codecs: the codec list hooked (rva {:#x}, codec size {:#x})",
            found.serialize, found.size
        )),
        Err(e) => {
            let _ = set.roll_back(before);
            off(&e.to_string())
        }
    }
}

/// GifPaste, if the user switched it on (#1657): a chosen GIF's link goes into the message box. What
/// to log once the detour is installed. Out until a live test (`skip::not_run_on_mac`).
fn prepare_gif_paste(log: &Logger, set: &mut crate::hook::HookSet, base: usize) -> Option<String> {
    use crate::hooks::{gif_paste, skip};
    use phoecord_transport::config::{Config, Paths};
    let id = gif_paste::ID;
    let config = Config::load(&Paths::resolve().config).ok()?;
    if skip::skipped("patches") || !config.is_enabled(id) {
        return None;
    }
    let off = |why: &str| {
        log.log(&format!("{id}: off ({why})"));
        None
    };
    if let Some(why) = skip::not_run_on_mac(id) {
        return off(&why);
    }
    let send = match crate::structural::current().map(|s| &s.targets.gif_send) {
        Some(Ok(send)) => *send,
        Some(Err(e)) => return off(e),
        None => return off("no structural locators on this build"),
    };
    let before = set.len();
    // SAFETY: the target is the unique match of its locator in the image at `base`: the picker's
    // send, which takes its seven arguments in registers and returns nothing.
    match unsafe { gif_paste::prepare(set, base + send) } {
        Ok(()) => Some(format!(
            "{id}: a chosen GIF's link goes into the message box (GIF send rva {send:#x})"
        )),
        Err(e) => {
            let _ = set.roll_back(before);
            off(&e.to_string())
        }
    }
}

/// BetterUploadButton, if the user switched it on (#1657): a click on "+" opens the file dialog,
/// Shift+click the menu. What to log once the detour is installed. Out until a live test
/// (`skip::not_run_on_mac`).
fn prepare_upload_button(
    log: &Logger,
    set: &mut crate::hook::HookSet,
    base: usize,
) -> Option<String> {
    use crate::hooks::{skip, upload_button};
    use phoecord_transport::config::{Config, Paths};
    let id = upload_button::ID;
    let config = Config::load(&Paths::resolve().config).ok()?;
    if skip::skipped("patches") || skip::skipped("upload_button") || !config.is_enabled(id) {
        return None;
    }
    let off = |why: &str| {
        log.log(&format!("{id}: off ({why})"));
        None
    };
    if let Some(why) = skip::not_run_on_mac(id) {
        return off(&why);
    }
    let click = match crate::structural::layouts().map(|l| &l.attach_button) {
        Some(Ok(found)) => found.click,
        Some(Err(e)) => return off(e),
        None => return off("no structural locators on this build"),
    };
    let before = set.len();
    // SAFETY: the target is the unique match of its locator in the image at `base`: the button's
    // listener, which takes its four arguments in registers and returns nothing. The file dialog's
    // opener is not located, so none is given.
    match unsafe { upload_button::prepare(set, base + click, 0) } {
        Ok(()) => Some(format!(
            "{id}: a click on \"+\" picks \"Upload a File\" in its menu (click rva {click:#x})"
        )),
        Err(e) => {
            let _ = set.roll_back(before);
            off(&e.to_string())
        }
    }
}

/// NoMosaic, if the user switched it on (#1657): a message's pictures one under another. What to
/// log once the detour is installed. Out until a live test (`skip::not_run_on_mac`).
fn prepare_no_mosaic(log: &Logger, set: &mut crate::hook::HookSet, base: usize) -> Option<String> {
    use crate::hooks::{no_mosaic, skip};
    use phoecord_transport::config::{Config, Paths};
    let id = no_mosaic::ID;
    let config = Config::load(&Paths::resolve().config).ok()?;
    if skip::skipped("patches") || !no_mosaic::wanted(&config) {
        return None;
    }
    let off = |why: &str| {
        log.log(&format!("{id}: off ({why})"));
        None
    };
    if let Some(why) = skip::not_run_on_mac("no_mosaic") {
        return off(&why);
    }
    let m = match crate::structural::current().map(|s| &s.targets.mosaic) {
        Some(Ok(m)) => *m,
        Some(Err(e)) => return off(e),
        None => return off("no structural locators on this build"),
    };
    let layout = no_mosaic::Layout {
        items_ptr: m.items_ptr,
        items_len: m.items_len,
        stride: m.stride,
        files_len: m.files_len,
    };
    let before = set.len();
    // SAFETY: the mosaic function and its child function are the unique matches of the structural
    // locator in the image at `base`, and the layout is what it read for them.
    match unsafe { no_mosaic::prepare(set, base + m.func, base + m.child, layout) } {
        Ok(()) => Some(format!(
            "{id}: patched (items +{:#x}/+{:#x}, stride {:#x}, files {:x?})",
            m.items_ptr, m.items_len, m.stride, m.files_len
        )),
        Err(e) => {
            let _ = set.roll_back(before);
            off(&e.to_string())
        }
    }
}

/// MessageLogger's part of the Up arrow (#1657), if the plugin is on: messages it keeps after their
/// deletion are skipped. What to log once the detour is installed. Out until a live test
/// (`skip::not_run_on_mac`).
fn prepare_edit_last(log: &Logger, set: &mut crate::hook::HookSet, base: usize) -> Option<String> {
    use crate::hooks::{deleted_messages, skip};
    use phoecord_transport::config::{Config, Paths};
    let id = "message_logger";
    let config = Config::load(&Paths::resolve().config).ok()?;
    if skip::skipped("patches") || skip::skipped("edit_last") || !config.is_enabled(id) {
        return None;
    }
    let off = |why: &str| {
        log.log(&format!("{id}: edit-last patch off ({why})"));
        None
    };
    if let Some(why) = skip::not_run_on_mac("edit_last") {
        return off(&why);
    }
    let at = match crate::structural::current().map(|s| &s.targets.edit_last) {
        Some(Ok(at)) => *at,
        Some(Err(e)) => return off(e),
        None => return off("no structural locators on this build"),
    };
    // SAFETY: the unique match of its locator in the client's image, which is at `base`.
    match unsafe { deleted_messages::prepare_edit_last(set, base, at) } {
        Ok(()) => Some(format!("{id}: edit-last patched (rva {:#x})", at.check)),
        Err(e) => off(&e.to_string()),
    }
}

/// GlobalBadges' animated pictures, if the plugin and its `otherMods` are on. What to log once the
/// detour is installed. Out until a live test (`skip::not_run_on_mac`).
fn prepare_badge_play(log: &Logger, set: &mut crate::hook::HookSet, base: usize) -> Option<String> {
    use crate::hooks::{badge_play, skip};
    use phoecord_plugins::global_badges::PLUGIN_ID as ID;
    use phoecord_transport::config::{Config, Paths};
    let config = Config::load(&Paths::resolve().config).ok()?;
    if skip::skipped("patches") || skip::skipped("badge_play") || !badge_play::wanted(&config) {
        return None;
    }
    let off = |why: &str| {
        log.log(&format!("{ID}: animated badges stand still ({why})"));
        None
    };
    if let Some(why) = skip::not_run_on_mac("badge_play") {
        return off(&why);
    }
    let at = match crate::structural::layouts().map(|l| &l.media_picture) {
        Some(Ok(at)) => *at,
        Some(Err(e)) => return off(e),
        None => return off("no structural locators on this build"),
    };
    let hook_log: crate::hooks::guard::LogFn =
        std::sync::Arc::new(|l: &str| Logger::from_env().log(l));
    // SAFETY: the unique match of its locator in the client's image, which is at `base`.
    match unsafe { badge_play::prepare(set, base, at, hook_log) } {
        Ok(()) => Some(format!("{ID}: animated badges play")),
        Err(e) => off(&e.to_string()),
    }
}

/// SuperReactionTweaks, if the user switched it on (#1657): the reaction picker opens with Super
/// Reaction on, with Nitro. What to log once the detours are installed. Out until a live test
/// (`skip::not_run_on_mac`).
fn prepare_super_reaction(
    log: &Logger,
    set: &mut crate::hook::HookSet,
    base: usize,
) -> Option<String> {
    use crate::hooks::{skip, super_reaction};
    use phoecord_sigs::locate::reactions::BurstPicker;
    use phoecord_transport::config::{Config, Paths};
    let id = super_reaction::ID;
    let config = Config::load(&Paths::resolve().config).ok()?;
    if skip::skipped("patches") || !config.is_enabled(id) {
        return None;
    }
    let off = |why: &str| {
        log.log(&format!("{id}: off ({why})"));
        None
    };
    if let Some(why) = skip::not_run_on_mac("super_reaction") {
        return off(&why);
    }
    let toggle = match crate::structural::current().map(|s| &s.targets.burst_toggle) {
        Some(Ok(toggle)) => *toggle,
        Some(Err(e)) => return off(e),
        None => return off("no structural locators on this build"),
    };
    let new_at = match toggle.picker {
        BurstPicker::New(new) => Some(base + new),
        BurstPicker::Id(_) => None,
    };
    let before = set.len();
    // SAFETY: both functions are the unique matches of the structural locator in the image at
    // `base`, and the offsets come from the same functions.
    match unsafe { super_reaction::prepare(set, base + toggle.model, new_at, toggle.into()) } {
        Ok(()) => Some(format!(
            "{id}: the reaction picker opens with Super Reaction on"
        )),
        Err(e) => {
            let _ = set.roll_back(before);
            off(&e.to_string())
        }
    }
}

/// PlainFolderIcon, if the user switched it on (#1657): a closed server folder drawn as an open one.
/// What to log once the detour is installed. Out until a live test (`skip::not_run_on_mac`).
fn prepare_plain_folder_icon(
    log: &Logger,
    set: &mut crate::hook::HookSet,
    base: usize,
) -> Option<String> {
    use crate::hooks::{
        plain_folder_icon::{self, mac},
        skip,
    };
    use phoecord_transport::config::{Config, Paths};
    let id = plain_folder_icon::ID;
    let config = Config::load(&Paths::resolve().config).ok()?;
    if skip::skipped("patches") || !plain_folder_icon::wanted(&config) {
        return None;
    }
    let off = |why: &str| {
        log.log(&format!("{id}: off ({why})"));
        None
    };
    if let Some(why) = skip::not_run_on_mac(id) {
        return off(&why);
    }
    let grid = match crate::structural::current().map(|s| &s.targets.folder_grid) {
        Some(Ok(grid)) => *grid,
        Some(Err(e)) => return off(e),
        None => return off("no structural locators on this build"),
    };
    let Some(closed) = grid.closed else {
        return off("the closed folder's call was not found");
    };
    let closed = mac::Closed {
        build: base + closed.glyph,
        ret: base + closed.ret,
        props: closed.props,
    };
    let before = set.len();
    // SAFETY: the grid is the unique match of the structural locator in the image at `base`, which
    // read the closed call from the function that calls it; it finds one only where the grid takes
    // the badge's name.
    match unsafe { mac::prepare(set, base + grid.grid, closed) } {
        Ok(()) => Some(format!("{id}: a closed folder is drawn as an open one")),
        Err(e) => {
            let _ = set.roll_back(before);
            off(&e.to_string())
        }
    }
}

/// BetterFriendList's detours on the Friends page (#1657), if the plugin is on. What to log once the
/// detours are installed. Out until a live test (`skip::not_run_on_mac`).
fn prepare_friends_page(
    log: &Logger,
    set: &mut crate::hook::HookSet,
    base: usize,
) -> Option<String> {
    use crate::hooks::{friends_page, skip};
    use phoecord_transport::config::{Config, Paths};
    let config = Config::load(&Paths::resolve().config).ok()?;
    if skip::skipped("patches") || !config.is_enabled(friends_page::ID) {
        return None;
    }
    if let Some(why) = skip::not_run_on_mac("friends_page") {
        log.log(&format!("{}: off ({why})", friends_page::ID));
        return None;
    }
    // SAFETY: the structural locators ran on the client's image, which is at `base`.
    unsafe { friends_page::prepare_configured(log, set, base, &config) }
}

/// WhoReacted's faces inside the reaction button (#1657), in place of the line under the message,
/// if the plugin is on. Out until a live test (`skip::not_run_on_mac`): the line stays then.
fn prepare_reaction_buttons(
    log: &Logger,
    set: &mut crate::hook::HookSet,
    scan: &crate::found::Scan<'_>,
    base: usize,
) -> bool {
    use crate::hooks::{reaction_nodes, skip};
    use phoecord_transport::config::{Config, Paths};
    const ID: &str = phoecord_plugins::who_reacted::PLUGIN_ID;
    let on = Config::load(&Paths::resolve().config).is_ok_and(|c| c.is_enabled(ID));
    if skip::skipped("patches") || !on {
        return false;
    }
    if let Some(why) = skip::not_run_on_mac("reaction_nodes") {
        log.log(&format!("{ID}: native buttons unchanged ({why})"));
        return false;
    }
    // SAFETY: `scan` and `base` are the running client's, and the set is not installed yet.
    unsafe { reaction_nodes::prepare(log, set, scan, base) }
}

/// The client's functions a hover card is built with.
fn card_builders(
    scan: &crate::found::Scan<'_>,
    base: usize,
) -> Result<crate::hooks::element::Builders, String> {
    use crate::hooks::element::{Builders, Styling};
    let found = scan.element_builders().map_err(|e| e.to_string())?;
    let text = scan.element_text().map_err(|e| e.to_string())?;
    let styling = scan.element_styling().map_err(|e| e.to_string())?;
    scan.element_layout().map_err(|e| e.to_string())?;
    // SAFETY: each address is the unique match of that function's locator in this image, and the
    // style's layout was located in it.
    Ok(unsafe {
        Builders::at(
            base + found.rva as usize,
            base + found.target.push_child_rva as usize,
            base + found.target.into_any_rva as usize,
        )
        .with_text(base + text.rva as usize)
        .with_styling(Styling::at(
            base + styling.rva as usize,
            base + styling.target.interactivity_rva as usize,
            base + styling.target.default_style_rva as usize,
            base + styling.target.alloc_rva as usize,
        ))
        .with_layout()
    })
}

/// VoicePing's `others` (#1657), if it is on: who sends which stream, read at the voice gateway's
/// decoder, and a card over each call member's voice row in the channel list. Whether both are in
/// `set`. The packets come from [`super::voice_flow`], so `voice_ping` must run too. Out until a
/// live test (`skip::not_run_on_mac`).
fn prepare_ping_cards(
    log: &Logger,
    set: &mut crate::hook::HookSet,
    scan: &crate::found::Scan<'_>,
    base: usize,
    beside_timer: bool,
) -> bool {
    use crate::hooks::{element, skip, voice_gateway, voice_ping, voice_row_over};
    use phoecord_transport::config::{Config, Paths};
    let config = Config::load(&Paths::resolve().config).unwrap_or_default();
    if !crate::voice_ping::wanted(&config).is_some_and(|o| o.others)
        || ["patches", "voice_ping_others"]
            .iter()
            .any(|part| skip::skipped(part))
    {
        return false;
    }
    let before = set.len();
    let mut read = || -> Result<(), String> {
        let why = skip::not_run_on_mac("voice_ping_others");
        if let Some(why) = why.or_else(|| skip::not_run_on_mac("voice_ping")) {
            return Err(why);
        }
        let targets = scan.structural.map(|s| &s.targets);
        let targets = targets.ok_or("no structural locators on this build")?;
        let decoder = *targets.tweaks.voice_gateway.as_ref()?;
        let over = targets.layouts.voice_row_over.as_ref()?;
        let builders = card_builders(scan, base)?;
        let tr = phoecord_i18n::Localizer::new(&crate::ui::settings::language(&config));
        let word = |key: &str| element::intern(&tr.t(key)).unwrap_or("");
        let words = crate::voice_quality::Words {
            lost: word("voice-ping-lost"),
            jitter: word("voice-ping-jitter"),
        };
        let out: crate::hooks::guard::LogFn =
            std::sync::Arc::new(|line: &str| Logger::from_env().log(line));
        // Switched off while running, the proxy's plugin list is not known here: until a restart.
        let enabled: voice_ping::Enabled = Box::new(|| true);
        // SAFETY: the builders are the client's own.
        let card =
            unsafe { voice_ping::MemberCard::new(builders, words, enabled, beside_timer, out) };
        let layer = Box::new(voice_ping::MemberLayer(card));
        // SAFETY: both targets are their locators' answers for this image, and the layer's keeps
        // the user where the locator read it.
        unsafe {
            voice_gateway::prepare(set, base + decoder)
                .and_then(|()| voice_row_over::prepare(set, base + over.render, over.user, layer))
        }
        .map_err(|e| e.to_string())
    };
    if let Err(e) = read() {
        let _ = set.roll_back(before);
        log.log(&format!("voice ping: no members' cards ({e})"));
        return false;
    }
    true
}

/// CallTimer's hover card over the voice rows of the channel list (#1657), if the plugin is on:
/// whether its detour is in `set`. Out until a live test (`skip::not_run_on_mac`).
fn prepare_call_card(
    log: &Logger,
    set: &mut crate::hook::HookSet,
    scan: &crate::found::Scan<'_>,
    base: usize,
) -> bool {
    use crate::hooks::{call_times, skip, voice_row_over};
    use phoecord_transport::config::{Config, Paths};
    let config = Config::load(&Paths::resolve().config).unwrap_or_default();
    let Some(format) = crate::ui::call_timer::wanted(&config) else {
        return false;
    };
    if ["patches", "voice_card", "call_timer_card"]
        .iter()
        .any(|part| skip::skipped(part))
    {
        return false;
    }
    let before = set.len();
    let mut read = || -> Result<(), String> {
        if let Some(why) = skip::not_run_on_mac("call_timer_card") {
            return Err(why);
        }
        let over = match scan.structural.map(|s| &s.targets.layouts.voice_row_over) {
            Some(over) => over.as_ref().map_err(Clone::clone)?,
            None => return Err("no structural locators on this build".into()),
        };
        let builders = card_builders(scan, base)?;
        let times = call_times::start().map_err(|e| format!("no thread: {e}"))?;
        let out: crate::hooks::guard::LogFn =
            std::sync::Arc::new(|line: &str| Logger::from_env().log(line));
        // SAFETY: the builders are the client's own.
        let card = unsafe { call_times::Card::new(builders, format, times, out) };
        // SAFETY: the render is its locator's answer for this image, which read where the layer
        // keeps the user there.
        unsafe { voice_row_over::prepare(set, base + over.render, over.user, Box::new(card)) }
            .map_err(|e| e.to_string())
    };
    if let Err(e) = read() {
        let _ = set.roll_back(before);
        log.log(&format!("call timer: no hover card ({e})"));
        return false;
    }
    true
}

/// HideMedia's stickers, if the plugin is on (#1657): the client takes its updates whole. What to log
/// once the detour is installed. Out until a live test (`skip::not_run_on_mac`).
fn prepare_message_whole(
    log: &Logger,
    set: &mut crate::hook::HookSet,
    base: usize,
) -> Option<String> {
    use crate::hooks::{message_whole, skip};
    use phoecord_transport::config::{Config, Paths};
    const ID: &str = "hide_media";
    let config = Config::load(&Paths::resolve().config).ok()?;
    if skip::skipped("patches") || !config.is_enabled(ID) {
        return None;
    }
    let off = |why: &str| {
        log.log(&format!(
            "{ID}: stickers of drawn messages stay as they are ({why})"
        ));
        None
    };
    if let Some(why) = skip::not_run_on_mac("message_whole") {
        return off(&why);
    }
    let found = match crate::structural::current().map(|s| &s.targets.message_update_parse) {
        Some(Ok(found)) => *found,
        Some(Err(e)) => return off(e),
        None => return off("no structural locators on this build"),
    };
    let say = std::sync::Arc::new(|line: &str| Logger::from_env().log(line));
    let before = set.len();
    // SAFETY: the target is the unique `MESSAGE_UPDATE` parse the locator found in the image at
    // `base`, with the serializer's offsets of its `Message`.
    match unsafe { message_whole::prepare(set, base + found.func, found.fields, say) } {
        Ok(()) => Some(format!(
            "{ID}: message whole: hooked the MESSAGE_UPDATE parse"
        )),
        Err(e) => {
            let _ = set.roll_back(before);
            off(&e.to_string())
        }
    }
}

/// FixImagesQuality's default mode, if the plugin is on (#1657): chat asks for attached images at
/// their own size. What to log once the detour is installed. Out until a live test
/// (`skip::not_run_on_mac`).
fn prepare_attachment_size(
    log: &Logger,
    set: &mut crate::hook::HookSet,
    scan: &crate::found::Scan<'_>,
    base: usize,
) -> Option<String> {
    use crate::hooks::found::PictureUrl;
    use crate::hooks::{attachment_size, skip};
    use phoecord_transport::config::{Config, Paths};
    let id = attachment_size::ID;
    let config = Config::load(&Paths::resolve().config).ok()?;
    if skip::skipped("patches") || !attachment_size::wanted(&config) {
        return None;
    }
    let off = |why: &str| {
        log.log(&format!("{id}: off ({why})"));
        None
    };
    if let Some(why) = skip::not_run_on_mac(id) {
        return off(&why);
    }
    let located = scan
        .allocator()
        .and_then(|a| Ok((a, scan.picture_url(PictureUrl::AttachmentUrl)?)));
    let (allocator, formatter) = match located {
        Ok(found) => found,
        Err(e) => return off(&e.to_string()),
    };
    let shims = (
        base + allocator.rva as usize,
        base + allocator.target.dealloc_rva as usize,
    );
    let say = std::sync::Arc::new(|line: &str| Logger::from_env().log(line));
    let before = set.len();
    // SAFETY: the formatter and the allocator are the unique matches of their locators in the
    // image at `base`.
    match unsafe { attachment_size::prepare(set, base + formatter.rva as usize, shims, say) } {
        Ok(()) => Some(format!("{id}: chat images hooked")),
        Err(e) => {
            let _ = set.roll_back(before);
            off(&e.to_string())
        }
    }
}

/// MessageLogger's hooks on the delete of your own message (#1657), which keep it in place. What to
/// log once the detours are installed. Out until a live test (`skip::not_run_on_mac`).
fn prepare_pending_delete(
    log: &Logger,
    set: &mut crate::hook::HookSet,
    base: usize,
) -> Option<String> {
    use crate::hooks::{pending_delete, skip};
    use phoecord_transport::config::{Config, Paths};
    let config = Config::load(&Paths::resolve().config).ok()?;
    if skip::skipped("patches") || !pending_delete::wanted(&config) {
        return None;
    }
    let off = |why: &str| {
        log.log(&format!(
            "message logger: own deletions: not kept in place ({why})"
        ));
        None
    };
    if let Some(why) = skip::not_run_on_mac("pending_delete") {
        return off(&why);
    }
    let found = match crate::structural::layouts().map(|l| &l.pending_delete) {
        Some(Ok(found)) => *found,
        Some(Err(e)) => return off(e),
        None => return off("no structural layouts"),
    };
    // Without the removal the client would still take the message off once the server answers.
    if found.remove == 0 {
        return off("the removal was not found apart");
    }
    let before = set.len();
    // SAFETY: both targets are the unique matches of their structural locator in the image at
    // `base`.
    match unsafe { pending_delete::prepare(set, base + found.record, Some(base + found.remove)) } {
        Ok(()) => Some("message logger: own deletions: kept in place".to_owned()),
        Err(e) => {
            let _ = set.roll_back(before);
            off(&e.to_string())
        }
    }
}

/// QuickSwitcherFilter's detour on the quick switcher's search (#1657), if the plugin is on. What to
/// log once the detour is installed. Out until a live test (`skip::not_run_on_mac`).
fn prepare_quick_switcher(
    log: &Logger,
    set: &mut crate::hook::HookSet,
    base: usize,
) -> Option<String> {
    use crate::hooks::{quick_switcher, skip};
    use phoecord_transport::config::{Config, Paths};
    let config = Config::load(&Paths::resolve().config).ok()?;
    if skip::skipped("patches") || !config.is_enabled(quick_switcher::ID) {
        return None;
    }
    if let Some(why) = skip::not_run_on_mac("quick_switcher") {
        log.log(&format!("{}: off ({why})", quick_switcher::ID));
        return None;
    }
    // SAFETY: the structural locators ran on the client's image, which is at `base`.
    unsafe { quick_switcher::prepare_configured(log, set, base, &config) }
}

/// AlwaysTrust's checks the user switched on (#1657): no question before an app link or a
/// suspicious download. Each is located on its own; the website check has no locator on 2.0.x
/// builds. What to log once the detours are installed. Out until a live test
/// (`skip::not_run_on_mac`).
fn prepare_always_trust(
    log: &Logger,
    set: &mut crate::hook::HookSet,
    scan: &crate::found::Scan<'_>,
    base: usize,
) -> Option<String> {
    use crate::hooks::{behaviour, skip};
    use phoecord_transport::config::{Config, Paths};
    let id = behaviour::ID;
    let wanted = behaviour::wanted(&Config::load(&Paths::resolve().config).ok()?);
    if skip::skipped("patches") || wanted.is_empty() {
        return None;
    }
    if let Some(why) = skip::not_run_on_mac(id) {
        log.log(&format!("{id}: off ({why})"));
        return None;
    }
    let mut on = Vec::new();
    for patch in wanted {
        let name = patch.setting();
        let prepared = match patch.locate(scan) {
            // SAFETY: the target is the unique match of this patch's locator in the image at
            // `base`.
            Ok(rva) => unsafe { behaviour::prepare(set, patch, base + rva as usize) }
                .map_err(|e| e.to_string()),
            Err(e) => Err(e.to_string()),
        };
        match prepared {
            Ok(()) => on.push(name),
            Err(e) => log.log(&format!("{id}: {name} off ({e})")),
        }
    }
    (!on.is_empty()).then(|| format!("{id}: patched ({})", on.join(", ")))
}

/// NoUnblockToJump, if the user switched it on (#1657): a jump to a message is never refused for
/// its author. What to log once the detour is installed. Out until a live test
/// (`skip::not_run_on_mac`).
fn prepare_jump_to_blocked(
    log: &Logger,
    set: &mut crate::hook::HookSet,
    scan: &crate::found::Scan<'_>,
    base: usize,
) -> Option<String> {
    use crate::hooks::{behaviour, skip};
    use phoecord_transport::config::{Config, Paths};
    let id = behaviour::NO_UNBLOCK_ID;
    let config = Config::load(&Paths::resolve().config).ok()?;
    if skip::skipped("patches") || !behaviour::jump_wanted(&config) {
        return None;
    }
    let off = |why: &str| {
        log.log(&format!("{id}: off ({why})"));
        None
    };
    if let Some(why) = skip::not_run_on_mac(id) {
        return off(&why);
    }
    let rva = match scan.jump_rejection() {
        Ok(found) => found.rva,
        Err(e) => return off(&e.to_string()),
    };
    // SAFETY: the target is the unique match of its locator in the image at `base`.
    match unsafe { behaviour::prepare_jump(set, base + rva as usize) } {
        Ok(()) => Some(format!("{id}: a jump to a message is not refused")),
        Err(e) => off(&e.to_string()),
    }
}

/// FormattingBar, if the user switched it on (#1657): which buttons the bar over selected text
/// has, and a code block's. What to log once the detours are installed. Out until a live test
/// (`skip::not_run_on_mac`).
fn prepare_format_bar(
    log: &Logger,
    set: &mut crate::hook::HookSet,
    scan: &crate::found::Scan<'_>,
    base: usize,
) -> Option<String> {
    use crate::hooks::{format_bar, skip};
    use phoecord_transport::config::{Config, Paths};
    let config = Config::load(&Paths::resolve().config).ok()?;
    if skip::skipped("patches") || !config.is_enabled(format_bar::ID) {
        return None;
    }
    if let Some(why) = skip::not_run_on_mac("format_bar") {
        log.log(&format!("{}: off ({why})", format_bar::ID));
        return None;
    }
    let alloc = scan.allocator().map(|a| base + a.rva as usize);
    let alloc = alloc.map_err(|e| e.to_string());
    // SAFETY: the structural locators ran on the client's image, which is at `base`, and the
    // allocator is their answer for it.
    unsafe { format_bar::prepare_configured(log, set, base, &config, alloc) }
}

/// BetterSettings' `organizeMenu`, if the user switched the plugin and the setting on (#1657): the
/// settings cog's menu with a submenu per section. What to log once the detour is installed. Out
/// until a live test (`skip::not_run_on_mac`).
fn prepare_settings_menu(
    log: &Logger,
    set: &mut crate::hook::HookSet,
    base: usize,
) -> Option<String> {
    use crate::hooks::{settings_menu, skip};
    use phoecord_transport::config::{Config, Paths};
    const WHAT: &str = "better_settings: organizeMenu";
    let config = Config::load(&Paths::resolve().config).ok()?;
    if skip::skipped("patches") || !settings_menu::wanted(&config) {
        return None;
    }
    let off = |why: &str| {
        log.log(&format!("{WHAT} off ({why})"));
        None
    };
    if let Some(why) = skip::not_run_on_mac("settings_menu") {
        return off(&why);
    }
    let found = match crate::structural::current().map(|s| &s.targets.settings_menu) {
        Some(Ok(found)) => found,
        Some(Err(e)) => return off(&format!("locator missed: {e}")),
        None => return off("no structural locators on this build"),
    };
    let lang = crate::ui::settings::language(&config);
    let name = phoecord_i18n::Localizer::new(&lang).t("phoenix-settings-menu-user");
    let name = crate::hooks::element::intern(&name).unwrap_or("User Settings");
    let hook_log: crate::hooks::guard::LogFn =
        std::sync::Arc::new(|line: &str| Logger::from_env().log(line));
    // SAFETY: what the structural locator found in the client's image, which is at `base`.
    match unsafe { settings_menu::prepare(set, base, found, name, hook_log) } {
        Ok(()) => Some(format!("{WHAT} on (rva {:#x})", found.finish_call)),
        Err(e) => off(&e),
    }
}

/// MentionAvatars, if the user switched it on (#1657): a user's avatar before their mention in
/// messages, square, from the proxy's avatars. What [`crate::hooks::mention_avatars::installed`]
/// needs once the detours are installed. Out until a live test (`skip::not_run_on_mac`).
fn prepare_mention_avatars(
    log: &Logger,
    set: &mut crate::hook::HookSet,
    scan: &crate::found::Scan<'_>,
    base: usize,
) -> Option<phoecord_sigs::locate::mention_avatars::MentionAvatars> {
    use crate::hooks::{mention_avatars, skip};
    use phoecord_transport::config::{Config, Paths};
    let config = Config::load(&Paths::resolve().config).ok()?;
    if skip::skipped("patches") || !mention_avatars::wanted(&config) {
        return None;
    }
    if let Some(why) = skip::not_run_on_mac(mention_avatars::ID) {
        log.log(&format!("{}: off ({why})", mention_avatars::ID));
        return None;
    }
    // SAFETY: the structural locators ran on the client's image, which is at `base`.
    unsafe { mention_avatars::prepare_configured(log, set, scan, base) }
}

/// CharacterCounter's limit (#1657), when its views were registered: the detour that notes the
/// client's own answer, unless SplitLargeMessages' does. Without it no count is shown.
fn prepare_counter_limit(log: &Logger, set: &mut crate::hook::HookSet, base: usize) {
    use crate::hooks::{pane_draft, send_limit};
    if !pane_draft::REGISTERED.load(std::sync::atomic::Ordering::Acquire) {
        return;
    }
    // SAFETY: the structural locators ran on the client's image, which is at `base`.
    if let Err(e) = unsafe { send_limit::prepare_seen(set, base) } {
        log.log(&format!(
            "character counter: nothing is shown, the limit is not known ({e})"
        ));
    }
}

/// RoleColorEverywhere's role headers in the member list, if the user switched the plugin on with
/// `memberList` (#1657). What to log once the detour is installed; the proxy is asked for the
/// roles' colours then. Out until a live test (`skip::not_run_on_mac`).
fn prepare_role_headers(
    log: &Logger,
    set: &mut crate::hook::HookSet,
    scan: &crate::found::Scan<'_>,
    base: usize,
) -> Option<String> {
    use crate::hooks::{member_header, skip};
    use phoecord_transport::config::{Config, Paths};
    const PLUGIN: &str = "role_color_everywhere";
    const PART: &str = "member_header";
    let id = member_header::ID;
    let config = Config::load(&Paths::resolve().config).ok()?;
    if skip::skipped("patches")
        || skip::skipped(PART)
        || !config.is_enabled(PLUGIN)
        || !crate::worker::plugin_flag(&config, PLUGIN, "memberList", true)
    {
        return None;
    }
    let off = |why: &str| {
        log.log(&format!("{id}: off ({why})"));
        None
    };
    if let Some(why) = skip::not_run_on_mac(PART) {
        return off(&why);
    }
    let found = match scan.structural.map(|s| &s.targets.member_header) {
        Some(Ok(found)) => *found,
        Some(Err(e)) => return off(e),
        None => return off("no structural locators on this build"),
    };
    let say = std::sync::Arc::new(|line: &str| Logger::from_env().log(line));
    let before = set.len();
    // SAFETY: the header builder and its theme lookup are the matches of their locator in the image
    // at `base`, with the arguments it counted.
    let prepared = unsafe {
        member_header::prepare(
            set,
            base + found.builder,
            base + found.theme,
            found.args,
            say,
        )
    };
    match prepared {
        Ok(()) => Some(format!(
            "{id}: role headers take their role's colour (header builder rva {:#x})",
            found.builder
        )),
        Err(e) => {
            let _ = set.roll_back(before);
            off(&e.to_string())
        }
    }
}

/// RoleColorEverywhere's voice names in the new channel list, if the user switched the plugin on
/// with `voiceUsers` (#1657). What to log once the detour is installed; the proxy is asked for the
/// colours of who is in voice then. Out until a live test (`skip::not_run_on_mac`).
///
/// The classic list's rows (`voice_user_color`) stay as they are: the row builder takes other
/// words on arm64, and where it holds the user is not read there.
fn prepare_voice_colours(
    log: &Logger,
    set: &mut crate::hook::HookSet,
    scan: &crate::found::Scan<'_>,
    base: usize,
) -> Option<String> {
    use crate::hooks::{skip, voice_name_view};
    use phoecord_transport::config::{Config, Paths};
    const PLUGIN: &str = "role_color_everywhere";
    const PART: &str = "voice_colours";
    let id = voice_name_view::ID;
    let config = Config::load(&Paths::resolve().config).ok()?;
    if skip::skipped("patches")
        || skip::skipped(PART)
        || !config.is_enabled(PLUGIN)
        || !crate::worker::plugin_flag(&config, PLUGIN, "voiceUsers", true)
    {
        return None;
    }
    let off = |why: &str| {
        log.log(&format!("{id}: off ({why})"));
        None
    };
    if let Some(why) = skip::not_run_on_mac(PART) {
        return off(&why);
    }
    let found = match scan.structural.map(|s| &s.targets.voice_name_view) {
        Some(Ok(found)) => *found,
        Some(Err(e)) => return off(e),
        None => return off("no structural locators on this build"),
    };
    let say = std::sync::Arc::new(|line: &str| Logger::from_env().log(line));
    let before = set.len();
    // SAFETY: the render and its theme lookup are the matches of their locator in the image at
    // `base`, which checked the arguments, the ids and the palette offset there.
    let prepared = unsafe {
        voice_name_view::prepare(
            set,
            base + found.render,
            base + found.theme,
            found.name_at,
            say,
        )
    };
    match prepared {
        Ok(()) => Some(format!(
            "{id}: names in voice channels take their role colour (voice name view rva {:#x})",
            found.render
        )),
        Err(e) => {
            let _ = set.roll_back(before);
            off(&e.to_string())
        }
    }
}

/// ForceOwnerCrown's id, also its name in `skip::NOT_RUN_ON_MAC`.
const CROWN: &str = "force_owner_crown";

/// ForceOwnerCrown, if the user switched it on (#1657): the detour that reads the open server off
/// the server list and those that set the owner flag of the member list's row items, so the client
/// draws its own crown. How many kinds of row they are prepared over; none of them without the
/// others. Out until a live test (`skip::not_run_on_mac`).
fn prepare_owner_crown(
    log: &Logger,
    set: &mut crate::hook::HookSet,
    scan: &crate::found::Scan<'_>,
    base: usize,
) -> Option<usize> {
    use crate::hooks::{open_server, row_phone, skip};
    use phoecord_transport::config::{Config, Paths};
    if ["patches", "owner_crown", "open_server"]
        .iter()
        .any(|part| skip::skipped(part))
        || !Config::load(&Paths::resolve().config).is_ok_and(|cfg| cfg.is_enabled(CROWN))
    {
        return None;
    }
    let off = |why: &str| {
        log.log(&format!("{CROWN}: off ({why})"));
        None
    };
    if let Some(why) = skip::not_run_on_mac(CROWN) {
        return off(&why);
    }
    let Some(targets) = scan.structural.map(|s| &s.targets) else {
        return off("no structural locators on this build");
    };
    let (open, rows) = match (&targets.open_server, &targets.layouts.row_owners) {
        (Ok(open), Ok(rows)) => (open, rows),
        (Err(e), _) | (_, Err(e)) => return off(e),
    };
    if rows.len() > row_phone::MAX {
        return off(&format!("{} kinds of member row", rows.len()));
    }
    let flags = row_phone::Flags {
        phone: None,
        owner: Some(Box::new(owns_open_server)),
    };
    open_server::configure(
        open.field,
        std::sync::Arc::new(|line: &str| Logger::from_env().log(line)),
    );
    let before = set.len();
    // SAFETY: each target is its structural locator's answer for this image, at `base`.
    let prepared = unsafe { open_server::prepare(set, base + open.item) }.and_then(|()| {
        // SAFETY: as above.
        unsafe { row_phone::prepare(set, base, rows, flags) }.map_err(|e| e.to_string())
    });
    match prepared {
        Ok(()) => Some(rows.len()),
        Err(e) => {
            let _ = set.roll_back(before);
            off(&e)
        }
    }
}

/// The open server for AccountPanelServerProfile, if the user switched it on and no other part reads
/// it already. Without it a press on the account panel opens the account profile. Out until a live
/// test (`skip::not_run_on_mac`).
fn prepare_profile_server(
    log: &Logger,
    set: &mut crate::hook::HookSet,
    scan: &crate::found::Scan<'_>,
    base: usize,
) {
    use crate::hooks::{account_profile, open_server, skip};
    use phoecord_transport::config::{Config, Paths};
    let id = phoecord_plugins::account_panel_server_profile::ID;
    if open_server::reading()
        || ["patches", "open_server"]
            .iter()
            .any(|part| skip::skipped(part))
        || skip::not_run_on_mac(account_profile::PART).is_some()
        || !Config::load(&Paths::resolve().config).is_ok_and(|cfg| cfg.is_enabled(id))
    {
        return;
    }
    let found = match scan.structural.map(|s| &s.targets.open_server) {
        Some(Ok(found)) => found,
        Some(Err(e)) => return log.log(&format!("{id}: the open server is not known ({e})")),
        None => return log.log(&format!("{id}: the open server is not known")),
    };
    open_server::configure(
        found.field,
        std::sync::Arc::new(|line: &str| Logger::from_env().log(line)),
    );
    let before = set.len();
    // SAFETY: the target is its structural locator's answer for this image, at `base`.
    if let Err(e) = unsafe { open_server::prepare(set, base + found.item) } {
        let _ = set.roll_back(before);
        log.log(&format!("{id}: the open server is not known ({e})"));
    }
}

/// Whether `user` owns the server that is open. No gateway observer runs on macOS, so the proxy is
/// asked for a server's owner the first time its members are drawn; the crown is there from the
/// next draw.
fn owns_open_server(user: u64) -> bool {
    let Some(guild) = crate::hooks::open_server::current() else {
        return false;
    };
    let owner = phoecord_plugins::names::shared_names().owner(guild);
    if owner.is_none() {
        crate::owner_fetch::want(guild);
    }
    owner == Some(user)
}

/// VoiceChatDoubleClick, if the user switched it on, from the structural `voice_join` target.
/// How many joins its detours are prepared over.
fn prepare_voice_join(
    log: &Logger,
    set: &mut crate::hook::HookSet,
    scan: &crate::found::Scan<'_>,
    base: usize,
) -> Option<usize> {
    use crate::hooks::voice_join;
    use phoecord_transport::config::{Config, Paths};
    let id = voice_join::ID;
    if crate::hooks::skip::skipped("patches") {
        return None;
    }
    let cfg = Config::load(&Paths::resolve().config).ok()?;
    if !voice_join::wanted(&cfg) {
        return None;
    }
    let found = match scan.structural.map(|s| &s.targets.voice_join) {
        Some(Ok(found)) => found,
        Some(Err(e)) => {
            log.log(&format!("{id}: off ({e})"));
            return None;
        }
        None => {
            log.log(&format!("{id}: off (no structural locators on this build)"));
            return None;
        }
    };
    if found.joins.is_empty() || found.joins.len() > 4 || found.channel_arg >= 6 {
        log.log(&format!(
            "{id}: off ({} joins with the channel at argument {} do not fit the detours)",
            found.joins.len(),
            found.channel_arg
        ));
        return None;
    }
    let hint = voice_join::show_hint(&cfg).then(|| {
        let tr = phoecord_i18n::Localizer::new(&crate::ui::settings::language(&cfg));
        (
            tr.t("voice-double-click-hint-title"),
            tr.t("voice-double-click-hint"),
        )
    });
    let targets: Vec<usize> = found.joins.iter().map(|rva| base + rva).collect();
    // The one-press button joins and the skipped switch confirmation are new on a Mac: out until a
    // live test, the double click stays as it was.
    let (opens_arg, switch_at) = match crate::hooks::skip::not_run_on_mac("voice_switch") {
        Some(why) => {
            log.log(&format!(
                "{id}: switch confirmation and button joins left as they are ({why})"
            ));
            (None, None)
        }
        None => (
            found.opens_arg,
            voice_join::switch_target(log, scan.structural.map(|s| &s.targets.voice_switch))
                .map(|rva| base + rva),
        ),
    };
    let before = set.len();
    // SAFETY: the targets are the joins the locator found in this image, with the channel id at
    // `channel_arg` and the opens bool at `opens_arg`; they return nothing, so no return slot
    // moves on arm64. `switch_at` is the check its own locator found, which returns a bool in w0.
    let prepared = unsafe {
        voice_join::prepare(
            set,
            &targets,
            found.channel_arg,
            opens_arg,
            voice_join::window(&cfg),
            hint,
        )
        .and_then(|()| match switch_at {
            Some(at) => voice_join::prepare_switch(set, at),
            None => Ok(()),
        })
    };
    match prepared {
        Ok(()) => Some(targets.len()),
        Err(e) => {
            let _ = set.roll_back(before);
            log.log(&format!("{id}: not installed ({e})"));
            None
        }
    }
}

/// The theme hook (the client's `set_global::<ManaTheme>` and the overlay render), as
/// `install_theme` does it on Windows: `theme.toml` next to `config.toml` themes the client from
/// its start, and `watch_theme` applies a pick or an edit live. `None` (logged) when a locator
/// missed or a target refused; the line to log, the theme's path, `config.toml`'s path and the
/// theme when it is prepared.
type PreparedTheme = (
    String,
    std::path::PathBuf,
    std::path::PathBuf,
    crate::theme::Theme,
);

fn prepare_theme(
    log: &Logger,
    set: &mut crate::hook::HookSet,
    scan: &crate::found::Scan<'_>,
    base: usize,
) -> Option<PreparedTheme> {
    use crate::hooks::mana_theme::ID;
    use phoecord_transport::config::Paths;
    if crate::hooks::skip::skipped("theme") {
        return None;
    }
    let targets = &scan.structural?.targets;
    let found = match &targets.mana_theme {
        Ok(found) => found,
        Err(e) => {
            log.log(&format!("{ID}: structural locator missed ({e})"));
            return None;
        }
    };
    let paths = Paths::resolve();
    if let Err(e) = crate::ui::themes::seed(&paths.data.join("themes")) {
        log.log(&format!("{ID}: shipped themes not written ({e})"));
    }
    let path = crate::theme::user_theme_path(&paths.config);
    crate::ui::themes::refresh_logged(&paths.data.join("themes"), &path, &mut |m| {
        log.log(&format!("{ID}: {m}"))
    });
    // The theme of the hour, when the schedule is on.
    let path = crate::ui::theme_schedule::path_at_start(
        &paths.config,
        &paths.data.join("themes"),
        &mut |m| log.log(m),
    );
    let (mut theme, problems) = crate::theme::Theme::at_start(&path);
    for p in problems {
        log.log(&format!(
            "{ID}: {}: {}: {}",
            path.display(),
            p.key,
            p.reason
        ));
    }
    theme.tint = crate::worker::client_tint(&paths.config, log);
    let line =
        crate::worker::prepare_mana_theme(log, set, base, found, &targets.overlay_render, &theme)?;
    Some((line, path, paths.config.clone(), theme))
}

/// As on Linux: retries in the background a few times, then gives up quietly.
fn report_to_proxy(log: &Logger, r: &Report) {
    let name = match pipe::current_pipe_name() {
        Ok(n) => n,
        Err(e) => return log.log(&format!("ipc: cannot name the socket: {e}")),
    };
    // As on Linux: the proxy's MessageLogger reads a message deleted before PhoeCord saw it from
    // Phoenix's own cache.
    let store_dir =
        phoecord_transport::phoenix_store::data_dir_here().map(|d| d.display().to_string());
    let msgs = [
        Msg::Hello {
            loader_version: env!("CARGO_PKG_VERSION").to_string(),
            client_version: r.version.file_version.clone(),
            text_hash: r.version.text_hash.clone(),
            pid: std::process::id(),
            detect_ms: r.detect_ms,
        },
        Msg::Status {
            ui: r.ui,
            reason: r.reason.clone(),
        },
        // Last: an older proxy drops the connection at a type it does not know.
        Msg::PhoenixStore {
            dir: store_dir.unwrap_or_default(),
        },
    ];
    // For a proxy that comes later than the tries below, or is started anew (`report::Told`).
    crate::report::keep(&msgs);
    let mut last = None;
    for (i, delay) in ipc::CONNECT_DELAYS_MS.iter().enumerate() {
        std::thread::sleep(Duration::from_millis(*delay));
        match pipe::send_all(&name, &msgs) {
            Ok(()) => return log.log(&format!("ipc: reported to the proxy (attempt {})", i + 1)),
            Err(e) => last = Some(e),
        }
    }
    if let Some(e) = last {
        log.log(&format!(
            "ipc: no proxy reachable on {name} ({e}); giving up, the client runs without it"
        ));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_running_image_has_a_span() {
        let header = super::main_header().unwrap();
        let len = super::image_len(header);
        assert!(
            len.as_ref().is_ok_and(|l| *l > 0x1000),
            "{header:#x} {len:?}"
        );
    }
}

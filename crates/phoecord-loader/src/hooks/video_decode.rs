//! SoftwareVideoDecode in Phoenix's media engine (2.0.x): every received video (a stream or a
//! camera) is decoded in software. [`phoecord_sigs::video_decode`] finds the engine's test of
//! whether a new decoder gets a chain of hardware decoders; that test is made to always say "no
//! chain", so each decoder stays the software-only one the engine builds first, as it does for a
//! codec it has no hardware decoder for.
//!
//! The engine library is loaded later than the loader runs, when the client starts its voice
//! engine. A DLL load notification patches it as it is mapped, before any of its code runs; one
//! already loaded is patched at once (no decoder is open before a video is watched). When the
//! engine runs out of process (`discord_media.exe`), the DLL never loads here and nothing changes:
//! the log then has the "waiting" line only. A build the locator does not know is left as it is,
//! with one line in the log.
//!
//! H265 has a second hardware path the chain does not hold, the engine's direct DXVA HEVC
//! decoder. The engine has its own switch for it, an environment variable it reads when it builds
//! its decoders ([`video_decode::DIRECT_HEVC`]): [`watch`] sets it to `0` for this process first,
//! unless it is set already. H265 then decodes on Media Foundation alone, whose card decoders the
//! patched test leaves out; with no software H265 decoder on the PC (Microsoft's HEVC extension)
//! the engine has no H265 decoder, as on a PC without one.
//!
//! What each stream opened on is in the engine's own log, `libdiscord.log`: `Video decoder
//! selected` with `wmf-sw`, `dav1d` or `libvpx` (software) instead of `wmf`, `dxva` or `nvdec`.

use crate::log::Logger;
use phoecord_plugins::software_video_decode::PLUGIN_ID;
use phoecord_sigs::media_gain::{MODULE, Span};
use phoecord_sigs::video_decode::{self, ChainTest};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;
use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
use windows_sys::Win32::System::Environment::{GetEnvironmentVariableW, SetEnvironmentVariableW};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

/// The engine library is patched (or was tried) once per process.
static DONE: AtomicBool = AtomicBool::new(false);

/// `LDR_DLL_NOTIFICATION_REASON_LOADED`.
const REASON_LOADED: u32 = 1;

#[repr(C)]
struct UnicodeString {
    length: u16,
    maximum_length: u16,
    buffer: *const u16,
}

/// `LDR_DLL_LOADED_NOTIFICATION_DATA`.
#[repr(C)]
struct LoadedData {
    flags: u32,
    full_dll_name: *const UnicodeString,
    base_dll_name: *const UnicodeString,
    dll_base: *mut c_void,
    size_of_image: u32,
}

type Notification = unsafe extern "system" fn(u32, *const LoadedData, *mut c_void);
type Register = unsafe extern "system" fn(u32, Notification, *mut c_void, *mut *mut c_void) -> i32;

/// Why the engine was left as it is.
#[derive(Debug, PartialEq, Eq)]
pub enum PatchError {
    /// The six bytes are not the `je` the locator read.
    Unexpected,
    /// The page protection could not be changed.
    Protect,
}

impl std::fmt::Display for PatchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            PatchError::Unexpected => "the branch is not what the locator read",
            PatchError::Protect => "the code page could not be made writable",
        })
    }
}

/// Makes received videos decode in software: now if the DLL is loaded, else when it loads. Logs
/// which.
pub fn watch(log: &Logger) {
    log.log(&format!("{PLUGIN_ID}: {}", direct_hevc_off()));
    let name = wide(MODULE);
    // SAFETY: a NUL-terminated module name; only asks whether it is loaded.
    let base = unsafe { GetModuleHandleW(name.as_ptr()) } as usize;
    if base != 0 {
        log.log(&format!(
            "{PLUGIN_ID}: {MODULE} already loaded, patching it now"
        ));
        patch_once(log, base);
        return;
    }
    match register() {
        Ok(()) => log.log(&format!("{PLUGIN_ID}: waiting for {MODULE}")),
        Err(e) => log.log(&format!("{PLUGIN_ID}: off, videos decode as before ({e})")),
    }
}

/// What [`set_direct_hevc_off`] did, for the log.
#[derive(Debug, PartialEq, Eq)]
pub enum DirectHevc {
    /// The variable was unset and is `0` now.
    TurnedOff,
    /// The variable was set before the loader ran (by the user); it is left as it is.
    Kept(String),
    /// It could not be set (the Windows error).
    Failed(u32),
}

impl std::fmt::Display for DirectHevc {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = video_decode::DIRECT_HEVC;
        match self {
            DirectHevc::TurnedOff => write!(
                f,
                "the engine's direct DXVA HEVC decoder is off for this start ({name}=0): H265 \
                 streams decode on Media Foundation, in software with Microsoft's HEVC extension; \
                 without it the PC has no H265 decoder and H265 streams are treated as on a PC \
                 that has none (libdiscord.log: \"the direct DXVA HEVC decoder is off\")"
            ),
            DirectHevc::Kept(v)
                if matches!(
                    v.trim().to_ascii_lowercase().as_str(),
                    "0" | "off" | "false"
                ) =>
            {
                write!(
                    f,
                    "{name} is {v:?} already (set by the user or inherited from the process that \
                 started this one): the engine's direct DXVA HEVC decoder stays off"
                )
            }
            DirectHevc::Kept(v) => write!(
                f,
                "{name} is set to {v:?} already, left as it is: H265 streams may still decode on \
                 the card's DXVA decoder (only 0, off or false turns it off)"
            ),
            DirectHevc::Failed(e) => write!(
                f,
                "{name} could not be set (error {e}): H265 streams may still decode on the card"
            ),
        }
    }
}

/// Sets [`video_decode::DIRECT_HEVC`] to `0` unless it is set already.
fn direct_hevc_off() -> DirectHevc {
    set_direct_hevc_off(video_decode::DIRECT_HEVC)
}

/// [`direct_hevc_off`] for any variable `name` (the tests use their own).
pub fn set_direct_hevc_off(name: &str) -> DirectHevc {
    let name = wide(name);
    let mut buf = vec![0u16; 64];
    // SAFETY: a NUL-terminated name and a buffer of `buf.len()` wide chars.
    let mut n =
        unsafe { GetEnvironmentVariableW(name.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) };
    if n as usize >= buf.len() {
        buf.resize(n as usize + 1, 0);
        // SAFETY: as above, with the size the first call asked for.
        n = unsafe { GetEnvironmentVariableW(name.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) };
    }
    if n != 0 && (n as usize) < buf.len() {
        return DirectHevc::Kept(String::from_utf16_lossy(&buf[..n as usize]));
    }
    let off = wide("0");
    // SAFETY: two NUL-terminated wide strings; the process environment is copied by Windows.
    if unsafe { SetEnvironmentVariableW(name.as_ptr(), off.as_ptr()) } == 0 {
        // SAFETY: reads this thread's last error.
        return DirectHevc::Failed(unsafe { windows_sys::Win32::Foundation::GetLastError() });
    }
    DirectHevc::TurnedOff
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn register() -> Result<(), String> {
    let ntdll = wide("ntdll.dll");
    // SAFETY: ntdll is mapped in every process; the name is NUL-terminated.
    let module = unsafe { GetModuleHandleW(ntdll.as_ptr()) };
    if module.is_null() {
        return Err("ntdll not found".into());
    }
    // SAFETY: a NUL-terminated export name of a loaded module.
    let Some(proc) =
        (unsafe { GetProcAddress(module, c"LdrRegisterDllNotification".as_ptr().cast()) })
    else {
        return Err("no LdrRegisterDllNotification".into());
    };
    // SAFETY: the export has this signature on every Windows since Vista.
    let register: Register = unsafe { std::mem::transmute(proc) };
    let mut cookie = std::ptr::null_mut();
    // SAFETY: a static callback that lives for the process; the cookie is never unregistered.
    let status = unsafe { register(0, on_load, std::ptr::null_mut(), &mut cookie) };
    if status < 0 {
        return Err(format!("LdrRegisterDllNotification failed ({status:#x})"));
    }
    Ok(())
}

/// Runs under the loader lock for every DLL the process loads; only the engine library is read.
unsafe extern "system" fn on_load(reason: u32, data: *const LoadedData, _: *mut c_void) {
    if reason != REASON_LOADED || data.is_null() || DONE.load(Ordering::Acquire) {
        return;
    }
    // SAFETY: the loader hands valid notification data for the duration of the call.
    let data = unsafe { &*data };
    // SAFETY: as above; the name is a counted UTF-16 string.
    let Some(name) = (unsafe { data.base_dll_name.as_ref() }) else {
        return;
    };
    if name.buffer.is_null() {
        return;
    }
    // SAFETY: `length` bytes of UTF-16 at `buffer`, owned by the loader during the call.
    let name = unsafe { std::slice::from_raw_parts(name.buffer, usize::from(name.length) / 2) };
    if !String::from_utf16_lossy(name).eq_ignore_ascii_case(MODULE) {
        return;
    }
    let log = Logger::from_env();
    let base = data.dll_base as usize;
    // A panic must not unwind into the loader.
    if std::panic::catch_unwind(|| patch_once(&log, base)).is_err() {
        log.log(&format!(
            "{PLUGIN_ID}: off, videos decode as before (the patch panicked)"
        ));
    }
}

fn patch_once(log: &Logger, base: usize) {
    if DONE.swap(true, Ordering::AcqRel) {
        return;
    }
    let started = Instant::now();
    match patch(base) {
        Ok((test, hevc)) => log.log(&format!(
            "{PLUGIN_ID}: received videos decode in software: no hardware decoder chain at \
             {MODULE}+{:#x} (decoder of {:#x} bytes; {} ms); {}. libdiscord.log names each \
             stream's decoder (\"Video decoder selected\")",
            test.branch - base,
            test.size,
            started.elapsed().as_millis(),
            if hevc {
                "this engine reads the direct HEVC switch"
            } else {
                "this engine does not name the direct HEVC switch, so H265 streams may still \
                 decode on the card"
            }
        )),
        Err(e) => log.log(&format!("{PLUGIN_ID}: off, videos decode as before ({e})")),
    }
}

/// Locates the test in the module at `base` and makes it always skip the hardware chain. Also says
/// whether the module names the direct HEVC switch.
fn patch(base: usize) -> Result<(ChainTest, bool), String> {
    // SAFETY: `base` is a module mapped in this process (the loader's notification, or
    // `GetModuleHandleW`); its first page holds the headers, and `SizeOfImage` bytes from the
    // base are mapped. Only sections are read, through the headers' own table.
    let image = unsafe {
        let len = crate::pe::Pe::image_size(std::slice::from_raw_parts(base as *const u8, 0x1000))
            .map_err(|e| e.to_string())?;
        std::slice::from_raw_parts(base as *const u8, len)
    };
    let pe = crate::pe::Pe::parse_mapped(image).map_err(|e| e.to_string())?;
    const EXECUTE: u32 = 0x2000_0000;
    const READ: u32 = 0x4000_0000;
    const WRITE: u32 = 0x8000_0000;
    // Code, and read-only data for the switch's name.
    let spans: Vec<Span<'_>> = pe
        .sections
        .iter()
        .filter(|s| s.characteristics & READ != 0)
        .filter(|s| s.characteristics & (EXECUTE | WRITE) != WRITE)
        .filter_map(|s| {
            Some(Span {
                addr: base + s.virtual_address as usize,
                bytes: pe.section_data(s)?,
                executable: s.characteristics & EXECUTE != 0,
            })
        })
        .collect();
    let test = video_decode::chain_test(&spans).map_err(|e| format!("not located: {e}"))?;
    let hevc = video_decode::names_direct_hevc(&spans);
    if !(base..base + image.len().saturating_sub(6)).contains(&test.branch) {
        return Err("the branch is outside the module".into());
    }
    // SAFETY: inside the mapped image (checked above); the engine has not run it yet (the DLL is
    // being mapped) or, when it was loaded before, runs it only when a video decoder is made.
    unsafe { always_skip(&test) }.map_err(|e| e.to_string())?;
    Ok((test, hevc))
}

/// Turns the `je` into `jmp; nop`, after checking it is the `je` that was read.
///
/// # Safety
/// `test.branch..test.branch + 6` must be mapped code of this process that no thread is
/// executing.
pub unsafe fn always_skip(test: &ChainTest) -> Result<(), PatchError> {
    let at = test.branch as *mut [u8; 6];
    // SAFETY: the caller's six bytes, readable as code.
    let now = unsafe { at.read_unaligned() };
    if now != test.original() {
        return Err(PatchError::Unexpected);
    }
    let mut old = 0;
    // SAFETY: changes the protection of the pages holding the caller's six bytes.
    if unsafe { VirtualProtect(at.cast(), 6, PAGE_EXECUTE_READWRITE, &mut old) } == 0 {
        return Err(PatchError::Protect);
    }
    // SAFETY: the bytes are writable now; the caller owns the write.
    unsafe { at.write_unaligned(test.always()) };
    let mut ignored = 0;
    // SAFETY: puts back the protection the pages had.
    unsafe { VirtualProtect(at.cast(), 6, old, &mut ignored) };
    // SAFETY: tells the processor that this process's code changed.
    unsafe { FlushInstructionCache(GetCurrentProcess(), at.cast(), 6) };
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READ, PAGE_READWRITE, VirtualAlloc,
    };

    /// A function that returns 1 when `ecx` is -2 (the `je` taken) and 2 otherwise, laid out as
    /// the engine's test: `cmp ecx, -2; je +6; mov eax, 2; ret; mov eax, 1; ret`.
    fn stand_in() -> (usize, ChainTest) {
        #[rustfmt::skip]
        let code: [u8; 21] = [
            0x83, 0xF9, 0xFE,                   // cmp ecx, -2
            0x0F, 0x84, 0x06, 0x00, 0x00, 0x00, // je +6
            0xB8, 0x02, 0x00, 0x00, 0x00,       // mov eax, 2
            0xC3,                               // ret
            0x90,                               // (pad)
            0xB8, 0x01, 0x00, 0x00, 0x00,       // mov eax, 1 (+ ret below)
        ];
        // SAFETY: a fresh page, written within its size, then made executable.
        let base = unsafe {
            let p = VirtualAlloc(
                std::ptr::null(),
                0x1000,
                MEM_COMMIT | MEM_RESERVE,
                PAGE_READWRITE,
            );
            assert!(!p.is_null());
            std::ptr::write_bytes(p.cast::<u8>(), 0xCC, 0x1000);
            std::ptr::copy_nonoverlapping(code.as_ptr(), p.cast::<u8>(), code.len());
            *p.cast::<u8>().add(code.len()) = 0xC3;
            let mut old = 0;
            assert_ne!(VirtualProtect(p, 0x1000, PAGE_EXECUTE_READ, &mut old), 0);
            p as usize
        };
        let test = ChainTest {
            branch: base + 3,
            target: base + 3 + 6 + 6,
            size: 0x310,
        };
        (base, test)
    }

    fn call(base: usize, tag: i32) -> i32 {
        // SAFETY: the stand-in is a complete function of this signature.
        let f: extern "win64" fn(i32) -> i32 = unsafe { std::mem::transmute(base) };
        f(tag)
    }

    #[test]
    fn the_chain_is_skipped_whatever_its_tag() {
        let (base, test) = stand_in();
        assert_eq!(call(base, -2), 1);
        assert_eq!(call(base, 0), 2);
        // SAFETY: the stand-in page; no other thread runs it.
        unsafe { always_skip(&test) }.unwrap();
        assert_eq!(call(base, -2), 1);
        assert_eq!(call(base, 0), 1);
    }

    #[test]
    fn the_hevc_switch_is_set_only_when_unset() {
        let name = "PHOECORD_TEST_DIRECT_HEVC_SWITCH";
        // SAFETY: a name no other test reads or writes.
        unsafe { std::env::remove_var(name) };
        assert_eq!(set_direct_hevc_off(name), DirectHevc::TurnedOff);
        assert_eq!(std::env::var(name).as_deref(), Ok("0"));
        // SAFETY: as above.
        unsafe { std::env::set_var(name, "1") };
        assert_eq!(set_direct_hevc_off(name), DirectHevc::Kept("1".into()));
        assert_eq!(std::env::var(name).as_deref(), Ok("1"));
        let long = "x".repeat(200);
        // SAFETY: as above.
        unsafe { std::env::set_var(name, &long) };
        assert_eq!(set_direct_hevc_off(name), DirectHevc::Kept(long));
        // SAFETY: as above.
        unsafe { std::env::remove_var(name) };
    }

    #[test]
    fn other_bytes_are_left_alone() {
        let (base, test) = stand_in();
        // SAFETY: as above.
        unsafe { always_skip(&test) }.unwrap();
        // The second time the bytes are the jump already.
        assert_eq!(
            // SAFETY: as above.
            unsafe { always_skip(&test) },
            Err(PatchError::Unexpected)
        );
        assert_eq!(call(base, 0), 1);
    }

    /// The real engine library, mapped without running it: `PHOECORD_MEDIA_DLL` names it
    /// (`...\phoenix-2.0.102170\discord_media_core.dll`).
    #[test]
    #[ignore = "needs PHOECORD_MEDIA_DLL"]
    fn the_real_engine_library_is_patched() {
        use windows_sys::Win32::System::LibraryLoader::{
            DONT_RESOLVE_DLL_REFERENCES, LoadLibraryExW,
        };
        let path = std::env::var("PHOECORD_MEDIA_DLL").expect("PHOECORD_MEDIA_DLL");
        let name = wide(&path);
        // SAFETY: maps the DLL as an image without resolving imports or calling `DllMain`.
        let module = unsafe {
            LoadLibraryExW(
                name.as_ptr(),
                std::ptr::null_mut(),
                DONT_RESOLVE_DLL_REFERENCES,
            )
        };
        assert!(!module.is_null(), "{path} not loaded");
        let (test, hevc) = patch(module as usize).unwrap();
        assert!(hevc, "no direct HEVC switch in {path}");
        // SAFETY: the mapped image; nothing runs it.
        let now = unsafe { (test.branch as *const [u8; 6]).read_unaligned() };
        assert_eq!(now, test.always());
        // A second patch finds the branch already changed.
        assert!(patch(module as usize).is_err());
    }
}

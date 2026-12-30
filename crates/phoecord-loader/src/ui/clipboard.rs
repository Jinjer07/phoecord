//! The Windows clipboard, for the texts plugins' menu entries copy (task 2.4.14: CopyUserURLs,
//! BetterRoleContext), the paste into the client's message box (GifPaste; QuickMention,
//! P.42), and a look at what a paste would insert (NoMaskedUrlPaste, P.37). `user32` is already imported by the loader; nothing is loaded for it.

/// Puts `text` on the clipboard as Unicode text. `false` when the clipboard is held by another
/// window or the copy failed (on macOS and Linux: when no clipboard tool could take it).
pub fn copy_text(text: &str) -> bool {
    #[cfg(windows)]
    {
        windows::copy(text)
    }
    // macOS (P.89): `pbcopy` reads the text on its input and puts it on the general pasteboard.
    #[cfg(target_os = "macos")]
    {
        piped("pbcopy", &[], &[], text)
    }
    // Linux: the desktop's clipboard tool, which reads the text on its input and keeps serving it
    // from a process of its own: `wl-copy` on Wayland, else `xclip` or `xsel` on X11.
    #[cfg(target_os = "linux")]
    {
        let session = desktop_env();
        let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some()
            || session.iter().any(|(name, _)| name == "WAYLAND_DISPLAY");
        (wayland && piped("wl-copy", &[], &session, text))
            || piped("xclip", &["-selection", "clipboard"], &session, text)
            || piped("xsel", &["--clipboard", "--input"], &session, text)
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        let _ = text;
        false
    }
}

/// [`copy_text`] on a thread of its own, for a click on the client's UI thread: another program
/// may hold the clipboard, and the tries wait for it. Of two copies the later one stays. `true`
/// once the thread is started.
pub fn copy_later(text: &str) -> bool {
    static ORDER: Order = Order::new();
    let (turn, text) = (ORDER.take(), text.to_owned());
    std::thread::Builder::new()
        .name("phoecord-copy".into())
        .spawn(move || {
            ORDER.run(turn, || copy_text(&text));
        })
        .is_ok()
}

/// Which of the copies under way is the last one asked for.
struct Order {
    asked: AtomicU32,
    running: std::sync::Mutex<()>,
}

impl Order {
    const fn new() -> Order {
        Order {
            asked: AtomicU32::new(0),
            running: std::sync::Mutex::new(()),
        }
    }

    fn take(&self) -> u32 {
        self.asked.fetch_add(1, Ordering::Relaxed).wrapping_add(1)
    }

    /// Runs `copy`, one at a time, unless a later one was asked for meanwhile.
    fn run(&self, turn: u32, copy: impl FnOnce() -> bool) -> bool {
        let _one = self
            .running
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.asked.load(Ordering::Relaxed) == turn && copy()
    }
}

/// Hands `text` to `program`'s input, with `env` over this process's environment; `false` when it
/// could not be run or failed.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn piped(program: &str, args: &[&str], env: &[(String, String)], text: &str) -> bool {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let Ok(mut child) = Command::new(program)
        .args(args)
        .envs(env.iter().map(|(name, value)| (name, value)))
        .env("LANG", "en_US.UTF-8")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    let wrote = child
        .stdin
        .take()
        .is_some_and(|mut stdin| stdin.write_all(text.as_bytes()).is_ok());
    child.wait().is_ok_and(|s| s.success()) && wrote
}

use std::sync::atomic::{AtomicU32, Ordering};

/// The client's process id when the plugins run in another process (the proxy transport: the
/// loader's `hello` carries it); 0 while unknown or in an in-process launch.
static CLIENT_PID: AtomicU32 = AtomicU32::new(0);

/// Tells [`paste_text`] which process is the client, for a process that does not host it
/// (`phoecord.exe` on the proxy transport): a window of that process in front counts as the
/// client's, as one of this process does.
pub fn set_client_pid(pid: u32) {
    CLIENT_PID.store(pid, Ordering::Relaxed);
}

/// The client a paste is for: the one whose click is handled now, else the one of the last
/// `hello` (two clients may share the proxy).
#[cfg(any(windows, target_os = "linux", test))]
fn paste_client() -> u32 {
    crate::ipc::served_client().unwrap_or_else(|| CLIENT_PID.load(Ordering::Relaxed))
}

/// The variables a desktop program finds the user's session by, and `PATH` and `XDG_DATA_DIRS`
/// for where the session's programs and their menu entries are.
#[cfg(any(target_os = "linux", test))]
const DESKTOP_VARS: [&str; 13] = [
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "XAUTHORITY",
    "XDG_SESSION_TYPE",
    "XDG_CURRENT_DESKTOP",
    "XDG_SESSION_DESKTOP",
    "DESKTOP_SESSION",
    "KDE_FULL_SESSION",
    "KDE_SESSION_VERSION",
    "XDG_DATA_DIRS",
    "DBUS_SESSION_BUS_ADDRESS",
    "BROWSER",
    "PATH",
];

/// What [`DESKTOP_VARS`] are in `environ`, the bytes of a `/proc/<pid>/environ`.
#[cfg(any(target_os = "linux", test))]
fn desktop_vars(environ: &[u8]) -> Vec<(String, String)> {
    environ
        .split(|&b| b == 0)
        .filter_map(|entry| std::str::from_utf8(entry).ok()?.split_once('='))
        .filter(|(name, value)| DESKTOP_VARS.contains(name) && !value.is_empty())
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .collect()
}

/// What a program started for the user (the browser, the clipboard tool) needs over this
/// process's environment. The proxy that starts at sign-in is a systemd user service, started
/// before the desktop is: it has no display, and no such program would run. The client it serves
/// has one, so its session's variables are taken. Empty when this process has a display itself
/// (`phoecord launch`, the client), or no client is known.
#[cfg(target_os = "linux")]
pub(crate) fn desktop_env() -> Vec<(String, String)> {
    let set = |name: &str| std::env::var_os(name).is_some_and(|v| !v.is_empty());
    if set("DISPLAY") || set("WAYLAND_DISPLAY") {
        return Vec::new();
    }
    client_desktop(paste_client())
}

/// [`desktop_vars`] of the process `client`; none for 0 or a process that is gone.
#[cfg(target_os = "linux")]
fn client_desktop(client: u32) -> Vec<(String, String)> {
    if client == 0 {
        return Vec::new();
    }
    std::fs::read(format!("/proc/{client}/environ"))
        .map(|environ| desktop_vars(&environ))
        .unwrap_or_default()
}

/// Whether a window owned by process `owner` is the client's: this process's own (an in-process
/// launch) or the client process the loader named ([`set_client_pid`]).
pub fn is_client_window(owner: u32, own: u32, client: u32) -> bool {
    owner != 0 && (owner == own || (client != 0 && owner == client))
}

/// Puts `text` in the client's message box: on the clipboard, then Ctrl+V to the client after
/// [`SETTLE`], once a menu or picker that had the keyboard has closed. Only while the client is in
/// front (a window of this process, or of the client's process on the proxy transport): `false` otherwise, before anything
/// is copied, and when the copy failed. The text stays on the clipboard. On macOS inside the client
/// only, with Cmd+V ([`crate::macos::keys`]); on Linux always `false`.
pub fn paste_text(text: &str) -> bool {
    #[cfg(windows)]
    {
        let client = paste_client();
        windows::ours(client) && windows::copy(text) && windows::paste_later(client)
    }
    #[cfg(target_os = "macos")]
    {
        use crate::macos::keys;
        std::ffi::CString::new(text).is_ok_and(|text| keys::copy(&text))
            && keys::press_later(&keys::PASTE, SETTLE)
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = text;
        false
    }
}

/// The clipboard's text, when it holds Unicode text of at most `max` UTF-16 units; `None` when it
/// holds none, more than that, or is held by another window. One try, no wait: it is called on
/// the client's UI thread. Elsewhere than on Windows, always `None`.
pub fn read_text(max: usize) -> Option<String> {
    #[cfg(windows)]
    {
        windows::read(max)
    }
    #[cfg(target_os = "macos")]
    {
        crate::macos::keys::text(max)
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = max;
        None
    }
}

/// What a paste of files would bring (AddAttachments' paste into the edit box, P.26): the paths of
/// copied files, or a picture as PNG bytes or as a device-independent bitmap.
#[derive(Debug, PartialEq, Eq)]
pub enum Clip {
    Paths(Vec<std::path::PathBuf>),
    Png(Vec<u8>),
    Dib(Vec<u8>),
}

/// Whether the clipboard holds files or a picture and no text: a paste that the client's text
/// editor would take nothing from. Text with a picture (a spreadsheet's copy) is text. Windows
/// only; the clipboard is not opened.
pub fn holds_files_only() -> bool {
    #[cfg(windows)]
    {
        windows::holds_files_only()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// The files or picture on the clipboard, when [`holds_files_only`]; `None` when it holds other
/// things or cannot be opened. A picture larger than `max` bytes is `None` too.
pub fn files(max: usize) -> Option<Clip> {
    #[cfg(windows)]
    {
        windows::files(max)
    }
    #[cfg(not(windows))]
    {
        let _ = max;
        None
    }
}

/// Whether a window of the client is in front (see [`paste_text`]). Elsewhere than on Windows,
/// always `false`.
pub fn client_in_front() -> bool {
    #[cfg(windows)]
    {
        windows::ours(paste_client())
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// How long [`paste_text`] waits before Ctrl+V: a menu or the GIF picker has closed and given the
/// message box the keyboard back by then.
pub const SETTLE: std::time::Duration = std::time::Duration::from_millis(150);

#[cfg(windows)]
mod windows {
    use super::Clip;
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VK_CONTROL,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowThreadProcessId,
    };

    const V: u16 = 0x56;

    /// Whether the window in front belongs to this process or to the process `client`.
    pub fn ours(client: u32) -> bool {
        let mut owner = 0;
        // SAFETY: both calls only read; `owner` outlives the second.
        let own = unsafe {
            GetWindowThreadProcessId(GetForegroundWindow(), &mut owner);
            GetCurrentProcessId()
        };
        super::is_client_window(owner, own, client)
    }

    fn key(vk: u16, flags: u32) -> INPUT {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: 0,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        }
    }

    /// Ctrl+V after [`super::SETTLE`] on a thread of its own, only if a window of this process or
    /// of `client` is still in front then. `true` once the thread is started.
    pub fn paste_later(client: u32) -> bool {
        std::thread::Builder::new()
            .name("phoecord-paste".into())
            .spawn(move || {
                std::thread::sleep(super::SETTLE);
                if !ours(client) {
                    return;
                }
                let keys = [
                    key(VK_CONTROL, 0),
                    key(V, 0),
                    key(V, KEYEVENTF_KEYUP),
                    key(VK_CONTROL, KEYEVENTF_KEYUP),
                ];
                // SAFETY: four initialised keyboard inputs of the size given.
                unsafe {
                    SendInput(keys.len() as u32, keys.as_ptr(), size_of::<INPUT>() as i32);
                }
            })
            .is_ok()
    }

    use windows_sys::Win32::Foundation::{GlobalFree, HANDLE};
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable,
        OpenClipboard, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{
        GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
    };

    /// `CF_UNICODETEXT`.
    const UNICODE_TEXT: u32 = 13;
    /// How many times [`copy`] tries to open the clipboard, and the pause between tries.
    const OPEN_ATTEMPTS: u32 = 10;
    const OPEN_PAUSE: std::time::Duration = std::time::Duration::from_millis(15);

    pub fn read(max: usize) -> Option<String> {
        // SAFETY: the clipboard is opened without an owner window and closed on every path; the
        // block it returns stays the clipboard's, is read only while locked and within its size,
        // and is unlocked before the clipboard is closed.
        unsafe {
            if IsClipboardFormatAvailable(UNICODE_TEXT) == 0
                || OpenClipboard(std::ptr::null_mut()) == 0
            {
                return None;
            }
            let text = 'read: {
                let block = GetClipboardData(UNICODE_TEXT);
                if block.is_null() {
                    break 'read None;
                }
                let at = GlobalLock(block as _) as *const u16;
                if at.is_null() {
                    break 'read None;
                }
                let units = GlobalSize(block as _) / 2;
                let wide = std::slice::from_raw_parts(at, units);
                let len = wide.iter().position(|&u| u == 0).unwrap_or(units);
                let text = (len <= max).then(|| String::from_utf16(&wide[..len]).ok());
                GlobalUnlock(block as _);
                text.flatten()
            };
            CloseClipboard();
            text
        }
    }

    /// `CF_HDROP`, `CF_DIB` and `CF_DIBV5`.
    const HDROP: u32 = 15;
    const DIB: u32 = 8;
    const DIBV5: u32 = 17;

    /// The registered format browsers and the Snipping Tool put a PNG under.
    fn png_format() -> u32 {
        use windows_sys::Win32::System::DataExchange::RegisterClipboardFormatW;
        let name: Vec<u16> = "PNG".encode_utf16().chain([0]).collect();
        // SAFETY: a NUL-terminated name; registering an existing name returns its id.
        unsafe { RegisterClipboardFormatW(name.as_ptr()) }
    }

    pub fn holds_files_only() -> bool {
        // SAFETY: only asks which formats there are.
        unsafe {
            IsClipboardFormatAvailable(UNICODE_TEXT) == 0
                && (IsClipboardFormatAvailable(HDROP) != 0
                    || IsClipboardFormatAvailable(png_format()) != 0
                    || IsClipboardFormatAvailable(DIBV5) != 0
                    || IsClipboardFormatAvailable(DIB) != 0)
        }
    }

    /// The bytes of the clipboard's block of `format`, at most `max`. The clipboard is open.
    ///
    /// # Safety
    /// The caller has the clipboard open.
    unsafe fn block(format: u32, max: usize) -> Option<Vec<u8>> {
        // SAFETY: the caller's contract; the block stays the clipboard's, is read only while
        // locked and within its size.
        unsafe {
            let block = GetClipboardData(format);
            if block.is_null() {
                return None;
            }
            let at = GlobalLock(block as _) as *const u8;
            if at.is_null() {
                return None;
            }
            let len = GlobalSize(block as _);
            let bytes = (len <= max).then(|| std::slice::from_raw_parts(at, len).to_vec());
            GlobalUnlock(block as _);
            bytes
        }
    }

    /// The paths of a `CF_HDROP` block. The clipboard is open.
    ///
    /// # Safety
    /// The caller has the clipboard open.
    unsafe fn paths() -> Option<Vec<std::path::PathBuf>> {
        use std::os::windows::ffi::OsStringExt;
        use windows_sys::Win32::UI::Shell::{DragQueryFileW, HDROP as Drop};
        // SAFETY: the caller's contract; the drop handle stays the clipboard's and is only read.
        unsafe {
            let drop = GetClipboardData(HDROP) as Drop;
            if drop.is_null() {
                return None;
            }
            let count = DragQueryFileW(drop, u32::MAX, std::ptr::null_mut(), 0);
            let mut paths = Vec::new();
            for i in 0..count.min(64) {
                let len = DragQueryFileW(drop, i, std::ptr::null_mut(), 0) as usize;
                let mut wide = vec![0u16; len + 1];
                let got = DragQueryFileW(drop, i, wide.as_mut_ptr(), wide.len() as u32) as usize;
                wide.truncate(got.min(len));
                paths.push(std::path::PathBuf::from(std::ffi::OsString::from_wide(
                    &wide,
                )));
            }
            Some(paths)
        }
    }

    pub fn files(max: usize) -> Option<Clip> {
        if !holds_files_only() {
            return None;
        }
        // SAFETY: opened without an owner window and closed on every path below.
        let mut opened = false;
        for attempt in 0..OPEN_ATTEMPTS {
            if unsafe { OpenClipboard(std::ptr::null_mut()) } != 0 {
                opened = true;
                break;
            }
            if attempt + 1 < OPEN_ATTEMPTS {
                std::thread::sleep(OPEN_PAUSE);
            }
        }
        if !opened {
            return None;
        }
        // SAFETY: the clipboard is open until `CloseClipboard`.
        let clip = unsafe {
            if IsClipboardFormatAvailable(HDROP) != 0 {
                paths().map(Clip::Paths)
            } else if IsClipboardFormatAvailable(png_format()) != 0 {
                block(png_format(), max).map(Clip::Png)
            } else if IsClipboardFormatAvailable(DIBV5) != 0 {
                block(DIBV5, max).map(Clip::Dib)
            } else {
                block(DIB, max).map(Clip::Dib)
            }
        };
        // SAFETY: opened above.
        unsafe { CloseClipboard() };
        clip
    }

    pub fn copy(text: &str) -> bool {
        let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
        let bytes = wide.len() * 2;
        // SAFETY: the clipboard is opened without an owner window and closed on every path; the
        // block is allocated, filled within its `bytes` and unlocked before it is handed over, and
        // freed only when the clipboard did not take it.
        unsafe {
            // Another program (a clipboard manager, the client itself) may hold the clipboard for
            // a moment, most often right after it changed: try again a few times before giving up.
            let mut opened = false;
            for attempt in 0..OPEN_ATTEMPTS {
                if OpenClipboard(std::ptr::null_mut()) != 0 {
                    opened = true;
                    break;
                }
                if attempt + 1 < OPEN_ATTEMPTS {
                    std::thread::sleep(OPEN_PAUSE);
                }
            }
            if !opened {
                return false;
            }
            let done = 'copy: {
                if EmptyClipboard() == 0 {
                    break 'copy false;
                }
                let block = GlobalAlloc(GMEM_MOVEABLE, bytes);
                if block.is_null() {
                    break 'copy false;
                }
                let at = GlobalLock(block) as *mut u16;
                if at.is_null() {
                    GlobalFree(block);
                    break 'copy false;
                }
                std::ptr::copy_nonoverlapping(wide.as_ptr(), at, wide.len());
                GlobalUnlock(block);
                if SetClipboardData(UNICODE_TEXT, block as HANDLE).is_null() {
                    GlobalFree(block);
                    break 'copy false;
                }
                true
            };
            CloseClipboard();
            done
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The first copy's thread may run after the second's: it must not put its text over it.
    #[test]
    fn an_earlier_copy_does_not_replace_a_later_one() {
        let order = Order::new();
        let (first, second) = (order.take(), order.take());
        assert!(order.run(second, || true));
        assert!(!order.run(first, || panic!("the earlier text")));
    }

    #[test]
    fn the_client_in_front_is_ours_in_process_and_on_the_proxy() {
        // In process: the client is this process.
        assert!(is_client_window(10, 10, 0));
        // Proxy transport: the client is the process the loader named.
        assert!(is_client_window(20, 10, 20));
        // Another program in front is never ours; nor is no window at all.
        assert!(!is_client_window(30, 10, 20));
        assert!(!is_client_window(30, 10, 0));
        assert!(!is_client_window(0, 10, 0));
    }

    #[test]
    fn the_session_is_read_from_the_client_s_environment() {
        let environ = b"HOME=/home/u\0DISPLAY=:0\0WAYLAND_DISPLAY=\0LD_PRELOAD=/x.so\0\
            HTTPS_PROXY=http://127.0.0.1:1\0XAUTHORITY=/run/user/1000/a=b\0junk\0";
        let pair = |n: &str, v: &str| (n.to_owned(), v.to_owned());
        assert_eq!(
            desktop_vars(environ),
            [
                pair("DISPLAY", ":0"),
                pair("XAUTHORITY", "/run/user/1000/a=b")
            ]
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_running_client_lends_its_display() {
        let mut client = std::process::Command::new("sleep")
            .arg("30")
            .env("DISPLAY", ":77")
            .spawn()
            .unwrap();
        // `environ` is the child's own once it runs the program.
        let mut got = Vec::new();
        for _ in 0..100 {
            got = client_desktop(client.id());
            if got.iter().any(|(n, v)| n == "DISPLAY" && v == ":77") {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let _ = client.kill();
        let _ = client.wait();
        assert!(
            got.iter().any(|(n, v)| n == "DISPLAY" && v == ":77"),
            "{got:?}"
        );
        assert!(client_desktop(0).is_empty());
    }

    #[test]
    fn a_paste_goes_to_the_client_whose_click_is_handled() {
        set_client_pid(20);
        assert_eq!(paste_client(), 20, "no click: the client of the last hello");
        assert_eq!(crate::ipc::serving(Some(30), paste_client), 30);
        // A client the system did not name.
        assert_eq!(crate::ipc::serving(None, paste_client), 20);
        assert_eq!(paste_client(), 20);
        set_client_pid(0);
    }
}

//! The Windows clipboard, for the texts plugins' menu entries copy (task 2.4.14: CopyUserURLs,
//! BetterRoleContext). `user32` is already imported by the loader; nothing is loaded for it.

/// Puts `text` on the clipboard as Unicode text. `false` when the clipboard is held by another
/// window or the copy failed; elsewhere than on Windows, always `false`.
pub fn copy_text(text: &str) -> bool {
    #[cfg(windows)]
    {
        windows::copy(text)
    }
    #[cfg(not(windows))]
    {
        let _ = text;
        false
    }
}

#[cfg(windows)]
mod windows {
    use windows_sys::Win32::Foundation::{GlobalFree, HANDLE};
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{
        GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock,
    };

    /// `CF_UNICODETEXT`.
    const UNICODE_TEXT: u32 = 13;

    pub fn copy(text: &str) -> bool {
        let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
        let bytes = wide.len() * 2;
        // SAFETY: the clipboard is opened without an owner window and closed on every path; the
        // block is allocated, filled within its `bytes` and unlocked before it is handed over, and
        // freed only when the clipboard did not take it.
        unsafe {
            if OpenClipboard(std::ptr::null_mut()) == 0 {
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

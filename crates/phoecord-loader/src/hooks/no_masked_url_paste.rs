//! NoMaskedUrlPaste (P.37): a link pasted over selected text in the message box goes in as the
//! plain link, not as a masked link `[selected text](link)`.
//!
//! Ported from Vencord `src/plugins/noMaskedUrlPaste/index.ts` (GPL-3.0-or-later, Copyright (c)
//! 2023 Vendicated and contributors; author CatNoir), which turns off the composer's "selection
//! is expanded" branch of its paste handler, so a pasted link replaces the selection as any
//! paste does.
//!
//! Phoenix's paste handler has no locator here, so nothing in it is patched. The same result is
//! reached from outside, with the client's own keys: at the paste key (Ctrl+V or Shift+Insert)
//! in a message box with text selected, while the clipboard holds a link ([`clears`]), the
//! selection is first deleted with the editor's Backspace, sent through the client's key
//! dispatch as ComposerSelect sends its keys ([`crate::hooks::line_select`]), and the paste key
//! then goes on to the client with nothing selected. The editor applies a key at once (the
//! caret ComposerSelect reads between two of its keys has already moved), so the paste sees an
//! empty selection and pastes the link as typed text. Undo takes two steps (the paste, then the
//! deleted text) instead of one.
//!
//! The hooks are CtrlEnterSend's ([`crate::hooks::ctrl_enter`]): its key dispatcher, focus
//! observer and the message box's render tell which editor is a message box; the selection is
//! read from the editor's state with the `text_selection` offsets. Anything that does not check
//! out (no focus, not a message box, the selection unread, a key-down that cannot be copied,
//! the clipboard held elsewhere) leaves the key to the client untouched, and `loader.log` says
//! why (a few lines of each kind). Not run on Phoenix yet: whether Phoenix's composer masks a
//! link pasted over a selection at all, and which keys paste there, are checked live (2.5.1).
//! The client's own context-menu "Paste", if it has one, is not covered.
//!
//! On macOS (#1657) the key is Cmd+V and no key-down of ours goes through the dispatcher: the
//! client's one is taken, and Backspace and Cmd+V are posted to the client as typed keys
//! (`macos::keys`). That second Cmd+V always goes on to the client ([`Unmask`]).
//!
//! `[plugins.no_masked_url_paste]`, read once when the loader starts.

use crate::hooks::ctrl_enter::KeyRead;
use crate::hooks::line_select::Selection;

/// The plugin's table in `config.toml`.
pub const ID: &str = "no_masked_url_paste";

/// The longest clipboard text read, in UTF-16 units: longer than any link worth masking.
pub const CLIPBOARD_MAX: usize = 4096;

/// The key that deletes the selection: GPUI's name for Backspace.
pub const DELETE_KEY: &str = "backspace";

/// Whether `key` is a paste key of the editor: Ctrl+V or Shift+Insert, nothing else held.
pub fn is_paste_key(key: &KeyRead) -> bool {
    if key.alt != 0 || key.platform != 0 {
        return false;
    }
    match key.name.as_slice() {
        b"v" => key.control == 1 && key.shift == 0,
        b"insert" => key.control == 0 && key.shift == 1,
        _ => false,
    }
}

/// Whether `text` is what a paste masks: one `http(s)://` link with a host, nothing else around
/// it but blanks.
pub fn is_link(text: &str) -> bool {
    let text = text.trim();
    if text.is_empty() || text.chars().any(char::is_whitespace) {
        return false;
    }
    let lower = text.get(..8).unwrap_or(text).to_ascii_lowercase();
    let rest = if lower.starts_with("https://") {
        &text[8..]
    } else if lower.starts_with("http://") {
        &text[7..]
    } else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    // A host, not `https://` alone or `https:///x`; userinfo and a port are allowed.
    let host = host.rsplit('@').next().unwrap_or("");
    let name = host.split(':').next().unwrap_or("");
    !name.is_empty()
}

/// Whether the paste key, with `selection` in the message box and `clipboard` on the clipboard,
/// would paste a masked link, so the selection is deleted first.
pub fn clears(selection: &Selection, clipboard: Option<&str>) -> bool {
    selection.start < selection.end && clipboard.is_some_and(is_link)
}

/// Whether `key` is macOS's paste key: Cmd+V, nothing else held.
pub fn is_mac_paste_key(key: &KeyRead) -> bool {
    key.name == b"v" && (key.control, key.alt, key.shift, key.platform) == (0, 0, 0, 1)
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub use mac::Unmask;

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod mac {
    use super::{CLIPBOARD_MAX, ID, clears};
    use crate::hooks::abi::Memory;
    use crate::hooks::guard::LogFn;
    use crate::hooks::input_handler::{Slot, entity_slot, text_at};
    use crate::hooks::line_select::Selection;
    use phoecord_sigs::locate::text_selection::TextSelection;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

    /// How many pastes are told in the log.
    const LINES: u32 = 5;

    /// What the loader found for the plugin on macOS.
    pub struct Unmask {
        /// Where the editor's state keeps its selection, and its text's pointer and length.
        layout: TextSelection,
        text: usize,
        log: LogFn,
        /// The next paste key is ours and goes on as it is: should the Backspace not have deleted
        /// the selection, the keys would be sent for ever else.
        sent: AtomicBool,
        told: AtomicU32,
    }

    impl Unmask {
        pub fn new(layout: TextSelection, text: usize, log: LogFn) -> Unmask {
            Unmask {
                layout,
                text,
                log,
                sent: AtomicBool::new(false),
                told: AtomicU32::new(0),
            }
        }

        fn tell(&self, line: &str) {
            if self.told.fetch_add(1, Ordering::Relaxed) < LINES {
                (self.log)(&format!("{ID}: {line}"));
            }
        }

        /// The selection of the message box `entity`, when it fits its text.
        fn selection(&self, mem: &dyn Memory, app: usize, entity: u64) -> Option<Selection> {
            let Slot::Live { state, .. } = entity_slot(mem, app, usize::try_from(entity).ok()?)
            else {
                return None;
            };
            let text = text_at(mem, state.checked_add(self.text)?).ok()?;
            let mut reversed = [0u8];
            if !mem.read(state + self.layout.reversed, &mut reversed) || reversed[0] > 1 {
                return None;
            }
            let selection = Selection {
                start: mem.word(state + self.layout.start)?,
                end: mem.word(state + self.layout.end)?,
                reversed: reversed[0] == 1,
            };
            selection.fits(&text).then_some(selection)
        }

        /// Whether the paste key in the message box `entity` is taken: a link would go over
        /// selected text. `press` then sends Backspace and the paste key, and says whether it
        /// could.
        pub fn takes(
            &self,
            mem: &dyn Memory,
            app: usize,
            entity: u64,
            clipboard: impl FnOnce(usize) -> Option<String>,
            press: impl FnOnce() -> bool,
        ) -> bool {
            if self.sent.swap(false, Ordering::AcqRel) {
                return false;
            }
            let Some(selection) = self.selection(mem, app, entity) else {
                self.tell("the selection was not read; the paste is left to the client");
                return false;
            };
            // The clipboard is read only over a selection.
            if selection.start == selection.end
                || !clears(&selection, clipboard(CLIPBOARD_MAX).as_deref())
            {
                return false;
            }
            if !press() {
                return false;
            }
            self.sent.store(true, Ordering::Release);
            self.tell("a link over selected text: Backspace and Cmd+V sent instead");
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(name: &str, control: u8, alt: u8, shift: u8, platform: u8) -> KeyRead {
        KeyRead {
            name: name.as_bytes().to_vec(),
            control,
            alt,
            shift,
            platform,
        }
    }

    #[test]
    fn ctrl_v_and_shift_insert_are_the_paste_keys() {
        assert!(is_paste_key(&key("v", 1, 0, 0, 0)));
        assert!(is_paste_key(&key("insert", 0, 0, 1, 0)));
    }

    #[test]
    fn other_keys_and_other_modifiers_are_not() {
        assert!(!is_paste_key(&key("v", 0, 0, 0, 0)), "a typed v");
        assert!(
            !is_paste_key(&key("v", 1, 0, 1, 0)),
            "Ctrl+Shift+V may be bound to nothing: the selection would just go"
        );
        assert!(!is_paste_key(&key("v", 1, 1, 0, 0)));
        assert!(!is_paste_key(&key("v", 1, 0, 0, 1)));
        assert!(
            !is_paste_key(&key("insert", 1, 0, 0, 0)),
            "Ctrl+Insert copies"
        );
        assert!(!is_paste_key(&key("insert", 0, 0, 0, 0)));
        assert!(!is_paste_key(&key("c", 1, 0, 0, 0)));
    }

    #[test]
    fn cmd_v_alone_pastes_on_a_mac() {
        assert!(is_mac_paste_key(&key("v", 0, 0, 0, 1)));
        assert!(!is_mac_paste_key(&key("v", 1, 0, 0, 0)));
        assert!(!is_mac_paste_key(&key("v", 0, 0, 1, 1)));
        assert!(!is_mac_paste_key(&key("c", 0, 0, 0, 1)));
    }

    #[test]
    fn a_web_link_is_a_link() {
        assert!(is_link("https://example.com"));
        assert!(is_link("http://example.com/a?b=c#d"));
        assert!(is_link("  https://example.com/path\n"), "blanks around it");
        assert!(is_link("HTTPS://Example.com"));
        assert!(is_link("https://user@example.com:8080/x"));
    }

    #[test]
    fn anything_else_is_not() {
        assert!(!is_link(""));
        assert!(!is_link("hello"));
        assert!(!is_link("example.com"));
        assert!(!is_link("https://"));
        assert!(!is_link("https:///path"));
        assert!(!is_link("ftp://example.com"));
        assert!(!is_link("javascript:alert(1)"));
        assert!(!is_link("see https://example.com"), "text around the link");
        assert!(!is_link("https://a.com https://b.com"));
        assert!(!is_link("htt"));
        assert!(!is_link("ö"), "a short non-ASCII text");
        assert!(!is_link("httpsé://x"));
    }

    fn sel(start: usize, end: usize) -> Selection {
        Selection {
            start,
            end,
            reversed: false,
        }
    }

    #[test]
    fn the_selection_goes_only_for_a_link_over_selected_text() {
        assert!(clears(&sel(0, 5), Some("https://example.com")));
        assert!(
            clears(
                &Selection {
                    reversed: true,
                    ..sel(2, 4)
                },
                Some("https://example.com")
            ),
            "selected backwards"
        );
        assert!(!clears(&sel(3, 3), Some("https://example.com")), "a caret");
        assert!(!clears(&sel(0, 5), Some("plain text")));
        assert!(!clears(&sel(0, 5), None), "no text on the clipboard");
    }
}

#[cfg(all(test, target_os = "macos", target_arch = "aarch64"))]
mod mac_tests {
    use super::*;
    use crate::hooks::abi::Memory;
    use phoecord_sigs::locate::text_selection::TextSelection;
    use std::cell::Cell;
    use std::sync::Arc;

    const LINK: &str = "https://example.com";
    const LAYOUT: TextSelection = TextSelection {
        start: 0x80,
        end: 0x88,
        reversed: 0x90,
    };

    /// Reads the test's own buffers.
    struct Own;

    impl Memory for Own {
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            // SAFETY: the test reads only its own buffers, or a low address, which is refused.
            addr >= 0x1_0000 && {
                unsafe {
                    std::ptr::copy_nonoverlapping(addr as *const u8, buf.as_mut_ptr(), buf.len())
                };
                true
            }
        }
    }

    #[test]
    fn the_paste_key_is_taken_once_over_selected_text() {
        let text = "some words";
        // The editor's state, its slot in the entity map (index 0, version 1), and the app.
        let mut state = [0usize; 0x20];
        state[0x58 / 8] = text.as_ptr() as usize;
        state[0x58 / 8 + 1] = text.len();
        let state = Cell::new(state);
        let slots = [1usize << 32, state.as_ptr() as usize, 0x1000];
        let mut app = [0usize; 8];
        app[6] = slots.as_ptr() as usize;
        app[7] = 1;
        let select = |start: usize, end: usize| {
            let mut now = state.get();
            now[LAYOUT.start / 8] = start;
            now[LAYOUT.end / 8] = end;
            state.set(now);
        };
        let unmask = Unmask::new(LAYOUT, 0x58, Arc::new(|_: &str| {}));
        let (read, pressed) = (Cell::new(0), Cell::new(0));
        let paste = |entity: u64, clipboard: &str, presses: bool| {
            unmask.takes(
                &Own,
                app.as_ptr() as usize,
                entity,
                |_| {
                    read.set(read.get() + 1);
                    Some(clipboard.to_owned())
                },
                || {
                    pressed.set(pressed.get() + 1);
                    presses
                },
            )
        };
        // A caret: the clipboard is not even read.
        select(4, 4);
        assert!(!paste(1, LINK, true));
        assert_eq!((read.get(), pressed.get()), (0, 0));
        select(0, 4);
        assert!(!paste(1, "words", true), "no link");
        assert!(!paste(1, LINK, false), "the keys could not be sent");
        assert!(!paste(2, LINK, true), "an entity that is gone");
        assert_eq!(pressed.get(), 1);
        assert!(paste(1, LINK, true));
        // The posted paste key goes on, even if the selection is still there; the next is taken.
        assert!(!paste(1, LINK, true));
        assert!(paste(1, LINK, true));
        assert_eq!(pressed.get(), 3);
        // A selection that does not fit the text is not believed.
        assert!(!paste(1, LINK, true));
        select(0, 40);
        assert!(!paste(1, LINK, true));
    }
}

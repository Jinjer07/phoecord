//! Client behaviour patches (task 2.3.20): AlwaysTrust and NoUnblockToJump. ShowAllMessageButtons,
//! the third of the task, is a switch of [`super::tweaks`].
//!
//! # NoUnblockToJump
//!
//! (Vencord: NoUnblockToJump, by Rini, GPL-3.0-or-later.) Search, pins, the history pane, the
//! inbox and the official messages page ask one function whether a jump to a message is refused:
//! because its author is blocked, ignored or likely a spammer (private recon notes, 2.3.20). It
//! is replaced as a whole by "not refused"; nothing else about blocking changes. Off until
//! `[plugins.no_unblock_to_jump] enabled = true`.
//!
//! # AlwaysTrust
//!
//! (Vencord: AlwaysTrust, by zt and Trwy, GPL-3.0-or-later.) No "untrusted link" and "suspicious
//! download" prompts.
//!
//! Phoenix classifies every link click in one function, which asks three checks in turn (private
//! recon notes, 2.3.20). Each is a plain function, replaced as a whole; the original is not
//! called:
//!
//! | Switch | Check | Replacement | Default |
//! |:---|:---|:---|:---|
//! | `domain` | is this website trusted? | yes | on |
//! | `file` | is this a suspicious download? | no (`None`) | on |
//! | `protocol` | is this app protocol trusted? | yes | **off** |
//!
//! `protocol` is not in Vencord: with it any custom scheme opens another program without a
//! question, which is more than "untrusted link" suggests. The blocked-domain check is a safety
//! list, not a trust prompt, and is left alone.
//!
//! Switches live in `config.toml`, off until the user turns the plugin on:
//!
//! ```toml
//! [plugins.always_trust]
//! enabled = true
//! domain = true
//! file = true
//! protocol = false
//! ```
//!
//! Each patch has its own locator: a miss turns off only that patch. The replacements are a few
//! instructions that cannot panic or allocate, so they run without a panic guard. They are read
//! once, when the loader starts; a change needs a client restart (as in Vencord).
//!
//! # macOS
//!
//! Read in the files of Stable 2.0.102170 and Canary 2.0.102275 (arm64), not run on a Mac: the
//! download and jump checks return through `x8`, so their replacements go in behind
//! `macos::call::sret_entry`; the protocol check is as elsewhere. Each plugin stays out until
//! [`crate::hooks::skip`] lets its part in (`always_trust`, `no_unblock_to_jump`).

use crate::found::{Found, LocatorError, Scan};
use phoecord_transport::config::Config;

/// The plugin's table in `config.toml`.
pub const ID: &str = "always_trust";

/// One patch of AlwaysTrust.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Patch {
    Domain,
    File,
    Protocol,
}

impl Patch {
    pub const ALL: [Patch; 3] = [Patch::Domain, Patch::File, Patch::Protocol];

    /// The setting's name, Vencord's where Vencord has it.
    pub fn setting(self) -> &'static str {
        match self {
            Patch::Domain => "domain",
            Patch::File => "file",
            Patch::Protocol => "protocol",
        }
    }

    fn default_on(self) -> bool {
        self != Patch::Protocol
    }

    /// The entry of the function this patch replaces, in this build.
    pub fn locate(self, scan: &Scan<'_>) -> Result<u32, LocatorError> {
        fn rva<T>(found: Result<Found<T>, LocatorError>) -> Result<u32, LocatorError> {
            found.map(|f| f.rva)
        }
        match self {
            Patch::Domain => rva(scan.link_website_trusted()),
            Patch::File => rva(scan.link_suspicious_download()),
            Patch::Protocol => rva(scan.link_protocol_trusted()),
        }
    }
}

/// NoUnblockToJump's table in `config.toml`.
pub const NO_UNBLOCK_ID: &str = "no_unblock_to_jump";

/// Whether the user switched NoUnblockToJump on.
pub fn jump_wanted(cfg: &Config) -> bool {
    cfg.is_enabled(NO_UNBLOCK_ID)
}

/// The patches the user switched on: none unless the plugin is enabled.
pub fn wanted(cfg: &Config) -> Vec<Patch> {
    if !cfg.is_enabled(ID) {
        return Vec::new();
    }
    let table = cfg.plugins.get(ID);
    Patch::ALL
        .into_iter()
        .filter(|p| {
            table
                .and_then(|t| t.get(p.setting()))
                .and_then(|v| v.as_bool())
                .unwrap_or_else(|| p.default_on())
        })
        .collect()
}

#[cfg(all(native_hooks, any(target_arch = "x86_64", target_os = "macos")))]
pub use install::{prepare, prepare_jump};

#[cfg(all(native_hooks, any(target_arch = "x86_64", target_os = "macos")))]
mod install {
    use super::Patch;
    use crate::hook::{HookError, HookSet};

    /// `is_website_trusted(ctx, url_ptr, url_len) -> bool` and
    /// `is_protocol_trusted` with the same arguments.
    pub(super) extern "C" fn trusted(_ctx: *mut u8, _url: *const u8, _len: usize) -> bool {
        true
    }

    /// `Option<Sus>`'s `None`, in the first word of the output.
    pub(super) const NOT_SUSPICIOUS: u64 = u64::MAX;

    /// `suspicious_download(out: *mut Option<Sus>, url_ptr, url_len)`, which returns
    /// `out`.
    pub(super) unsafe extern "C" fn not_suspicious(
        out: *mut u64,
        _url: *const u8,
        _len: usize,
    ) -> *mut u64 {
        // SAFETY: the client passes its own output buffer, which the original always writes; its
        // first word alone says `None`.
        unsafe { out.write(NOT_SUSPICIOUS) };
        out
    }

    /// The "not refused" case of the client's `JumpRejection`: the first word of the output
    /// alone says it, as in the original.
    pub(super) const JUMP_ALLOWED: u64 = 0x8000_0000_0000_0000;

    /// `jump_rejection(out: *mut JumpRejection, client, message)`, which returns
    /// `out`.
    pub(super) unsafe extern "C" fn jump_allowed(
        out: *mut u64,
        _client: *const u8,
        _message: *const u8,
    ) -> *mut u64 {
        // SAFETY: the client passes its own output buffer, which the original always writes.
        unsafe { out.write(JUMP_ALLOWED) };
        out
    }

    /// `detour`, which takes the output buffer as its first argument, as the client calls a
    /// function that returns through one: as it is on x86-64, behind a stub on arm64.
    #[cfg_attr(
        not(target_os = "macos"),
        allow(clippy::unnecessary_wraps, reason = "only the macOS stub can fail")
    )]
    fn with_output(detour: *const ()) -> Result<*const (), HookError> {
        #[cfg(target_os = "macos")]
        let detour = crate::macos::call::sret_entry(detour as usize)? as *const ();
        Ok(detour)
    }

    /// Prepares NoUnblockToJump's detour over the check at `target`.
    ///
    /// # Safety
    /// `target` must be the entry of the jump check, located by its signature, with enough
    /// relocatable bytes at its start.
    pub unsafe fn prepare_jump(set: &mut HookSet, target: usize) -> Result<(), HookError> {
        let detour = with_output(jump_allowed as *const ())?;
        // SAFETY: forwarded from the caller's contract; the replacement has the signature and
        // ABI of the function it replaces.
        unsafe { set.add(target as *const (), detour) }.map(drop)
    }

    /// Prepares the detour of `patch` over the function at `target` (not active until the set is
    /// installed).
    ///
    /// # Safety
    /// `target` must be the entry of the function `patch` replaces, located by its signature,
    /// with enough relocatable bytes at its start.
    pub unsafe fn prepare(set: &mut HookSet, patch: Patch, target: usize) -> Result<(), HookError> {
        let detour = match patch {
            Patch::Domain | Patch::Protocol => trusted as *const (),
            Patch::File => with_output(not_suspicious as *const ())?,
        };
        // SAFETY: forwarded from the caller's contract; each replacement has the signature and
        // ABI of the function it replaces.
        unsafe { set.add(target as *const (), detour) }.map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::signatures::SignatureSet;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn config(text: &str) -> Config {
        // Tests run in parallel: each call needs its own directory.
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "phoecord-behaviour-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("config.toml");
        std::fs::write(&file, text).unwrap();
        let cfg = Config::load(&file).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        cfg
    }

    #[test]
    fn off_until_enabled_and_protocol_only_when_asked_for() {
        assert!(wanted(&Config::default()).is_empty());
        assert!(wanted(&config("[plugins.always_trust]\ndomain = true")).is_empty());
        assert_eq!(
            wanted(&config("[plugins.always_trust]\nenabled = true")),
            [Patch::Domain, Patch::File]
        );
        assert_eq!(
            wanted(&config(
                "[plugins.always_trust]\nenabled = true\ndomain = false\nprotocol = true"
            )),
            [Patch::File, Patch::Protocol]
        );
    }

    #[test]
    fn a_missing_signature_turns_off_only_its_patch() {
        // Made-up code; each name finds its own bytes, `protocol` has no entry.
        let set = SignatureSet::parse(
            "[build.\"1\"]\n\
             link_website_trusted = { aob = \"11 22 33\" }\n\
             link_suspicious_download = { aob = \"44 55 66\" }",
        )
        .unwrap();
        let version = crate::version::ClientVersion {
            file_version: Some("1".into()),
            text_hash: "00".into(),
            text_rva: 0x1000,
            text_len: 0,
        };
        let (_, sigs) = set.select(&version).unwrap();
        let text = [0u8, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66];
        let scan = Scan {
            sigs,
            text: &text,
            text_rva: 0x1000,
            image_len: 0x2000,
            structural: None,
            build: "",
        };
        assert_eq!(Patch::Domain.locate(&scan), Ok(0x1001));
        assert_eq!(Patch::File.locate(&scan), Ok(0x1004));
        assert_eq!(
            Patch::Protocol.locate(&scan),
            Err(LocatorError::Missing("link_protocol_trusted"))
        );
    }

    /// A result returned through the caller's buffer on every platform, as the client's are.
    #[repr(C)]
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    struct Output([u64; 4]);

    #[cfg(all(native_hooks, any(target_arch = "x86_64", target_os = "macos")))]
    #[test]
    fn the_detours_replace_the_checks_and_are_removed() {
        use crate::hook::HookSet;
        use std::hint::black_box;

        // Stand-ins with the client functions' signatures.
        #[inline(never)]
        extern "C" fn untrusted(_ctx: *mut u8, _url: *const u8, len: usize) -> bool {
            black_box(len) == usize::MAX
        }
        #[inline(never)]
        extern "C" fn suspicious(_url: *const u8, len: usize) -> Output {
            Output([black_box(len) as u64; 4])
        }
        type Trusted = extern "C" fn(*mut u8, *const u8, usize) -> bool;
        type Suspicious = extern "C" fn(*const u8, usize) -> Output;
        let trusted_fn = black_box(untrusted as Trusted);
        let suspicious_fn = black_box(suspicious as Suspicious);
        let call = || {
            let null = std::ptr::null_mut();
            (trusted_fn(null, null, 7), suspicious_fn(null, 7).0[0])
        };
        assert_eq!(call(), (false, 7));

        let mut set = HookSet::new();
        // SAFETY: both targets are functions of this test with the replacements' signatures.
        unsafe {
            prepare(&mut set, Patch::Domain, trusted_fn as usize).unwrap();
            prepare(&mut set, Patch::File, suspicious_fn as usize).unwrap();
        }
        set.install_all().unwrap();
        assert_eq!(call(), (true, u64::MAX));
        set.uninstall_all().unwrap();
        assert_eq!(call(), (false, 7));
    }

    #[test]
    fn the_jump_patch_is_off_until_enabled() {
        assert!(!jump_wanted(&Config::default()));
        assert!(!jump_wanted(&config(
            "[plugins.no_unblock_to_jump]\nenabled = false"
        )));
        assert!(jump_wanted(&config(
            "[plugins.no_unblock_to_jump]\nenabled = true"
        )));
        // The other plugin's switch does nothing here.
        assert!(!jump_wanted(&config(
            "[plugins.always_trust]\nenabled = true"
        )));
    }

    #[cfg(all(native_hooks, any(target_arch = "x86_64", target_os = "macos")))]
    #[test]
    fn the_jump_detour_allows_and_is_removed() {
        use crate::hook::HookSet;
        use std::hint::black_box;

        // A stand-in with the check's signature that refuses (case 1).
        #[inline(never)]
        extern "C" fn refused(_client: *const u8, _m: *const u8) -> Output {
            Output([black_box(0x8000_0000_0000_0001); 4])
        }
        type Check = extern "C" fn(*const u8, *const u8) -> Output;
        let check = black_box(refused as Check);
        let call = || {
            let null = std::ptr::null();
            check(null, null).0[0]
        };
        assert_eq!(call(), 0x8000_0000_0000_0001);

        let mut set = HookSet::new();
        // SAFETY: the target is a function of this test with the replacement's signature.
        unsafe { prepare_jump(&mut set, check as usize) }.unwrap();
        set.install_all().unwrap();
        assert_eq!(call(), 0x8000_0000_0000_0000);
        set.uninstall_all().unwrap();
        assert_eq!(call(), 0x8000_0000_0000_0001);
    }
}

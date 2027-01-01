//! The loader on macOS (P.89): `libphoecord_loader.dylib`, inserted into a re-signed copy of
//! Discord Phoenix by `phoecord launch` with `DYLD_INSERT_LIBRARIES` (Phoenix itself is signed
//! with the hardened runtime, which ignores that variable).
//!
//! How it maps onto the other loaders:
//!
//! | Windows | Linux | macOS |
//! |:--|:--|:--|
//! | `DllMain` | an `.init_array` constructor | a `__mod_init_func` constructor |
//! | `retour` (x86-64) | `linux::detour` (x86-64) | [`relocate`] + `detour` (arm64) |
//!
//! The parsing parts build on every OS and are tested there.

/// The structural locators on the client's Mach-O file, cached per build.
pub mod locate;
pub mod relocate;
/// Whether this process is the client, decided in the constructor.
pub mod start;

/// Thunks for calling the client's functions in the x86-64 shape the hooks use.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub mod call;
/// The inline detour on arm64: a 16-byte absolute jump and a relocated opening.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub mod detour;
/// The constructor and the worker thread.
#[cfg(all(target_os = "macos", target_arch = "aarch64", feature = "dll"))]
pub mod entry;
/// Key presses and the pasteboard inside the client (#1657).
#[cfg(target_os = "macos")]
pub mod keys;
/// ImageZoom's lens over the client's viewer (#1657).
#[cfg(all(target_os = "macos", target_arch = "aarch64", feature = "dll"))]
pub mod lens;
#[cfg(target_os = "macos")]
pub mod mach;
#[cfg(target_os = "macos")]
pub mod memory;
/// SoundboardToVoice's wait for the media engine (#1657).
#[cfg(all(target_os = "macos", target_arch = "aarch64", feature = "dll"))]
pub mod microphone;
/// The Objective-C runtime, for `keys`, `video`, `wheel` and `lens`.
#[cfg(target_os = "macos")]
mod objc;
/// Holding the other threads while code is patched.
#[cfg(target_os = "macos")]
pub mod suspend;
/// PictureInPicture's window (#1657).
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub mod video;
/// VolumeBooster: the 200 % ceilings of the client and of its media engine (#1657).
#[cfg(all(target_os = "macos", target_arch = "aarch64", feature = "dll"))]
pub mod voice_flow;

#[cfg(all(target_os = "macos", target_arch = "aarch64", feature = "dll"))]
pub mod volume;
/// The wheel before the client sees it, for ImageZoom (#1657).
#[cfg(target_os = "macos")]
pub mod wheel;

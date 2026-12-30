//! SoundboardToVoice on macOS (arm64, #1657): waits for the media engine's library
//! (`libdiscord_media_core.dylib`) for the detour of `hooks::mic_block`, the same as on Windows.
//!
//! dyld tells of every image it loads. The engine's code is noted there, and the thread that puts
//! the detour in goes on from it. Where the client runs its engine in a process of its own
//! (`Discord Helper (Media Engine)`), PhoeCord is not in that process: the library never comes,
//! and the plugin leaves the sounds to Discord.

use super::{mach, volume};
use crate::hooks::{mic_block, skip};
use crate::log::Logger;
use phoecord_plugins::soundboard_to_voice::PLUGIN_ID;
use std::sync::OnceLock;

/// The engine library's `__text` in this process: its address and its bytes.
pub type Engine = (usize, &'static [u8]);

static ENGINE: OnceLock<Engine> = OnceLock::new();

/// SoundboardToVoice, if the user switched it on. The plugin runs in the proxy; the microphone is
/// here. Out until a live test (`skip::not_run_on_mac`).
pub fn install(log: &Logger) {
    use phoecord_transport::config::{Config, Paths};
    if skip::skipped("patches")
        || !Config::load(&Paths::resolve().config).is_ok_and(|c| c.is_enabled(PLUGIN_ID))
    {
        return;
    }
    if let Some(why) = skip::not_run_on_mac(PLUGIN_ID) {
        return log.log(&format!("{PLUGIN_ID}: off ({why})"));
    }
    mic_block::watch(&|line| log.log(line), mic_block::Plugins::InProxy);
}

/// Waits until dyld has loaded the engine's library, and keeps it loaded.
pub fn wait_for_engine() -> Result<Engine, String> {
    // SAFETY: a callback that lives for the process. dyld calls it for each image already loaded
    // before this returns, then for each new one.
    unsafe { mach::_dyld_register_func_for_add_image(on_image) };
    let engine = *ENGINE.wait();
    if keep_loaded(engine.0) {
        Ok(engine)
    } else {
        Err("the engine's library cannot be kept loaded".into())
    }
}

/// Runs for every image the process loads, before its code does.
unsafe extern "C" fn on_image(header: *const libc::c_void, slide: isize) {
    if ENGINE.get().is_some() {
        return;
    }
    // A panic must not unwind into dyld.
    let _ = std::panic::catch_unwind(|| {
        // SAFETY: dyld hands the header of an image it just mapped, and its slide.
        if let Some(engine) = unsafe { volume::engine_image(header, slide) } {
            let _ = ENGINE.set(engine);
        }
    });
}

/// Opens the library that holds `addr` once more, so that it stays mapped for the life of the
/// process, which the detour needs. Waits for a load that is still going on.
fn keep_loaded(addr: usize) -> bool {
    let mut info = std::mem::MaybeUninit::<libc::Dl_info>::zeroed();
    // SAFETY: a place for the answer; an address of no image gives 0. The name lives as long as
    // the image, and `RTLD_NOLOAD` only finds what is loaded.
    unsafe {
        if libc::dladdr(addr as *const _, info.as_mut_ptr()) == 0 {
            return false;
        }
        let name = info.assume_init().dli_fname;
        !name.is_null() && !libc::dlopen(name, libc::RTLD_LAZY | libc::RTLD_NOLOAD).is_null()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_loaded_library_is_kept_and_other_memory_is_none() {
        assert!(keep_loaded(libc::malloc as *const () as usize));
        let heap = Box::new(0u8);
        assert!(!keep_loaded(std::ptr::from_ref(&*heap) as usize));
    }
}

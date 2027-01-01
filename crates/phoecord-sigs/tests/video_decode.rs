//! SoftwareVideoDecode's place in the real media engine, offline. Runs only when
//! `PHOECORD_MEDIA_DLL` names one or more local `discord_media_core.dll` files (separated like
//! `PATH`); client binaries never go into the repository.

#![cfg(all(feature = "file", desktop_locators))]

use object::{
    Object, ObjectSection, SectionFlags,
    pe::{IMAGE_SCN_MEM_EXECUTE, IMAGE_SCN_MEM_WRITE},
    read::pe::PeFile64,
};
use phoecord_sigs::{
    media_gain::Span,
    video_decode::{ChainTest, chain_test, names_direct_hevc},
};

fn read(data: &[u8]) -> Result<(ChainTest, bool), String> {
    let pe = PeFile64::parse(data).map_err(|e| e.to_string())?;
    let base = pe.relative_address_base() as usize;
    let mut spans = Vec::new();
    for section in pe.sections() {
        let SectionFlags::Coff { characteristics } = section.flags() else {
            continue;
        };
        let executable = characteristics.0 & IMAGE_SCN_MEM_EXECUTE.0 != 0;
        if executable || characteristics.0 & IMAGE_SCN_MEM_WRITE.0 == 0 {
            spans.push(Span {
                addr: section.address() as usize,
                bytes: section.data().map_err(|e| e.to_string())?,
                executable,
            });
        }
    }
    let found = chain_test(&spans)?;
    Ok((
        ChainTest {
            branch: found.branch - base,
            target: found.target - base,
            ..found
        },
        names_direct_hevc(&spans),
    ))
}

#[test]
fn the_hardware_chain_test_is_found_in_the_given_libraries() {
    let Some(paths) = std::env::var_os("PHOECORD_MEDIA_DLL") else {
        eprintln!("PHOECORD_MEDIA_DLL is not set: nothing to check");
        return;
    };
    for path in std::env::split_paths(&paths) {
        let name = path.display().to_string();
        let data = std::fs::read(&path).unwrap_or_else(|e| panic!("{name}: {e}"));
        let started = std::time::Instant::now();
        let found = read(&data);
        eprintln!("{name}: {found:x?} in {} ms", started.elapsed().as_millis());
        let (found, hevc) = found.unwrap_or_else(|e| panic!("{name}: {e}"));
        // As decoded by hand on Stable 2.0.102170 (0x308) and Canary 2.0.102280 (0x310).
        assert!(matches!(found.size, 0x308 | 0x310), "{name}");
        // The direct DXVA HEVC switch, read on Stable 2.0.102170 and Canary 2.0.102348.
        assert!(hevc, "{name}: no direct HEVC switch");
    }
}

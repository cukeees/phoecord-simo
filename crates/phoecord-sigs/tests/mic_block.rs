//! SoundboardToVoice's place in the real media engine (P.72), offline. Runs only when
//! `PHOECORD_MEDIA_DLL` names one or more local `discord_media_core.dll` files (separated like
//! `PATH`); client binaries never go into the repository.

#![cfg(all(feature = "file", desktop_locators))]

use object::{
    LittleEndian, Object, ObjectSection, SectionFlags,
    pe::{IMAGE_DIRECTORY_ENTRY_EXCEPTION, IMAGE_SCN_MEM_EXECUTE, IMAGE_SCN_MEM_WRITE},
    read::pe::PeFile64,
};
use phoecord_sigs::{
    media_gain::Span,
    mic_block::{Library, MicBlock, mic_block},
};

fn read(data: &[u8]) -> Result<MicBlock, String> {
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
    let functions = pe
        .data_directory(IMAGE_DIRECTORY_ENTRY_EXCEPTION)
        .ok_or("no exception directory")?;
    assert!(functions.virtual_address.get(LittleEndian) != 0);
    let functions = functions
        .data(data, &pe.section_table())
        .map_err(|e| e.to_string())?;
    let found = mic_block(&Library {
        spans: &spans,
        base,
        functions,
    })?;
    Ok(MicBlock {
        process: found.process - base,
        ..found
    })
}

#[test]
fn the_microphones_block_is_found_in_the_given_libraries() {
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
        let found = found.unwrap_or_else(|e| panic!("{name}: {e}"));
        // As decoded by hand on Stable 2.0.101989 and Canary 2.0.102113.
        assert_eq!(
            (found.failed, found.open, found.muted),
            (0, 0x30, 8),
            "{name}"
        );
    }
}

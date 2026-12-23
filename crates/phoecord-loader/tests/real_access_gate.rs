//! The access gate's reader on real Phoenix builds (2.4.30): what gate-only depends on. Runs only
//! when `PHOECORD_PHOENIX_EXE` names one or more local client exes (separated like `PATH`);
//! otherwise it passes without reading anything. Client binaries never go into the repository.

use phoecord_loader::locators::{Image, access_gate};
use phoecord_loader::pe::Pe;

#[test]
fn the_access_gate_reader_is_found_on_the_given_builds() {
    let Some(paths) = std::env::var_os("PHOECORD_PHOENIX_EXE") else {
        return;
    };
    for path in std::env::split_paths(&paths) {
        let data = std::fs::read(&path).unwrap();
        let pe = Pe::parse(&data).unwrap();
        let image = Image::from_pe(&pe).unwrap();
        let found = access_gate::find(&image);
        println!("{}: {found:x?}", path.display());
        assert!(found.is_ok(), "{}: {found:?}", path.display());
    }
}

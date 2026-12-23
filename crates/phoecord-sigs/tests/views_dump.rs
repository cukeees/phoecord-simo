//! Writes every view's render closure of a real Phoenix exe, `name<TAB>entity<TAB>rva`, to the
//! file `PHOECORD_VIEWS_OUT`, for diffing two builds by hand (task 2.4.21). Runs only when
//! `PHOECORD_PHOENIX_EXE` (one exe) and `PHOECORD_VIEWS_OUT` are set; otherwise it passes without
//! reading anything. Client binaries never go into the repository.

#![cfg(all(feature = "file", desktop_locators))]

use phoecord_sigs::{
    file::BinaryFile,
    index::{Index, Isa},
    locate::views,
};

#[test]
fn dump_views_of_the_given_build() {
    let (Some(exe), Some(out)) = (
        std::env::var_os("PHOECORD_PHOENIX_EXE"),
        std::env::var_os("PHOECORD_VIEWS_OUT"),
    ) else {
        return;
    };
    let name = std::path::Path::new(&exe).display().to_string();
    let data = std::fs::read(&exe).unwrap();
    let parsed = BinaryFile::parse(&name, &data).unwrap();
    let image = parsed.image();
    let ix = Index::new(image, Isa::X86_64 { win64: true });
    let v = views::views(&ix).unwrap();
    let mut text = format!("# cached {:#x} calls {}\n", v.cached, v.calls);
    for e in &v.entries {
        text += &format!("{}\t{}\t{:#x}\n", e.name, e.entity, e.render);
    }
    for u in &v.unnamed {
        text += &format!("<unnamed>\t-\t{u:#x}\n");
    }
    std::fs::write(out, text).unwrap();
}

//! `phoecord-flow.exe`: icon, version info, a manifest that asks for no rights of its own, and a
//! loader flag that takes its DLLs from System32 only (it is started elevated from a folder of the
//! user's).

const ICON: &str = "../phoecord-installer-gui/assets/icon/icon.ico";
const MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3"><security><requestedPrivileges>
    <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
  </requestedPrivileges></security></trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1"><application>
    <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
  </application></compatibility>
</assembly>"#;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={ICON}");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
    }
    let mut res = winresource::WindowsResource::new();
    res.set_icon(ICON)
        .set("ProductName", "PhoeCord")
        .set("FileDescription", "PhoeCord Flow")
        .set("CompanyName", "Cheterin Group")
        .set("InternalName", "phoecord-flow")
        .set("OriginalFilename", "phoecord-flow.exe")
        .set(
            "LegalCopyright",
            "Copyright (C) 2026 Cheterin Group. GPL-3.0-or-later.",
        )
        .set_manifest(MANIFEST);
    res.compile().expect("embedding the Windows icon resource");
}

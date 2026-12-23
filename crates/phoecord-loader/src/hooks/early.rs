//! What the hooks installed from `DllMain` share: the host image and the signature table of its
//! build, chosen by the version resource alone (hashing `.text` takes about 0.5 s, too long before
//! the client's first frames). The worker checks each placement later against the table it selects
//! with the hash ([`placed_by`] / [`same_signature`]).

use crate::aob::Pattern;
use crate::found::Scan;
use crate::signatures::{self, Signature, SignatureSet};
use crate::version::ClientVersion;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;

/// Runs `f` with the host's base address and a [`Scan`] over its `.text` with the table of its
/// build. Errors are one line for the worker's log.
pub fn with_scan<R>(f: impl FnOnce(usize, &Scan<'_>) -> Result<R, String>) -> Result<R, String> {
    // SAFETY: a null module name returns the host exe's base, mapped for the life of the
    // process; its first page holds the PE headers and `SizeOfImage` bytes are mapped.
    let (base, image) = unsafe {
        let base = GetModuleHandleW(std::ptr::null()) as *const u8;
        if base.is_null() {
            return Err("cannot get the host module".into());
        }
        let size = crate::pe::Pe::image_size(std::slice::from_raw_parts(base, 0x1000))
            .map_err(|e| e.to_string())?;
        (base as usize, std::slice::from_raw_parts(base, size))
    };
    let pe = crate::pe::Pe::parse_mapped(image).map_err(|e| e.to_string())?;
    let version = pe.file_version().ok_or("the exe has no version resource")?;
    let text = pe.section(".text").ok_or("the exe has no .text")?.clone();
    let (start, len) = (text.virtual_address as usize, text.virtual_size as usize);
    let bytes = image
        .get(start..start + len)
        .ok_or(".text is outside the image")?;
    let dir = signatures::default_dir(phoecord_core::portable::local_app_data());
    let (set, _) = SignatureSet::load_with_builtin(dir.as_deref());
    // No hash yet: `select` falls back to the plain version key.
    let v = ClientVersion {
        file_version: Some(version.clone()),
        text_hash: String::new(),
        text_rva: text.virtual_address,
        text_len: text.virtual_size,
    };
    let cache = crate::structural::Cache::default_path(phoecord_core::portable::local_app_data())
        .map(|path| crate::structural::Cache::load(&path));
    // A cached entry whose code fingerprint no longer matches the running code is not used
    // (#1160): the hooks then go by the table, or stay off.
    let probes = crate::structural::pe_probes(&pe, None);
    let (sigs, structural) = crate::structural::early_tables(&set, &v, cache.as_ref(), &probes)?;
    f(
        base,
        &Scan {
            sigs,
            text: bytes,
            text_rva: text.virtual_address,
            image_len: image.len() as u32,
            structural: structural.as_ref(),
            build: v.file_version.as_deref().unwrap_or(""),
        },
    )
}

/// Runs `f` with the host's base address, its file version (empty when the exe has none) and its
/// [`crate::locators::Image`]: `.text`, `.rdata` and `.pdata`, read straight out of the mapped
/// process, no signature table or structural cache involved. For locators that search live
/// instead of matching a table entry (`crate::locators::access_gate`, task 2.4.26); the version is
/// handed over so such a search can be cached by build without redoing this parse.
pub fn with_image<R>(
    f: impl FnOnce(usize, &str, &crate::locators::Image<'_>) -> Result<R, String>,
) -> Result<R, String> {
    // SAFETY: same as `with_scan` above: a null module name returns the host exe's base, mapped
    // for the life of the process; its first page holds the PE headers and `SizeOfImage` bytes
    // are mapped.
    let (base, image) = unsafe {
        let base = GetModuleHandleW(std::ptr::null()) as *const u8;
        if base.is_null() {
            return Err("cannot get the host module".into());
        }
        let size = crate::pe::Pe::image_size(std::slice::from_raw_parts(base, 0x1000))
            .map_err(|e| e.to_string())?;
        (base as usize, std::slice::from_raw_parts(base, size))
    };
    let pe = crate::pe::Pe::parse_mapped(image).map_err(|e| e.to_string())?;
    let version = pe.file_version().unwrap_or_default();
    let locators_image = crate::locators::Image::from_pe(&pe).ok_or("the exe has no .text")?;
    f(base, &version, &locators_image)
}

/// What an early hook was placed by, to check it later against the worker's hashed build.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Placed {
    /// The signature table's entry: its pattern and `rip`.
    Signature(Pattern, Option<usize>),
    /// A cached structural result: the RVA.
    Structural(u32),
}

/// What `scan` resolves `name` by: the structural result when it has one for that name, else the
/// signature entry.
pub fn placed_by(scan: &Scan<'_>, name: &str) -> Option<Placed> {
    if let Some(Ok(rva)) = scan.structural.and_then(|s| s.rva(name)) {
        return Some(Placed::Structural(rva));
    }
    scan.sigs
        .iter()
        .find(|s| s.name == name)
        .map(|s| Placed::Signature(s.pattern.clone(), s.rip))
}

/// Whether the worker's view of the hashed build places `name` where the early hook went: the same
/// signature entry in `sigs` (compared, not rescanned: the hook's jump has changed the first bytes
/// by now), or the same structural RVA in `structural`.
pub fn same_placement(
    sigs: &[Signature],
    structural: Option<&crate::structural::Structural>,
    name: &str,
    placed: Option<&Placed>,
) -> bool {
    match placed {
        Some(Placed::Signature(pattern, rip)) => sigs
            .iter()
            .find(|s| s.name == name)
            .is_some_and(|s| s.pattern == *pattern && s.rip == *rip),
        Some(Placed::Structural(rva)) => structural.and_then(|s| s.rva(name)) == Some(Ok(*rva)),
        None => false,
    }
}

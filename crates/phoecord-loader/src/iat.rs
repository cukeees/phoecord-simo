//! Finds a function's slot in a mapped exe's import address table (read-only parsing; the hooks
//! that write the slot are in `hooks::portable`).

fn u16_at(b: &[u8], o: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(o..o + 2)?.try_into().ok()?))
}
fn u32_at(b: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(o..o + 4)?.try_into().ok()?))
}
fn u64_at(b: &[u8], o: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(o..o + 8)?.try_into().ok()?))
}
fn cstr(b: &[u8], o: usize) -> Option<&[u8]> {
    let rest = b.get(o..)?;
    Some(&rest[..rest.iter().position(|&c| c == 0)?])
}

/// The RVA of the IAT slot holding `func` imported from `dll` (name compared ASCII
/// case-insensitively), in a PE64 image laid out as mapped (RVA == offset). Imports by ordinal
/// are skipped.
pub fn import_slot(image: &[u8], dll: &str, func: &str) -> Option<u32> {
    let nt = u32_at(image, 0x3c)? as usize;
    if image.get(nt..nt + 4)? != b"PE\0\0" || u16_at(image, nt + 24)? != 0x20b {
        return None;
    }
    // Optional header starts at nt + 24; data directory 1 (imports) at +120 within it.
    let dir = u32_at(image, nt + 24 + 120)? as usize;
    if dir == 0 {
        return None;
    }
    let mut desc = dir;
    loop {
        let (int, name, iat) = (
            u32_at(image, desc)?,
            u32_at(image, desc + 12)?,
            u32_at(image, desc + 16)?,
        );
        if name == 0 && iat == 0 {
            return None;
        }
        if cstr(image, name as usize)?.eq_ignore_ascii_case(dll.as_bytes()) {
            // Without an INT the IAT holds the names until bound; we read the INT when present.
            let names = if int != 0 { int } else { iat } as usize;
            for i in 0.. {
                let entry = u64_at(image, names + 8 * i)?;
                if entry == 0 {
                    break;
                }
                if entry >> 63 == 0
                    && cstr(image, (entry & 0x7fff_ffff) as usize + 2)? == func.as_bytes()
                {
                    return Some(iat + 8 * i as u32);
                }
            }
        }
        desc += 20;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One import descriptor for `dll` with `funcs` (and a null terminator), INT only.
    fn image(dll: &str, funcs: &[&str]) -> Vec<u8> {
        let mut v = vec![0u8; 0x1000];
        v[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        v[0x80..0x84].copy_from_slice(b"PE\0\0");
        v[0x80 + 24..0x80 + 26].copy_from_slice(&0x20bu16.to_le_bytes());
        v[0x80 + 24 + 120..0x80 + 24 + 124].copy_from_slice(&0x400u32.to_le_bytes());
        let (int, iat, name, hints) = (0x500usize, 0x600usize, 0x700usize, 0x800usize);
        v[0x400..0x404].copy_from_slice(&(int as u32).to_le_bytes());
        v[0x40c..0x410].copy_from_slice(&(name as u32).to_le_bytes());
        v[0x410..0x414].copy_from_slice(&(iat as u32).to_le_bytes());
        v[name..name + dll.len()].copy_from_slice(dll.as_bytes());
        let mut h = hints;
        for (i, f) in funcs.iter().enumerate() {
            v[int + 8 * i..int + 8 * i + 8].copy_from_slice(&(h as u64).to_le_bytes());
            v[iat + 8 * i..iat + 8 * i + 8].copy_from_slice(&(h as u64).to_le_bytes());
            v[h + 2..h + 2 + f.len()].copy_from_slice(f.as_bytes());
            h += 2 + f.len() + 2;
        }
        v
    }

    #[test]
    fn finds_the_slot() {
        let img = image("ADVAPI32.dll", &["CredFree", "CredReadW", "CredWriteW"]);
        assert_eq!(import_slot(&img, "advapi32.dll", "CredReadW"), Some(0x608));
        assert_eq!(import_slot(&img, "advapi32.dll", "CredWriteW"), Some(0x610));
        assert_eq!(import_slot(&img, "advapi32.dll", "CredDeleteW"), None);
        assert_eq!(import_slot(&img, "shell32.dll", "CredReadW"), None);
        assert_eq!(import_slot(&[0u8; 8], "a", "b"), None);
    }
}

//! What stands at a function's entry in the running process, against the exe file's bytes there.
//!
//! When another DLL has patched code in memory, functions are located in the file's
//! `.text` ([`crate::version::file_text`]) and hooked in the running code. That is safe only if
//! the entry is what the file says or one of the plain jumps a mod puts there: the detour library
//! then moves the jump into its trampoline and the other DLL's patch keeps running behind ours.
//! Anything else is left alone.

/// How many bytes of an entry are compared and logged.
pub const ENTRY_LEN: usize = 16;

/// The state of one function's entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entry {
    /// The file's own bytes.
    Intact,
    /// A jump out of the function: `jmp rel32`, `jmp [rip+disp]`, or an absolute address loaded
    /// in `rax` / `r11` and jumped to.
    Jump,
    /// Something else: not hooked.
    Unknown,
}

/// Classifies `memory`, the first [`ENTRY_LEN`] bytes at the function in the running process,
/// against `file`, the first bytes of the same function in the exe file.
pub fn classify(memory: &[u8], file: &[u8]) -> Entry {
    let n = memory.len().min(file.len()).min(ENTRY_LEN);
    if n > 0 && memory[..n] == file[..n] {
        return Entry::Intact;
    }
    let m = memory;
    let jump = matches!(m, [0xE9, _, _, _, _, ..] | [0xFF, 0x25, _, _, _, _, ..])
        // mov rax, imm64; jmp rax
        || matches!(m, [0x48, 0xB8, _, _, _, _, _, _, _, _, 0xFF, 0xE0, ..])
        // mov r11, imm64; jmp r11
        || matches!(m, [0x49, 0xBB, _, _, _, _, _, _, _, _, 0x41, 0xFF, 0xE3, ..]);
    if jump { Entry::Jump } else { Entry::Unknown }
}

/// `"48 B8 ..."`: the bytes as the log shows them.
pub fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: [u8; 16] = [
        0x55, 0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x53, 0x48, 0x81, 0xEC,
        0xF8,
    ];

    #[test]
    fn the_files_own_bytes_are_intact() {
        assert_eq!(classify(&FILE, &FILE), Entry::Intact);
    }

    #[test]
    fn the_plain_jumps_a_mod_puts_at_the_entry_are_recognised() {
        let mut rel = FILE;
        rel[..5].copy_from_slice(&[0xE9, 1, 2, 3, 4]);
        assert_eq!(classify(&rel, &FILE), Entry::Jump);
        let mut ind = FILE;
        ind[..6].copy_from_slice(&[0xFF, 0x25, 0, 0, 0, 0]);
        assert_eq!(classify(&ind, &FILE), Entry::Jump);
        let mut rax = FILE;
        rax[..2].copy_from_slice(&[0x48, 0xB8]);
        rax[10..12].copy_from_slice(&[0xFF, 0xE0]);
        assert_eq!(classify(&rax, &FILE), Entry::Jump);
        let mut r11 = FILE;
        r11[..2].copy_from_slice(&[0x49, 0xBB]);
        r11[10..13].copy_from_slice(&[0x41, 0xFF, 0xE3]);
        assert_eq!(classify(&r11, &FILE), Entry::Jump);
    }

    #[test]
    fn any_other_change_is_unknown() {
        let mut other = FILE;
        other[3] = 0xCC;
        assert_eq!(classify(&other, &FILE), Entry::Unknown);
        // An unreadable entry (nothing) is no entry at all.
        assert_eq!(classify(&[], &FILE), Entry::Unknown);
    }

    #[test]
    fn the_log_shows_the_bytes_in_hex() {
        assert_eq!(hex(&[0xE9, 0x0A]), "E9 0A");
    }
}

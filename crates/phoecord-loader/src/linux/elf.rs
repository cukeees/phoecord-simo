//! The running client's ELF headers, read out of its own mapping (task 3.4.3).
//!
//! Only what the loader needs to find its way in memory: the file header, the program headers
//! (`PT_LOAD` segments with their protection, `PT_GNU_EH_FRAME`, `PT_NOTE`), the load bias and the
//! code segment. Section headers are not mapped at run time and are not read: the structural
//! locators work on segments (`phoecord_sigs::image::Image`). Byte-slice parsing, no OS code:
//! built and tested on every OS.

use std::fmt;
use std::path::Path;

pub const PT_LOAD: u32 = 1;
pub const PT_NOTE: u32 = 4;
pub const PT_GNU_EH_FRAME: u32 = 0x6474_e550;
/// What is read-only after relocation: `.data.rel.ro`, `.dynamic` and the GOT.
pub const PT_GNU_RELRO: u32 = 0x6474_e552;
pub const PF_X: u32 = 1;
pub const PF_W: u32 = 2;
pub const PF_R: u32 = 4;
/// `e_type`: a fixed-address executable.
pub const ET_EXEC: u16 = 2;
/// `e_type`: a position-independent executable or a shared object.
pub const ET_DYN: u16 = 3;
const EM_X86_64: u16 = 62;

/// Why the headers were not read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ElfError {
    NotElf,
    /// Not a 64-bit little-endian x86-64 image: the hooks are x86-64 only.
    Unsupported(String),
    Truncated,
}

impl fmt::Display for ElfError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ElfError::NotElf => f.write_str("not an ELF image"),
            ElfError::Unsupported(what) => write!(f, "unsupported ELF: {what}"),
            ElfError::Truncated => f.write_str("the ELF headers are cut short"),
        }
    }
}

impl std::error::Error for ElfError {}

/// The fields of the ELF file header the loader uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub kind: u16,
    pub phoff: u64,
    pub phentsize: u16,
    pub phnum: u16,
}

impl Header {
    /// Bytes from the start of the image the program headers end at.
    pub fn programs_end(&self) -> Option<usize> {
        let len = usize::from(self.phentsize).checked_mul(usize::from(self.phnum))?;
        usize::try_from(self.phoff).ok()?.checked_add(len)
    }
}

/// One program header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Program {
    pub kind: u32,
    pub flags: u32,
    pub offset: u64,
    pub vaddr: u64,
    pub filesz: u64,
    pub memsz: u64,
}

impl Program {
    pub fn executable(&self) -> bool {
        self.flags & PF_X != 0
    }
    pub fn writable(&self) -> bool {
        self.flags & PF_W != 0
    }
    pub fn readable(&self) -> bool {
        self.flags & PF_R != 0
    }
}

fn u16_at(b: &[u8], at: usize) -> Result<u16, ElfError> {
    let s = b.get(at..at + 2).ok_or(ElfError::Truncated)?;
    Ok(u16::from_le_bytes([s[0], s[1]]))
}

fn u32_at(b: &[u8], at: usize) -> Result<u32, ElfError> {
    let s = b.get(at..at + 4).ok_or(ElfError::Truncated)?;
    Ok(u32::from_le_bytes(
        s.try_into().map_err(|_| ElfError::Truncated)?,
    ))
}

fn u64_at(b: &[u8], at: usize) -> Result<u64, ElfError> {
    let s = b.get(at..at + 8).ok_or(ElfError::Truncated)?;
    Ok(u64::from_le_bytes(
        s.try_into().map_err(|_| ElfError::Truncated)?,
    ))
}

/// The file header at the start of `b` (64 bytes at least).
pub fn header(b: &[u8]) -> Result<Header, ElfError> {
    if b.get(..4) != Some(b"\x7fELF".as_slice()) {
        return Err(if b.len() < 4 {
            ElfError::Truncated
        } else {
            ElfError::NotElf
        });
    }
    match (b.get(4), b.get(5)) {
        (Some(2), Some(1)) => {}
        (Some(_), Some(_)) => {
            return Err(ElfError::Unsupported(
                "not 64-bit little-endian".to_string(),
            ));
        }
        _ => return Err(ElfError::Truncated),
    }
    let machine = u16_at(b, 18)?;
    if machine != EM_X86_64 {
        return Err(ElfError::Unsupported(format!("machine {machine}")));
    }
    let h = Header {
        kind: u16_at(b, 16)?,
        phoff: u64_at(b, 32)?,
        phentsize: u16_at(b, 54)?,
        phnum: u16_at(b, 56)?,
    };
    if h.phentsize < 56 {
        return Err(ElfError::Unsupported(format!(
            "program header size {}",
            h.phentsize
        )));
    }
    Ok(h)
}

/// The program headers; `b` starts at the ELF header and reaches at least
/// [`Header::programs_end`].
pub fn programs(h: &Header, b: &[u8]) -> Result<Vec<Program>, ElfError> {
    let phoff = usize::try_from(h.phoff).map_err(|_| ElfError::Truncated)?;
    (0..usize::from(h.phnum))
        .map(|i| {
            let at = phoff + i * usize::from(h.phentsize);
            Ok(Program {
                kind: u32_at(b, at)?,
                flags: u32_at(b, at + 4)?,
                offset: u64_at(b, at + 8)?,
                vaddr: u64_at(b, at + 16)?,
                filesz: u64_at(b, at + 32)?,
                memsz: u64_at(b, at + 40)?,
            })
        })
        .collect()
}

/// The `PT_LOAD` segments, in header order.
pub fn loads(programs: &[Program]) -> impl Iterator<Item = &Program> {
    programs.iter().filter(|p| p.kind == PT_LOAD)
}

/// What to add to a link address to get the running one: `mapped_base` (where file offset 0 is
/// mapped, [`crate::linux::maps::image_base`]) less the first `PT_LOAD`'s page-aligned address.
/// A fixed-address executable (`ET_EXEC`) runs at its link addresses: 0.
pub fn load_bias(h: &Header, programs: &[Program], mapped_base: usize) -> Option<usize> {
    if h.kind == ET_EXEC {
        return Some(0);
    }
    let first = loads(programs).map(|p| p.vaddr).min()?;
    let first = usize::try_from(first & !0xfff).ok()?;
    mapped_base.checked_sub(first)
}

/// The code: the largest executable `PT_LOAD`, as `(link address, size in memory)`.
pub fn code(programs: &[Program]) -> Option<(u64, u64)> {
    loads(programs)
        .filter(|p| p.executable())
        .max_by_key(|p| p.memsz)
        .map(|p| (p.vaddr, p.memsz))
}

/// The build a Linux Phoenix runs, from its install folder: `…/phoenix-2.0.101321/bin/…` gives
/// `2.0.101321`. An ELF has no version resource; Discord names the folder after the build, as on
/// Windows (`crate::version::ClientKind::of`).
pub fn build_from_path(exe: &Path) -> Option<String> {
    exe.ancestors().find_map(|dir| {
        let name = dir.file_name()?.to_str()?;
        let v = name.strip_prefix("phoenix-")?;
        let dotted = v.contains('.')
            && v.split('.')
                .all(|p| !p.is_empty() && p.bytes().all(|c| c.is_ascii_digit()));
        dotted.then(|| v.to_string())
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A minimal ELF64 x86-64 PIE: the file header and `n` program headers right after it.
    pub(crate) fn sample(kind: u16, progs: &[Program]) -> Vec<u8> {
        let mut b = vec![0u8; 64];
        b[..4].copy_from_slice(b"\x7fELF");
        b[4] = 2;
        b[5] = 1;
        b[6] = 1;
        b[16..18].copy_from_slice(&kind.to_le_bytes());
        b[18..20].copy_from_slice(&EM_X86_64.to_le_bytes());
        b[32..40].copy_from_slice(&64u64.to_le_bytes());
        b[54..56].copy_from_slice(&56u16.to_le_bytes());
        b[56..58].copy_from_slice(&(progs.len() as u16).to_le_bytes());
        for p in progs {
            let mut e = [0u8; 56];
            e[0..4].copy_from_slice(&p.kind.to_le_bytes());
            e[4..8].copy_from_slice(&p.flags.to_le_bytes());
            e[8..16].copy_from_slice(&p.offset.to_le_bytes());
            e[16..24].copy_from_slice(&p.vaddr.to_le_bytes());
            e[24..32].copy_from_slice(&p.vaddr.to_le_bytes());
            e[32..40].copy_from_slice(&p.filesz.to_le_bytes());
            e[40..48].copy_from_slice(&p.memsz.to_le_bytes());
            b.extend_from_slice(&e);
        }
        b
    }

    pub(crate) fn load(flags: u32, offset: u64, vaddr: u64, size: u64) -> Program {
        Program {
            kind: PT_LOAD,
            flags,
            offset,
            vaddr,
            filesz: size,
            memsz: size,
        }
    }

    #[test]
    fn a_pie_s_headers_bias_and_code() {
        let progs = [
            Program {
                kind: 6, // PT_PHDR
                flags: PF_R,
                offset: 64,
                vaddr: 64,
                filesz: 0x70,
                memsz: 0x70,
            },
            load(PF_R, 0, 0, 0x2c000),
            load(PF_R | PF_X, 0x2c000, 0x2d000, 0x0b5a_0000),
            load(PF_R | PF_W, 0x0b5d_0000, 0x0b5d_2000, 0x1000),
            Program {
                kind: PT_GNU_EH_FRAME,
                flags: PF_R,
                offset: 0x100,
                vaddr: 0x100,
                filesz: 0x10,
                memsz: 0x10,
            },
        ];
        let b = sample(ET_DYN, &progs);
        let h = header(&b).unwrap();
        assert_eq!(h.kind, ET_DYN);
        assert_eq!(h.programs_end(), Some(64 + 5 * 56));
        let read = programs(&h, &b).unwrap();
        assert_eq!(read, progs);
        assert_eq!(loads(&read).count(), 3);
        assert_eq!(code(&read), Some((0x2d000, 0x0b5a_0000)));
        assert_eq!(
            load_bias(&h, &read, 0x55d0_a7a0_0000),
            Some(0x55d0_a7a0_0000)
        );
        assert_eq!(load_bias(&h, &read, 0), Some(0));
        let exec = sample(ET_EXEC, &progs);
        assert_eq!(
            load_bias(&header(&exec).unwrap(), &read, 0x40_0000),
            Some(0)
        );
    }

    #[test]
    fn other_files_are_refused() {
        assert_eq!(header(b"MZ\x90\x00"), Err(ElfError::NotElf));
        assert_eq!(header(b"\x7fEL"), Err(ElfError::Truncated));
        let mut b = sample(ET_DYN, &[]);
        b[4] = 1;
        assert!(matches!(header(&b), Err(ElfError::Unsupported(_))));
        let mut b = sample(ET_DYN, &[]);
        b[18] = 183; // aarch64
        assert!(matches!(header(&b), Err(ElfError::Unsupported(_))));
        let b = sample(ET_DYN, &[load(PF_R, 0, 0, 1)]);
        let h = header(&b).unwrap();
        assert_eq!(programs(&h, &b[..80]), Err(ElfError::Truncated));
    }

    #[test]
    fn the_build_comes_from_the_install_folder() {
        let p = Path::new("/home/u/.config/discord/phoenix-2.0.101321/bin/discord-phoenix");
        assert_eq!(build_from_path(p).as_deref(), Some("2.0.101321"));
        let canary =
            Path::new("/home/u/.config/discordcanary/phoenix-2.0.101500/bin/discord-phoenix");
        assert_eq!(build_from_path(canary).as_deref(), Some("2.0.101500"));
        assert_eq!(
            build_from_path(Path::new("/home/u/.config/discord/phoenix/x")),
            None
        );
        assert_eq!(build_from_path(Path::new("/opt/phoenix-beta/bin/x")), None);
        assert_eq!(build_from_path(Path::new("/usr/bin/discord")), None);
    }
}

//! The client as it runs on Linux: its executable, where it is loaded and its code in memory
//! (task 3.4.3). The Linux side of `GetModuleHandleW(NULL)` and the PE headers.
//!
//! The executable comes from `/proc/self/exe`, its mapping from `/proc/self/maps`, and its program
//! headers are read out of that mapping through [`ProcessMemory`] (a wrong guess is a failed read,
//! not a fault). A located target's link address plus [`Running::bias`] is where it runs.

use super::{elf, maps, memory};
use memory::ProcessMemory;
use std::path::PathBuf;

/// What the loader knows about the image it runs in.
pub struct Running {
    /// The executable, as `/proc/self/exe` names it.
    pub exe: PathBuf,
    /// Running address less link address.
    pub bias: usize,
    pub programs: Vec<elf::Program>,
    pub maps: Vec<maps::Mapping>,
}

impl Running {
    /// Reads this process's executable image; an error is one line for the log.
    pub fn read() -> Result<Running, String> {
        let exe = std::fs::read_link("/proc/self/exe")
            .map_err(|e| format!("cannot read /proc/self/exe: {e}"))?;
        let exe_name = exe.to_str().ok_or("the executable's path is not UTF-8")?;
        let maps = memory::self_maps().map_err(|e| format!("cannot read /proc/self/maps: {e}"))?;
        let mapped =
            maps::image_base(&maps, exe_name).ok_or("the executable is not in /proc/self/maps")?;
        let mut head = [0u8; 64];
        if !ProcessMemory.read(mapped, &mut head) {
            return Err(format!("cannot read the ELF header at {mapped:#x}"));
        }
        let h = elf::header(&head).map_err(|e| e.to_string())?;
        let end = h.programs_end().ok_or("the program headers overflow")?;
        if end > 0x10000 {
            return Err("the program headers are not in the first pages".into());
        }
        let mut headers = vec![0u8; end];
        if !ProcessMemory.read(mapped, &mut headers) {
            return Err("cannot read the program headers".into());
        }
        let programs = elf::programs(&h, &headers).map_err(|e| e.to_string())?;
        let bias = elf::load_bias(&h, &programs, mapped).ok_or("no PT_LOAD below the mapping")?;
        Ok(Running {
            exe,
            bias,
            programs,
            maps,
        })
    }

    /// The build, from the install folder (`phoenix-2.0.101321`).
    pub fn build(&self) -> Option<String> {
        elf::build_from_path(&self.exe)
    }

    /// The code segment in memory: its link address and its bytes, for the AOB scan
    /// (`crate::found::Scan`). Checked against `/proc/self/maps` before the slice is made.
    pub fn code(&self) -> Result<(u32, &'static [u8]), String> {
        let (vaddr, size) = elf::code(&self.programs).ok_or("no executable segment")?;
        let rva = u32::try_from(vaddr).map_err(|_| "the code is above 4 GB")?;
        let len = usize::try_from(size).map_err(|_| "the code is too large")?;
        let start = self
            .bias
            .checked_add(rva as usize)
            .ok_or("the code's address overflows")?;
        if !maps::readable(&self.maps, start..start + len) {
            return Err(format!("the code at {start:#x} is not all mapped readable"));
        }
        // SAFETY: `start..start + len` is the executable's code segment, which `/proc/self/maps`
        // lists as readable without a gap; the executable stays mapped for the life of the
        // process, so the slice stays valid. It is only read.
        Ok((rva, unsafe {
            std::slice::from_raw_parts(start as *const u8, len)
        }))
    }

    /// One past the highest link address of any `PT_LOAD`: no located target lies beyond.
    pub fn image_len(&self) -> u32 {
        elf::loads(&self.programs)
            .map(|p| p.vaddr.saturating_add(p.memsz))
            .max()
            .and_then(|end| u32::try_from(end).ok())
            .unwrap_or(0)
    }

    /// The executable's mappings as one range, first start to last end.
    pub fn image_range(&self) -> Option<std::ops::Range<usize>> {
        let exe = self.exe.to_str()?;
        let mine = self.maps.iter().filter(|m| m.is_file(exe));
        let start = mine.clone().map(|m| m.start).min()?;
        let end = mine.map(|m| m.end).max()?;
        Some(start..end)
    }

    /// Where the target at link address `rva` runs.
    pub fn address(&self, rva: u32) -> usize {
        self.bias + rva as usize
    }

    /// The pointers to `function` in the image's relocated read-only data (`PT_GNU_RELRO`, which
    /// holds the GOT): the slots a `call [rip + slot]` to it goes through (3.4.4). Read in pieces
    /// through [`ProcessMemory`]; a piece that cannot be read is skipped.
    pub fn slots_of(&self, function: usize) -> Vec<usize> {
        const PIECE: usize = 0x10_0000;
        let mut found = Vec::new();
        let relro = self.programs.iter().filter(|p| p.kind == elf::PT_GNU_RELRO);
        for p in relro {
            let (Ok(vaddr), Ok(len)) = (usize::try_from(p.vaddr), usize::try_from(p.memsz)) else {
                continue;
            };
            // Slots are 8-byte aligned.
            let start = (self.bias + vaddr).next_multiple_of(8);
            let end = self.bias + vaddr + len;
            let mut buf = vec![0u8; PIECE];
            let mut at = start;
            while at < end {
                let n = PIECE.min(end - at) & !7;
                if n == 0 || !ProcessMemory.read(at, &mut buf[..n]) {
                    at += PIECE;
                    continue;
                }
                found.extend(
                    buf[..n]
                        .as_chunks::<8>()
                        .0
                        .iter()
                        .enumerate()
                        .filter(|(_, w)| u64::from_le_bytes(**w) == function as u64)
                        .map(|(i, _)| at + i * 8),
                );
                at += n;
            }
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The test binary itself is a running ELF: its code is found and its first bytes read.
    #[test]
    fn the_test_binary_reads_as_a_running_image() {
        let r = Running::read().unwrap();
        let (rva, code) = r.code().unwrap();
        assert!(!code.is_empty());
        assert!(r.image_len() > rva);
        let probe = r.address(rva);
        assert_eq!(probe, code.as_ptr() as usize);
        // The address of a function of this binary lies in its code.
        let f = Running::read as fn() -> Result<Running, String> as usize;
        assert!((probe..probe + code.len()).contains(&f));
    }

    fn pointed_at() -> u32 {
        7
    }
    /// A relocated pointer to a function, which a PIE keeps in its read-only-after-relocation data.
    static SLOT: fn() -> u32 = pointed_at;

    #[test]
    fn a_pointer_to_a_function_is_found_in_the_relocated_data() {
        let r = Running::read().unwrap();
        if !r.programs.iter().any(|p| p.kind == elf::PT_GNU_RELRO) {
            return;
        }
        let at = std::ptr::addr_of!(SLOT) as usize;
        // SAFETY: `SLOT` is a static of this binary; read as the word it is.
        let value = unsafe { std::ptr::read_volatile(at as *const usize) };
        assert_eq!(value, pointed_at as fn() -> u32 as usize);
        assert!(r.slots_of(value).contains(&at), "{at:#x}");
    }
}

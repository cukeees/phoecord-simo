//! This process's memory on Linux (task 3.4.3): reads that fail instead of faulting, and writes
//! to read-only pages with the protection put back.
//!
//! The Windows loader reads the client's structures through `ReadProcessMemory` on itself
//! (`hooks::detour::ProcessMemory`): a wrong offset is a refused read, not an access violation.
//! `process_vm_readv` on our own pid is the same thing on Linux: an unmapped or unreadable source
//! gives `EFAULT` and a short count, never `SIGSEGV`.

use super::maps;
use std::ffi::c_void;

/// Reads of this process's memory that fail instead of faulting.
#[derive(Clone, Copy, Debug, Default)]
pub struct ProcessMemory;

impl ProcessMemory {
    /// Fills `buf` from `addr`; `false` when any byte of the range is not readable.
    pub fn read(self, addr: usize, buf: &mut [u8]) -> bool {
        if buf.is_empty() {
            return true;
        }
        if addr == 0 {
            return false;
        }
        let local = libc::iovec {
            iov_base: buf.as_mut_ptr().cast::<c_void>(),
            iov_len: buf.len(),
        };
        let remote = libc::iovec {
            iov_base: addr as *mut c_void,
            iov_len: buf.len(),
        };
        // SAFETY: `local` describes `buf`, valid for writes of `buf.len()` bytes for the whole
        // call; `remote` is only read by the kernel, which checks it against our own mappings and
        // fails with `EFAULT` instead of faulting. One iovec each side.
        let done = unsafe { libc::process_vm_readv(libc::getpid(), &local, 1, &remote, 1, 0) };
        usize::try_from(done).is_ok_and(|n| n == buf.len())
    }

    /// One little-endian word at `addr`.
    pub fn word(self, addr: usize) -> Option<usize> {
        let mut b = [0u8; 8];
        self.read(addr, &mut b)
            .then(|| u64::from_le_bytes(b) as usize)
    }
}

#[cfg(feature = "dll")]
impl crate::hooks::abi::Memory for ProcessMemory {
    fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
        ProcessMemory::read(*self, addr, buf)
    }
}

/// This process's mappings, from `/proc/self/maps`.
pub fn self_maps() -> std::io::Result<Vec<maps::Mapping>> {
    Ok(maps::parse(&std::fs::read_to_string("/proc/self/maps")?))
}

fn page_size() -> usize {
    // SAFETY: `sysconf` reads a constant of the system; no pointers involved.
    let n = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    usize::try_from(n)
        .ok()
        .filter(|n| n.is_power_of_two())
        .unwrap_or(0x1000)
}

fn prot(p: maps::Perms) -> libc::c_int {
    let mut v = libc::PROT_NONE;
    if p.read {
        v |= libc::PROT_READ;
    }
    if p.write {
        v |= libc::PROT_WRITE;
    }
    if p.exec {
        v |= libc::PROT_EXEC;
    }
    v
}

/// Writes `bytes` at `addr` in this process's own image, whatever its protection: the pages are
/// made writable, written, and given their protection from `/proc/self/maps` back. For a vtable
/// slot in `.data.rel.ro` (the Linux side of `hooks::detour::write_slot`).
///
/// # Safety
/// `addr..addr + bytes.len()` must be memory of this process that no other thread executes or
/// reads as a torn value while it is written (an aligned word written whole is fine).
pub unsafe fn write_protected(addr: usize, bytes: &[u8]) -> Result<(), String> {
    if bytes.is_empty() {
        return Ok(());
    }
    let maps = self_maps().map_err(|e| format!("cannot read /proc/self/maps: {e}"))?;
    let end = addr
        .checked_add(bytes.len())
        .ok_or("the range wraps around")?;
    // Every page of the range keeps the protection of its own mapping.
    let page = page_size();
    let first = addr & !(page - 1);
    let mut restore = Vec::new();
    let mut at = first;
    while at < end {
        let m = maps::containing(&maps, at).ok_or_else(|| format!("{at:#x} is not mapped"))?;
        let upto = m.end.min(end.next_multiple_of(page));
        restore.push((at, upto - at, prot(m.perms)));
        at = upto;
    }
    for &(start, len, old) in &restore {
        // SAFETY: `start..start + len` lies in mappings `/proc/self/maps` lists for this process,
        // page aligned; adding write access changes no content.
        if unsafe { libc::mprotect(start as *mut c_void, len, old | libc::PROT_WRITE) } != 0 {
            let e = std::io::Error::last_os_error();
            put_back(&restore);
            return Err(format!("mprotect {start:#x}: {e}"));
        }
    }
    // SAFETY: the pages are writable now; the caller guarantees nobody races the write.
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), addr as *mut u8, bytes.len()) };
    put_back(&restore);
    Ok(())
}

fn put_back(restore: &[(usize, usize, libc::c_int)]) {
    for &(start, len, old) in restore {
        // SAFETY: the same page-aligned ranges made writable above, given their old protection.
        unsafe { libc::mprotect(start as *mut c_void, len, old) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_succeed_on_mapped_memory_and_fail_elsewhere() {
        let value: u64 = 0x1122_3344_5566_7788;
        let mem = ProcessMemory;
        assert_eq!(
            mem.word(std::ptr::from_ref(&value) as usize),
            Some(0x1122_3344_5566_7788)
        );
        assert_eq!(mem.word(0), None, "null");
        assert_eq!(mem.word(8), None, "the first page is never mapped");
        assert!(mem.read(0, &mut []), "an empty read always succeeds");
    }

    /// A read-only page is written through and keeps its protection afterwards.
    #[test]
    fn a_read_only_page_is_written_and_protected_again() {
        let page = page_size();
        // SAFETY: a fresh anonymous private mapping of one page, unmapped at the end.
        let p = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                page,
                libc::PROT_READ,
                libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
                -1,
                0,
            )
        };
        assert_ne!(p, libc::MAP_FAILED);
        let at = p as usize + 16;
        // SAFETY: `at` lies inside the page just mapped; no other thread knows about it.
        unsafe { write_protected(at, &0xdead_beef_u64.to_le_bytes()) }.unwrap();
        assert_eq!(ProcessMemory.word(at), Some(0xdead_beef));
        let maps = self_maps().unwrap();
        let m = maps::containing(&maps, at).unwrap();
        assert!(m.perms.read && !m.perms.write, "read-only again: {m:?}");
        // SAFETY: unmapping the page mapped above.
        unsafe { libc::munmap(p, page) };
    }

    #[test]
    fn this_test_binary_s_own_image_is_found() {
        let exe = std::fs::read_link("/proc/self/exe").unwrap();
        let exe = exe.to_str().unwrap();
        let maps = self_maps().unwrap();
        let base = maps::image_base(&maps, exe).expect("the test binary is mapped");
        let mut head = [0u8; 64];
        assert!(ProcessMemory.read(base, &mut head));
        let h = super::super::elf::header(&head).unwrap();
        assert!(h.phnum > 0);
        assert!(!maps::executable_ranges(&maps, exe).is_empty());
    }
}

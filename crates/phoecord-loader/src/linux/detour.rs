//! The inline detour on Linux x86-64 (task 3.4.3): what `retour::RawDetour` does on Windows.
//!
//! `retour` 0.3 no longer builds for x86-64 Linux, so the loader brings its own, with the same
//! shape (`new`, `trampoline`, `enable`, `disable`, `is_enabled`) so `crate::hook` drives both:
//!
//! - **Near page.** One page is mapped within ±2 GB of the target, found among the gaps of
//!   `/proc/self/maps`. It holds the relay (`jmp [rip]` to the detour, which may be anywhere) and
//!   the trampoline.
//! - **Trampoline.** The target's first instructions, at least 5 bytes, decoded and re-encoded at
//!   the trampoline's address by iced's block encoder (RIP-relative operands and branches fixed
//!   up), then a jump back to the first instruction not copied. A target outside executable
//!   memory, a function shorter than that, or one whose first bytes do not decode, is refused.
//! - **Patch.** `jmp rel32` from the target to the relay, 5 bytes. Everything it needs (the bytes,
//!   the pages and the protection to put back) is computed in [`RawDetour::new`]: inside the
//!   window where the other threads are held (`crate::linux::suspend`) `enable` and `disable`
//!   only call `mprotect` and copy, with no allocation and no lock.
//!
//! The near page is never unmapped: a thread may still be on its way through the trampoline when
//! a detour is dropped, and a page is cheap.
//!
//! [`redirect_call`] changes one call instead of a function (3.4.4, the Linux side of
//! `hooks::context_menu::redirect_call`): a `call rel32` goes to a near `jmp [rip]`, a
//! `call [rip + slot]` (how the client calls through its GOT) to a near slot of ours; only the
//! call's last four bytes are written, with the other threads held.

use super::{maps, memory};
use iced_x86::{
    BlockEncoder, BlockEncoderOptions, Code, Decoder, DecoderOptions, FlowControl, Instruction,
    InstructionBlock,
};
use std::ffi::c_void;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};

/// Bytes the patch at the target takes: `jmp rel32`.
const PATCH: usize = 5;
/// The most bytes of the target read to decode the copied instructions.
const READ: usize = 32;
/// The near page's size; one page per detour.
const PAGE: usize = 0x1000;
/// Where the trampoline starts in the near page (the relay is at 0, 14 bytes).
const TRAMPOLINE_AT: usize = 16;
/// How far a `rel32` reaches, kept a page short of it.
const REACH: usize = 0x7fff_0000;

/// Why a detour could not be made or switched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DetourError {
    /// Making it: the target or the near page.
    Setup(String),
    /// Switching it, inside the held window: a fixed text, no allocation.
    Patch(&'static str),
}

impl fmt::Display for DetourError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DetourError::Setup(s) => f.write_str(s),
            DetourError::Patch(s) => f.write_str(s),
        }
    }
}

impl std::error::Error for DetourError {}

fn setup(s: impl Into<String>) -> DetourError {
    DetourError::Setup(s.into())
}

/// The instructions to copy from the start of `code` (at `ip`): whole instructions covering at
/// least [`PATCH`] bytes. A return, an indirect jump or an interrupt before that means a function
/// too short to patch.
pub fn prologue(code: &[u8], ip: u64) -> Result<Vec<Instruction>, DetourError> {
    let mut d = Decoder::with_ip(64, code, ip, DecoderOptions::NONE);
    let mut out = Vec::new();
    let mut len = 0usize;
    while len < PATCH {
        if !d.can_decode() {
            return Err(setup(
                "the target's first bytes end before a whole instruction",
            ));
        }
        let i = d.decode();
        if i.is_invalid() {
            return Err(setup(format!("no valid instruction at {:#x}", i.ip())));
        }
        len += i.len();
        let ends = matches!(
            i.flow_control(),
            FlowControl::Return | FlowControl::IndirectBranch | FlowControl::Interrupt
        );
        out.push(i);
        if ends && len < PATCH {
            return Err(setup(format!(
                "the function at {ip:#x} ends after {len} bytes, too short for a 5-byte jump"
            )));
        }
    }
    Ok(out)
}

/// The trampoline's bytes at `at`: `prologue` re-encoded there, then a jump back to `resume`.
pub fn trampoline(prologue: &[Instruction], at: u64, resume: u64) -> Result<Vec<u8>, DetourError> {
    let mut all = prologue.to_vec();
    let back = Instruction::with_branch(Code::Jmp_rel32_64, resume)
        .map_err(|e| setup(format!("jump back: {e}")))?;
    all.push(back);
    let block = InstructionBlock::new(&all, at);
    BlockEncoder::encode(64, block, BlockEncoderOptions::NONE)
        .map(|r| r.code_buffer)
        .map_err(|e| setup(format!("cannot relocate the prologue: {e}")))
}

/// `jmp rel32` at `from` to `to`.
pub fn jmp_rel32(from: usize, to: usize) -> Option<[u8; PATCH]> {
    let rel = i32::try_from((to as i64).wrapping_sub(from as i64 + PATCH as i64)).ok()?;
    let mut b = [0xe9, 0, 0, 0, 0];
    b[1..].copy_from_slice(&rel.to_le_bytes());
    Some(b)
}

/// `jmp qword ptr [rip]` and the address: 14 bytes that reach anywhere.
fn jmp_abs(to: usize) -> [u8; 14] {
    let mut b = [0xff, 0x25, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    b[6..].copy_from_slice(&(to as u64).to_le_bytes());
    b
}

/// Page-aligned addresses within reach of `target` where nothing is mapped, nearest first.
pub fn near_free(maps: &[maps::Mapping], target: usize) -> Vec<usize> {
    let lo = target
        .saturating_sub(REACH)
        .next_multiple_of(PAGE)
        .max(0x10000);
    let hi = target.saturating_add(REACH);
    let mut gaps = Vec::new();
    let mut prev_end = 0usize;
    for m in maps.iter().chain(std::iter::once(&maps::Mapping {
        start: usize::MAX & !(PAGE - 1),
        end: usize::MAX,
        perms: maps::Perms::default(),
        offset: 0,
        path: None,
    })) {
        let (start, end) = (prev_end.max(lo), m.start.min(hi));
        if end > start && end - start >= PAGE {
            // The page of the gap closest to the target.
            let page = if start >= target {
                start.next_multiple_of(PAGE)
            } else {
                (end - PAGE) & !(PAGE - 1)
            };
            if page >= start && page + PAGE <= end {
                gaps.push(page);
            }
        }
        prev_end = prev_end.max(m.end);
    }
    gaps.sort_by_key(|&p| p.abs_diff(target));
    gaps
}

/// One fresh read-write page at `hint` exactly, or `None`.
fn map_at(hint: usize) -> Option<usize> {
    // SAFETY: an anonymous private mapping; the hint is only a hint (no `MAP_FIXED`), so nothing
    // mapped is replaced, and a page placed elsewhere is unmapped at once.
    unsafe {
        let p = libc::mmap(
            hint as *mut c_void,
            PAGE,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
            -1,
            0,
        );
        if p == libc::MAP_FAILED {
            return None;
        }
        if p as usize != hint {
            libc::munmap(p, PAGE);
            return None;
        }
        Some(p as usize)
    }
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

/// One prepared detour of a function in this process.
pub struct RawDetour {
    target: usize,
    trampoline: usize,
    patch: [u8; PATCH],
    original: [u8; PATCH],
    /// The target's pages (one or two: the patch may cross a page boundary) and their protection.
    pages: [(usize, libc::c_int); 2],
    page_count: usize,
    enabled: AtomicBool,
}

impl RawDetour {
    /// Prepares a detour from `target` to `detour`; nothing is patched until [`enable`].
    ///
    /// # Safety
    /// `target` must be the entry of a function of this process; `detour` a function with the
    /// same signature and ABI.
    ///
    /// [`enable`]: RawDetour::enable
    pub unsafe fn new(target: *const (), detour: *const ()) -> Result<RawDetour, DetourError> {
        let target = target as usize;
        let maps = memory::self_maps().map_err(|e| setup(format!("/proc/self/maps: {e}")))?;
        // Only code: a target in a mapping without execute permission is not a function.
        if !maps::containing(&maps, target).is_some_and(|m| m.perms.exec) {
            return Err(setup(format!("{target:#x} is not in executable memory")));
        }
        let mut code = [0u8; READ];
        // The function may end near the end of its mapping: read what is there.
        let readable = (PATCH..=READ)
            .rev()
            .find(|&n| maps::readable(&maps, target..target + n))
            .ok_or_else(|| setup(format!("{target:#x} is not readable code")))?;
        if !memory::ProcessMemory.read(target, &mut code[..readable]) {
            return Err(setup(format!("cannot read {target:#x}")));
        }
        let prologue = prologue(&code[..readable], target as u64)?;
        let copied: usize = prologue.iter().map(Instruction::len).sum();
        let mut original = [0u8; PATCH];
        original.copy_from_slice(&code[..PATCH]);

        let page = near_free(&maps, target)
            .into_iter()
            .take(64)
            .find_map(map_at)
            .ok_or_else(|| setup(format!("no free page within 2 GB of {target:#x}")))?;
        let tramp_at = page + TRAMPOLINE_AT;
        let built =
            trampoline(&prologue, tramp_at as u64, (target + copied) as u64).and_then(|t| {
                (TRAMPOLINE_AT + t.len() <= PAGE)
                    .then_some(t)
                    .ok_or_else(|| setup("the trampoline does not fit its page"))
            });
        let relay = jmp_abs(detour as usize);
        let patch = jmp_rel32(target, page).ok_or_else(|| setup("the relay is out of reach"));
        let (tramp, patch) = match (built, patch) {
            (Ok(t), Ok(p)) => (t, p),
            (Err(e), _) | (_, Err(e)) => {
                // SAFETY: the page mapped above, not handed out to anyone.
                unsafe { libc::munmap(page as *mut c_void, PAGE) };
                return Err(e);
            }
        };
        // SAFETY: `page` is a fresh read-write page of `PAGE` bytes; both writes fit in it
        // (checked above); it is made read-execute before anything can jump into it.
        unsafe {
            std::ptr::copy_nonoverlapping(relay.as_ptr(), page as *mut u8, relay.len());
            std::ptr::copy_nonoverlapping(tramp.as_ptr(), tramp_at as *mut u8, tramp.len());
            if libc::mprotect(page as *mut c_void, PAGE, libc::PROT_READ | libc::PROT_EXEC) != 0 {
                libc::munmap(page as *mut c_void, PAGE);
                return Err(setup("cannot make the trampoline executable"));
            }
        }

        let first = target & !(PAGE - 1);
        let last = (target + PATCH - 1) & !(PAGE - 1);
        let mut pages = [(0usize, 0); 2];
        let mut page_count = 0;
        for p in [first, last] {
            if page_count > 0 && pages[page_count - 1].0 == p {
                continue;
            }
            let m =
                maps::containing(&maps, p).ok_or_else(|| setup(format!("{p:#x} is not mapped")))?;
            pages[page_count] = (p, prot(m.perms));
            page_count += 1;
        }
        Ok(RawDetour {
            target,
            trampoline: tramp_at,
            patch,
            original,
            pages,
            page_count,
            enabled: AtomicBool::new(false),
        })
    }

    /// Entry of the relocated original function.
    pub fn trampoline(&self) -> &() {
        // SAFETY: `trampoline` is the address of the code in the near page, which is never
        // unmapped; `()` is zero-sized, so the reference reads nothing.
        unsafe { &*(self.trampoline as *const ()) }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Acquire)
    }

    /// Writes `bytes` over the target's first bytes, the pages made writable for the copy.
    ///
    /// # Safety
    /// No other thread may execute the first bytes of the target meanwhile.
    unsafe fn write(&self, bytes: &[u8; PATCH]) -> Result<(), DetourError> {
        let pages = &self.pages[..self.page_count];
        for &(p, old) in pages {
            // SAFETY: a page of this process's own code, listed in `/proc/self/maps` when the
            // detour was made. Writable and still executable first, so a thread of the caller's
            // that happens to run in the same page is not hurt; without execute only if the
            // kernel refuses the first (the others are held, so no code runs there).
            let ok = unsafe {
                libc::mprotect(p as *mut c_void, PAGE, old | libc::PROT_WRITE) == 0
                    || libc::mprotect(p as *mut c_void, PAGE, libc::PROT_READ | libc::PROT_WRITE)
                        == 0
            };
            if !ok {
                self.put_back();
                return Err(DetourError::Patch("cannot make the target writable"));
            }
        }
        // SAFETY: the pages are writable now; the caller keeps every other thread out.
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), self.target as *mut u8, PATCH);
        }
        self.put_back();
        Ok(())
    }

    fn put_back(&self) {
        for &(p, old) in &self.pages[..self.page_count] {
            // SAFETY: the same pages, given the protection they had.
            unsafe { libc::mprotect(p as *mut c_void, PAGE, old) };
        }
    }

    /// Jumps the target to the detour.
    ///
    /// # Safety
    /// Every other thread must be held and none may execute inside the patch site.
    pub unsafe fn enable(&self) -> Result<(), DetourError> {
        if self.is_enabled() {
            return Ok(());
        }
        // SAFETY: forwarded from the caller's contract.
        unsafe { self.write(&self.patch)? };
        self.enabled.store(true, Ordering::Release);
        Ok(())
    }

    /// Puts the target's own first bytes back.
    ///
    /// # Safety
    /// As [`RawDetour::enable`].
    pub unsafe fn disable(&self) -> Result<(), DetourError> {
        if !self.is_enabled() {
            return Ok(());
        }
        // SAFETY: forwarded from the caller's contract.
        unsafe { self.write(&self.original)? };
        self.enabled.store(false, Ordering::Release);
        Ok(())
    }
}

/// A call instruction of the client's whose target can be changed in its last four bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallSite {
    /// `call rel32` (`E8`, 5 bytes) to this function.
    Direct(usize),
    /// `call [rip + disp32]` (`FF 15`, 6 bytes) through the pointer at this address, as Phoenix on
    /// Linux calls most functions (a GOT slot).
    Slot(usize),
}

impl CallSite {
    /// The call at the start of `code`, which is at address `at`.
    pub fn decode(code: &[u8], at: usize) -> Option<CallSite> {
        let rel = |from: usize| -> Option<i32> {
            Some(i32::from_le_bytes(
                code.get(from..from + 4)?.try_into().ok()?,
            ))
        };
        match code {
            [0xE8, ..] => Some(CallSite::Direct(
                (at + 5).wrapping_add_signed(rel(1)? as isize),
            )),
            [0xFF, 0x15, ..] => Some(CallSite::Slot(
                (at + 6).wrapping_add_signed(rel(2)? as isize),
            )),
            _ => None,
        }
    }

    /// The instruction's length.
    pub fn size(self) -> usize {
        match self {
            CallSite::Direct(_) => 5,
            CallSite::Slot(_) => 6,
        }
    }
}

/// The most bytes [`patch_code`] writes at once.
const PATCH_MOST: usize = 16;

/// Bytes to write over the client's code, with what its pages need. Computed before the other
/// threads are held, so writing allocates nothing.
struct CodePatch {
    at: usize,
    bytes: [u8; PATCH_MOST],
    len: usize,
    page: usize,
    pages: usize,
    prot: libc::c_int,
}

impl CodePatch {
    /// # Safety
    /// Every other thread must be held and none may execute the bytes meanwhile.
    unsafe fn apply(&self) -> bool {
        let page = self.page as *mut c_void;
        let len = self.pages * PAGE;
        // SAFETY: the client's own code pages, listed in `/proc/self/maps` when the patch was
        // made; given their protection back right after the copy.
        unsafe {
            if libc::mprotect(page, len, self.prot | libc::PROT_WRITE) != 0
                && libc::mprotect(page, len, libc::PROT_READ | libc::PROT_WRITE) != 0
            {
                return false;
            }
            std::ptr::copy_nonoverlapping(self.bytes.as_ptr(), self.at as *mut u8, self.len);
            libc::mprotect(page, len, self.prot);
        }
        true
    }
}

/// Writes `bytes` (at most 16) over the client's code at `at`, with the other threads held and
/// none of them inside `site..site + 16`.
///
/// # Safety
/// `at..at + bytes.len()` must be code of the client's whose new bytes are whole instructions that
/// keep the code around them valid.
pub unsafe fn patch_code(
    site: usize,
    at: usize,
    bytes: &[u8],
) -> Result<(), crate::hook::HookError> {
    use crate::hook::HookError;
    if bytes.is_empty() || bytes.len() > PATCH_MOST {
        return Err(HookError::Detour(format!("{} bytes to patch", bytes.len())));
    }
    let maps =
        memory::self_maps().map_err(|e| HookError::Detour(format!("/proc/self/maps: {e}")))?;
    let first = at & !(PAGE - 1);
    let last = (at + bytes.len() - 1) & !(PAGE - 1);
    let m = maps::containing(&maps, first)
        .filter(|m| m.perms.exec && m.end >= last + PAGE)
        .ok_or_else(|| HookError::Detour(format!("{at:#x} is not in executable memory")))?;
    let mut patch = CodePatch {
        at,
        bytes: [0; PATCH_MOST],
        len: bytes.len(),
        page: first,
        pages: 1 + (last - first) / PAGE,
        prot: prot(m.perms),
    };
    patch.bytes[..bytes.len()].copy_from_slice(bytes);
    let patched = crate::hook::while_suspended(&[site], || {
        // SAFETY: every other thread is held and none is inside the patched bytes.
        unsafe { patch.apply() }
    })?;
    if !patched {
        return Err(HookError::Detour(
            "the code could not be made writable".into(),
        ));
    }
    Ok(())
}

/// A page of ours within reach of `near` holding `bytes` at its start, then given `protection`.
pub fn near_page(
    near: usize,
    bytes: &[u8],
    protection: libc::c_int,
) -> Result<usize, crate::hook::HookError> {
    use crate::hook::HookError;
    if bytes.len() > PAGE {
        return Err(HookError::Detour("too much for one page".into()));
    }
    let maps =
        memory::self_maps().map_err(|e| HookError::Detour(format!("/proc/self/maps: {e}")))?;
    let page = near_free(&maps, near)
        .into_iter()
        .take(64)
        .find_map(map_at)
        .ok_or_else(|| HookError::Detour(format!("no free page within 2 GB of {near:#x}")))?;
    // SAFETY: `page` is a fresh read-write page of ours, at least as large as `bytes`.
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), page as *mut u8, bytes.len()) };
    // SAFETY: the page mapped above, of ours.
    if unsafe { libc::mprotect(page as *mut c_void, PAGE, protection) } != 0 {
        // SAFETY: as above; nothing points at it yet.
        unsafe { libc::munmap(page as *mut c_void, PAGE) };
        return Err(HookError::Detour("cannot protect the page".into()));
    }
    Ok(page)
}

/// `rel32` from the end of an instruction at `end` to `to`.
pub fn rel32(end: usize, to: usize) -> Option<i32> {
    i32::try_from((to as i64).wrapping_sub(end as i64)).ok()
}

/// Points the call at `site` (`call rel32` or `call [rip + disp32]`) to `to`, through a page of
/// ours within its reach: a `jmp [rip]` for a direct call, a pointer for a slot call. Returns the
/// function the call went to.
///
/// # Safety
/// `site` must be a call instruction in the client's code, and `to` a function with the callee's
/// signature and ABI.
pub unsafe fn redirect_call(site: usize, to: usize) -> Result<usize, crate::hook::HookError> {
    use crate::hook::HookError;
    let mut code = [0u8; 6];
    if !memory::ProcessMemory.read(site, &mut code) {
        return Err(HookError::Detour(format!(
            "cannot read the call at {site:#x}"
        )));
    }
    let call = CallSite::decode(&code, site).ok_or_else(|| {
        HookError::Detour(format!("the call to redirect is not one ({code:02x?})"))
    })?;
    let (old, page) = match call {
        CallSite::Direct(target) => (
            target,
            near_page(site, &jmp_abs(to), libc::PROT_READ | libc::PROT_EXEC)?,
        ),
        CallSite::Slot(slot) => (
            memory::ProcessMemory
                .word(slot)
                .ok_or_else(|| HookError::Detour(format!("cannot read the slot at {slot:#x}")))?,
            near_page(site, &(to as u64).to_le_bytes(), libc::PROT_READ)?,
        ),
    };
    let rel = rel32(site + call.size(), page)
        .ok_or_else(|| HookError::Detour("the page is out of the call's reach".into()))?;
    // SAFETY: the call's operand, four bytes; the call stays a call, to our page.
    unsafe { patch_code(site, site + call.size() - 4, &rel.to_le_bytes())? };
    Ok(old)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calls_are_read_direct_and_through_a_slot() {
        // call rel32 +0x10 at 0x1000: to 0x1015.
        assert_eq!(
            CallSite::decode(&[0xE8, 0x10, 0, 0, 0], 0x1000),
            Some(CallSite::Direct(0x1015))
        );
        // call [rip - 0x10] at 0x2000: the slot at 0x2006 - 0x10.
        let slot = CallSite::decode(&[0xFF, 0x15, 0xF0, 0xFF, 0xFF, 0xFF], 0x2000);
        assert_eq!(slot, Some(CallSite::Slot(0x1FF6)));
        assert_eq!(slot.map(CallSite::size), Some(6));
        // call rax, and a cut-short call, are not.
        assert_eq!(CallSite::decode(&[0xFF, 0xD0], 0x1000), None);
        assert_eq!(CallSite::decode(&[0xE8, 0x10], 0x1000), None);
    }

    #[test]
    fn a_slot_call_is_redirected_and_reports_its_old_target() {
        use std::sync::atomic::AtomicUsize;
        static CALLED: AtomicUsize = AtomicUsize::new(0);
        extern "C" fn old() -> usize {
            1
        }
        extern "C" fn new() -> usize {
            CALLED.fetch_add(1, Ordering::SeqCst);
            2
        }
        // An executable page holding `call [rip + 2]; ret; nop; <old>` turned into a function.
        // SAFETY: a fresh anonymous page of ours.
        let page = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                PAGE,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
                -1,
                0,
            )
        };
        assert_ne!(page, libc::MAP_FAILED);
        type F = extern "C" fn() -> usize;
        let (old, new) = (old as F as usize, new as F as usize);
        let at = page as usize;
        let mut code = vec![0xFF, 0x15, 0x02, 0, 0, 0, 0xC3, 0x90];
        code.extend((old as u64).to_le_bytes());
        // SAFETY: the page mapped above; made read-execute before it runs.
        unsafe {
            std::ptr::copy_nonoverlapping(code.as_ptr(), at as *mut u8, code.len());
            assert_eq!(
                libc::mprotect(page, PAGE, libc::PROT_READ | libc::PROT_EXEC),
                0
            );
        }
        // SAFETY: `at` is the code above: a function without arguments returning a word.
        let run: extern "C" fn() -> usize = unsafe { std::mem::transmute(at) };
        assert_eq!(run(), 1);
        // SAFETY: `at` is a slot call, and `new` has the callee's signature.
        let was = unsafe { redirect_call(at, new) }.unwrap();
        assert_eq!(was, old);
        assert_eq!(run(), 2);
        assert_eq!(CALLED.load(Ordering::SeqCst), 1);
        // SAFETY: the page mapped above, not run again.
        unsafe { libc::munmap(page, PAGE) };
    }

    #[test]
    fn a_prologue_covers_five_bytes_in_whole_instructions() {
        // push rbp; mov rbp, rsp; sub rsp, 0x20; ...
        let code = [0x55, 0x48, 0x89, 0xe5, 0x48, 0x83, 0xec, 0x20, 0xc3];
        let p = prologue(&code, 0x1000).unwrap();
        assert_eq!(p.len(), 3, "1 + 3 + 4 bytes");
        // ret straight away: too short.
        assert!(prologue(&[0xc3, 0x90, 0x90, 0x90, 0x90], 0x1000).is_err());
        // lea eax, [rdi+rdi+1]; ret: exactly five bytes, the ret copied along.
        let p = prologue(&[0x8d, 0x44, 0x3f, 0x01, 0xc3], 0x1000).unwrap();
        assert_eq!(p.len(), 2);
        assert!(prologue(&[0x48], 0x1000).is_err(), "cut short");
    }

    #[test]
    fn rip_relative_operands_are_fixed_up_in_the_trampoline() {
        // lea rax, [rip + 0x100] at 0x10_0000: points at 0x10_0107.
        let code = [0x48, 0x8d, 0x05, 0x00, 0x01, 0x00, 0x00];
        let p = prologue(&code, 0x10_0000).unwrap();
        let t = trampoline(&p, 0x20_0000, 0x10_0007).unwrap();
        let mut d = Decoder::with_ip(64, &t, 0x20_0000, DecoderOptions::NONE);
        let lea = d.decode();
        assert_eq!(
            lea.memory_displacement64(),
            0x10_0107,
            "same target from the new place"
        );
        let back = d.decode();
        assert_eq!(back.near_branch_target(), 0x10_0007);
    }

    #[test]
    fn jumps_reach_two_gigabytes_only() {
        assert_eq!(jmp_rel32(0x1000, 0x1005), Some([0xe9, 0, 0, 0, 0]));
        assert_eq!(
            jmp_rel32(0x1000, 0x1000),
            Some([0xe9, 0xfb, 0xff, 0xff, 0xff])
        );
        assert_eq!(jmp_rel32(0x1000, 0x1_0000_1000), None);
    }

    #[test]
    fn free_pages_near_the_target_come_from_the_gaps() {
        let maps = maps::parse(
            "100000-200000 r-xp 0 0:0 0 /x\n\
             300000-400000 rw-p 0 0:0 0\n",
        );
        let near = near_free(&maps, 0x150000);
        assert!(!near.is_empty());
        for p in &near {
            assert_eq!(p % PAGE, 0);
            assert!(p.abs_diff(0x150000) < REACH);
            assert!(
                maps.iter().all(|m| p + PAGE <= m.start || *p >= m.end),
                "{p:#x} overlaps a mapping"
            );
        }
        assert_eq!(
            near[0], 0xff000,
            "nearest first: the page right below the code"
        );
        assert!(near.contains(&0x200000), "the gap right after the code");
    }
}

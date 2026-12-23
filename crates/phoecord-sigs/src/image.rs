use std::{
    borrow::Cow,
    collections::HashMap,
    fmt,
    path::Path,
    sync::{LazyLock, PoisonError},
};

use memchr::memmem;

use crate::pattern::Pattern;

const NT_GNU_BUILD_ID: u32 = 3;

/// The `NT_GNU_BUILD_ID` note of an ELF module, 1 to 32 bytes.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct BuildId {
    len: u8,
    bytes: [u8; 32],
}

impl BuildId {
    #[must_use]
    pub fn from_bytes(id: &[u8]) -> Option<Self> {
        if id.is_empty() || id.len() > 32 {
            return None;
        }
        let mut bytes = [0; 32];
        bytes[..id.len()].copy_from_slice(id);
        Some(Self {
            len: u8::try_from(id.len()).ok()?,
            bytes,
        })
    }

    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes[..usize::from(self.len)]
    }

    /// Reads the GNU build ID out of the contents of a `PT_NOTE` segment.
    #[must_use]
    pub fn from_notes(mut notes: &[u8]) -> Option<Self> {
        let word = |bytes: &[u8], at: usize| -> Option<u32> {
            Some(u32::from_ne_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
        };
        let align4 = |len: u32| (len as usize).next_multiple_of(4);
        while notes.len() >= 12 {
            let (name_len, desc_len, kind) = (word(notes, 0)?, word(notes, 4)?, word(notes, 8)?);
            let name = notes.get(12..12 + name_len as usize)?;
            let desc_at = 12 + align4(name_len);
            let desc = notes.get(desc_at..desc_at + desc_len as usize)?;
            if kind == NT_GNU_BUILD_ID && name == b"GNU\0" {
                return Self::from_bytes(desc);
            }
            notes = notes.get(desc_at + align4(desc_len)..)?;
        }
        None
    }
}

impl fmt::Display for BuildId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.as_bytes()
            .iter()
            .try_for_each(|byte| write!(formatter, "{byte:02x}"))
    }
}

impl fmt::Debug for BuildId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "BuildId({self})")
    }
}

/// One readable `PT_LOAD` segment at its runtime address.
pub struct Segment<'a> {
    pub addr: usize,
    pub bytes: Cow<'a, [u8]>,
    pub executable: bool,
    pub writable: bool,
}

impl Segment<'_> {
    #[must_use]
    pub fn contains(&self, addr: usize) -> bool {
        (self.addr..self.addr + self.bytes.len()).contains(&addr)
    }
}

/// A loaded or offline binary module (ELF or PE), mapped with its relative
/// relocations applied so pointer slots hold the addresses code would see.
pub struct Image<'a> {
    pub path: String,
    pub format: Format,
    pub build_id: Option<BuildId>,
    pub segments: Vec<Segment<'a>>,
    /// Address of `.eh_frame_hdr`, from `PT_GNU_EH_FRAME`.
    pub eh_frame_hdr: Option<usize>,
    /// `.ARM.exidx` address and byte length, from `PT_ARM_EXIDX`. ARM32 unwinds
    /// through this table, so it carries the function starts `.eh_frame_hdr`
    /// holds on other targets.
    pub arm_exidx: Option<(usize, usize)>,
    /// PE64 exception directory, the function table on Windows.
    pub pdata: Option<Pdata>,
    /// Width of a pointer in this image, 4 for 32-bit and 8 for 64-bit. A file
    /// parsed offline keeps the target's width, not the host's.
    pub pointer_width: usize,
    /// Mach-O `LC_FUNCTION_STARTS`, the only function table a Mach-O carries
    /// without parsing `__unwind_info`.
    pub function_starts: Option<FunctionStarts>,
    pub data_hits: DataHits,
}

/// The object format an image was loaded from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Elf,
    MachO,
    Pe,
}

/// Most threads one byte search runs on. `memmem` is bound by memory
/// bandwidth, which stops paying for more threads past about 8 (measured on
/// an M5 Pro).
static SEARCH_THREADS: LazyLock<usize> = LazyLock::new(|| {
    std::thread::available_parallelism().map_or(1, |threads| threads.get().min(8))
});

/// [`Image::find_data`]'s results by needle. Locators share anchor strings,
/// so a cold start would otherwise scan the whole image for one several times.
#[derive(Default)]
pub struct DataHits(std::sync::Mutex<HashMap<Box<[u8]>, Vec<usize>>>);

/// Where an image's `LC_FUNCTION_STARTS` data sits, decoded on first use, since
/// dyld reports hundreds of images and only the target is ever searched.
pub struct FunctionStarts {
    /// Address of the ULEB128 deltas, readable through [`Image::read`].
    pub data: usize,
    pub len: usize,
    /// `__TEXT`'s address, which the first delta counts from.
    pub text: usize,
    decoded: std::sync::OnceLock<Vec<usize>>,
}

impl FunctionStarts {
    #[must_use]
    pub const fn new(data: usize, len: usize, text: usize) -> Self {
        Self {
            data,
            len,
            text,
            decoded: std::sync::OnceLock::new(),
        }
    }

    /// The sorted starts, empty when the data is not mapped.
    fn starts(&self, image: &Image<'_>) -> &[usize] {
        self.decoded.get_or_init(|| {
            let Some(bytes) = image.read(self.data, self.len) else {
                return Vec::new();
            };
            let mut starts = Vec::new();
            let (mut at, mut delta, mut shift) = (self.text, 0usize, 0u32);
            for &byte in bytes {
                delta |= usize::from(byte & 0x7F).checked_shl(shift).unwrap_or(0);
                shift += 7;
                if byte & 0x80 != 0 {
                    continue;
                }
                // A zero delta ends the list; the rest is padding.
                if delta == 0 {
                    break;
                }
                at = at.wrapping_add(delta);
                starts.push(at);
                (delta, shift) = (0, 0);
            }
            starts
        })
    }
}

impl Image<'_> {
    #[must_use]
    pub fn file_name(&self) -> &str {
        Path::new(&self.path)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(&self.path)
    }

    /// Addresses in executable segments where `pattern` matches.
    #[must_use]
    pub fn scan(&self, pattern: Pattern) -> Vec<usize> {
        self.segments
            .iter()
            .filter(|segment| segment.executable)
            .flat_map(|segment| {
                pattern
                    .find_in(&segment.bytes)
                    .into_iter()
                    .map(|offset| segment.addr + offset)
            })
            .collect()
    }

    /// `(field, target)` for each 32-bit displacement in executable segments
    /// that points into `targets` relative to its own end, as in x86-64
    /// RIP-relative `lea`, `mov` and `call`. Every offset is tried, so a hit
    /// can be noise, and an instruction with an immediate after its
    /// displacement is missed. Disassemble around a hit to confirm it.
    #[must_use]
    pub fn rip_refs(&self, targets: std::ops::Range<usize>) -> Vec<(usize, usize)> {
        let mut found = Vec::new();
        for segment in self.segments.iter().filter(|segment| segment.executable) {
            for (offset, window) in segment.bytes.windows(4).enumerate() {
                let rel = i32::from_le_bytes([window[0], window[1], window[2], window[3]]);
                let field = segment.addr + offset;
                if let Some(target) = (field + 4).checked_add_signed(rel as isize)
                    && targets.contains(&target)
                {
                    found.push((field, target));
                }
            }
        }
        found
    }

    /// Addresses of `needle` in any segment.
    #[must_use]
    pub fn find_bytes(&self, needle: &[u8]) -> Vec<usize> {
        self.find_in(needle, |_| true)
    }

    /// Addresses of `needle`, a string or constant kept in data, searched once
    /// per image. Mach-O skips its code sections, half the image, while ELF
    /// merges `.rodata` into code. Later calls get the first search's hits even
    /// after the loader rewrites those bytes.
    #[must_use]
    pub fn find_data(&self, needle: &[u8]) -> Vec<usize> {
        let lock = || {
            self.data_hits
                .0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
        };
        if let Some(hits) = lock().get(needle) {
            return hits.clone();
        }
        let hits = self.find_in(needle, |segment| {
            self.format != Format::MachO || !segment.executable
        });
        lock().insert(needle.into(), hits.clone());
        hits
    }

    /// [`Image::find_bytes`], lazily in address order, so a caller can stop at
    /// the first hit it accepts instead of scanning (and faulting in) the rest.
    pub fn find_bytes_iter<'a>(&'a self, needle: &'a [u8]) -> impl Iterator<Item = usize> + 'a {
        self.segments.iter().flat_map(move |segment| {
            memmem::find_iter(&segment.bytes, needle).map(move |offset| segment.addr + offset)
        })
    }

    /// Pointer-aligned slots in non-executable segments that hold `target`.
    #[must_use]
    pub fn pointers_to(&self, target: usize) -> Vec<usize> {
        let width = self.pointer_width;
        self.find_in(&target.to_le_bytes()[..width], |segment| {
            !segment.executable
        })
        .into_iter()
        .filter(|slot| slot % width == 0)
        .collect()
    }

    fn find_in(&self, needle: &[u8], keep: impl Fn(&Segment<'_>) -> bool) -> Vec<usize> {
        const PIECE: usize = 8 << 20;
        self.find_in_pieces(needle, keep, PIECE)
    }

    /// [`Image::find_in`] with the kept segments cut into `piece`-byte pieces
    /// that up to [`SEARCH_THREADS`] threads, one per `piece` bytes kept, take
    /// in turn. A piece's own matches are the serial scan's unless a match from
    /// the piece before runs into it, and then that piece is scanned again from
    /// the match's end, so the result never depends on thread timing.
    fn find_in_pieces(
        &self,
        needle: &[u8],
        keep: impl Fn(&Segment<'_>) -> bool,
        piece: usize,
    ) -> Vec<usize> {
        let finder = &memmem::Finder::new(needle);
        let segments = self
            .segments
            .iter()
            .filter(|segment| keep(segment))
            .collect::<Vec<_>>();
        if needle.is_empty() {
            return segments
                .iter()
                .flat_map(|segment| finder.find_iter(&segment.bytes).map(|at| segment.addr + at))
                .collect();
        }
        let pieces = segments
            .iter()
            .enumerate()
            .flat_map(|(index, segment)| {
                let len = segment.bytes.len();
                (0..len)
                    .step_by(piece.max(1))
                    .map(move |start| (index, start, start.saturating_add(piece).min(len)))
            })
            .collect::<Vec<_>>();
        // Every match starting in `from..end` of the piece's segment.
        let scan = |&(index, _, end): &(usize, usize, usize), from: usize| -> Vec<usize> {
            let bytes: &[u8] = &segments[index].bytes;
            let to = (end + needle.len() - 1).min(bytes.len());
            bytes.get(from..to).map_or_else(Vec::new, |hay| {
                finder.find_iter(hay).map(|at| from + at).collect()
            })
        };
        let found = pieces
            .iter()
            .map(|_| std::sync::OnceLock::new())
            .collect::<Vec<std::sync::OnceLock<Vec<usize>>>>();
        let taken = std::sync::atomic::AtomicUsize::new(0);
        let work = || {
            loop {
                let at = taken.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(piece) = pieces.get(at) else {
                    break;
                };
                drop(found[at].set(scan(piece, piece.1)));
            }
        };
        let kept = segments
            .iter()
            .map(|segment| segment.bytes.len())
            .sum::<usize>();
        std::thread::scope(|scope| {
            for _ in 1..SEARCH_THREADS.min(kept.div_ceil(piece.max(1))) {
                // A helper that cannot start leaves its share to this thread.
                drop(std::thread::Builder::new().spawn_scoped(scope, work));
            }
            work();
        });

        let mut out = Vec::new();
        let mut next = 0;
        for (piece, found) in pieces.iter().zip(&found) {
            let &(index, start, _) = piece;
            if start == 0 {
                next = 0;
            }
            let rescanned;
            let hits = match found.get() {
                Some(hits) if hits.first().is_none_or(|&hit| hit >= next) => hits,
                // Also a piece whose helper panicked.
                _ => {
                    rescanned = scan(piece, start.max(next));
                    &rescanned
                }
            };
            if let Some(&last) = hits.last() {
                next = last + needle.len();
            }
            out.extend(hits.iter().map(|hit| segments[index].addr + hit));
        }
        out
    }

    #[must_use]
    pub fn read(&self, addr: usize, len: usize) -> Option<&[u8]> {
        let segment = self
            .segments
            .iter()
            .find(|segment| segment.contains(addr))?;
        let offset = addr - segment.addr;
        segment.bytes.get(offset..offset + len)
    }

    #[must_use]
    pub fn read_usize(&self, addr: usize) -> Option<usize> {
        let bytes = self.read(addr, self.pointer_width)?;
        let mut word = [0u8; 8];
        word[..bytes.len()].copy_from_slice(bytes);
        usize::try_from(u64::from_le_bytes(word)).ok()
    }

    #[must_use]
    pub fn read_u32(&self, addr: usize) -> Option<u32> {
        Some(u32::from_le_bytes(self.read(addr, 4)?.try_into().ok()?))
    }

    #[must_use]
    pub fn is_code(&self, addr: usize) -> bool {
        self.segments
            .iter()
            .any(|segment| segment.executable && segment.contains(addr))
    }

    /// Every function the unwind table lists, as sorted `[start, end)`. A table
    /// that stores starts only ends each function at the next start.
    #[must_use]
    pub fn functions(&self) -> Vec<(usize, usize)> {
        let mut found = Vec::new();
        let starts: Vec<usize> = if let Some(starts) = &self.function_starts {
            starts.starts(self).to_vec()
        } else if let Some(pdata) = self.pdata {
            found.extend((0..pdata.count()).filter_map(|index| pdata.bounds(self, index)));
            found.sort_unstable();
            return found;
        } else if let Some((base, len)) = self.arm_exidx {
            (0..len / 8)
                .filter_map(|index| {
                    let at = base + index * 8;
                    let prel31 = (self.read_u32(at)? << 1).cast_signed() >> 1;
                    at.checked_add_signed(prel31 as isize)
                })
                .collect()
        } else if let Some(hdr) = self.eh_frame_hdr {
            let word = |at: usize| Some(i32::from_ne_bytes(self.read(at, 4)?.try_into().ok()?));
            let field = |at: usize| word(at).and_then(|rel| hdr.checked_add_signed(rel as isize));
            let count = word(hdr + 8).and_then(|count| usize::try_from(count).ok());
            for index in 0..count.unwrap_or(0) {
                let (Some(start), Some(fde)) =
                    (field(hdr + 12 + index * 8), field(hdr + 16 + index * 8))
                else {
                    continue;
                };
                if let Some(end) = self
                    .fde_range(fde, start)
                    .and_then(|len| start.checked_add(len))
                {
                    found.push((start, end));
                }
            }
            found.sort_unstable();
            return found;
        } else {
            return found;
        };
        let section_end = |start: usize| {
            self.segments
                .iter()
                .find(|segment| segment.executable && segment.contains(start))
                .map(|segment| segment.addr + segment.bytes.len())
        };
        let mut starts = starts;
        starts.sort_unstable();
        starts.dedup();
        for (index, &start) in starts.iter().enumerate() {
            let Some(limit) = section_end(start) else {
                continue;
            };
            let end = starts.get(index + 1).copied().unwrap_or(limit).min(limit);
            found.push((start, end));
        }
        found
    }

    /// Whether an unwind table starts a function at `addr`. Linkers often put
    /// `.rodata` in the executable segment, so [`Image::is_code`] alone accepts
    /// pointers to strings. Images without a search table fall back to it.
    #[must_use]
    pub fn is_function(&self, addr: usize) -> bool {
        if self.function_starts.is_some() {
            return self.function_containing(addr) == Some(addr);
        }
        if self.arm_exidx.is_none() && self.eh_frame_hdr.is_none() && self.pdata.is_none() {
            return self.is_code(addr);
        }
        // Thumb code pointers carry bit 0, and `.ARM.exidx` holds the even start.
        let start = if self.arm_exidx.is_some() {
            addr & !1
        } else {
            addr
        };
        self.function_containing(start) == Some(start)
    }

    /// Start of the last function at or below `addr` in the unwind table. The
    /// table holds starts only, so an address past a function's end still maps
    /// to it. ARM32 reads `.ARM.exidx`, PE64 reads `.pdata`, every other target
    /// `.eh_frame_hdr`.
    #[must_use]
    pub fn function_containing(&self, addr: usize) -> Option<usize> {
        if let Some(starts) = &self.function_starts {
            let starts = starts.starts(self);
            let index = starts
                .partition_point(|&start| start <= addr)
                .checked_sub(1)?;
            return Some(starts[index]);
        }

        if let Some(pdata) = self.pdata {
            return pdata.containing(self, addr).map(|(start, _)| start);
        }

        if let Some((base, len)) = self.arm_exidx {
            // Each 8-byte entry opens with a prel31 offset from it to its
            // function.
            let start = |index: usize| {
                let at = base + index * 8;
                let prel31 = (self.read_u32(at)? << 1).cast_signed() >> 1;
                at.checked_add_signed(prel31 as isize)
            };
            return start(last_at_or_below(len / 8, start, addr)?);
        }

        self.eh_frame_entry(addr).map(|(start, _)| start)
    }

    /// Exact `[start, end)` bounds of the function containing `addr`, from PE64
    /// `.pdata` or the FDE `.eh_frame_hdr` points at.
    #[must_use]
    pub fn function_bounds(&self, addr: usize) -> Option<(usize, usize)> {
        if let Some(starts) = &self.function_starts {
            // Each function ends where the next starts, or with its section.
            let starts = starts.starts(self);
            let index = starts
                .partition_point(|&start| start <= addr)
                .checked_sub(1)?;
            let section = self
                .segments
                .iter()
                .find(|segment| segment.executable && segment.contains(starts[index]))?;
            let end = starts
                .get(index + 1)
                .copied()
                .unwrap_or(usize::MAX)
                .min(section.addr + section.bytes.len());
            return (addr < end).then_some((starts[index], end));
        }
        if let Some(pdata) = self.pdata {
            return pdata.containing(self, addr);
        }
        let (start, fde) = self.eh_frame_entry(addr)?;
        let end = start.checked_add(self.fde_range(fde, start)?)?;
        (addr < end).then_some((start, end))
    }

    /// `(start, fde)` of the last `.eh_frame_hdr` search table entry at or below
    /// `addr`.
    fn eh_frame_entry(&self, addr: usize) -> Option<(usize, usize)> {
        const UDATA4: u8 = 0x03;
        const SDATA4: u8 = 0x0B;
        const DATAREL_SDATA4: u8 = 0x3B;
        let hdr = self.eh_frame_hdr?;
        let &[1, frame_encoding, UDATA4, DATAREL_SDATA4] = self.read(hdr, 4)? else {
            return None;
        };
        if !matches!(frame_encoding & 0x0F, UDATA4 | SDATA4) {
            return None;
        }
        let word = |at: usize| Some(i32::from_ne_bytes(self.read(at, 4)?.try_into().ok()?));
        let field = |at: usize| word(at).and_then(|rel| hdr.checked_add_signed(rel as isize));
        let count = usize::try_from(word(hdr + 8)?).ok()?;
        let start = |index: usize| field(hdr + 12 + index * 8);
        let index = last_at_or_below(count, start, addr)?;
        Some((start(index)?, field(hdr + 16 + index * 8)?))
    }

    /// The `pc_range` of the FDE at `fde`, in the pointer encoding its CIE's
    /// `R` augmentation names. Its `pc_begin` must decode to `start`.
    fn fde_range(&self, fde: usize, start: usize) -> Option<usize> {
        let cie = (fde + 4).checked_sub(self.read_u32(fde + 4)? as usize)?;
        if self.read_u32(cie)? >= 0xFFFF_FFF0 || self.read_u32(cie + 4)? != 0 {
            return None;
        }
        let mut at = cie + 9;
        let augmentation = self.read(cie + 9, 16)?;
        let augmentation = &augmentation[..augmentation.iter().position(|&b| b == 0)?];
        at += augmentation.len() + 1;
        self.uleb(&mut at)?; // code alignment
        self.uleb(&mut at)?; // data alignment
        if self.read(cie + 8, 1)? == [1] {
            at += 1;
        } else {
            self.uleb(&mut at)?;
        }
        let mut encoding = 0; // DW_EH_PE_absptr
        if augmentation.first() == Some(&b'z') {
            self.uleb(&mut at)?;
            for &kind in &augmentation[1..] {
                if kind == b'S' {
                    continue;
                }
                let enc = self.read(at, 1)?[0];
                at += 1;
                match kind {
                    b'R' => encoding = enc,
                    b'L' => {}
                    b'P' => at += pointer_size(enc, self.pointer_width)?,
                    _ => return None,
                }
            }
        }
        let size = pointer_size(encoding, self.pointer_width)?;
        let read = |at: usize| -> Option<i64> {
            let bytes = self.read(at, size)?;
            let mut word = [0u8; 8];
            word[..size].copy_from_slice(bytes);
            let raw = i64::from_le_bytes(word);
            // DW_EH_PE_sdata*
            Some(if encoding & 0x08 != 0 && size < 8 {
                raw << (64 - size * 8) >> (64 - size * 8)
            } else {
                raw
            })
        };
        let begin = match encoding & 0x70 {
            0x00 => usize::try_from(read(fde + 8)?).ok()?,
            0x10 => (fde + 8).checked_add_signed(isize::try_from(read(fde + 8)?).ok()?)?,
            _ => return None,
        };
        (begin == start).then_some(usize::try_from(read(fde + 8 + size)?).ok()?)
    }

    /// The landing pads of the function starting at `start`, sorted, from its FDE's LSDA (the
    /// `.gcc_except_table` call-site table): where the cleanup code an ELF function keeps inside
    /// its own range starts. Empty without an LSDA (task 3.4.2).
    #[must_use]
    pub fn landing_pads(&self, start: usize) -> Vec<usize> {
        let mut pads = self.lsda_pads(start).unwrap_or_default();
        pads.sort_unstable();
        pads.dedup();
        pads
    }

    fn lsda_pads(&self, start: usize) -> Option<Vec<usize>> {
        const OMIT: u8 = 0xFF;
        let (begin, fde) = self.eh_frame_entry(start)?;
        if begin != start {
            return None;
        }
        let cie = (fde + 4).checked_sub(self.read_u32(fde + 4)? as usize)?;
        if self.read_u32(cie)? >= 0xFFFF_FFF0 || self.read_u32(cie + 4)? != 0 {
            return None;
        }
        let augmentation = self.read(cie + 9, 16)?;
        let augmentation = &augmentation[..augmentation.iter().position(|&b| b == 0)?];
        if augmentation.first() != Some(&b'z') || !augmentation.contains(&b'L') {
            return None;
        }
        let mut at = cie + 9 + augmentation.len() + 1;
        self.uleb(&mut at)?; // code alignment
        self.uleb(&mut at)?; // data alignment
        if self.read(cie + 8, 1)? == [1] {
            at += 1;
        } else {
            self.uleb(&mut at)?;
        }
        self.uleb(&mut at)?; // augmentation length
        let (mut fde_encoding, mut lsda_encoding) = (0, OMIT);
        for &kind in &augmentation[1..] {
            if kind == b'S' {
                continue;
            }
            let enc = self.read(at, 1)?[0];
            at += 1;
            match kind {
                b'R' => fde_encoding = enc,
                b'L' => lsda_encoding = enc,
                b'P' => at += pointer_size(enc, self.pointer_width)?,
                _ => return None,
            }
        }
        // The FDE's augmentation data follows `pc_begin` and `pc_range`.
        let mut at = fde + 8 + 2 * pointer_size(fde_encoding, self.pointer_width)?;
        self.uleb(&mut at)?;
        // A zero pointer is no LSDA, whatever the encoding would make of it.
        if self
            .read(at, pointer_size(lsda_encoding, self.pointer_width)?)?
            .iter()
            .all(|&byte| byte == 0)
        {
            return None;
        }
        let lsda = self.encoded(&mut at, lsda_encoding)?;
        let mut at = lsda;
        let landing_base = match self.read(at, 1)?[0] {
            OMIT => {
                at += 1;
                start
            }
            enc => {
                at += 1;
                self.encoded(&mut at, enc)?
            }
        };
        if self.read(at, 1)?[0] != OMIT {
            at += 1;
            self.uleb(&mut at)?; // type table offset
        } else {
            at += 1;
        }
        let site_encoding = self.read(at, 1)?[0];
        at += 1;
        let table = self.uleb(&mut at)?;
        let end = at.checked_add(table)?;
        let mut pads = Vec::new();
        while at < end {
            let field = |at: &mut usize| -> Option<usize> {
                match site_encoding & 0x0F {
                    0x01 => self.uleb(at),
                    0x03 | 0x0B => {
                        let value = self.read_u32(*at)? as usize;
                        *at += 4;
                        Some(value)
                    }
                    _ => None,
                }
            };
            field(&mut at)?; // start
            field(&mut at)?; // length
            let pad = field(&mut at)?;
            self.uleb(&mut at)?; // action
            if pad != 0 {
                pads.push(landing_base.checked_add(pad)?);
            }
        }
        Some(pads)
    }

    /// A `DW_EH_PE_*` pointer at `*at` (absolute or pc-relative), moving `at` past it.
    fn encoded(&self, at: &mut usize, encoding: u8) -> Option<usize> {
        let size = pointer_size(encoding, self.pointer_width)?;
        let bytes = self.read(*at, size)?;
        let mut word = [0u8; 8];
        word[..size].copy_from_slice(bytes);
        let mut raw = i64::from_le_bytes(word);
        if encoding & 0x08 != 0 && size < 8 {
            raw = raw << (64 - size * 8) >> (64 - size * 8);
        }
        let value = match encoding & 0x70 {
            0x00 => usize::try_from(raw).ok()?,
            0x10 => at.checked_add_signed(isize::try_from(raw).ok()?)?,
            _ => return None,
        };
        *at += size;
        Some(value)
    }

    /// The ULEB128 at `*at`, moving `at` past it.
    fn uleb(&self, at: &mut usize) -> Option<usize> {
        let (mut value, mut shift) = (0usize, 0);
        loop {
            let byte = self.read(*at, 1)?[0];
            *at += 1;
            value |= usize::from(byte & 0x7F).checked_shl(shift)?;
            shift += 7;
            if byte & 0x80 == 0 {
                return Some(value);
            }
        }
    }
}

/// The `RUNTIME_FUNCTION` entries of a PE64 `.pdata`, sorted by start RVA.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pdata {
    pub image_base: usize,
    pub addr: usize,
    pub len: usize,
    kind: PdataKind,
}

/// x64 entries are `{begin, end, unwind}`, 12 bytes. ARM64 ones are 8 bytes,
/// `{begin, unwind}`, and keep the function's length in packed unwind data or
/// the `.xdata` record `unwind` points at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PdataKind {
    X64,
    Arm64,
}

impl Pdata {
    const MACHINE_AMD64: u16 = 0x8664;
    const MACHINE_ARM64: u16 = 0xAA64;

    /// The exception directory of a PE with machine `machine`, or `None` when it
    /// is empty or the machine has no table this reads.
    #[must_use]
    pub const fn new(machine: u16, image_base: usize, addr: usize, len: usize) -> Option<Self> {
        let kind = match machine {
            Self::MACHINE_AMD64 => PdataKind::X64,
            Self::MACHINE_ARM64 => PdataKind::Arm64,
            _ => return None,
        };
        let pdata = Self {
            image_base,
            addr,
            len,
            kind,
        };
        if addr == image_base || pdata.count() == 0 {
            return None;
        }
        Some(pdata)
    }

    #[must_use]
    pub const fn count(&self) -> usize {
        self.len / self.stride()
    }

    const fn stride(&self) -> usize {
        match self.kind {
            PdataKind::X64 => 12,
            PdataKind::Arm64 => 8,
        }
    }

    fn begin(&self, image: &Image<'_>, index: usize) -> Option<usize> {
        let rva = image.read_u32(self.addr + index * self.stride())?;
        Some(self.image_base + rva as usize)
    }

    /// `[start, end)` of entry `index`.
    #[must_use]
    pub fn bounds(&self, image: &Image<'_>, index: usize) -> Option<(usize, usize)> {
        let start = self.begin(image, index)?;
        let second = image.read_u32(self.addr + index * self.stride() + 4)?;
        let len = match self.kind {
            PdataKind::X64 => (second as usize).checked_sub(start - self.image_base)?,
            // Flag 0 points at `.xdata`, whose first word holds the length in its
            // low 18 bits. Flags 1 and 2 pack it into bits 2 to 12. Both count
            // 4-byte instructions.
            PdataKind::Arm64 => match second & 3 {
                0 => (image.read_u32(self.image_base + second as usize)? & 0x3_FFFF) as usize * 4,
                1 | 2 => ((second >> 2) & 0x7FF) as usize * 4,
                _ => return None,
            },
        };
        Some((start, start + len))
    }

    /// Bounds of the entry holding `addr`, by binary search on the starts.
    #[must_use]
    pub fn containing(&self, image: &Image<'_>, addr: usize) -> Option<(usize, usize)> {
        let index = last_at_or_below(self.count(), |index| self.begin(image, index), addr)?;
        let (start, end) = self.bounds(image, index)?;
        (addr < end).then_some((start, end))
    }
}

/// Bytes a `DW_EH_PE_*` pointer encoding takes.
const fn pointer_size(encoding: u8, pointer_width: usize) -> Option<usize> {
    match encoding & 0x0F {
        0x00 => Some(pointer_width),
        0x02 | 0x0A => Some(2),
        0x03 | 0x0B => Some(4),
        0x04 | 0x0C => Some(8),
        _ => None,
    }
}

/// A made-up `.eh_frame_hdr` and `.eh_frame` at `addr` for test images: one FDE per `(start,
/// end, landing pad)` function under one `zLR` CIE (pointers `pcrel | sdata4`), each with an LSDA
/// whose one call site lands at the pad when there is one (task 3.4.2's Linux stand-ins).
#[cfg(test)]
pub(crate) fn test_eh_frame(addr: usize, funcs: &[(usize, usize, Option<usize>)]) -> Vec<u8> {
    let rel = |from: usize, to: usize| i32::try_from(to as isize - from as isize).unwrap();
    let mut funcs = funcs.to_vec();
    funcs.sort_unstable();
    let count = funcs.len();
    let cie = 12 + 8 * count;
    let mut out = vec![0u8; cie];
    out[..4].copy_from_slice(&[1, 0x1B, 0x03, 0x3B]);
    out[8..12].copy_from_slice(&u32::try_from(count).unwrap().to_le_bytes());
    // CIE: version 1, "zLR", code 1, data -8, return register 16, LSDA and FDE pointers
    // `pcrel | sdata4`.
    out.extend(0x14_u32.to_le_bytes());
    out.extend(0_u32.to_le_bytes());
    out.extend([1, b'z', b'L', b'R', 0, 1, 0x78, 0x10, 2, 0x1B, 0x1B]);
    out.resize(cie + 0x18, 0);
    let mut lsdas = Vec::new();
    for (index, &(start, end, pad)) in funcs.iter().enumerate() {
        let fde = out.len();
        let entry = 12 + 8 * index;
        out[entry..entry + 4].copy_from_slice(&rel(addr, start).to_le_bytes());
        out[entry + 4..entry + 8].copy_from_slice(&rel(addr, addr + fde).to_le_bytes());
        out.extend(0x18_u32.to_le_bytes());
        out.extend(u32::try_from(fde + 4 - cie).unwrap().to_le_bytes());
        out.extend(rel(addr + fde + 8, start).to_le_bytes());
        out.extend(u32::try_from(end - start).unwrap().to_le_bytes());
        out.push(4);
        lsdas.push((addr + out.len(), start, end, pad));
        out.extend(0_i32.to_le_bytes());
        out.resize(fde + 0x1C, 0);
    }
    for (slot, start, end, pad) in lsdas {
        let Some(pad) = pad else { continue };
        let lsda = addr + out.len();
        let at = slot - addr;
        out[at..at + 4].copy_from_slice(&rel(slot, lsda).to_le_bytes());
        // No `lpstart`, no type table, ULEB128 call sites: the whole body lands at `pad`.
        let uleb = |value: usize| {
            let mut bytes = Vec::new();
            let mut value = value;
            loop {
                let byte = u8::try_from(value & 0x7F).unwrap();
                value >>= 7;
                if value == 0 {
                    bytes.push(byte);
                    return bytes;
                }
                bytes.push(byte | 0x80);
            }
        };
        let mut site = uleb(0);
        site.extend(uleb(pad - start));
        site.extend(uleb(pad - start));
        site.extend(uleb(0));
        let _ = end;
        out.extend([0xFF, 0xFF, 0x01]);
        out.extend(uleb(site.len()));
        out.extend(site);
        out.resize(out.len().next_multiple_of(4), 0);
    }
    out
}

/// Index of the last of `count` ascending function starts at or below `addr`.
fn last_at_or_below(
    count: usize,
    start: impl Fn(usize) -> Option<usize>,
    addr: usize,
) -> Option<usize> {
    let (mut low, mut high) = (0, count);
    while low < high {
        let mid = low + (high - low) / 2;
        if start(mid)? <= addr {
            low = mid + 1;
        } else {
            high = mid;
        }
    }
    low.checked_sub(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_in_matches_serial_for_sparse_boundary_and_dense_results() {
        const LEN: usize = 16 << 20;
        const BASE: usize = 0x1000;
        let needle = b"aaa";
        for run in [0, 5, 1000] {
            let mut bytes = vec![0; LEN];
            bytes[1..4].copy_from_slice(needle);
            bytes[LEN / 2 - 1..LEN / 2 + run].fill(b'a');
            bytes[LEN - 3..].copy_from_slice(needle);
            let expected = memmem::find_iter(&bytes, needle)
                .map(|offset| BASE + offset)
                .collect::<Vec<_>>();
            let image = Image {
                path: String::new(),
                format: Format::MachO,
                build_id: None,
                segments: vec![Segment {
                    addr: BASE,
                    bytes: Cow::Owned(bytes),
                    executable: false,
                    writable: false,
                }],
                eh_frame_hdr: None,
                arm_exidx: None,
                pdata: None,
                pointer_width: 8,
                function_starts: None,
                data_hits: DataHits::default(),
            };
            assert_eq!(image.find_in(needle, |_| true), expected);
        }
    }

    #[test]
    fn find_in_pieces_matches_serial_across_every_boundary() {
        // Two-letter text makes self-overlapping needles match across pieces.
        let mut state = 0x9E37_79B9_u32;
        let mut text = |len: usize| {
            (0..len)
                .map(|_| {
                    state ^= state << 13;
                    state ^= state >> 17;
                    state ^= state << 5;
                    if state.is_multiple_of(3) { b'b' } else { b'a' }
                })
                .collect::<Vec<u8>>()
        };
        let segments = [(0x1000, 997), (0x9000, 0), (0xA000, 1500), (0xF000, 3)]
            .into_iter()
            .map(|(addr, len)| Segment {
                addr,
                bytes: Cow::Owned(text(len)),
                executable: false,
                writable: false,
            })
            .collect();
        let image = Image {
            path: String::new(),
            format: Format::MachO,
            build_id: None,
            segments,
            eh_frame_hdr: None,
            arm_exidx: None,
            pdata: None,
            pointer_width: 8,
            function_starts: None,
            data_hits: DataHits::default(),
        };
        for needle in [&b"a"[..], b"aa", b"aaa", b"abab", b"aabaa", &[b'a'; 20]] {
            let expected = image
                .segments
                .iter()
                .flat_map(|segment| {
                    memmem::find_iter(&segment.bytes, needle).map(|at| segment.addr + at)
                })
                .collect::<Vec<_>>();
            for piece in [1, 2, 3, 5, 7, 19, 64, 1000, usize::MAX] {
                assert_eq!(
                    image.find_in_pieces(needle, |_| true, piece),
                    expected,
                    "{needle:?} in {piece}-byte pieces"
                );
            }
        }
    }

    #[test]
    fn find_data_skips_code_on_mach_o() {
        let segment = |addr: usize, executable: bool| Segment {
            addr,
            bytes: Cow::Owned(b"..anchor..".to_vec()),
            executable,
            writable: false,
        };
        for (format, expected) in [
            (Format::MachO, vec![0x2002]),
            (Format::Pe, vec![0x1002, 0x2002]),
            (Format::Elf, vec![0x1002, 0x2002]),
        ] {
            let image = Image {
                path: String::new(),
                format,
                build_id: None,
                segments: vec![segment(0x1000, true), segment(0x2000, false)],
                eh_frame_hdr: None,
                arm_exidx: None,
                pdata: None,
                pointer_width: 8,
                function_starts: None,
                data_hits: DataHits::default(),
            };
            assert_eq!(image.find_bytes(b"anchor"), [0x1002, 0x2002]);
            assert_eq!(image.find_data(b"anchor"), expected);
        }
    }

    #[test]
    fn function_bounds_read_the_fde_range() {
        let mut bytes = vec![0u8; 0x100];
        let mut put = |at: usize, data: &[u8]| bytes[at..at + data.len()].copy_from_slice(data);
        // `.eh_frame_hdr` at 0x1000 with one entry: the function at 0x2000 and
        // its FDE at 0x1040, both relative to the header.
        put(0x00, &[1, 0x1B, 0x03, 0x3B, 0, 0, 0, 0, 1, 0, 0, 0]);
        put(0x0C, &0x1000_i32.to_le_bytes());
        put(0x10, &0x40_i32.to_le_bytes());
        // CIE at 0x1020: version 1, "zR", code 1, data -8, return register 16,
        // pointers `pcrel | sdata4`.
        put(
            0x20,
            &[
                0x10, 0, 0, 0, 0, 0, 0, 0, 1, b'z', b'R', 0, 1, 0x78, 0x10, 1, 0x1B,
            ],
        );
        // FDE at 0x1040: its CIE 0x24 bytes back, `pc_begin` relative to itself
        // and a `pc_range` of 0x80.
        put(0x40, &[0x14, 0, 0, 0, 0x24, 0, 0, 0]);
        put(0x48, &(0x2000_i32 - 0x1048).to_le_bytes());
        put(0x4C, &0x80_u32.to_le_bytes());
        let image = Image {
            path: String::new(),
            format: Format::Elf,
            build_id: None,
            segments: vec![Segment {
                addr: 0x1000,
                bytes: Cow::Owned(bytes),
                executable: false,
                writable: false,
            }],
            eh_frame_hdr: Some(0x1000),
            arm_exidx: None,
            pdata: None,
            pointer_width: 8,
            function_starts: None,
            data_hits: DataHits::default(),
        };
        assert_eq!(image.function_bounds(0x2010), Some((0x2000, 0x2080)));
        assert_eq!(image.function_bounds(0x2080), None);
        assert_eq!(image.function_containing(0x2080), Some(0x2000));
    }

    #[test]
    fn landing_pads_come_from_the_lsda() {
        const EH: usize = 0x1000;
        let eh = test_eh_frame(
            EH,
            &[(0x2000, 0x2080, Some(0x2040)), (0x2080, 0x20C0, None)],
        );
        let image = Image {
            path: String::new(),
            format: Format::Elf,
            build_id: None,
            segments: vec![Segment {
                addr: EH,
                bytes: Cow::Owned(eh),
                executable: false,
                writable: false,
            }],
            eh_frame_hdr: Some(EH),
            arm_exidx: None,
            pdata: None,
            pointer_width: 8,
            function_starts: None,
            data_hits: DataHits::default(),
        };
        assert_eq!(image.function_bounds(0x2010), Some((0x2000, 0x2080)));
        assert_eq!(image.function_bounds(0x2090), Some((0x2080, 0x20C0)));
        assert_eq!(image.landing_pads(0x2000), vec![0x2040]);
        assert!(image.landing_pads(0x2080).is_empty());
        assert!(image.landing_pads(0x2010).is_empty());
    }
}

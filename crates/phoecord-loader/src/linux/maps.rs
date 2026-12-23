//! `/proc/self/maps`: where the client's image is mapped, with which protection (task 3.4.3).
//!
//! Plain text parsing, no OS code: built and tested on every OS. The loader reads the file once
//! per question ([`crate::linux::memory`] for the protection to restore after a write, the worker
//! for the image base and its executable range).

use std::ops::Range;

/// A mapping's `rwxp` column.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Perms {
    pub read: bool,
    pub write: bool,
    pub exec: bool,
    /// `p` (copy on write) rather than `s` (shared).
    pub private: bool,
}

impl Perms {
    /// The column as `/proc` writes it (`r-xp`).
    pub fn parse(s: &str) -> Option<Perms> {
        let b = s.as_bytes();
        if b.len() != 4 {
            return None;
        }
        let flag = |i: usize, on: u8| match b[i] {
            c if c == on => Some(true),
            b'-' => Some(false),
            _ => None,
        };
        Some(Perms {
            read: flag(0, b'r')?,
            write: flag(1, b'w')?,
            exec: flag(2, b'x')?,
            private: match b[3] {
                b'p' => true,
                b's' => false,
                _ => return None,
            },
        })
    }
}

/// One line of `/proc/<pid>/maps`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mapping {
    pub start: usize,
    pub end: usize,
    pub perms: Perms,
    /// Offset of `start` in the mapped file.
    pub offset: u64,
    /// The file (`/usr/bin/x`), a pseudo name (`[heap]`, `[stack]`), or `None` for an anonymous
    /// mapping. A file replaced on disk keeps its old path with ` (deleted)` after it.
    pub path: Option<String>,
}

impl Mapping {
    pub fn range(&self) -> Range<usize> {
        self.start..self.end
    }

    /// Whether this maps the file `exe` (also once it was replaced on disk: a Phoenix update
    /// swaps the files under a running client).
    pub fn is_file(&self, exe: &str) -> bool {
        self.path
            .as_deref()
            .is_some_and(|p| p == exe || p.strip_suffix(" (deleted)") == Some(exe))
    }
}

/// One line: `start-end perms offset dev inode [path]`; `None` for anything else.
pub fn parse_line(line: &str) -> Option<Mapping> {
    let mut rest = line.trim_end_matches(['\n', '\r']);
    let mut field = || {
        let s = rest.trim_start_matches(' ');
        let end = s.find(' ').unwrap_or(s.len());
        let (f, r) = s.split_at(end);
        rest = r;
        (!f.is_empty()).then_some(f)
    };
    let (range, perms, offset, _dev, _inode) = (field()?, field()?, field()?, field()?, field()?);
    let (start, end) = range.split_once('-')?;
    let start = usize::from_str_radix(start, 16).ok()?;
    let end = usize::from_str_radix(end, 16).ok()?;
    if end < start {
        return None;
    }
    // The path is the rest of the line after the padding; it may itself hold spaces.
    let path = rest.trim_start_matches(' ');
    Some(Mapping {
        start,
        end,
        perms: Perms::parse(perms)?,
        offset: u64::from_str_radix(offset, 16).ok()?,
        path: (!path.is_empty()).then(|| path.to_string()),
    })
}

/// Every line that parses, in file order (ascending addresses).
pub fn parse(text: &str) -> Vec<Mapping> {
    text.lines().filter_map(parse_line).collect()
}

/// Where `exe` is loaded: the start of its mapping at file offset 0 (the ELF header). `None`
/// when the file is not mapped.
pub fn image_base(maps: &[Mapping], exe: &str) -> Option<usize> {
    maps.iter()
        .filter(|m| m.offset == 0 && m.is_file(exe))
        .map(|m| m.start)
        .min()
}

/// The executable mappings of `exe`, merged where they touch: its code.
pub fn executable_ranges(maps: &[Mapping], exe: &str) -> Vec<Range<usize>> {
    let mut out: Vec<Range<usize>> = Vec::new();
    for m in maps.iter().filter(|m| m.perms.exec && m.is_file(exe)) {
        match out.last_mut() {
            Some(last) if last.end == m.start => last.end = m.end,
            _ => out.push(m.range()),
        }
    }
    out
}

/// Whether every byte of `range` lies in readable mappings without a gap.
pub fn readable(maps: &[Mapping], range: Range<usize>) -> bool {
    if range.is_empty() {
        return true;
    }
    let mut at = range.start;
    for m in maps {
        if m.end <= at || !m.perms.read {
            continue;
        }
        if m.start > at {
            return false;
        }
        at = m.end;
        if at >= range.end {
            return true;
        }
    }
    false
}

/// The mapping that holds `addr`.
pub fn containing(maps: &[Mapping], addr: usize) -> Option<&Mapping> {
    maps.iter().find(|m| m.range().contains(&addr))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\
55d0a7a00000-55d0a7a2c000 r--p 00000000 103:02 1234                      /home/u/.config/discord/phoenix-2.0.101321/bin/discord-phoenix
55d0a7a2c000-55d0b2000000 r-xp 0002c000 103:02 1234                      /home/u/.config/discord/phoenix-2.0.101321/bin/discord-phoenix
55d0b2000000-55d0b3000000 r--p 0b5d4000 103:02 1234                      /home/u/.config/discord/phoenix-2.0.101321/bin/discord-phoenix
55d0b3000000-55d0b3100000 rw-p 0c5d4000 103:02 1234                      /home/u/.config/discord/phoenix-2.0.101321/bin/discord-phoenix
55d0b3100000-55d0b3200000 rw-p 00000000 00:00 0
55d0b4000000-55d0b4100000 rw-p 00000000 00:00 0                          [heap]
7f0000000000-7f0000001000 r-xp 00000000 103:02 99                        /usr/lib/My Lib/libx.so
7ffc00000000-7ffc00021000 rw-p 00000000 00:00 0                          [stack]
";
    const EXE: &str = "/home/u/.config/discord/phoenix-2.0.101321/bin/discord-phoenix";

    #[test]
    fn lines_parse_with_and_without_a_path() {
        let maps = parse(SAMPLE);
        assert_eq!(maps.len(), 8);
        assert_eq!(maps[0].start, 0x55d0a7a00000);
        assert_eq!(maps[1].offset, 0x2c000);
        assert!(maps[1].perms.exec && maps[1].perms.read && !maps[1].perms.write);
        assert!(maps[1].perms.private);
        assert_eq!(maps[4].path, None, "anonymous");
        assert_eq!(maps[5].path.as_deref(), Some("[heap]"));
        assert_eq!(maps[6].path.as_deref(), Some("/usr/lib/My Lib/libx.so"));
    }

    #[test]
    fn garbage_is_skipped() {
        assert_eq!(parse_line(""), None);
        assert_eq!(parse_line("hello"), None);
        assert_eq!(
            parse_line("2000-1000 r--p 0 0:0 0"),
            None,
            "end before start"
        );
        assert_eq!(parse_line("1000-2000 rq-p 0 0:0 0"), None, "bad perms");
    }

    #[test]
    fn the_image_base_and_code_come_from_the_exe_s_mappings() {
        let maps = parse(SAMPLE);
        assert_eq!(image_base(&maps, EXE), Some(0x55d0a7a00000));
        assert_eq!(image_base(&maps, "/bin/sh"), None);
        assert_eq!(
            executable_ranges(&maps, EXE),
            vec![0x55d0a7a2c000..0x55d0b2000000]
        );
    }

    #[test]
    fn a_replaced_exe_still_counts() {
        let line = "1000-2000 r--p 00000000 08:01 7 /opt/d/discord-phoenix (deleted)";
        let maps = parse(line);
        assert_eq!(image_base(&maps, "/opt/d/discord-phoenix"), Some(0x1000));
    }

    #[test]
    fn readability_needs_every_byte() {
        let maps = parse(SAMPLE);
        assert!(
            readable(&maps, 0x55d0a7a00000..0x55d0b3200000),
            "contiguous, all readable"
        );
        assert!(
            !readable(&maps, 0x55d0b3100000..0x55d0b4000001),
            "a hole before the heap"
        );
        assert!(!readable(&maps, 0x10..0x20));
        assert!(readable(&maps, 5..5), "empty");
        assert_eq!(
            containing(&maps, 0x55d0a7a2c010).map(|m| m.perms.exec),
            Some(true)
        );
    }
}

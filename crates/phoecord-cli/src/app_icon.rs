//! AppIcon's work at the start of `run` and `launch` (Windows): makes the icon the settings ask for
//! out of the client's own one, or of the user's picture, in `<data>/app-icon`. The picture work is
//! in `phoecord_plugins::app_icon`; the shortcuts are changed by
//! `phoecord_installer::early_access::repair_shortcut_icons`.

use object::LittleEndian as LE;
use object::pe::{RT_GROUP_ICON, RT_ICON};
use object::read::pe::{PeFile64, ResourceDirectory, ResourceDirectoryEntryData, SectionTable};
use object::read::{ReadCache, ReadRef};
use phoecord_installer::Channel;
use phoecord_installer::discover::Client;
use phoecord_plugins::app_icon::{self, Wanted};
use phoecord_proxy::config::Config;
use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

/// The largest picture file that is read.
const MAX_PICTURE: u64 = 32 << 20;

/// The icon of every Phoenix in `clients`, by its exe; empty with the plugin off. A client whose
/// icon cannot be made is left out (it keeps its own) and logged.
pub(crate) fn icons(data: &Path, cfg: &Config, clients: &[Client]) -> BTreeMap<PathBuf, PathBuf> {
    if !cfg.is_enabled(app_icon::PLUGIN_ID) {
        return BTreeMap::new();
    }
    let section = cfg.plugins.get(app_icon::PLUGIN_ID);
    let wanted = Wanted::from_settings(|key| {
        section?
            .get(key)?
            .as_str()
            .map(std::string::ToString::to_string)
    });
    clients
        .iter()
        .filter(|c| c.channel == Channel::Phoenix)
        .filter_map(|c| match icon(data, &c.exe, &wanted) {
            Ok(file) => Some((c.exe.clone(), file)),
            Err(e) => {
                tracing::warn!("app icon: {}: {e}", c.exe.display());
                None
            }
        })
        .collect()
}

/// The icon file for the client `exe`, made if it is not there yet: of the picture, or of the
/// client's own icon when there is no picture or it cannot be used.
fn icon(data: &Path, exe: &Path, wanted: &Wanted) -> Result<PathBuf, String> {
    let dir = data.join(app_icon::FOLDER);
    if let Some(picture) = &wanted.picture {
        let made = stamp(picture).and_then(|(stamp, size)| {
            if size > MAX_PICTURE {
                return Err("larger than 32 MB".into());
            }
            made(&dir, &("picture", stamp), || {
                app_icon::from_picture(&read(picture)?)
            })
        });
        match made {
            Ok(file) => return Ok(file),
            Err(e) => tracing::warn!(
                "app icon: {} cannot be used ({e}), taking the colour",
                picture.display()
            ),
        }
    }
    made(&dir, &(wanted.color, stamp(exe)?.0), || {
        app_icon::from_client(client_icon(exe)?, wanted.color)
    })
}

fn read(file: &Path) -> Result<Vec<u8>, String> {
    std::fs::read(file).map_err(|e| e.to_string())
}

/// What tells one state of a file from another without reading it, and its size.
fn stamp(file: &Path) -> Result<(String, u64), String> {
    let m = std::fs::metadata(file).map_err(|e| e.to_string())?;
    if !m.is_file() {
        return Err("not a file".into());
    }
    let text = format!("{}|{}|{:?}", file.display(), m.len(), m.modified().ok());
    Ok((text, m.len()))
}

/// The file in `dir` named after `key`, written with `make` when it is not there. Every choice has
/// a name of its own: Explorer remembers an icon by its path.
fn made(
    dir: &Path,
    key: &impl Hash,
    make: impl FnOnce() -> Result<Vec<u8>, String>,
) -> Result<PathBuf, String> {
    let mut h = DefaultHasher::new();
    key.hash(&mut h);
    let file = dir.join(format!("{:016x}.ico", h.finish()));
    if !file.is_file() {
        let bytes = make()?;
        let part = file.with_extension("part");
        std::fs::create_dir_all(dir)
            .and_then(|()| std::fs::write(&part, bytes))
            .and_then(|()| std::fs::rename(&part, &file))
            .map_err(|e| format!("{}: {e}", file.display()))?;
    }
    Ok(file)
}

/// The images of the icon Explorer draws for an exe: its lowest icon group. Empty when there is
/// none that can be read. Only the parts needed are read: a client's exe is over 500 MB.
fn client_icon(exe: &Path) -> Result<Vec<image::RgbaImage>, String> {
    let file = ReadCache::new(std::fs::File::open(exe).map_err(|e| e.to_string())?);
    let images = icon_images(&file).unwrap_or_default();
    Ok(images
        .into_iter()
        .filter_map(app_icon::decode_image)
        .collect())
}

fn icon_images<'a>(exe: impl ReadRef<'a>) -> Option<Vec<&'a [u8]>> {
    let pe = PeFile64::parse(exe).ok()?;
    let sections = pe.section_table();
    let resources = pe
        .data_directories()
        .resource_directory(exe, &sections)
        .ok()??;
    let find = |kind, id| resource(exe, &sections, &resources, kind, id);
    let group = find(RT_GROUP_ICON, None)?;
    let count = usize::from(u16::from_le_bytes(group.get(4..6)?.try_into().ok()?));
    let images = group
        .get(6..)?
        .as_chunks::<14>()
        .0
        .iter()
        .take(count)
        .filter_map(|e| find(RT_ICON, Some(u16::from_le_bytes([e[12], e[13]]))))
        .collect();
    Some(images)
}

/// The bytes of the resource `id` of `kind` (the lowest id without one), in its first language.
fn resource<'a>(
    exe: impl ReadRef<'a>,
    sections: &SectionTable<'a>,
    resources: &ResourceDirectory<'a>,
    kind: u16,
    id: Option<u16>,
) -> Option<&'a [u8]> {
    let table = |data| match data {
        ResourceDirectoryEntryData::Table(t) => Some(t),
        ResourceDirectoryEntryData::Data(_) => None,
    };
    let kinds = resources.root().ok()?;
    let kind = kinds
        .entries
        .iter()
        .find(|e| e.name_or_id().id() == Some(kind))?;
    let ids = table(kind.data(*resources).ok()?)?;
    let entry = ids
        .entries
        .iter()
        .filter_map(|e| Some((e.name_or_id().id()?, e)))
        .filter(|(i, _)| id.is_none_or(|id| id == *i))
        .min_by_key(|(i, _)| *i)?
        .1;
    let language = table(entry.data(*resources).ok()?)?.entries.first()?;
    let ResourceDirectoryEntryData::Data(data) = language.data(*resources).ok()? else {
        return None;
    };
    sections
        .pe_data_at(exe, data.offset_to_data.get(LE))?
        .get(..data.size.get(LE) as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_choice_is_made_once_and_has_its_own_file() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("app-icon");
        let a = made(&dir, &"a", || Ok(b"one".to_vec())).unwrap();
        let again = made(&dir, &"a", || Err("made twice".into())).unwrap();
        assert_eq!(a, again);
        assert_eq!(std::fs::read(&a).unwrap(), b"one");
        let b = made(&dir, &"b", || Ok(b"two".to_vec())).unwrap();
        assert_ne!(a, b);
        assert!(made(&dir, &"c", || Err("no".into())).is_err());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
    }

    #[test]
    fn a_file_that_is_no_exe_has_no_icon() {
        assert!(icon_images(&b"MZ not an exe"[..]).is_none());
        assert!(icon_images(&b""[..]).is_none());
    }

    /// An exe with only resources, each with its kind and id, in the order of both.
    fn exe_with(resources: [(u16, u16, Vec<u8>); 4]) -> Vec<u8> {
        const RVA: u32 = 0x3000;
        const RAW: usize = 0x400;
        const SIZE: u32 = 0x1000;
        const TABLE: u32 = 0x8000_0000;
        fn put(b: &mut [u8], at: usize, bytes: &[u8]) {
            b[at..at + bytes.len()].copy_from_slice(bytes);
        }
        // A resource table of ids and where each leads.
        fn table(b: &mut [u8], at: usize, entries: &[(u16, u32)]) {
            put(b, at + 14, &(entries.len() as u16).to_le_bytes());
            for (i, (id, to)) in entries.iter().enumerate() {
                put(b, at + 16 + 8 * i, &u32::from(*id).to_le_bytes());
                put(b, at + 20 + 8 * i, &to.to_le_bytes());
            }
        }
        let mut b = vec![0; RAW + SIZE as usize];
        put(&mut b, 0, b"MZ");
        put(&mut b, 0x3C, &0x80u32.to_le_bytes());
        put(&mut b, 0x80, b"PE\0\0");
        put(&mut b, 0x86, &1u16.to_le_bytes()); // one section
        put(&mut b, 0x94, &240u16.to_le_bytes()); // the optional header's size
        put(&mut b, 0x98, &0x20Bu16.to_le_bytes()); // PE32+
        put(&mut b, 0x98 + 108, &16u32.to_le_bytes()); // data directories
        put(&mut b, 0x98 + 128, &RVA.to_le_bytes());
        put(&mut b, 0x98 + 132, &SIZE.to_le_bytes());
        let section = 0x98 + 240;
        put(&mut b, section, b".rsrc");
        for (i, v) in [SIZE, RVA, SIZE, RAW as u32].into_iter().enumerate() {
            put(&mut b, section + 8 + 4 * i, &v.to_le_bytes());
        }
        // Kinds, ids (two of each kind), languages, then the entries of the data and the data.
        let r = &mut b[RAW..];
        let kinds = [
            (resources[0].0, TABLE | 0x20),
            (resources[2].0, TABLE | 0x40),
        ];
        table(r, 0, &kinds);
        let mut at = 0x100;
        for (i, (_, id, data)) in resources.iter().enumerate() {
            let language = 0x60 + 24 * i;
            let entry = 0xC0 + 16 * i;
            let ids = 0x20 + 0x20 * (i / 2);
            put(r, ids + 14, &2u16.to_le_bytes());
            put(r, ids + 16 + 8 * (i % 2), &u32::from(*id).to_le_bytes());
            put(
                r,
                ids + 20 + 8 * (i % 2),
                &(TABLE | language as u32).to_le_bytes(),
            );
            table(r, language, &[(0x409, entry as u32)]);
            put(r, entry, &(RVA + at as u32).to_le_bytes());
            put(r, entry + 4, &(data.len() as u32).to_le_bytes());
            put(r, at, data);
            at += data.len();
        }
        b
    }

    #[test]
    fn the_icon_of_an_exe_is_its_lowest_group() {
        let image = |side| {
            let mut png = std::io::Cursor::new(Vec::new());
            image::RgbaImage::from_pixel(side, side, image::Rgba([1, 2, 3, 255]))
                .write_to(&mut png, image::ImageFormat::Png)
                .unwrap();
            png.into_inner()
        };
        // A group of one image, whose id is at the end of its entry.
        let group = |icon: u8| {
            let mut g = vec![0, 0, 1, 0, 1, 0];
            g.extend([0; 12]);
            g.extend([icon, 0]);
            g
        };
        let exe = exe_with([
            (RT_ICON, 1, image(16)),
            (RT_ICON, 2, image(32)),
            (RT_GROUP_ICON, 3, group(2)),
            (RT_GROUP_ICON, 7, group(1)),
        ]);
        let t = tempfile::tempdir().unwrap();
        let file = t.path().join("Discord.exe");
        std::fs::write(&file, exe).unwrap();
        let sides: Vec<u32> = client_icon(&file)
            .unwrap()
            .iter()
            .map(image::RgbaImage::width)
            .collect();
        assert_eq!(sides, [32]);
    }

    #[test]
    fn the_uninstaller_sweeps_the_plugins_folder() {
        assert_eq!(
            phoecord_installer::early_access::APP_ICONS,
            app_icon::FOLDER
        );
    }

    /// Reads a real client: `PHOECORD_TEST_CLIENT=<Discord.exe>`, and writes the icon beside the
    /// path in `PHOECORD_TEST_ICON`.
    #[test]
    #[ignore = "needs a client on this PC"]
    fn a_real_clients_icon_is_recoloured() {
        let exe = std::env::var_os("PHOECORD_TEST_CLIENT").expect("PHOECORD_TEST_CLIENT");
        let images = client_icon(Path::new(&exe)).unwrap();
        assert!(images.iter().any(|i| i.width() == 256), "{}", images.len());
        let ico = app_icon::from_client(images, app_icon::COLORS[0].1).unwrap();
        if let Some(out) = std::env::var_os("PHOECORD_TEST_ICON") {
            std::fs::write(out, ico).unwrap();
        }
    }
}

//! `phoecord check <exe> [--signatures <dir>] [--no-addresses]` (task 2.2.6): which signatures of
//! a client build resolve in an exe on disk, and which typed locators of the hook targets find theirs (2.2.6
//! part 2). Read-only; fails (exit code 1) unless every signature resolves and, for a Phoenix exe
//! (`DiscordPhoenix` in its path), every locator finds its target. `--no-addresses` prints names
//! and statuses only, for logs that anyone can read (`.github/workflows/signatures.yml`).
//!
//! The structural locators (2.4.22) run too: their targets get their own rows, and an AOB entry
//! they find is marked as found structurally, so a build without a table passes on them.

use crate::tf;
use anyhow::{Context, Result};
use phoecord_i18n::Localizer;
use phoecord_loader::check::{Report, check};
use phoecord_loader::signatures::ResolveError;
use phoecord_loader::version::ClientKind;
use std::path::Path;

pub fn run(exe: &Path, signatures: &Path, addresses: bool, l10n: &Localizer) -> Result<()> {
    let bytes = std::fs::read(exe).with_context(|| {
        tf(
            l10n,
            "cli-check-err-read",
            &[("path", &exe.display().to_string())],
        )
    })?;
    let report = check(&bytes, signatures).with_context(|| {
        tf(
            l10n,
            "cli-check-err",
            &[
                ("exe", &exe.display().to_string()),
                ("signatures", &signatures.display().to_string()),
            ],
        )
    })?;
    for line in lines(&report, addresses, l10n) {
        println!("{line}");
    }
    let phoenix = ClientKind::of(&exe.to_string_lossy(), None) == ClientKind::Phoenix;
    if !report.passed() || (phoenix && !report.locators_passed()) {
        anyhow::bail!(l10n.t("cli-check-failed"));
    }
    Ok(())
}

/// The report as printed: the build, skipped files, then the table of signatures. Without
/// `addresses` there is no RVA column and a locator row is its name and status alone.
fn lines(report: &Report, addresses: bool, l10n: &Localizer) -> Vec<String> {
    let unknown = l10n.t("cli-check-no-version");
    let mut out = vec![tf(
        l10n,
        "cli-check-build",
        &[
            (
                "version",
                report.version.file_version.as_deref().unwrap_or(&unknown),
            ),
            ("hash", &report.version.text_hash),
        ],
    )];
    for (file, why) in &report.skipped {
        out.push(tf(
            l10n,
            "cli-check-skipped",
            &[("file", file), ("why", &why.to_string())],
        ));
    }
    let Some(table) = &report.table else {
        out.push(l10n.t("cli-check-no-table"));
        out.extend(locator_lines(report, addresses, l10n));
        out.extend(structural_lines(report, addresses, l10n));
        return out;
    };
    out.push(tf(l10n, "cli-check-table", &[("key", table)]));
    let rows: Vec<[String; 3]> = std::iter::once([
        l10n.t("cli-check-head-name"),
        l10n.t("cli-check-head-status"),
        l10n.t("cli-check-head-address"),
    ])
    .chain(report.entries.iter().map(|e| {
        let (status, address) = match (&e.result, report.structural_rva(&e.name)) {
            (Ok(rva), _) => (l10n.t("cli-check-found"), format!("{rva:#010x}")),
            (Err(_), Some(rva)) => (l10n.t("cli-check-structural-found"), format!("{rva:#010x}")),
            (Err(why), None) => (describe(why, l10n), "-".to_string()),
        };
        [e.name.clone(), status, address]
    }))
    .collect();
    let width = |i: usize| rows.iter().map(|r| r[i].chars().count()).max().unwrap_or(0);
    let (name, status) = (width(0), width(1));
    for r in &rows {
        out.push(if addresses {
            format!("  {:<name$}  {:<status$}  {}", r[0], r[1], r[2])
        } else {
            format!("  {:<name$}  {}", r[0], r[1])
        });
    }
    out.push(tf(
        l10n,
        "cli-check-summary",
        &[
            ("found", &report.found().to_string()),
            ("total", &report.entries.len().to_string()),
        ],
    ));
    out.extend(locator_lines(report, addresses, l10n));
    out.extend(structural_lines(report, addresses, l10n));
    out
}

/// The structural locators' targets: one row each with its RVAs, or why it missed.
fn structural_lines(report: &Report, addresses: bool, l10n: &Localizer) -> Vec<String> {
    let Some(targets) = &report.structural else {
        return vec![l10n.t("cli-check-structural-none")];
    };
    let rows = targets.report();
    let mut out = vec![l10n.t("cli-check-structural")];
    let name = rows.iter().map(|(n, _)| n.len()).max().unwrap_or(0);
    for (n, r) in &rows {
        let detail = match r {
            Ok(_) if !addresses => l10n.t("cli-check-found"),
            Err(_) if !addresses => l10n.t("cli-check-missed"),
            Ok(found) => format!("{}  {found}", l10n.t("cli-check-found")),
            Err(why) => format!("{}: {why}", l10n.t("cli-check-missed")),
        };
        out.push(format!("  {n:<name$}  {detail}"));
    }
    let found = rows.iter().filter(|(_, r)| r.is_ok()).count();
    out.push(tf(
        l10n,
        "cli-check-summary",
        &[
            ("found", &found.to_string()),
            ("total", &rows.len().to_string()),
        ],
    ));
    out
}

/// The typed locators: one row each with what they found (`role 0x…`) or why they missed.
fn locator_lines(report: &Report, addresses: bool, l10n: &Localizer) -> Vec<String> {
    if report.locators.is_empty() {
        return Vec::new();
    }
    let mut out = vec![l10n.t("cli-check-locators")];
    let name = report
        .locators
        .iter()
        .map(|l| l.name.len())
        .max()
        .unwrap_or(0);
    for l in &report.locators {
        let detail = match &l.result {
            Ok(_) if !addresses => l10n.t("cli-check-found"),
            // The reason can name what was read out of the binary.
            Err(_) if !addresses => l10n.t("cli-check-missed"),
            Ok(found) => {
                let rvas: Vec<String> = found
                    .rvas
                    .iter()
                    .map(|(role, rva)| format!("{role} {rva:#010x}"))
                    .collect();
                format!(
                    "{}  {} ({})",
                    l10n.t("cli-check-found"),
                    rvas.join(", "),
                    found.how
                )
            }
            Err(why) => format!("{}: {why}", l10n.t("cli-check-missed")),
        };
        out.push(format!("  {:<name$}  {detail}", l.name));
    }
    let found = report.locators.iter().filter(|l| l.result.is_ok()).count();
    out.push(tf(
        l10n,
        "cli-check-summary",
        &[
            ("found", &found.to_string()),
            ("total", &report.locators.len().to_string()),
        ],
    ));
    out
}

fn describe(why: &ResolveError, l10n: &Localizer) -> String {
    match why {
        ResolveError::NotFound => l10n.t("cli-check-missed"),
        ResolveError::Ambiguous(n) => tf(l10n, "cli-check-ambiguous", &[("count", &n.to_string())]),
        ResolveError::BadRip => l10n.t("cli-check-bad-rip"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use phoecord_loader::check::Entry;
    use phoecord_loader::version::ClientVersion;

    fn report(table: Option<&str>, entries: Vec<Entry>) -> Report {
        Report {
            version: ClientVersion {
                file_version: Some("1.0.0.1".into()),
                text_hash: "ab12".into(),
                text_rva: 0x1000,
                text_len: 0,
            },
            table: table.map(str::to_string),
            entries,
            skipped: Vec::new(),
            locators: Vec::new(),
            structural: None,
        }
    }

    #[test]
    fn the_table_lists_status_and_address() {
        let entry = |name: &str, result| Entry {
            name: name.into(),
            result,
        };
        let r = report(
            Some("1.0.0.1"),
            vec![
                entry("send", Ok(0x1020)),
                entry("palette", Err(ResolveError::Ambiguous(3))),
            ],
        );
        let text = lines(&r, true, &Localizer::new("en")).join("\n");
        for part in ["1.0.0.1", "ab12", "send", "0x00001020", "palette", "1"] {
            assert!(text.contains(part), "{part} not in {text}");
        }
    }

    #[test]
    fn a_missing_table_is_said_and_no_rows_follow() {
        let l10n = Localizer::new("en");
        let out = lines(&report(None, Vec::new()), true, &l10n);
        assert_eq!(out[1], l10n.t("cli-check-no-table"));
        assert_eq!(out.last(), Some(&l10n.t("cli-check-structural-none")));
        assert_eq!(out.len(), 3);
    }

    /// A build without a table passes on the structural targets, and an AOB entry the structural
    /// locator finds is marked so.
    #[test]
    fn structural_targets_get_rows_and_cover_aob_misses() {
        use phoecord_sigs::targets::{Http, Targets};
        let targets = Targets {
            http: Ok(Http {
                send: 0x41c510,
                poll_vtable: 0x17a97788,
                poll: 0x421be0,
                request: phoecord_sigs::locate::http::RequestLayout {
                    body: 0x78,
                    empty_tag: 2,
                    url: 0xb0,
                    method: 0xf8,
                    size: 0x168,
                },
                response: Err("not decoded".into()),
            }),
            allocator: Err("needs the http transport".into()),
            gateway_frames: Err("x".into()),
            gateway_send: Ok(0x49e5f0),
            gateway_send_text: Err("x".into()),
            frames: Err("x".into()),
            bytes_static: Err("x".into()),
            client_state: Err("x".into()),
            mana_theme: Err("x".into()),
            overlay_render: Err("x".into()),
            tweaks: phoecord_sigs::targets::Tweaks::missed("x"),
            calls: Err("x".into()),
            collapse_channels: Err("x".into()),
            sounds: Err("x".into()),
            loading_tip: Err("x".into()),
            gif_send: Err("x".into()),
            burst_toggle: Err("x".into()),
            autocomplete: Err("x".into()),
            quick_switcher: Err("x".into()),
            voice_join: Err("x".into()),
            ctrl_enter: Err("x".into()),
            text_selection: Err("x".into()),
            resolve_font: Err("x".into()),
            pane_commands: Err("x".into()),
            user_menu: Err("x".into()),
            rail: Err("x".into()),
            open_server: Err("x".into()),
            server_tooltip: Err("x".into()),
            mosaic: Err("x".into()),
            folder_grid: Err("x".into()),
            taskbar_overlay: Err("x".into()),
            tray_icon: Err("x".into()),
            mention_avatars: Err("x".into()),
            member_header: Err("x".into()),
            voice_user_row: Err("x".into()),
            voice_name_view: Err("x".into()),
            hover_bar: Err("x".into()),
            avatar_viewer: Err("x".into()),
            settings_menu: Err("x".into()),
            image_into_any: Err("x".into()),
            view_renders: Vec::new(),
            settings_page: Err("not in this test".into()),
            access_gate: Err("not in this test".into()),
            access_enforced: Err("not in this test".into()),
            alert_hold: Err("not in this test".into()),
            access_enforced_inlined: Err("not in this test".into()),
            build_expiry: Err("not in this test".into()),
            element_ids: Err("not in this test".into()),
            element_rules: Err("not in this test".into()),
            add_fonts: Err("not in this test".into()),
            name_font: Err("not in this test".into()),
            window_refresh: Err("not in this test".into()),
            panel_height: Err("not in this test".into()),
            layout_bounds: Err("not in this test".into()),
            read_from_primary: Err("not in this test".into()),
            middle_press: Err("not in this test".into()),
            table: Vec::new(),
            layouts: phoecord_sigs::table::Layouts::missed("not in this test"),
        };
        let mut r = report(
            Some("1.0.0.1"),
            vec![Entry {
                name: "http_send".into(),
                result: Err(ResolveError::NotFound),
            }],
        );
        r.structural = Some(targets);
        let l10n = Localizer::new("en");
        let text = lines(&r, true, &l10n).join("\n");
        for part in [
            l10n.t("cli-check-structural"),
            l10n.t("cli-check-structural-found"),
            "0x0041c510".into(),
            "gateway_send".into(),
            "0x0049e5f0".into(),
        ] {
            assert!(text.contains(&part), "{part} not in {text}");
        }
        assert!(r.passed(), "the one AOB miss is found structurally");
        r.table = None;
        assert!(!r.passed(), "no table and structural misses");
    }

    #[test]
    fn locators_get_their_own_rows() {
        use phoecord_loader::check::{Located, LocatorEntry};
        use phoecord_loader::locators::LocatorError;
        let mut r = report(None, Vec::new());
        r.locators = vec![
            LocatorEntry {
                name: "http_send",
                result: Ok(Located {
                    rvas: vec![("send", 0x2000)],
                    how: "masked AOB".into(),
                }),
            },
            LocatorEntry {
                name: "allocator",
                result: Err(LocatorError::Missing {
                    what: "__rust_alloc".into(),
                }),
            },
        ];
        let l10n = Localizer::new("en");
        let text = lines(&r, true, &l10n).join(
            "
",
        );
        for part in [
            l10n.t("cli-check-locators"),
            "send 0x00002000 (masked AOB)".into(),
            "__rust_alloc: not found".into(),
            "Found 1 of 2".into(),
        ] {
            assert!(text.contains(&part), "{part} not in {text}");
        }
    }

    /// CI logs of a public repository: names and statuses, no address anywhere.
    #[test]
    fn without_addresses_no_rva_is_printed() {
        use phoecord_loader::check::{Located, LocatorEntry};
        use phoecord_loader::locators::LocatorError;
        let mut r = report(
            Some("1.0.0.1"),
            vec![Entry {
                name: "send".into(),
                result: Ok(0x1020),
            }],
        );
        r.locators = vec![
            LocatorEntry {
                name: "http_send",
                result: Ok(Located {
                    rvas: vec![("send", 0x2000)],
                    how: "masked AOB".into(),
                }),
            },
            LocatorEntry {
                name: "allocator",
                result: Err(LocatorError::Bad {
                    what: "__rust_alloc".into(),
                    why: "call at 0x3000".into(),
                }),
            },
        ];
        let l10n = Localizer::new("en");
        let text = lines(&r, false, &l10n).join("\n");
        for part in [
            "send".to_string(),
            "http_send".into(),
            "allocator".into(),
            l10n.t("cli-check-found"),
            l10n.t("cli-check-missed"),
        ] {
            assert!(text.contains(&part), "{part} not in {text}");
        }
        for hidden in ["0x", "masked AOB", &l10n.t("cli-check-head-address")] {
            assert!(!text.contains(hidden), "{hidden} in {text}");
        }
    }
}

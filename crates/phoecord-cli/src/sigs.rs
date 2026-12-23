//! `phoecord sigs <exe> [--no-addresses]` (task 2.4.22): runs every structural locator on a client
//! exe read from disk, without running it, and prints each as found or missed. The in-process
//! transport's targets (`http_send`, `rust_alloc`, `gateway_frame`, `frame_schedule`, ...) are
//! printed with the RVAs they resolve to; the other locators by name and status. Fails (exit
//! code 1) unless every locator finds its target. Read-only, and needs no signature table: this
//! is how a new Phoenix build is checked before a table exists for it.

use crate::tf;
use anyhow::{Context, Result};
use phoecord_i18n::Localizer;
use phoecord_sigs::{check, file::BinaryFile, index::Index};
use std::path::Path;

/// The names printed with their RVAs or values: the transport's targets, the table names found
/// structurally, the layouts and the view renders.
fn is_target(name: &str) -> bool {
    phoecord_sigs::targets::NAMES.contains(&name)
        || phoecord_sigs::table::NAMES.contains(&name)
        || phoecord_sigs::table::LAYOUT_NAMES.contains(&name)
        || name.starts_with("table ")
        || name.starts_with("view ")
        || name.starts_with("plugin ")
        || name.starts_with("check ")
        || phoecord_sigs::locate::views::VIEW_TYPES
            .iter()
            .any(|(render, _)| *render == name)
}

pub fn run(exe: &Path, addresses: bool, l10n: &Localizer) -> Result<()> {
    let bytes = std::fs::read(exe).with_context(|| {
        tf(
            l10n,
            "cli-check-err-read",
            &[("path", &exe.display().to_string())],
        )
    })?;
    let path = exe.display().to_string();
    let parsed = BinaryFile::parse(&path, &bytes)
        .map_err(|e| anyhow::anyhow!("{e}"))
        .with_context(|| tf(l10n, "cli-sigs-err-parse", &[("path", &path)]))?;
    let image = parsed.image();
    // Windows Phoenix (PE64 with `.pdata`, Win64) or Linux Phoenix (ELF, System V; task 3.4.2).
    let Some(isa) = parsed.desktop_isa() else {
        anyhow::bail!(tf(l10n, "cli-sigs-not-windows", &[("path", &path)]));
    };
    let ix = Index::new(image, isa);
    let (found, targets) = check::desktop(image, &ix);
    for line in lines(&found, addresses, l10n) {
        println!("{line}");
    }
    // What a build without a signature table of its own gets (Discord 2.0.x Stable and Canary):
    // the layouts the hooks read and the table names found from code. A missed layout is printed
    // like a missed locator, so the build watch lists it too.
    let layouts = targets
        .layouts
        .report()
        .into_iter()
        .map(|(name, r)| (name.to_owned(), r))
        .collect::<Vec<_>>();
    println!("{}", l10n.t("cli-sigs-layouts"));
    for line in rows(&layouts, addresses, l10n) {
        println!("{line}");
    }
    // What the loader needs besides (plugin targets, the table names and view renders a build
    // cannot do without, the startup checks): counted with the locators and layouts, so "every
    // locator found" means every feature has what it needs. What a build may do without is listed
    // apart and fails nothing.
    let runtime = check::runtime(image, &targets);
    for (head, lines) in [
        ("cli-sigs-runtime", &runtime.required),
        ("cli-sigs-optional", &runtime.optional),
    ] {
        for line in section(head, lines, addresses, l10n) {
            println!("{line}");
        }
    }
    let required = || found.iter().chain(&layouts).chain(&runtime.required);
    let ok = required().filter(|(_, r)| r.is_ok()).count();
    println!(
        "{}",
        tf(
            l10n,
            "cli-sigs-total",
            &[
                ("found", &ok.to_string()),
                ("total", &required().count().to_string()),
            ]
        )
    );
    if required().any(|(_, r)| r.is_err()) {
        anyhow::bail!(l10n.t("cli-sigs-failed"));
    }
    Ok(())
}

/// The lines of `found` under the line `head` that counts them.
fn section(head: &str, found: &[check::Line], addresses: bool, l10n: &Localizer) -> Vec<String> {
    let ok = found.iter().filter(|(_, r)| r.is_ok()).count();
    let mut out = vec![tf(
        l10n,
        head,
        &[
            ("found", &ok.to_string()),
            ("total", &found.len().to_string()),
        ],
    )];
    out.extend(rows(found, addresses, l10n));
    out
}

/// One row per locator, then the summary. Without `addresses` a row is its name and status only.
fn lines(found: &[check::Line], addresses: bool, l10n: &Localizer) -> Vec<String> {
    let mut out = vec![l10n.t("cli-sigs-head")];
    out.extend(rows(found, addresses, l10n));
    let ok = found.iter().filter(|(_, r)| r.is_ok()).count();
    out.push(tf(
        l10n,
        "cli-check-summary",
        &[
            ("found", &ok.to_string()),
            ("total", &found.len().to_string()),
        ],
    ));
    out
}

/// One row each: name and status, with the RVAs of the transport's targets, the layouts and the
/// table names (and every miss's reason) when `addresses`.
fn rows(found: &[check::Line], addresses: bool, l10n: &Localizer) -> Vec<String> {
    let width = found
        .iter()
        .map(|(n, _)| n.chars().count())
        .max()
        .unwrap_or(0);
    let mut out = Vec::new();
    for (name, result) in found {
        let detail = match result {
            Ok(rvas) if addresses && is_target(name) => {
                format!("{}  {rvas}", l10n.t("cli-check-found"))
            }
            Ok(_) => l10n.t("cli-check-found"),
            // The reason can name what was read out of the binary.
            Err(why) if addresses => format!("{}: {why}", l10n.t("cli-check-missed")),
            Err(_) => l10n.t("cli-check-missed"),
        };
        out.push(format!("  {name:<width$}  {detail}"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found() -> Vec<check::Line> {
        vec![
            ("http_send".into(), Ok("0x0041c510".into())),
            ("views".into(), Ok("162 named at 0x140376340".into())),
            ("gateway_frame".into(), Err("2 candidates at 0x1234".into())),
        ]
    }

    #[test]
    fn targets_carry_rvas_and_others_their_status() {
        let l10n = Localizer::new("en");
        let text = lines(&found(), true, &l10n).join("\n");
        for part in [
            "http_send",
            "0x0041c510",
            "views",
            "2 candidates",
            "Found 2 of 3",
        ] {
            assert!(text.contains(part), "{part} not in {text}");
        }
        assert!(!text.contains("0x140376340"), "{text}");
    }

    #[test]
    fn a_section_counts_its_names_and_prints_every_miss() {
        let names = [
            ("view typing_render".to_owned(), Ok("0x066fbe30".to_owned())),
            (
                "view member_row_render".to_owned(),
                Err("matched 0 times".to_owned()),
            ),
        ];
        for lang in ["en", "ru", "pl", "es", "tr"] {
            let l10n = Localizer::new(lang);
            let text = section("cli-sigs-runtime", &names, true, &l10n).join("\n");
            for part in [
                "1",
                "2",
                "0x066fbe30",
                "member_row_render",
                "matched 0 times",
            ] {
                assert!(text.contains(part), "{lang}: {part} not in {text}");
            }
            assert!(!text.contains("cli-sigs-runtime"), "{lang}: {text}");
            let bare = section("cli-sigs-runtime", &names, false, &l10n).join("\n");
            assert!(!bare.contains("0x"), "{lang}: {bare}");
        }
    }

    #[test]
    fn without_addresses_no_address_is_printed() {
        let l10n = Localizer::new("ru");
        let text = lines(&found(), false, &l10n).join("\n");
        assert!(!text.contains("0x"), "{text}");
        assert!(text.contains("http_send"), "{text}");
    }
}

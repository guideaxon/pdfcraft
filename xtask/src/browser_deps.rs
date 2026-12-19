//! `cargo xtask browser-deps`: keep bundled browsers and JS browser tooling out of the repository.
//!
//! PdfCraft is Rust only (CLAUDE.md). A dependency that vendors or drives a browser
//! (Playwright, Puppeteer, Remotion, Electron, CEF, WebView wrappers, WebDriver clients) brings
//! an outdated Chromium into the supply chain. This gate fails when
//! - `Cargo.lock` contains a browser-driving or browser-embedding crate ([`BANNED_CRATES`]), or
//! - git tracks JS package tooling ([`BANNED_FILES`]).
//!
//! The same crates are denied for cargo-deny in `deny.toml` (`[bans]`); keep the two lists equal
//! (a test checks it). The one browser use, `cargo xtask demo-pdf`, launches the system browser
//! as an external process on our own page and needs no crate.

use std::process::Command;

use anyhow::{Context, Result, bail};

/// Crates that drive or embed a browser. Keep equal to the `deny` list in `deny.toml`.
pub const BANNED_CRATES: &[&str] = &[
    "chromiumoxide",
    "headless_chrome",
    "fantoccini",
    "thirtyfour",
    "wry",
    "tauri",
    "tauri-runtime",
    "webview2-com",
    "cef",
    "playwright",
    "puppeteer",
];

/// File names (last path component) of JS package tooling that must not be tracked.
pub const BANNED_FILES: &[&str] =
    &["package.json", "package-lock.json", "npm-shrinkwrap.json", "pnpm-lock.yaml", "yarn.lock", ".npmrc", "bun.lock", "bun.lockb"];

/// Banned packages named in a `Cargo.lock` text.
pub fn banned_in_lock(lock: &str) -> Vec<String> {
    let mut found: Vec<String> = lock
        .lines()
        .filter_map(|l| l.trim().strip_prefix("name = \"")?.strip_suffix('"'))
        .filter(|n| BANNED_CRATES.contains(n))
        .map(str::to_owned)
        .collect();
    found.sort();
    found.dedup();
    found
}

/// Tracked paths whose file name is banned JS tooling. `vendor/` copies are skipped: their own
/// upstream files are not ours, and no vendored crate runs them.
pub fn banned_tracked<'a>(paths: impl IntoIterator<Item = &'a str>) -> Vec<&'a str> {
    paths
        .into_iter()
        .filter(|p| !p.starts_with("vendor/"))
        .filter(|p| p.rsplit('/').next().is_some_and(|name| BANNED_FILES.contains(&name)))
        .collect()
}

pub fn run(_: &[String]) -> Result<()> {
    let root = crate::gates::root();
    let mut problems = Vec::new();

    let lock_path = root.join("Cargo.lock");
    let lock = std::fs::read_to_string(&lock_path).with_context(|| format!("reading {}", lock_path.display()))?;
    for name in banned_in_lock(&lock) {
        problems.push(format!("Cargo.lock: `{name}` drives or embeds a browser (see xtask/src/browser_deps.rs)"));
    }

    let out = Command::new("git").arg("-C").arg(&root).args(["ls-files", "-z"]).output().context("git ls-files")?;
    if !out.status.success() {
        bail!("git ls-files failed: {}", String::from_utf8_lossy(&out.stderr));
    }
    let listing = String::from_utf8_lossy(&out.stdout);
    for path in banned_tracked(listing.split('\0').filter(|p| !p.is_empty())) {
        problems.push(format!("{path}: JS package tooling is tracked; the product and build are Rust only (CLAUDE.md)"));
    }

    if problems.is_empty() {
        println!("OK: no browser-driving crates and no tracked JS package tooling.");
        return Ok(());
    }
    for p in &problems {
        println!("  - {p}");
    }
    bail!("{} browser dependency problem(s)", problems.len())
}

/// The `deny.toml` crate names, for the equality test.
#[cfg(test)]
fn deny_toml_crates(deny: &str) -> Vec<String> {
    deny.lines().filter_map(|l| l.trim().strip_prefix("{ crate = \"")?.split('"').next().map(str::to_owned)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn finds_banned_crates_in_a_lock() {
        let lock =
            "[[package]]\nname = \"serde\"\nversion = \"1\"\n\n[[package]]\nname = \"wry\"\nversion = \"0.5\"\n\n[[package]]\nname = \"wry\"\n";
        assert_eq!(banned_in_lock(lock), vec!["wry".to_string()]);
        assert!(banned_in_lock("name = \"wry-like\"\nname = \"egui\"").is_empty());
    }

    #[test]
    fn finds_tracked_js_tooling_but_not_vendor_or_lookalikes() {
        let paths = ["crates/a/src/lib.rs", "tools/ui/package.json", ".npmrc", "docs/package.json.md", "vendor/x/package.json", "web/yarn.lock"];
        assert_eq!(banned_tracked(paths), vec!["tools/ui/package.json", ".npmrc", "web/yarn.lock"]);
    }

    #[test]
    fn deny_toml_bans_exactly_the_gate_list() {
        let deny = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../deny.toml")).unwrap();
        let mut in_toml = deny_toml_crates(&deny);
        in_toml.sort();
        let mut in_gate: Vec<String> = BANNED_CRATES.iter().map(|s| (*s).to_owned()).collect();
        in_gate.sort();
        assert_eq!(in_toml, in_gate);
    }

    #[test]
    fn the_repository_is_clean_today() {
        let lock = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../Cargo.lock")).unwrap();
        assert!(banned_in_lock(&lock).is_empty());
    }
}

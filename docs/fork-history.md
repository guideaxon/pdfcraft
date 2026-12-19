> **Note:** We only want to pull `upstream/main` changes, and not other users' upstream changes (other branches, open PRs, forks or tags).
>
> Clarification: if other upstream branches or PRs are merged into `upstream/main`, those changes are fine, because we are still only taking changes from `upstream/main` itself.

## Fork changes

Changes this fork makes on top of `upstream/main`. Keep each one when merging upstream; a merge that drops one needs a second look.

### 2026-12-19: merged `upstream/main` at `1a5e21999`

- First sync since release 0.18.0: 6,001 commits, taken as one merge of `upstream/main` only (the release tags after v0.18.1 are not on `main`, so they were not used).
- Reviewed read-only by area before merging: supply chain, build scripts and xtask, parsers/crypto/signing, JS/XFA/OCR, automation/MCP/redact, web bridge and UI control, rendering, provenance. No malice, no provenance problem and no Critical issue was found.
- **Trust decision:** `storytold` is accepted as a trusted upstream. Upstream moved its PDF parser, filters, crypto, signature verification, the patched `hayro*` renderer, the control channel and the updater into git dependencies on `storytold/craft-libs` (pinned rev `3d597d24`), `craft-ai-integrations`, and forks of `egui`, `winit` and `winprint.rs`. Those revs were not audited. Revisit mirroring or forking `craft-libs`.
- **Checked after the merge:** `browser-deps`, `layers`, `assets`, `license-check`, `pdf-deps`, `netcheck`, `cargo deny`; tests for `sign` (including the crypto negative vectors), `render` (including the budget tests), `cli` and `automation`; clippy `-D warnings` and `fmt` on `automation`, `cli` and `xtask`; `cargo xtask fuzz` (41,121 runs, 0 crashes, 0 hangs). Not run: the other crates' tests, the wasm check, a corpus-backed fuzz.
- **Known, left as is:** clippy 1.95 reports four style lints in upstream code (`pdfcraft-edit`: 3 `collapsible_match`; `pdfcraft-forms`: 1 "boolean expression can be simplified").
- **Conflict resolutions:** `CLAUDE.md` keeps our full copy (upstream reduced it to `@AGENTS.md`); `AGENTS.md` takes upstream's rewrite plus our browser-safety section; the batch code combines our `redact`/`mirror` steps with upstream's `dry_run` and `--log`. Fixes made while merging: a mirrored dry run no longer creates folders (test added), copied non-PDF files keep their extension in planned and numbered names, and the `redact` step's scratch session keeps the caller's JavaScript setting.

### 2026-12-19: the auto-update check is turned off

This fork's builds never ask upstream's release channel for a release, so no update of upstream's binary can be offered or installed.

- `apps/pdfcraft/src/main.rs`: `set_startup_update_check(false)` (upstream: `!is_nightly()`).
- `crates/ui-egui/src/app.rs`: `AppServices::system` passes `platform::updates::no_upstream_source()` instead of `None` (`None` meant GitHub).
- `crates/ui-egui/src/platform/updates.rs`: `no_upstream_source()` answers every check with "Updates are turned off in this fork" and touches no network. `RELEASES_PAGE` (opened by the web build) points at this fork's releases.
- Tests that give the app their own release source are unaffected.
- On the next merge, check that `AppServices::system` still passes the source and that `set_startup_update_check` is still `false`. To point the fork at its own channel later, replace `no_upstream_source()` with a source that reads this fork's releases.

### 2026-12-19: the GitHub Actions workflows are disabled

- `.github/workflows/` is renamed to `.github/workflows.disabled/`, so nothing runs on this fork. Upstream's release, nightly, signing and notification workflows reference upstream's secrets and call `storytold/craft-common-actions@main`, a mutable ref.
- Nothing else in `.github/` moved. `packaging/nightly-release-tests.py` and some docs still name `.github/workflows/...`; they describe upstream's layout.
- On a merge, upstream changes to workflow files should land under `.github/workflows.disabled/` through rename detection, or as new files under `.github/workflows/`. Move any new file into `workflows.disabled/` before pushing.

### Open follow-ups from the review

- MCP does not refuse to start without `--automation-read-root` and `--automation-write-root`, although `AGENTS.md` rule 18 says it must. Enforce it or drop the rule.
- The independent redaction proof (`crates/redact/src/verify`) is not called by `redact_apply`.
- Review `craft-libs@3d597d24` (`craft-pdf`, `craft-pkcs7`, `automation::server`, `craft-update`, `craft-web-host`), or mirror it.
- `?control` in the web build exposes `window.pdfcraft` (UI commands, state, screenshots); strip it from production web builds.
- The zip writer in `crates/export` swallows errors, so a failed docx/pptx export can be empty.

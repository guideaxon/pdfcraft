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

### 2026-12-19: a standalone MCP server needs both automation roots

- `AGENTS.md` rule 18 says `pdfcraft-cli mcp` must refuse to start without `--automation-read-root` and `--automation-write-root`, but upstream's code did not enforce it: a plain `mcp` ran with no folder limits, and an agent could reach every file the account can.
- `apps/pdfcraft-cli/src/run.rs`: a server not held to the open window's agent folders (`--headless`, or plain `mcp` while no window is let in) now refuses to start unless both flags are given. The window-held setup (agents let in through Preferences › AI Integrations) is unchanged, because the window holds agents to its own folders.
- For a read-only setup, give an empty scratch folder as the write root. Help text and `docs/mcp.md` say so.
- Tests that started a standalone `mcp` without folders now give both (`mcp_compact`, `mcp_live`, `automation_roots`); `a_standalone_server_refuses_to_start_without_both_roots` proves the refusal and fails with the check removed. `no_flags_means_no_confinement` was removed, and `a_root_left_out_grants_none_of_its_access` became `each_root_confines_only_its_own_access`.
- On the next merge, check that the check in `mcp()` survived and that upstream has not added a test that starts a standalone `mcp` without folders.

### 2026-12-19: redaction is proven before it is kept

- Upstream's independent proof (`crates/redact/src/verify`) was never called by the product. `pdfcraft_redact::apply_proven` now captures what applying will remove, applies on a copy, sweeps the result and keeps it only when `Proof::blocking_failure()` is `None`; `Edit::ApplyRedactions` (`crates/engine/src/edit/run.rs`) calls it instead of `apply`. A refusal is `RedactError::ProofFailed` and leaves the document as it was.
- **Refused:** a region whose own page content is still shown (new `Excision::still_shown`: glyphs, an image, a path or a shading, or glyphs "removed" from content that did not change), and removed text on the page text, the Info dictionary, the XMP packet or an earlier revision.
- **Not refused, on purpose:** a copy of the text in an object string, the raw file, a decoded stream or an attachment (a bookmark, a comment or an attachment that applying leaves and reports as `still_holding`, which the sweep cannot tell from a real survivor), and anything the proof could not sweep (an encrypted output, a limit hit, a page it cannot decode). So the proof does not yet make every redaction "verified": `Proof::passed()` is stricter than the gate, and its result is not yet shown to the person.
- Cost: one more interpreter pass per marked page and a full serialize-and-sweep per apply.
- Tests: `tests_verify` in `crates/redact` (the two "refused" tests fail with the gate disabled). The one-line call in the engine has no test of its own that fails without it, because every way to make the proof refuse needs a defect in `apply`.
- On the next merge, check that `Edit::ApplyRedactions` still calls `apply_proven`.

### Rule for every sync: read the `craft-libs` diff

When a sync moves the pinned `craft-libs` rev (`craft-pdf`, `craft-pkcs7`, `craft-xml`, `craft-update` and the rest all move together), read the diff between the old and new revs for the crates that carry the most trust before merging: `craft-pdf` (parser, filters, decode budgets, crypto), `craft-pkcs7` (signature verification), `automation::server` and the control/MCP code, and `craft-web-host`. Then rerun the sign negative vectors (`crates/sign/tests/it/crypto.rs`), the render budget tests and `cargo xtask fuzz`. Mirroring `craft-libs` under this fork's account (with cargo source replacement, keeping the commit hashes) is deferred until we ship builds or the upstream repo disappears; the `cargo deny` sources would then need the mirror.

### Open follow-ups from the review

- Show the redaction proof's result to the person, and decide whether the copies it cannot tell from `still_holding` should refuse. Today only clear failures refuse.
- Review `craft-libs@3d597d24` (`craft-pdf`, `craft-pkcs7`, `automation::server`, `craft-update`, `craft-web-host`), or mirror it.
- `?control` in the web build exposes `window.pdfcraft` (UI commands, state, screenshots); strip it from production web builds.
- The zip writer in `crates/export` swallows errors, so a failed docx/pptx export can be empty.

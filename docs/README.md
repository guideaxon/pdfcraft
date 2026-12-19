PdfCraft is a Rust workspace, so you build it with Cargo.

**Prerequisites**
- A current stable Rust toolchain (install it with [rustup](https://rustup.rs)).
- Optional: clone the fonts repo so the Japanese fonts get embedded and their tests run:
  ```
  git clone https://github.com/storytold/craft-fonts ../craft-fonts
  ```
  Then set `CRAFT_FONTS_DIR=../craft-fonts`. Without it the build still works, and the font tests skip.

**Build and run the desktop app**
```
cargo build -p pdfcraft
cargo run -p pdfcraft -- path\to\file.pdf
```
Add `--release` for an optimized build.

**Other useful targets**
- Headless CLI and automation: `cargo run -p pdfcraft-cli -- tools` lists the tools, and `cargo run -p pdfcraft-cli -- run --script steps.json --root DIR` runs a script.
- Demo PDF: `cargo xtask demo-pdf`. It needs a current Chrome, Chromium or Edge (see `assets/demo/README.md`).

**Checks before a commit**
```
cargo fmt --check
cargo clippy -p <crate> -j 2 --all-targets -- -D warnings
cargo test -p <crate> -j 2
cargo xtask layers
cargo xtask assets
```

The project instructions say to scope clippy and tests to the crates you touched (`-p <crate> -j 2`). A full `--workspace` build has locked up development machines, and CI runs the full build on every PR.

I haven't run any of these commands. They come from the repo's CLAUDE.md. For the wasm build and other details, check `plan/STATUS.md` and the README of the crate you're working on.
---
A fresh `cargo build -p pdfcraft` finished in 12 seconds, because everything was already compiled. `target\debug\pdfcraft.exe` is in place.

Two warnings are showing, and neither blocks the build:
- **Lint expectation:** `#[expect(dead_code)]` at [preferences.rs:32](crates/ui-egui/src/dialogs/preferences.rs#L32) is unfulfilled. The helpers it covers are now used, so the attribute can be dropped. This is existing repo code, and I haven't changed it.
- **Cargo patch:** a notice about a patched package version not matching `Cargo.lock`. It's cut off in the output above, so I haven't seen the package name. I can look at it if you want.

You can launch the app with `cargo run -p pdfcraft -- path\to\file.pdf`.

---

Yes. [target\debug\pdfcraft.exe](target/debug/pdfcraft.exe) is a standalone executable, so you can double-click it or make a shortcut to it. It opens the app empty, and you can open a PDF from inside the app. You can also drag a PDF onto the exe or the shortcut to open it directly.

To make a desktop shortcut, run this in PowerShell:

```powershell
$s = (New-Object -ComObject WScript.Shell).CreateShortcut("$env:USERPROFILE\Desktop\PdfCraft.lnk")
$s.TargetPath = "D:\GAXON\pdfcraft\target\debug\pdfcraft.exe"
$s.WorkingDirectory = "D:\GAXON\pdfcraft"
$s.Save()
```

- **Rebuilds:** the shortcut points at the build output, so it only changes when you rebuild.
- **Release build:** for a faster, smaller exe, run `cargo build -p pdfcraft --release -j 2`. It takes a long time, and the exe lands in `target\release\`. Cargo reports the debug profile here as already optimized, so you may not notice much difference.
- **Console window:** I haven't launched the exe, so I don't know whether a console window opens alongside the app.

I can launch it now to check how it behaves if you want.
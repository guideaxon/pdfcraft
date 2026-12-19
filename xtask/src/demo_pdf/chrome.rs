//! Locating a Chromium-based browser and printing HTML to PDF with it.

use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};

/// The oldest Chrome/Chromium major the showcase build accepts. Google patches only the current
/// Stable major, so an old browser is an unpatched one; it renders only our own `file://` page,
/// but keep it current anyway. Raise this when it falls far behind (`--allow-old-chrome` is the
/// per-run override). It is a floor, not the latest version: never copy a version number here
/// from a document or report, look it up.
pub const MIN_CHROME_MAJOR: u32 = 140;

/// Find a Chrome/Chromium binary. `explicit` (from `--chrome`) wins, then the
/// `PDFCRAFT_CHROME` environment variable, then well-known install locations, then `PATH`.
/// The generic `CHROME` variable is deliberately not read: other tools set it, and whatever it
/// names would be launched.
pub fn find(explicit: Option<&Path>) -> Result<PathBuf> {
    if let Some(path) = explicit {
        if path.is_file() {
            return Ok(path.to_path_buf());
        }
        bail!("--chrome {} does not exist", path.display());
    }
    if let Some(path) = env::var_os("PDFCRAFT_CHROME").map(PathBuf::from) {
        if path.is_file() {
            return Ok(path);
        }
        bail!("PDFCRAFT_CHROME={} does not exist", path.display());
    }

    let mut candidates: Vec<PathBuf> = [
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        "/Applications/Chromium.app/Contents/MacOS/Chromium",
        "/Applications/Google Chrome Canary.app/Contents/MacOS/Google Chrome Canary",
        "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
    ]
    .iter()
    .map(PathBuf::from)
    .collect();
    if let Some(home) = env::var_os("HOME") {
        candidates.push(Path::new(&home).join("Applications/Google Chrome.app/Contents/MacOS/Google Chrome"));
    }
    for var in ["ProgramFiles", "ProgramFiles(x86)", "LocalAppData"] {
        if let Some(base) = env::var_os(var) {
            let base = PathBuf::from(base);
            candidates.push(base.join(r"Google\Chrome\Application\chrome.exe"));
            candidates.push(base.join(r"Microsoft\Edge\Application\msedge.exe"));
        }
    }
    if let Some(found) = candidates.into_iter().find(|p| p.is_file()) {
        return Ok(found);
    }

    let names = ["google-chrome", "google-chrome-stable", "chromium", "chromium-browser", "chrome", "chrome.exe", "msedge"];
    let path = env::var_os("PATH").unwrap_or_default();
    for dir in env::split_paths(&path) {
        for name in names {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }
    bail!(
        "could not find Google Chrome or Chromium; install one or pass --chrome <path> \
         (or set PDFCRAFT_CHROME)"
    )
}

/// The leading major version in `--version` output such as `Google Chrome 130.0.6723.58`.
fn parse_major(text: &str) -> Option<u32> {
    text.split_whitespace().find(|t| t.contains('.') && t.starts_with(|c: char| c.is_ascii_digit())).and_then(|t| {
        let digits: String = t.chars().take_while(char::is_ascii_digit).collect();
        digits.parse().ok()
    })
}

/// The browser's major version, or `None` when it cannot be read. Windows `chrome.exe` prints
/// nothing for `--version`, so the file's product version is read instead.
fn detect_major(chrome: &Path) -> Option<u32> {
    let out = if cfg!(windows) {
        Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", "& { param($p) (Get-Item -LiteralPath $p).VersionInfo.ProductVersion }"])
            .arg(chrome)
            .output()
            .ok()?
    } else {
        Command::new(chrome).arg("--version").output().ok()?
    };
    parse_major(&String::from_utf8_lossy(&out.stdout))
}

/// What to do about a browser whose major is `major`: an error when it is below the floor and
/// `allow_old` is not set, a warning when the version is unknown or old but allowed.
fn check_major(major: Option<u32>, allow_old: bool) -> Result<Option<String>> {
    match major {
        None => Ok(Some("could not read the browser version; make sure it is up to date".into())),
        Some(m) if m >= MIN_CHROME_MAJOR => Ok(None),
        Some(m) if allow_old => Ok(Some(format!("browser major {m} is below {MIN_CHROME_MAJOR}; continuing because of --allow-old-chrome"))),
        Some(m) => {
            bail!("browser major {m} is older than {MIN_CHROME_MAJOR} and no longer receives security fixes; update it or pass --allow-old-chrome")
        }
    }
}

/// Refuse (or warn about) an out-of-date browser before it is launched.
pub fn require_current(chrome: &Path, allow_old: bool) -> Result<()> {
    if let Some(warning) = check_major(detect_major(chrome), allow_old)? {
        eprintln!("demo-pdf: warning: {warning}");
    }
    Ok(())
}

/// Print `html` to `pdf` with headless Chrome. Chrome emits a tagged PDF and,
/// with `--generate-pdf-document-outline`, bookmarks built from the headings.
///
/// Some Chrome builds finish writing the PDF but linger afterwards, so rather
/// than only waiting for exit we poll for a complete file and then stop Chrome.
pub fn print_to_pdf(chrome: &Path, html: &Path, pdf: &Path, log: &Path) -> Result<()> {
    if pdf.exists() {
        fs::remove_file(pdf).with_context(|| format!("removing stale {}", pdf.display()))?;
    }
    let mut print_arg = OsString::from("--print-to-pdf=");
    print_arg.push(pdf);
    let log_file = fs::File::create(log).with_context(|| format!("creating {}", log.display()))?;

    let profile = TempProfile::new();
    let mut child = Command::new(chrome)
        .args(chrome_args(&profile.0, print_arg, super::file_url(html)))
        .stdout(Stdio::null())
        .stderr(log_file)
        .spawn()
        .with_context(|| format!("running {}", chrome.display()))?;

    let started = Instant::now();
    let mut last_len = None;
    // Chrome's Skia back-end writes the PDF incrementally, and every increment ends with its own
    // `%%EOF`: a stable file that looks complete can still grow while later pages rasterise. Only
    // treat the file as finished after the size has been quiet for several consecutive polls.
    let mut quiet_polls = 0;
    loop {
        if let Some(status) = child.try_wait()? {
            // On Windows the launched `chrome.exe` can exit while its child processes are still
            // writing the PDF, so give the file up to 60 s to appear, and only accept it once the
            // size has been quiet and the file complete for 5 consecutive one-second polls.
            if wait_for_settled_pdf(pdf, Duration::from_secs(60), Duration::from_millis(1000), 5) {
                return Ok(());
            }
            bail!("Chrome exited with {status} without writing {}; see {}", pdf.display(), log.display());
        }
        if poll_settled_pdf(pdf, &mut last_len, &mut quiet_polls, 10) {
            stop(&mut child);
            return Ok(());
        }
        if started.elapsed() > Duration::from_secs(120) {
            stop(&mut child);
            bail!("Chrome timed out printing {}; see {}", html.display(), log.display());
        }
        thread::sleep(Duration::from_millis(500));
    }
}

/// Command-line arguments for a headless print. `MacAppCodeSignClone` is disabled because on macOS
/// every launch otherwise makes a code-sign clone of the app under `/private/var/folders`, and a
/// browser that is killed never removes it. The profile is a throwaway directory.
fn chrome_args(profile: &Path, print_arg: OsString, url: impl Into<OsString>) -> Vec<OsString> {
    let mut user_data = OsString::from("--user-data-dir=");
    user_data.push(profile);
    vec![
        "--headless=new".into(),
        "--disable-gpu".into(),
        // The page is self-contained (see `demo_pdf::remote_fetches`); if a remote reference
        // sneaks in, it must fail instead of making headless Chrome browse the network.
        "--host-resolver-rules=MAP * ~NOTFOUND".into(),
        "--disable-features=MacAppCodeSignClone".into(),
        user_data,
        "--no-pdf-header-footer".into(),
        "--generate-pdf-document-outline".into(),
        print_arg,
        url.into(),
    ]
}

/// Ask Chrome to quit (SIGTERM on Unix) so it can clean up after itself, and kill it only if it
/// is still running after a few seconds.
fn stop(child: &mut Child) {
    #[cfg(unix)]
    {
        let _ = Command::new("kill").arg("-TERM").arg(child.id().to_string()).status();
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if matches!(child.try_wait(), Ok(Some(_))) {
                return;
            }
            thread::sleep(Duration::from_millis(100));
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// A throwaway Chrome profile directory, removed when dropped (also on error paths).
struct TempProfile(PathBuf);

impl TempProfile {
    fn new() -> Self {
        Self(env::temp_dir().join(format!("pdfcraft-chrome-profile-{}", std::process::id())))
    }
}

impl Drop for TempProfile {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A PDF is complete once its trailer's `%%EOF` marker has been written.
fn is_complete(pdf: &Path) -> bool {
    fs::read(pdf).map(|bytes| bytes.len() > 1024 && bytes[bytes.len() - 1024..].windows(5).any(|w| w == b"%%EOF")).unwrap_or(false)
}

/// Check whether `pdf` is complete and unchanged since `last_len`, updating `last_len` and
/// `quiet_polls`. Returns `true` once `quiet_polls` reaches `required_quiet_polls`.
fn poll_settled_pdf(pdf: &Path, last_len: &mut Option<u64>, quiet_polls: &mut usize, required_quiet_polls: usize) -> bool {
    let len = fs::metadata(pdf).map(|m| m.len()).ok();
    let settled = if len == *last_len && len.is_some() && is_complete(pdf) {
        *quiet_polls += 1;
        *quiet_polls >= required_quiet_polls.max(1)
    } else {
        *quiet_polls = 0;
        false
    };
    *last_len = len;
    settled
}

/// Poll `pdf` after the top-level Chrome process exits until the file exists, is complete, and
/// keeps the same byte length across `required_quiet_polls` consecutive polls of `poll_interval`,
/// or until `timeout` elapses.
fn wait_for_settled_pdf(pdf: &Path, timeout: Duration, poll_interval: Duration, required_quiet_polls: usize) -> bool {
    let deadline = Instant::now() + timeout;
    let mut last_len = None;
    let mut quiet_polls = 0;
    while Instant::now() < deadline {
        if poll_settled_pdf(pdf, &mut last_len, &mut quiet_polls, required_quiet_polls) {
            return true;
        }
        thread::sleep(poll_interval);
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestDir(PathBuf);

    impl TestDir {
        fn new(tag: &str) -> Self {
            let dir = env::temp_dir().join(format!("pdfcraft-chrome-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn args_disable_code_sign_clone_and_use_throwaway_profile() {
        let args = chrome_args(Path::new("/tmp/prof"), OsString::from("--print-to-pdf=out.pdf"), "file:///a.html");
        assert!(args.iter().any(|a| a == "--disable-features=MacAppCodeSignClone"));
        assert!(args.iter().any(|a| a == "--user-data-dir=/tmp/prof"));
        assert_eq!(args.last().map(|a| a.as_os_str()), Some(std::ffi::OsStr::new("file:///a.html")));
    }

    #[test]
    fn args_block_network_and_never_disable_the_sandbox() {
        let args = chrome_args(Path::new("/tmp/prof"), OsString::from("--print-to-pdf=out.pdf"), "file:///a.html");
        assert!(args.iter().any(|a| a == "--host-resolver-rules=MAP * ~NOTFOUND"));
        assert!(!args.iter().any(|a| a.to_string_lossy().contains("sandbox") || a.to_string_lossy().contains("remote-debugging")));
    }

    #[test]
    fn parses_the_major_version() {
        assert_eq!(parse_major("Google Chrome 130.0.6723.58 \n"), Some(130));
        assert_eq!(parse_major("Chromium 126.0.6478.182 built on Debian"), Some(126));
        assert_eq!(parse_major("141.0.7390.55"), Some(141));
        assert_eq!(parse_major(""), None);
        assert_eq!(parse_major("Google Chrome"), None);
    }

    #[test]
    fn old_browsers_are_refused_unless_allowed() {
        assert!(check_major(Some(MIN_CHROME_MAJOR), false).unwrap().is_none());
        assert!(check_major(Some(MIN_CHROME_MAJOR - 1), false).is_err());
        assert!(check_major(Some(MIN_CHROME_MAJOR - 1), true).unwrap().is_some());
        assert!(check_major(None, false).unwrap().is_some());
    }

    #[test]
    fn temp_profile_is_removed_on_drop() {
        let profile = TempProfile::new();
        let dir = profile.0.clone();
        fs::create_dir_all(dir.join("Default")).unwrap();
        drop(profile);
        assert!(!dir.exists());
    }

    #[test]
    fn post_exit_wait_accepts_pdf_written_and_settled_after_launcher_exits() {
        let dir = TestDir::new("exit-test");
        let pdf = dir.0.join("chrome.pdf");

        let pdf_writer = pdf.clone();
        let writer = thread::spawn(move || {
            thread::sleep(Duration::from_millis(20));
            // Partial write without `%%EOF` while child processes are still rendering.
            let partial = vec![b'%'; 1500];
            fs::write(&pdf_writer, &partial).unwrap();

            thread::sleep(Duration::from_millis(20));
            let mut complete = partial;
            complete.extend_from_slice(&[b' '; 512]);
            complete.extend_from_slice(b"\n%%EOF\n");
            fs::write(&pdf_writer, &complete).unwrap();
            complete.len() as u64
        });

        assert!(wait_for_settled_pdf(&pdf, Duration::from_secs(5), Duration::from_millis(10), 5));
        let final_len = fs::metadata(&pdf).unwrap().len();
        let expected_len = writer.join().unwrap();
        assert_eq!(final_len, expected_len);
    }

    #[test]
    fn poll_settled_pdf_resets_quiet_count_when_incremental_eof_grows() {
        let dir = TestDir::new("increment-test");
        let pdf = dir.0.join("chrome.pdf");

        let mut last_len = None;
        let mut quiet_polls = 0;

        // Missing file never settles.
        assert!(!poll_settled_pdf(&pdf, &mut last_len, &mut quiet_polls, 5));
        assert_eq!(quiet_polls, 0);

        // First Skia increment already ends with `%%EOF`.
        let mut first_increment = vec![b'%'; 1500];
        first_increment.extend_from_slice(b"\n%%EOF\n");
        fs::write(&pdf, &first_increment).unwrap();

        // First observation records size; next 4 polls increment `quiet_polls` to 4 (< 5).
        assert!(!poll_settled_pdf(&pdf, &mut last_len, &mut quiet_polls, 5));
        assert_eq!(quiet_polls, 0);
        for expected_quiet in 1..=4 {
            assert!(!poll_settled_pdf(&pdf, &mut last_len, &mut quiet_polls, 5));
            assert_eq!(quiet_polls, expected_quiet);
        }

        // Second Skia increment grows the file before the 5th quiet poll: counter resets to 0.
        let mut final_increment = first_increment;
        final_increment.extend_from_slice(&[b' '; 1024]);
        final_increment.extend_from_slice(b"\n%%EOF\n");
        fs::write(&pdf, &final_increment).unwrap();

        assert!(!poll_settled_pdf(&pdf, &mut last_len, &mut quiet_polls, 5));
        assert_eq!(quiet_polls, 0);

        // Only after 5 consecutive unchanging polls at the new size does it report settled.
        for expected_quiet in 1..=4 {
            assert!(!poll_settled_pdf(&pdf, &mut last_len, &mut quiet_polls, 5));
            assert_eq!(quiet_polls, expected_quiet);
        }
        assert!(poll_settled_pdf(&pdf, &mut last_len, &mut quiet_polls, 5));
        assert_eq!(quiet_polls, 5);
    }

    #[test]
    fn post_exit_wait_times_out_when_pdf_is_never_written() {
        let dir = TestDir::new("timeout-test");
        let pdf = dir.0.join("missing.pdf");

        assert!(!wait_for_settled_pdf(&pdf, Duration::from_millis(50), Duration::from_millis(10), 5));
    }
}

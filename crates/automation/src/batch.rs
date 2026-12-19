//! One-shot folder jobs shared by CLI and MCP. Discovery finishes before any output is made.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use pdfcraft_engine::{REDACT_MAX_WORDS, Session, ocr, optimize, redact_word_list};
use serde_json::{Value, json};

use crate::redact::NOTHING_MATCHED;
use crate::{Args, Automation, Result, ToolError, failed};

const MAX_ENTRIES: usize = 10_000;
const MAX_DEPTH: usize = 64;
const MAX_INPUT: u64 = 512 * 1024 * 1024;

struct Recipe<'a> {
    steps: Vec<&'a str>,
    images: optimize::ImageSettings,
    mono: optimize::MonoSettings,
    ocr: ocr::OcrSettings,
    /// Words and phrases the `redact` step searches for.
    words: Vec<String>,
    case_sensitive: bool,
    whole_words: bool,
    /// Copy every file the recipe does not handle to the same relative path, unchanged.
    mirror: bool,
}

impl<'a> Recipe<'a> {
    fn parse(auto: &Automation, args: &'a Args) -> Result<Self> {
        let steps = args.strs("steps")?;
        if steps.is_empty() || steps.len() > 4 {
            return Err(Args::wrong("steps", "one to four unique steps: convert, ocr, redact, optimize"));
        }
        let mut seen = HashSet::new();
        for (i, step) in steps.iter().enumerate() {
            if !matches!(*step, "convert" | "ocr" | "redact" | "optimize") || !seen.insert(*step) || (*step == "convert" && i != 0) {
                return Err(Args::wrong("steps", "unique convert/ocr/redact/optimize steps, with convert first when present"));
            }
        }
        for (keys, step) in [
            (&["ppi", "quality"][..], "optimize"),
            (&["dpi", "language", "skip_text_pages"][..], "ocr"),
            (&["redact_words", "case_sensitive", "whole_words", "mirror"][..], "redact"),
        ] {
            if !steps.contains(&step) && keys.iter().any(|k| args.get(k).is_some()) {
                return Err(failed(format!("{} settings need the {step} step", keys.join("/"))));
            }
        }
        let mut images = optimize::ImageSettings::REDUCE;
        let mut mono = optimize::MonoSettings::REDUCE;
        if let Some(ppi) = args.opt_num("ppi")? {
            if !(9.0..=1600.0).contains(&ppi) {
                return Err(Args::wrong("ppi", "9 to 1600"));
            }
            images.target_ppi = ppi;
            images.above_ppi = ppi * 1.5;
            // Black-and-white images keep Reduce File Size's higher resolution, at which text
            // stays legible, and are never taken below a higher `ppi` asked for.
            mono.target_ppi = mono.target_ppi.max(ppi);
            mono.above_ppi = mono.target_ppi * 1.5;
        }
        if let Some(q) = args.opt_int("quality")? {
            if !(1..=100).contains(&q) {
                return Err(Args::wrong("quality", "1 to 100"));
            }
            images.compression = optimize::Compression::Jpeg(q as u8);
        }
        if args.opt_num("dpi")?.is_some_and(|dpi| !(72.0..=600.0).contains(&dpi)) {
            return Err(Args::wrong("dpi", "72 to 600"));
        }
        let mut words = Vec::new();
        if steps.contains(&"redact") {
            let raw = args.strs("redact_words")?;
            if raw.len() > REDACT_MAX_WORDS {
                return Err(Args::wrong("redact_words", &format!("at most {REDACT_MAX_WORDS} words or phrases")));
            }
            words = redact_word_list(&raw.join(
                "
",
            ));
            if words.is_empty() {
                return Err(Args::wrong("redact_words", "at least one non-empty word or phrase"));
            }
        }
        Ok(Self {
            steps,
            images,
            mono,
            ocr: auto.ocr_settings(args)?,
            words,
            case_sensitive: args.opt_bool("case_sensitive")?.unwrap_or(false),
            whole_words: args.opt_bool("whole_words")?.unwrap_or(false),
            mirror: args.opt_bool("mirror")?.unwrap_or(false),
        })
    }

    fn accepts(&self, path: &Path) -> bool {
        let extension = path.extension().and_then(std::ffi::OsStr::to_str).unwrap_or("").to_ascii_lowercase();
        extension == "pdf" || (self.steps.contains(&"convert") && pdfcraft_engine::CONVERTIBLE.contains(&extension.as_str()))
    }

    /// Search `bytes` for the words and burn out every match. A document with no match comes back as it was.
    fn redact(&self, name: &str, bytes: &Arc<Vec<u8>>) -> Result<(Arc<Vec<u8>>, Value)> {
        // A scratch tool session, so the marks and the text cache die with the file.
        let mut scratch = Automation::new();
        let id = scratch.session.open(name, None, bytes.clone(), None).map_err(failed)?;
        let search = json!({"doc": id.0, "words": self.words, "case_sensitive": self.case_sensitive, "whole_words": self.whole_words});
        let marked = match scratch.redact_mark(&Args(&search)) {
            Ok(result) => result["marked"].as_u64().unwrap_or(0),
            Err(ToolError::Failed(reason)) if reason == NOTHING_MATCHED => 0,
            Err(e) => return Err(e),
        };
        if marked == 0 {
            return Ok((bytes.clone(), json!({"step":"redact","marked":0})));
        }
        let applied = scratch.redact_apply(&Args(&json!({"doc": id.0})))?;
        let redacted = scratch.session.save_bytes(id)?;
        let log = json!({"step":"redact","marked":marked,"applied":applied["applied"],"bytes_before":bytes.len(),"bytes_after":redacted.len()});
        Ok((redacted, log))
    }

    fn process(&self, path: &Path) -> Result<(Arc<Vec<u8>>, Vec<Value>)> {
        // A fresh session per file bounds retained document state and never touches caller tabs.
        let mut session = Session::new();
        let input = read_input(path)?;
        let name = path.file_name().and_then(std::ffi::OsStr::to_str).ok_or_else(|| failed("input name is not UTF-8"))?;
        let mut bytes = Arc::new(input);
        let mut log = Vec::new();
        for step in &self.steps {
            let before = bytes.len();
            match *step {
                "convert" => bytes = session.convert_to_pdf(name, &bytes)?.1,
                "ocr" => {
                    let engine = ocr::engine().map_err(failed)?;
                    let result = ocr::recognize_file(name, bytes, None, self.ocr.clone(), &engine, |_, _| true).map_err(failed)?;
                    log.push(
                        json!({"step":"ocr","words":result.words(),"skipped_pages":result.pages.iter().filter(|p| p.skipped.is_some()).count()}),
                    );
                    bytes = result.bytes;
                    continue;
                }
                "redact" => {
                    let (redacted, entry) = self.redact(name, &bytes)?;
                    bytes = redacted;
                    log.push(entry);
                    continue;
                }
                "optimize" => {
                    let id = session.open(name, None, bytes.clone(), None).map_err(failed)?;
                    let settings = optimize::Settings { color: self.images, gray: self.images, mono: self.mono, ..Default::default() };
                    let (candidate, _) = session.optimized_bytes(id, &settings, &[])?;
                    session.close(id);
                    if candidate.len() < bytes.len() {
                        bytes = candidate;
                    }
                }
                _ => return Err(failed("unknown batch step")),
            }
            log.push(json!({"step":step,"bytes_before":before,"bytes_after":bytes.len()}));
        }
        Ok((bytes, log))
    }
}

fn read_input(path: &Path) -> Result<Vec<u8>> {
    let mut input = Vec::new();
    std::fs::File::open(path).map_err(failed)?.take(MAX_INPUT + 1).read_to_end(&mut input).map_err(failed)?;
    if input.len() as u64 > MAX_INPUT {
        return Err(failed("input exceeds 512 MiB"));
    }
    Ok(input)
}

// Windows junctions are reparse points too; do not descend into them as ordinary folders.
fn linked(metadata: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

/// Canonicalize the existing ancestor, including when the requested output does not exist yet.
fn absolute(path: &Path) -> Result<PathBuf> {
    let mut ancestor = path;
    let mut tail = Vec::new();
    while !ancestor.exists() {
        if ancestor.symlink_metadata().is_ok() {
            return Err(failed("broken link in batch path"));
        }
        tail.push(ancestor.file_name().ok_or_else(|| failed("invalid batch path"))?);
        ancestor = ancestor.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    }
    let mut path = ancestor.canonicalize().map_err(failed)?;
    path.extend(tail.iter().rev());
    crate::lexical(&path).ok_or_else(|| failed("invalid batch path"))
}

struct Discovery {
    files: BTreeMap<PathBuf, PathBuf>,
    /// Folders below each selected folder, relative to it, so a mirror keeps empty ones too.
    dirs: BTreeSet<PathBuf>,
    skipped: Vec<Value>,
    seen: HashSet<PathBuf>,
    visited: usize,
}

impl Discovery {
    fn walk(&mut self, path: &Path, relative: &Path, out: &Path, recursive: bool, depth: usize) -> Result<()> {
        self.visited += 1;
        if self.visited > MAX_ENTRIES || depth > MAX_DEPTH {
            return Err(failed("batch discovery exceeds 10000 entries or 64 folder levels"));
        }
        if depth > 0 && path.starts_with(out) {
            return Ok(());
        }
        let metadata = path.symlink_metadata().map_err(|e| failed(format!("{}: {e}", path.display())))?;
        if linked(&metadata) || (!metadata.is_file() && !metadata.is_dir()) {
            self.skipped.push(json!({"path":path.to_string_lossy(),"status":"skipped","reason":"link or special file"}));
        } else if (metadata.is_file() || depth == 0 || recursive) && self.seen.insert(path.to_path_buf()) {
            if metadata.is_file() {
                self.files.insert(path.to_path_buf(), relative.to_path_buf());
            } else if depth == 0 || recursive {
                if depth > 0 {
                    self.dirs.insert(relative.to_path_buf());
                }
                // Bound the list before sorting it; never collect an unbounded folder listing.
                let mut entries = Vec::new();
                for entry in std::fs::read_dir(path).map_err(failed)? {
                    if entries.len() >= MAX_ENTRIES.saturating_sub(self.visited) {
                        return Err(failed("batch discovery exceeds 10000 entries"));
                    }
                    entries.push(entry.map_err(failed)?.path());
                }
                entries.sort();
                for child in entries {
                    let name = child.file_name().ok_or_else(|| failed("entry has no name"))?;
                    self.walk(&child, &relative.join(name), out, recursive, depth + 1)?;
                }
            }
        }
        Ok(())
    }
}

/// The first of `base`, `base (2)`, … under `parent` that does not exist yet.
fn fresh_folder(parent: &Path, base: &str) -> PathBuf {
    let mut candidate = parent.join(base);
    for n in 2..=10_000 {
        if candidate.symlink_metadata().is_err() {
            break;
        }
        candidate = parent.join(format!("{base} ({n})"));
    }
    candidate
}

impl Automation {
    /// Where a redaction with no `out_dir` writes: a new folder beside the one source folder, never inside it.
    /// A source with no usable parent (a drive root, or a folder whose parent is outside `--root`) is the
    /// exception, and gets the new folder inside itself.
    fn default_out_dir(&self, recipe: &Recipe, paths: &[&str]) -> Result<PathBuf> {
        let [path] = paths else {
            return Err(Args::wrong("out_dir", "given when more than one path is selected"));
        };
        if !recipe.steps.contains(&"redact") {
            return Err(Args::missing("out_dir"));
        }
        let source = absolute(&self.resolve(path, false)?)?;
        if !source.is_dir() {
            return Err(Args::wrong("out_dir", "given when the input is a single file"));
        }
        let name = source.file_name().map_or_else(|| "output".to_owned(), |n| n.to_string_lossy().into_owned());
        let beside = source
            .parent()
            .map(|parent| fresh_folder(parent, &format!("{name}-redacted")))
            .and_then(|sibling| self.resolve(sibling.to_str()?, true).ok());
        match beside {
            Some(sibling) => absolute(&sibling),
            None => absolute(&self.resolve(fresh_folder(&source, "redacted").to_str().ok_or_else(|| failed("output path is not UTF-8"))?, true)?),
        }
    }

    pub(crate) fn doc_batch(&self, args: &Args) -> Result<Value> {
        let recipe = Recipe::parse(self, args)?;
        let recursive = args.opt_bool("recursive")?.unwrap_or(false);
        let stop = args.opt_bool("stop_on_error")?.unwrap_or(false);
        let paths = args.strs("paths")?;
        if paths.is_empty() || paths.len() > 1000 {
            return Err(Args::wrong("paths", "1 to 1000 files or folders"));
        }
        let out = match args.opt_str("out_dir")? {
            Some(dir) => absolute(&self.resolve(dir, true)?)?,
            None => self.default_out_dir(&recipe, &paths)?,
        };
        let mut roots = Vec::new();
        for path in paths {
            let resolved = self.resolve(path, false)?;
            let original = self.root.as_ref().map_or_else(|| PathBuf::from(path), |root| root.join(path));
            if linked(&original.symlink_metadata().map_err(failed)?) {
                return Err(failed("input roots must be regular files or folders, not links"));
            }
            let real = absolute(&resolved)?;
            if real.is_dir() && real.starts_with(&out) {
                return Err(failed("out_dir must not contain an input folder or equal it"));
            }
            roots.push(real);
        }
        let mut discovery = Discovery { files: BTreeMap::new(), dirs: BTreeSet::new(), skipped: Vec::new(), seen: HashSet::new(), visited: 0 };
        for root in roots {
            let relative = if root.is_dir() { PathBuf::new() } else { PathBuf::from(root.file_name().ok_or_else(|| failed("input has no name"))?) };
            discovery.walk(&root, &relative, &out, recursive, 0)?;
        }
        let mut files = discovery.skipped;
        let (mut completed, mut failed_count, mut copied) = (0, 0, 0);
        let mut stopped = false;
        if recipe.mirror {
            // The folder tree comes first, empty folders included, so the output has the input's shape.
            for dir in &discovery.dirs {
                let target = self.resolve(out.join(dir).to_str().ok_or_else(|| failed("output path is not UTF-8"))?, true)?;
                if !target.starts_with(&out) {
                    return Err(failed("output path leaves out_dir"));
                }
                std::fs::create_dir_all(&target).map_err(failed)?;
            }
        }
        for (path, relative) in discovery.files {
            let handled = recipe.accepts(&path);
            if stopped || (!handled && !recipe.mirror) {
                files.push(json!({"path":path.to_string_lossy(),"status":"skipped","reason":if stopped {"stopped after error"} else {"unsupported input extension"}}));
                continue;
            }
            // Recheck confinement and links before reading a discovered file.
            let result: Result<_> = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let current = self.resolve(path.to_str().ok_or_else(|| failed("input path is not UTF-8"))?, false)?;
                if linked(&path.symlink_metadata().map_err(failed)?) || absolute(&current)? != path {
                    return Err(failed("input path changed after discovery"));
                }
                // A file the recipe cannot process is copied as it is, under its own name.
                let (bytes, log, target) = if handled {
                    let (bytes, log) = recipe.process(&current)?;
                    (bytes, log, out.join(&relative).with_extension("pdf"))
                } else {
                    (Arc::new(read_input(&current)?), Vec::new(), out.join(&relative))
                };
                let target = self.resolve(target.to_str().ok_or_else(|| failed("output path is not UTF-8"))?, true)?;
                if !target.starts_with(&out) {
                    return Err(failed("output path leaves out_dir"));
                }
                let output = publish(&target, &bytes)?;
                Ok((output, bytes.len(), log))
            }))
            .unwrap_or_else(|_| Err(failed("batch conversion panicked; no output was published")));
            match result {
                Ok((output, bytes, _)) if !handled => {
                    copied += 1;
                    files.push(json!({"path":path.to_string_lossy(),"status":"copied","output":output.to_string_lossy(),"bytes":bytes}));
                }
                Ok((output, bytes, steps)) => {
                    completed += 1;
                    files.push(json!({"path":path.to_string_lossy(),"status":"ok","output":output.to_string_lossy(),"bytes":bytes,"steps":steps}));
                }
                Err(e) => {
                    failed_count += 1;
                    files.push(json!({"path":path.to_string_lossy(),"status":"error","error":e.to_string()}));
                    stopped = stop;
                }
            }
        }
        let skipped = files.len().saturating_sub(completed + failed_count + copied);
        Ok(
            json!({"out_dir":out.to_string_lossy(),"completed":completed,"copied":copied,"failed":failed_count,"skipped":skipped,"stopped":stopped,"files":files}),
        )
    }
}

/// Publish atomically without replacing any existing name, even if another writer wins a race.
fn publish(target: &Path, bytes: &[u8]) -> Result<PathBuf> {
    let dir = target.parent().ok_or_else(|| failed("output has no parent"))?;
    std::fs::create_dir_all(dir).map_err(failed)?;
    let mut temp = tempfile::NamedTempFile::new_in(dir).map_err(failed)?;
    temp.write_all(bytes).map_err(failed)?;
    temp.as_file().sync_all().map_err(failed)?;
    let stem = target.file_stem().ok_or_else(|| failed("output has no stem"))?.to_string_lossy();
    let extension = target.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    for n in 1..=10_000 {
        let candidate = if n == 1 { target.to_path_buf() } else { dir.join(format!("{stem} ({n}){extension}")) };
        match temp.persist_noclobber(&candidate) {
            Ok(_) => return Ok(candidate),
            Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists || candidate.symlink_metadata().is_ok() => temp = e.file,
            Err(e) => return Err(failed(e.error)),
        }
    }
    Err(failed("all 10000 output names are occupied"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery_limits_fail_before_reading_another_entry() {
        let mut discovery =
            Discovery { files: BTreeMap::new(), dirs: BTreeSet::new(), skipped: Vec::new(), seen: HashSet::new(), visited: MAX_ENTRIES };
        assert!(discovery.walk(Path::new("absent"), Path::new(""), Path::new("output"), true, 0).unwrap_err().to_string().contains("10000"));
        discovery.visited = 0;
        assert!(discovery.walk(Path::new("absent"), Path::new(""), Path::new("output"), true, MAX_DEPTH + 1).unwrap_err().to_string().contains("64"));
    }
}

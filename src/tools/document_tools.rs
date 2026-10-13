//! `read_document`: bounded text extraction from documents anywhere on the
//! filesystem (full access; the workspace root is only the default for
//! relative paths).
//!
//! Backed by the [`crate::extract`] registry, so the tool understands every
//! format the index understands (pdf, docx, xlsx, ods, odt, rtf, csv and the
//! text family) without carrying any parsing of its own. Confinement is
//! identical to [`crate::tools::file_tools`]: a workspace-relative path is
//! resolved against the workspace root; absolute paths are taken as given.

use crate::extract::{ExtractionLimits, ExtractorRegistry};
use crate::tools::file_tools::resolve_within;
use serde::{Deserialize, Serialize};
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};

/// Extracted-text ceiling for one tool call (~16 KiB), well below the index's
/// on-demand cap: the payload goes straight into the model context.
pub const MAX_TOOL_TEXT_CHARS: usize = 16 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReadDocumentArgs {
    /// Workspace-relative document path.
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpenFileArgs {
    /// File or folder to open (workspace-relative or absolute).
    pub path: String,
    /// Optional app name (macOS `open -a`), e.g. "Preview" or "Microsoft Word".
    #[serde(default)]
    pub app: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpenFileResult {
    pub path: String,
    pub opened_with: String,
}

/// Extensions that *run* something when opened (apps, Terminal scripts,
/// installers, launch items). Opening is for viewing documents, never for
/// executing: these are refused, as is any file with an execute bit.
const RUNS_WHEN_OPENED: &[&str] = &[
    "app",
    "command",
    "tool",
    "terminal",
    "sh",
    "bash",
    "zsh",
    "fish",
    "csh",
    "ksh",
    "workflow",
    "action",
    "scpt",
    "scptd",
    "applescript",
    "pkg",
    "mpkg",
    "dmg",
    "jar",
    "exe",
    "msi",
    "bat",
    "cmd",
    "ps1",
    "vbs",
    "inetloc",
    "fileloc",
    "prefpane",
    "kext",
    "plugin",
    "service",
    "saver",
    "webloc",
    "url",
    "desktop",
    "appimage",
    "run",
];

/// Opens a file with the user's default (or named) installed app: Preview or
/// Acrobat for a PDF, Word for a .docx, Finder for a folder. Returns at once;
/// the app keeps running on its own.
pub fn open_with_installed_app(
    path: &Path,
    app: Option<&str>,
) -> Result<String, Box<dyn Error + Send + Sync>> {
    let meta = fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if meta.is_file() {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if RUNS_WHEN_OPENED.contains(&ext.as_str()) {
            return Err(format!("refused: .{ext} files run code when opened").into());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if meta.permissions().mode() & 0o111 != 0 {
                return Err("refused: the file is executable (opening would run it)".into());
            }
        }
    } else if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("app"))
    {
        // A `.app` bundle is a directory: opening it launches the program.
        return Err("refused: .app bundles run code when opened".into());
    }
    let app = app.map(str::trim).filter(|a| !a.is_empty());
    let mut cmd = if cfg!(target_os = "macos") {
        let mut c = std::process::Command::new("open");
        if let Some(app) = app {
            c.arg("-a").arg(app);
        }
        c
    } else if cfg!(windows) {
        std::process::Command::new("explorer")
    } else {
        std::process::Command::new("xdg-open")
    };
    let status = cmd
        .arg(path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map_err(|e| format!("could not start the opener: {e}"))?;
    if !status.success() {
        return Err(match app {
            Some(app) => format!("could not open with {app:?} (is it installed?)").into(),
            None => "no installed app can open this file".into(),
        });
    }
    Ok(app.unwrap_or("default app").to_string())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReadDocumentResult {
    /// Detected format (`pdf`, `docx`, `csv`, …) as reported by the registry.
    pub format: String,
    /// Number of structural sections kept after extraction.
    pub sections: usize,
    /// True when a cap (file size, text size, section count) cut extraction
    /// short; the source file itself was never modified.
    pub truncated: bool,
    /// Extracted text, bounded by [`MAX_TOOL_TEXT_CHARS`].
    pub text: String,
}

#[derive(Clone)]
pub struct DocumentTools {
    /// Workspace root, canonicalised once at construction (same as FileTools).
    root: PathBuf,
    max_file_bytes: usize,
    registry: ExtractorRegistry,
}

impl DocumentTools {
    pub fn new(workspace: impl Into<PathBuf>, max_file_bytes: usize) -> Self {
        let workspace = workspace.into();
        let root = fs::canonicalize(&workspace).unwrap_or(workspace);
        Self {
            root,
            max_file_bytes,
            registry: ExtractorRegistry::builtin(),
        }
    }

    /// Resolves a user-supplied path with full filesystem access: absolute
    /// paths are taken as given, relative paths join the root.
    fn resolve(&self, path: &str) -> Result<PathBuf, Box<dyn Error + Send + Sync>> {
        let joined = if Path::new(path).is_absolute() {
            PathBuf::from(path)
        } else {
            self.root.join(path)
        };
        Ok(resolve_within(&joined))
    }

    /// `open_file`: shows a file in the app installed for it.
    pub fn open_file(
        &self,
        args: OpenFileArgs,
    ) -> Result<OpenFileResult, Box<dyn Error + Send + Sync>> {
        let full_path = self.resolve(&args.path)?;
        let opened_with = open_with_installed_app(&full_path, args.app.as_deref())?;
        Ok(OpenFileResult {
            path: full_path.display().to_string(),
            opened_with,
        })
    }

    /// Detects the format and extracts bounded text from one document.
    pub fn read_document(
        &self,
        args: ReadDocumentArgs,
    ) -> Result<ReadDocumentResult, Box<dyn Error + Send + Sync>> {
        let full_path = self.resolve(&args.path)?;

        // On-demand tool limits (bounded latency), with the payload-sized text
        // cap on top.
        let mut limits = ExtractionLimits::for_tool(self.max_file_bytes);
        limits.max_text_chars = MAX_TOOL_TEXT_CHARS;

        let doc = self
            .registry
            .extract_path(&full_path, &limits)
            .map_err(|e| e.to_string())?;

        Ok(ReadDocumentResult {
            format: doc.format.as_str().to_string(),
            sections: doc.sections.len(),
            truncated: doc.truncated,
            text: doc.text,
        })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn open_refuses_files_that_would_run_code() {
        let dir = std::env::temp_dir().join(format!("nova-open-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let script = dir.join("go.command");
        fs::write(&script, "echo hi").unwrap();
        let err = super::open_with_installed_app(&script, None)
            .unwrap_err()
            .to_string();
        assert!(err.contains("run code"), "{err}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let bin = dir.join("tool");
            fs::write(&bin, "#!/bin/sh").unwrap();
            fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
            let err = super::open_with_installed_app(&bin, None)
                .unwrap_err()
                .to_string();
            assert!(err.contains("executable"), "{err}");
        }
        let app = dir.join("Thing.app");
        fs::create_dir_all(&app).unwrap();
        assert!(super::open_with_installed_app(&app, None).is_err());
        assert!(super::open_with_installed_app(&dir.join("missing.pdf"), None).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    use super::*;

    /// Unique temp workspace per call so parallel tests never collide.
    fn temp_workspace(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "nova-doc-tools-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.subsec_nanos())
                .unwrap_or(0)
        ));
        fs::create_dir_all(&dir).expect("create temp workspace");
        dir
    }

    #[test]
    fn reads_plain_text_markdown_json_and_csv() {
        let ws = temp_workspace("text-family");
        fs::write(ws.join("notes.txt"), "first line\nsecond line\n").expect("write txt");
        fs::write(
            ws.join("guide.md"),
            "# Guide\n\nIntro paragraph.\n\n## Details\n\nBody text.\n",
        )
        .expect("write md");
        fs::write(ws.join("data.json"), r#"{"name": "nova", "tools": 16}"#).expect("write json");
        fs::write(ws.join("table.csv"), "id,label\n1,alpha\n2,beta\n").expect("write csv");

        let tools = DocumentTools::new(ws.clone(), 200_000);

        let txt = tools
            .read_document(ReadDocumentArgs {
                path: "notes.txt".into(),
            })
            .expect("txt");
        assert_eq!(txt.format, "text");
        assert!(txt.text.contains("second line"));
        assert!(!txt.truncated);

        let md = tools
            .read_document(ReadDocumentArgs {
                path: "guide.md".into(),
            })
            .expect("md");
        assert_eq!(md.format, "markdown");
        assert!(md.text.contains("Intro paragraph."));
        assert!(md.sections >= 1, "headings should become sections");

        let json = tools
            .read_document(ReadDocumentArgs {
                path: "data.json".into(),
            })
            .expect("json");
        assert_eq!(json.format, "json");
        assert!(json.text.contains("nova"));

        let csv = tools
            .read_document(ReadDocumentArgs {
                path: "table.csv".into(),
            })
            .expect("csv");
        assert_eq!(csv.format, "csv");
        assert!(csv.text.contains("alpha"), "csv text: {}", csv.text);

        let _ = fs::remove_dir_all(&ws);
    }

    #[test]
    fn reads_paths_outside_the_workspace() {
        let ws = temp_workspace("escape");
        let outside =
            std::env::temp_dir().join(format!("nova-doc-outside-{}.txt", std::process::id()));
        fs::write(&outside, "secret").expect("write outside file");

        let tools = DocumentTools::new(ws.clone(), 200_000);

        // Full access: an absolute path outside the workspace reads normally.
        let doc = tools
            .read_document(ReadDocumentArgs {
                path: outside.display().to_string(),
            })
            .expect("full access: outside document reads");
        assert!(doc.text.contains("secret"), "doc text: {}", doc.text);

        // A relative escape still resolves (to a missing file → clean
        // not-found error), never a workspace refusal.
        let err = tools
            .read_document(ReadDocumentArgs {
                path: "../elsewhere.txt".into(),
            })
            .expect_err("missing file still fails");
        assert!(!err.to_string().contains("escapes the workspace"), "{err}");

        let _ = fs::remove_dir_all(&ws);
        let _ = fs::remove_file(&outside);
    }

    #[test]
    fn reports_missing_files_as_errors() {
        let ws = temp_workspace("missing");
        let tools = DocumentTools::new(ws.clone(), 200_000);
        let err = tools
            .read_document(ReadDocumentArgs {
                path: "nope.txt".into(),
            })
            .expect_err("missing file");
        assert!(!err.to_string().is_empty());
        let _ = fs::remove_dir_all(&ws);
    }
}

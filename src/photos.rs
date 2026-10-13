//! Photos the owner attaches to a message, written `[photo: path]` by the
//! dashboard. Only that marker sends a picture to the model. Location and other
//! metadata are removed first; the pixels themselves cannot be masked.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const MARK: &str = "[photo: ";
/// Photos taken from one message.
const MAX_PHOTOS: usize = 4;
const MAX_SOURCE_BYTES: u64 = 40 * 1024 * 1024;
/// Larger ones are shrunk first (macOS), so providers accept them.
const SHRINK_OVER: usize = 1_500_000;
const MAX_SENT_BYTES: usize = 3_500_000;

/// One photo ready to send.
pub struct Photo {
    pub name: String,
    pub path: PathBuf,
    pub mime: &'static str,
    pub bytes: Vec<u8>,
}

/// The photos a message asks for, and why any could not be sent.
pub fn in_message(text: &str, root: &Path) -> (Vec<Photo>, Vec<String>) {
    let (mut photos, mut problems) = (Vec::new(), Vec::new());
    let Ok(root) = root.canonicalize() else {
        return (photos, problems);
    };
    for part in text.split(MARK).skip(1) {
        let Some((name, _)) = part.split_once(']') else {
            continue;
        };
        if photos.len() == MAX_PHOTOS {
            problems.push(format!("only {MAX_PHOTOS} photos per message"));
            break;
        }
        match load(name.trim(), &root) {
            Ok(photo) => photos.push(photo),
            Err(e) => problems.push(format!("{name}: {e}")),
        }
    }
    (photos, problems)
}

fn load(name: &str, root: &Path) -> Result<Photo, String> {
    let path = root
        .join(name)
        .canonicalize()
        .map_err(|_| "not found".to_string())?;
    if !path.starts_with(root) {
        return Err("outside the workspace".into());
    }
    let meta = std::fs::metadata(&path).map_err(|_| "unreadable".to_string())?;
    if !meta.is_file() || meta.len() > MAX_SOURCE_BYTES {
        return Err("not a file under 40 MB".into());
    }
    let mut bytes = std::fs::read(&path).map_err(|_| "unreadable".to_string())?;
    let heic = bytes
        .get(4..12)
        .is_some_and(|b| b.starts_with(b"ftyphei") || b.starts_with(b"ftypmif1"));
    if heic || (kind(&bytes).is_some() && bytes.len() > SHRINK_OVER) {
        bytes = shrink(&path)?;
    }
    let mime = kind(&bytes).ok_or("not a JPEG, PNG, WebP or HEIC picture")?;
    let bytes = without_metadata(mime, &bytes).ok_or("the picture is damaged")?;
    if bytes.len() > MAX_SENT_BYTES {
        return Err("still too large after shrinking".into());
    }
    Ok(Photo {
        name: name.to_string(),
        path,
        mime,
        bytes,
    })
}

/// The real type, from the first bytes, never from the file name.
fn kind(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Some("image/webp")
    } else {
        None
    }
}

/// A JPEG no wider or taller than 2000 pixels, made by macOS `sips`.
fn shrink(path: &Path) -> Result<Vec<u8>, String> {
    // A private folder: nobody else can swap the file under `sips`.
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "nova-photo-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(&dir).map_err(|e| e.to_string())?;
    let out = dir.join("small.jpg");
    let result = sips(path, &out);
    let _ = std::fs::remove_dir_all(dir);
    result
}

fn sips(path: &Path, out: &Path) -> Result<Vec<u8>, String> {
    let done = std::process::Command::new("sips")
        .args(["-s", "format", "jpeg", "-Z", "2000"])
        .arg(path)
        .arg("--out")
        .arg(out)
        .output()
        .map_err(|_| "too large or HEIC, and `sips` is not available".to_string())?;
    if !done.status.success() {
        return Err("could not be converted".into());
    }
    std::fs::read(out).map_err(|e| e.to_string())
}

/// Drops EXIF (with the location), XMP, comments and text chunks.
fn without_metadata(mime: &str, b: &[u8]) -> Option<Vec<u8>> {
    match mime {
        "image/jpeg" => {
            let mut out = b.get(..2)?.to_vec();
            let mut at = 2;
            loop {
                let marker = *b.get(at + 1)?;
                // Start of scan: the rest is picture data.
                if *b.get(at)? != 0xFF || marker == 0xDA {
                    out.extend_from_slice(b.get(at..)?);
                    return Some(out);
                }
                let length = usize::from(u16::from_be_bytes([*b.get(at + 2)?, *b.get(at + 3)?]));
                let segment = b.get(at..at + 2 + length)?;
                if !matches!(marker, 0xE1 | 0xED | 0xFE) {
                    out.extend_from_slice(segment);
                }
                at += 2 + length;
            }
        }
        "image/png" => {
            let mut out = b.get(..8)?.to_vec();
            let mut at = 8;
            while at < b.len() {
                let length = u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?) as usize;
                let chunk = b.get(at..at.checked_add(length)?.checked_add(12)?)?;
                if !matches!(&chunk[4..8], b"eXIf" | b"tEXt" | b"iTXt" | b"zTXt") {
                    out.extend_from_slice(chunk);
                }
                at += chunk.len();
            }
            Some(out)
        }
        _ => {
            let mut out = b.get(..12)?.to_vec();
            let mut at = 12;
            while at < b.len() {
                let length = u32::from_le_bytes(b.get(at + 4..at + 8)?.try_into().ok()?) as usize;
                let size = 8 + length.checked_add(length & 1)?;
                let chunk = b.get(at..(at + size).min(b.len()))?;
                if !matches!(&chunk[..4], b"EXIF" | b"XMP ") {
                    out.extend_from_slice(chunk);
                }
                at += size;
            }
            let riff = u32::try_from(out.len() - 8).ok()?;
            out[4..8].copy_from_slice(&riff.to_le_bytes());
            Some(out)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_marked_real_pictures_inside_the_workspace_are_sent_without_metadata() {
        let ws = tempfile::tempdir().unwrap();
        // SOI, an EXIF segment naming a place, start of scan.
        let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xE1, 0x00, 0x08];
        jpeg.extend_from_slice(b"Manila");
        jpeg.extend_from_slice(&[0xFF, 0xDA, 0x00, 0x02, 0x01, 0xFF, 0xD9]);
        std::fs::write(ws.path().join("a.jpg"), &jpeg).unwrap();
        std::fs::write(ws.path().join("fake.png"), "just text").unwrap();

        let text = "look [photo: a.jpg] [photo: fake.png] [photo: ../x.jpg] `a.jpg`";
        let (photos, problems) = in_message(text, ws.path());
        assert_eq!(photos.len(), 1);
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert!(!photos[0].bytes.windows(6).any(|w| w == b"Manila"));
        assert!(photos[0].bytes.starts_with(&[0xFF, 0xD8, 0xFF, 0xDA]));
        assert!(in_message("`a.jpg` and a.jpg", ws.path()).0.is_empty());
    }
}

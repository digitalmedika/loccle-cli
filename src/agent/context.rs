use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

const MAX_ATTACHED_FILE_BYTES: usize = 32 * 1024;
const MAX_ATTACHED_FILES: usize = 8;

/// Multimodal image pasted from clipboard or attached via `/attach`.
#[derive(Debug, Clone)]
pub struct ImageAttachment {
    pub id: usize,
    pub mime_type: String,
    pub saved_path: PathBuf,
    pub display_path: String,
    pub bytes_len: usize,
    pub base64_data: String,
}

impl ImageAttachment {
    /// Persist raw image bytes under `<cwd>/.loccle/attachments/` so both `read_files`
    /// (with `modelSupportsImages`) and `ask_question` can reference it reliably.
    pub fn from_bytes(
        cwd: &Path,
        id: usize,
        mime_type: &str,
        bytes: &[u8],
    ) -> std::io::Result<Self> {
        let ext = match mime_type {
            "image/png" => "png",
            "image/jpeg" | "image/jpg" => "jpg",
            "image/gif" => "gif",
            "image/webp" => "webp",
            _ => "png",
        };
        let attach_dir = cwd.join(".loccle").join("attachments");
        fs::create_dir_all(&attach_dir)?;
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let filename = format!("clip-{ts:x}-{id}.{ext}");
        let saved_path = attach_dir.join(&filename);
        fs::write(&saved_path, bytes)?;

        let display_path = format!(".loccle/attachments/{filename}");
        Ok(Self {
            id,
            mime_type: mime_type.to_string(),
            saved_path,
            display_path,
            bytes_len: bytes.len(),
            base64_data: STANDARD.encode(bytes),
        })
    }

    pub fn from_file(cwd: &Path, id: usize, path: &Path) -> std::io::Result<Self> {
        let resolved = if path.is_absolute() {
            path.to_path_buf()
        } else {
            cwd.join(path)
        };
        let bytes = fs::read(&resolved)?;
        let mime_type = detect_image_mime(&resolved, &bytes).ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "unsupported image format (expected PNG, JPEG, GIF, or WebP)",
            )
        })?;
        let display_path = resolved
            .strip_prefix(cwd)
            .unwrap_or(&resolved)
            .to_string_lossy()
            .replace('\\', "/");
        Ok(Self {
            id,
            mime_type: mime_type.to_string(),
            saved_path: resolved,
            display_path,
            bytes_len: bytes.len(),
            base64_data: STANDARD.encode(&bytes),
        })
    }

    pub fn short_chip(&self) -> String {
        let kb = (self.bytes_len as f64 / 1024.0).max(0.1);
        let name = self
            .saved_path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| self.display_path.clone());
        format!("[img #{}: {name} ({kb:.1}KB)]", self.id)
    }
}

pub fn detect_image_mime(path: &Path, bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return Some("image/png");
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some("image/jpeg");
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some("image/gif");
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("image/webp");
    }
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("png") => Some("image/png"),
        Some("jpg" | "jpeg") => Some("image/jpeg"),
        Some("gif") => Some("image/gif"),
        Some("webp") => Some("image/webp"),
        _ => None,
    }
}

/// Extract `@path/to/file` references from prompt text and expand them into `<attached_file>`
/// and `<attached_image>` blocks for the model while preserving the clean user prompt for display.
pub fn expand_prompt_context(
    user_prompt: &str,
    cwd: &Path,
    images: &[ImageAttachment],
) -> (String, Vec<String>) {
    let mut blocks = Vec::new();
    let mut attached_paths = Vec::new();
    let mut seen = HashSet::new();

    for token in user_prompt.split_whitespace() {
        let cleaned = token
            .trim_matches(|c: char| matches!(c, ',' | ';' | ')' | ']' | '"' | '\'' | '`'));
        let Some(rel) = cleaned.strip_prefix('@') else {
            continue;
        };
        if rel.is_empty() || rel.contains("..") || !seen.insert(rel.to_string()) {
            continue;
        }
        if attached_paths.len() >= MAX_ATTACHED_FILES {
            break;
        }

        let full = cwd.join(rel);
        let Ok(meta) = fs::metadata(&full) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let Ok(bytes) = fs::read(&full) else {
            continue;
        };
        if let Some(mime) = detect_image_mime(&full, &bytes) {
            blocks.push(format!(
                "<attached_image path=\"{rel}\" mime=\"{mime}\" bytes=\"{}\">Use `read_files` on `{rel}` to inspect this image directly.</attached_image>",
                bytes.len()
            ));
            attached_paths.push(rel.to_string());
            continue;
        }
        if bytes.iter().take(512).any(|&b| b == 0) {
            continue;
        }
        let mut text = String::from_utf8_lossy(&bytes[..bytes.len().min(MAX_ATTACHED_FILE_BYTES)])
            .to_string();
        if bytes.len() > MAX_ATTACHED_FILE_BYTES {
            text.push_str("\n... (truncated; use read_files for remaining lines)");
        }
        blocks.push(format!("<attached_file path=\"{rel}\">\n{text}\n</attached_file>"));
        attached_paths.push(rel.to_string());
    }

    for img in images {
        blocks.push(format!(
            "<attached_image id=\"{}\" path=\"{}\" mime=\"{}\" bytes=\"{}\">The user attached a clipboard image saved at `{}`. Call `read_files` with `{{\"files\":[{{\"path\":\"{}\"}}]}}` to view it.</attached_image>",
            img.id, img.display_path, img.mime_type, img.bytes_len, img.display_path, img.display_path
        ));
    }

    if blocks.is_empty() {
        (user_prompt.to_string(), attached_paths)
    } else {
        (
            format!("{user_prompt}\n\n{}", blocks.join("\n\n")),
            attached_paths,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_at_file_mentions_and_clipboard_images() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("src")).unwrap();
        fs::write(dir.path().join("src/app.rs"), "pub fn run() {}\n").unwrap();

        let png_bytes = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x01];
        let img = ImageAttachment::from_bytes(dir.path(), 1, "image/png", &png_bytes).unwrap();
        assert!(img.saved_path.is_file());

        let (expanded, files) =
            expand_prompt_context("Explain @src/app.rs and check the screenshot", dir.path(), &[img]);
        assert_eq!(files, vec!["src/app.rs"]);
        assert!(expanded.contains("<attached_file path=\"src/app.rs\">"));
        assert!(expanded.contains("pub fn run() {}"));
        assert!(expanded.contains("<attached_image id=\"1\""));
    }
}

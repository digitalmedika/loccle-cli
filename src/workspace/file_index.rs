use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use ignore::WalkBuilder;

const MAX_INDEXED_FILES: usize = 5_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileMatch {
    pub path: String,
    pub score: i32,
}

/// Workspace file index respecting `.gitignore` via `ignore::WalkBuilder`,
/// with fast subsequence/boundary fuzzy matching for `@file` mentions.
#[derive(Clone)]
pub struct FileIndex {
    root: PathBuf,
    files: Arc<RwLock<Vec<String>>>,
}

impl FileIndex {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            files: Arc::new(RwLock::new(Vec::new())),
        }
    }

    /// Build index synchronously (fast for tests and small/medium repos).
    pub fn scan_sync(&self) -> usize {
        let collected = scan_workspace_files(&self.root);
        let count = collected.len();
        *self.files.write().unwrap() = collected;
        count
    }

    /// Spawn a background scan thread so TUI startup never blocks.
    pub fn scan_async(&self) {
        let index = self.clone();
        let _ = std::thread::Builder::new()
            .name("loccle-file-index".into())
            .spawn(move || {
                index.scan_sync();
            });
    }

    pub fn len(&self) -> usize {
        self.files.read().unwrap().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Fuzzy-search indexed workspace paths for `@<query>` autocomplete.
    pub fn search(&self, query: &str, limit: usize) -> Vec<FileMatch> {
        let guard = self.files.read().unwrap();
        let q = query.trim().to_ascii_lowercase();
        if q.is_empty() {
            return guard
                .iter()
                .take(limit)
                .map(|p| FileMatch {
                    path: p.clone(),
                    score: 0,
                })
                .collect();
        }

        let mut scored: Vec<FileMatch> = guard
            .iter()
            .filter_map(|path| fuzzy_score(&q, path).map(|score| FileMatch { path: path.clone(), score }))
            .collect();

        scored.sort_by(|a, b| {
            b.score
                .cmp(&a.score)
                .then_with(|| a.path.len().cmp(&b.path.len()))
                .then_with(|| a.path.cmp(&b.path))
        });
        scored.truncate(limit);
        scored
    }
}

fn scan_workspace_files(root: &Path) -> Vec<String> {
    let mut files = Vec::new();
    let walker = WalkBuilder::new(root)
        .hidden(true)
        .git_ignore(true)
        .git_global(true)
        .git_exclude(true)
        .max_depth(Some(8))
        .filter_entry(|entry| {
            let name = entry.file_name().to_string_lossy();
            !matches!(
                name.as_ref(),
                ".git" | "target" | "node_modules" | "vendor" | ".loccle-data"
            )
        })
        .build();

    for entry in walker.flatten() {
        if !entry.file_type().is_some_and(|ft| ft.is_file()) {
            continue;
        }
        if let Ok(rel) = entry.path().strip_prefix(root) {
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            if !rel_str.is_empty() {
                files.push(rel_str);
                if files.len() >= MAX_INDEXED_FILES {
                    break;
                }
            }
        }
    }
    files.sort();
    files
}

/// Fast subsequence + boundary/filename fuzzy scorer (higher is better).
pub fn fuzzy_score(query_lower: &str, candidate: &str) -> Option<i32> {
    let cand_lower = candidate.to_ascii_lowercase();
    let cand_bytes = cand_lower.as_bytes();
    let query_bytes = query_lower.as_bytes();
    if query_bytes.is_empty() {
        return Some(0);
    }

    let file_name_start = cand_lower.rfind('/').map(|i| i + 1).unwrap_or(0);
    let mut score: i32 = 0;

    // Exact or substring match bonus.
    if cand_lower == query_lower {
        score += 500;
    } else if cand_lower[file_name_start..] == *query_lower {
        score += 400;
    } else if cand_lower[file_name_start..].starts_with(query_lower) {
        score += 250;
    } else if cand_lower.contains(query_lower) {
        score += 120;
    }

    let mut qi = 0usize;
    let mut prev_match: Option<usize> = None;

    for (ci, &cb) in cand_bytes.iter().enumerate() {
        if cb == query_bytes[qi] {
            score += 10;
            if ci >= file_name_start {
                score += 12;
            }
            if ci == 0 || matches!(cand_bytes[ci - 1], b'/' | b'_' | b'-' | b'.') {
                score += 15;
            }
            if let Some(prev) = prev_match {
                if ci == prev + 1 {
                    score += 18;
                } else {
                    score -= ((ci - prev - 1) as i32).min(8);
                }
            }
            prev_match = Some(ci);
            qi += 1;
            if qi == query_bytes.len() {
                // Prefer shorter paths for equal matches.
                score -= (candidate.len() as i32) / 4;
                return Some(score);
            }
        }
    }

    None
}

/// Extract an active `@query` mention ending at `cursor_offset` (UTF-8 / char offset in `text`).
/// Returns `(start_char_offset, end_char_offset, query_str)`.
pub fn extract_active_at_mention(text: &str, cursor_offset: usize) -> Option<(usize, usize, String)> {
    let chars: Vec<char> = text.chars().collect();
    let end = cursor_offset.min(chars.len());
    if end == 0 {
        return None;
    }

    let mut pos = end;
    while pos > 0 {
        let ch = chars[pos - 1];
        if ch == '@' {
            // Require start-of-text or whitespace/punctuation before `@` (avoid emails like a@b).
            if pos == 1 || chars[pos - 2].is_whitespace() || matches!(chars[pos - 2], '(' | '[' | '"' | '\'') {
                let query: String = chars[pos..end].iter().collect();
                return Some((pos - 1, end, query));
            }
            return None;
        }
        if ch.is_whitespace() {
            return None;
        }
        pos -= 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn scans_workspace_and_ranks_fuzzy_matches() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("src/api")).unwrap();
        fs::create_dir_all(dir.path().join("target/debug")).unwrap();
        fs::write(dir.path().join("src/main.rs"), "fn main() {}").unwrap();
        fs::write(dir.path().join("src/api/router.rs"), "").unwrap();
        fs::write(dir.path().join("target/debug/ignored.rs"), "").unwrap();

        let index = FileIndex::new(dir.path().to_path_buf());
        let count = index.scan_sync();
        assert_eq!(count, 2);

        let hits = index.search("rtr", 5);
        assert_eq!(hits[0].path, "src/api/router.rs");

        let hits_main = index.search("main", 5);
        assert_eq!(hits_main[0].path, "src/main.rs");
    }

    #[test]
    fn extracts_active_at_mention_at_cursor() {
        assert_eq!(
            extract_active_at_mention("fix @src/ma", 11),
            Some((4, 11, "src/ma".to_string()))
        );
        assert_eq!(
            extract_active_at_mention("hello @", 7),
            Some((6, 7, "".to_string()))
        );
        assert_eq!(extract_active_at_mention("email@example.com", 17), None);
        assert_eq!(extract_active_at_mention("done @src/main.rs ", 18), None);
    }
}

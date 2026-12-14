use std::fs;
use std::path::{Component, Path, PathBuf};

use serde_json::Value;
use similar::TextDiff;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileDiffAction {
    Add,
    Update,
    Delete,
    Move { from: String, to: String },
}

impl FileDiffAction {
    pub fn tag(&self) -> &'static str {
        match self {
            Self::Add => "A",
            Self::Update => "M",
            Self::Delete => "D",
            Self::Move { .. } => "R",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileDiffPreview {
    pub path: String,
    pub action: FileDiffAction,
    pub unified_diff: String,
    pub added: usize,
    pub removed: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModifiedFileStat {
    pub path: String,
    pub action_tag: String,
    pub added: usize,
    pub removed: usize,
}

/// Extract target file paths referenced by `apply_patch` or `editor` tool inputs.
pub fn extract_edit_paths(tool_name: &str, input: &Value) -> Vec<String> {
    match tool_name {
        "apply_patch" => {
            let Some(patch) = extract_patch_text(input) else {
                return Vec::new();
            };
            let mut paths = Vec::new();
            for raw_line in patch.lines() {
                let line = raw_line.trim_end_matches('\r');
                for prefix in [
                    "*** Add File: ",
                    "*** Delete File: ",
                    "*** Update File: ",
                    "*** Move to: ",
                ] {
                    if let Some(p) = line.strip_prefix(prefix) {
                        let trimmed = p.trim();
                        if !trimmed.is_empty() {
                            paths.push(trimmed.to_string());
                        }
                    }
                }
            }
            paths
        }
        "editor" => input
            .get("path")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(|p| vec![p.to_string()])
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// Returns `true` when `path` resolves outside `cwd` (either an absolute path outside `cwd`
/// or a relative path escaping `cwd` via `..`).
pub fn is_path_outside_cwd(path: &str, cwd: &Path) -> bool {
    let raw = Path::new(path);
    let canon_cwd = fs::canonicalize(cwd)
        .or_else(|_| std::path::absolute(cwd))
        .unwrap_or_else(|_| cwd.to_path_buf());
    let orig_cwd = std::path::absolute(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    let norm_canon_cwd = normalize_lexical(&canon_cwd);
    let norm_orig_cwd = normalize_lexical(&orig_cwd);

    let candidate = if raw.is_absolute() {
        normalize_lexical(raw)
    } else {
        normalize_lexical(&norm_canon_cwd.join(raw))
    };

    !(candidate.starts_with(&norm_canon_cwd) || candidate.starts_with(&norm_orig_cwd))
}

/// Returns `true` when any path targeted by an `apply_patch` or `editor` call resolves outside `cwd`.
pub fn edit_targets_outside_cwd(tool_name: &str, input: &Value, cwd: &Path) -> bool {
    extract_edit_paths(tool_name, input)
        .iter()
        .any(|p| is_path_outside_cwd(p, cwd))
}

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Prefix(p) => out.push(p.as_os_str()),
            Component::RootDir => out.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                }
            }
            Component::Normal(name) => out.push(name),
        }
    }
    out
}

fn diff_header_path(prefix: &str, path: &str) -> String {
    format!("{prefix}/{}", path.trim_start_matches('/'))
}

/// Extract unified diffs with line stats from `apply_patch` or `editor` tool inputs.
pub fn preview_tool_diffs(tool_name: &str, input: &Value, cwd: &Path) -> Vec<FileDiffPreview> {
    match tool_name {
        "apply_patch" => extract_patch_text(input)
            .map(|patch| parse_apply_patch_preview(&patch, cwd))
            .unwrap_or_default(),
        "editor" => parse_editor_preview(input, cwd).into_iter().collect(),
        _ => Vec::new(),
    }
}

/// Extract displayable shell commands from `run_commands` tool inputs.
pub fn extract_run_commands(input: &Value) -> Vec<String> {
    if let Some(s) = input.as_str() {
        return vec![s.to_string()];
    }
    if let Some(arr) = input.as_array() {
        return arr.iter().filter_map(format_command_entry).collect();
    }
    let Some(obj) = input.as_object() else {
        return Vec::new();
    };
    if let Some(cmds) = obj.get("commands") {
        if let Some(s) = cmds.as_str() {
            return vec![s.to_string()];
        }
        if let Some(arr) = cmds.as_array() {
            return arr.iter().filter_map(format_command_entry).collect();
        }
        if let Some(single) = format_command_entry(cmds) {
            return vec![single];
        }
    }
    if let Some(cmd) = obj
        .get("command")
        .or_else(|| obj.get("cmd"))
        .and_then(Value::as_str)
    {
        if let Some(args) = obj.get("args").and_then(Value::as_array) {
            let arg_str: Vec<&str> = args.iter().filter_map(Value::as_str).collect();
            if !arg_str.is_empty() {
                return vec![format!("{cmd} {}", arg_str.join(" "))];
            }
        }
        return vec![cmd.to_string()];
    }
    Vec::new()
}

fn format_command_entry(val: &Value) -> Option<String> {
    if let Some(s) = val.as_str() {
        return Some(s.to_string());
    }
    let obj = val.as_object()?;
    let cmd = obj.get("command")?.as_str()?;
    if let Some(args) = obj.get("args").and_then(Value::as_array) {
        let joined: Vec<&str> = args.iter().filter_map(Value::as_str).collect();
        if !joined.is_empty() {
            return Some(format!("{cmd} {}", joined.join(" ")));
        }
    }
    Some(cmd.to_string())
}

/// Build a concise single-line summary for any host tool call (OpenCode style).
pub fn summarize_tool_call(tool_name: &str, input: &Value, diffs: &[FileDiffPreview]) -> String {
    match tool_name {
        "apply_patch" => {
            if diffs.is_empty() {
                "Patch workspace".to_string()
            } else if diffs.len() == 1 {
                let d = &diffs[0];
                format!("Patch {} (+{} -{})", d.path, d.added, d.removed)
            } else {
                let added: usize = diffs.iter().map(|d| d.added).sum();
                let removed: usize = diffs.iter().map(|d| d.removed).sum();
                format!("Patch {} files (+{} -{})", diffs.len(), added, removed)
            }
        }
        "editor" => {
            let path = input
                .get("path")
                .and_then(Value::as_str)
                .unwrap_or("<file>");
            if let Some(d) = diffs.first() {
                format!("Edit {} (+{} -{})", path, d.added, d.removed)
            } else {
                format!("Edit {path}")
            }
        }
        "run_commands" => {
            let cmds = extract_run_commands(input);
            match cmds.len() {
                0 => "Run command".to_string(),
                1 => format!("$ {}", cmds[0].lines().next().unwrap_or("").trim()),
                n => format!(
                    "$ {} (+{} more)",
                    cmds[0].lines().next().unwrap_or("").trim(),
                    n - 1
                ),
            }
        }
        "read_files" => {
            if let Some(files) = input.get("files").and_then(Value::as_array) {
                let names: Vec<String> = files
                    .iter()
                    .filter_map(|f| {
                        let p = f.get("path")?.as_str()?;
                        match (
                            f.get("start_line").and_then(Value::as_u64),
                            f.get("end_line").and_then(Value::as_u64),
                        ) {
                            (Some(s), Some(e)) => Some(format!("{p}:{s}-{e}")),
                            (Some(s), None) => Some(format!("{p}:{s}+")),
                            _ => Some(p.to_string()),
                        }
                    })
                    .collect();
                if !names.is_empty() {
                    return format!("Read {}", truncate_line(&names.join(", "), 72));
                }
            }
            "Read files".to_string()
        }
        "search_codebase" => {
            if let Some(queries) = input.get("queries").and_then(Value::as_array) {
                let first = queries
                    .first()
                    .and_then(|q| q.get("pattern").or_else(|| q.get("query")))
                    .and_then(Value::as_str)
                    .unwrap_or("...");
                if queries.len() > 1 {
                    return format!(
                        "Search \"{}\" (+{} queries)",
                        truncate_line(first, 48),
                        queries.len() - 1
                    );
                }
                return format!("Search \"{}\"", truncate_line(first, 60));
            }
            if let Some(pat) = input
                .get("pattern")
                .or_else(|| input.get("query"))
                .and_then(Value::as_str)
            {
                return format!("Search \"{}\"", truncate_line(pat, 60));
            }
            "Search codebase".to_string()
        }
        "fetch_web_content" => {
            if let Some(urls) = input.get("urls").and_then(Value::as_array) {
                if let Some(first) = urls.first().and_then(Value::as_str) {
                    return format!("Fetch {}", truncate_line(first, 64));
                }
            }
            "Fetch web content".to_string()
        }
        "skills" => {
            let name = input
                .get("skill")
                .or_else(|| input.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("skill");
            format!("Skill {name}")
        }
        "ask_question" => {
            let q = input
                .get("question")
                .and_then(Value::as_str)
                .unwrap_or("Clarification");
            format!("Ask: {}", truncate_line(q, 64))
        }
        other => format!("Tool {other}"),
    }
}

fn truncate_line(s: &str, max_chars: usize) -> String {
    let first_line = s.lines().next().unwrap_or("");
    let count = first_line.chars().count();
    if count <= max_chars {
        first_line.to_string()
    } else {
        let mut out: String = first_line.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

fn extract_patch_text(input: &Value) -> Option<String> {
    if let Some(s) = input.as_str() {
        return Some(s.to_string());
    }
    input
        .get("input")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
}

/// Parse Cline/OpenAI `*** Begin Patch` freeform patch into per-file unified diffs.
pub fn parse_apply_patch_preview(patch: &str, cwd: &Path) -> Vec<FileDiffPreview> {
    let lines: Vec<&str> = patch.lines().collect();
    let mut previews = Vec::new();
    let mut i = 0;

    while i < lines.len() {
        let line = lines[i].trim_end_matches('\r');
        if let Some(path) = line.strip_prefix("*** Add File: ") {
            let path = path.trim().to_string();
            i += 1;
            let mut body_lines = Vec::new();
            while i < lines.len() && !is_patch_header(lines[i]) {
                let raw = lines[i].trim_end_matches('\r');
                if let Some(stripped) = raw.strip_prefix('+') {
                    body_lines.push(stripped.to_string());
                } else {
                    body_lines.push(raw.to_string());
                }
                i += 1;
            }
            let new_text = if body_lines.is_empty() {
                String::new()
            } else {
                format!("{}\n", body_lines.join("\n"))
            };
            let added = body_lines.len();
            let unified_diff =
                build_unified_diff("/dev/null", &diff_header_path("b", &path), "", &new_text);
            previews.push(FileDiffPreview {
                path,
                action: FileDiffAction::Add,
                unified_diff,
                added,
                removed: 0,
            });
            continue;
        }

        if let Some(path) = line.strip_prefix("*** Delete File: ") {
            let path = path.trim().to_string();
            i += 1;
            let old_text = fs::read_to_string(cwd.join(&path)).unwrap_or_default();
            let removed = old_text.lines().count();
            let unified_diff =
                build_unified_diff(&diff_header_path("a", &path), "/dev/null", &old_text, "");
            previews.push(FileDiffPreview {
                path,
                action: FileDiffAction::Delete,
                unified_diff,
                added: 0,
                removed,
            });
            continue;
        }

        if let Some(path) = line.strip_prefix("*** Update File: ") {
            let from_path = path.trim().to_string();
            i += 1;
            let mut move_to = None;
            if i < lines.len() {
                if let Some(dest) = lines[i].trim_end_matches('\r').strip_prefix("*** Move to: ") {
                    move_to = Some(dest.trim().to_string());
                    i += 1;
                }
            }
            let mut hunk_lines = Vec::new();
            while i < lines.len() && !is_patch_header(lines[i]) {
                hunk_lines.push(lines[i].trim_end_matches('\r'));
                i += 1;
            }

            let target_path = move_to.clone().unwrap_or_else(|| from_path.clone());
            let action = match move_to {
                Some(to) => FileDiffAction::Move {
                    from: from_path.clone(),
                    to,
                },
                None => FileDiffAction::Update,
            };

            let (unified_diff, added, removed) =
                synthesize_update_diff(&from_path, &target_path, &hunk_lines, cwd);

            previews.push(FileDiffPreview {
                path: target_path,
                action,
                unified_diff,
                added,
                removed,
            });
            continue;
        }

        i += 1;
    }

    previews
}

fn is_patch_header(line: &str) -> bool {
    let trimmed = line.trim_end_matches('\r');
    trimmed.starts_with("*** Add File: ")
        || trimmed.starts_with("*** Delete File: ")
        || trimmed.starts_with("*** Update File: ")
        || trimmed == "*** End Patch"
}

fn synthesize_update_diff(
    from_path: &str,
    to_path: &str,
    hunk_lines: &[&str],
    cwd: &Path,
) -> (String, usize, usize) {
    // First try applying hunks in-memory against the existing file for exact line numbers.
    if let Ok(existing) = fs::read_to_string(cwd.join(from_path)) {
        if let Some(updated) = apply_hunks_in_memory(&existing, hunk_lines) {
            let diff = TextDiff::from_lines(&existing, &updated);
            let mut added = 0;
            let mut removed = 0;
            for change in diff.iter_all_changes() {
                match change.tag() {
                    similar::ChangeTag::Insert => added += 1,
                    similar::ChangeTag::Delete => removed += 1,
                    similar::ChangeTag::Equal => {}
                }
            }
            let unified = diff
                .unified_diff()
                .context_radius(3)
                .header(
                    &diff_header_path("a", from_path),
                    &diff_header_path("b", to_path),
                )
                .to_string();
            if !unified.trim().is_empty() {
                return (unified, added, removed);
            }
        }
    }

    // Fallback: synthesize standard unified diff directly from the raw patch hunks.
    let mut added = 0usize;
    let mut removed = 0usize;
    let mut out = format!(
        "--- {}\n+++ {}\n",
        diff_header_path("a", from_path),
        diff_header_path("b", to_path)
    );
    let mut current_hunk: Vec<String> = Vec::new();
    let mut old_count = 0usize;
    let mut new_count = 0usize;
    let mut cursor = 1usize;

    let flush = |out: &mut String,
                 current_hunk: &mut Vec<String>,
                 old_count: &mut usize,
                 new_count: &mut usize,
                 cursor: &mut usize| {
        if current_hunk.is_empty() {
            return;
        }
        out.push_str(&format!(
            "@@ -{},{} +{},{} @@\n",
            *cursor, *old_count, *cursor, *new_count
        ));
        for l in current_hunk.drain(..) {
            out.push_str(&l);
            out.push('\n');
        }
        *cursor += (*old_count).max(1);
        *old_count = 0;
        *new_count = 0;
    };

    for &line in hunk_lines {
        if line.starts_with("@@") {
            flush(
                &mut out,
                &mut current_hunk,
                &mut old_count,
                &mut new_count,
                &mut cursor,
            );
            continue;
        }
        if line == "*** End of File" {
            continue;
        }
        if let Some(rest) = line.strip_prefix('+') {
            added += 1;
            new_count += 1;
            current_hunk.push(format!("+{rest}"));
        } else if let Some(rest) = line.strip_prefix('-') {
            removed += 1;
            old_count += 1;
            current_hunk.push(format!("-{rest}"));
        } else if let Some(rest) = line.strip_prefix(' ') {
            old_count += 1;
            new_count += 1;
            current_hunk.push(format!(" {rest}"));
        } else {
            old_count += 1;
            new_count += 1;
            current_hunk.push(format!(" {line}"));
        }
    }
    flush(
        &mut out,
        &mut current_hunk,
        &mut old_count,
        &mut new_count,
        &mut cursor,
    );

    (out, added, removed)
}

fn apply_hunks_in_memory(existing: &str, hunk_lines: &[&str]) -> Option<String> {
    let mut file_lines: Vec<String> = existing.lines().map(ToOwned::to_owned).collect();
    let had_trailing_nl = existing.ends_with('\n');

    // Split raw lines into hunks delimited by `@@`.
    let mut hunks: Vec<Vec<&str>> = Vec::new();
    let mut current = Vec::new();
    for &line in hunk_lines {
        if line.starts_with("@@") {
            if !current.is_empty() {
                hunks.push(std::mem::take(&mut current));
            }
        } else if line != "*** End of File" {
            current.push(line);
        }
    }
    if !current.is_empty() {
        hunks.push(current);
    }

    let mut search_from = 0usize;
    for hunk in hunks {
        let mut old_block = Vec::new();
        let mut new_block = Vec::new();
        for line in hunk {
            if let Some(rest) = line.strip_prefix('+') {
                new_block.push(rest.to_string());
            } else if let Some(rest) = line.strip_prefix('-') {
                old_block.push(rest.to_string());
            } else if let Some(rest) = line.strip_prefix(' ') {
                old_block.push(rest.to_string());
                new_block.push(rest.to_string());
            } else {
                old_block.push(line.to_string());
                new_block.push(line.to_string());
            }
        }

        if old_block.is_empty() {
            file_lines.extend(new_block);
            continue;
        }

        let pos = find_subslice(&file_lines, &old_block, search_from)
            .or_else(|| find_subslice(&file_lines, &old_block, 0))?;
        let end = pos + old_block.len();
        let new_len = new_block.len();
        file_lines.splice(pos..end, new_block);
        search_from = pos + new_len;
    }

    let mut out = file_lines.join("\n");
    if had_trailing_nl || !out.is_empty() {
        out.push('\n');
    }
    Some(out)
}

fn find_subslice(haystack: &[String], needle: &[String], start: usize) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() || start > haystack.len() - needle.len() {
        return None;
    }
    (start..=haystack.len() - needle.len()).find(|&idx| haystack[idx..idx + needle.len()] == *needle)
}

fn parse_editor_preview(input: &Value, cwd: &Path) -> Option<FileDiffPreview> {
    let path = input.get("path")?.as_str()?.to_string();
    let new_text = input.get("new_text")?.as_str()?;
    let old_text = input.get("old_text").and_then(Value::as_str);
    let insert_line = input.get("insert_line").and_then(Value::as_i64);

    let full_path = cwd.join(&path);
    if insert_line.is_none() && !full_path.exists() {
        let unified_diff =
            build_unified_diff("/dev/null", &diff_header_path("b", &path), "", new_text);
        let added = new_text.lines().count();
        return Some(FileDiffPreview {
            path,
            action: FileDiffAction::Add,
            unified_diff,
            added,
            removed: 0,
        });
    }

    let existing = fs::read_to_string(&full_path).unwrap_or_default();
    let updated = if let Some(line_no) = insert_line {
        let mut lines: Vec<&str> = existing.lines().collect();
        let idx = (line_no.max(1) as usize - 1).min(lines.len());
        lines.insert(idx, new_text);
        format!("{}\n", lines.join("\n"))
    } else if let Some(old) = old_text {
        existing.replacen(old, new_text, 1)
    } else {
        new_text.to_string()
    };

    let diff = TextDiff::from_lines(&existing, &updated);
    let mut added = 0;
    let mut removed = 0;
    for change in diff.iter_all_changes() {
        match change.tag() {
            similar::ChangeTag::Insert => added += 1,
            similar::ChangeTag::Delete => removed += 1,
            similar::ChangeTag::Equal => {}
        }
    }
    let unified_diff = diff
        .unified_diff()
        .context_radius(3)
        .header(
            &diff_header_path("a", &path),
            &diff_header_path("b", &path),
        )
        .to_string();

    Some(FileDiffPreview {
        path,
        action: FileDiffAction::Update,
        unified_diff,
        added,
        removed,
    })
}

fn build_unified_diff(old_header: &str, new_header: &str, old: &str, new: &str) -> String {
    TextDiff::from_lines(old, new)
        .unified_diff()
        .context_radius(3)
        .header(old_header, new_header)
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_apply_patch_add_update_and_delete() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("lib.rs"),
            "pub fn hello() -> &'static str {\n    \"hi\"\n}\n",
        )
        .unwrap();
        fs::write(dir.path().join("obsolete.txt"), "line1\nline2\n").unwrap();

        let patch = r#"*** Begin Patch
*** Update File: lib.rs
@@
 pub fn hello() -> &'static str {
-    "hi"
+    "hello world"
 }
*** Add File: new_mod.rs
+pub const VERSION: u32 = 1;
+pub fn ok() -> bool { true }
*** Delete File: obsolete.txt
*** End Patch"#;

        let diffs = preview_tool_diffs("apply_patch", &json!({ "input": patch }), dir.path());
        assert_eq!(diffs.len(), 3);

        assert_eq!(diffs[0].path, "lib.rs");
        assert_eq!(diffs[0].action, FileDiffAction::Update);
        assert_eq!(diffs[0].added, 1);
        assert_eq!(diffs[0].removed, 1);
        assert!(diffs[0].unified_diff.contains("+\"hello world\"") || diffs[0].unified_diff.contains("+    \"hello world\""));

        assert_eq!(diffs[1].path, "new_mod.rs");
        assert_eq!(diffs[1].action, FileDiffAction::Add);
        assert_eq!(diffs[1].added, 2);
        assert_eq!(diffs[1].removed, 0);

        assert_eq!(diffs[2].path, "obsolete.txt");
        assert_eq!(diffs[2].action, FileDiffAction::Delete);
        assert_eq!(diffs[2].removed, 2);
    }

    #[test]
    fn extracts_run_commands_shapes() {
        assert_eq!(
            extract_run_commands(&json!({"commands": ["cargo test", "cargo clippy"]})),
            vec!["cargo test", "cargo clippy"]
        );
        assert_eq!(
            extract_run_commands(&json!({"command": "git", "args": ["status", "-s"]})),
            vec!["git status -s"]
        );
    }

    #[test]
    fn detects_outside_cwd_edit_targets_and_normalizes_diff_headers() {
        let parent = tempfile::tempdir().unwrap();
        let workspace = parent.path().join("ws");
        let external = parent.path().join("ext");
        fs::create_dir_all(&workspace).unwrap();
        fs::create_dir_all(&external).unwrap();
        let ext_file = external.join("guide.md");
        fs::write(&ext_file, "old line\n").unwrap();

        assert!(!is_path_outside_cwd("src/main.rs", &workspace));
        assert!(is_path_outside_cwd("../ext/guide.md", &workspace));
        assert!(is_path_outside_cwd(ext_file.to_str().unwrap(), &workspace));

        let patch = format!(
            "*** Begin Patch\n*** Update File: {}\n@@\n-old line\n+new line\n*** End Patch",
            ext_file.display()
        );
        let input = json!({ "input": patch });
        assert!(edit_targets_outside_cwd("apply_patch", &input, &workspace));

        let diffs = preview_tool_diffs("apply_patch", &input, &workspace);
        assert_eq!(diffs.len(), 1);
        assert!(!diffs[0].unified_diff.contains("a//"));
        assert!(!diffs[0].unified_diff.contains("b//"));
    }
}

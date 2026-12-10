use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, Default)]
pub struct GitInfo {
    pub is_repo: bool,
    pub repo_root: Option<PathBuf>,
    pub branch: Option<String>,
    pub dirty_count: usize,
}

impl GitInfo {
    pub fn detect(cwd: &Path) -> Self {
        let root_out = Command::new("git")
            .args(["rev-parse", "--show-toplevel"])
            .current_dir(cwd)
            .output();

        let Ok(root_out) = root_out else {
            return Self::default();
        };
        if !root_out.status.success() {
            return Self::default();
        }
        let repo_root = PathBuf::from(String::from_utf8_lossy(&root_out.stdout).trim());

        let branch = Command::new("git")
            .args(["symbolic-ref", "--short", "HEAD"])
            .current_dir(cwd)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                Command::new("git")
                    .args(["rev-parse", "--short", "HEAD"])
                    .current_dir(cwd)
                    .output()
                    .ok()
                    .filter(|o| o.status.success())
                    .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                    .filter(|s| !s.is_empty())
            });

        let dirty_count = Command::new("git")
            .args(["status", "--porcelain"])
            .current_dir(cwd)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| {
                String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .filter(|line| !line.trim().is_empty())
                    .count()
            })
            .unwrap_or(0);

        Self {
            is_repo: true,
            repo_root: Some(repo_root),
            branch,
            dirty_count,
        }
    }

    pub fn short_badge(&self) -> Option<String> {
        if !self.is_repo {
            return None;
        }
        let branch = self.branch.as_deref().unwrap_or("HEAD");
        if self.dirty_count > 0 {
            Some(format!("git: {branch} *{}", self.dirty_count))
        } else {
            Some(format!("git: {branch}"))
        }
    }
}

/// Format a filesystem path with `~` replacing `$HOME` for compact TUI headers.
pub fn display_short_path(path: &Path) -> String {
    if let Ok(home) = env::var("HOME") {
        let home_path = Path::new(&home);
        if let Ok(rel) = path.strip_prefix(home_path) {
            if rel.as_os_str().is_empty() {
                return "~".to_string();
            }
            return format!("~/{}", rel.display());
        }
    }
    path.display().to_string()
}

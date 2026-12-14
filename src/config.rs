use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use loccle::core::FsToolOptions;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::cli::Cli;
use crate::modes::VibeMode;
use crate::workspace::git_info::GitInfo;

pub const DEFAULT_PROVIDER_ID: &str = "openai-compatible";
pub const DEFAULT_BASE_URL: &str = "https://api.openai.com/v1";
pub const DEFAULT_MODEL_ID: &str = "gpt-4.1";
pub const DEFAULT_CONTEXT_WINDOW: u64 = 128_000;
pub const DEFAULT_MAX_ITERATIONS: u32 = 200;

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("failed to read config file {path}: {source}")]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to parse TOML config {path}: {source}")]
    Parse {
        path: PathBuf,
        #[source]
        source: toml::de::Error,
    },
    #[error("failed to resolve working directory: {0}")]
    Cwd(#[from] std::io::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EditToolKind {
    #[default]
    ApplyPatch,
    Editor,
}

impl EditToolKind {
    pub fn tool_name(self) -> &'static str {
        match self {
            Self::ApplyPatch => "apply_patch",
            Self::Editor => "editor",
        }
    }

    pub fn parse(input: &str) -> Option<Self> {
        match input.trim().to_ascii_lowercase().as_str() {
            "apply_patch" | "apply-patch" | "patch" => Some(Self::ApplyPatch),
            "editor" => Some(Self::Editor),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelPreset {
    pub name: String,
    pub model_id: String,
    #[serde(default)]
    pub provider_id: Option<String>,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub context_window: Option<u64>,
    #[serde(default)]
    pub edit_tool: Option<EditToolKind>,
}

/// On-disk TOML schema (`~/.config/loccle/config.toml` or `<cwd>/.loccle/config.toml`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FileConfig {
    pub provider_id: Option<String>,
    pub model_id: Option<String>,
    pub base_url: Option<String>,
    pub api_key: Option<String>,
    pub mode: Option<VibeMode>,
    pub edit_tool: Option<EditToolKind>,
    pub context_window: Option<u64>,
    pub max_iterations: Option<u32>,
    pub data_dir: Option<PathBuf>,
    pub system_prompt: Option<String>,
    pub supports_images: Option<bool>,
    pub allow_outside_cwd: Option<bool>,
    #[serde(default)]
    pub models: Vec<ModelPreset>,
}

/// Fully resolved runtime configuration for `loccle`.
#[derive(Debug, Clone)]
pub struct AppConfig {
    pub provider_id: String,
    pub model_id: String,
    pub base_url: String,
    pub api_key: Option<String>,
    pub mode: VibeMode,
    pub edit_tool: EditToolKind,
    pub context_window: u64,
    pub max_iterations: u32,
    pub cwd: PathBuf,
    pub session_id: Option<String>,
    pub data_dir: PathBuf,
    pub custom_system_prompt: Option<String>,
    pub project_instructions: Option<String>,
    pub supports_images: bool,
    pub allow_outside_cwd: bool,
    pub model_presets: Vec<ModelPreset>,
}

impl AppConfig {
    pub fn load(cli: &Cli) -> Result<Self, ConfigError> {
        let _ = dotenvy::dotenv();

        let cwd = match &cli.cwd {
            Some(path) => path.canonicalize().unwrap_or_else(|_| path.clone()),
            None => env::current_dir()?,
        };

        let mut merged = FileConfig::default();

        // 1. Global user config: ~/.config/loccle/config.toml
        if let Some(global_path) = global_config_path() {
            if global_path.is_file() {
                merged.merge(load_toml_file(&global_path)?);
            }
        }

        // 2. Project configs: <cwd>/.loccle/config.toml and <cwd>/.loccle.toml
        for candidate in [
            cwd.join(".loccle").join("config.toml"),
            cwd.join(".loccle.toml"),
        ] {
            if candidate.is_file() {
                merged.merge(load_toml_file(&candidate)?);
            }
        }

        // 3. Environment variable fallbacks
        let env_provider_id = env_non_empty("PROVIDER_ID");
        let env_model_id =
            env_non_empty("PROVIDER_MODEL").or_else(|| env_non_empty("OPENAI_MODEL"));
        let env_base_url =
            env_non_empty("PROVIDER_BASE_URL").or_else(|| env_non_empty("OPENAI_BASE_URL"));
        let env_api_key =
            env_non_empty("PROVIDER_API_KEY").or_else(|| env_non_empty("OPENAI_API_KEY"));
        let env_mode = env_non_empty("LOCCLE_MODE").and_then(|v| VibeMode::parse(&v));
        let env_edit_tool = env_non_empty("LOCCLE_EDIT_TOOL").and_then(|v| EditToolKind::parse(&v));
        let env_data_dir = env_non_empty("LOCCLE_DATA_DIR").map(PathBuf::from);
        let env_allow_outside_cwd =
            env_non_empty("LOCCLE_ALLOW_OUTSIDE_CWD").and_then(|v| parse_env_bool(&v));

        // 4. Final resolution: CLI > Env > Project TOML > Global TOML > Defaults
        let provider_id = cli
            .provider
            .clone()
            .or(env_provider_id)
            .or(merged.provider_id)
            .unwrap_or_else(|| DEFAULT_PROVIDER_ID.to_string());

        let model_id = cli
            .model
            .clone()
            .or(env_model_id)
            .or(merged.model_id)
            .unwrap_or_else(|| DEFAULT_MODEL_ID.to_string());

        let base_url = cli
            .base_url
            .clone()
            .or(env_base_url)
            .or(merged.base_url)
            .unwrap_or_else(|| DEFAULT_BASE_URL.to_string());

        let api_key = cli.api_key.clone().or(env_api_key).or(merged.api_key);

        let mode = cli
            .mode
            .map(VibeMode::from)
            .or(env_mode)
            .or(merged.mode)
            .unwrap_or_default();

        let edit_tool = cli
            .edit_tool
            .map(EditToolKind::from)
            .or(env_edit_tool)
            .or(merged.edit_tool)
            .unwrap_or(EditToolKind::ApplyPatch);

        let context_window = cli
            .context_window
            .or(merged.context_window)
            .unwrap_or(DEFAULT_CONTEXT_WINDOW);

        let env_max_iterations =
            env_non_empty("LOCCLE_MAX_ITERATIONS").and_then(|v| v.parse::<u32>().ok());
        let max_iterations = cli
            .max_iterations
            .or(env_max_iterations)
            .or(merged.max_iterations)
            .unwrap_or(DEFAULT_MAX_ITERATIONS);

        let data_dir = env_data_dir
            .or(merged.data_dir)
            .unwrap_or_else(default_data_dir);

        let project_instructions = load_project_instructions(&cwd);

        let mut model_presets = default_model_presets();
        for custom in merged.models {
            if let Some(existing) = model_presets
                .iter_mut()
                .find(|p| p.model_id == custom.model_id)
            {
                *existing = custom;
            } else {
                model_presets.push(custom);
            }
        }
        if !model_presets.iter().any(|p| p.model_id == model_id) {
            model_presets.insert(
                0,
                ModelPreset {
                    name: format!("{model_id} (configured)"),
                    model_id: model_id.clone(),
                    provider_id: Some(provider_id.clone()),
                    base_url: Some(base_url.clone()),
                    context_window: Some(context_window),
                    edit_tool: Some(edit_tool),
                },
            );
        }

        let allow_outside_cwd = if cli.restrict_to_cwd {
            false
        } else {
            env_allow_outside_cwd
                .or(merged.allow_outside_cwd)
                .unwrap_or(true)
        };

        Ok(Self {
            provider_id,
            model_id,
            base_url,
            api_key,
            mode,
            edit_tool,
            context_window,
            max_iterations,
            cwd,
            session_id: cli.session.clone(),
            data_dir,
            custom_system_prompt: merged.system_prompt,
            project_instructions,
            supports_images: merged.supports_images.unwrap_or(false),
            allow_outside_cwd,
            model_presets,
        })
    }

    pub fn fs_tool_options(&self) -> FsToolOptions {
        if self.allow_outside_cwd {
            FsToolOptions::unrestricted()
        } else {
            FsToolOptions::workspace_only()
        }
    }

    pub fn sessions_dir(&self) -> PathBuf {
        self.data_dir.join("sessions")
    }

    pub fn build_system_prompt(&self, mode: VibeMode, git: &GitInfo) -> String {
        let mut sections = Vec::new();
        if let Some(custom) = &self.custom_system_prompt {
            sections.push(custom.trim().to_string());
        } else {
            sections.push(
                "You are Loccle, a fast, pragmatic Rust-powered AI coding agent operating inside the user's terminal workspace. Be concise, inspect files before editing, preserve existing conventions, and verify code changes when appropriate.".to_string(),
            );
        }

        sections.push(mode.system_prompt_addon(self.edit_tool));

        let mut env_lines = vec![
            format!("Workspace CWD: {}", self.cwd.display()),
            format!("Default edit tool: {}", self.edit_tool.tool_name()),
            if self.allow_outside_cwd {
                format!(
                    "File access: unrestricted (you may read and edit files outside Workspace CWD using absolute or relative paths with read_files and {})",
                    self.edit_tool.tool_name()
                )
            } else {
                "File access: restricted to Workspace CWD".to_string()
            },
        ];
        if git.is_repo {
            env_lines.push(format!(
                "Git branch: {} (dirty files: {})",
                git.branch.as_deref().unwrap_or("HEAD"),
                git.dirty_count
            ));
        }
        sections.push(format!("## Environment\n{}", env_lines.join("\n")));

        if let Some(instructions) = &self.project_instructions {
            sections.push(format!("## Project Instructions\n{instructions}"));
        }

        sections.join("\n\n")
    }
}

impl FileConfig {
    pub fn merge(&mut self, other: FileConfig) {
        if other.provider_id.is_some() {
            self.provider_id = other.provider_id;
        }
        if other.model_id.is_some() {
            self.model_id = other.model_id;
        }
        if other.base_url.is_some() {
            self.base_url = other.base_url;
        }
        if other.api_key.is_some() {
            self.api_key = other.api_key;
        }
        if other.mode.is_some() {
            self.mode = other.mode;
        }
        if other.edit_tool.is_some() {
            self.edit_tool = other.edit_tool;
        }
        if other.context_window.is_some() {
            self.context_window = other.context_window;
        }
        if other.max_iterations.is_some() {
            self.max_iterations = other.max_iterations;
        }
        if other.data_dir.is_some() {
            self.data_dir = other.data_dir;
        }
        if other.system_prompt.is_some() {
            self.system_prompt = other.system_prompt;
        }
        if other.supports_images.is_some() {
            self.supports_images = other.supports_images;
        }
        if other.allow_outside_cwd.is_some() {
            self.allow_outside_cwd = other.allow_outside_cwd;
        }
        if !other.models.is_empty() {
            self.models.extend(other.models);
        }
    }
}

fn load_toml_file(path: &Path) -> Result<FileConfig, ConfigError> {
    let raw = fs::read_to_string(path).map_err(|source| ConfigError::Read {
        path: path.to_path_buf(),
        source,
    })?;
    toml::from_str(&raw).map_err(|source| ConfigError::Parse {
        path: path.to_path_buf(),
        source,
    })
}

fn env_non_empty(key: &str) -> Option<String> {
    env::var(key)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn parse_env_bool(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

fn global_config_path() -> Option<PathBuf> {
    if let Some(xdg) = env_non_empty("XDG_CONFIG_HOME") {
        return Some(PathBuf::from(xdg).join("loccle").join("config.toml"));
    }
    env_non_empty("HOME").map(|home| {
        PathBuf::from(home)
            .join(".config")
            .join("loccle")
            .join("config.toml")
    })
}

pub fn default_data_dir() -> PathBuf {
    if let Some(xdg) = env_non_empty("XDG_DATA_HOME") {
        return PathBuf::from(xdg).join("loccle");
    }
    if let Some(home) = env_non_empty("HOME") {
        return PathBuf::from(home)
            .join(".local")
            .join("share")
            .join("loccle");
    }
    PathBuf::from(".loccle-data")
}

/// Discover and concatenate workspace instruction files (`AGENTS.md`, `CLAUDE.md`, `.loccle/instructions.md`).
pub fn load_project_instructions(cwd: &Path) -> Option<String> {
    let candidates = [
        cwd.join("AGENTS.md"),
        cwd.join("CLAUDE.md"),
        cwd.join(".loccle").join("instructions.md"),
    ];
    let mut parts = Vec::new();
    for path in candidates {
        if let Ok(content) = fs::read_to_string(&path) {
            let trimmed = content.trim();
            if !trimmed.is_empty() {
                let name = path
                    .strip_prefix(cwd)
                    .unwrap_or(&path)
                    .display()
                    .to_string();
                parts.push(format!("<!-- source: {name} -->\n{trimmed}"));
            }
        }
    }
    (!parts.is_empty()).then(|| parts.join("\n\n"))
}

fn default_model_presets() -> Vec<ModelPreset> {
    vec![
        ModelPreset {
            name: "GPT-4.1 (OpenAI)".into(),
            model_id: "gpt-4.1".into(),
            provider_id: Some(DEFAULT_PROVIDER_ID.into()),
            base_url: None,
            context_window: Some(128_000),
            edit_tool: Some(EditToolKind::ApplyPatch),
        },
        ModelPreset {
            name: "GPT-4o Mini (Fast)".into(),
            model_id: "gpt-4o-mini".into(),
            provider_id: Some(DEFAULT_PROVIDER_ID.into()),
            base_url: None,
            context_window: Some(128_000),
            edit_tool: Some(EditToolKind::ApplyPatch),
        },
        ModelPreset {
            name: "Claude Sonnet 4 (via Gateway)".into(),
            model_id: "anthropic/claude-sonnet-4".into(),
            provider_id: Some(DEFAULT_PROVIDER_ID.into()),
            base_url: None,
            context_window: Some(200_000),
            edit_tool: Some(EditToolKind::ApplyPatch),
        },
        ModelPreset {
            name: "DeepSeek Reasoner".into(),
            model_id: "deepseek-reasoner".into(),
            provider_id: Some(DEFAULT_PROVIDER_ID.into()),
            base_url: None,
            context_window: Some(128_000),
            edit_tool: Some(EditToolKind::ApplyPatch),
        },
        ModelPreset {
            name: "Qwen2.5 Coder 32B (Local Ollama)".into(),
            model_id: "qwen2.5-coder:32b".into(),
            provider_id: Some(DEFAULT_PROVIDER_ID.into()),
            base_url: Some("http://127.0.0.1:11434/v1".into()),
            context_window: Some(32_768),
            edit_tool: Some(EditToolKind::ApplyPatch),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[test]
    fn loads_project_toml_and_agents_md() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join(".loccle.toml"),
            r#"
model_id = "custom-coder"
mode = "safe"
edit_tool = "apply_patch"
context_window = 64000
"#,
        )
        .unwrap();
        fs::write(dir.path().join("AGENTS.md"), "Always write idiomatic Rust.").unwrap();

        let cli = Cli::parse_from(["loccle", "--cwd", &dir.path().display().to_string()]);
        let cfg = AppConfig::load(&cli).unwrap();
        assert_eq!(cfg.edit_tool, EditToolKind::ApplyPatch);
        assert_eq!(cfg.context_window, 64_000);
        assert!(
            cfg.project_instructions
                .as_deref()
                .unwrap_or("")
                .contains("Always write idiomatic Rust.")
        );
    }

    #[test]
    fn cli_flags_override_file_config() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join(".loccle.toml"),
            r#"
mode = "plan"
edit_tool = "editor"
model_id = "file-model"
base_url = "https://file.example/v1"
api_key = "file-test-key"
"#,
        )
        .unwrap();

        let cli = Cli::parse_from([
            "loccle",
            "--cwd",
            &dir.path().display().to_string(),
            "--mode",
            "vibe",
            "--edit-tool",
            "apply-patch",
            "--model",
            "gpt-4.1",
            "--provider-url",
            "https://cli.example/v1",
            "--api-key",
            "cli-test-key",
        ]);
        let cfg = AppConfig::load(&cli).unwrap();
        assert_eq!(cfg.mode, VibeMode::Vibe);
        assert_eq!(cfg.edit_tool, EditToolKind::ApplyPatch);
        assert_eq!(cfg.model_id, "gpt-4.1");
        assert_eq!(cfg.base_url, "https://cli.example/v1");
        assert_eq!(cfg.api_key.as_deref(), Some("cli-test-key"));
        assert!(cfg.allow_outside_cwd);
    }

    #[test]
    fn allow_outside_cwd_defaults_true_and_can_be_restricted() {
        let dir = tempfile::tempdir().unwrap();
        let cwd_str = dir.path().display().to_string();

        // Default: unrestricted
        let cli = Cli::parse_from(["loccle", "--cwd", &cwd_str]);
        let cfg = AppConfig::load(&cli).unwrap();
        assert!(cfg.allow_outside_cwd);
        assert_eq!(cfg.fs_tool_options(), FsToolOptions::unrestricted());

        // CLI flag `--restrict-to-cwd` overrides default
        let cli_restricted = Cli::parse_from(["loccle", "--cwd", &cwd_str, "--restrict-to-cwd"]);
        let cfg_restricted = AppConfig::load(&cli_restricted).unwrap();
        assert!(!cfg_restricted.allow_outside_cwd);
        assert_eq!(
            cfg_restricted.fs_tool_options(),
            FsToolOptions::workspace_only()
        );

        // Project TOML `allow_outside_cwd = false`
        fs::write(dir.path().join(".loccle.toml"), "allow_outside_cwd = false\n").unwrap();
        let cfg_toml = AppConfig::load(&cli).unwrap();
        assert!(!cfg_toml.allow_outside_cwd);
    }
}

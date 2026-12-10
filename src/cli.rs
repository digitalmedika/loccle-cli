use std::path::PathBuf;

use clap::{Parser, Subcommand, ValueEnum};

use crate::config::EditToolKind;
use crate::modes::VibeMode;

#[derive(Debug, Parser)]
#[command(
    name = "loccle",
    version,
    disable_version_flag = true,
    arg(clap::Arg::new("version")
        .short('v')
        .visible_short_alias('V')
        .long("version")
        .action(clap::ArgAction::Version)
        .help("Print version")),
    about = "OpenCode-style Rust Vibe Coding CLI powered by OpenTUI and Loccle SDK"
)]
pub struct Cli {
    /// Model ID (e.g. gpt-4.1, claude-sonnet-4, qwen2.5-coder)
    #[arg(short = 'm', long, global = true, env = "PROVIDER_MODEL")]
    pub model: Option<String>,

    /// Provider ID (default: openai-compatible)
    #[arg(long, global = true, env = "PROVIDER_ID")]
    pub provider: Option<String>,

    /// Provider OpenAI-compatible base URL
    #[arg(
        long = "provider-url",
        alias = "base-url",
        global = true,
        env = "PROVIDER_BASE_URL"
    )]
    pub base_url: Option<String>,

    /// Provider API key
    #[arg(long, global = true, env = "PROVIDER_API_KEY", hide_env_values = true)]
    pub api_key: Option<String>,

    /// Initial agent mode: vibe, plan, safe, or auto
    #[arg(long, global = true, value_enum)]
    pub mode: Option<CliMode>,

    /// File editing tool: apply-patch (default) or editor
    #[arg(long = "edit-tool", global = true, value_enum)]
    pub edit_tool: Option<CliEditTool>,

    /// Session ID to resume or create
    #[arg(short = 's', long, global = true)]
    pub session: Option<String>,

    /// Workspace directory (defaults to current working directory)
    #[arg(short = 'C', long, global = true)]
    pub cwd: Option<PathBuf>,

    /// Context window token budget for display/compaction
    #[arg(long, global = true)]
    pub context_window: Option<u64>,

    /// Maximum agent tool iterations per user turn
    #[arg(long, global = true, env = "LOCCLE_MAX_ITERATIONS")]
    pub max_iterations: Option<u32>,

    /// Run in compact inline split-footer mode (writes transcript to native terminal scrollback)
    #[arg(long, global = true)]
    pub inline: bool,

    #[command(subcommand)]
    pub command: Option<Command>,

    /// Optional initial prompt to submit immediately on TUI launch
    #[arg(value_name = "PROMPT")]
    pub prompt: Vec<String>,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Run a single autonomous task in headless mode (requires `submit_and_exit`)
    Run {
        /// Prompt describing the task to execute
        #[arg(required = true)]
        prompt: Vec<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliMode {
    Vibe,
    Plan,
    Safe,
    Auto,
}

impl From<CliMode> for VibeMode {
    fn from(value: CliMode) -> Self {
        match value {
            CliMode::Vibe => VibeMode::Vibe,
            CliMode::Plan => VibeMode::Plan,
            CliMode::Safe => VibeMode::Safe,
            CliMode::Auto => VibeMode::Auto,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliEditTool {
    ApplyPatch,
    Editor,
}

impl From<CliEditTool> for EditToolKind {
    fn from(value: CliEditTool) -> Self {
        match value {
            CliEditTool::ApplyPatch => EditToolKind::ApplyPatch,
            CliEditTool::Editor => EditToolKind::Editor,
        }
    }
}

impl Cli {
    pub fn initial_prompt(&self) -> Option<String> {
        if self.prompt.is_empty() {
            None
        } else {
            let joined = self.prompt.join(" ").trim().to_string();
            (!joined.is_empty()).then_some(joined)
        }
    }
}

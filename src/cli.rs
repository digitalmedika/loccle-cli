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

    /// Restrict read_files, apply_patch, and editor strictly to the workspace CWD
    #[arg(long = "restrict-to-cwd", global = true)]
    pub restrict_to_cwd: bool,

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
    /// Create, manage, and run scheduled automation tasks
    Schedule(ScheduleArgs),
}

#[derive(Debug, clap::Args)]
pub struct ScheduleArgs {
    /// Override directory storing cron specs, reports, and cron.db
    #[arg(long = "cron-dir", global = true, env = "LOCCLE_CRON_DIR")]
    pub cron_dir: Option<PathBuf>,

    /// Output results as JSON
    #[arg(long, global = true)]
    pub json: bool,

    #[command(subcommand)]
    pub action: ScheduleCommand,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliScheduleMode {
    Act,
    Plan,
    Yolo,
}

#[derive(Debug, Subcommand)]
pub enum ScheduleCommand {
    /// Create a new recurring or one-time schedule
    Create {
        /// Human-readable schedule name
        name: String,

        /// 5-field cron expression (e.g. "0 9 * * MON-FRI", "0 */6 * * *")
        #[arg(long, conflicts_with = "run_at")]
        cron: Option<String>,

        /// RFC3339 timestamp for a one-time schedule (e.g. "2026-12-25T09:00:00+07:00")
        #[arg(long = "run-at", conflicts_with = "cron")]
        run_at: Option<String>,

        /// Prompt describing the task to run
        #[arg(long)]
        prompt: String,

        /// Workspace root path (defaults to current working directory)
        #[arg(long)]
        workspace: Option<PathBuf>,

        /// Optional IANA timezone for recurring schedules (e.g. "Asia/Jakarta", "UTC")
        #[arg(long)]
        timezone: Option<String>,

        /// Execution mode: act, plan, or yolo (defaults to yolo, or plan if global --mode plan)
        #[arg(long = "schedule-mode", alias = "exec-mode", value_enum)]
        schedule_mode: Option<CliScheduleMode>,

        /// System prompt override
        #[arg(long = "system-prompt")]
        system_prompt: Option<String>,

        /// Timeout in seconds
        #[arg(long)]
        timeout: Option<u64>,

        /// Max parallel executions for this schedule (default: 1)
        #[arg(long = "max-parallel", default_value_t = 1)]
        max_parallel: u32,

        /// Comma-separated tags (e.g. "daily,pr")
        #[arg(long)]
        tags: Option<String>,

        /// Create the schedule in a paused/disabled state
        #[arg(long)]
        disabled: bool,

        /// Arbitrary JSON object metadata
        #[arg(long = "metadata-json")]
        metadata_json: Option<String>,
    },
    /// List configured schedules
    List {
        /// Show only enabled schedules
        #[arg(long, conflicts_with = "disabled")]
        enabled: bool,

        /// Show only disabled schedules
        #[arg(long, conflicts_with = "enabled")]
        disabled: bool,

        /// Filter by comma-separated tags
        #[arg(long)]
        tags: Option<String>,

        /// Filter by workspace root path
        #[arg(long)]
        workspace: Option<PathBuf>,

        /// Maximum number of schedules to return
        #[arg(long, default_value_t = 100)]
        limit: usize,
    },
    /// Inspect a schedule by ID
    Get {
        /// Schedule ID
        schedule_id: String,
    },
    /// Update an existing schedule
    Update {
        /// Schedule ID
        schedule_id: String,

        /// Updated schedule name
        #[arg(long)]
        name: Option<String>,

        /// Updated 5-field cron expression
        #[arg(long)]
        cron: Option<String>,

        /// Updated RFC3339 run-at timestamp for one-time schedules
        #[arg(long = "run-at")]
        run_at: Option<String>,

        /// Updated prompt text
        #[arg(long)]
        prompt: Option<String>,

        /// Updated IANA timezone
        #[arg(long, conflicts_with = "clear_timezone")]
        timezone: Option<String>,

        /// Clear timezone to fall back to local system time
        #[arg(long = "clear-timezone", conflicts_with = "timezone")]
        clear_timezone: bool,

        /// Updated execution mode
        #[arg(long = "schedule-mode", alias = "exec-mode", value_enum)]
        schedule_mode: Option<CliScheduleMode>,

        /// Updated system prompt
        #[arg(long = "system-prompt")]
        system_prompt: Option<String>,

        /// Updated timeout in seconds
        #[arg(long)]
        timeout: Option<u64>,

        /// Updated max parallel executions
        #[arg(long = "max-parallel")]
        max_parallel: Option<u32>,

        /// Updated comma-separated tags
        #[arg(long)]
        tags: Option<String>,

        /// Enable the schedule
        #[arg(long, conflicts_with = "disabled")]
        enabled: bool,

        /// Disable the schedule
        #[arg(long, conflicts_with = "enabled")]
        disabled: bool,
    },
    /// Pause a schedule
    Pause {
        /// Schedule ID
        schedule_id: String,
    },
    /// Resume a paused schedule
    Resume {
        /// Schedule ID
        schedule_id: String,
    },
    /// Delete a schedule and its run history
    Delete {
        /// Schedule ID
        schedule_id: String,
    },
    /// Trigger a schedule immediately (enqueue, or execute right away with --execute)
    #[command(visible_alias = "run-now")]
    Trigger {
        /// Schedule ID
        schedule_id: String,

        /// Execute the triggered run immediately in this process instead of only queueing it
        #[arg(long)]
        execute: bool,
    },
    /// Show execution history for a schedule
    History {
        /// Schedule ID
        schedule_id: String,

        /// Maximum number of runs to display
        #[arg(long, default_value_t = 20)]
        limit: usize,

        /// Filter by status: queued, running, done, failed, or cancelled
        #[arg(long)]
        status: Option<String>,
    },
    /// Show currently active (running) executions
    Active,
    /// Show upcoming queued runs
    Upcoming {
        /// Maximum number of runs to display
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Run the background scheduler loop to execute due schedules and spec files
    #[command(visible_aliases = ["start", "serve"])]
    Daemon {
        /// Polling interval in milliseconds (minimum 2000)
        #[arg(long = "poll-interval-ms", default_value_t = 15_000)]
        poll_interval_ms: u64,

        /// Claim lease duration in seconds (minimum 5)
        #[arg(long = "lease-seconds", default_value_t = 90)]
        lease_seconds: u64,

        /// Global maximum concurrent runs
        #[arg(long = "max-concurrency", default_value_t = 10)]
        max_concurrency: usize,

        /// Run one reconcile + dispatch pass, wait for claimed runs to finish, and exit
        #[arg(long)]
        once: bool,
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

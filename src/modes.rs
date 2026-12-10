use std::collections::{HashMap, HashSet};

use loccle::ToolPolicy;
use serde::{Deserialize, Serialize};

use crate::config::EditToolKind;

/// OpenCode-inspired working modes controlling tool availability and approval gates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VibeMode {
    /// Vibe-coding mode: auto-approves read tools and file patches, asks before shell commands.
    Vibe,
    /// Architect/planning mode: read-only tools + `ask_question`; file edits and shell commands disabled.
    Plan,
    /// Review-first mode: auto-approves read tools, asks approval before file edits and shell commands.
    Safe,
    /// Default autonomous mode: auto-approves all enabled tools (still protected by per-turn Git checkpoints).
    #[default]
    Auto,
}

impl VibeMode {
    pub const ALL: [VibeMode; 4] = [
        VibeMode::Vibe,
        VibeMode::Plan,
        VibeMode::Safe,
        VibeMode::Auto,
    ];

    pub fn next(self) -> Self {
        match self {
            Self::Vibe => Self::Plan,
            Self::Plan => Self::Safe,
            Self::Safe => Self::Auto,
            Self::Auto => Self::Vibe,
        }
    }

    pub fn prev(self) -> Self {
        match self {
            Self::Vibe => Self::Auto,
            Self::Plan => Self::Vibe,
            Self::Safe => Self::Plan,
            Self::Auto => Self::Safe,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Vibe => "vibe",
            Self::Plan => "plan",
            Self::Safe => "safe",
            Self::Auto => "auto",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Vibe => "VIBE",
            Self::Plan => "PLAN",
            Self::Safe => "SAFE",
            Self::Auto => "AUTO",
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            Self::Vibe => "auto-patch, ask shell",
            Self::Plan => "read-only planning",
            Self::Safe => "ask edits & shell",
            Self::Auto => "auto-approve all",
        }
    }

    pub fn parse(input: &str) -> Option<Self> {
        match input.trim().to_ascii_lowercase().as_str() {
            "vibe" | "build" | "act" => Some(Self::Vibe),
            "plan" | "architect" => Some(Self::Plan),
            "safe" | "review" => Some(Self::Safe),
            "auto" | "yolo" => Some(Self::Auto),
            _ => None,
        }
    }

    pub fn system_prompt_addon(self, edit_tool: EditToolKind) -> String {
        let edit_name = edit_tool.tool_name();
        match self {
            Self::Vibe => format!(
                "Active mode: VIBE (Build). You can read, search, edit files with `{edit_name}`, and run verification commands (shell commands require user confirmation). Keep changes focused, clean, and well-tested."
            ),
            Self::Plan => {
                "Active mode: PLAN (Read-Only). Do NOT attempt to modify files or execute shell commands. Inspect the codebase using read/search tools, ask clarifying questions with `ask_question` when requirements are ambiguous, and produce a concrete, actionable technical plan.".to_string()
            }
            Self::Safe => format!(
                "Active mode: SAFE (Review). Every file modification (`{edit_name}`) and shell command (`run_commands`) requires explicit user approval. Keep patches minimal and explain intent clearly before calling write tools."
            ),
            Self::Auto => format!(
                "Active mode: AUTO (Autonomous). All tools including `{edit_name}` and `run_commands` are auto-approved. Verify your edits by running tests/checks and report concise results."
            ),
        }
    }

    /// Build `loccle::ToolPolicy` map for the current mode, honoring tools the user marked
    /// as "Always allow in session".
    pub fn tool_policies(
        self,
        edit_tool: EditToolKind,
        always_allowed: &HashSet<String>,
    ) -> HashMap<String, ToolPolicy> {
        let mut policies = HashMap::new();
        let read_tools = [
            "read_files",
            "search_codebase",
            "fetch_web_content",
            "skills",
            "ask_question",
            "submit_and_exit",
        ];
        for tool in read_tools {
            policies.insert(tool.to_string(), ToolPolicy::auto_approved());
        }

        let edit_name = edit_tool.tool_name();
        match self {
            Self::Plan => {
                policies.insert(edit_name.to_string(), ToolPolicy::disabled());
                policies.insert("apply_patch".to_string(), ToolPolicy::disabled());
                policies.insert("editor".to_string(), ToolPolicy::disabled());
                policies.insert("run_commands".to_string(), ToolPolicy::disabled());
            }
            Self::Safe => {
                policies.insert(edit_name.to_string(), ToolPolicy::require_approval());
                policies.insert("run_commands".to_string(), ToolPolicy::require_approval());
            }
            Self::Vibe => {
                policies.insert(edit_name.to_string(), ToolPolicy::auto_approved());
                policies.insert("run_commands".to_string(), ToolPolicy::require_approval());
            }
            Self::Auto => {
                policies.insert("*".to_string(), ToolPolicy::auto_approved());
            }
        }

        // Session-level "Always allow" overrides approval requirements (never re-enables disabled Plan tools).
        if self != Self::Plan {
            for tool in always_allowed {
                policies.insert(tool.clone(), ToolPolicy::auto_approved());
            }
        }

        policies
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_mode_is_auto() {
        assert_eq!(VibeMode::default(), VibeMode::Auto);
    }

    #[test]
    fn mode_cycle_round_trip() {
        let mut m = VibeMode::Vibe;
        for _ in 0..4 {
            m = m.next();
        }
        assert_eq!(m, VibeMode::Vibe);
        assert_eq!(VibeMode::Vibe.next().prev(), VibeMode::Vibe);
    }

    #[test]
    fn policies_match_mode_contracts() {
        let empty = HashSet::new();

        let vibe = VibeMode::Vibe.tool_policies(EditToolKind::ApplyPatch, &empty);
        assert_eq!(vibe["apply_patch"].auto_approve, Some(true));
        assert_eq!(vibe["run_commands"].auto_approve, Some(false));

        let plan = VibeMode::Plan.tool_policies(EditToolKind::ApplyPatch, &empty);
        assert_eq!(plan["apply_patch"].enabled, Some(false));
        assert_eq!(plan["run_commands"].enabled, Some(false));
        assert_eq!(plan["read_files"].auto_approve, Some(true));

        let safe = VibeMode::Safe.tool_policies(EditToolKind::ApplyPatch, &empty);
        assert_eq!(safe["apply_patch"].auto_approve, Some(false));
        assert_eq!(safe["run_commands"].auto_approve, Some(false));

        let mut allowed = HashSet::new();
        allowed.insert("run_commands".to_string());
        let vibe_allowed = VibeMode::Vibe.tool_policies(EditToolKind::ApplyPatch, &allowed);
        assert_eq!(vibe_allowed["run_commands"].auto_approve, Some(true));
        // Plan mode still keeps run_commands disabled even if always_allowed contains it.
        let plan_allowed = VibeMode::Plan.tool_policies(EditToolKind::ApplyPatch, &allowed);
        assert_eq!(plan_allowed["run_commands"].enabled, Some(false));
    }
}

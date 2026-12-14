use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

use loccle::{
    AgentBeforeToolResult, AgentEvent, AgentMessagePart, AgentRuntimeHooks, AgentRuntimePlugin,
    AgentRuntimePluginSetup, ToolPolicy, create_plugin,
};

use crate::agent::bridge::{EventCoalescer, UiEvent};
use crate::agent::diff_preview::{
    FileDiffPreview, ModifiedFileStat, edit_targets_outside_cwd, extract_run_commands,
    preview_tool_diffs, summarize_tool_call,
};
use crate::config::EditToolKind;
use crate::modes::VibeMode;

/// Shared dynamic runtime state updated live when user switches modes (`Tab`)
/// or approves tools with `[a] Always allow in session`.
#[derive(Clone)]
pub struct SharedPolicyState {
    pub mode: Arc<RwLock<VibeMode>>,
    pub edit_tool: Arc<RwLock<EditToolKind>>,
    pub always_allowed_tools: Arc<Mutex<HashSet<String>>>,
    pub always_allowed_cmd_prefixes: Arc<Mutex<HashSet<String>>>,
    pub modified_files: Arc<Mutex<HashMap<String, ModifiedFileStat>>>,
}

impl SharedPolicyState {
    pub fn new(mode: VibeMode, edit_tool: EditToolKind) -> Self {
        Self {
            mode: Arc::new(RwLock::new(mode)),
            edit_tool: Arc::new(RwLock::new(edit_tool)),
            always_allowed_tools: Arc::new(Mutex::new(HashSet::new())),
            always_allowed_cmd_prefixes: Arc::new(Mutex::new(HashSet::new())),
            modified_files: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn current_mode(&self) -> VibeMode {
        *self.mode.read().unwrap()
    }

    pub fn set_mode(&self, mode: VibeMode) {
        *self.mode.write().unwrap() = mode;
    }

    pub fn current_edit_tool(&self) -> EditToolKind {
        *self.edit_tool.read().unwrap()
    }

    pub fn set_edit_tool(&self, tool: EditToolKind) {
        *self.edit_tool.write().unwrap() = tool;
    }

    pub fn allow_in_session(&self, allow_key: &str) {
        if let Some(prefix) = allow_key.strip_prefix("cmd:") {
            self.always_allowed_cmd_prefixes
                .lock()
                .unwrap()
                .insert(prefix.to_string());
        } else {
            self.always_allowed_tools
                .lock()
                .unwrap()
                .insert(allow_key.to_string());
        }
    }

    pub fn clear_modified_files(&self) {
        self.modified_files.lock().unwrap().clear();
    }

    pub fn record_diffs(&self, diffs: &[FileDiffPreview]) -> Vec<ModifiedFileStat> {
        let mut guard = self.modified_files.lock().unwrap();
        for diff in diffs {
            let entry = guard
                .entry(diff.path.clone())
                .or_insert_with(|| ModifiedFileStat {
                    path: diff.path.clone(),
                    action_tag: diff.action.tag().to_string(),
                    added: 0,
                    removed: 0,
                });
            entry.added += diff.added;
            entry.removed += diff.removed;
            entry.action_tag = diff.action.tag().to_string();
        }
        let mut list: Vec<ModifiedFileStat> = guard.values().cloned().collect();
        list.sort_by(|a, b| a.path.cmp(&b.path));
        list
    }

    pub fn resolve_live_policy(
        &self,
        tool_name: &str,
        input: &serde_json::Value,
        cwd: &Path,
    ) -> ToolPolicy {
        let mode = self.current_mode();
        let edit_tool = self.current_edit_tool();
        let allowed_tools = self.always_allowed_tools.lock().unwrap().clone();
        let policies = mode.tool_policies(edit_tool, &allowed_tools);

        // Outside-cwd edits in VIBE/SAFE require explicit approval unless the user chose
        // "Always allow" for outside-cwd edits in this session. AUTO mode remains auto-approved.
        if matches!(mode, VibeMode::Vibe | VibeMode::Safe)
            && matches!(tool_name, "apply_patch" | "editor")
            && edit_targets_outside_cwd(tool_name, input, cwd)
        {
            let outside_key = format!("{tool_name}:outside_cwd");
            return if allowed_tools.contains(&outside_key) {
                ToolPolicy::auto_approved()
            } else {
                ToolPolicy::require_approval()
            };
        }

        if mode != VibeMode::Plan && tool_name == "run_commands" {
            let prefixes = self.always_allowed_cmd_prefixes.lock().unwrap();
            let cmds = extract_run_commands(input);
            if !cmds.is_empty()
                && cmds.iter().all(|cmd| {
                    let prefix = command_prefix(cmd);
                    prefixes.contains(&prefix)
                })
            {
                return ToolPolicy::auto_approved();
            }
        }

        loccle::resolve_tool_policy(tool_name, Some(&policies), &[])
    }
}

pub fn command_prefix(cmd: &str) -> String {
    let parts: Vec<&str> = cmd.split_whitespace().take(2).collect();
    if parts.is_empty() {
        "sh".to_string()
    } else {
        parts.join(" ")
    }
}

/// Build the `loccle` runtime plugin that bridges events, durations, diffs, and live mode policies
/// into OpenTUI without modifying the `loccle` SDK.
pub fn build_tui_bridge_plugin(
    coalescer: EventCoalescer,
    cwd: PathBuf,
    policy_state: SharedPolicyState,
) -> Arc<dyn AgentRuntimePlugin> {
    let tool_durations: Arc<Mutex<HashMap<String, u64>>> = Arc::new(Mutex::new(HashMap::new()));
    let tool_diffs: Arc<Mutex<HashMap<String, Vec<FileDiffPreview>>>> =
        Arc::new(Mutex::new(HashMap::new()));

    create_plugin("loccle-tui-bridge", move |_plugin_ctx| {
        let coalescer_event = coalescer.clone();
        let cwd_event = cwd.clone();
        let policy_before_tool = policy_state.clone();
        let policy_event = policy_state.clone();
        let durations_after = tool_durations.clone();
        let durations_event = tool_durations.clone();
        let diffs_before = tool_diffs.clone();
        let diffs_event = tool_diffs.clone();
        let cwd_before = cwd.clone();

        async move {
            let hooks = AgentRuntimeHooks::new()
                .on_before_tool(move |ctx| {
                    let cwd = cwd_before.clone();
                    let policy =
                        policy_before_tool.resolve_live_policy(ctx.tool.name(), &ctx.input, &cwd);
                    let diffs_store = diffs_before.clone();
                    async move {
                        // Compute diff preview BEFORE the tool mutates the file on disk so line numbers are exact.
                        if matches!(ctx.tool.name(), "apply_patch" | "editor") {
                            let diffs = preview_tool_diffs(ctx.tool.name(), &ctx.input, &cwd);
                            diffs_store
                                .lock()
                                .unwrap()
                                .insert(ctx.tool_call.tool_call_id.clone(), diffs);
                        }
                        Some(AgentBeforeToolResult {
                            policy: Some(policy),
                            ..Default::default()
                        })
                    }
                })
                .on_after_tool(move |ctx| {
                    let durations = durations_after.clone();
                    async move {
                        durations
                            .lock()
                            .unwrap()
                            .insert(ctx.tool_call.tool_call_id.clone(), ctx.duration_ms);
                        None
                    }
                })
                .on_event(move |event| {
                    let coalescer = coalescer_event.clone();
                    let cwd = cwd_event.clone();
                    let durations = durations_event.clone();
                    let diffs_store = diffs_event.clone();
                    let policy_state = policy_event.clone();
                    async move {
                        match event {
                            AgentEvent::RunStarted { run_id, .. } => {
                                coalescer.push_event(UiEvent::RunStarted { run_id });
                            }
                            AgentEvent::AssistantTextDelta { text, .. } => {
                                coalescer.push_text_delta(&text);
                            }
                            AgentEvent::AssistantReasoningDelta { text, .. } => {
                                coalescer.push_reasoning_delta(&text);
                            }
                            AgentEvent::AssistantMessage { .. } => {
                                coalescer.push_event(UiEvent::AssistantTurnSealed);
                            }
                            AgentEvent::ToolStarted { tool_call, .. } => {
                                let diffs = diffs_store
                                    .lock()
                                    .unwrap()
                                    .get(&tool_call.tool_call_id)
                                    .cloned()
                                    .unwrap_or_else(|| {
                                        preview_tool_diffs(
                                            &tool_call.tool_name,
                                            &tool_call.input,
                                            &cwd,
                                        )
                                    });
                                let commands = if tool_call.tool_name == "run_commands" {
                                    extract_run_commands(&tool_call.input)
                                } else {
                                    Vec::new()
                                };
                                let summary = summarize_tool_call(
                                    &tool_call.tool_name,
                                    &tool_call.input,
                                    &diffs,
                                );
                                coalescer.push_event(UiEvent::ToolStarted {
                                    tool_call_id: tool_call.tool_call_id,
                                    tool_name: tool_call.tool_name,
                                    summary,
                                    diffs,
                                    commands,
                                });
                            }
                            AgentEvent::ToolFinished {
                                tool_call, message, ..
                            } => {
                                let duration_ms =
                                    durations.lock().unwrap().remove(&tool_call.tool_call_id);
                                let cached_diffs = diffs_store
                                    .lock()
                                    .unwrap()
                                    .remove(&tool_call.tool_call_id)
                                    .unwrap_or_else(|| {
                                        preview_tool_diffs(
                                            &tool_call.tool_name,
                                            &tool_call.input,
                                            &cwd,
                                        )
                                    });

                                let (output, is_error) = extract_tool_result_output(&message);
                                let modified_files = if !is_error && !cached_diffs.is_empty() {
                                    policy_state.record_diffs(&cached_diffs)
                                } else {
                                    let guard = policy_state.modified_files.lock().unwrap();
                                    let mut list: Vec<ModifiedFileStat> =
                                        guard.values().cloned().collect();
                                    list.sort_by(|a, b| a.path.cmp(&b.path));
                                    list
                                };

                                coalescer.push_event(UiEvent::ToolFinished {
                                    tool_call_id: tool_call.tool_call_id,
                                    tool_name: tool_call.tool_name,
                                    is_error,
                                    duration_ms,
                                    output,
                                    diffs: cached_diffs,
                                    modified_files,
                                });
                            }
                            AgentEvent::UsageUpdated { usage, .. } => {
                                let reasoning = usage.reasoning_token_count.unwrap_or(0);
                                let total = usage.input_tokens + usage.output_tokens + reasoning;
                                coalescer.push_event(UiEvent::UsageUpdated {
                                    input_tokens: usage.input_tokens,
                                    output_tokens: usage.output_tokens,
                                    reasoning_tokens: reasoning,
                                    total_tokens: total,
                                });
                            }
                            AgentEvent::StatusNotice { message, .. } => {
                                coalescer.push_event(UiEvent::StatusNotice(message));
                            }
                            AgentEvent::MessageAdded { message, snapshot } => {
                                // Surface injected mid-run steering messages in the timeline.
                                let is_steered = message
                                    .metadata
                                    .as_ref()
                                    .and_then(|m| m.get("userRunSpan"))
                                    .is_some()
                                    && message
                                        .metadata
                                        .as_ref()
                                        .and_then(|m| m.get("displayRole"))
                                        .is_none()
                                    && snapshot.iteration > 0;
                                if is_steered {
                                    coalescer.push_event(UiEvent::UserMessage {
                                        text: message.text(),
                                        steered: true,
                                        turn_number: snapshot.iteration as usize,
                                    });
                                }
                            }
                            AgentEvent::RunFailed { .. } => {
                                // Surfaced once via `UiEvent::RunFinished { error: Some(..), .. }`
                                // when `ManagedSession::run` returns.
                            }
                            _ => {}
                        }
                    }
                });

            AgentRuntimePluginSetup::new().with_hooks(hooks)
        }
    })
    .arced()
}

fn extract_tool_result_output(message: &loccle::AgentMessage) -> (String, bool) {
    for part in &message.content {
        if let AgentMessagePart::ToolResult(res) = part {
            let mut is_error = res.is_error.unwrap_or(false);
            if let Some(obj) = res.output.as_object() {
                if obj.get("success") == Some(&serde_json::Value::Bool(false)) {
                    is_error = true;
                }
                if let Some(err) = obj.get("error").and_then(|v| v.as_str()) {
                    if !err.is_empty() {
                        return (err.to_string(), true);
                    }
                }
                if let Some(result_str) = obj.get("result").and_then(|v| v.as_str()) {
                    return (result_str.to_string(), is_error);
                }
            }
            if let Some(arr) = res.output.as_array() {
                let mut sections = Vec::new();
                let mut all_structured = !arr.is_empty();
                for item in arr {
                    let Some(obj) = item.as_object() else {
                        all_structured = false;
                        break;
                    };
                    if obj.get("success") == Some(&serde_json::Value::Bool(false)) {
                        is_error = true;
                    }
                    let query = obj.get("query").and_then(|v| v.as_str()).unwrap_or("");
                    if let Some(err) = obj.get("error").and_then(|v| v.as_str()) {
                        if !err.is_empty() {
                            if arr.len() > 1 && !query.is_empty() {
                                sections.push(format!("# {query}\n{err}"));
                            } else {
                                sections.push(err.to_string());
                            }
                            continue;
                        }
                    }
                    if let Some(result_str) = obj.get("result").and_then(|v| v.as_str()) {
                        if arr.len() > 1 && !query.is_empty() {
                            sections.push(format!("# {query}\n{result_str}"));
                        } else {
                            sections.push(result_str.to_string());
                        }
                    } else {
                        all_structured = false;
                        break;
                    }
                }
                if all_structured && !sections.is_empty() {
                    return (sections.join("\n\n"), is_error);
                }
            }
            let text = match &res.output {
                serde_json::Value::String(s) => s.clone(),
                other => serde_json::to_string_pretty(other).unwrap_or_default(),
            };
            return (text, is_error);
        }
    }
    (message.text(), false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn outside_cwd_policy_respects_mode_and_session_allow() {
        let parent = tempfile::tempdir().unwrap();
        let ws = parent.path().join("ws");
        let ext = parent.path().join("ext");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::create_dir_all(&ext).unwrap();

        let inside_input = json!({
            "input": "*** Begin Patch\n*** Add File: inside.txt\n+ok\n*** End Patch"
        });
        let outside_input = json!({
            "input": format!(
                "*** Begin Patch\n*** Add File: {}\n+ok\n*** End Patch",
                ext.join("outside.txt").display()
            )
        });

        // VIBE mode: inside auto-approves, outside requires approval until always-allowed.
        let state = SharedPolicyState::new(VibeMode::Vibe, EditToolKind::ApplyPatch);
        assert_eq!(
            state
                .resolve_live_policy("apply_patch", &inside_input, &ws)
                .auto_approve,
            Some(true)
        );
        assert_eq!(
            state
                .resolve_live_policy("apply_patch", &outside_input, &ws)
                .auto_approve,
            Some(false)
        );
        state.allow_in_session("apply_patch:outside_cwd");
        assert_eq!(
            state
                .resolve_live_policy("apply_patch", &outside_input, &ws)
                .auto_approve,
            Some(true)
        );

        // AUTO mode: outside auto-approves immediately.
        let auto_state = SharedPolicyState::new(VibeMode::Auto, EditToolKind::ApplyPatch);
        assert_eq!(
            auto_state
                .resolve_live_policy("apply_patch", &outside_input, &ws)
                .auto_approve,
            Some(true)
        );

        // PLAN mode: still disabled.
        let plan_state = SharedPolicyState::new(VibeMode::Plan, EditToolKind::ApplyPatch);
        assert_eq!(
            plan_state
                .resolve_live_policy("apply_patch", &outside_input, &ws)
                .enabled,
            Some(false)
        );
    }
}

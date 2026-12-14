use std::collections::{HashMap, HashSet};
use std::io::{self, Write};
use std::sync::Arc;

use loccle::core::{
    apply_patch_tool_with_options, editor_tool_with_options, fetch_web_content_tool,
    read_files_tool_with_options, run_commands_tool, search_codebase_tool,
    skills_tool_for_workspace, submit_and_exit_tool,
};
use loccle::{
    Agent, AgentConfig, AgentEvent, AgentRunStatus, AgentTool, CompletionPolicy, ToolPolicy,
};

use crate::config::{AppConfig, EditToolKind};
use crate::modes::VibeMode;
use crate::workspace::git_info::GitInfo;

/// Execute a single autonomous task in headless mode (`loccle run "<prompt>"`),
/// pairing `submit_and_exit` with `CompletionPolicy::require_tool()`.
pub async fn run_headless(config: &AppConfig, prompt: &str) -> Result<i32, Box<dyn std::error::Error>> {
    let git = GitInfo::detect(&config.cwd);
    let mode = if config.mode == VibeMode::Plan {
        VibeMode::Plan
    } else {
        VibeMode::Auto
    };

    let fs_opts = config.fs_tool_options();
    let edit_tool: Arc<dyn AgentTool> = match config.edit_tool {
        EditToolKind::ApplyPatch => apply_patch_tool_with_options(fs_opts.clone()).arced(),
        EditToolKind::Editor => editor_tool_with_options(fs_opts.clone()).arced(),
    };

    let mut tools: Vec<Arc<dyn AgentTool>> = vec![
        read_files_tool_with_options(fs_opts).arced(),
        search_codebase_tool().arced(),
        fetch_web_content_tool().arced(),
        skills_tool_for_workspace(&config.cwd).arced(),
        submit_and_exit_tool().arced(),
    ];
    if mode != VibeMode::Plan {
        tools.push(edit_tool);
        tools.push(run_commands_tool().arced());
    }

    let mut policies: HashMap<String, ToolPolicy> =
        mode.tool_policies(config.edit_tool, &HashSet::new());
    if mode != VibeMode::Plan {
        policies.insert("*".into(), ToolPolicy::auto_approved());
    }

    let mut tool_context_metadata = serde_json::Map::new();
    tool_context_metadata.insert(
        "modelSupportsImages".into(),
        serde_json::Value::Bool(config.supports_images),
    );

    let mut agent = Agent::new(AgentConfig {
        provider_id: config.provider_id.clone(),
        model_id: config.model_id.clone(),
        api_key: config.api_key.clone(),
        base_url: Some(config.base_url.clone()),
        cwd: Some(config.cwd.clone()),
        system_prompt: Some(config.build_system_prompt(mode, &git)),
        tools,
        tool_policies: policies,
        tool_context_metadata: Some(tool_context_metadata),
        completion_policy: Some(CompletionPolicy::require_tool()),
        max_iterations: Some(config.max_iterations),
        ..Default::default()
    })?;

    agent.subscribe(|event| match event {
        AgentEvent::AssistantTextDelta { text, .. } => {
            print!("{text}");
            let _ = io::stdout().flush();
        }
        AgentEvent::ToolStarted { tool_call, .. } => {
            eprintln!("\n[tool] {}", tool_call.tool_name);
        }
        AgentEvent::StatusNotice { message, .. } => {
            eprintln!("[status] {message}");
        }
        AgentEvent::RunFailed { error, .. } => {
            eprintln!("\n[error] {error}");
        }
        _ => {}
    });

    let result = agent.run(prompt).await;
    println!();

    match result.status {
        AgentRunStatus::Completed => Ok(0),
        AgentRunStatus::Aborted => {
            eprintln!("[loccle] run aborted");
            Ok(130)
        }
        AgentRunStatus::Failed | AgentRunStatus::Idle | AgentRunStatus::Running => {
            if let Some(err) = result.error {
                eprintln!("[loccle] failed: {err}");
            }
            Ok(1)
        }
    }
}

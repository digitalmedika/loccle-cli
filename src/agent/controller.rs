use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use loccle::core::{
    AskQuestionAnswer, CheckpointKind, CheckpointOptions, ForkSessionInput, ManagedSession,
    SessionManifestStore, SessionSearchInput, SessionStore, SqliteSessionPersistence,
    apply_patch_tool_with_options, ask_question_tool, auto_basic_compaction, basic_compaction,
    checkpoint_hooks, editor_tool_with_options, fetch_web_content_tool, persisted_compaction,
    read_files_tool_with_options, run_commands_tool, search_codebase_tool,
    skills_tool_for_workspace,
};
use loccle::{
    AbortHandle, Agent, AgentConfig, AgentMessage, AgentMessagePart, AgentMessageRole, AgentModel,
    AgentModelEvent, AgentModelFinishReason, AgentModelRequest, AgentPrepareTurnResult, AgentTool,
    SteerHandle, ToolApprovalResult, approval_handler, pending_user_message_handler,
    prepare_turn_handler,
};
use tokio::sync::{mpsc, oneshot};

use crate::agent::bridge::{
    ApprovalDecision, CheckpointSummary, EventCoalescer, PendingApproval, PendingQuestion,
    QuestionDecision, ReplayItem, SessionSearchResult, SessionSummary, UiCommand, UiEvent,
    WorkerBridge,
};
use crate::agent::context::{ImageAttachment, expand_prompt_context};
use crate::agent::diff_preview::{
    edit_targets_outside_cwd, extract_run_commands, preview_tool_diffs, summarize_tool_call,
};
use crate::agent::plugin::{SharedPolicyState, build_tui_bridge_plugin, command_prefix};
use crate::config::{AppConfig, EditToolKind};
use crate::workspace::git_info::GitInfo;

pub struct SessionController {
    config: AppConfig,
    store: SessionStore,
    coalescer: EventCoalescer,
    policy_state: SharedPolicyState,
    active_handles: Arc<Mutex<Option<(AbortHandle, SteerHandle)>>>,
    steering_queue: Arc<Mutex<VecDeque<String>>>,
    session: Option<ManagedSession>,
    model_override: Option<Arc<dyn AgentModel>>,
}

impl SessionController {
    /// Spawn the background Tokio worker thread and return the UI-side `WorkerBridge`.
    pub fn spawn(
        config: AppConfig,
        coalescer: EventCoalescer,
        model_override: Option<Arc<dyn AgentModel>>,
    ) -> WorkerBridge {
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let active_handles = Arc::new(Mutex::new(None));
        let steering_queue = Arc::new(Mutex::new(VecDeque::new()));

        let bridge = WorkerBridge {
            cmd_tx,
            active_handles: active_handles.clone(),
            steering_queue: steering_queue.clone(),
        };

        std::thread::Builder::new()
            .name("loccle-agent-worker".into())
            .spawn(move || {
                let rt = tokio::runtime::Builder::new_multi_thread()
                    .enable_all()
                    .build()
                    .expect("failed to build Tokio runtime for loccle worker");
                rt.block_on(async move {
                    let mut controller = SessionController::new(
                        config,
                        coalescer,
                        active_handles,
                        steering_queue,
                        model_override,
                    );
                    controller.run_loop(cmd_rx).await;
                });
            })
            .expect("failed to spawn loccle-agent-worker thread");

        bridge
    }

    fn new(
        config: AppConfig,
        coalescer: EventCoalescer,
        active_handles: Arc<Mutex<Option<(AbortHandle, SteerHandle)>>>,
        steering_queue: Arc<Mutex<VecDeque<String>>>,
        model_override: Option<Arc<dyn AgentModel>>,
    ) -> Self {
        let sessions_dir = config.sessions_dir();
        let _ = std::fs::create_dir_all(&sessions_dir);
        let store = match SqliteSessionPersistence::open(sessions_dir.join("sessions.db")) {
            Ok(adapter) => SessionStore::with_persistence_adapter(&sessions_dir, adapter),
            Err(_) => SessionStore::new(&sessions_dir),
        };

        if let Ok(stale) = ManagedSession::reconcile_stale_sessions(&store, 200) {
            if !stale.is_empty() {
                coalescer.push_event(UiEvent::StatusNotice(format!(
                    "Recovered {} stale session(s) from previous crash",
                    stale.len()
                )));
            }
        }

        let policy_state = SharedPolicyState::new(config.mode, config.edit_tool);

        Self {
            config,
            store,
            coalescer,
            policy_state,
            active_handles,
            steering_queue,
            session: None,
            model_override,
        }
    }

    async fn run_loop(&mut self, mut cmd_rx: mpsc::UnboundedReceiver<UiCommand>) {
        let initial_id = self.config.session_id.clone();
        match initial_id {
            Some(id) if self.store.load(&id).is_ok() => {
                if let Err(err) = self.open_session(Some(id)) {
                    self.coalescer.push_event(UiEvent::Error(err));
                }
            }
            Some(id) => {
                if let Err(err) = self.create_session_with_id(id) {
                    self.coalescer.push_event(UiEvent::Error(err));
                }
            }
            None => {
                if let Err(err) = self.open_session(None) {
                    self.coalescer.push_event(UiEvent::Error(err));
                }
            }
        }

        while let Some(cmd) = cmd_rx.recv().await {
            match cmd {
                UiCommand::SubmitPrompt { prompt, images } => {
                    self.handle_submit_prompt(prompt, images).await;
                }
                UiCommand::SetMode(mode) => {
                    self.config.mode = mode;
                    self.policy_state.set_mode(mode);
                    self.coalescer.push_event(UiEvent::ModeChanged(mode));
                }
                UiCommand::SetModel {
                    model_id,
                    base_url,
                    context_window,
                    edit_tool,
                } => {
                    self.config.model_id = model_id;
                    if let Some(url) = base_url {
                        self.config.base_url = url;
                    }
                    if let Some(cw) = context_window {
                        self.config.context_window = cw;
                    }
                    if let Some(et) = edit_tool {
                        self.config.edit_tool = et;
                        self.policy_state.set_edit_tool(et);
                    }
                    let current_id = self.session.as_ref().map(|s| s.id().to_string());
                    if let Some(id) = current_id {
                        let _ = self.open_session(Some(id));
                    }
                    self.coalescer.push_event(UiEvent::ModelChanged {
                        model_id: self.config.model_id.clone(),
                        context_window: self.config.context_window,
                    });
                }
                UiCommand::NewSession => {
                    self.policy_state.clear_modified_files();
                    if let Err(err) = self.open_session(None) {
                        self.coalescer.push_event(UiEvent::Error(err));
                    }
                }
                UiCommand::ResumeSession(id) => {
                    self.policy_state.clear_modified_files();
                    if let Err(err) = self.open_session(Some(id)) {
                        self.coalescer.push_event(UiEvent::Error(err));
                    }
                }
                UiCommand::ListSessions => {
                    self.emit_session_list();
                }
                UiCommand::SearchSessions(query) => {
                    self.handle_search_sessions(&query);
                }
                UiCommand::ListCheckpoints => {
                    self.emit_checkpoint_list();
                }
                UiCommand::RestoreCheckpoint {
                    run_count,
                    restore_workspace,
                } => {
                    self.handle_restore_checkpoint(run_count, restore_workspace);
                }
                UiCommand::ForkSession {
                    target_id,
                    before_run_count,
                } => {
                    self.handle_fork_session(target_id, before_run_count);
                }
                UiCommand::CompactSession => {
                    self.handle_compact_session().await;
                }
                UiCommand::Shutdown => {
                    break;
                }
            }
        }
    }

    fn compaction_sidecar_path(&self, session_id: &str) -> PathBuf {
        self.config
            .sessions_dir()
            .join(format!("session-{session_id}.compaction.json"))
    }

    fn open_session(&mut self, resume_id: Option<String>) -> Result<(), String> {
        let session = match resume_id {
            Some(id) => {
                let agent_cfg = self.build_agent_config(&id);
                ManagedSession::resume(self.store.clone(), id, agent_cfg)
                    .map_err(|e| format!("Failed to resume session: {e}"))?
            }
            None => {
                let id = generate_session_id();
                let agent_cfg = self.build_agent_config(&id);
                ManagedSession::create(self.store.clone(), id, agent_cfg)
                    .map_err(|e| format!("Failed to create session: {e}"))?
            }
        };
        self.install_session(session);
        Ok(())
    }

    fn create_session_with_id(&mut self, id: String) -> Result<(), String> {
        let agent_cfg = self.build_agent_config(&id);
        let session = ManagedSession::create(self.store.clone(), id, agent_cfg)
            .map_err(|e| format!("Failed to create session: {e}"))?;
        self.install_session(session);
        Ok(())
    }

    fn install_session(&mut self, session: ManagedSession) {
        let session_id = session.id().to_string();
        let messages = session
            .read_live_messages()
            .unwrap_or_else(|_| session.agent().messages().to_vec());
        let replay = project_replay_items(&messages);
        let title = derive_session_title(&messages);
        let checkpoints = session.checkpoint_history().map(|h| h.len()).unwrap_or(0);
        let git = GitInfo::detect(&self.config.cwd);

        self.session = Some(session);

        self.coalescer.push_event(UiEvent::SessionReady {
            session_id,
            title,
            messages: replay,
            checkpoints,
            mode: self.config.mode,
            model_id: self.config.model_id.clone(),
            context_window: self.config.context_window,
            git,
        });
    }

    async fn handle_submit_prompt(&mut self, prompt: String, images: Vec<ImageAttachment>) {
        // Automatically enable `modelSupportsImages` if user attached clipboard/file images.
        if !images.is_empty() && !self.config.supports_images {
            self.config.supports_images = true;
            if let Some(id) = self.session.as_ref().map(|s| s.id().to_string()) {
                let _ = self.open_session(Some(id));
            }
        }

        if self.session.is_none() {
            if let Err(err) = self.open_session(None) {
                self.coalescer.push_event(UiEvent::Error(err));
                return;
            }
        }
        let Some(session) = self.session.as_mut() else {
            return;
        };

        let turn_number = session
            .agent()
            .messages()
            .iter()
            .filter(|m| m.role == AgentMessageRole::User)
            .count()
            + 1;

        let display_prompt = if images.is_empty() {
            prompt.clone()
        } else {
            let chips = images
                .iter()
                .map(ImageAttachment::short_chip)
                .collect::<Vec<_>>()
                .join(" ");
            format!("{prompt}\n{chips}")
        };

        self.coalescer.push_event(UiEvent::UserMessage {
            text: display_prompt,
            steered: false,
            turn_number,
        });

        let (expanded_prompt, attached_files) =
            expand_prompt_context(&prompt, &self.config.cwd, &images);
        if !attached_files.is_empty() {
            self.coalescer.push_event(UiEvent::StatusNotice(format!(
                "attached {} file(s): {}",
                attached_files.len(),
                attached_files.join(", ")
            )));
        }

        let handles = (
            session.agent().abort_handle(),
            session.agent().steer_handle(),
        );
        *self.active_handles.lock().unwrap() = Some(handles);
        self.steering_queue.lock().unwrap().clear();

        let run_outcome = session.run(expanded_prompt).await;

        *self.active_handles.lock().unwrap() = None;
        self.steering_queue.lock().unwrap().clear();

        let checkpoints = session.checkpoint_history().map(|h| h.len()).unwrap_or(0);
        let git = GitInfo::detect(&self.config.cwd);

        match run_outcome {
            Ok(result) => {
                self.coalescer.push_event(UiEvent::RunFinished {
                    status: result.status,
                    error: result.error,
                    checkpoints,
                    git,
                });
            }
            Err(save_err) => {
                let msg = format!(
                    "Run completed ({:?}) but session save failed: {}",
                    save_err.result.status, save_err.source
                );
                self.coalescer.push_event(UiEvent::RunFinished {
                    status: save_err.result.status,
                    error: Some(msg),
                    checkpoints,
                    git,
                });
            }
        }
    }

    fn emit_session_list(&self) {
        let records = self.store.list_history_records(Some(50)).unwrap_or_default();
        let mut list: Vec<SessionSummary> = records
            .into_iter()
            .map(|r| {
                let total_tokens = r
                    .metadata
                    .usage
                    .as_ref()
                    .map(|u| u.input_tokens + u.output_tokens + u.reasoning_token_count.unwrap_or(0))
                    .unwrap_or(0);
                let updated_at = r
                    .updated_at
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(0);
                let message_count = self.store.read_messages(&r.id).map(|m| m.len()).unwrap_or(0);
                SessionSummary {
                    session_id: r.id,
                    title: r
                        .metadata
                        .title
                        .or(r.prompt)
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| "Untitled session".to_string()),
                    model: r.model,
                    message_count,
                    total_tokens,
                    updated_at,
                }
            })
            .collect();
        list.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        self.coalescer.push_event(UiEvent::SessionList(list));
    }

    fn handle_search_sessions(&self, query: &str) {
        let q = query.trim();
        if q.is_empty() {
            self.emit_session_list();
            return;
        }
        let hits = self
            .store
            .search_messages(&SessionSearchInput::new(q))
            .unwrap_or_default()
            .into_iter()
            .map(|h| SessionSearchResult {
                session_id: h.session_id,
                title: h.title,
                snippet: h.snippet,
                role: h.role,
                score: h.score,
            })
            .collect();
        self.coalescer.push_event(UiEvent::SessionSearchResults {
            query: q.to_string(),
            hits,
        });
    }

    fn emit_checkpoint_list(&self) {
        let Some(session) = self.session.as_ref() else {
            self.coalescer.push_event(UiEvent::CheckpointList(Vec::new()));
            return;
        };
        let entries = session.checkpoint_history().unwrap_or_default();
        let user_prompts: Vec<String> = session
            .agent()
            .messages()
            .iter()
            .filter(|m| m.role == AgentMessageRole::User)
            .map(|m| {
                let raw = m.text();
                let line = raw.lines().next().unwrap_or("").trim();
                if line.chars().count() > 48 {
                    let mut s: String = line.chars().take(47).collect();
                    s.push('…');
                    s
                } else {
                    line.to_string()
                }
            })
            .collect();

        let mut list: Vec<CheckpointSummary> = entries
            .into_iter()
            .map(|entry| {
                let prompt_preview = user_prompts
                    .get(entry.run_count.saturating_sub(1))
                    .cloned()
                    .unwrap_or_else(|| format!("Turn #{}", entry.run_count));
                let kind = match entry.kind {
                    Some(CheckpointKind::Stash) => "stash".to_string(),
                    Some(CheckpointKind::Commit) => "commit".to_string(),
                    None => "git".to_string(),
                };
                let short_ref: String = entry.git_ref.chars().take(7).collect();
                CheckpointSummary {
                    run_count: entry.run_count,
                    git_ref: short_ref,
                    created_at: entry.created_at,
                    kind,
                    prompt_preview,
                }
            })
            .collect();
        list.sort_by(|a, b| b.run_count.cmp(&a.run_count));
        self.coalescer.push_event(UiEvent::CheckpointList(list));
    }

    fn handle_restore_checkpoint(&mut self, run_count: usize, restore_workspace: bool) {
        let Some(session) = self.session.as_mut() else {
            self.coalescer
                .push_event(UiEvent::Error("No active session to rewind.".into()));
            return;
        };
        match session.restore_checkpoint(run_count, restore_workspace) {
            Ok(messages) => {
                if restore_workspace {
                    self.policy_state.clear_modified_files();
                }
                let replay = project_replay_items(&messages);
                let checkpoints = session.checkpoint_history().map(|h| h.len()).unwrap_or(0);
                let git = GitInfo::detect(&self.config.cwd);
                self.coalescer.push_event(UiEvent::CheckpointRestored {
                    run_count,
                    restore_workspace,
                    messages: replay,
                    checkpoints,
                    git,
                });
            }
            Err(err) => {
                self.coalescer
                    .push_event(UiEvent::Error(format!("Checkpoint rewind failed: {err}")));
            }
        }
    }

    fn handle_fork_session(&mut self, target_id: Option<String>, before_run_count: Option<usize>) {
        let Some(source_id) = self.session.as_ref().map(|s| s.id().to_string()) else {
            self.coalescer
                .push_event(UiEvent::Error("No active session to fork.".into()));
            return;
        };
        // Persist any resident messages before forking.
        if let Some(session) = self.session.as_ref() {
            let _ = session.save();
        }
        let target = target_id
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("{}-fork", generate_session_id()));

        let mut input = ForkSessionInput::new(&source_id, &target);
        input.before_run_count = before_run_count;
        input.source = "loccle-cli";

        match self.store.fork_session(input) {
            Ok(_) => {
                self.policy_state.clear_modified_files();
                match self.open_session(Some(target.clone())) {
                    Ok(()) => {
                        self.coalescer.push_event(UiEvent::StatusNotice(format!(
                            "Forked session #{source_id} → #{target}"
                        )));
                    }
                    Err(err) => self.coalescer.push_event(UiEvent::Error(err)),
                }
            }
            Err(err) => {
                self.coalescer
                    .push_event(UiEvent::Error(format!("Session fork failed: {err}")));
            }
        }
    }

    async fn handle_compact_session(&mut self) {
        let Some(session) = self.session.as_ref() else {
            self.coalescer
                .push_event(UiEvent::Error("No active session to compact.".into()));
            return;
        };

        let session_id = session.id().to_string();
        let messages = session
            .read_live_messages()
            .unwrap_or_else(|_| session.agent().messages().to_vec());
        let before_count = messages.len();
        if before_count < 2 {
            self.coalescer.push_event(UiEvent::CompactionDone {
                before_messages: before_count,
                after_messages: before_count,
                summary: "Nothing to compact yet (need at least 2 messages).".into(),
            });
            return;
        }

        let sidecar = self.compaction_sidecar_path(&session_id);
        let estimated_tokens: usize = messages
            .iter()
            .map(|m| 4 + serde_json::to_vec(&m.content).map_or(0, |v| v.len().div_ceil(4)))
            .sum();
        let target_tokens = (estimated_tokens / 2).max(64);

        let projected_count = Arc::new(Mutex::new(before_count));
        let probe = Arc::new(CompactionProbeModel {
            projected_count: projected_count.clone(),
        });

        let handler = persisted_compaction(sidecar, basic_compaction(1, target_tokens));
        let probe_agent = Agent::new(AgentConfig {
            model: Some(probe),
            conversation_id: Some(session_id),
            prepare_turn: Some(handler),
            ..Default::default()
        });

        match probe_agent {
            Ok(mut agent) => {
                agent.restore(messages);
                let _ = agent.continue_run().await;
                let after_count = *projected_count.lock().unwrap();
                self.coalescer.push_event(UiEvent::CompactionDone {
                    before_messages: before_count,
                    after_messages: after_count,
                    summary: format!(
                        "Context compacted: {before_count} → {after_count} projected messages (persisted sidecar updated)"
                    ),
                });
            }
            Err(err) => {
                self.coalescer
                    .push_event(UiEvent::Error(format!("Manual compaction failed: {err}")));
            }
        }
    }

    fn build_agent_config(&self, session_id: &str) -> AgentConfig {
        let git = GitInfo::detect(&self.config.cwd);
        let cwd = self.config.cwd.clone();

        // 1. Register host tools (`apply_patch` default, or `editor` if configured).
        let fs_opts = self.config.fs_tool_options();
        let edit_tool: Arc<dyn AgentTool> = match self.config.edit_tool {
            EditToolKind::ApplyPatch => apply_patch_tool_with_options(fs_opts.clone()).arced(),
            EditToolKind::Editor => editor_tool_with_options(fs_opts.clone()).arced(),
        };

        let coalescer_for_ask = self.coalescer.clone();
        let ask_tool = ask_question_tool(move |question, options, ctx| {
            let coalescer = coalescer_for_ask.clone();
            async move {
                let (tx, rx) = oneshot::channel();
                coalescer.push_event(UiEvent::QuestionRequested(PendingQuestion::new(
                    question, options, tx,
                )));
                tokio::select! {
                    _ = ctx.cancellation_token.cancelled() => AskQuestionAnswer::dismissed(),
                    res = rx => match res {
                        Ok(QuestionDecision::Answer(text)) => AskQuestionAnswer::text(text),
                        _ => AskQuestionAnswer::dismissed(),
                    }
                }
            }
        })
        .arced();

        let tools: Vec<Arc<dyn AgentTool>> = vec![
            read_files_tool_with_options(fs_opts).arced(),
            search_codebase_tool().arced(),
            edit_tool,
            run_commands_tool().arced(),
            fetch_web_content_tool().arced(),
            skills_tool_for_workspace(&cwd).arced(),
            ask_tool,
        ];

        // 2. Interactive tool approval handler backed by UI Permission Dock.
        let coalescer_for_approval = self.coalescer.clone();
        let cwd_for_approval = cwd.clone();
        let policy_for_approval = self.policy_state.clone();
        let approval = approval_handler(move |req| {
            let coalescer = coalescer_for_approval.clone();
            let cwd = cwd_for_approval.clone();
            let policy_state = policy_for_approval.clone();
            async move {
                let diffs = preview_tool_diffs(&req.tool_name, &req.input, &cwd);
                let commands = if req.tool_name == "run_commands" {
                    extract_run_commands(&req.input)
                } else {
                    Vec::new()
                };
                let outside_edit = matches!(req.tool_name.as_str(), "apply_patch" | "editor")
                    && edit_targets_outside_cwd(&req.tool_name, &req.input, &cwd);
                let mut summary = summarize_tool_call(&req.tool_name, &req.input, &diffs);
                if outside_edit {
                    summary.push_str(" (outside cwd)");
                }
                let allow_key = if req.tool_name == "run_commands" {
                    commands
                        .first()
                        .map(|c| format!("cmd:{}", command_prefix(c)))
                        .unwrap_or_else(|| "run_commands".to_string())
                } else if outside_edit {
                    format!("{}:outside_cwd", req.tool_name)
                } else {
                    req.tool_name.clone()
                };
                let raw_input = serde_json::to_string_pretty(&req.input)
                    .unwrap_or_else(|_| req.input.to_string());

                let (tx, rx) = oneshot::channel();
                coalescer.push_event(UiEvent::ApprovalRequested(PendingApproval::new(
                    req.tool_call_id,
                    req.tool_name,
                    summary,
                    allow_key,
                    diffs,
                    commands,
                    raw_input,
                    tx,
                )));

                match rx.await {
                    Ok(ApprovalDecision::AllowOnce) => ToolApprovalResult::approve(),
                    Ok(ApprovalDecision::AlwaysAllowSession(key)) => {
                        policy_state.allow_in_session(&key);
                        ToolApprovalResult::approve()
                    }
                    Ok(ApprovalDecision::Reject(reason)) => {
                        if reason.trim().is_empty() {
                            ToolApprovalResult::reject("User rejected tool execution.")
                        } else {
                            ToolApprovalResult::reject(reason)
                        }
                    }
                    Err(_) => ToolApprovalResult::reject("Approval prompt cancelled."),
                }
            }
        });

        // 3. Live user steering handler.
        let steering_q = self.steering_queue.clone();
        let consume_pending = pending_user_message_handler(move || {
            let next = steering_q.lock().unwrap().pop_front();
            async move { next }
        });

        // 4. Composed `prepare_turn`: dynamic mode system prompt + persisted auto_basic_compaction.
        let cfg_for_prompt = self.config.clone();
        let policy_for_prompt = self.policy_state.clone();
        let git_for_prompt = git.clone();
        let sidecar_path = self.compaction_sidecar_path(session_id);
        let max_input = usize::try_from(self.config.context_window).ok();
        let compaction = persisted_compaction(sidecar_path, auto_basic_compaction(max_input));

        let prepare_turn = prepare_turn_handler(move |mut ctx| {
            let mode = policy_for_prompt.current_mode();
            let prompt = cfg_for_prompt.build_system_prompt(mode, &git_for_prompt);
            let compaction = compaction.clone();
            async move {
                ctx.system_prompt = Some(prompt.clone());
                let compacted = compaction(ctx).await;
                Some(AgentPrepareTurnResult {
                    messages: compacted.and_then(|r| r.messages),
                    system_prompt: Some(prompt),
                })
            }
        });

        // 5. Per-turn Git checkpoint hooks + TUI event/policy plugin.
        let manifests = SessionManifestStore::from_store(&self.store);
        let ckpt_hooks = checkpoint_hooks(CheckpointOptions::new(
            cwd.clone(),
            session_id.to_string(),
            manifests,
        ));
        let bridge_plugin =
            build_tui_bridge_plugin(self.coalescer.clone(), cwd.clone(), self.policy_state.clone());

        let allowed = self.policy_state.always_allowed_tools.lock().unwrap().clone();
        let tool_policies = self.config.mode.tool_policies(self.config.edit_tool, &allowed);

        let mut tool_context_metadata = serde_json::Map::new();
        tool_context_metadata.insert(
            "modelSupportsImages".into(),
            serde_json::Value::Bool(self.config.supports_images),
        );

        AgentConfig {
            provider_id: self.config.provider_id.clone(),
            model_id: self.config.model_id.clone(),
            api_key: self.config.api_key.clone(),
            base_url: Some(self.config.base_url.clone()),
            model: self.model_override.clone(),
            cwd: Some(cwd),
            system_prompt: Some(self.config.build_system_prompt(self.config.mode, &git)),
            tools,
            plugins: vec![bridge_plugin],
            hooks: Some(ckpt_hooks),
            tool_policies,
            request_tool_approval: Some(approval),
            prepare_turn: Some(prepare_turn),
            consume_pending_user_message: Some(consume_pending),
            tool_context_metadata: Some(tool_context_metadata),
            max_iterations: Some(self.config.max_iterations),
            ..Default::default()
        }
    }
}

struct CompactionProbeModel {
    projected_count: Arc<Mutex<usize>>,
}

impl AgentModel for CompactionProbeModel {
    fn stream(
        &self,
        request: AgentModelRequest,
    ) -> futures::stream::BoxStream<'static, AgentModelEvent> {
        *self.projected_count.lock().unwrap() = request.messages.len();
        Box::pin(futures::stream::iter([AgentModelEvent::Finish {
            reason: AgentModelFinishReason::Stop,
            request_id: None,
            error: None,
            error_class: None,
            error_retryable: None,
        }]))
    }
}

fn generate_session_id() -> String {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    format!("ses-{millis:x}")
}

fn derive_session_title(messages: &[AgentMessage]) -> String {
    messages
        .iter()
        .find(|m| m.role == AgentMessageRole::User)
        .map(|m| {
            let first = m.text();
            let line = first.lines().next().unwrap_or("").trim();
            if line.chars().count() > 54 {
                let mut s: String = line.chars().take(53).collect();
                s.push('…');
                s
            } else if line.is_empty() {
                "New session".to_string()
            } else {
                line.to_string()
            }
        })
        .unwrap_or_else(|| "New session".to_string())
}

fn project_replay_items(messages: &[AgentMessage]) -> Vec<ReplayItem> {
    let mut items = Vec::new();
    for msg in messages {
        match msg.role {
            AgentMessageRole::User => {
                let text = msg.text();
                if !text.trim().is_empty() {
                    items.push(ReplayItem::User { text });
                }
            }
            AgentMessageRole::Assistant => {
                let mut text = String::new();
                let mut reasoning = String::new();
                for part in &msg.content {
                    match part {
                        AgentMessagePart::Text { text: t } => text.push_str(t),
                        AgentMessagePart::Reasoning { text: r, .. } => reasoning.push_str(r),
                        _ => {}
                    }
                }
                if !text.trim().is_empty() || !reasoning.trim().is_empty() {
                    items.push(ReplayItem::Assistant { text, reasoning });
                }
            }
            AgentMessageRole::Tool => {
                for part in &msg.content {
                    if let AgentMessagePart::ToolResult(res) = part {
                        let output = match &res.output {
                            serde_json::Value::String(s) => s.clone(),
                            other => serde_json::to_string_pretty(other).unwrap_or_default(),
                        };
                        items.push(ReplayItem::Tool {
                            tool_name: res.tool_name.clone(),
                            summary: format!("Tool {}", res.tool_name),
                            output,
                            is_error: res.is_error.unwrap_or(false),
                        });
                    }
                }
            }
        }
    }
    items
}

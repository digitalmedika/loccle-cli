use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use loccle::{AbortHandle, AgentRunStatus, SteerHandle};
use opentui::app::AppProxy;
use tokio::sync::{mpsc, oneshot};

use crate::agent::context::ImageAttachment;
use crate::agent::diff_preview::{FileDiffPreview, ModifiedFileStat};
use crate::config::EditToolKind;
use crate::modes::VibeMode;
use crate::workspace::git_info::GitInfo;

/// Zero-sized wakeup signal sent via `AppProxy::send` when the coalescer transitions from empty to dirty.
#[derive(Debug, Clone, Copy)]
pub struct UiDrainSignal;

/// Commands sent from the OpenTUI main thread to the Tokio `SessionController`.
#[derive(Debug, Clone)]
pub enum UiCommand {
    SubmitPrompt {
        prompt: String,
        images: Vec<ImageAttachment>,
    },
    SetMode(VibeMode),
    SetModel {
        model_id: String,
        base_url: Option<String>,
        context_window: Option<u64>,
        edit_tool: Option<EditToolKind>,
    },
    NewSession,
    ResumeSession(String),
    ListSessions,
    SearchSessions(String),
    ListCheckpoints,
    RestoreCheckpoint {
        run_count: usize,
        restore_workspace: bool,
    },
    ForkSession {
        target_id: Option<String>,
        before_run_count: Option<usize>,
    },
    CompactSession,
    Shutdown,
}

#[derive(Debug, Clone)]
pub enum ApprovalDecision {
    AllowOnce,
    AlwaysAllowSession(String),
    Reject(String),
}

#[derive(Debug, Clone)]
pub enum QuestionDecision {
    Answer(String),
    Dismissed,
}

#[derive(Debug, Clone)]
pub struct PendingApproval {
    pub tool_call_id: String,
    pub tool_name: String,
    pub summary: String,
    pub allow_key: String,
    pub diffs: Vec<FileDiffPreview>,
    pub commands: Vec<String>,
    pub raw_input: String,
    responder: Arc<Mutex<Option<oneshot::Sender<ApprovalDecision>>>>,
}

impl PendingApproval {
    pub fn new(
        tool_call_id: String,
        tool_name: String,
        summary: String,
        allow_key: String,
        diffs: Vec<FileDiffPreview>,
        commands: Vec<String>,
        raw_input: String,
        tx: oneshot::Sender<ApprovalDecision>,
    ) -> Self {
        Self {
            tool_call_id,
            tool_name,
            summary,
            allow_key,
            diffs,
            commands,
            raw_input,
            responder: Arc::new(Mutex::new(Some(tx))),
        }
    }

    pub fn respond(&self, decision: ApprovalDecision) {
        if let Some(tx) = self.responder.lock().unwrap().take() {
            let _ = tx.send(decision);
        }
    }
}

#[derive(Debug, Clone)]
pub struct PendingQuestion {
    pub question: String,
    pub options: Vec<String>,
    responder: Arc<Mutex<Option<oneshot::Sender<QuestionDecision>>>>,
}

impl PendingQuestion {
    pub fn new(
        question: String,
        options: Vec<String>,
        tx: oneshot::Sender<QuestionDecision>,
    ) -> Self {
        Self {
            question,
            options,
            responder: Arc::new(Mutex::new(Some(tx))),
        }
    }

    pub fn respond(&self, decision: QuestionDecision) {
        if let Some(tx) = self.responder.lock().unwrap().take() {
            let _ = tx.send(decision);
        }
    }
}

#[derive(Debug, Clone)]
pub struct SessionSummary {
    pub session_id: String,
    pub title: String,
    pub model: Option<String>,
    pub message_count: usize,
    pub total_tokens: u64,
    pub updated_at: u64,
}

#[derive(Debug, Clone)]
pub struct SessionSearchResult {
    pub session_id: String,
    pub title: String,
    pub snippet: String,
    pub role: String,
    pub score: f64,
}

#[derive(Debug, Clone)]
pub struct CheckpointSummary {
    pub run_count: usize,
    pub git_ref: String,
    pub created_at: u64,
    pub kind: String,
    pub prompt_preview: String,
}

#[derive(Debug, Clone)]
pub enum ReplayItem {
    User {
        text: String,
    },
    Assistant {
        text: String,
        reasoning: String,
    },
    Tool {
        tool_name: String,
        summary: String,
        output: String,
        is_error: bool,
    },
}

/// High-level UI events emitted from the Tokio worker into the OpenTUI main thread.
#[derive(Debug, Clone)]
pub enum UiEvent {
    SessionReady {
        session_id: String,
        title: String,
        messages: Vec<ReplayItem>,
        checkpoints: usize,
        mode: VibeMode,
        model_id: String,
        context_window: u64,
        git: GitInfo,
    },
    RunStarted {
        run_id: String,
    },
    UserMessage {
        text: String,
        steered: bool,
        turn_number: usize,
    },
    StreamingDelta {
        text: String,
        reasoning: String,
    },
    AssistantTurnSealed,
    ToolStarted {
        tool_call_id: String,
        tool_name: String,
        summary: String,
        diffs: Vec<FileDiffPreview>,
        commands: Vec<String>,
    },
    ToolFinished {
        tool_call_id: String,
        tool_name: String,
        is_error: bool,
        duration_ms: Option<u64>,
        output: String,
        diffs: Vec<FileDiffPreview>,
        modified_files: Vec<ModifiedFileStat>,
    },
    ApprovalRequested(PendingApproval),
    QuestionRequested(PendingQuestion),
    UsageUpdated {
        input_tokens: u64,
        output_tokens: u64,
        reasoning_tokens: u64,
        total_tokens: u64,
    },
    StatusNotice(String),
    ModeChanged(VibeMode),
    ModelChanged {
        model_id: String,
        context_window: u64,
    },
    SessionList(Vec<SessionSummary>),
    SessionSearchResults {
        query: String,
        hits: Vec<SessionSearchResult>,
    },
    CheckpointList(Vec<CheckpointSummary>),
    CheckpointRestored {
        run_count: usize,
        restore_workspace: bool,
        messages: Vec<ReplayItem>,
        checkpoints: usize,
        git: GitInfo,
    },
    CompactionDone {
        before_messages: usize,
        after_messages: usize,
        summary: String,
    },
    RunFinished {
        status: AgentRunStatus,
        error: Option<String>,
        checkpoints: usize,
        git: GitInfo,
    },
    Error(String),
}

#[derive(Default)]
struct PendingBuffer {
    events: Vec<UiEvent>,
    pending_text: String,
    pending_reasoning: String,
    wake_scheduled: bool,
}

/// Thread-safe event coalescer ensuring at most ONE wakeup signal is ever in `AppProxy`'s
/// bounded queue, while merging rapid SSE token deltas cleanly.
#[derive(Clone)]
pub struct EventCoalescer {
    proxy: AppProxy,
    buffer: Arc<Mutex<PendingBuffer>>,
}

impl EventCoalescer {
    pub fn new(proxy: AppProxy) -> Self {
        Self {
            proxy,
            buffer: Arc::new(Mutex::new(PendingBuffer::default())),
        }
    }

    pub fn push_text_delta(&self, delta: &str) {
        if delta.is_empty() {
            return;
        }
        let should_wake = {
            let mut guard = self.buffer.lock().unwrap();
            guard.pending_text.push_str(delta);
            if !guard.wake_scheduled {
                guard.wake_scheduled = true;
                true
            } else {
                false
            }
        };
        if should_wake {
            let _ = self.proxy.send(UiDrainSignal);
        }
    }

    pub fn push_reasoning_delta(&self, delta: &str) {
        if delta.is_empty() {
            return;
        }
        let should_wake = {
            let mut guard = self.buffer.lock().unwrap();
            guard.pending_reasoning.push_str(delta);
            if !guard.wake_scheduled {
                guard.wake_scheduled = true;
                true
            } else {
                false
            }
        };
        if should_wake {
            let _ = self.proxy.send(UiDrainSignal);
        }
    }

    pub fn push_event(&self, event: UiEvent) {
        let should_wake = {
            let mut guard = self.buffer.lock().unwrap();
            if !guard.pending_text.is_empty() || !guard.pending_reasoning.is_empty() {
                let text = std::mem::take(&mut guard.pending_text);
                let reasoning = std::mem::take(&mut guard.pending_reasoning);
                guard
                    .events
                    .push(UiEvent::StreamingDelta { text, reasoning });
            }
            guard.events.push(event);
            if !guard.wake_scheduled {
                guard.wake_scheduled = true;
                true
            } else {
                false
            }
        };
        if should_wake {
            let _ = self.proxy.send(UiDrainSignal);
        }
    }

    /// Called exclusively from the UI thread inside `app.on_message::<UiDrainSignal>`.
    pub fn drain(&self) -> Vec<UiEvent> {
        let mut guard = self.buffer.lock().unwrap();
        guard.wake_scheduled = false;
        let mut out = std::mem::take(&mut guard.events);
        if !guard.pending_text.is_empty() || !guard.pending_reasoning.is_empty() {
            out.push(UiEvent::StreamingDelta {
                text: std::mem::take(&mut guard.pending_text),
                reasoning: std::mem::take(&mut guard.pending_reasoning),
            });
        }
        out
    }
}

/// Direct handles held by the UI thread for instant abort (`Esc`) and mid-run steering (`Enter`).
#[derive(Clone)]
pub struct WorkerBridge {
    pub cmd_tx: mpsc::UnboundedSender<UiCommand>,
    pub active_handles: Arc<Mutex<Option<(AbortHandle, SteerHandle)>>>,
    pub steering_queue: Arc<Mutex<VecDeque<String>>>,
}

impl WorkerBridge {
    pub fn send(&self, cmd: UiCommand) {
        let _ = self.cmd_tx.send(cmd);
    }

    pub fn abort_active_run(&self) -> bool {
        if let Some((abort, _)) = self.active_handles.lock().unwrap().as_ref() {
            abort.abort();
            true
        } else {
            false
        }
    }

    pub fn steer_active_run(&self, message: String) -> bool {
        let guard = self.active_handles.lock().unwrap();
        if let Some((_, steer)) = guard.as_ref() {
            self.steering_queue.lock().unwrap().push_back(message);
            steer.notify_pending_user_message();
            true
        } else {
            false
        }
    }
}

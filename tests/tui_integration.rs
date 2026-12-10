use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use clap::Parser;
use futures::stream::{self, BoxStream};
use loccle::core::SessionStore;
use loccle::{
    AgentModel, AgentModelEvent, AgentModelFinishReason, AgentModelRequest, AgentUsage,
};
use opentui::app::HeadlessOptions;
use opentui::prelude::*;
use opentui::testing::TestApp;
use serde_json::json;
use tokio::sync::oneshot;

use loccle_cli::agent::bridge::{
    ApprovalDecision, PendingApproval, PendingQuestion, QuestionDecision, UiCommand, UiEvent,
};
use loccle_cli::agent::diff_preview::preview_tool_diffs;
use loccle_cli::cli::Cli;
use loccle_cli::config::AppConfig;
use loccle_cli::modes::VibeMode;
use loccle_cli::ui::keymap::AppKeymap;
use loccle_cli::ui::layout::WorkspaceLayout;
use loccle_cli::ui::mount_tui;
use loccle_cli::ui::theme::OpenCodeTheme;
use loccle_cli::workspace::git_info::GitInfo;

fn test_config(workspace: &std::path::Path, data_dir: PathBuf) -> AppConfig {
    let cli = Cli::parse_from([
        "loccle",
        "--cwd",
        &workspace.display().to_string(),
        "--model",
        "mock-vibe-1",
    ]);
    let mut cfg = AppConfig::load(&cli).unwrap();
    cfg.data_dir = data_dir;
    cfg.mode = VibeMode::Vibe;
    cfg
}

#[test]
fn home_screen_renders_cleanly_and_stays_idle_at_zero_frames() {
    let ws = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let cfg = test_config(ws.path(), data.path().to_path_buf());

    let app = TestApp::new(124, 34);
    let theme = OpenCodeTheme::opencode_dark();
    app.app().set_theme(theme.to_opentui_theme());

    let layout = WorkspaceLayout::mount(
        app.app(),
        &theme,
        cfg,
        |_cx, _| {},
        |_cx, _| {},
    );
    let _ = layout;

    let screen = app.text();
    assert!(screen.contains("l o c c l e"), "Home logo should render:\n{screen}");
    assert!(screen.contains("VIBE"), "Mode badge should show VIBE:\n{screen}");
    assert!(screen.contains("mock-vibe-1"), "Model label should render:\n{screen}");

    // Once initial frame is painted and nothing is running, idle window should paint 0 extra frames.
    let idle = app.idle(Duration::from_secs(2));
    assert_eq!(idle.frames, 0, "Idle TUI should paint 0 frames");
}

#[test]
fn opencode_leader_key_command_palette_and_mode_cycle() {
    let ws = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let cfg = test_config(ws.path(), data.path().to_path_buf());

    let app = TestApp::new(124, 34);
    let theme = OpenCodeTheme::opencode_dark();
    app.app().set_theme(theme.to_opentui_theme());

    let layout = WorkspaceLayout::mount(app.app(), &theme, cfg, |_cx, _| {}, |_cx, _| {});

    let composer_leader = layout.composer.clone();
    let keymap = std::rc::Rc::new(AppKeymap::new(app.app(), move |active| {
        composer_leader.set_leader_active(active);
    }));

    let layout_k = layout.clone();
    let km = keymap.clone();
    app.app().on_key_capture(move |cx, key| {
        if layout_k.modal.is_open() {
            if layout_k.modal.handle_key_capture(cx, key) {
                cx.stop_propagation();
                cx.prevent_default();
            }
            return;
        }
        let (handled, actions) = km.handle_key(key);
        if handled {
            for a in actions {
                if matches!(a, loccle_cli::ui::keymap::UiAction::OpenCommandPalette) {
                    layout_k.modal.open_command_palette();
                }
            }
            cx.stop_propagation();
            cx.prevent_default();
            return;
        }
        if key.matches("tab") {
            let next = layout_k.current_mode().next();
            layout_k.apply_event(UiEvent::ModeChanged(next));
            cx.stop_propagation();
            cx.prevent_default();
        }
    });

    // 1. Tab switches VIBE -> PLAN.
    app.press("tab");
    assert_eq!(layout.current_mode(), VibeMode::Plan);
    assert!(app.text().contains("PLAN"));

    // 2. Ctrl+P opens Command Palette modal, Esc closes it.
    app.press("ctrl+p");
    assert!(layout.modal.is_open());
    assert!(app.text().contains("Command Palette"));
    app.press("escape");
    assert!(!layout.modal.is_open());

    // 3. Timed <leader> Ctrl+X activates and auto-expires after 2 seconds.
    app.press("ctrl+x");
    assert!(keymap.has_pending_sequence());
    assert!(app.text().contains("LEADER"));
    app.advance(Duration::from_secs(2));
    assert!(!keymap.has_pending_sequence());
}

#[test]
fn approval_dock_and_ask_question_dock_handle_user_choices() {
    let ws = tempfile::tempdir().unwrap();
    fs::write(ws.path().join("app.rs"), "fn main() {\n    println!(\"old\");\n}\n").unwrap();
    let data = tempfile::tempdir().unwrap();
    let cfg = test_config(ws.path(), data.path().to_path_buf());

    let app = TestApp::new(124, 36);
    let theme = OpenCodeTheme::opencode_dark();
    app.app().set_theme(theme.to_opentui_theme());
    let layout = WorkspaceLayout::mount(app.app(), &theme, cfg, |_cx, _| {}, |_cx, _| {});

    let dock_k = layout.dock.clone();
    app.app().on_key_capture(move |cx, key| {
        if dock_k.is_active() && dock_k.handle_key_capture(key) {
            cx.stop_propagation();
            cx.prevent_default();
        }
    });

    // 1. Approval dock with inline apply_patch Diff preview -> press `a` (Always allow).
    let patch = "*** Begin Patch\n*** Update File: app.rs\n@@\n fn main() {\n-    println!(\"old\");\n+    println!(\"new\");\n }\n*** End Patch";
    let diffs = preview_tool_diffs("apply_patch", &json!({ "input": patch }), ws.path());
    let (tx, mut rx) = oneshot::channel();
    layout.apply_event(UiEvent::ApprovalRequested(PendingApproval::new(
        "tc_1".into(),
        "apply_patch".into(),
        "Patch app.rs (+1 -1)".into(),
        "apply_patch".into(),
        diffs,
        vec![],
        patch.into(),
        tx,
    )));

    let screen = app.text();
    assert!(screen.contains("Permission Required: apply_patch"));
    assert!(screen.contains("app.rs"));

    app.press("a");
    assert!(!layout.dock.is_active());
    match rx.try_recv().unwrap() {
        ApprovalDecision::AlwaysAllowSession(key) => assert_eq!(key, "apply_patch"),
        other => panic!("Expected AlwaysAllowSession, got {other:?}"),
    }

    // 2. AskQuestion dock with 2 options -> press Enter to pick first option.
    let (qtx, mut qrx) = oneshot::channel();
    layout.apply_event(UiEvent::QuestionRequested(PendingQuestion::new(
        "Which database backend?".into(),
        vec!["SQLite".into(), "PostgreSQL".into()],
        qtx,
    )));
    let q_screen = app.text();
    assert!(q_screen.contains("Clarification Needed"));
    assert!(q_screen.contains("SQLite"));

    app.press("return");
    assert!(!layout.dock.is_active());
    match qrx.try_recv().unwrap() {
        QuestionDecision::Answer(ans) => assert_eq!(ans, "SQLite"),
        other => panic!("Expected SQLite answer, got {other:?}"),
    }

    // 3. Verify transition back to session view & git badge update works cleanly.
    layout.apply_event(UiEvent::SessionReady {
        session_id: "ses-test".into(),
        title: "Test".into(),
        messages: vec![],
        checkpoints: 1,
        mode: VibeMode::Vibe,
        model_id: "mock-vibe-1".into(),
        context_window: 128_000,
        git: GitInfo::default(),
    });
    assert!(app.text().contains("l o c c l e"));
}

/// Deterministic multi-turn mock model that exercises:
/// Turn 1: Reasoning + Text + `apply_patch` (auto-approved in VIBE mode)
/// Turn 2: `run_commands` (requires approval in VIBE mode -> triggers Permission Dock)
/// Turn 3: Final Markdown summary
struct VibeCodingMockModel {
    turn: AtomicUsize,
}

impl VibeCodingMockModel {
    fn new() -> Self {
        Self {
            turn: AtomicUsize::new(0),
        }
    }
}

impl AgentModel for VibeCodingMockModel {
    fn stream(&self, _request: AgentModelRequest) -> BoxStream<'static, AgentModelEvent> {
        let step = self.turn.fetch_add(1, Ordering::SeqCst);
        match step {
            0 => {
                let patch = "*** Begin Patch\n*** Update File: src/hello.rs\n@@\n pub fn greeting() -> &'static str {\n-    \"hello\"\n+    \"vibe coded\"\n }\n*** End Patch";
                Box::pin(stream::iter(vec![
                    AgentModelEvent::ReasoningDelta {
                        text: "Updating greeting in src/hello.rs".into(),
                        redacted: None,
                    },
                    AgentModelEvent::TextDelta {
                        text: "Applying patch to `src/hello.rs`...".into(),
                    },
                    AgentModelEvent::ToolCallDelta {
                        index: Some(0),
                        tool_call_id: Some("call_patch_1".into()),
                        tool_name: Some("apply_patch".into()),
                        input_text: None,
                        input: Some(json!({ "input": patch })),
                        metadata: None,
                    },
                    AgentModelEvent::Usage {
                        usage: AgentUsage {
                            input_tokens: 420,
                            output_tokens: 85,
                            cache_read_tokens: 0,
                            cache_write_tokens: 0,
                            reasoning_token_count: Some(25),
                            total_cost: None,
                        },
                    },
                    AgentModelEvent::Finish {
                        reason: AgentModelFinishReason::ToolCalls,
                        request_id: None,
                        error: None,
                        error_class: None,
                        error_retryable: None,
                    },
                ]))
            }
            1 => Box::pin(stream::iter(vec![
                AgentModelEvent::ToolCallDelta {
                    index: Some(0),
                    tool_call_id: Some("call_cmd_2".into()),
                    tool_name: Some("run_commands".into()),
                    input_text: None,
                    input: Some(json!({ "commands": ["echo vibe_ok"] })),
                    metadata: None,
                },
                AgentModelEvent::Finish {
                    reason: AgentModelFinishReason::ToolCalls,
                    request_id: None,
                    error: None,
                    error_class: None,
                    error_retryable: None,
                },
            ])),
            _ => Box::pin(stream::iter(vec![
                AgentModelEvent::TextDelta {
                    text: "All done! Updated `src/hello.rs` and verified command output.".into(),
                },
                AgentModelEvent::Usage {
                    usage: AgentUsage {
                        input_tokens: 600,
                        output_tokens: 40,
                        cache_read_tokens: 0,
                        cache_write_tokens: 0,
                        reasoning_token_count: None,
                        total_cost: None,
                    },
                },
                AgentModelEvent::Finish {
                    reason: AgentModelFinishReason::Stop,
                    request_id: None,
                    error: None,
                    error_class: None,
                    error_retryable: None,
                },
            ])),
        }
    }
}

#[test]
fn headless_end_to_end_vibe_flow_patch_approval_and_session_persistence() {
    let ws = tempfile::tempdir().unwrap();
    fs::create_dir_all(ws.path().join("src")).unwrap();
    fs::write(
        ws.path().join("src/hello.rs"),
        "pub fn greeting() -> &'static str {\n    \"hello\"\n}\n",
    )
    .unwrap();

    let data = tempfile::tempdir().unwrap();
    let cfg = test_config(ws.path(), data.path().to_path_buf());
    let sessions_dir = cfg.sessions_dir();

    let app = App::headless(HeadlessOptions {
        width: 130,
        height: 36,
        app: AppOptions::default(),
    })
    .expect("create headless app");

    let mock_model = Arc::new(VibeCodingMockModel::new());
    let mounted = mount_tui(
        &app,
        cfg,
        Some("Update greeting and run echo".into()),
        Some(mock_model),
    );

    let proxy = app.proxy();
    let final_frame_text = Arc::new(Mutex::new(String::new()));
    let final_frame_out = final_frame_text.clone();

    let driver = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(12);
        let mut approved = false;

        while Instant::now() < deadline {
            let (tx, rx) = std::sync::mpsc::channel::<String>();
            if proxy
                .post(move |cx| {
                    let text = cx.app().capture().map(|f| f.text()).unwrap_or_default();
                    let _ = tx.send(text);
                })
                .is_err()
            {
                break;
            }
            let screen = rx.recv_timeout(Duration::from_secs(2)).unwrap_or_default();

            if !approved && screen.contains("Permission Required: run_commands") {
                approved = true;
                let _ = proxy.post(|cx| {
                    cx.app()
                        .dispatch(Event::Key(KeyEvent::new(KeyCode::Char('y'), Modifiers::NONE)));
                });
            }

            if approved && screen.contains("All done!") && screen.contains("ready") {
                *final_frame_out.lock().unwrap() = screen;
                let _ = proxy.quit();
                return;
            }

            std::thread::sleep(Duration::from_millis(40));
        }

        // Capture final screen on timeout for diagnostics.
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        let _ = proxy.post(move |cx| {
            let text = cx.app().capture().map(|f| f.text()).unwrap_or_default();
            let _ = tx.send(text);
        });
        if let Ok(screen) = rx.recv_timeout(Duration::from_secs(1)) {
            *final_frame_out.lock().unwrap() = screen;
        }
        let _ = proxy.quit();
    });

    app.run().expect("headless run");
    mounted.bridge.send(UiCommand::Shutdown);
    driver.join().expect("driver thread");

    // 1. Verify `apply_patch` modified the actual file on disk (auto-approved in VIBE mode).
    let updated_code = fs::read_to_string(ws.path().join("src/hello.rs")).unwrap();
    assert!(
        updated_code.contains("\"vibe coded\""),
        "Expected apply_patch to update src/hello.rs, got:\n{updated_code}"
    );

    // 2. Verify rendered OpenCode-style UI frame shows completion & Modified Files sidebar.
    let screen = final_frame_text.lock().unwrap().clone();
    assert!(
        screen.contains("All done!"),
        "Expected final Markdown response on screen:\n{screen}"
    );
    assert!(
        screen.contains("Modified Files (1)"),
        "Expected sidebar to show Modified Files (1):\n{screen}"
    );
    assert!(
        screen.contains("hello.rs"),
        "Expected sidebar/timeline to show hello.rs:\n{screen}"
    );

    // 3. Verify transcript was persisted in SessionStore.
    let store = SessionStore::new(&sessions_dir);
    let history = store.list_history(Some(10)).unwrap_or_default();
    assert!(
        !history.is_empty(),
        "Expected persisted session transcript in {}",
        sessions_dir.display()
    );
}

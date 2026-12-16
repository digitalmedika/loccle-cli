use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use clap::Parser;
use futures::stream::{self, BoxStream};
use loccle::core::SessionStore;
use loccle::{
    AgentModel, AgentModelEvent, AgentModelFinishReason, AgentModelRequest, AgentUsage,
};
use opentui::app::{HeadlessOptions, HeadlessWrite};
use opentui::prelude::*;
use opentui::split::Scrollback;
use opentui::testing::TestApp;
use serde_json::json;
use tokio::sync::oneshot;

use loccle_cli::agent::bridge::{
    ApprovalDecision, PendingApproval, PendingQuestion, QuestionDecision, UiCommand, UiEvent,
};
use loccle_cli::agent::diff_preview::{ModifiedFileStat, preview_tool_diffs};
use loccle_cli::cli::Cli;
use loccle_cli::config::AppConfig;
use loccle_cli::modes::VibeMode;
use loccle_cli::ui::inline::{
    snapshot_assistant_block, snapshot_tool_block, snapshot_user_block,
};
use loccle_cli::ui::keymap::AppKeymap;
use loccle_cli::ui::layout::WorkspaceLayout;
use loccle_cli::ui::mount_tui;
use loccle_cli::ui::theme::OpenCodeTheme;
use loccle_cli::ui::widgets::sidebar::SidebarWidget;
use loccle_cli::ui::widgets::tool_card::ToolCardWidget;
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
fn tool_card_copy_stays_on_header_row() {
    let app = TestApp::new(56, 12);
    let theme = OpenCodeTheme::opencode_dark();
    let card = ToolCardWidget::new(
        app.app(),
        &theme,
        "ask_question",
        "Ask: This long question should not wrap the copy button or duration",
        &[],
        &[],
    );
    app.root().add(&card.root);
    card.finish(false, Some(15_710), "Selected answer", &[]);

    let screen = app.text();
    let (header_row_idx, header) = screen
        .lines()
        .enumerate()
        .find(|(_, line)| line.contains("Ask:"))
        .expect(&screen);
    assert_eq!(header_row_idx, 1, "Expected 1 row top padding inside card:\n{screen}");
    let (before_copy, _) = header.split_once("[Copy]").expect(&screen);
    let (before_duration, _) = header.split_once("15.71s").expect(&screen);
    let duration_col = before_duration.chars().count();
    assert!(
        screen
            .lines()
            .enumerate()
            .filter(|(idx, _)| *idx != header_row_idx)
            .all(|(_, line)| line.trim().is_empty() || line.trim() == "│"),
        "{screen}"
    );

    app.click(before_copy.chars().count() as u16, header_row_idx as u16);
    let screen = app.text();
    let header = screen.lines().nth(header_row_idx).unwrap();
    assert!(header.contains("[Copied ✓]"), "{screen}");
    let (before_duration, _) = header.split_once("15.71s").expect(&screen);
    assert_eq!(before_duration.chars().count(), duration_col);
}

#[test]
fn sidebar_omits_context_mode_tokens_model_and_edit_tool() {
    let app = TestApp::new(40, 20);
    let theme = OpenCodeTheme::opencode_dark();
    let sidebar = SidebarWidget::new(app.app(), &theme);
    app.root().add(&sidebar.root);

    let screen = app.text();
    assert!(screen.contains("Checkpoints:"), "{screen}");
    assert!(!screen.contains("Context") && !screen.contains("Mode:"), "{screen}");
    assert!(!screen.contains("Tokens:") && !screen.contains("Out:"), "{screen}");
    assert!(!screen.contains("Model:") && !screen.contains("Edit tool:"));
}

#[test]
fn sidebar_limits_modified_files_preview() {
    let app = TestApp::new(40, 20);
    let theme = OpenCodeTheme::opencode_dark();
    let sidebar = SidebarWidget::new(app.app(), &theme);
    app.root().add(&sidebar.root);

    let files: Vec<_> = (1..=8)
        .map(|i| ModifiedFileStat {
            path: format!("file-{i}.rs"),
            action_tag: "M".into(),
            added: 1,
            removed: 0,
        })
        .collect();

    sidebar.update_modified_files(&files);
    let screen = app.text();
    assert!(screen.contains("Modified Files (8)"), "{screen}");
    assert!(screen.contains("file-5.rs"), "{screen}");
    assert!(!screen.contains("file-6.rs"), "{screen}");
    assert!(screen.contains("+3 more files"), "{screen}");
    assert!(screen.contains("Checkpoints:"), "{screen}");

    sidebar.update_modified_files(&files[..5]);
    let screen = app.text();
    assert!(screen.contains("Modified Files (5)"), "{screen}");
    assert!(!screen.contains("more file"), "{screen}");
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
        |_cx, _, _| {},
        |_cx, _| {},
        |_| {},
    );
    let _ = layout;

    let screen = app.text();
    assert!(screen.contains("loccle v"), "Home footer version should render:\n{screen}");
    assert!(screen.contains("█   ▄▄▄"), "Home block logo should render:\n{screen}");
    assert!(screen.contains("VIBE"), "Mode badge should show VIBE:\n{screen}");
    assert!(screen.contains("mock-vibe-1"), "Model label should render:\n{screen}");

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

    let layout = WorkspaceLayout::mount(
        app.app(),
        &theme,
        cfg,
        |_cx, _, _| {},
        |_cx, _| {},
        |_| {},
    );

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

    app.press("tab");
    assert_eq!(layout.current_mode(), VibeMode::Plan);
    assert!(app.text().contains("PLAN"));

    app.press("ctrl+p");
    assert!(layout.modal.is_open());
    assert!(app.text().contains("Command Palette"));
    app.press("escape");
    assert!(!layout.modal.is_open());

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
    let layout = WorkspaceLayout::mount(
        app.app(),
        &theme,
        cfg,
        |_cx, _, _| {},
        |_cx, _| {},
        |_| {},
    );

    let dock_k = layout.dock.clone();
    app.app().on_key_capture(move |cx, key| {
        if dock_k.is_active() && dock_k.handle_key_capture(key) {
            cx.stop_propagation();
            cx.prevent_default();
        }
    });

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
    assert!(app.text().contains("loccle v"));
}

#[test]
fn at_file_mention_popup_inserts_atomic_extmark_and_multimodal_paste_chips() {
    let ws = tempfile::tempdir().unwrap();
    fs::create_dir_all(ws.path().join("src/api")).unwrap();
    fs::write(ws.path().join("src/api/router.rs"), "pub fn routes() {}\n").unwrap();
    fs::write(ws.path().join("src/main.rs"), "fn main() {}\n").unwrap();

    let data = tempfile::tempdir().unwrap();
    let cfg = test_config(ws.path(), data.path().to_path_buf());

    let app = TestApp::new(124, 34);
    let theme = OpenCodeTheme::opencode_dark();
    app.app().set_theme(theme.to_opentui_theme());

    let submitted = Arc::new(Mutex::new(None::<(String, usize)>));
    let sub_cb = submitted.clone();

    let layout = WorkspaceLayout::mount(
        app.app(),
        &theme,
        cfg,
        move |_cx, text, imgs| {
            *sub_cb.lock().unwrap() = Some((text, imgs.len()));
        },
        |_cx, _| {},
        |_| {},
    );
    layout.file_index.scan_sync();

    let comp_k = layout.composer.clone();
    app.app().on_key_capture(move |cx, key| {
        if comp_k.is_mention_popup_open() && comp_k.handle_mention_key(key) {
            cx.stop_propagation();
            cx.prevent_default();
        }
    });

    // 1. Type `@rtr` -> fuzzy mention popup opens with `@src/api/router.rs`.
    app.type_text("fix @rtr");
    assert!(layout.composer.is_mention_popup_open());
    let popup_screen = app.text();
    assert!(
        popup_screen.contains("@src/api/router.rs"),
        "Expected @file popup to show @src/api/router.rs:\n{popup_screen}"
    );

    // 2. Press Tab -> inserts `@src/api/router.rs ` with an atomic Extmark.
    app.press("tab");
    assert!(!layout.composer.is_mention_popup_open());
    assert_eq!(layout.composer.input.text(), "fix @src/api/router.rs ");
    let marks = layout.composer.input.extmarks();
    assert_eq!(marks.len(), 1, "Expected 1 atomic extmark for @file mention");
    assert!(marks[0].options.atomic, "Extmark should be atomic");

    // 3. Backspace removes trailing space, second Backspace deletes the ENTIRE atomic mention!
    app.press("backspace");
    app.press("backspace");
    assert_eq!(
        layout.composer.input.text(),
        "fix ",
        "Atomic extmark should delete the entire @file mention in one Backspace"
    );

    // 4. Attach clipboard PNG bytes -> renders chip & delivers image attachment on submit.
    let png_bytes = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x01];
    let img = layout
        .composer
        .attach_image_bytes("image/png", &png_bytes)
        .unwrap();
    assert!(img.saved_path.is_file());
    assert_eq!(layout.composer.attachment_count(), 1);
    assert!(app.text().contains("[img #1:"));

    app.press("return");
    assert_eq!(layout.composer.attachment_count(), 0);
    let got = submitted.lock().unwrap().clone().expect("submitted");
    assert_eq!(got.0, "fix");
    assert_eq!(got.1, 1);
}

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

    let updated_code = fs::read_to_string(ws.path().join("src/hello.rs")).unwrap();
    assert!(
        updated_code.contains("\"vibe coded\""),
        "Expected apply_patch to update src/hello.rs, got:\n{updated_code}"
    );

    let screen = final_frame_text.lock().unwrap().clone();
    assert!(screen.contains("All done!"), "Expected final response:\n{screen}");
    assert!(
        screen.contains("Modified Files (1)"),
        "Expected sidebar to show Modified Files (1):\n{screen}"
    );
    assert!(screen.contains("hello.rs"));

    let store = SessionStore::new(&sessions_dir);
    let history = store.list_history(Some(10)).unwrap_or_default();
    assert!(!history.is_empty());
}

/// Multi-turn mock model that edits `notes.txt` from v1 -> v2 on turn 1, then v2 -> v3 on turn 2.
struct CheckpointMockModel {
    step: AtomicUsize,
}

impl CheckpointMockModel {
    fn new() -> Self {
        Self {
            step: AtomicUsize::new(0),
        }
    }
}

impl AgentModel for CheckpointMockModel {
    fn stream(&self, _request: AgentModelRequest) -> BoxStream<'static, AgentModelEvent> {
        match self.step.fetch_add(1, Ordering::SeqCst) {
            0 => {
                let patch = "*** Begin Patch\n*** Update File: notes.txt\n@@\n-v1\n+v2\n*** End Patch";
                Box::pin(stream::iter(vec![
                    AgentModelEvent::ToolCallDelta {
                        index: Some(0),
                        tool_call_id: Some("p1".into()),
                        tool_name: Some("apply_patch".into()),
                        input_text: None,
                        input: Some(json!({ "input": patch })),
                        metadata: None,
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
                AgentModelEvent::TextDelta {
                    text: "TURN_ONE_COMPLETE checkpoint_probe".into(),
                },
                AgentModelEvent::Finish {
                    reason: AgentModelFinishReason::Stop,
                    request_id: None,
                    error: None,
                    error_class: None,
                    error_retryable: None,
                },
            ])),
            2 => {
                let patch = "*** Begin Patch\n*** Update File: notes.txt\n@@\n-v2\n+v3\n*** End Patch";
                Box::pin(stream::iter(vec![
                    AgentModelEvent::ToolCallDelta {
                        index: Some(0),
                        tool_call_id: Some("p2".into()),
                        tool_name: Some("apply_patch".into()),
                        input_text: None,
                        input: Some(json!({ "input": patch })),
                        metadata: None,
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
            _ => Box::pin(stream::iter(vec![
                AgentModelEvent::TextDelta {
                    text: "TURN_TWO_COMPLETE".into(),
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

fn run_git(cwd: &std::path::Path, args: &[&str]) {
    let status = Command::new("git")
        .args(["-C", &cwd.display().to_string()])
        .args(["-c", "user.email=test@loccle.dev"])
        .args(["-c", "user.name=Loccle Test"])
        .args(args)
        .status()
        .expect("run git");
    assert!(status.success(), "git {args:?} failed");
}

#[test]
fn headless_git_checkpoint_rewind_fork_bm25_and_compact() {
    let repo = tempfile::tempdir().unwrap();
    run_git(repo.path(), &["init", "-q"]);
    // The fixture asserts exact LF bytes, independent of the host Git configuration.
    run_git(repo.path(), &["config", "core.autocrlf", "false"]);
    fs::write(repo.path().join("notes.txt"), "v1\n").unwrap();
    run_git(repo.path(), &["add", "notes.txt"]);
    run_git(repo.path(), &["commit", "-q", "-m", "initial"]);

    let data = tempfile::tempdir().unwrap();
    let mut cfg = test_config(repo.path(), data.path().to_path_buf());
    cfg.session_id = Some("main-ses".to_string());
    let sessions_dir = cfg.sessions_dir();

    let app = App::headless(HeadlessOptions {
        width: 130,
        height: 36,
        app: AppOptions::default(),
    })
    .expect("create headless app");

    let mounted = mount_tui(
        &app,
        cfg,
        Some("Change notes to v2".into()),
        Some(Arc::new(CheckpointMockModel::new())),
    );

    let proxy = app.proxy();
    let bridge = mounted.bridge.clone();
    let observed_bm25 = Arc::new(Mutex::new(false));
    let observed_rewind = Arc::new(Mutex::new(false));
    let observed_compact = Arc::new(Mutex::new(false));
    let last_screen = Arc::new(Mutex::new(String::new()));
    let bm25_flag = observed_bm25.clone();
    let rewind_flag = observed_rewind.clone();
    let compact_flag = observed_compact.clone();
    let last_screen_w = last_screen.clone();

    let driver = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(6);
        let mut stage = 0u8;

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
            *last_screen_w.lock().unwrap() = format!("stage={stage}\n{screen}");

            match stage {
                0 if screen.contains("TURN_ONE_COMPLETE") && screen.contains("ready") => {
                    stage = 1;
                    bridge.send(UiCommand::SubmitPrompt {
                        prompt: "Now change notes to v3".into(),
                        images: vec![],
                    });
                }
                1 if screen.contains("TURN_TWO_COMPLETE") && screen.contains("ready") => {
                    stage = 2;
                    // Trigger BM25 full-text search across session history.
                    bridge.send(UiCommand::SearchSessions("checkpoint_probe".into()));
                }
                2 if screen.contains("BM25") && screen.contains("checkpoint_probe") => {
                    *bm25_flag.lock().unwrap() = true;
                    stage = 3;
                    // Close modal, fork current session into `fork-ses`.
                    let _ = proxy.post(|cx| {
                        cx.app()
                            .dispatch(Event::Key(KeyEvent::new(KeyCode::Escape, Modifiers::NONE)));
                    });
                    bridge.send(UiCommand::ForkSession {
                        target_id: Some("fork-ses".into()),
                        before_run_count: None,
                    });
                }
                3 if screen.contains("#fork-ses") => {
                    stage = 4;
                    // Run manual /compact on forked session.
                    bridge.send(UiCommand::CompactSession);
                }
                4 if screen.contains("Context compacted:") => {
                    *compact_flag.lock().unwrap() = true;
                    stage = 5;
                    // Switch back to `main-ses` and rewind to turn #1 (restoring workspace files!).
                    bridge.send(UiCommand::ResumeSession("main-ses".into()));
                }
                5 if screen.contains("#main-ses") => {
                    stage = 6;
                    bridge.send(UiCommand::RestoreCheckpoint {
                        run_count: 1,
                        restore_workspace: true,
                    });
                }
                6 if screen.contains("Rewound to turn #1") => {
                    *rewind_flag.lock().unwrap() = true;
                    let _ = proxy.quit();
                    return;
                }
                _ => {}
            }

            std::thread::sleep(Duration::from_millis(40));
        }

        let _ = proxy.quit();
    });

    app.run().expect("headless run");
    mounted.bridge.send(UiCommand::Shutdown);
    driver.join().expect("driver thread");

    assert!(*observed_bm25.lock().unwrap(), "BM25 search modal should show matching hit");
    assert!(*observed_compact.lock().unwrap(), "Manual /compact should succeed");
    assert!(
        *observed_rewind.lock().unwrap(),
        "Checkpoint rewind should succeed. Last screen:\n{}",
        last_screen.lock().unwrap()
    );

    // Verify Git workspace file was rolled back from v3 -> v1!
    let restored = fs::read_to_string(repo.path().join("notes.txt")).unwrap();
    assert_eq!(restored, "v1\n", "Git checkpoint restore should revert notes.txt to v1");

    // Verify compaction sidecar file was persisted on disk.
    let sidecar = sessions_dir.join("session-fork-ses.compaction.json");
    assert!(
        sidecar.is_file(),
        "Expected compaction sidecar at {}",
        sidecar.display()
    );

    // Verify fork lineage in SessionStore graph (using SQLite persistence adapter).
    let adapter =
        loccle::core::SqliteSessionPersistence::open(sessions_dir.join("sessions.db")).unwrap();
    let store = SessionStore::with_persistence_adapter(&sessions_dir, adapter);
    let graph = store.session_graph().unwrap();
    assert!(
        graph
            .edges
            .iter()
            .any(|e| e.source_session_id == "main-ses" && e.target_session_id == "fork-ses"),
        "Expected fork edge main-ses -> fork-ses in session_graph, got {:?}",
        graph.edges
    );
}

#[test]
fn embedded_pty_terminal_drawer_toggles_and_spawns_shell() {
    let ws = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let cfg = test_config(ws.path(), data.path().to_path_buf());

    let app = TestApp::new(124, 36);
    let theme = OpenCodeTheme::opencode_dark();
    app.app().set_theme(theme.to_opentui_theme());

    let layout = WorkspaceLayout::mount(
        app.app(),
        &theme,
        cfg,
        |_cx, _, _| {},
        |_cx, _| {},
        |_| {},
    );

    assert!(!layout.terminal_drawer.is_open());
    assert!(layout.terminal_drawer.toggle());
    assert!(layout.terminal_drawer.is_open());

    let screen = app.text();
    assert!(
        screen.contains(">_ Terminal"),
        "Expected embedded terminal header:\n{screen}"
    );
    assert!(
        screen.contains("shell running"),
        "Expected spawned shell status:\n{screen}"
    );

    assert!(!layout.terminal_drawer.toggle());
    assert!(!layout.terminal_drawer.is_open());
}

#[test]
fn inline_scrollback_snapshots_user_markdown_and_diff() {
    let ws = tempfile::tempdir().unwrap();
    fs::write(ws.path().join("lib.rs"), "pub fn a() -> u32 { 1 }\n").unwrap();

    let app = TestApp::new(100, 24);
    let theme = OpenCodeTheme::opencode_dark();
    let scrollback = Scrollback::new(app.app()).expect("create scrollback");

    let user_snap = snapshot_user_block(
        &scrollback,
        &theme,
        "Refactor lib.rs",
        VibeMode::Vibe,
        false,
        1,
    )
    .expect("snapshot user block");
    let _ = user_snap;

    let assistant_snap = snapshot_assistant_block(
        &scrollback,
        &theme,
        "Updated `lib.rs`:\n\n```rust\npub fn a() -> u32 { 2 }\n```",
        "Checking return value",
    )
    .expect("snapshot assistant block");
    let _ = assistant_snap;

    let patch = "*** Begin Patch\n*** Update File: lib.rs\n@@\n-pub fn a() -> u32 { 1 }\n+pub fn a() -> u32 { 2 }\n*** End Patch";
    let diffs = preview_tool_diffs("apply_patch", &json!({ "input": patch }), ws.path());
    let tool_snap = snapshot_tool_block(
        &scrollback,
        &theme,
        "apply_patch",
        false,
        Some(12),
        "ok",
        &diffs,
    )
    .expect("snapshot tool diff block");
    let _ = tool_snap;
}

#[test]
fn osc52_copy_and_title_reports_work_in_headless_app() {
    let ws = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let cfg = test_config(ws.path(), data.path().to_path_buf());

    let app = App::headless(HeadlessOptions {
        width: 120,
        height: 32,
        app: AppOptions::default(),
    })
    .expect("headless app");

    let copied = Arc::new(Mutex::new(Vec::<String>::new()));
    let titles = Arc::new(Mutex::new(Vec::<String>::new()));
    let copied_w = copied.clone();
    let titles_w = titles.clone();
    app.on_headless_write(move |_cx, write| match write {
        HeadlessWrite::Clipboard(text) => copied_w.lock().unwrap().push(text.to_string()),
        HeadlessWrite::Title(title) => titles_w.lock().unwrap().push(title.to_string()),
        _ => {}
    });

    struct SimpleCopyModel;
    impl AgentModel for SimpleCopyModel {
        fn stream(&self, _req: AgentModelRequest) -> BoxStream<'static, AgentModelEvent> {
            Box::pin(stream::iter([
                AgentModelEvent::TextDelta {
                    text: "CLIPBOARD_TARGET_RESPONSE".into(),
                },
                AgentModelEvent::Finish {
                    reason: AgentModelFinishReason::Stop,
                    request_id: None,
                    error: None,
                    error_class: None,
                    error_retryable: None,
                },
            ]))
        }
    }

    let mounted = mount_tui(
        &app,
        cfg,
        Some("Say target".into()),
        Some(Arc::new(SimpleCopyModel)),
    );

    let proxy = app.proxy();
    let copied_check = copied.clone();
    let driver = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(8);
        let mut sent_copy = false;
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
            if !sent_copy
                && screen.contains("CLIPBOARD_TARGET_RESPONSE")
                && screen.contains("[Copy]")
                && screen.contains("ready")
            {
                sent_copy = true;
                // Trigger `<leader>y` (Ctrl+X then y) to copy last assistant response via OSC 52.
                let _ = proxy.post(|cx| {
                    cx.app()
                        .dispatch(Event::Key(KeyEvent::new(KeyCode::Char('x'), Modifiers::CTRL)));
                    cx.app()
                        .dispatch(Event::Key(KeyEvent::new(KeyCode::Char('y'), Modifiers::NONE)));
                });
            }
            if sent_copy && !copied_check.lock().unwrap().is_empty() {
                let _ = proxy.quit();
                return;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        let _ = proxy.quit();
    });

    app.run().expect("headless run");
    mounted.bridge.send(UiCommand::Shutdown);
    driver.join().expect("driver");

    let clip = copied.lock().unwrap();
    assert!(
        clip.iter().any(|c| c.contains("CLIPBOARD_TARGET_RESPONSE")),
        "Expected OSC 52 clipboard write with assistant response, got {clip:?}"
    );
    let title_list = titles.lock().unwrap();
    assert!(
        title_list.iter().any(|t| t.starts_with("loccle")),
        "Expected terminal title update, got {title_list:?}"
    );
}

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use loccle::AgentModel;
use opentui::native::{MouseTracking, ProgramKind, ProgramState, ProgramStatus};
use opentui::prelude::*;
use opentui::split::{Scrollback, SnapshotOptions, SplitFooter};

use crate::agent::bridge::{EventCoalescer, UiCommand, UiDrainSignal, UiEvent};
use crate::agent::context::ImageAttachment;
use crate::agent::controller::SessionController;
use crate::agent::diff_preview::FileDiffPreview;
use crate::config::AppConfig;
use crate::modes::VibeMode;
use crate::ui::theme::{OpenCodeTheme, prewarm_grammars_async};
use crate::ui::widgets::composer::ComposerWidget;
use crate::ui::widgets::dock::InteractionDock;
use crate::ui::widgets::tool_card::render_diffs_into;
use crate::workspace::file_index::FileIndex;
use crate::workspace::git_info::{GitInfo, display_short_path};

const INLINE_FOOTER_ROWS: u16 = 7;

/// Launch `loccle --inline` using OpenTUI's `SplitFooter` + `Scrollback` so the composer
/// stays pinned in a compact footer while messages, Markdown, and diffs stream into
/// the terminal's native scrollback above.
pub fn run_inline_tui(
    config: AppConfig,
    initial_prompt: Option<String>,
    osc7577_token: Option<String>,
) -> opentui::Result<()> {
    prewarm_grammars_async();

    let mut options = AppOptions::default();
    options.title = Some("loccle (inline)".to_string());
    options.host.split_footer = Some(INLINE_FOOTER_ROWS);
    options.host.terminal.mouse = MouseTracking::Off;

    let app = App::new(options)?;
    if let Some(token) = osc7577_token {
        app.set_program_resume_token(token);
    }

    let footer = SplitFooter::of(app.session());
    let scrollback = Scrollback::new(&app)?;
    let theme = OpenCodeTheme::opencode_dark();
    app.set_theme(theme.to_opentui_theme());

    let cwd = config.cwd.clone();
    let git = GitInfo::detect(&cwd);
    let file_index = FileIndex::new(cwd.clone());
    file_index.scan_async();

    let coalescer = EventCoalescer::new(app.proxy());
    let bridge = SessionController::spawn(config.clone(), coalescer.clone(), None);

    let state = Rc::new(RefCell::new(InlineState {
        mode: config.mode,
        running: false,
        session_id: String::new(),
        assistant_buf: String::new(),
        reasoning_buf: String::new(),
        last_assistant_text: String::new(),
    }));

    // Write initial banner into terminal scrollback.
    if let Some(f) = footer.as_ref() {
        let banner = format!(
            "loccle v{} (inline) • {} {}",
            env!("CARGO_PKG_VERSION"),
            display_short_path(&cwd),
            git.short_badge()
                .map(|b| format!("({b})"))
                .unwrap_or_default()
        );
        let row = Text::new(scrollback.app(), banner)
            .fg(theme.accent_vibe)
            .bold();
        if let Ok(snap) = scrollback.snapshot(&row, SnapshotOptions::default()) {
            let _ = f.write(snap);
        }
    }

    let dock = InteractionDock::new(&app, &theme);

    let on_submit = {
        let state = state.clone();
        let bridge = bridge.clone();
        let footer = footer.clone();
        let app_for_quit = app.clone();
        move |cx: &mut Cx<'_>, text: String, images: Vec<ImageAttachment>| {
            let trimmed = text.trim();
            if matches!(trimmed, "/quit" | "/exit") {
                bridge.abort_active_run();
                bridge.send(UiCommand::Shutdown);
                app_for_quit.clear_program_resume();
                if let Some(f) = footer.as_ref() {
                    let _ = f.leave();
                }
                cx.quit();
                return;
            }
            if let Some(rest) = trimmed.strip_prefix("/mode") {
                let next = VibeMode::parse(rest).unwrap_or_else(|| state.borrow().mode.next());
                bridge.send(UiCommand::SetMode(next));
                return;
            }
            if trimmed == "/new" || trimmed == "/clear" {
                bridge.abort_active_run();
                bridge.send(UiCommand::NewSession);
                return;
            }
            if trimmed == "/compact" {
                bridge.send(UiCommand::CompactSession);
                return;
            }
            if trimmed == "/copy" {
                let last = state.borrow().last_assistant_text.clone();
                if !last.is_empty() {
                    let _ = cx.app().copy_to_clipboard(&last);
                }
                return;
            }
            if state.borrow().running {
                let _ = bridge.steer_active_run(text);
            } else {
                bridge.send(UiCommand::SubmitPrompt {
                    prompt: text,
                    images,
                });
            }
        }
    };

    let composer = ComposerWidget::new(
        &app,
        &theme,
        cwd.clone(),
        file_index,
        config.mode,
        &config.model_id,
        on_submit,
    );
    composer.set_hints("inline mode • tab mode • @ file • enter send/steer • esc stop • /quit");

    app.root()
        .column()
        .bg(theme.bg)
        .add(&dock.root)
        .add(&composer.root);
    composer.focus();

    // Drain worker events into SplitFooter scrollback snapshots.
    let state_drain = state.clone();
    let composer_drain = composer.clone();
    let dock_drain = dock.clone();
    let footer_drain = footer.clone();
    let theme_drain = theme.clone();
    let cwd_drain = cwd.clone();
    let app_drain = app.clone();
    app.on_message(move |_cx, _: &UiDrainSignal| {
        for event in coalescer.drain() {
            match event {
                UiEvent::SessionReady {
                    session_id,
                    mode,
                    model_id,
                    ..
                } => {
                    {
                        let mut st = state_drain.borrow_mut();
                        st.session_id = session_id.clone();
                        st.mode = mode;
                        st.running = false;
                    }
                    composer_drain.set_mode(mode);
                    composer_drain.set_model(&model_id);
                    composer_drain.set_running(false);
                    register_program_resume(&app_drain, &session_id, &cwd_drain, true);
                    report_program_status(&app_drain, ProgramState::Idle, "loccle", "Ready");
                }
                UiEvent::RunStarted { .. } => {
                    state_drain.borrow_mut().running = true;
                    composer_drain.set_running(true);
                    report_program_status(&app_drain, ProgramState::Working, "loccle", "Working");
                }
                UiEvent::UserMessage {
                    text,
                    steered,
                    turn_number,
                } => {
                    let mode = state_drain.borrow().mode;
                    if let Some(f) = footer_drain.as_ref() {
                        if let Ok(snap) = snapshot_user_block(
                            &scrollback,
                            &theme_drain,
                            &text,
                            mode,
                            steered,
                            turn_number,
                        ) {
                            let _ = f.write(snap);
                        }
                    }
                }
                UiEvent::StreamingDelta { text, reasoning } => {
                    let mut st = state_drain.borrow_mut();
                    st.assistant_buf.push_str(&text);
                    st.reasoning_buf.push_str(&reasoning);
                }
                UiEvent::AssistantTurnSealed => {
                    let (text, reasoning) = {
                        let mut st = state_drain.borrow_mut();
                        let t = std::mem::take(&mut st.assistant_buf);
                        let r = std::mem::take(&mut st.reasoning_buf);
                        if !t.trim().is_empty() {
                            st.last_assistant_text = t.clone();
                        }
                        (t, r)
                    };
                    if let Some(f) = footer_drain.as_ref() {
                        if !text.trim().is_empty() || !reasoning.trim().is_empty() {
                            if let Ok(snap) =
                                snapshot_assistant_block(&scrollback, &theme_drain, &text, &reasoning)
                            {
                                let _ = f.write(snap);
                            }
                        }
                    }
                }
                UiEvent::ToolFinished {
                    tool_name,
                    is_error,
                    duration_ms,
                    output,
                    diffs,
                    ..
                } => {
                    if let Some(f) = footer_drain.as_ref() {
                        if let Ok(snap) = snapshot_tool_block(
                            &scrollback,
                            &theme_drain,
                            &tool_name,
                            is_error,
                            duration_ms,
                            &output,
                            &diffs,
                        ) {
                            let _ = f.write(snap);
                        }
                    }
                }
                UiEvent::ApprovalRequested(pending) => {
                    dock_drain.show_approval(pending);
                    report_program_status(
                        &app_drain,
                        ProgramState::Blocked(Some(ProgramKind::Permission)),
                        "loccle",
                        "Waiting for tool approval",
                    );
                }
                UiEvent::QuestionRequested(pending) => {
                    dock_drain.show_question(pending);
                    report_program_status(
                        &app_drain,
                        ProgramState::Blocked(Some(ProgramKind::Question)),
                        "loccle",
                        "Waiting for user answer",
                    );
                }
                UiEvent::ModeChanged(mode) => {
                    state_drain.borrow_mut().mode = mode;
                    composer_drain.set_mode(mode);
                }
                UiEvent::RunFinished { error, .. } => {
                    state_drain.borrow_mut().running = false;
                    composer_drain.set_running(false);
                    dock_drain.dismiss_if_active();
                    if let Some(err) = error {
                        report_program_status(&app_drain, ProgramState::Error, "loccle", &err);
                        if let Some(f) = footer_drain.as_ref() {
                            let row = Text::new(scrollback.app(), format!("✗ {err}"))
                                .fg(theme_drain.error);
                            if let Ok(snap) = scrollback.snapshot(&row, SnapshotOptions::default())
                            {
                                let _ = f.write(snap);
                            }
                        }
                    } else {
                        report_program_status(&app_drain, ProgramState::Done, "loccle", "Done");
                    }
                    composer_drain.focus();
                }
                UiEvent::CompactionDone { summary, .. } | UiEvent::StatusNotice(summary) => {
                    composer_drain.set_status_notice(&summary);
                }
                UiEvent::Error(err) => {
                    state_drain.borrow_mut().running = false;
                    composer_drain.set_running(false);
                    report_program_status(&app_drain, ProgramState::Error, "loccle", &err);
                }
                _ => {}
            }
        }
    });

    // Capture keys for Dock, @file popup, Tab mode cycle, and Esc stop/quit.
    let dock_k = dock.clone();
    let comp_k = composer.clone();
    let state_k = state.clone();
    let bridge_k = bridge.clone();
    let footer_k = footer.clone();
    app.on_key_capture(move |cx, key| {
        if dock_k.is_active() {
            if dock_k.handle_key_capture(key) {
                cx.stop_propagation();
                cx.prevent_default();
                if !dock_k.is_active() {
                    comp_k.focus();
                }
            }
            return;
        }
        if comp_k.is_mention_popup_open() && comp_k.handle_mention_key(key) {
            cx.stop_propagation();
            cx.prevent_default();
            return;
        }
        if key.matches("tab") {
            let next = state_k.borrow().mode.next();
            bridge_k.send(UiCommand::SetMode(next));
            cx.stop_propagation();
            cx.prevent_default();
            return;
        }
        if key.matches("escape") {
            if state_k.borrow().running {
                bridge_k.abort_active_run();
                comp_k.set_status_notice("interrupting…");
            } else {
                bridge_k.send(UiCommand::Shutdown);
                cx.app().clear_program_resume();
                if let Some(f) = footer_k.as_ref() {
                    let _ = f.leave();
                }
                cx.quit();
            }
            cx.stop_propagation();
            cx.prevent_default();
        }
    });

    if let Some(prompt) = initial_prompt {
        bridge.send(UiCommand::SubmitPrompt {
            prompt,
            images: Vec::new(),
        });
    }

    let result = app.run();
    bridge.send(UiCommand::Shutdown);
    result
}

struct InlineState {
    mode: VibeMode,
    running: bool,
    session_id: String,
    assistant_buf: String,
    reasoning_buf: String,
    last_assistant_text: String,
}

/// Snapshot a user prompt block for `SplitFooter` scrollback (also unit-tested headlessly).
pub fn snapshot_user_block(
    scrollback: &Scrollback,
    theme: &OpenCodeTheme,
    text: &str,
    mode: VibeMode,
    steered: bool,
    turn_number: usize,
) -> opentui::Result<opentui::split::SplitSnapshot> {
    let app = scrollback.app();
    let label = if steered {
        format!("You (steered • #{turn_number})")
    } else {
        format!("You • #{turn_number}")
    };
    let block = View::new(app)
        .column()
        .border(BorderStyle::Heavy)
        .border_sides(Sides::LEFT)
        .border_color(theme.mode_color(mode))
        .padding_x(1)
        .child(&Text::new(app, label).fg(theme.mode_color(mode)).bold())
        .child(&Text::new(app, text).fg(theme.fg).wrap(WrapMode::Word));
    scrollback.snapshot(&block, SnapshotOptions::default())
}

/// Snapshot an assistant Markdown (+ optional reasoning) block for `SplitFooter` scrollback.
pub fn snapshot_assistant_block(
    scrollback: &Scrollback,
    theme: &OpenCodeTheme,
    markdown_text: &str,
    reasoning: &str,
) -> opentui::Result<opentui::split::SplitSnapshot> {
    let app = scrollback.app();
    let wrap = View::new(app).column().padding_x(1);
    if !reasoning.trim().is_empty() {
        let preview: String = reasoning.chars().take(160).collect();
        wrap.add(
            &Text::new(app, format!("Thinking: {preview}"))
                .fg(theme.muted)
                .italic(),
        );
    }
    if !markdown_text.trim().is_empty() {
        let md = Markdown::new(app)
            .syntax_theme(Arc::clone(&theme.syntax))
            .conceal(true)
            .set_markdown(markdown_text);
        wrap.add(&md);
    }
    scrollback.snapshot(&wrap, SnapshotOptions::default())
}

/// Snapshot a completed tool card (including `opentui::Diff` for `apply_patch`) for `SplitFooter` scrollback.
pub fn snapshot_tool_block(
    scrollback: &Scrollback,
    theme: &OpenCodeTheme,
    tool_name: &str,
    is_error: bool,
    duration_ms: Option<u64>,
    output: &str,
    diffs: &[FileDiffPreview],
) -> opentui::Result<opentui::split::SplitSnapshot> {
    let app = scrollback.app();
    let icon = if is_error { "✗" } else { "✓" };
    let dur = duration_ms.map(|d| format!(" ({d}ms)")).unwrap_or_default();
    let color = if is_error { theme.error } else { theme.success };
    let block = View::new(app)
        .column()
        .border(BorderStyle::Single)
        .border_sides(Sides::LEFT)
        .border_color(color)
        .padding_x(1)
        .child(&Text::new(app, format!("{icon} {tool_name}{dur}")).fg(color).bold());
    if !diffs.is_empty() {
        render_diffs_into(app, theme, &block, diffs);
    } else if !output.trim().is_empty() {
        let excerpt: String = output.lines().take(6).collect::<Vec<_>>().join("\n");
        block.add(&Text::new(app, excerpt).fg(theme.muted));
    }
    scrollback.snapshot(&block, SnapshotOptions::default())
}

/// Send an OSC 7501 Program Status report safely (sanitizing control characters & lengths).
pub fn report_program_status(app: &App, state: ProgramState, title: &str, message: &str) -> bool {
    let clean_title = sanitize_osc_text(title, 180);
    let clean_msg = sanitize_osc_text(message, 512);
    app.set_program_status(program_status(state, &clean_title, &clean_msg))
}

fn program_status<'a>(state: ProgramState, title: &'a str, message: &'a str) -> ProgramStatus<'a> {
    // OSC 7501 clear reports can carry only the record ID.
    if state == ProgramState::Clear {
        return ProgramStatus {
            state,
            id: "loccle",
            ..ProgramStatus::default()
        };
    }
    ProgramStatus {
        state,
        id: "loccle",
        app: "loccle",
        title,
        message,
        progress: None,
    }
}

/// Register the OSC 7577 command that restores this exact `loccle` session after a terminal restart.
pub fn register_program_resume(
    app: &App,
    session_id: &str,
    cwd: &std::path::Path,
    inline: bool,
) -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let exe_str = exe.to_string_lossy().to_string();
    let cwd_str = cwd.to_string_lossy().to_string();
    let mut argv: Vec<&str> = vec![&exe_str, "--session", session_id];
    if inline {
        argv.push("--inline");
    }
    app.set_program_resume(&argv, Some(&cwd_str)).unwrap_or(false)
}

fn sanitize_osc_text(input: &str, max_bytes: usize) -> String {
    let mut out = String::new();
    for ch in input.chars() {
        let mapped = if ch.is_control() { ' ' } else { ch };
        if out.len() + mapped.len_utf8() > max_bytes {
            break;
        }
        out.push(mapped);
    }
    out.trim().to_string()
}

// Keep unused import guard clean if AgentModel is referenced in tests.
#[allow(dead_code)]
type _ModelMarker = Arc<dyn AgentModel>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clear_program_status_only_carries_record_id() {
        let active = program_status(ProgramState::Idle, "loccle", "Ready");
        let clear = program_status(ProgramState::Clear, active.title, active.message);

        assert_eq!(clear.id, active.id);
        assert_eq!(clear.state, ProgramState::Clear);
        assert_eq!(clear.app, "");
        assert_eq!(clear.title, "");
        assert_eq!(clear.message, "");
        assert_eq!(clear.progress, None);
    }
}

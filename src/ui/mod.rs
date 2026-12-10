pub mod inline;
pub mod keymap;
pub mod layout;
pub mod theme;
pub mod widgets;

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use loccle::AgentModel;
use opentui::native::{ClipboardOutcome, ProgramState};
use opentui::prelude::*;

use crate::agent::bridge::{EventCoalescer, UiCommand, UiDrainSignal, WorkerBridge};
use crate::agent::context::ImageAttachment;
use crate::agent::controller::SessionController;
use crate::config::AppConfig;
use crate::modes::VibeMode;
use crate::ui::inline::report_program_status;
use crate::ui::keymap::{AppKeymap, UiAction};
use crate::ui::layout::WorkspaceLayout;
use crate::ui::theme::{OpenCodeTheme, prewarm_grammars_async};
use crate::ui::widgets::modal::ModalResult;

/// Live handle returned by `mount_tui` (useful for tests & programmatic driving).
pub struct MountedTui {
    pub layout: WorkspaceLayout,
    pub bridge: WorkerBridge,
}

/// Launch the interactive OpenCode-style TUI on the real terminal.
pub fn run_tui(
    config: AppConfig,
    initial_prompt: Option<String>,
    osc7577_token: Option<String>,
) -> opentui::Result<()> {
    prewarm_grammars_async();

    let mut options = AppOptions::default();
    options.title = Some("loccle".to_string());
    options.copy_on_select = true;

    let app = App::new(options)?;
    if let Some(token) = osc7577_token {
        app.set_program_resume_token(token);
    }

    let mounted = mount_tui(&app, config, initial_prompt, None);
    let result = app.run();
    mounted.bridge.send(UiCommand::Shutdown);
    result
}

/// Mount the entire OpenCode-style `loccle` TUI onto any `opentui::App`
/// (real terminal, `TestApp`, or `App::headless`).
pub fn mount_tui(
    app: &App,
    config: AppConfig,
    initial_prompt: Option<String>,
    model_override: Option<Arc<dyn AgentModel>>,
) -> MountedTui {
    let theme = OpenCodeTheme::opencode_dark();
    app.set_theme(theme.to_opentui_theme());

    let coalescer = EventCoalescer::new(app.proxy());
    let bridge = SessionController::spawn(config.clone(), coalescer.clone(), model_override);
    let model_presets = Rc::new(config.model_presets.clone());

    let layout_slot: Rc<RefCell<Option<WorkspaceLayout>>> = Rc::new(RefCell::new(None));

    // Shared action dispatcher used by keymap shortcuts, slash commands, and Command Palette.
    let dispatch_action = {
        let layout_slot = layout_slot.clone();
        let bridge = bridge.clone();
        let presets = model_presets.clone();
        Rc::new(move |cx: &mut Cx<'_>, action: UiAction| {
            let Some(layout) = layout_slot.borrow().clone() else {
                return;
            };
            match action {
                UiAction::CycleMode => {
                    let next = layout.current_mode().next();
                    bridge.send(UiCommand::SetMode(next));
                }
                UiAction::CycleModeBack => {
                    let prev = layout.current_mode().prev();
                    bridge.send(UiCommand::SetMode(prev));
                }
                UiAction::OpenCommandPalette => {
                    layout.modal.open_command_palette();
                }
                UiAction::NewSession => {
                    bridge.abort_active_run();
                    bridge.send(UiCommand::NewSession);
                }
                UiAction::OpenSessions => {
                    bridge.send(UiCommand::ListSessions);
                }
                UiAction::OpenModels => {
                    layout.modal.open_model_picker(&presets);
                }
                UiAction::OpenRewind => {
                    bridge.send(UiCommand::ListCheckpoints);
                }
                UiAction::ForkSession => {
                    bridge.abort_active_run();
                    bridge.send(UiCommand::ForkSession {
                        target_id: None,
                        before_run_count: None,
                    });
                }
                UiAction::CompactSession => {
                    bridge.send(UiCommand::CompactSession);
                }
                UiAction::PasteClipboard => {
                    trigger_clipboard_paste(cx.app(), layout.clone());
                }
                UiAction::CopyLastResponse => {
                    let last = layout.timeline.last_assistant_text();
                    if last.is_empty() {
                        layout.composer.set_status_notice("no response to copy");
                    } else {
                        let _ = cx.app().copy_to_clipboard(&last);
                        layout
                            .composer
                            .set_status_notice("copied last response (OSC 52)");
                    }
                }
                UiAction::ToggleTerminal => {
                    layout.terminal_drawer.toggle();
                }
                UiAction::ToggleSidebar => {
                    layout.toggle_sidebar();
                }
                UiAction::ToggleThinking => {
                    let shown = layout.timeline.toggle_thinking_visibility();
                    layout.composer.set_status_notice(if shown {
                        "thinking visible"
                    } else {
                        "thinking hidden"
                    });
                }
                UiAction::Quit => {
                    bridge.abort_active_run();
                    bridge.send(UiCommand::Shutdown);
                    cx.app().clear_program_resume();
                    report_program_status(cx.app(), ProgramState::Clear, "", "");
                    cx.quit();
                }
            }
        })
    };

    // Prompt submit & slash command handler.
    let on_submit = {
        let layout_slot = layout_slot.clone();
        let bridge = bridge.clone();
        let dispatch = dispatch_action.clone();
        move |cx: &mut Cx<'_>, text: String, images: Vec<ImageAttachment>| {
            let Some(layout) = layout_slot.borrow().clone() else {
                return;
            };
            if text.starts_with('/') && images.is_empty() {
                handle_slash_command(cx, &text, &layout, &bridge, &dispatch);
                return;
            }
            if layout.is_running() {
                if bridge.steer_active_run(text) {
                    layout.composer.set_status_notice("steering queued");
                }
            } else {
                bridge.send(UiCommand::SubmitPrompt {
                    prompt: text,
                    images,
                });
            }
        }
    };

    // Modal selection result handler.
    let on_modal_result = {
        let layout_slot = layout_slot.clone();
        let bridge = bridge.clone();
        let dispatch = dispatch_action.clone();
        move |cx: &mut Cx<'_>, result: ModalResult| {
            match result {
                ModalResult::Action(action) => dispatch(cx, action),
                ModalResult::SelectModel(preset) => {
                    bridge.send(UiCommand::SetModel {
                        model_id: preset.model_id,
                        base_url: preset.base_url,
                        context_window: preset.context_window,
                        edit_tool: preset.edit_tool,
                    });
                }
                ModalResult::ResumeSession(id) => {
                    bridge.abort_active_run();
                    bridge.send(UiCommand::ResumeSession(id));
                }
                ModalResult::RestoreCheckpoint {
                    run_count,
                    restore_workspace,
                } => {
                    bridge.abort_active_run();
                    bridge.send(UiCommand::RestoreCheckpoint {
                        run_count,
                        restore_workspace,
                    });
                }
            }
            if let Some(layout) = layout_slot.borrow().as_ref() {
                if !layout.modal.is_open() {
                    layout.composer.focus();
                }
            }
        }
    };

    // Live BM25 search trigger when typing inside the Session Picker modal.
    let bridge_search = bridge.clone();
    let on_session_search = move |query: String| {
        bridge_search.send(UiCommand::SearchSessions(query));
    };

    let layout = WorkspaceLayout::mount(
        app,
        &theme,
        config,
        on_submit,
        on_modal_result,
        on_session_search,
    );
    *layout_slot.borrow_mut() = Some(layout.clone());

    // Drain coalesced worker events onto the UI thread.
    let layout_drain = layout.clone();
    let coalescer_drain = coalescer.clone();
    app.on_message(move |_cx, _: &UiDrainSignal| {
        for event in coalescer_drain.drain() {
            layout_drain.apply_event(event);
        }
    });

    // Layered OpenCode keymap (<leader> Ctrl+X, Ctrl+P palette, Ctrl+B sidebar, Ctrl+V paste).
    let composer_for_leader = layout.composer.clone();
    let keymap = Rc::new(AppKeymap::new(app, move |active| {
        composer_for_leader.set_leader_active(active);
    }));

    // Capture-phase key routing:
    // 1. Modal -> 2. Dock -> 3. @file Mention Popup -> 4. Keymap -> 5. Tab Mode / Esc Abort.
    let layout_keys = layout.clone();
    let bridge_keys = bridge.clone();
    let keymap_keys = keymap.clone();
    let dispatch_keys = dispatch_action.clone();
    app.on_key_capture(move |cx, key| {
        // 0. Terminal drawer toggle shortcut works even while the embedded PTY has focus.
        if key.matches("ctrl+`") || key.matches("alt+t") {
            layout_keys.terminal_drawer.toggle();
            cx.stop_propagation();
            cx.prevent_default();
            return;
        }
        // When the embedded PTY terminal is focused, let all other keys go directly to the shell.
        if layout_keys.terminal_drawer.is_open() && layout_keys.terminal_drawer.is_terminal_focused() {
            return;
        }

        if layout_keys.modal.is_open() {
            if layout_keys.modal.handle_key_capture(cx, key) {
                cx.stop_propagation();
                cx.prevent_default();
                if !layout_keys.modal.is_open() {
                    layout_keys.composer.focus();
                }
            }
            return;
        }

        if layout_keys.dock.is_active() {
            if layout_keys.dock.handle_key_capture(key) {
                cx.stop_propagation();
                cx.prevent_default();
                if !layout_keys.dock.is_active() {
                    layout_keys.composer.focus();
                }
            }
            return;
        }

        if layout_keys.composer.is_mention_popup_open() {
            if layout_keys.composer.handle_mention_key(key) {
                cx.stop_propagation();
                cx.prevent_default();
                return;
            }
        }

        let (handled, actions) = keymap_keys.handle_key(key);
        if handled {
            for action in actions {
                dispatch_keys(cx, action);
            }
            cx.stop_propagation();
            cx.prevent_default();
            return;
        }

        if key.matches("tab") {
            dispatch_keys(cx, UiAction::CycleMode);
            cx.stop_propagation();
            cx.prevent_default();
            return;
        }
        if key.matches("shift+tab") {
            dispatch_keys(cx, UiAction::CycleModeBack);
            cx.stop_propagation();
            cx.prevent_default();
            return;
        }

        if key.matches("escape") && layout_keys.is_running() {
            bridge_keys.abort_active_run();
            layout_keys.composer.set_status_notice("interrupting…");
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

    MountedTui { layout, bridge }
}

fn trigger_clipboard_paste(app: &App, layout: WorkspaceLayout) {
    app.read_clipboard_as(
        &["image/png", "image/jpeg", "image/webp", "image/gif", "text/plain"],
        move |_cx, outcome| match outcome {
            ClipboardOutcome::Read { mime_type, data } => {
                if mime_type.starts_with("image/") {
                    match layout.composer.attach_image_bytes(&mime_type, &data) {
                        Ok(_) => {}
                        Err(err) => layout
                            .composer
                            .set_status_notice(&format!("image paste failed: {err}")),
                    }
                } else if let Ok(text) = String::from_utf8(data) {
                    if !text.is_empty() {
                        layout.composer.input.insert(&text);
                    }
                }
            }
            ClipboardOutcome::Empty => {
                layout.composer.set_status_notice("clipboard empty");
            }
            ClipboardOutcome::Unsupported => {
                layout
                    .composer
                    .set_status_notice("clipboard unavailable (use /attach <image>)");
            }
            ClipboardOutcome::LimitExceeded => {
                layout.composer.set_status_notice("clipboard item too large");
            }
            _ => {}
        },
    );
}

fn handle_slash_command(
    cx: &mut Cx<'_>,
    raw: &str,
    layout: &WorkspaceLayout,
    bridge: &WorkerBridge,
    dispatch: &Rc<impl Fn(&mut Cx<'_>, UiAction)>,
) {
    let mut parts = raw.trim().splitn(2, char::is_whitespace);
    let cmd = parts.next().unwrap_or("").to_ascii_lowercase();
    let arg = parts.next().map(str::trim).unwrap_or("");

    match cmd.as_str() {
        "/new" | "/clear" => dispatch(cx, UiAction::NewSession),
        "/sessions" | "/resume" => {
            if arg.is_empty() {
                dispatch(cx, UiAction::OpenSessions);
            } else {
                bridge.abort_active_run();
                bridge.send(UiCommand::ResumeSession(arg.to_string()));
            }
        }
        "/search" => {
            if arg.is_empty() {
                dispatch(cx, UiAction::OpenSessions);
            } else {
                bridge.send(UiCommand::SearchSessions(arg.to_string()));
            }
        }
        "/rewind" | "/undo" => {
            if let Ok(turn) = arg.parse::<usize>() {
                bridge.abort_active_run();
                bridge.send(UiCommand::RestoreCheckpoint {
                    run_count: turn,
                    restore_workspace: true,
                });
            } else {
                dispatch(cx, UiAction::OpenRewind);
            }
        }
        "/fork" => {
            bridge.abort_active_run();
            bridge.send(UiCommand::ForkSession {
                target_id: (!arg.is_empty()).then(|| arg.to_string()),
                before_run_count: None,
            });
        }
        "/compact" => dispatch(cx, UiAction::CompactSession),
        "/paste" => dispatch(cx, UiAction::PasteClipboard),
        "/copy" => dispatch(cx, UiAction::CopyLastResponse),
        "/term" | "/terminal" => dispatch(cx, UiAction::ToggleTerminal),
        "/attach" => {
            if arg.is_empty() {
                layout
                    .timeline
                    .add_notice("Usage: /attach <path/to/image.png>", false);
            } else {
                match layout.composer.attach_image_file(Path::new(arg)) {
                    Ok(img) => layout
                        .composer
                        .set_status_notice(&format!("attached {}", img.short_chip())),
                    Err(err) => layout
                        .timeline
                        .add_notice(&format!("Failed to attach image: {err}"), true),
                }
            }
        }
        "/model" | "/models" => {
            if arg.is_empty() {
                dispatch(cx, UiAction::OpenModels);
            } else {
                bridge.send(UiCommand::SetModel {
                    model_id: arg.to_string(),
                    base_url: None,
                    context_window: None,
                    edit_tool: None,
                });
            }
        }
        "/mode" => {
            if let Some(mode) = VibeMode::parse(arg) {
                bridge.send(UiCommand::SetMode(mode));
            } else if arg.is_empty() {
                dispatch(cx, UiAction::CycleMode);
            } else {
                layout.timeline.add_notice(
                    "Unknown mode. Use: /mode vibe | plan | safe | auto",
                    false,
                );
            }
        }
        "/sidebar" => dispatch(cx, UiAction::ToggleSidebar),
        "/think" | "/thinking" => dispatch(cx, UiAction::ToggleThinking),
        "/help" => {
            layout.timeline.add_notice(
                "Commands: /mode, /model, /rewind, /fork [name], /search <q>, /compact, /term, /copy, /paste, /attach <img.png>, /sessions, /new, /sidebar, /quit",
                false,
            );
        }
        "/quit" | "/exit" => dispatch(cx, UiAction::Quit),
        _ => {
            layout.timeline.add_notice(
                &format!("Unknown slash command `{cmd}`. Type /help or press Ctrl+P."),
                false,
            );
        }
    }
}

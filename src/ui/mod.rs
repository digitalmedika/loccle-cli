pub mod keymap;
pub mod layout;
pub mod theme;
pub mod widgets;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use loccle::AgentModel;
use opentui::prelude::*;

use crate::agent::bridge::{EventCoalescer, UiCommand, UiDrainSignal, WorkerBridge};
use crate::agent::controller::SessionController;
use crate::config::AppConfig;
use crate::modes::VibeMode;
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
        move |cx: &mut Cx<'_>, text: String| {
            let Some(layout) = layout_slot.borrow().clone() else {
                return;
            };
            if text.starts_with('/') {
                handle_slash_command(cx, &text, &layout, &bridge, &dispatch);
                return;
            }
            if layout.is_running() {
                // Live Vibe Steering: send immediately into active agent run!
                if bridge.steer_active_run(text.clone()) {
                    layout.composer.set_status_notice("steering queued");
                }
            } else {
                bridge.send(UiCommand::SubmitPrompt(text));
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
            }
            if let Some(layout) = layout_slot.borrow().as_ref() {
                if !layout.modal.is_open() {
                    layout.composer.focus();
                }
            }
        }
    };

    let layout = WorkspaceLayout::mount(app, &theme, config, on_submit, on_modal_result);
    *layout_slot.borrow_mut() = Some(layout.clone());

    // Drain coalesced worker events onto the UI thread.
    let layout_drain = layout.clone();
    let coalescer_drain = coalescer.clone();
    app.on_message(move |_cx, _: &UiDrainSignal| {
        for event in coalescer_drain.drain() {
            layout_drain.apply_event(event);
        }
    });

    // Layered OpenCode keymap (<leader> Ctrl+X, Ctrl+P palette, Ctrl+B sidebar).
    let composer_for_leader = layout.composer.clone();
    let keymap = Rc::new(AppKeymap::new(app, move |active| {
        composer_for_leader.set_leader_active(active);
    }));

    // Capture-phase key routing: Modal -> Permission/Question Dock -> Keymap -> Tab Mode / Esc Abort.
    let layout_keys = layout.clone();
    let bridge_keys = bridge.clone();
    let keymap_keys = keymap.clone();
    let dispatch_keys = dispatch_action.clone();
    app.on_key_capture(move |cx, key| {
        // 1. Modal overlay takes priority.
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

        // 2. Permission / AskQuestion dock takes priority over composer.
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

        // 3. OpenCode layered keymap (Ctrl+P, Ctrl+B, <leader> Ctrl+X chords).
        let (handled, actions) = keymap_keys.handle_key(key);
        if handled {
            for action in actions {
                dispatch_keys(cx, action);
            }
            cx.stop_propagation();
            cx.prevent_default();
            return;
        }

        // 4. Tab / Shift+Tab switches OpenCode mode (VIBE / PLAN / SAFE / AUTO).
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

        // 5. Esc interrupts active agent run immediately.
        if key.matches("escape") && layout_keys.is_running() {
            bridge_keys.abort_active_run();
            layout_keys.composer.set_status_notice("interrupting…");
            cx.stop_propagation();
            cx.prevent_default();
        }
    });

    if let Some(prompt) = initial_prompt {
        bridge.send(UiCommand::SubmitPrompt(prompt));
    }

    MountedTui { layout, bridge }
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
                "Commands: /mode [vibe|plan|safe|auto], /model [id], /sessions, /new, /sidebar, /thinking, /quit • Keys: Tab (mode), Ctrl+P (palette), Ctrl+X (leader), Esc (stop)",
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

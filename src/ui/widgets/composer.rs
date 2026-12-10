use std::cell::RefCell;
use std::rc::Rc;

use opentui::prelude::*;

use crate::modes::VibeMode;
use crate::ui::theme::OpenCodeTheme;

const SPINNER_FRAMES: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

/// OpenCode-style multi-line prompt composer with mode-colored border, live status spinner,
/// and subtle bottom keybinding hints.
#[derive(Clone)]
pub struct ComposerWidget {
    pub root: View,
    pub box_view: View,
    pub input: Textarea,
    mode_badge: Text,
    model_label: Text,
    status_text: Text,
    hints_text: Text,
    leader_badge: Text,
    theme: OpenCodeTheme,
    spinner_handle: Rc<RefCell<Option<AnimationTick>>>,
    is_running: Rc<RefCell<bool>>,
}

impl ComposerWidget {
    pub fn new(
        app: &App,
        theme: &OpenCodeTheme,
        initial_mode: VibeMode,
        initial_model: &str,
        on_submit: impl Fn(&mut Cx<'_>, String) + 'static,
    ) -> Self {
        let input = Textarea::new(app)
            .height(3)
            .wrap(WrapMode::Word)
            .placeholder("Ask anything or describe what to build... (Enter send/steer, Shift+Enter newline)")
            .placeholder_color(theme.muted)
            .colors(theme.fg, theme.surface)
            .focused_colors(theme.fg, theme.surface_elevated)
            .bind("return", EditorAction::Submit)
            .bind("shift+return", EditorAction::Newline)
            .bind("alt+return", EditorAction::Newline)
            .bind("ctrl+j", EditorAction::Newline);

        let input_for_submit = input.clone();
        input.on_submit(move |cx, text| {
            let trimmed = text.trim().to_string();
            if !trimmed.is_empty() {
                input_for_submit.set_text("");
                on_submit(cx, trimmed);
            }
        });

        let mode_badge = Text::new(app, format!(" {} ", initial_mode.label()))
            .fg(Color::hex(0x0f1117))
            .bg(theme.mode_color(initial_mode))
            .bold();

        let model_label = Text::new(app, initial_model).fg(theme.muted);
        let status_text = Text::new(app, "ready").fg(theme.muted);

        let meta_left = View::new(app)
            .row()
            .gap(1)
            .align_items(Align::Center)
            .child(&mode_badge)
            .child(&model_label);

        let meta_row = View::new(app)
            .row()
            .justify(Justify::SpaceBetween)
            .align_items(Align::Center)
            .margin_edge(Edge::Top, 0)
            .child(&meta_left)
            .child(&status_text);

        let box_view = View::new(app)
            .column()
            .border(BorderStyle::Rounded)
            .border_color(theme.mode_color(initial_mode))
            .bg(theme.surface)
            .padding_x(1)
            .child(&input)
            .child(&meta_row);

        let hints_text = Text::new(
            app,
            "tab mode • enter send/steer • shift+enter newline • ctrl+p commands • ctrl+x b sidebar",
        )
        .fg(theme.muted);

        let leader_badge = Text::new(app, "").fg(theme.warning).bold();

        let footer_row = View::new(app)
            .row()
            .justify(Justify::SpaceBetween)
            .padding_x(1)
            .child(&hints_text)
            .child(&leader_badge);

        let root = View::new(app)
            .column()
            .padding_x(1)
            .bg(theme.bg)
            .child(&box_view)
            .child(&footer_row);

        Self {
            root,
            box_view,
            input,
            mode_badge,
            model_label,
            status_text,
            hints_text,
            leader_badge,
            theme: theme.clone(),
            spinner_handle: Rc::new(RefCell::new(None)),
            is_running: Rc::new(RefCell::new(false)),
        }
    }

    pub fn focus(&self) {
        self.input.focus();
    }

    pub fn set_mode(&self, mode: VibeMode) {
        let accent = self.theme.mode_color(mode);
        self.box_view.border_color(accent);
        self.mode_badge
            .set_text(format!(" {} ", mode.label()))
            .bg(accent);
    }

    pub fn set_model(&self, model_id: &str) {
        self.model_label.set_text(model_id);
    }

    pub fn set_leader_active(&self, active: bool) {
        if active {
            self.leader_badge
                .set_text("LEADER (n:new l:sessions m:model b:sidebar t:think q:quit)");
        } else {
            self.leader_badge.set_text("");
        }
    }

    pub fn set_status_notice(&self, notice: &str) {
        if !*self.is_running.borrow() {
            self.status_text.set_text(notice).fg(self.theme.warning);
        }
    }

    pub fn set_running(&self, running: bool) {
        *self.is_running.borrow_mut() = running;
        if running {
            if self.spinner_handle.borrow().is_none() {
                let mut frame_idx = 0usize;
                let status = self.status_text.clone();
                let accent = self.theme.accent_vibe;
                status
                    .set_text(format!("{} running • esc stop • enter steer", SPINNER_FRAMES[0]))
                    .fg(accent);
                let handle = status.on_animation_tick(12.5, {
                    let status = status.clone();
                    move |_cx, tick: Tick| {
                        frame_idx = (frame_idx + tick.ticks as usize) % SPINNER_FRAMES.len();
                        status.set_text(format!(
                            "{} running • esc stop • enter steer",
                            SPINNER_FRAMES[frame_idx]
                        ));
                    }
                });
                *self.spinner_handle.borrow_mut() = Some(handle);
            }
        } else {
            // Dropping the AnimationHandle stops the animation clock completely (0 idle frames!).
            let _ = self.spinner_handle.borrow_mut().take();
            self.status_text.set_text("ready").fg(self.theme.muted);
        }
    }

    pub fn set_hints(&self, text: &str) {
        self.hints_text.set_text(text);
    }
}

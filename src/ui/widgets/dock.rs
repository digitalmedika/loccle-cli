use std::cell::RefCell;
use std::rc::Rc;

use opentui::prelude::*;

use crate::agent::bridge::{
    ApprovalDecision, PendingApproval, PendingQuestion, QuestionDecision,
};
use crate::ui::theme::OpenCodeTheme;
use crate::ui::widgets::tool_card::render_diffs_into;

#[derive(Clone)]
enum DockState {
    Idle,
    Approval {
        pending: PendingApproval,
        rejecting: bool,
    },
    Question {
        pending: PendingQuestion,
        custom_mode: bool,
    },
}

/// Interactive dock rendered directly above the composer (OpenCode style) for:
/// 1. Tool Approval (`request_tool_approval` — with inline Diff / command preview & [y]/[a]/[n])
/// 2. Clarification Questions (`ask_question` — Select 2–5 options + custom answer input)
#[derive(Clone)]
pub struct InteractionDock {
    pub root: View,
    app: App,
    theme: OpenCodeTheme,
    state: Rc<RefCell<DockState>>,
    reject_input: Input,
    question_select: Select,
    question_custom_input: Input,
    body_container: View,
    title_text: Text,
    actions_text: Text,
}

impl InteractionDock {
    pub fn new(app: &App, theme: &OpenCodeTheme) -> Self {
        let title_text = Text::new(app, "").fg(theme.warning).bold();
        let body_container = View::new(app).column().gap(1);
        let actions_text = Text::new(app, "").fg(theme.muted);

        let reject_input = Input::new(app)
            .placeholder("Optional rejection reason (Enter to reject, Esc to cancel)...")
            .placeholder_color(theme.muted)
            .colors(theme.fg, theme.surface_elevated)
            .focused_colors(theme.fg, theme.surface_elevated)
            .visible(false);

        let question_select = Select::new(app)
            .height(6)
            .show_description(false)
            .show_indicator(true)
            .wrap_selection(true)
            .colors(theme.fg, theme.surface)
            .selected_colors(Color::hex(0x0f1117), theme.accent_vibe)
            .visible(false);

        let question_custom_input = Input::new(app)
            .placeholder("Type your custom answer and press Enter...")
            .placeholder_color(theme.muted)
            .colors(theme.fg, theme.surface_elevated)
            .focused_colors(theme.fg, theme.surface_elevated)
            .visible(false);

        let root = View::new(app)
            .column()
            .margin_x(1)
            .border(BorderStyle::Heavy)
            .border_color(theme.warning)
            .bg(theme.surface)
            .padding_x(1)
            .gap(1)
            .visible(false)
            .child(&title_text)
            .child(&body_container)
            .child(&question_select)
            .child(&question_custom_input)
            .child(&reject_input)
            .child(&actions_text);

        let state = Rc::new(RefCell::new(DockState::Idle));

        let dock = Self {
            root,
            app: app.clone(),
            theme: theme.clone(),
            state,
            reject_input,
            question_select,
            question_custom_input,
            body_container,
            title_text,
            actions_text,
        };

        // Wire reject input submission.
        let dock_reject = dock.clone();
        dock.reject_input.on_submit(move |_cx, reason| {
            dock_reject.resolve_approval(ApprovalDecision::Reject(reason.trim().to_string()));
        });

        // Wire question select option pick.
        let dock_qsel = dock.clone();
        dock.question_select.on_select(move |_cx, idx, opt| {
            let is_custom = {
                let st = dock_qsel.state.borrow();
                matches!(&*st, DockState::Question { pending, .. } if idx == pending.options.len())
            };
            if is_custom {
                dock_qsel.enter_custom_question_mode();
            } else {
                dock_qsel.resolve_question(QuestionDecision::Answer(opt.name.clone()));
            }
        });

        // Wire custom question input submission.
        let dock_qcustom = dock.clone();
        dock.question_custom_input.on_submit(move |_cx, answer| {
            let trimmed = answer.trim().to_string();
            if trimmed.is_empty() {
                dock_qcustom.resolve_question(QuestionDecision::Dismissed);
            } else {
                dock_qcustom.resolve_question(QuestionDecision::Answer(trimmed));
            }
        });

        dock
    }

    pub fn is_active(&self) -> bool {
        !matches!(*self.state.borrow(), DockState::Idle)
    }

    pub fn show_approval(&self, pending: PendingApproval) {
        self.body_container.clear();
        self.question_select.visible(false);
        self.question_custom_input.visible(false);
        self.reject_input.set_value("").visible(false);

        self.root.border_color(self.theme.warning);
        self.title_text
            .set_text(format!(
                "Permission Required: {} — {}",
                pending.tool_name, pending.summary
            ))
            .fg(self.theme.warning);

        if !pending.diffs.is_empty() {
            render_diffs_into(&self.app, &self.theme, &self.body_container, &pending.diffs);
        } else if !pending.commands.is_empty() {
            for cmd in &pending.commands {
                self.body_container.add(
                    &Text::new(&self.app, format!("$ {cmd}"))
                        .fg(self.theme.fg)
                        .bold(),
                );
            }
        } else {
            let preview = pending.raw_input.lines().take(8).collect::<Vec<_>>().join("\n");
            self.body_container
                .add(&Text::new(&self.app, preview).fg(self.theme.muted));
        }

        let allow_label = pending
            .allow_key
            .strip_prefix("cmd:")
            .map(|p| format!("`{p}*`"))
            .unwrap_or_else(|| pending.allow_key.clone());

        self.actions_text.set_text(format!(
            "[Enter/y] Allow once   [a] Always allow {allow_label} in session   [n] Reject with reason   [Esc] Reject"
        ));

        *self.state.borrow_mut() = DockState::Approval {
            pending,
            rejecting: false,
        };
        self.root.visible(true);
    }

    pub fn show_question(&self, pending: PendingQuestion) {
        self.body_container.clear();
        self.reject_input.visible(false);
        self.question_custom_input.set_value("").visible(false);

        self.root.border_color(self.theme.accent_plan);
        self.title_text
            .set_text("Clarification Needed")
            .fg(self.theme.accent_plan);
        self.body_container.add(
            &Text::new(&self.app, pending.question.as_str())
                .fg(self.theme.fg)
                .wrap(WrapMode::Word),
        );

        let mut opts: Vec<SelectOption> = pending
            .options
            .iter()
            .map(|o| SelectOption::new(o.clone(), ""))
            .collect();
        opts.push(SelectOption::new("Other (type custom answer)...", ""));

        let height = (opts.len() as u32).clamp(2, 7);
        self.question_select
            .height(height)
            .options(opts)
            .select(0)
            .visible(true);

        self.actions_text
            .set_text("[Up/Down] Choose option   [Enter] Submit   [Esc] Dismiss");

        *self.state.borrow_mut() = DockState::Question {
            pending,
            custom_mode: false,
        };
        self.root.visible(true);
        self.question_select.focus();
    }

    /// Intercept keys while the dock is active. Returns `true` if key was consumed.
    pub fn handle_key_capture(&self, key: &KeyEvent) -> bool {
        let snapshot = self.state.borrow().clone();
        match snapshot {
            DockState::Idle => false,
            DockState::Approval { pending, rejecting } => {
                if rejecting {
                    if key.matches("escape") {
                        self.resolve_approval(ApprovalDecision::Reject(String::new()));
                        return true;
                    }
                    // Let the focused `reject_input` handle typing & Enter.
                    return false;
                }
                if key.matches("return") || key.matches("y") {
                    self.resolve_approval(ApprovalDecision::AllowOnce);
                    true
                } else if key.matches("a") {
                    self.resolve_approval(ApprovalDecision::AlwaysAllowSession(
                        pending.allow_key.clone(),
                    ));
                    true
                } else if key.matches("n") {
                    if let DockState::Approval { rejecting, .. } = &mut *self.state.borrow_mut() {
                        *rejecting = true;
                    }
                    self.reject_input.visible(true);
                    self.reject_input.focus();
                    true
                } else if key.matches("escape") {
                    self.resolve_approval(ApprovalDecision::Reject(String::new()));
                    true
                } else {
                    true
                }
            }
            DockState::Question { custom_mode, .. } => {
                if key.matches("escape") {
                    if custom_mode {
                        if let DockState::Question { custom_mode, .. } = &mut *self.state.borrow_mut()
                        {
                            *custom_mode = false;
                        }
                        self.question_custom_input.visible(false);
                        self.question_select.visible(true);
                        self.question_select.focus();
                    } else {
                        self.resolve_question(QuestionDecision::Dismissed);
                    }
                    true
                } else {
                    false
                }
            }
        }
    }

    pub fn dismiss_if_active(&self) {
        let prev = std::mem::replace(&mut *self.state.borrow_mut(), DockState::Idle);
        match prev {
            DockState::Idle => {}
            DockState::Approval { pending, .. } => {
                pending.respond(ApprovalDecision::Reject("Aborted by user".into()));
                self.hide();
            }
            DockState::Question { pending, .. } => {
                pending.respond(QuestionDecision::Dismissed);
                self.hide();
            }
        }
    }

    fn enter_custom_question_mode(&self) {
        if let DockState::Question { custom_mode, .. } = &mut *self.state.borrow_mut() {
            *custom_mode = true;
        }
        self.question_select.visible(false);
        self.question_custom_input.visible(true);
        self.question_custom_input.focus();
    }

    fn resolve_approval(&self, decision: ApprovalDecision) {
        let prev = std::mem::replace(&mut *self.state.borrow_mut(), DockState::Idle);
        self.hide();
        if let DockState::Approval { pending, .. } = prev {
            pending.respond(decision);
        }
    }

    fn resolve_question(&self, decision: QuestionDecision) {
        let prev = std::mem::replace(&mut *self.state.borrow_mut(), DockState::Idle);
        self.hide();
        if let DockState::Question { pending, .. } = prev {
            pending.respond(decision);
        }
    }

    fn hide(&self) {
        self.root.visible(false);
        self.reject_input.visible(false);
        self.question_select.visible(false);
        self.question_custom_input.visible(false);
        self.body_container.clear();
    }
}

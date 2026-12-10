use std::cell::RefCell;
use std::rc::Rc;

use opentui::prelude::*;

use crate::agent::bridge::SessionSummary;
use crate::config::ModelPreset;
use crate::ui::keymap::{PaletteCommand, UiAction, palette_commands};
use crate::ui::theme::OpenCodeTheme;
use crate::ui::widgets::header::format_compact_tokens;

#[derive(Debug, Clone)]
pub enum ModalResult {
    Action(UiAction),
    SelectModel(ModelPreset),
    ResumeSession(String),
}

#[derive(Clone)]
enum ActiveModalKind {
    None,
    CommandPalette {
        all: Vec<PaletteCommand>,
        filtered: Vec<PaletteCommand>,
    },
    ModelPicker {
        all: Vec<ModelPreset>,
        filtered: Vec<ModelPreset>,
    },
    SessionPicker {
        all: Vec<SessionSummary>,
        filtered: Vec<SessionSummary>,
    },
}

/// OpenCode-style centered modal overlay for Command Palette (`Ctrl+P`),
/// Model Switcher (`Ctrl+X m`), and Session Picker (`Ctrl+X l`).
#[derive(Clone)]
pub struct ModalOverlay {
    pub backdrop: View,
    title_text: Text,
    filter_input: Input,
    select: Select,
    hint_text: Text,
    kind: Rc<RefCell<ActiveModalKind>>,
    on_result: Rc<dyn Fn(&mut Cx<'_>, ModalResult)>,
}

impl ModalOverlay {
    pub fn new(
        app: &App,
        theme: &OpenCodeTheme,
        on_result: impl Fn(&mut Cx<'_>, ModalResult) + 'static,
    ) -> Self {
        let title_text = Text::new(app, "Commands").fg(theme.fg).bold();

        let filter_input = Input::new(app)
            .placeholder("Search...")
            .placeholder_color(theme.muted)
            .colors(theme.fg, theme.surface_elevated)
            .focused_colors(theme.fg, theme.surface_elevated);

        let select = Select::new(app)
            .height(10)
            .show_description(true)
            .show_indicator(true)
            .wrap_selection(true)
            .colors(theme.fg, theme.surface)
            .selected_colors(Color::hex(0x0f1117), theme.accent_vibe)
            .description_colors(theme.muted, Color::hex(0x0f1117));

        let hint_text =
            Text::new(app, "↑/↓ navigate • Enter select • Esc close").fg(theme.muted);

        let dialog = View::new(app)
            .column()
            .width(Length::percent(70.0))
            .max_width(82)
            .border(BorderStyle::Rounded)
            .border_color(theme.accent_vibe)
            .bg(theme.surface)
            .padding(1)
            .gap(1)
            .child(&title_text)
            .child(&filter_input)
            .child(&select)
            .child(&hint_text);

        let backdrop = View::new(app)
            .column()
            .absolute()
            .position(Edge::Top, 0)
            .position(Edge::Left, 0)
            .width(Length::percent(100.0))
            .height(Length::percent(100.0))
            .justify(Justify::Center)
            .align_items(Align::Center)
            .visible(false)
            .child(&dialog);

        let kind = Rc::new(RefCell::new(ActiveModalKind::None));
        let on_result: Rc<dyn Fn(&mut Cx<'_>, ModalResult)> = Rc::new(on_result);

        let modal = Self {
            backdrop,
            title_text,
            filter_input,
            select,
            hint_text,
            kind,
            on_result,
        };

        // Live filtering as user types in filter_input.
        let m_filter = modal.clone();
        modal.filter_input.on_change(move |_cx, query| {
            m_filter.apply_filter(query);
        });

        // Pressing Enter in filter_input activates the currently selected option.
        let m_submit = modal.clone();
        modal.filter_input.on_submit(move |cx, _| {
            m_submit.confirm_selected(cx);
        });

        // Clicking / pressing Enter on Select activates it.
        let m_sel = modal.clone();
        modal.select.on_select(move |cx, idx, _| {
            m_sel.select.select(idx);
            m_sel.confirm_selected(cx);
        });

        modal
    }

    pub fn is_open(&self) -> bool {
        !matches!(*self.kind.borrow(), ActiveModalKind::None)
    }

    pub fn open_command_palette(&self) {
        let all = palette_commands();
        self.title_text.set_text("Command Palette");
        self.filter_input
            .set_value("")
            .placeholder("Type a command...");
        *self.kind.borrow_mut() = ActiveModalKind::CommandPalette {
            filtered: all.clone(),
            all,
        };
        self.apply_filter("");
        self.show();
    }

    pub fn open_model_picker(&self, presets: &[ModelPreset]) {
        let all = presets.to_vec();
        self.title_text.set_text("Select Model");
        self.filter_input
            .set_value("")
            .placeholder("Filter models...");
        *self.kind.borrow_mut() = ActiveModalKind::ModelPicker {
            filtered: all.clone(),
            all,
        };
        self.apply_filter("");
        self.show();
    }

    pub fn open_session_picker(&self, sessions: &[SessionSummary]) {
        let all = sessions.to_vec();
        self.title_text.set_text("Switch / Resume Session");
        self.filter_input
            .set_value("")
            .placeholder("Filter sessions by title or ID...");
        *self.kind.borrow_mut() = ActiveModalKind::SessionPicker {
            filtered: all.clone(),
            all,
        };
        self.apply_filter("");
        self.show();
    }

    pub fn close(&self) {
        *self.kind.borrow_mut() = ActiveModalKind::None;
        self.backdrop.visible(false);
    }

    /// Capture navigation keys while modal is open. Returns `true` if handled.
    pub fn handle_key_capture(&self, cx: &mut Cx<'_>, key: &KeyEvent) -> bool {
        if !self.is_open() {
            return false;
        }
        if key.matches("escape") {
            self.close();
            return true;
        }
        if key.matches("down") || key.matches("ctrl+n") {
            self.select.perform(SelectAction::MoveDown);
            return true;
        }
        if key.matches("up") || key.matches("ctrl+p") {
            self.select.perform(SelectAction::MoveUp);
            return true;
        }
        if key.matches("return") {
            self.confirm_selected(cx);
            return true;
        }
        false
    }

    fn show(&self) {
        self.backdrop.visible(true);
        self.filter_input.focus();
    }

    fn apply_filter(&self, query: &str) {
        let q = query.trim().to_ascii_lowercase();
        let mut guard = self.kind.borrow_mut();
        match &mut *guard {
            ActiveModalKind::None => {}
            ActiveModalKind::CommandPalette { all, filtered } => {
                *filtered = all
                    .iter()
                    .filter(|c| {
                        q.is_empty()
                            || c.title.to_ascii_lowercase().contains(&q)
                            || c.category.to_ascii_lowercase().contains(&q)
                            || c.shortcut.to_ascii_lowercase().contains(&q)
                    })
                    .cloned()
                    .collect();
                let opts: Vec<SelectOption> = filtered
                    .iter()
                    .map(|c| {
                        SelectOption::new(
                            format!("[{}] {}", c.category, c.title),
                            format!("Shortcut: {}", c.shortcut),
                        )
                    })
                    .collect();
                self.select.options(opts).select(0);
            }
            ActiveModalKind::ModelPicker { all, filtered } => {
                *filtered = all
                    .iter()
                    .filter(|m| {
                        q.is_empty()
                            || m.name.to_ascii_lowercase().contains(&q)
                            || m.model_id.to_ascii_lowercase().contains(&q)
                    })
                    .cloned()
                    .collect();
                let opts: Vec<SelectOption> = filtered
                    .iter()
                    .map(|m| {
                        let cw = m
                            .context_window
                            .map(format_compact_tokens)
                            .unwrap_or_else(|| "128k".into());
                        SelectOption::new(
                            m.name.clone(),
                            format!("id: {} • context: {cw}", m.model_id),
                        )
                    })
                    .collect();
                self.select.options(opts).select(0);
            }
            ActiveModalKind::SessionPicker { all, filtered } => {
                *filtered = all
                    .iter()
                    .filter(|s| {
                        q.is_empty()
                            || s.title.to_ascii_lowercase().contains(&q)
                            || s.session_id.to_ascii_lowercase().contains(&q)
                    })
                    .cloned()
                    .collect();
                let opts: Vec<SelectOption> = filtered
                    .iter()
                    .map(|s| {
                        SelectOption::new(
                            s.title.clone(),
                            format!(
                                "#{} • {} msgs • {} tokens • {}",
                                s.session_id,
                                s.message_count,
                                format_compact_tokens(s.total_tokens),
                                s.model.as_deref().unwrap_or("-")
                            ),
                        )
                    })
                    .collect();
                self.select.options(opts).select(0);
            }
        }
        let _ = &self.hint_text;
    }

    fn confirm_selected(&self, cx: &mut Cx<'_>) {
        let idx = self.select.selected();
        let chosen = {
            let guard = self.kind.borrow();
            match &*guard {
                ActiveModalKind::None => None,
                ActiveModalKind::CommandPalette { filtered, .. } => {
                    filtered.get(idx).map(|c| ModalResult::Action(c.action))
                }
                ActiveModalKind::ModelPicker { filtered, .. } => {
                    filtered.get(idx).cloned().map(ModalResult::SelectModel)
                }
                ActiveModalKind::SessionPicker { filtered, .. } => filtered
                    .get(idx)
                    .map(|s| ModalResult::ResumeSession(s.session_id.clone())),
            }
        };
        self.close();
        if let Some(res) = chosen {
            (self.on_result)(cx, res);
        }
    }
}

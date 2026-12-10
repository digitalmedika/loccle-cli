use std::cell::RefCell;
use std::rc::Rc;

use opentui::prelude::*;

use crate::agent::bridge::{CheckpointSummary, SessionSearchResult, SessionSummary};
use crate::config::ModelPreset;
use crate::ui::keymap::{PaletteCommand, UiAction, palette_commands};
use crate::ui::theme::OpenCodeTheme;
use crate::ui::widgets::header::format_compact_tokens;

#[derive(Debug, Clone)]
pub enum ModalResult {
    Action(UiAction),
    SelectModel(ModelPreset),
    ResumeSession(String),
    RestoreCheckpoint {
        run_count: usize,
        restore_workspace: bool,
    },
}

#[derive(Debug, Clone)]
struct RewindOption {
    run_count: usize,
    restore_workspace: bool,
    label: String,
    desc: String,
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
        filtered_ids: Vec<String>,
        search_hits: Vec<SessionSearchResult>,
        using_bm25: bool,
    },
    RewindPicker {
        all: Vec<RewindOption>,
        filtered: Vec<RewindOption>,
    },
}

/// OpenCode-style centered modal overlay for:
/// - Command Palette (`Ctrl+P`)
/// - Model Switcher (`Ctrl+X m`)
/// - Session Switcher & BM25 Full-Text Search (`Ctrl+X l` / `/search`)
/// - Git Checkpoint Rewind (`Ctrl+X u` / `/rewind`)
#[derive(Clone)]
pub struct ModalOverlay {
    pub backdrop: View,
    title_text: Text,
    filter_input: Input,
    select: Select,
    hint_text: Text,
    kind: Rc<RefCell<ActiveModalKind>>,
    on_result: Rc<dyn Fn(&mut Cx<'_>, ModalResult)>,
    on_session_search: Rc<dyn Fn(String)>,
}

impl ModalOverlay {
    pub fn new(
        app: &App,
        theme: &OpenCodeTheme,
        on_result: impl Fn(&mut Cx<'_>, ModalResult) + 'static,
        on_session_search: impl Fn(String) + 'static,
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
            .width(Length::percent(74.0))
            .max_width(88)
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
        let on_session_search: Rc<dyn Fn(String)> = Rc::new(on_session_search);

        let modal = Self {
            backdrop,
            title_text,
            filter_input,
            select,
            hint_text,
            kind,
            on_result,
            on_session_search,
        };

        let m_filter = modal.clone();
        modal.filter_input.on_change(move |_cx, query| {
            m_filter.apply_filter(query);
        });

        let m_submit = modal.clone();
        modal.filter_input.on_submit(move |cx, _| {
            m_submit.confirm_selected(cx);
        });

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
        self.title_text.set_text("Sessions (type to BM25 search across history)");
        self.filter_input
            .set_value("")
            .placeholder("Search messages (BM25) or pick a recent session...");
        *self.kind.borrow_mut() = ActiveModalKind::SessionPicker {
            filtered_ids: all.iter().map(|s| s.session_id.clone()).collect(),
            all,
            search_hits: Vec::new(),
            using_bm25: false,
        };
        self.render_session_options("");
        self.show();
    }

    pub fn open_session_search_results(&self, query: &str, hits: &[SessionSearchResult]) {
        let already_session_picker = matches!(*self.kind.borrow(), ActiveModalKind::SessionPicker { .. });
        if !already_session_picker {
            self.title_text
                .set_text(format!("BM25 Search Results: \"{query}\""));
            self.filter_input
                .set_value(query)
                .placeholder("Search messages (BM25)...");
            *self.kind.borrow_mut() = ActiveModalKind::SessionPicker {
                all: Vec::new(),
                filtered_ids: hits.iter().map(|h| h.session_id.clone()).collect(),
                search_hits: hits.to_vec(),
                using_bm25: true,
            };
            self.render_bm25_options(hits);
            self.show();
            return;
        }

        {
            let mut guard = self.kind.borrow_mut();
            if let ActiveModalKind::SessionPicker {
                filtered_ids,
                search_hits,
                using_bm25,
                ..
            } = &mut *guard
            {
                *search_hits = hits.to_vec();
                *filtered_ids = hits.iter().map(|h| h.session_id.clone()).collect();
                *using_bm25 = true;
            }
        }
        self.title_text
            .set_text(format!("Sessions — BM25 search: \"{query}\" ({} hits)", hits.len()));
        self.render_bm25_options(hits);
    }

    pub fn open_rewind_picker(&self, checkpoints: &[CheckpointSummary]) {
        self.title_text
            .set_text("Rewind to Checkpoint (Time-Travel Restore)");
        self.filter_input
            .set_value("")
            .placeholder("Filter checkpoints by turn or prompt...");

        let mut all = Vec::new();
        for ckpt in checkpoints {
            all.push(RewindOption {
                run_count: ckpt.run_count,
                restore_workspace: true,
                label: format!(
                    "Turn #{} [Chat + Git Files] — {}",
                    ckpt.run_count, ckpt.prompt_preview
                ),
                desc: format!(
                    "Restore workspace worktree & trim chat to turn #{} ({} {})",
                    ckpt.run_count, ckpt.kind, ckpt.git_ref
                ),
            });
            all.push(RewindOption {
                run_count: ckpt.run_count,
                restore_workspace: false,
                label: format!(
                    "Turn #{} [Chat Only] — {}",
                    ckpt.run_count, ckpt.prompt_preview
                ),
                desc: format!(
                    "Trim chat transcript to turn #{} without changing files ({})",
                    ckpt.run_count, ckpt.git_ref
                ),
            });
        }

        *self.kind.borrow_mut() = ActiveModalKind::RewindPicker {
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

    fn render_bm25_options(&self, hits: &[SessionSearchResult]) {
        if hits.is_empty() {
            self.select
                .options([SelectOption::new("No matching messages found", "")])
                .select(0);
            return;
        }
        let opts: Vec<SelectOption> = hits
            .iter()
            .map(|h| {
                SelectOption::new(
                    format!("{} (#{} • {})", h.title, h.session_id, h.role),
                    h.snippet.clone(),
                )
            })
            .collect();
        self.select.options(opts).select(0);
    }

    fn render_session_options(&self, query: &str) {
        let q = query.trim().to_ascii_lowercase();
        let mut guard = self.kind.borrow_mut();
        if let ActiveModalKind::SessionPicker {
            all,
            filtered_ids,
            using_bm25,
            ..
        } = &mut *guard
        {
            *using_bm25 = false;
            let matched: Vec<&SessionSummary> = all
                .iter()
                .filter(|s| {
                    q.is_empty()
                        || s.title.to_ascii_lowercase().contains(&q)
                        || s.session_id.to_ascii_lowercase().contains(&q)
                })
                .collect();
            *filtered_ids = matched.iter().map(|s| s.session_id.clone()).collect();
            let opts: Vec<SelectOption> = matched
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

    fn apply_filter(&self, query: &str) {
        let q = query.trim().to_ascii_lowercase();
        let is_session_picker = matches!(*self.kind.borrow(), ActiveModalKind::SessionPicker { .. });
        if is_session_picker {
            if q.is_empty() {
                self.title_text
                    .set_text("Sessions (type to BM25 search across history)");
                self.render_session_options("");
            } else {
                // Trigger async BM25 full-text search via SessionController.
                (self.on_session_search)(query.trim().to_string());
            }
            return;
        }

        let mut guard = self.kind.borrow_mut();
        match &mut *guard {
            ActiveModalKind::None | ActiveModalKind::SessionPicker { .. } => {}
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
            ActiveModalKind::RewindPicker { all, filtered } => {
                *filtered = all
                    .iter()
                    .filter(|opt| {
                        q.is_empty()
                            || opt.label.to_ascii_lowercase().contains(&q)
                            || opt.desc.to_ascii_lowercase().contains(&q)
                    })
                    .cloned()
                    .collect();
                let opts: Vec<SelectOption> = if filtered.is_empty() {
                    vec![SelectOption::new(
                        "No checkpoints recorded in this session yet",
                        "Checkpoints are created automatically before each turn inside a Git repo.",
                    )]
                } else {
                    filtered
                        .iter()
                        .map(|o| SelectOption::new(o.label.clone(), o.desc.clone()))
                        .collect()
                };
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
                ActiveModalKind::SessionPicker { filtered_ids, .. } => filtered_ids
                    .get(idx)
                    .cloned()
                    .map(ModalResult::ResumeSession),
                ActiveModalKind::RewindPicker { filtered, .. } => {
                    filtered.get(idx).map(|opt| ModalResult::RestoreCheckpoint {
                        run_count: opt.run_count,
                        restore_workspace: opt.restore_workspace,
                    })
                }
            }
        };
        self.close();
        if let Some(res) = chosen {
            (self.on_result)(cx, res);
        }
    }
}

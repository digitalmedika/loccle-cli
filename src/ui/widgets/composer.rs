use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use opentui::prelude::*;

use crate::agent::context::ImageAttachment;
use crate::modes::VibeMode;
use crate::ui::theme::OpenCodeTheme;
use crate::workspace::file_index::{FileIndex, extract_active_at_mention};

const SPINNER_FRAMES: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

#[derive(Debug, Clone)]
struct ActiveMention {
    query: String,
    matches: Vec<String>,
}

/// OpenCode-style multi-line prompt composer with:
/// - mode-colored border & live animation spinner (0 idle frames when idle)
/// - `@file` fuzzy autocomplete popup inserting atomic `Extmark` mentions
/// - multimodal clipboard/file image attachment chips (`Ctrl+V` / `/paste` / `/attach`)
#[derive(Clone)]
pub struct ComposerWidget {
    pub root: View,
    pub box_view: View,
    pub input: Textarea,
    mention_popup: View,
    mention_select: Select,
    attachments_row: View,
    mode_badge: Text,
    model_label: Text,
    status_text: Text,
    hints_text: Text,
    leader_bar: View,
    footer_row: View,
    inner_column: View,
    on_home: Rc<Cell<bool>>,
    leader_active: Rc<Cell<bool>>,
    app: App,
    cwd: PathBuf,
    theme: OpenCodeTheme,
    file_index: FileIndex,
    active_mention: Rc<RefCell<Option<ActiveMention>>>,
    attachments: Rc<RefCell<Vec<ImageAttachment>>>,
    next_attachment_id: Rc<Cell<usize>>,
    spinner_handle: Rc<RefCell<Option<AnimationTick>>>,
    is_running: Rc<RefCell<bool>>,
    suppress_change: Rc<Cell<bool>>,
}

impl ComposerWidget {
    pub fn new(
        app: &App,
        theme: &OpenCodeTheme,
        cwd: PathBuf,
        file_index: FileIndex,
        initial_mode: VibeMode,
        initial_model: &str,
        on_submit: impl Fn(&mut Cx<'_>, String, Vec<ImageAttachment>) + 'static,
    ) -> Self {
        let input = Textarea::new(app)
            .height(2)
            .wrap(WrapMode::Word)
            .placeholder("Ask anything... (@ mention files, / commands)")
            .placeholder_color(theme.muted)
            .colors(theme.fg, theme.surface)
            .focused_colors(theme.fg, theme.surface)
            .bind("return", EditorAction::Submit)
            .bind("shift+return", EditorAction::Newline)
            .bind("alt+return", EditorAction::Newline)
            .bind("ctrl+j", EditorAction::Newline);

        let mention_title = Text::new(app, "@ Mention File (↑/↓ select • Tab/Enter insert • Esc close)")
            .fg(theme.accent_vibe)
            .bold();

        let mention_select = Select::new(app)
            .height(6)
            .show_description(false)
            .show_indicator(true)
            .wrap_selection(true)
            .colors(theme.fg, theme.surface)
            .selected_colors(Color::hex(0x0f1117), theme.accent_vibe);

        let mention_popup = View::new(app)
            .column()
            .border(BorderStyle::Rounded)
            .border_color(theme.accent_vibe)
            .bg(theme.surface)
            .padding_x(1)
            .visible(false)
            .child(&mention_title)
            .child(&mention_select);

        let attachments_row = View::new(app)
            .row()
            .gap(1)
            .visible(false);

        let mode_badge = Text::new(app, format!(" {} ", initial_mode.label()))
            .fg(Color::hex(0x0f1117))
            .bg(theme.mode_color(initial_mode))
            .bold();

        let model_label = Text::new(app, initial_model)
            .fg(theme.muted)
            .height(1)
            .min_width(0)
            .shrink(1.0)
            .truncate(true);
        let status_text = Text::new(app, "ready").fg(theme.muted).shrink(0.0);

        let meta_left = View::new(app)
            .row()
            .grow(1.0)
            .basis(0)
            .min_width(0)
            .gap(1)
            .align_items(Align::Center)
            .child(&mode_badge)
            .child(&model_label);

        let meta_row = View::new(app)
            .row()
            .gap(2)
            .justify(Justify::SpaceBetween)
            .align_items(Align::Center)
            .child(&meta_left)
            .child(&status_text);

        let box_view = View::new(app)
            .column()
            .width(Length::percent(100.0))
            .border(BorderStyle::Rounded)
            .border_color(theme.mode_color(initial_mode))
            .bg(theme.surface)
            .padding_x(2)
            .padding_edge(Edge::Top, 1)
            .gap(1)
            .child(&attachments_row)
            .child(&input)
            .child(&meta_row);

        let hints_text = Text::new(
            app,
            "tab mode · @ file · ctrl+v image · ctrl+p commands · ctrl+x leader",
        )
        .fg(theme.muted)
        .height(1)
        .min_width(0)
        .shrink(1.0)
        .truncate(true);

        let leader_pill = Text::new(app, " LEADER ")
            .fg(Color::hex(0x0f1117))
            .bg(theme.warning)
            .bold()
            .shrink(0.0);

        let leader_keys = [
            ("n", "new"),
            ("l", "sessions"),
            ("m", "model"),
            ("u", "rewind"),
            ("f", "fork"),
            ("c", "compact"),
            ("y", "copy"),
            ("b", "sidebar"),
            ("t", "think"),
            ("q", "quit"),
        ];
        let mut leader_spans: Vec<Span> = Vec::new();
        for (idx, (key, label)) in leader_keys.iter().enumerate() {
            if idx > 0 {
                leader_spans.push(Span::styled(" · ", Style::new().fg(theme.border)));
            }
            leader_spans.push(Span::styled(*key, Style::new().fg(theme.fg).bold()));
            leader_spans.push(Span::styled(format!(" {label}"), Style::new().fg(theme.muted)));
        }
        let leader_items = Text::new(app, leader_spans)
            .height(1)
            .min_width(0)
            .shrink(1.0)
            .truncate(true);

        let leader_bar = View::new(app)
            .row()
            .grow(1.0)
            .basis(0)
            .min_width(0)
            .height(1)
            .gap(2)
            .align_items(Align::Center)
            .visible(false)
            .child(&leader_pill)
            .child(&leader_items);

        let footer_row = View::new(app)
            .row()
            .width(Length::percent(100.0))
            .height(1)
            .padding_x(1)
            .child(&hints_text)
            .child(&leader_bar);

        let inner_column = View::new(app)
            .column()
            .width(Length::percent(100.0))
            .child(&mention_popup)
            .child(&box_view)
            .child(&footer_row);

        let root = View::new(app)
            .column()
            .width(Length::percent(100.0))
            .align_items(Align::Center)
            .padding_x(1)
            .bg(theme.bg)
            .child(&inner_column);

        let composer = Self {
            root,
            box_view,
            input,
            mention_popup,
            mention_select,
            attachments_row,
            mode_badge,
            model_label,
            status_text,
            hints_text,
            leader_bar,
            footer_row,
            inner_column,
            on_home: Rc::new(Cell::new(false)),
            leader_active: Rc::new(Cell::new(false)),
            app: app.clone(),
            cwd,
            theme: theme.clone(),
            file_index,
            active_mention: Rc::new(RefCell::new(None)),
            attachments: Rc::new(RefCell::new(Vec::new())),
            next_attachment_id: Rc::new(Cell::new(1)),
            spinner_handle: Rc::new(RefCell::new(None)),
            is_running: Rc::new(RefCell::new(false)),
            suppress_change: Rc::new(Cell::new(false)),
        };

        // Wire live `@file` autocomplete detection on text edits.
        let c_change = composer.clone();
        composer.input.on_change(move |_cx, text| {
            if c_change.suppress_change.get() {
                return;
            }
            c_change.refresh_at_mention(text);
        });

        // Wire clicking / selecting a file in the `@file` popup.
        let c_sel = composer.clone();
        composer.mention_select.on_select(move |_cx, idx, _| {
            c_sel.mention_select.select(idx);
            c_sel.accept_selected_mention();
        });

        // Wire submission with pending image attachments.
        let c_submit = composer.clone();
        composer.input.on_submit(move |cx, text| {
            if c_submit.is_mention_popup_open() {
                c_submit.accept_selected_mention();
                return;
            }
            let trimmed = text.trim().to_string();
            let imgs = c_submit.take_attachments();
            if !trimmed.is_empty() || !imgs.is_empty() {
                c_submit.suppress_change.set(true);
                c_submit.input.clear_extmarks();
                c_submit.input.set_text("");
                c_submit.suppress_change.set(false);
                c_submit.close_mention_popup();
                let prompt = if trimmed.is_empty() {
                    "Please inspect the attached image(s).".to_string()
                } else {
                    trimmed
                };
                on_submit(cx, prompt, imgs);
            }
        });

        composer
    }

    pub fn focus(&self) {
        self.input.focus();
    }

    /// Switch composer width and footer strip between centered OpenCode Welcome Screen
    /// and full-width Active Session View without reparenting or losing focus.
    pub fn set_home_mode(&self, on_home: bool) {
        self.on_home.set(on_home);
        if on_home {
            self.inner_column
                .width(Length::percent(76.0))
                .max_width(82)
                .min_width(52);
        } else {
            self.inner_column
                .width(Length::percent(100.0))
                .max_width(Length::percent(100.0))
                .min_width(0);
        }
        self.refresh_footer();
    }

    fn refresh_footer(&self) {
        if self.leader_active.get() {
            self.hints_text.visible(false);
            self.leader_bar.visible(true);
            self.footer_row.visible(true);
        } else if self.on_home.get() {
            self.leader_bar.visible(false);
            self.hints_text.visible(false);
            self.footer_row.visible(false);
        } else {
            self.leader_bar.visible(false);
            self.hints_text.visible(true);
            self.footer_row.visible(true);
        }
    }

    pub fn is_mention_popup_open(&self) -> bool {
        self.active_mention.borrow().is_some()
    }

    /// Intercept navigation/accept/dismiss keys while the `@file` popup is visible.
    pub fn handle_mention_key(&self, key: &KeyEvent) -> bool {
        if !self.is_mention_popup_open() {
            return false;
        }
        if key.matches("escape") {
            self.close_mention_popup();
            return true;
        }
        if key.matches("down") || key.matches("ctrl+n") {
            self.mention_select.perform(SelectAction::MoveDown);
            return true;
        }
        if key.matches("up") || key.matches("ctrl+p") {
            self.mention_select.perform(SelectAction::MoveUp);
            return true;
        }
        if key.matches("tab") || key.matches("return") {
            self.accept_selected_mention();
            return true;
        }
        false
    }

    fn refresh_at_mention(&self, text: &str) {
        let cursor = self.input.cursor_offset() as usize;
        let Some((_start, _end, query)) = extract_active_at_mention(text, cursor) else {
            self.close_mention_popup();
            return;
        };

        let hits = self.file_index.search(&query, 8);
        if hits.is_empty() {
            self.close_mention_popup();
            return;
        }

        let paths: Vec<String> = hits.into_iter().map(|m| m.path).collect();
        let opts: Vec<SelectOption> = paths
            .iter()
            .map(|p| SelectOption::new(format!("@{p}"), ""))
            .collect();
        let height = (opts.len() as u32).clamp(1, 6);
        self.mention_select.height(height).options(opts).select(0);
        *self.active_mention.borrow_mut() = Some(ActiveMention {
            query,
            matches: paths,
        });
        self.mention_popup.visible(true);
    }

    /// Replace the active `@query` with `@<path>` wrapped in an atomic `Extmark`.
    pub fn accept_selected_mention(&self) -> Option<String> {
        let active = self.active_mention.borrow_mut().take()?;
        self.mention_popup.visible(false);
        let idx = self.mention_select.selected();
        let path = active.matches.get(idx)?.clone();

        self.suppress_change.set(true);
        // Remove the typed `@<query>` before cursor.
        let remove_chars = active.query.chars().count() + 1;
        for _ in 0..remove_chars {
            self.input.perform(EditorAction::Backspace);
        }

        let start = self.input.cursor_offset();
        let mention = format!("@{path}");
        self.input.insert(&mention);
        let end = self.input.cursor_offset();
        self.input.add_extmark(
            start..end,
            ExtmarkOptions::default()
                .atomic()
                .style(Style::new().fg(self.theme.accent_vibe).bold()),
        );
        self.input.insert(" ");
        self.suppress_change.set(false);
        self.input.focus();
        Some(path)
    }

    pub fn close_mention_popup(&self) {
        *self.active_mention.borrow_mut() = None;
        self.mention_popup.visible(false);
    }

    /// Attach raw image bytes (e.g. from `App::read_clipboard_as("image/png", ...)`).
    pub fn attach_image_bytes(
        &self,
        mime_type: &str,
        bytes: &[u8],
    ) -> std::io::Result<ImageAttachment> {
        let id = self.next_attachment_id.get();
        self.next_attachment_id.set(id + 1);
        let attachment = ImageAttachment::from_bytes(&self.cwd, id, mime_type, bytes)?;
        self.attachments.borrow_mut().push(attachment.clone());
        self.refresh_attachment_chips();
        self.set_status_notice(&format!("attached {}", attachment.short_chip()));
        Ok(attachment)
    }

    /// Attach a local image file via `/attach <path>`.
    pub fn attach_image_file(&self, path: &Path) -> std::io::Result<ImageAttachment> {
        let id = self.next_attachment_id.get();
        self.next_attachment_id.set(id + 1);
        let attachment = ImageAttachment::from_file(&self.cwd, id, path)?;
        self.attachments.borrow_mut().push(attachment.clone());
        self.refresh_attachment_chips();
        self.set_status_notice(&format!("attached {}", attachment.short_chip()));
        Ok(attachment)
    }

    pub fn attachment_count(&self) -> usize {
        self.attachments.borrow().len()
    }

    pub fn clear_attachments(&self) {
        self.attachments.borrow_mut().clear();
        self.refresh_attachment_chips();
    }

    fn take_attachments(&self) -> Vec<ImageAttachment> {
        let taken = std::mem::take(&mut *self.attachments.borrow_mut());
        self.refresh_attachment_chips();
        taken
    }

    fn refresh_attachment_chips(&self) {
        self.attachments_row.clear();
        let guard = self.attachments.borrow();
        if guard.is_empty() {
            self.attachments_row.visible(false);
            return;
        }
        for img in guard.iter() {
            let chip = Text::new(&self.app, format!(" {} ", img.short_chip()))
                .fg(Color::hex(0x0f1117))
                .bg(self.theme.accent_plan)
                .bold();
            self.attachments_row.add(&chip);
        }
        self.attachments_row.visible(true);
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
        self.leader_active.set(active);
        self.refresh_footer();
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
                    .set_text(format!("{} running · esc stop · enter steer", SPINNER_FRAMES[0]))
                    .fg(accent);
                let handle = status.on_animation_tick(12.5, {
                    let status = status.clone();
                    move |_cx, tick: Tick| {
                        frame_idx = (frame_idx + tick.ticks as usize) % SPINNER_FRAMES.len();
                        status.set_text(format!(
                            "{} running · esc stop · enter steer",
                            SPINNER_FRAMES[frame_idx]
                        ));
                    }
                });
                *self.spinner_handle.borrow_mut() = Some(handle);
            }
        } else {
            let _ = self.spinner_handle.borrow_mut().take();
            self.status_text.set_text("ready").fg(self.theme.muted);
        }
    }

    pub fn set_hints(&self, text: &str) {
        self.hints_text.set_text(text);
    }
}

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use opentui::prelude::*;

use crate::agent::bridge::ReplayItem;
use crate::agent::diff_preview::FileDiffPreview;
use crate::modes::VibeMode;
use crate::ui::theme::OpenCodeTheme;
use crate::ui::widgets::tool_card::ToolCardWidget;

struct ActiveAssistantSlot {
    reasoning_box: View,
    reasoning_header: Text,
    reasoning_text: Text,
    reasoning_buf: String,
    markdown: Markdown,
    text_buf: Rc<RefCell<String>>,
    copy_row: View,
    has_text: bool,
}

/// Scrollable OpenCode-style conversation timeline with sticky-bottom streaming,
/// left-accent user blocks, collapsible thinking blocks, streaming Markdown, and inline tool cards.
#[derive(Clone)]
pub struct TimelineWidget {
    pub scroll: ScrollBox,
    app: App,
    theme: OpenCodeTheme,
    active_assistant: Rc<RefCell<Option<ActiveAssistantSlot>>>,
    tool_cards: Rc<RefCell<HashMap<String, ToolCardWidget>>>,
    thinking_blocks: Rc<RefCell<Vec<(View, Text)>>>,
    show_thinking: Rc<Cell<bool>>,
    has_items: Rc<Cell<bool>>,
    last_assistant_text: Rc<RefCell<String>>,
}

impl TimelineWidget {
    pub fn new(app: &App, theme: &OpenCodeTheme) -> Self {
        let scroll = ScrollBox::new(app)
            .grow(1.0)
            .sticky(true)
            .scrollbars(true)
            .content_padding(2)
            .content_gap(1)
            .scrollbar_colors(theme.border, theme.bg);

        Self {
            scroll,
            app: app.clone(),
            theme: theme.clone(),
            active_assistant: Rc::new(RefCell::new(None)),
            tool_cards: Rc::new(RefCell::new(HashMap::new())),
            thinking_blocks: Rc::new(RefCell::new(Vec::new())),
            show_thinking: Rc::new(Cell::new(true)),
            has_items: Rc::new(Cell::new(false)),
            last_assistant_text: Rc::new(RefCell::new(String::new())),
        }
    }

    pub fn last_assistant_text(&self) -> String {
        self.last_assistant_text.borrow().clone()
    }

    pub fn is_empty(&self) -> bool {
        !self.has_items.get()
    }

    pub fn clear(&self) {
        self.seal_assistant();
        self.scroll.clear();
        self.tool_cards.borrow_mut().clear();
        self.thinking_blocks.borrow_mut().clear();
        self.last_assistant_text.borrow_mut().clear();
        self.has_items.set(false);
    }

    pub fn set_visible(&self, visible: bool) {
        self.scroll.visible(visible);
    }

    pub fn toggle_thinking_visibility(&self) -> bool {
        let next = !self.show_thinking.get();
        self.show_thinking.set(next);
        for (body, header) in self.thinking_blocks.borrow().iter() {
            body.visible(next);
            header.set_text(if next { "▾ Thinking" } else { "▸ Thinking (hidden)" });
        }
        next
    }

    pub fn add_user_message(&self, text: &str, mode: VibeMode, steered: bool, turn_number: usize) {
        self.seal_assistant();
        self.has_items.set(true);

        let accent = self.theme.mode_color(mode);
        let label = if steered {
            format!("You (steered • turn #{turn_number})")
        } else {
            format!("You • #{turn_number}")
        };

        let header = Text::new(&self.app, label).fg(accent).bold();
        let body = Text::new(&self.app, text)
            .fg(self.theme.fg)
            .wrap(WrapMode::Word);

        let block = View::new(&self.app)
            .column()
            .border(BorderStyle::Heavy)
            .border_sides(Sides::LEFT)
            .border_color(accent)
            .bg(self.theme.surface)
            .padding_x(2)
            .padding_y(1)
            .gap(1)
            .child(&header)
            .child(&body);

        self.scroll.add(&block);
        self.scroll.scroll_to_bottom();
    }

    pub fn append_streaming(&self, text_delta: &str, reasoning_delta: &str) {
        if text_delta.is_empty() && reasoning_delta.is_empty() {
            return;
        }
        self.has_items.set(true);
        let mut slot_ref = self.active_assistant.borrow_mut();
        let slot = slot_ref.get_or_insert_with(|| self.mount_assistant_slot());

        if !reasoning_delta.is_empty() {
            slot.reasoning_buf.push_str(reasoning_delta);
            slot.reasoning_box.visible(true);
            slot.reasoning_text.set_text(slot.reasoning_buf.as_str());
            slot.reasoning_text.visible(self.show_thinking.get());
        }

        if !text_delta.is_empty() {
            if !slot.has_text {
                slot.markdown.visible(true);
                slot.has_text = true;
            }
            slot.text_buf.borrow_mut().push_str(text_delta);
            slot.markdown.append(text_delta);
        }
        self.scroll.scroll_to_bottom();
    }

    pub fn seal_assistant(&self) {
        if let Some(slot) = self.active_assistant.borrow_mut().take() {
            slot.markdown.streaming(false);
            let final_text = slot.text_buf.borrow().clone();
            if !final_text.trim().is_empty() {
                *self.last_assistant_text.borrow_mut() = final_text;
                slot.copy_row.visible(true);
            }
            if slot.reasoning_buf.is_empty() {
                slot.reasoning_box.visible(false);
            } else {
                slot.reasoning_header.set_text(if self.show_thinking.get() {
                    "▾ Thinking"
                } else {
                    "▸ Thinking (hidden)"
                });
            }
        }
    }

    pub fn add_tool_started(
        &self,
        tool_call_id: &str,
        tool_name: &str,
        summary: &str,
        diffs: &[FileDiffPreview],
        commands: &[String],
    ) {
        self.seal_assistant();
        self.has_items.set(true);

        let card = ToolCardWidget::new(&self.app, &self.theme, tool_name, summary, diffs, commands);
        self.scroll.add(&card.root);
        self.tool_cards
            .borrow_mut()
            .insert(tool_call_id.to_string(), card);
        self.scroll.scroll_to_bottom();
    }

    pub fn finish_tool(
        &self,
        tool_call_id: &str,
        tool_name: &str,
        is_error: bool,
        duration_ms: Option<u64>,
        output: &str,
        diffs: &[FileDiffPreview],
    ) {
        if let Some(card) = self.tool_cards.borrow().get(tool_call_id) {
            card.finish(is_error, duration_ms, output, diffs);
            self.scroll.scroll_to_bottom();
        } else {
            let card = ToolCardWidget::new_replayed(
                &self.app,
                &self.theme,
                tool_name,
                &format!("Tool {tool_name}"),
                output,
                is_error,
            );
            self.scroll.add(&card.root);
            self.scroll.scroll_to_bottom();
        }
    }

    pub fn add_notice(&self, text: &str, is_error: bool) {
        self.has_items.set(true);
        let color = if is_error {
            self.theme.error
        } else {
            self.theme.warning
        };
        let prefix = if is_error { "✗ " } else { "ℹ " };
        let notice = View::new(&self.app)
            .row()
            .border(BorderStyle::Single)
            .border_sides(Sides::LEFT)
            .border_color(color)
            .bg(self.theme.surface)
            .padding_x(2)
            .padding_y(1)
            .child(&Text::new(&self.app, format!("{prefix}{text}")).fg(color));
        self.scroll.add(&notice);
        self.scroll.scroll_to_bottom();
    }

    pub fn replay_history(&self, items: &[ReplayItem], mode: VibeMode) {
        self.clear();
        let mut turn = 0usize;
        for item in items {
            match item {
                ReplayItem::User { text } => {
                    turn += 1;
                    self.add_user_message(text, mode, false, turn);
                }
                ReplayItem::Assistant { text, reasoning } => {
                    self.append_streaming(text, reasoning);
                    self.seal_assistant();
                }
                ReplayItem::Tool {
                    tool_name,
                    summary,
                    output,
                    is_error,
                } => {
                    self.has_items.set(true);
                    let card = ToolCardWidget::new_replayed(
                        &self.app,
                        &self.theme,
                        tool_name,
                        summary,
                        output,
                        *is_error,
                    );
                    self.scroll.add(&card.root);
                }
            }
        }
        self.scroll.scroll_to_bottom();
    }

    fn mount_assistant_slot(&self) -> ActiveAssistantSlot {
        let reasoning_header = Text::new(&self.app, "▾ Thinking…")
            .fg(self.theme.muted)
            .italic();
        let reasoning_text = Text::new(&self.app, "")
            .fg(self.theme.muted)
            .italic()
            .wrap(WrapMode::Word)
            .visible(self.show_thinking.get());

        let reasoning_body_wrap = View::new(&self.app)
            .column()
            .visible(self.show_thinking.get())
            .child(&reasoning_text);

        let body_toggle = reasoning_body_wrap.clone();
        let hdr_toggle = reasoning_header.clone();
        reasoning_header.on_click(move |_cx, _mouse| {
            let next = !body_toggle.is_visible();
            body_toggle.visible(next);
            hdr_toggle.set_text(if next { "▾ Thinking" } else { "▸ Thinking (hidden)" });
        });

        self.thinking_blocks
            .borrow_mut()
            .push((reasoning_body_wrap.clone(), reasoning_header.clone()));

        let reasoning_box = View::new(&self.app)
            .column()
            .border(BorderStyle::Single)
            .border_sides(Sides::LEFT)
            .border_color(self.theme.border)
            .padding_x(2)
            .padding_y(1)
            .gap(1)
            .visible(false)
            .child(&reasoning_header)
            .child(&reasoning_body_wrap);

        let markdown = Markdown::new(&self.app)
            .syntax_theme(Arc::clone(&self.theme.syntax))
            .streaming(true)
            .conceal(true)
            .visible(false);

        let text_buf = Rc::new(RefCell::new(String::new()));
        let copy_btn = Text::new(&self.app, "[Copy]").fg(self.theme.muted);
        let buf_for_copy = text_buf.clone();
        let btn_for_copy = copy_btn.clone();
        let success_color = self.theme.success;
        let muted_color = self.theme.muted;
        copy_btn.on_click(move |cx, _mouse| {
            let text = buf_for_copy.borrow().clone();
            if !text.is_empty() {
                let _ = cx.app().copy_to_clipboard(&text);
                btn_for_copy.set_text("[Copied ✓]").fg(success_color);
                let btn_reset = btn_for_copy.clone();
                cx.app().set_timeout(Duration::from_millis(1500), move |_| {
                    btn_reset.set_text("[Copy]").fg(muted_color);
                });
            }
            cx.stop_propagation();
        });

        let copy_row = View::new(&self.app)
            .row()
            .justify(Justify::End)
            .visible(false)
            .child(&copy_btn);

        let assistant_wrap = View::new(&self.app)
            .column()
            .gap(1)
            .padding_x(2)
            .padding_y(1)
            .child(&reasoning_box)
            .child(&markdown)
            .child(&copy_row);

        self.scroll.add(&assistant_wrap);

        ActiveAssistantSlot {
            reasoning_box,
            reasoning_header,
            reasoning_text,
            reasoning_buf: String::new(),
            markdown,
            text_buf,
            copy_row,
            has_text: false,
        }
    }
}

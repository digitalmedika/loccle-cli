use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use opentui::prelude::*;

use crate::agent::diff_preview::FileDiffPreview;
use crate::ui::theme::OpenCodeTheme;

/// OpenCode-style inline tool block with left accent bar, live status indicator,
/// syntax-highlighted `opentui::Diff` for `apply_patch`/`editor`, and `opentui::Code`
/// (with `Code::finish()` to free parse trees) for shell/read/search output.
#[derive(Clone)]
pub struct ToolCardWidget {
    pub root: View,
    app: App,
    theme: OpenCodeTheme,
    tool_name: String,
    summary: String,
    icon_text: Text,
    header_text: Text,
    meta_text: Text,
    body_container: View,
    copy_payload: Rc<RefCell<String>>,
    expanded: Rc<Cell<bool>>,
    diff_rendered: Rc<Cell<bool>>,
}

impl ToolCardWidget {
    pub fn new(
        app: &App,
        theme: &OpenCodeTheme,
        tool_name: &str,
        summary: &str,
        diffs: &[FileDiffPreview],
        commands: &[String],
    ) -> Self {
        let is_patch = matches!(tool_name, "apply_patch" | "editor");
        let is_shell = tool_name == "run_commands";

        let icon = tool_prefix_icon(tool_name);
        let display_summary = if is_shell {
            summary.strip_prefix("$ ").unwrap_or(summary)
        } else {
            summary
        };
        let icon_text = Text::new(app, format!("◌ {icon}"))
            .fg(theme.warning)
            .bold()
            .shrink(0.0);
        let header_text = Text::new(app, display_summary)
            .fg(theme.fg)
            .height(1)
            .min_width(0)
            .shrink(1.0)
            .truncate(true);
        let meta_text = Text::new(app, "running…")
            .fg(theme.muted)
            .width(9)
            .align(Alignment::Right)
            .shrink(0.0);

        let header_left = View::new(app)
            .row()
            .grow(1.0)
            .basis(0)
            .min_width(0)
            .gap(1)
            .child(&icon_text)
            .child(&header_text);

        let copy_payload = Rc::new(RefCell::new(build_initial_copy_payload(diffs, commands)));
        // Right-align inside a fixed 10-col slot so `[Copy]` sits tight next to the separator
        // and expands cleanly leftward into `[Copied ✓]` without shifting the duration column.
        let copy_btn = Text::new(app, "[Copy]")
            .fg(theme.muted)
            .width(10)
            .align(Alignment::Right)
            .shrink(0.0);
        let payload_click = copy_payload.clone();
        let copy_btn_click = copy_btn.clone();
        let success_color = theme.success;
        let muted_color = theme.muted;
        copy_btn.on_click(move |cx, _mouse| {
            let text = payload_click.borrow().clone();
            if !text.is_empty() {
                let _ = cx.app().copy_to_clipboard(&text);
                copy_btn_click.set_text("[Copied ✓]").fg(success_color);
                let btn_reset = copy_btn_click.clone();
                cx.app().set_timeout(Duration::from_millis(1500), move |_| {
                    btn_reset.set_text("[Copy]").fg(muted_color);
                });
            }
            cx.stop_propagation();
        });

        let sep = Text::new(app, "·").fg(theme.border).shrink(0.0);

        let header_right = View::new(app)
            .row()
            .shrink(0.0)
            .gap(1)
            .child(&copy_btn)
            .child(&sep)
            .child(&meta_text);

        let header_row = View::new(app)
            .row()
            .gap(2)
            .align_items(Align::Center)
            .child(&header_left)
            .child(&header_right);

        let expanded = Rc::new(Cell::new(is_patch || is_shell));
        let body_container = View::new(app)
            .column()
            .margin_edge(Edge::Top, 1)
            .padding_x(1)
            .gap(1)
            .visible(expanded.get());

        // Toggle expand/collapse on clicking the header row.
        let exp_click = expanded.clone();
        let body_click = body_container.clone();
        header_row.on_click(move |_cx, _mouse| {
            let next = !exp_click.get();
            exp_click.set(next);
            body_click.visible(next);
        });

        let diff_rendered = Rc::new(Cell::new(false));
        if is_patch && !diffs.is_empty() {
            render_diffs_into(app, theme, &body_container, diffs);
            diff_rendered.set(true);
        } else if is_shell && !commands.is_empty() {
            for cmd in commands {
                body_container.add(
                    &Text::new(app, format!("$ {cmd}"))
                        .fg(theme.accent_vibe)
                        .bold(),
                );
            }
        }

        let border_color = if is_patch {
            theme.accent_vibe
        } else if is_shell {
            theme.warning
        } else {
            theme.border
        };

        let root = View::new(app)
            .column()
            .border(BorderStyle::Single)
            .border_sides(Sides::LEFT)
            .border_color(border_color)
            .bg(theme.surface)
            .padding_x(2)
            .padding_y(1)
            .child(&header_row)
            .child(&body_container);

        Self {
            root,
            app: app.clone(),
            theme: theme.clone(),
            tool_name: tool_name.to_string(),
            summary: summary.to_string(),
            icon_text,
            header_text,
            meta_text,
            body_container,
            copy_payload,
            expanded,
            diff_rendered,
        }
    }

    pub fn new_replayed(
        app: &App,
        theme: &OpenCodeTheme,
        tool_name: &str,
        summary: &str,
        output: &str,
        is_error: bool,
    ) -> Self {
        let card = Self::new(app, theme, tool_name, summary, &[], &[]);
        card.finish(is_error, None, output, &[]);
        card
    }

    pub fn finish(
        &self,
        is_error: bool,
        duration_ms: Option<u64>,
        output: &str,
        diffs: &[FileDiffPreview],
    ) {
        let icon = tool_prefix_icon(&self.tool_name);
        if is_error {
            self.icon_text
                .set_text(format!("✗ {icon}"))
                .fg(self.theme.error);
            self.root.border_color(self.theme.error);
        } else {
            self.icon_text
                .set_text(format!("✓ {icon}"))
                .fg(self.theme.success);
            if matches!(self.tool_name.as_str(), "apply_patch" | "editor") {
                self.root.border_color(self.theme.success);
            }
        }

        let dur_label = match duration_ms {
            Some(ms) if ms >= 1000 => format!("{:.2}s", ms as f64 / 1000.0),
            Some(ms) => format!("{ms}ms"),
            None => "done".to_string(),
        };
        let hint = if self.expanded.get() {
            format!("{dur_label} ▾")
        } else {
            format!("{dur_label} ▸")
        };
        self.meta_text.set_text(hint);

        if matches!(self.tool_name.as_str(), "apply_patch" | "editor") {
            if !diffs.is_empty() {
                *self.copy_payload.borrow_mut() = diffs
                    .iter()
                    .map(|d| d.unified_diff.as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
            }
            if !self.diff_rendered.get() && !diffs.is_empty() {
                render_diffs_into(&self.app, &self.theme, &self.body_container, diffs);
                self.diff_rendered.set(true);
            }
            if is_error && !output.trim().is_empty() {
                self.body_container
                    .add(&Text::new(&self.app, truncate_output(output, 16)).fg(self.theme.error));
                self.expanded.set(true);
                self.body_container.visible(true);
            }
            return;
        }

        let trimmed = output.trim();
        if !trimmed.is_empty() {
            {
                let mut payload = self.copy_payload.borrow_mut();
                if payload.is_empty() {
                    *payload = trimmed.to_string();
                } else {
                    payload.push('\n');
                    payload.push_str(trimmed);
                }
            }
            let preview = truncate_output(trimmed, 24);
            let line_count = preview.lines().count().clamp(1, 14) as u32;
            let code = Code::new(&self.app)
                .height(line_count)
                .line_numbers(false)
                .syntax_theme(Arc::clone(&self.theme.syntax))
                .fg(if is_error {
                    self.theme.error
                } else {
                    self.theme.muted
                })
                .set_code(preview)
                .finish();
            self.body_container.add(&code);
            if is_error {
                self.expanded.set(true);
                self.body_container.visible(true);
            }
        }
        let _ = &self.header_text;
        let _ = &self.summary;
    }
}

pub fn render_diffs_into(
    app: &App,
    theme: &OpenCodeTheme,
    container: &View,
    diffs: &[FileDiffPreview],
) {
    for file_diff in diffs {
        let file_label = Text::new(
            app,
            format!(
                "{} {}  (+{} -{})",
                file_diff.action.tag(),
                file_diff.path,
                file_diff.added,
                file_diff.removed
            ),
        )
        .fg(theme.muted)
        .bold();

        let line_count = file_diff.unified_diff.lines().count().clamp(3, 18) as u32;
        let ft = opentui::syntax::filetype_for_path(&file_diff.path);
        let diff_widget = Diff::new(app)
            .height(line_count)
            .view(DiffView::Unified)
            .line_numbers(true)
            .filetype(ft)
            .syntax_theme(Arc::clone(&theme.syntax))
            .set_diff(file_diff.unified_diff.clone());

        let file_box = View::new(app)
            .column()
            .child(&file_label)
            .child(&diff_widget);
        container.add(&file_box);
    }
}

fn build_initial_copy_payload(diffs: &[FileDiffPreview], commands: &[String]) -> String {
    if !diffs.is_empty() {
        return diffs
            .iter()
            .map(|d| d.unified_diff.as_str())
            .collect::<Vec<_>>()
            .join("\n");
    }
    if !commands.is_empty() {
        return commands.join("\n");
    }
    String::new()
}

fn tool_prefix_icon(tool_name: &str) -> &'static str {
    match tool_name {
        "apply_patch" | "editor" => "←",
        "read_files" => "→",
        "search_codebase" => "✱",
        "run_commands" => "$",
        "fetch_web_content" => "◎",
        "skills" => "⚡",
        "ask_question" => "?",
        _ => "•",
    }
}

fn truncate_output(text: &str, max_lines: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() <= max_lines {
        text.to_string()
    } else {
        let mut out = lines[..max_lines].join("\n");
        out.push_str(&format!("\n… ({} more lines)", lines.len() - max_lines));
        out
    }
}

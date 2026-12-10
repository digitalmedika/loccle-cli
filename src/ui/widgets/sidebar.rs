use opentui::prelude::*;

use crate::agent::diff_preview::ModifiedFileStat;
use crate::config::EditToolKind;
use crate::modes::VibeMode;
use crate::ui::theme::OpenCodeTheme;
use crate::ui::widgets::header::format_compact_tokens;
use crate::workspace::git_info::GitInfo;

/// Collapsible right sidebar inspired by OpenCode: Context Usage, Modified Files, and Session Info.
#[derive(Clone)]
pub struct SidebarWidget {
    pub root: View,
    app: App,
    theme: OpenCodeTheme,
    tokens_line: Text,
    breakdown_line: Text,
    mode_line: Text,
    model_line: Text,
    files_header: Text,
    files_list: View,
    session_line: Text,
    checkpoint_line: Text,
    git_line: Text,
}

impl SidebarWidget {
    pub fn new(app: &App, theme: &OpenCodeTheme, edit_tool: EditToolKind) -> Self {
        let context_title = Text::new(app, "Context").fg(theme.fg).bold();
        let tokens_line = Text::new(app, "  Tokens: 0 (0%)").fg(theme.muted);
        let breakdown_line = Text::new(app, "  In: 0 • Out: 0").fg(theme.muted);
        let mode_line = Text::new(app, "  Mode: VIBE (auto-patch)").fg(theme.accent_vibe);
        let model_line = Text::new(app, "  Model: -").fg(theme.muted);

        let context_box = View::new(app)
            .column()
            .child(&context_title)
            .child(&tokens_line)
            .child(&breakdown_line)
            .child(&mode_line)
            .child(&model_line);

        let files_header = Text::new(app, "Modified Files (0)").fg(theme.fg).bold();
        let files_list = View::new(app)
            .column()
            .child(&Text::new(app, "  No files modified yet").fg(theme.muted));

        let files_box = View::new(app)
            .column()
            .margin_edge(Edge::Top, 1)
            .child(&files_header)
            .child(&files_list);

        let session_title = Text::new(app, "Session").fg(theme.fg).bold();
        let session_line = Text::new(app, "  ID: -").fg(theme.muted);
        let checkpoint_line = Text::new(app, "  Checkpoints: 0").fg(theme.muted);
        let tool_line = Text::new(app, format!("  Edit tool: {}", edit_tool.tool_name())).fg(theme.muted);
        let git_line = Text::new(app, "  Git: -").fg(theme.muted);

        let session_box = View::new(app)
            .column()
            .margin_edge(Edge::Top, 1)
            .child(&session_title)
            .child(&session_line)
            .child(&checkpoint_line)
            .child(&tool_line)
            .child(&git_line);

        let root = View::new(app)
            .column()
            .width(34)
            .padding(1)
            .bg(theme.surface)
            .border(BorderStyle::Single)
            .border_sides(Sides::LEFT)
            .border_color(theme.border_subtle)
            .child(&context_box)
            .child(&files_box)
            .child(&session_box);

        Self {
            root,
            app: app.clone(),
            theme: theme.clone(),
            tokens_line,
            breakdown_line,
            mode_line,
            model_line,
            files_header,
            files_list,
            session_line,
            checkpoint_line,
            git_line,
        }
    }

    pub fn update_usage(
        &self,
        input: u64,
        output: u64,
        reasoning: u64,
        total: u64,
        context_window: u64,
    ) {
        let pct = if context_window > 0 {
            ((total as f64 / context_window as f64) * 100.0).min(100.0)
        } else {
            0.0
        };
        self.tokens_line.set_text(format!(
            "  Tokens: {} ({:.0}%)",
            format_compact_tokens(total),
            pct
        ));
        if reasoning > 0 {
            self.breakdown_line.set_text(format!(
                "  In: {} • Out: {} • R: {}",
                format_compact_tokens(input),
                format_compact_tokens(output),
                format_compact_tokens(reasoning)
            ));
        } else {
            self.breakdown_line.set_text(format!(
                "  In: {} • Out: {}",
                format_compact_tokens(input),
                format_compact_tokens(output)
            ));
        }
    }

    pub fn update_mode(&self, mode: VibeMode) {
        self.mode_line
            .set_text(format!("  Mode: {} ({})", mode.label(), mode.subtitle()))
            .fg(self.theme.mode_color(mode));
    }

    pub fn update_model(&self, model_id: &str) {
        let display = if model_id.chars().count() > 22 {
            let mut s: String = model_id.chars().take(21).collect();
            s.push('…');
            s
        } else {
            model_id.to_string()
        };
        self.model_line.set_text(format!("  Model: {display}"));
    }

    pub fn update_session_meta(&self, session_id: &str, checkpoints: usize, git: &GitInfo) {
        self.session_line.set_text(format!("  ID: {session_id}"));
        self.checkpoint_line
            .set_text(format!("  Checkpoints: {checkpoints}"));
        match git.short_badge() {
            Some(badge) => self.git_line.set_text(format!("  {badge}")),
            None => self.git_line.set_text("  Git: not a repository"),
        };
    }

    pub fn update_modified_files(&self, files: &[ModifiedFileStat]) {
        self.files_header
            .set_text(format!("Modified Files ({})", files.len()));
        self.files_list.clear();
        if files.is_empty() {
            self.files_list
                .add(&Text::new(&self.app, "  No files modified yet").fg(self.theme.muted));
            return;
        }
        for file in files.iter().take(12) {
            let short_path = if file.path.chars().count() > 19 {
                let tail: String = file
                    .path
                    .chars()
                    .rev()
                    .take(18)
                    .collect::<String>()
                    .chars()
                    .rev()
                    .collect();
                format!("…{tail}")
            } else {
                file.path.clone()
            };
            let line = format!(
                "  {} {} +{} -{}",
                file.action_tag, short_path, file.added, file.removed
            );
            let color = match file.action_tag.as_str() {
                "A" => self.theme.added,
                "D" => self.theme.removed,
                _ => self.theme.fg,
            };
            self.files_list.add(&Text::new(&self.app, line).fg(color));
        }
        if files.len() > 12 {
            self.files_list.add(
                &Text::new(&self.app, format!("  +{} more files", files.len() - 12))
                    .fg(self.theme.muted),
            );
        }
    }

    pub fn set_visible(&self, visible: bool) {
        self.root.visible(visible);
    }
}

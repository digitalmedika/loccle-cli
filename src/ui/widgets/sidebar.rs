use opentui::prelude::*;

use crate::agent::diff_preview::ModifiedFileStat;
use crate::modes::VibeMode;
use crate::ui::theme::OpenCodeTheme;
use crate::workspace::git_info::GitInfo;

const MODIFIED_FILES_PREVIEW_LIMIT: usize = 5;

/// Collapsible right sidebar inspired by OpenCode: Working Mode, Modified Files, and Session Info.
#[derive(Clone)]
pub struct SidebarWidget {
    pub root: View,
    app: App,
    theme: OpenCodeTheme,
    mode_line: Text,
    files_header: Text,
    files_list: View,
    session_line: Text,
    checkpoint_line: Text,
    git_line: Text,
}

impl SidebarWidget {
    pub fn new(app: &App, theme: &OpenCodeTheme) -> Self {
        let context_title = Text::new(app, "Context").fg(theme.fg).bold();
        let mode_line = Text::new(app, "  Mode: VIBE (auto-patch)").fg(theme.accent_vibe);

        let context_box = View::new(app)
            .column()
            .child(&context_title)
            .child(&mode_line);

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
        let git_line = Text::new(app, "  Git: -").fg(theme.muted);

        let session_box = View::new(app)
            .column()
            .margin_edge(Edge::Top, 1)
            .child(&session_title)
            .child(&session_line)
            .child(&checkpoint_line)
            .child(&git_line);

        let root = View::new(app)
            .column()
            .width(34)
            .padding_x(2)
            .padding_y(1)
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
            mode_line,
            files_header,
            files_list,
            session_line,
            checkpoint_line,
            git_line,
        }
    }

    pub fn update_mode(&self, mode: VibeMode) {
        let short = match mode {
            VibeMode::Vibe => "auto-patch",
            VibeMode::Plan => "read-only",
            VibeMode::Safe => "review",
            VibeMode::Auto => "auto-all",
        };
        self.mode_line
            .set_text(format!("  Mode: {} ({short})", mode.label()))
            .fg(self.theme.mode_color(mode));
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
        for file in files.iter().take(MODIFIED_FILES_PREVIEW_LIMIT) {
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
        let hidden = files.len().saturating_sub(MODIFIED_FILES_PREVIEW_LIMIT);
        if hidden > 0 {
            let noun = if hidden == 1 { "file" } else { "files" };
            self.files_list.add(
                &Text::new(&self.app, format!("  +{hidden} more {noun}")).fg(self.theme.muted),
            );
        }
    }

    pub fn set_visible(&self, visible: bool) {
        self.root.visible(visible);
    }
}

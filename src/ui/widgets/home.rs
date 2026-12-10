use opentui::prelude::*;

use crate::ui::theme::OpenCodeTheme;
use crate::workspace::git_info::{GitInfo, display_short_path};

/// OpenCode-inspired minimalist Home Screen displayed when a session has no messages yet.
#[derive(Clone)]
pub struct HomeWidget {
    pub root: View,
    workspace_text: Text,
}

impl HomeWidget {
    pub fn new(app: &App, theme: &OpenCodeTheme, cwd: &std::path::Path, git: &GitInfo) -> Self {
        let logo = Text::new(app, "l o c c l e")
            .fg(theme.fg)
            .bold();

        let tagline = Text::new(app, format!("v{} • vibe coding cli", env!("CARGO_PKG_VERSION")))
            .fg(theme.muted);

        let workspace_text = Text::new(app, format_workspace_line(cwd, git)).fg(theme.accent_vibe);

        let shortcuts = View::new(app)
            .column()
            .align_items(Align::Center)
            .gap(0)
            .margin_edge(Edge::Top, 1)
            .child(
                &Text::new(app, "tab  switch mode      ctrl+p  command palette")
                    .fg(theme.muted),
            )
            .child(
                &Text::new(app, "ctrl+x n  new session   ctrl+x m  select model")
                    .fg(theme.muted),
            )
            .child(
                &Text::new(app, "ctrl+x l  sessions      ctrl+x b  toggle sidebar")
                    .fg(theme.muted),
            );

        let root = View::new(app)
            .column()
            .grow(1.0)
            .justify(Justify::Center)
            .align_items(Align::Center)
            .gap(1)
            .bg(theme.bg)
            .child(&logo)
            .child(&tagline)
            .child(&workspace_text)
            .child(&shortcuts);

        Self {
            root,
            workspace_text,
        }
    }

    pub fn update_workspace(&self, cwd: &std::path::Path, git: &GitInfo) {
        self.workspace_text.set_text(format_workspace_line(cwd, git));
    }

    pub fn set_visible(&self, visible: bool) {
        self.root.visible(visible);
    }
}

fn format_workspace_line(cwd: &std::path::Path, git: &GitInfo) -> String {
    let short = display_short_path(cwd);
    match git.short_badge() {
        Some(badge) => format!("{short}  ({badge})"),
        None => short,
    }
}

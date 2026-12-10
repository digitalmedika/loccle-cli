use opentui::prelude::*;

use crate::ui::theme::OpenCodeTheme;
use crate::workspace::git_info::{GitInfo, display_short_path};

/// OpenCode-inspired Welcome Screen split into:
/// - `top`: centered two-tone geometric block logo (`loc` + `cle`) positioned right above the composer
/// - `bottom`: perfectly aligned 2-column keybinding table + bottom workspace/version status bar
#[derive(Clone)]
pub struct HomeWidget {
    pub top: View,
    pub bottom: View,
    workspace_text: Text,
}

impl HomeWidget {
    pub fn new(app: &App, theme: &OpenCodeTheme, cwd: &std::path::Path, git: &GitInfo) -> Self {
        let silver = Color::hex(0x8b95a7);
        let bright = Color::hex(0xf1f5f9);

        let logo_rows = [
            ("█   ▄▄▄   ▄▄▄ ", "  ▄▄▄  █   ▄▄▄ "),
            ("█  █   █ █    ", " █     █  █▄▄▄█"),
            ("█  █   █ █    ", " █     █  █    "),
            ("▀▀  ▀▀▀   ▀▀▀ ", "  ▀▀▀  ▀▀  ▀▀▀ "),
        ];

        let logo_block = View::new(app)
            .column()
            .align_items(Align::Center)
            .margin_edge(Edge::Bottom, 1);

        for (left_part, right_part) in logo_rows {
            let line = View::new(app)
                .row()
                .child(&Text::new(app, left_part).fg(silver).bold())
                .child(&Text::new(app, right_part).fg(bright).bold());
            logo_block.add(&line);
        }

        let top = View::new(app)
            .column()
            .grow(1.0)
            .justify(Justify::End)
            .align_items(Align::Center)
            .padding_edge(Edge::Bottom, 1)
            .bg(theme.bg)
            .child(&logo_block);

        // Perfectly aligned 2-column shortcuts grid (OpenCode style).
        let left_items = [
            ("tab", "switch mode"),
            ("ctrl+x n", "new session"),
            ("ctrl+x l", "sessions & bm25"),
            ("alt+t", "terminal drawer"),
        ];
        let right_items = [
            ("ctrl+p", "command palette"),
            ("ctrl+x m", "select model"),
            ("ctrl+x u", "rewind checkpoint"),
            ("ctrl+v", "paste image"),
        ];

        let left_col = build_shortcut_column(app, theme, &left_items);
        let right_col = build_shortcut_column(app, theme, &right_items);

        let shortcuts_grid = View::new(app)
            .row()
            .justify(Justify::Center)
            .gap(4)
            .margin_edge(Edge::Top, 1)
            .child(&left_col)
            .child(&right_col);

        let spacer = View::new(app).grow(1.0);

        let workspace_text = Text::new(app, format_workspace_line(cwd, git)).fg(theme.muted);
        let version_text =
            Text::new(app, format!("loccle v{}", env!("CARGO_PKG_VERSION"))).fg(theme.muted);

        let status_bar = View::new(app)
            .row()
            .width(Length::percent(100.0))
            .justify(Justify::SpaceBetween)
            .align_items(Align::Center)
            .padding_x(2)
            .child(&workspace_text)
            .child(&version_text);

        let bottom = View::new(app)
            .column()
            .grow(1.2)
            .align_items(Align::Center)
            .bg(theme.bg)
            .child(&shortcuts_grid)
            .child(&spacer)
            .child(&status_bar);

        Self {
            top,
            bottom,
            workspace_text,
        }
    }

    pub fn update_workspace(&self, cwd: &std::path::Path, git: &GitInfo) {
        self.workspace_text.set_text(format_workspace_line(cwd, git));
    }

    pub fn set_visible(&self, visible: bool) {
        self.top.visible(visible);
        self.bottom.visible(visible);
    }
}

fn build_shortcut_column(app: &App, theme: &OpenCodeTheme, items: &[(&str, &str)]) -> View {
    let col = View::new(app).column().width(30);
    for &(key, desc) in items {
        let row = View::new(app)
            .row()
            .child(&Text::new(app, key).width(11).fg(theme.fg))
            .child(&Text::new(app, desc).fg(theme.muted));
        col.add(&row);
    }
    col
}

fn format_workspace_line(cwd: &std::path::Path, git: &GitInfo) -> String {
    let short = display_short_path(cwd);
    match git.short_badge() {
        Some(badge) => format!("{short}  ({badge})"),
        None => short,
    }
}

use opentui::prelude::*;

use crate::ui::theme::OpenCodeTheme;

/// OpenCode-style single-row session header displaying session title and context meter.
#[derive(Clone)]
pub struct HeaderWidget {
    pub root: View,
    title_text: Text,
    session_id_text: Text,
    tokens_text: Text,
    theme: OpenCodeTheme,
}

impl HeaderWidget {
    pub fn new(app: &App, theme: &OpenCodeTheme) -> Self {
        let title_text = Text::new(app, "New session")
            .fg(theme.fg)
            .bold()
            .height(1)
            .min_width(0)
            .shrink(1.0)
            .truncate(true);
        let session_id_text = Text::new(app, "").fg(theme.muted).shrink(0.0);
        let left = View::new(app)
            .row()
            .grow(1.0)
            .basis(0)
            .min_width(0)
            .gap(2)
            .child(&title_text)
            .child(&session_id_text);

        let tokens_text = Text::new(app, "0 / 128k (0%)").fg(theme.muted).shrink(0.0);

        let root = View::new(app)
            .row()
            .gap(2)
            .justify(Justify::SpaceBetween)
            .align_items(Align::Center)
            .padding_x(2)
            .bg(theme.surface)
            .border(BorderStyle::Single)
            .border_sides(Sides::BOTTOM)
            .border_color(theme.border_subtle)
            .child(&left)
            .child(&tokens_text);

        Self {
            root,
            title_text,
            session_id_text,
            tokens_text,
            theme: theme.clone(),
        }
    }

    pub fn set_session(&self, title: &str, session_id: &str) {
        self.title_text.set_text(title);
        self.session_id_text.set_text(format!("#{session_id}"));
    }

    pub fn set_tokens(&self, total_tokens: u64, context_window: u64) {
        let pct = if context_window > 0 {
            ((total_tokens as f64 / context_window as f64) * 100.0).min(100.0)
        } else {
            0.0
        };
        let label = format!(
            "{} / {} ({:.0}%)",
            format_compact_tokens(total_tokens),
            format_compact_tokens(context_window),
            pct
        );
        let color = if pct >= 85.0 {
            self.theme.error
        } else if pct >= 65.0 {
            self.theme.warning
        } else {
            self.theme.muted
        };
        self.tokens_text.set_text(label).fg(color);
    }

    pub fn set_visible(&self, visible: bool) {
        self.root.visible(visible);
    }
}

pub fn format_compact_tokens(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.1}k", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

use std::sync::Arc;

use opentui::prelude::*;
use opentui::syntax::SyntaxTheme;

use crate::modes::VibeMode;

/// OpenCode-inspired cohesive dark palette paired with a shared `Arc<SyntaxTheme>`.
#[derive(Clone)]
pub struct OpenCodeTheme {
    pub bg: Color,
    pub surface: Color,
    pub surface_elevated: Color,
    pub fg: Color,
    pub muted: Color,
    pub border: Color,
    pub border_subtle: Color,
    pub accent_vibe: Color,
    pub accent_plan: Color,
    pub accent_safe: Color,
    pub accent_auto: Color,
    pub success: Color,
    pub warning: Color,
    pub error: Color,
    pub added: Color,
    pub removed: Color,
    pub syntax: Arc<SyntaxTheme>,
}

impl OpenCodeTheme {
    pub fn opencode_dark() -> Self {
        let base_theme = Theme::dark();
        let syntax = Arc::new(SyntaxTheme::from_theme(&base_theme));
        Self {
            bg: Color::hex(0x0f1117),
            surface: Color::hex(0x161922),
            surface_elevated: Color::hex(0x1d2230),
            fg: Color::hex(0xe2e8f0),
            muted: Color::hex(0x7c8698),
            border: Color::hex(0x323b4d),
            border_subtle: Color::hex(0x232a38),
            accent_vibe: Color::hex(0x7aa2f7),
            accent_plan: Color::hex(0xc099ff),
            accent_safe: Color::hex(0xe0af68),
            accent_auto: Color::hex(0xf7768e),
            success: Color::hex(0x73daca),
            warning: Color::hex(0xe0af68),
            error: Color::hex(0xf7768e),
            added: Color::hex(0x73daca),
            removed: Color::hex(0xf7768e),
            syntax,
        }
    }

    pub fn mode_color(&self, mode: VibeMode) -> Color {
        match mode {
            VibeMode::Vibe => self.accent_vibe,
            VibeMode::Plan => self.accent_plan,
            VibeMode::Safe => self.accent_safe,
            VibeMode::Auto => self.accent_auto,
        }
    }

    pub fn to_opentui_theme(&self) -> Theme {
        Theme {
            background: self.bg,
            surface: self.surface,
            foreground: self.fg,
            muted: self.muted,
            accent: self.accent_vibe,
            border: self.border,
            focus: self.accent_vibe,
            selection_bg: Color::hex(0x28354f),
            selection_fg: Color::hex(0xffffff),
            highlight_bg: Color::hex(0x24304a),
            highlight_fg: Color::hex(0xffffff),
            input_bg: self.surface,
            input_focused_bg: self.surface_elevated,
            cursor: self.fg,
            track: self.surface,
            thumb: self.border,
            success: self.success,
            warning: self.warning,
            error: self.error,
        }
    }
}

/// Prewarm OpenTUI's bundled tree-sitter grammars on a background thread so the first
/// rendered code block or diff has zero frame delay.
pub fn prewarm_grammars_async() {
    let _ = std::thread::Builder::new()
        .name("loccle-syntax-prewarm".into())
        .spawn(|| {
            for lang in ["rust", "typescript", "tsx", "javascript", "markdown", "zig"] {
                let _ = opentui::syntax::prewarm(lang);
            }
        });
}

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use opentui::prelude::*;

use crate::ui::theme::OpenCodeTheme;

/// Toggleable embedded PTY terminal drawer (`Ctrl+\`` / `Alt+T` / `/term`) using `opentui::TerminalView`.
#[derive(Clone)]
pub struct TerminalDrawer {
    pub root: View,
    app: App,
    cwd: PathBuf,
    theme: OpenCodeTheme,
    term_container: View,
    status_text: Text,
    terminal: Rc<RefCell<Option<TerminalView>>>,
    open: Rc<Cell<bool>>,
    on_close: Rc<RefCell<Option<Box<dyn Fn()>>>>,
}

impl TerminalDrawer {
    pub fn new(app: &App, theme: &OpenCodeTheme, cwd: PathBuf) -> Self {
        let title = Text::new(app, ">_ Terminal")
            .fg(theme.accent_vibe)
            .bold();
        let status_text = Text::new(app, "idle").fg(theme.muted);
        let hint = Text::new(app, "Alt+T / Ctrl+` toggle • /term")
            .fg(theme.muted);
        let close_btn = Text::new(app, "[Close]").fg(theme.muted);

        let left = View::new(app)
            .row()
            .gap(2)
            .child(&title)
            .child(&status_text);

        let right = View::new(app)
            .row()
            .gap(2)
            .child(&hint)
            .child(&close_btn);

        let header = View::new(app)
            .row()
            .justify(Justify::SpaceBetween)
            .align_items(Align::Center)
            .padding_x(1)
            .bg(theme.surface_elevated)
            .child(&left)
            .child(&right);

        let term_container = View::new(app)
            .column()
            .grow(1.0)
            .bg(theme.bg);

        let root = View::new(app)
            .column()
            .height(12)
            .margin_x(1)
            .border(BorderStyle::Rounded)
            .border_color(theme.accent_vibe)
            .bg(theme.surface)
            .visible(false)
            .child(&header)
            .child(&term_container);

        let drawer = Self {
            root,
            app: app.clone(),
            cwd,
            theme: theme.clone(),
            term_container,
            status_text,
            terminal: Rc::new(RefCell::new(None)),
            open: Rc::new(Cell::new(false)),
            on_close: Rc::new(RefCell::new(None)),
        };

        let drawer_close = drawer.clone();
        close_btn.on_click(move |_cx, _mouse| {
            drawer_close.close();
        });

        drawer
    }

    pub fn on_close(&self, cb: impl Fn() + 'static) {
        *self.on_close.borrow_mut() = Some(Box::new(cb));
    }

    pub fn is_open(&self) -> bool {
        self.open.get()
    }

    pub fn is_terminal_focused(&self) -> bool {
        self.terminal
            .borrow()
            .as_ref()
            .is_some_and(|t| t.is_focused())
    }

    pub fn toggle(&self) -> bool {
        if self.open.get() {
            self.close();
            false
        } else {
            self.open_and_focus();
            true
        }
    }

    pub fn open_and_focus(&self) {
        self.ensure_spawned();
        self.open.set(true);
        self.root.visible(true);
        if let Some(term) = self.terminal.borrow().as_ref() {
            term.focus();
        }
    }

    pub fn close(&self) {
        self.open.set(false);
        self.root.visible(false);
        if let Some(cb) = self.on_close.borrow().as_ref() {
            cb();
        }
    }

    fn ensure_spawned(&self) {
        let needs_spawn = match self.terminal.borrow().as_ref() {
            None => true,
            Some(term) => !term.pty().is_some_and(|p| p.is_running()),
        };
        if !needs_spawn {
            return;
        }

        self.term_container.clear();
        let mut cmd = opentui::pty::shell();
        cmd.current_dir(&self.cwd);

        let term = TerminalView::new(&self.app).grow(1.0).selectable(true);
        match term.spawn(cmd) {
            Ok(spawned) => {
                let status = self.status_text.clone();
                let err_color = self.theme.warning;
                spawned.on_exit(move |_cx, exit| {
                    let code = exit
                        .code()
                        .map(|c| format!("exited ({c})"))
                        .unwrap_or_else(|| "exited".to_string());
                    status.set_text(code).fg(err_color);
                });
                self.term_container.add(&spawned);
                self.status_text
                    .set_text("shell running")
                    .fg(self.theme.success);
                *self.terminal.borrow_mut() = Some(spawned);
            }
            Err(err) => {
                self.status_text
                    .set_text(format!("pty error: {err}"))
                    .fg(self.theme.error);
                self.term_container.add(
                    &Text::new(
                        &self.app,
                        format!("Failed to start embedded shell: {err}"),
                    )
                    .fg(self.theme.error),
                );
            }
        }
    }
}

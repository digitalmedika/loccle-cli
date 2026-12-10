use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use opentui::keymap::{Binding, Command, Keymap, Layer, addons};
use opentui::prelude::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiAction {
    CycleMode,
    CycleModeBack,
    OpenCommandPalette,
    NewSession,
    OpenSessions,
    OpenModels,
    OpenRewind,
    ForkSession,
    CompactSession,
    PasteClipboard,
    CopyLastResponse,
    ToggleTerminal,
    ToggleSidebar,
    ToggleThinking,
    Quit,
}

#[derive(Debug, Clone)]
pub struct PaletteCommand {
    pub id: &'static str,
    pub title: &'static str,
    pub category: &'static str,
    pub shortcut: &'static str,
    pub action: UiAction,
}

pub fn palette_commands() -> Vec<PaletteCommand> {
    vec![
        PaletteCommand {
            id: "mode.cycle",
            title: "Switch agent mode (VIBE / PLAN / SAFE / AUTO)",
            category: "Mode",
            shortcut: "Tab",
            action: UiAction::CycleMode,
        },
        PaletteCommand {
            id: "session.rewind",
            title: "Rewind to Git checkpoint (undo turn & files)",
            category: "Checkpoint",
            shortcut: "Ctrl+X U / /rewind",
            action: UiAction::OpenRewind,
        },
        PaletteCommand {
            id: "session.fork",
            title: "Fork current session into new branch",
            category: "Session",
            shortcut: "Ctrl+X F / /fork",
            action: UiAction::ForkSession,
        },
        PaletteCommand {
            id: "session.compact",
            title: "Compact conversation context now",
            category: "Context",
            shortcut: "Ctrl+X C / /compact",
            action: UiAction::CompactSession,
        },
        PaletteCommand {
            id: "session.new",
            title: "New session",
            category: "Session",
            shortcut: "Ctrl+X N",
            action: UiAction::NewSession,
        },
        PaletteCommand {
            id: "session.list",
            title: "Switch / search sessions (BM25 full-text)",
            category: "Session",
            shortcut: "Ctrl+X L / /search",
            action: UiAction::OpenSessions,
        },
        PaletteCommand {
            id: "model.select",
            title: "Select model preset",
            category: "Model",
            shortcut: "Ctrl+X M",
            action: UiAction::OpenModels,
        },
        PaletteCommand {
            id: "input.paste",
            title: "Paste image or text from clipboard",
            category: "Input",
            shortcut: "Ctrl+V / /paste",
            action: UiAction::PasteClipboard,
        },
        PaletteCommand {
            id: "output.copy",
            title: "Copy last assistant response (OSC 52)",
            category: "Output",
            shortcut: "Ctrl+X Y / /copy",
            action: UiAction::CopyLastResponse,
        },
        PaletteCommand {
            id: "view.terminal",
            title: "Toggle embedded PTY terminal drawer",
            category: "Terminal",
            shortcut: "Alt+T / Ctrl+` / /term",
            action: UiAction::ToggleTerminal,
        },
        PaletteCommand {
            id: "view.sidebar",
            title: "Toggle right sidebar (Context & Modified Files)",
            category: "View",
            shortcut: "Ctrl+X B / Ctrl+B",
            action: UiAction::ToggleSidebar,
        },
        PaletteCommand {
            id: "view.thinking",
            title: "Toggle thinking / reasoning blocks",
            category: "View",
            shortcut: "Ctrl+X T",
            action: UiAction::ToggleThinking,
        },
        PaletteCommand {
            id: "app.quit",
            title: "Quit loccle",
            category: "App",
            shortcut: "Ctrl+X Q",
            action: UiAction::Quit,
        },
    ]
}

/// OpenCode-style layered keymap with a 2-second timed `<leader>` (`Ctrl+X`),
/// `Ctrl+P` Command Palette, `Ctrl+V` multimodal clipboard paste, and sequence editing.
pub struct AppKeymap {
    pub keymap: Keymap<u32>,
    _leader: Rc<addons::TimedLeader<u32>>,
    pending_actions: Rc<RefCell<Vec<UiAction>>>,
}

impl AppKeymap {
    pub fn new(app: &App, on_leader_changed: impl Fn(bool) + 'static) -> Self {
        let keymap = Keymap::<u32>::new();
        let leader = Rc::new(
            addons::timed_leader(&keymap, "leader", "ctrl+x", Duration::from_secs(2))
                .expect("valid ctrl+x leader trigger"),
        );
        addons::escape_clears_pending_sequence(&keymap, 100).forget();
        addons::backspace_pops_pending_sequence(&keymap, 100).forget();

        let pending_actions = Rc::new(RefCell::new(Vec::new()));

        let push = |action: UiAction| {
            let queue = pending_actions.clone();
            move |_ctx: &opentui::keymap::CommandContext<u32>| {
                queue.borrow_mut().push(action);
            }
        };

        let layer = Layer::new()
            .command(Command::new("palette.open", push(UiAction::OpenCommandPalette)).title("Command Palette"))
            .command(Command::new("mode.cycle", push(UiAction::CycleMode)).title("Next Mode"))
            .command(Command::new("mode.cycle_back", push(UiAction::CycleModeBack)).title("Previous Mode"))
            .command(Command::new("session.new", push(UiAction::NewSession)).title("New Session"))
            .command(Command::new("session.list", push(UiAction::OpenSessions)).title("Switch Session"))
            .command(Command::new("session.rewind", push(UiAction::OpenRewind)).title("Rewind Checkpoint"))
            .command(Command::new("session.fork", push(UiAction::ForkSession)).title("Fork Session"))
            .command(Command::new("session.compact", push(UiAction::CompactSession)).title("Compact Context"))
            .command(Command::new("model.select", push(UiAction::OpenModels)).title("Select Model"))
            .command(Command::new("input.paste", push(UiAction::PasteClipboard)).title("Paste Clipboard"))
            .command(Command::new("output.copy", push(UiAction::CopyLastResponse)).title("Copy Last Response"))
            .command(Command::new("view.terminal", push(UiAction::ToggleTerminal)).title("Toggle Terminal"))
            .command(Command::new("view.sidebar", push(UiAction::ToggleSidebar)).title("Toggle Sidebar"))
            .command(Command::new("view.thinking", push(UiAction::ToggleThinking)).title("Toggle Thinking"))
            .command(Command::new("app.quit", push(UiAction::Quit)).title("Quit"))
            .binding(Binding::new("ctrl+p").cmd("palette.open"))
            .binding(Binding::new("ctrl+b").cmd("view.sidebar"))
            .binding(Binding::new("ctrl+v").cmd("input.paste"))
            .binding(Binding::new("alt+t").cmd("view.terminal"))
            .binding(Binding::new("<leader>n").cmd("session.new"))
            .binding(Binding::new("<leader>l").cmd("session.list"))
            .binding(Binding::new("<leader>m").cmd("model.select"))
            .binding(Binding::new("<leader>u").cmd("session.rewind"))
            .binding(Binding::new("<leader>f").cmd("session.fork"))
            .binding(Binding::new("<leader>c").cmd("session.compact"))
            .binding(Binding::new("<leader>y").cmd("output.copy"))
            .binding(Binding::new("<leader>b").cmd("view.sidebar"))
            .binding(Binding::new("<leader>t").cmd("view.thinking"))
            .binding(Binding::new("<leader>q").cmd("app.quit"));

        keymap.register_layer(layer).forget();

        let leader_for_listener = leader.clone();
        let app_for_timer = app.clone();
        keymap
            .on_pending_sequence(move |seq| {
                on_leader_changed(!seq.is_empty());
                if let Some(gen_id) = leader_for_listener.armed() {
                    let leader_expire = leader_for_listener.clone();
                    app_for_timer.set_timeout(leader_expire.timeout(), move |_| {
                        leader_expire.expire(gen_id);
                    });
                }
            })
            .forget();

        Self {
            keymap,
            _leader: leader,
            pending_actions,
        }
    }

    pub fn handle_key(&self, key: &KeyEvent) -> (bool, Vec<UiAction>) {
        let result = self.keymap.handle_key(key);
        let actions = self.pending_actions.borrow_mut().drain(..).collect();
        (result.handled, actions)
    }

    pub fn has_pending_sequence(&self) -> bool {
        self.keymap.has_pending_sequence()
    }
}

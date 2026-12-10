use std::cell::{Cell, RefCell};
use std::rc::Rc;

use opentui::native::{ProgramKind, ProgramState};
use opentui::prelude::*;

use crate::agent::bridge::{ReplayItem, UiEvent};
use crate::agent::context::ImageAttachment;
use crate::config::AppConfig;
use crate::modes::VibeMode;
use crate::ui::inline::{register_program_resume, report_program_status};
use crate::ui::theme::OpenCodeTheme;
use crate::ui::widgets::composer::ComposerWidget;
use crate::ui::widgets::dock::InteractionDock;
use crate::ui::widgets::header::HeaderWidget;
use crate::ui::widgets::home::HomeWidget;
use crate::ui::widgets::modal::{ModalOverlay, ModalResult};
use crate::ui::widgets::sidebar::SidebarWidget;
use crate::ui::widgets::terminal_drawer::TerminalDrawer;
use crate::ui::widgets::timeline::TimelineWidget;
use crate::workspace::file_index::FileIndex;
use crate::workspace::git_info::GitInfo;

const SIDEBAR_AUTO_HIDE_WIDTH: u32 = 115;

/// Root OpenCode-style workspace managing Home Screen <-> Active Session transitions,
/// responsive right sidebar, streaming timeline, permission/question dock, composer, and modals.
#[derive(Clone)]
pub struct WorkspaceLayout {
    pub home: HomeWidget,
    pub header: HeaderWidget,
    pub timeline: TimelineWidget,
    pub sidebar: SidebarWidget,
    pub dock: InteractionDock,
    pub terminal_drawer: TerminalDrawer,
    pub composer: ComposerWidget,
    pub modal: ModalOverlay,
    pub file_index: FileIndex,
    app: App,
    session_body: View,
    state: Rc<RefCell<UiState>>,
    sidebar_user_pref: Rc<Cell<Option<bool>>>,
    last_width: Rc<Cell<u32>>,
    config: Rc<RefCell<AppConfig>>,
}

struct UiState {
    session_id: String,
    title: String,
    mode: VibeMode,
    model_id: String,
    context_window: u64,
    is_running: bool,
    in_session_view: bool,
    checkpoints: usize,
    git: GitInfo,
}

impl WorkspaceLayout {
    pub fn mount(
        app: &App,
        theme: &OpenCodeTheme,
        config: AppConfig,
        on_submit: impl Fn(&mut Cx<'_>, String, Vec<ImageAttachment>) + 'static,
        on_modal_result: impl Fn(&mut Cx<'_>, ModalResult) + 'static,
        on_session_search: impl Fn(String) + 'static,
    ) -> Self {
        let git = GitInfo::detect(&config.cwd);
        let initial_mode = config.mode;
        let initial_model = config.model_id.clone();
        let initial_cw = config.context_window;
        let edit_tool = config.edit_tool;
        let cwd = config.cwd.clone();

        let file_index = FileIndex::new(cwd.clone());
        file_index.scan_async();

        let home = HomeWidget::new(app, theme, &cwd, &git);
        let header = HeaderWidget::new(app, theme);
        header.set_visible(false);

        let timeline = TimelineWidget::new(app, theme);
        let sidebar = SidebarWidget::new(app, theme, edit_tool);
        sidebar.update_mode(initial_mode);
        sidebar.update_model(&initial_model);

        let dock = InteractionDock::new(app, theme);
        let terminal_drawer = TerminalDrawer::new(app, theme, cwd.clone());
        let composer = ComposerWidget::new(
            app,
            theme,
            cwd,
            file_index.clone(),
            initial_mode,
            &initial_model,
            on_submit,
        );
        let comp_on_term_close = composer.clone();
        terminal_drawer.on_close(move || {
            comp_on_term_close.focus();
        });
        let modal = ModalOverlay::new(app, theme, on_modal_result, on_session_search);

        let session_body = View::new(app)
            .row()
            .grow(1.0)
            .visible(false)
            .child(&timeline.scroll)
            .child(&sidebar.root);

        let root_column = View::new(app)
            .column()
            .grow(1.0)
            .bg(theme.bg)
            .child(&header.root)
            .child(&home.top)
            .child(&session_body)
            .child(&terminal_drawer.root)
            .child(&dock.root)
            .child(&composer.root)
            .child(&home.bottom);

        app.root()
            .column()
            .bg(theme.bg)
            .add(&root_column)
            .add(&modal.backdrop);

        let state = Rc::new(RefCell::new(UiState {
            session_id: String::new(),
            title: "New session".to_string(),
            mode: initial_mode,
            model_id: initial_model,
            context_window: initial_cw,
            is_running: false,
            in_session_view: false,
            checkpoints: 0,
            git,
        }));

        let layout = Self {
            home,
            header,
            timeline,
            sidebar,
            dock,
            terminal_drawer,
            composer,
            modal,
            file_index,
            app: app.clone(),
            session_body,
            state,
            sidebar_user_pref: Rc::new(Cell::new(None)),
            last_width: Rc::new(Cell::new(120)),
            config: Rc::new(RefCell::new(config)),
        };

        let layout_resize = layout.clone();
        app.on_layout_changed(move |_cx, width, _height| {
            layout_resize.last_width.set(width);
            layout_resize.refresh_sidebar_visibility();
        });

        layout.composer.set_home_mode(true);
        layout.composer.focus();
        layout
    }

    pub fn current_mode(&self) -> VibeMode {
        self.state.borrow().mode
    }

    pub fn current_session_id(&self) -> String {
        self.state.borrow().session_id.clone()
    }

    pub fn is_running(&self) -> bool {
        self.state.borrow().is_running
    }

    pub fn toggle_sidebar(&self) {
        let currently_visible = self.sidebar.root.is_visible();
        self.sidebar_user_pref.set(Some(!currently_visible));
        self.refresh_sidebar_visibility();
    }

    fn refresh_sidebar_visibility(&self) {
        let in_session = self.state.borrow().in_session_view;
        if !in_session {
            self.sidebar.set_visible(false);
            return;
        }
        let show = match self.sidebar_user_pref.get() {
            Some(pref) => pref,
            None => self.last_width.get() >= SIDEBAR_AUTO_HIDE_WIDTH,
        };
        self.sidebar.set_visible(show);
    }

    fn enter_session_view(&self) {
        let mut st = self.state.borrow_mut();
        if !st.in_session_view {
            st.in_session_view = true;
            drop(st);
            self.home.set_visible(false);
            self.composer.set_home_mode(false);
            self.header.set_visible(true);
            self.session_body.visible(true);
            self.refresh_sidebar_visibility();
        }
    }

    fn enter_home_view(&self) {
        self.state.borrow_mut().in_session_view = false;
        self.header.set_visible(false);
        self.session_body.visible(false);
        self.sidebar.set_visible(false);
        self.home.set_visible(true);
        self.composer.set_home_mode(true);
    }

    pub fn apply_event(&self, event: UiEvent) {
        match event {
            UiEvent::SessionReady {
                session_id,
                title,
                messages,
                checkpoints,
                mode,
                model_id,
                context_window,
                git,
            } => {
                {
                    let mut st = self.state.borrow_mut();
                    st.session_id = session_id.clone();
                    st.title = title.clone();
                    st.mode = mode;
                    st.model_id = model_id.clone();
                    st.context_window = context_window;
                    st.checkpoints = checkpoints;
                    st.git = git.clone();
                    st.is_running = false;
                }
                self.header.set_session(&title, &session_id);
                self.header.set_tokens(0, context_window);
                self.sidebar.update_mode(mode);
                self.sidebar.update_model(&model_id);
                self.sidebar
                    .update_session_meta(&session_id, checkpoints, &git);
                self.sidebar.update_modified_files(&[]);
                self.composer.set_mode(mode);
                self.composer.set_model(&model_id);
                self.composer.set_running(false);
                let cwd = self.config.borrow().cwd.clone();
                self.home.update_workspace(&cwd, &git);
                self.app.set_title(&format!("loccle — {title}"));
                register_program_resume(&self.app, &session_id, &cwd, false);
                report_program_status(&self.app, ProgramState::Idle, &title, "Ready");

                if messages.is_empty() {
                    self.timeline.clear();
                    self.enter_home_view();
                } else {
                    self.enter_session_view();
                    self.timeline.replay_history(&messages, mode);
                }
                self.composer.focus();
            }
            UiEvent::RunStarted { .. } => {
                self.state.borrow_mut().is_running = true;
                self.enter_session_view();
                self.composer.set_running(true);
                let title = self.state.borrow().title.clone();
                report_program_status(&self.app, ProgramState::Working, &title, "Agent running");
            }
            UiEvent::UserMessage {
                text,
                steered,
                turn_number,
            } => {
                self.enter_session_view();
                let (mode, should_update_title, session_id) = {
                    let mut st = self.state.borrow_mut();
                    let update_title = st.title == "New session" && !steered;
                    if update_title {
                        let first = text.lines().next().unwrap_or("").trim();
                        st.title = if first.chars().count() > 54 {
                            let mut s: String = first.chars().take(53).collect();
                            s.push('…');
                            s
                        } else if first.is_empty() {
                            "Session".to_string()
                        } else {
                            first.to_string()
                        };
                    }
                    (st.mode, update_title, st.session_id.clone())
                };
                if should_update_title {
                    let title = self.state.borrow().title.clone();
                    self.header.set_session(&title, &session_id);
                }
                self.timeline
                    .add_user_message(&text, mode, steered, turn_number);
            }
            UiEvent::StreamingDelta { text, reasoning } => {
                self.enter_session_view();
                self.timeline.append_streaming(&text, &reasoning);
            }
            UiEvent::AssistantTurnSealed => {
                self.timeline.seal_assistant();
            }
            UiEvent::ToolStarted {
                tool_call_id,
                tool_name,
                summary,
                diffs,
                commands,
            } => {
                self.enter_session_view();
                self.timeline
                    .add_tool_started(&tool_call_id, &tool_name, &summary, &diffs, &commands);
            }
            UiEvent::ToolFinished {
                tool_call_id,
                tool_name,
                is_error,
                duration_ms,
                output,
                diffs,
                modified_files,
            } => {
                self.timeline.finish_tool(
                    &tool_call_id,
                    &tool_name,
                    is_error,
                    duration_ms,
                    &output,
                    &diffs,
                );
                self.sidebar.update_modified_files(&modified_files);
            }
            UiEvent::ApprovalRequested(pending) => {
                self.enter_session_view();
                let summary = pending.summary.clone();
                self.dock.show_approval(pending);
                let title = self.state.borrow().title.clone();
                report_program_status(
                    &self.app,
                    ProgramState::Blocked(Some(ProgramKind::Permission)),
                    &title,
                    &summary,
                );
            }
            UiEvent::QuestionRequested(pending) => {
                self.enter_session_view();
                let q = pending.question.clone();
                self.dock.show_question(pending);
                let title = self.state.borrow().title.clone();
                report_program_status(
                    &self.app,
                    ProgramState::Blocked(Some(ProgramKind::Question)),
                    &title,
                    &q,
                );
            }
            UiEvent::UsageUpdated {
                input_tokens,
                output_tokens,
                reasoning_tokens,
                total_tokens,
            } => {
                let cw = self.state.borrow().context_window;
                self.header.set_tokens(total_tokens, cw);
                self.sidebar.update_usage(
                    input_tokens,
                    output_tokens,
                    reasoning_tokens,
                    total_tokens,
                    cw,
                );
            }
            UiEvent::StatusNotice(msg) => {
                self.composer.set_status_notice(&msg);
            }
            UiEvent::ModeChanged(mode) => {
                self.state.borrow_mut().mode = mode;
                self.composer.set_mode(mode);
                self.sidebar.update_mode(mode);
            }
            UiEvent::ModelChanged {
                model_id,
                context_window,
            } => {
                {
                    let mut st = self.state.borrow_mut();
                    st.model_id = model_id.clone();
                    st.context_window = context_window;
                }
                self.composer.set_model(&model_id);
                self.sidebar.update_model(&model_id);
            }
            UiEvent::SessionList(sessions) => {
                self.modal.open_session_picker(&sessions);
            }
            UiEvent::SessionSearchResults { query, hits } => {
                self.modal.open_session_search_results(&query, &hits);
            }
            UiEvent::CheckpointList(checkpoints) => {
                self.modal.open_rewind_picker(&checkpoints);
            }
            UiEvent::CheckpointRestored {
                run_count,
                restore_workspace,
                messages,
                checkpoints,
                git,
            } => {
                let (session_id, mode) = {
                    let mut st = self.state.borrow_mut();
                    st.checkpoints = checkpoints;
                    st.git = git.clone();
                    (st.session_id.clone(), st.mode)
                };
                self.sidebar
                    .update_session_meta(&session_id, checkpoints, &git);
                if restore_workspace {
                    self.sidebar.update_modified_files(&[]);
                    self.file_index.scan_async();
                }
                self.home
                    .update_workspace(&self.config.borrow().cwd, &git);

                self.enter_session_view();
                self.timeline.replay_history(&messages, mode);
                let scope = if restore_workspace {
                    "chat + workspace files restored"
                } else {
                    "chat trimmed, workspace kept"
                };
                self.timeline
                    .add_notice(&format!("Rewound to turn #{run_count} ({scope})"), false);
                self.composer.focus();
            }
            UiEvent::CompactionDone { summary, .. } => {
                self.enter_session_view();
                self.timeline.add_notice(&summary, false);
                self.composer.set_status_notice("compacted");
            }
            UiEvent::RunFinished {
                status,
                error,
                checkpoints,
                git,
            } => {
                let session_id = {
                    let mut st = self.state.borrow_mut();
                    st.is_running = false;
                    st.checkpoints = checkpoints;
                    st.git = git.clone();
                    st.session_id.clone()
                };
                self.timeline.seal_assistant();
                self.dock.dismiss_if_active();
                self.composer.set_running(false);
                self.sidebar
                    .update_session_meta(&session_id, checkpoints, &git);
                self.home
                    .update_workspace(&self.config.borrow().cwd, &git);
                self.file_index.scan_async();

                let title = self.state.borrow().title.clone();
                if let Some(err) = error {
                    self.timeline.add_notice(&err, true);
                    report_program_status(&self.app, ProgramState::Error, &title, &err);
                } else if matches!(status, loccle::AgentRunStatus::Aborted) {
                    self.timeline.add_notice("Run interrupted by user", false);
                    report_program_status(&self.app, ProgramState::Idle, &title, "Interrupted");
                } else {
                    report_program_status(&self.app, ProgramState::Done, &title, "Done");
                }
                self.composer.focus();
            }
            UiEvent::Error(err) => {
                self.enter_session_view();
                self.timeline.add_notice(&err, true);
                self.composer.set_running(false);
                self.state.borrow_mut().is_running = false;
                let title = self.state.borrow().title.clone();
                report_program_status(&self.app, ProgramState::Error, &title, &err);
            }
        }
    }

    pub fn replay_items(&self, items: &[ReplayItem]) {
        let mode = self.current_mode();
        self.enter_session_view();
        self.timeline.replay_history(items, mode);
    }
}

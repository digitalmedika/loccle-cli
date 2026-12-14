use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use loccle::core::{
    AutomationOptions, AutomationRunRequest, AutomationRunStatus, CronRunRecord, CronSpecMode,
    CronSpecModelSelection, ListRunsOptions, ListSchedulesOptions, LoccleCore, LoccleCoreOptions,
    ScheduleCreateInput, ScheduleRecord, ScheduleService, ScheduleUpdateInput, SessionStore,
    SqliteCronStore, SqliteSessionPersistence, apply_patch_tool_with_options,
    editor_tool_with_options, fetch_web_content_tool, read_files_tool_with_options,
    run_commands_tool, search_codebase_tool, skills_tool_for_workspace, submit_and_exit_tool,
};
use loccle::{AgentConfig, AgentTool, CompletionPolicy, ToolPolicy};
use serde_json::{Map, Value, json};

use crate::cli::{Cli, CliScheduleMode, ScheduleArgs, ScheduleCommand};
use crate::config::{AppConfig, EditToolKind};
use crate::modes::VibeMode;
use crate::workspace::git_info::GitInfo;

fn to_cron_mode(mode: CliScheduleMode) -> CronSpecMode {
    match mode {
        CliScheduleMode::Act => CronSpecMode::Act,
        CliScheduleMode::Plan => CronSpecMode::Plan,
        CliScheduleMode::Yolo => CronSpecMode::Yolo,
    }
}

/// Resolve the cron directory storing specs, reports, and `cron.db`.
pub fn resolve_cron_dir(config: &AppConfig, explicit: Option<&Path>) -> PathBuf {
    match explicit {
        Some(path) => path.to_path_buf(),
        None => config.data_dir.join("cron"),
    }
}

fn open_cron_store(cron_dir: &Path) -> Result<Arc<SqliteCronStore>, Box<dyn std::error::Error>> {
    std::fs::create_dir_all(cron_dir)?;
    let store = SqliteCronStore::open(cron_dir.join("cron.db"))?;
    Ok(Arc::new(store))
}

fn open_session_store(config: &AppConfig) -> SessionStore {
    let sessions_dir = config.sessions_dir();
    let _ = std::fs::create_dir_all(&sessions_dir);
    match SqliteSessionPersistence::open(sessions_dir.join("sessions.db")) {
        Ok(adapter) => SessionStore::with_persistence_adapter(&sessions_dir, adapter),
        Err(_) => SessionStore::new(&sessions_dir),
    }
}

fn parse_tags(raw: Option<&str>) -> Option<Vec<String>> {
    let tags: Vec<String> = raw?
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .collect();
    (!tags.is_empty()).then_some(tags)
}

fn parse_metadata_json(raw: Option<&str>) -> Result<Option<Map<String, Value>>, String> {
    let Some(text) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let val: Value = serde_json::from_str(text)
        .map_err(|e| format!("invalid --metadata-json: {e}"))?;
    match val {
        Value::Object(map) => Ok(Some(map)),
        _ => Err("--metadata-json must be a JSON object".into()),
    }
}

fn build_headless_agent_config(
    config: &AppConfig,
    request: &AutomationRunRequest,
) -> Result<AgentConfig, String> {
    let workspace = &request.workspace_root;
    let git = GitInfo::detect(workspace);
    let vibe_mode = match request.mode {
        CronSpecMode::Plan => VibeMode::Plan,
        CronSpecMode::Act | CronSpecMode::Yolo => VibeMode::Auto,
    };

    let fs_opts = config.fs_tool_options();
    let edit_tool: Arc<dyn AgentTool> = match config.edit_tool {
        EditToolKind::ApplyPatch => apply_patch_tool_with_options(fs_opts.clone()).arced(),
        EditToolKind::Editor => editor_tool_with_options(fs_opts.clone()).arced(),
    };

    let mut tools: Vec<Arc<dyn AgentTool>> = vec![
        read_files_tool_with_options(fs_opts).arced(),
        search_codebase_tool().arced(),
        fetch_web_content_tool().arced(),
        skills_tool_for_workspace(workspace).arced(),
    ];
    if request.mode == CronSpecMode::Yolo {
        tools.push(submit_and_exit_tool().arced());
    }
    if vibe_mode != VibeMode::Plan {
        tools.push(edit_tool);
        tools.push(run_commands_tool().arced());
    }

    let mut policies: HashMap<String, ToolPolicy> =
        vibe_mode.tool_policies(config.edit_tool, &HashSet::new());
    if vibe_mode != VibeMode::Plan {
        policies.insert("*".into(), ToolPolicy::auto_approved());
    }

    let mut tool_context_metadata = Map::new();
    tool_context_metadata.insert(
        "modelSupportsImages".into(),
        Value::Bool(config.supports_images),
    );

    let provider_id = request
        .spec
        .provider_id
        .clone()
        .unwrap_or_else(|| config.provider_id.clone());
    let model_id = request
        .spec
        .model_id
        .clone()
        .unwrap_or_else(|| config.model_id.clone());

    let completion_policy = if request.mode == CronSpecMode::Yolo {
        Some(CompletionPolicy::require_tool())
    } else {
        None
    };

    Ok(AgentConfig {
        provider_id,
        model_id,
        api_key: config.api_key.clone(),
        base_url: Some(config.base_url.clone()),
        cwd: Some(workspace.clone()),
        system_prompt: Some(config.build_system_prompt(vibe_mode, &git)),
        tools,
        tool_policies: policies,
        tool_context_metadata: Some(tool_context_metadata),
        completion_policy,
        max_iterations: Some(request.spec.max_iterations.unwrap_or(config.max_iterations)),
        ..Default::default()
    })
}

fn print_json(value: &impl serde::Serialize) -> Result<(), Box<dyn std::error::Error>> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}

fn print_schedule_detail(s: &ScheduleRecord) {
    println!("Schedule: {} ({})", s.name, s.schedule_id);
    println!("  Status:    {}", if s.enabled { "enabled" } else { "paused" });
    if s.schedule_type == "once" {
        println!(
            "  Type:      once (run_at: {})",
            s.run_at.as_deref().unwrap_or("-")
        );
    } else {
        match &s.timezone {
            Some(tz) => println!("  Cron:      {} ({tz})", s.cron_pattern),
            None => println!("  Cron:      {} (local)", s.cron_pattern),
        }
    }
    println!("  Workspace: {}", s.workspace_root);
    if let Some(mode) = s.mode {
        println!("  Mode:      {}", mode.as_str());
    }
    if let Some(next) = &s.next_run_at {
        println!("  Next run:  {next}");
    }
    if let Some(last) = &s.last_run_at {
        println!("  Last run:  {last}");
    }
    if let Some(tags) = &s.tags {
        if !tags.is_empty() {
            println!("  Tags:      {}", tags.join(", "));
        }
    }
    println!("  Prompt:    {}", s.prompt);
}

fn print_schedules_table(schedules: &[ScheduleRecord]) {
    if schedules.is_empty() {
        println!("No schedules found.");
        return;
    }
    println!(
        "{:<24} {:<22} {:<18} {:<8} {:<24} {}",
        "ID", "NAME", "SCHEDULE", "STATUS", "NEXT RUN", "WORKSPACE"
    );
    for s in schedules {
        let sched = if s.schedule_type == "once" {
            "once".to_string()
        } else {
            s.cron_pattern.clone()
        };
        let status = if s.enabled { "enabled" } else { "paused" };
        let next = s.next_run_at.as_deref().unwrap_or("-");
        println!(
            "{:<24} {:<22} {:<18} {:<8} {:<24} {}",
            truncate(&s.schedule_id, 24),
            truncate(&s.name, 22),
            truncate(&sched, 18),
            status,
            truncate(next, 24),
            s.workspace_root
        );
    }
}

fn print_runs_table(runs: &[CronRunRecord]) {
    if runs.is_empty() {
        println!("No runs found.");
        return;
    }
    println!(
        "{:<28} {:<10} {:<10} {:<24} {}",
        "RUN ID", "TRIGGER", "STATUS", "SCHEDULED FOR", "REPORT / ERROR"
    );
    for r in runs {
        let detail = r
            .error
            .as_deref()
            .or(r.report_path.as_deref())
            .unwrap_or("-");
        println!(
            "{:<28} {:<10} {:<10} {:<24} {}",
            truncate(&r.run_id, 28),
            r.trigger_kind.as_str(),
            r.status.as_str(),
            truncate(r.scheduled_for.as_deref().unwrap_or("-"), 24),
            detail
        );
    }
}

fn truncate(value: &str, max: usize) -> String {
    if value.chars().count() <= max {
        value.to_string()
    } else if max <= 1 {
        "…".to_string()
    } else {
        let mut s: String = value.chars().take(max - 1).collect();
        s.push('…');
        s
    }
}

async fn create_core_for_execution(
    config: &AppConfig,
    cron_dir: PathBuf,
    poll_interval_ms: Option<u64>,
    lease_seconds: Option<u64>,
    max_concurrency: Option<usize>,
    auto_start: bool,
) -> Result<LoccleCore, Box<dyn std::error::Error>> {
    let cfg = config.clone();
    let session_store = open_session_store(config);
    let core = LoccleCore::create(LoccleCoreOptions {
        client_name: Some("loccle-cli-scheduler".into()),
        workspace_root: Some(config.cwd.clone()),
        session_store: Some(session_store),
        agent_config_factory: Some(Arc::new(move |req| build_headless_agent_config(&cfg, req))),
        automation: AutomationOptions {
            cron_specs_dir: Some(cron_dir.clone()),
            db_path: Some(cron_dir.join("cron.db")),
            poll_interval_ms,
            claim_lease_seconds: lease_seconds,
            global_max_concurrency: max_concurrency,
            auto_start,
            ..Default::default()
        }
        .into(),
        ..Default::default()
    })
    .await?;
    Ok(core)
}

/// Dispatch all `loccle schedule <subcommand>` operations.
pub async fn run_schedule_command(
    config: &AppConfig,
    cli: &Cli,
    args: &ScheduleArgs,
) -> Result<i32, Box<dyn std::error::Error>> {
    let cron_dir = resolve_cron_dir(config, args.cron_dir.as_deref());
    let as_json = args.json;

    match &args.action {
        ScheduleCommand::Create {
            name,
            cron,
            run_at,
            prompt,
            workspace,
            timezone,
            schedule_mode,
            system_prompt,
            timeout,
            max_parallel,
            tags,
            disabled,
            metadata_json,
        } => {
            if cron.is_none() && run_at.is_none() {
                eprintln!("error: either --cron <pattern> or --run-at <iso> is required");
                return Ok(1);
            }
            let metadata = match parse_metadata_json(metadata_json.as_deref()) {
                Ok(m) => m,
                Err(msg) => {
                    eprintln!("error: {msg}");
                    return Ok(1);
                }
            };
            let ws_path = workspace.as_ref().unwrap_or(&config.cwd);
            let workspace_root = ws_path
                .canonicalize()
                .unwrap_or_else(|_| ws_path.clone())
                .to_string_lossy()
                .to_string();

            let model_selection = if cli.provider.is_some() || cli.model.is_some() {
                Some(CronSpecModelSelection {
                    provider_id: cli.provider.clone(),
                    model_id: cli.model.clone(),
                })
            } else {
                None
            };

            let effective_mode = match schedule_mode {
                Some(m) => to_cron_mode(*m),
                None if cli.mode == Some(crate::cli::CliMode::Plan) => CronSpecMode::Plan,
                None => CronSpecMode::Yolo,
            };

            let store = open_cron_store(&cron_dir)?;
            let service = ScheduleService::new(store);
            let created = match service.create_schedule(ScheduleCreateInput {
                schedule_id: None,
                name: name.clone(),
                prompt: prompt.clone(),
                workspace_root,
                run_at: run_at.clone(),
                cron_pattern: cron.clone(),
                timezone: timezone.clone(),
                enabled: Some(!*disabled),
                mode: Some(effective_mode),
                system_prompt: system_prompt.clone(),
                model_selection,
                max_iterations: cli.max_iterations,
                timeout_seconds: *timeout,
                max_parallel: Some((*max_parallel).max(1)),
                tags: parse_tags(tags.as_deref()),
                metadata,
            }) {
                Ok(rec) => rec,
                Err(err) => {
                    eprintln!("error: {err}");
                    return Ok(1);
                }
            };

            if as_json {
                print_json(&created)?;
            } else {
                print_schedule_detail(&created);
            }
            Ok(0)
        }
        ScheduleCommand::List {
            enabled,
            disabled,
            tags,
            workspace,
            limit,
        } => {
            let store = open_cron_store(&cron_dir)?;
            let service = ScheduleService::new(store);
            let enabled_filter = if *enabled {
                Some(true)
            } else if *disabled {
                Some(false)
            } else {
                None
            };
            let ws_filter = workspace.as_ref().map(|p| {
                p.canonicalize()
                    .unwrap_or_else(|_| p.clone())
                    .to_string_lossy()
                    .to_string()
            });
            let schedules = service.list_schedules(&ListSchedulesOptions {
                enabled: enabled_filter,
                limit: Some(*limit),
                tags: parse_tags(tags.as_deref()),
                workspace_root: ws_filter,
            })?;
            if as_json {
                print_json(&schedules)?;
            } else {
                print_schedules_table(&schedules);
            }
            Ok(0)
        }
        ScheduleCommand::Get { schedule_id } => {
            let store = open_cron_store(&cron_dir)?;
            let service = ScheduleService::new(store);
            let Some(record) = service.get_schedule(schedule_id)? else {
                eprintln!("schedule not found: {schedule_id}");
                return Ok(1);
            };
            if as_json {
                print_json(&record)?;
            } else {
                print_schedule_detail(&record);
            }
            Ok(0)
        }
        ScheduleCommand::Update {
            schedule_id,
            name,
            cron,
            run_at,
            prompt,
            timezone,
            clear_timezone,
            schedule_mode,
            system_prompt,
            timeout,
            max_parallel,
            tags,
            enabled,
            disabled,
        } => {
            let store = open_cron_store(&cron_dir)?;
            let service = ScheduleService::new(store);
            let tz_update = if *clear_timezone {
                Some(None)
            } else {
                timezone.as_ref().map(|tz| Some(tz.clone()))
            };
            let enabled_update = if *enabled {
                Some(true)
            } else if *disabled {
                Some(false)
            } else {
                None
            };
            let updated = match service.update_schedule(
                schedule_id,
                ScheduleUpdateInput {
                    name: name.clone(),
                    prompt: prompt.clone(),
                    run_at: run_at.clone(),
                    cron_pattern: cron.clone(),
                    timezone: tz_update,
                    enabled: enabled_update,
                    mode: schedule_mode.map(to_cron_mode),
                    system_prompt: system_prompt.as_ref().map(|s| Some(s.clone())),
                    model_selection: if cli.provider.is_some() || cli.model.is_some() {
                        Some(CronSpecModelSelection {
                            provider_id: cli.provider.clone(),
                            model_id: cli.model.clone(),
                        })
                    } else {
                        None
                    },
                    max_iterations: cli.max_iterations.map(Some),
                    timeout_seconds: timeout.map(Some),
                    max_parallel: *max_parallel,
                    tags: parse_tags(tags.as_deref()),
                    metadata: None,
                },
            ) {
                Ok(Some(rec)) => rec,
                Ok(None) => {
                    eprintln!("schedule not found: {schedule_id}");
                    return Ok(1);
                }
                Err(err) => {
                    eprintln!("error: {err}");
                    return Ok(1);
                }
            };

            if as_json {
                print_json(&updated)?;
            } else {
                print_schedule_detail(&updated);
            }
            Ok(0)
        }
        ScheduleCommand::Pause { schedule_id } => {
            let store = open_cron_store(&cron_dir)?;
            let service = ScheduleService::new(store);
            let Some(record) = service.pause_schedule(schedule_id)? else {
                eprintln!("schedule not found: {schedule_id}");
                return Ok(1);
            };
            if as_json {
                print_json(&record)?;
            } else {
                print_schedule_detail(&record);
            }
            Ok(0)
        }
        ScheduleCommand::Resume { schedule_id } => {
            let store = open_cron_store(&cron_dir)?;
            let service = ScheduleService::new(store);
            let Some(record) = service.resume_schedule(schedule_id)? else {
                eprintln!("schedule not found: {schedule_id}");
                return Ok(1);
            };
            if as_json {
                print_json(&record)?;
            } else {
                print_schedule_detail(&record);
            }
            Ok(0)
        }
        ScheduleCommand::Delete { schedule_id } => {
            let store = open_cron_store(&cron_dir)?;
            let service = ScheduleService::new(store);
            let deleted = service.delete_schedule(schedule_id)?;
            if as_json {
                print_json(&json!({ "deleted": deleted, "scheduleId": schedule_id }))?;
            } else if deleted {
                println!("Deleted schedule: {schedule_id}");
            } else {
                eprintln!("schedule not found: {schedule_id}");
            }
            Ok(if deleted { 0 } else { 1 })
        }
        ScheduleCommand::Trigger {
            schedule_id,
            execute,
        } => {
            if *execute {
                let core =
                    create_core_for_execution(config, cron_dir, None, None, Some(1), false).await?;
                let schedules = core.automation().schedules()?;
                let Some(run) = schedules.trigger_schedule_now(schedule_id)? else {
                    eprintln!("schedule not found: {schedule_id}");
                    core.dispose().await;
                    return Ok(1);
                };
                core.automation().tick_and_drain().await?;
                let refreshed = core
                    .automation()
                    .list_runs(&ListRunsOptions {
                        spec_id: Some(run.spec_id.clone()),
                        ..Default::default()
                    })?
                    .into_iter()
                    .find(|r| r.run_id == run.run_id)
                    .unwrap_or(run);
                core.dispose().await;
                if as_json {
                    print_json(&refreshed)?;
                } else {
                    print_runs_table(&[refreshed.clone()]);
                }
                Ok(if refreshed.status == AutomationRunStatus::Done {
                    0
                } else {
                    1
                })
            } else {
                let store = open_cron_store(&cron_dir)?;
                let service = ScheduleService::new(store);
                let Some(run) = service.trigger_schedule_now(schedule_id)? else {
                    eprintln!("schedule not found: {schedule_id}");
                    return Ok(1);
                };
                if as_json {
                    print_json(&run)?;
                } else {
                    println!("Queued manual run {} for schedule {}", run.run_id, schedule_id);
                }
                Ok(0)
            }
        }
        ScheduleCommand::History {
            schedule_id,
            limit,
            status,
        } => {
            let store = open_cron_store(&cron_dir)?;
            let service = ScheduleService::new(store.clone());
            let Some(sched) = service.get_schedule(schedule_id)? else {
                eprintln!("schedule not found: {schedule_id}");
                return Ok(1);
            };
            let statuses = match status.as_deref() {
                None => None,
                Some(raw) => match AutomationRunStatus::parse(raw) {
                    Some(st) => Some(vec![st]),
                    None => {
                        eprintln!(
                            "error: invalid status '{raw}' (expected queued, running, done, failed, or cancelled)"
                        );
                        return Ok(1);
                    }
                },
            };
            let runs = loccle::core::CronStore::list_runs(
                store.as_ref(),
                &ListRunsOptions {
                    spec_id: Some(sched.spec_id),
                    statuses,
                    limit: Some(*limit),
                },
            )?;
            if as_json {
                print_json(&runs)?;
            } else {
                print_runs_table(&runs);
            }
            Ok(0)
        }
        ScheduleCommand::Active => {
            let store = open_cron_store(&cron_dir)?;
            let runs = loccle::core::CronStore::list_runs(
                store.as_ref(),
                &ListRunsOptions {
                    spec_id: None,
                    statuses: Some(vec![AutomationRunStatus::Running]),
                    limit: Some(200),
                },
            )?;
            if as_json {
                print_json(&runs)?;
            } else {
                print_runs_table(&runs);
            }
            Ok(0)
        }
        ScheduleCommand::Upcoming { limit } => {
            let store = open_cron_store(&cron_dir)?;
            let runs = loccle::core::CronStore::list_runs(
                store.as_ref(),
                &ListRunsOptions {
                    spec_id: None,
                    statuses: Some(vec![AutomationRunStatus::Queued]),
                    limit: Some(*limit),
                },
            )?;
            if as_json {
                print_json(&runs)?;
            } else {
                print_runs_table(&runs);
            }
            Ok(0)
        }
        ScheduleCommand::Daemon {
            poll_interval_ms,
            lease_seconds,
            max_concurrency,
            once,
        } => {
            let core = create_core_for_execution(
                config,
                cron_dir.clone(),
                Some(*poll_interval_ms),
                Some(*lease_seconds),
                Some(*max_concurrency),
                !*once,
            )
            .await?;

            if *once {
                core.automation().reconcile_now().await?;
                core.automation().tick_and_drain().await?;
                let runs = core
                    .automation()
                    .list_runs(&ListRunsOptions {
                        limit: Some(50),
                        ..Default::default()
                    })?;
                if as_json {
                    print_json(&runs)?;
                } else {
                    print_runs_table(&runs);
                }
                core.dispose().await;
                return Ok(0);
            }

            let specs_count = core
                .automation()
                .list_specs(&loccle::core::ListSpecsOptions::default())?
                .len();
            eprintln!(
                "[loccle] scheduler daemon started (dir={}, specs={}, poll={}ms, concurrency={}). Press Ctrl+C to stop.",
                cron_dir.display(),
                specs_count,
                poll_interval_ms,
                max_concurrency
            );
            let _ = tokio::signal::ctrl_c().await;
            eprintln!("\n[loccle] stopping scheduler daemon...");
            core.dispose().await;
            Ok(0)
        }
    }
}

use std::fs;
use std::process::Command;

use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn loccle_cmd(data_dir: &std::path::Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_loccle"));
    cmd.env("LOCCLE_DATA_DIR", data_dir);
    cmd
}

#[test]
fn schedule_cli_create_list_update_pause_resume_trigger_and_delete() {
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().join("data");
    let repo = dir.path().join("repo");
    let project = dir.path().join("project");
    fs::create_dir_all(&repo).unwrap();
    fs::create_dir_all(&project).unwrap();

    // 1. Daily at 9 AM on weekdays
    let out1 = loccle_cmd(&data_dir)
        .args([
            "schedule",
            "create",
            "PR summary",
            "--cron",
            "0 9 * * MON-FRI",
            "--prompt",
            "List all open PRs, their review status, and any that have been open more than 3 days",
            "--workspace",
            repo.to_str().unwrap(),
            "--tags",
            "daily,pr",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        out1.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out1.stderr)
    );
    let pr_sched: Value = serde_json::from_slice(&out1.stdout).unwrap();
    let pr_id = pr_sched["scheduleId"].as_str().unwrap().to_string();
    assert_eq!(pr_sched["name"], "PR summary");
    assert_eq!(pr_sched["cronPattern"], "0 9 * * MON-FRI");
    assert_eq!(pr_sched["enabled"], true);

    // 2. Every 6 hours
    let out2 = loccle_cmd(&data_dir)
        .args([
            "schedule",
            "create",
            "Health check",
            "--cron",
            "0 */6 * * *",
            "--prompt",
            "Run the test suite and report any failures",
            "--workspace",
            project.to_str().unwrap(),
            "--timezone",
            "Asia/Jakarta",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        out2.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out2.stderr)
    );
    let health_sched: Value = serde_json::from_slice(&out2.stdout).unwrap();
    assert_eq!(health_sched["cronPattern"], "0 */6 * * *");
    assert_eq!(health_sched["timezone"], "Asia/Jakarta");

    // 3. Monday mornings
    let out3 = loccle_cmd(&data_dir)
        .args([
            "schedule",
            "create",
            "Weekly digest",
            "--cron",
            "0 8 * * MON",
            "--prompt",
            "Summarize last week's commits, PRs merged, and issues closed",
            "--workspace",
            repo.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        out3.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out3.stderr)
    );
    let stdout3 = String::from_utf8_lossy(&out3.stdout);
    assert!(stdout3.contains("Weekly digest"));
    assert!(stdout3.contains("0 8 * * MON"));

    // List all 3 schedules
    let list_out = loccle_cmd(&data_dir)
        .args(["schedule", "list", "--json"])
        .output()
        .unwrap();
    assert!(list_out.status.success());
    let listed: Value = serde_json::from_slice(&list_out.stdout).unwrap();
    assert_eq!(listed.as_array().unwrap().len(), 3);

    // Filter by tag
    let tagged_out = loccle_cmd(&data_dir)
        .args(["schedule", "list", "--tags", "pr", "--json"])
        .output()
        .unwrap();
    assert!(tagged_out.status.success());
    let tagged: Value = serde_json::from_slice(&tagged_out.stdout).unwrap();
    assert_eq!(tagged.as_array().unwrap().len(), 1);
    assert_eq!(tagged[0]["scheduleId"], pr_id);

    // Get, pause, resume, update
    let pause_out = loccle_cmd(&data_dir)
        .args(["schedule", "pause", &pr_id, "--json"])
        .output()
        .unwrap();
    assert!(pause_out.status.success());
    let paused: Value = serde_json::from_slice(&pause_out.stdout).unwrap();
    assert_eq!(paused["enabled"], false);

    let resume_out = loccle_cmd(&data_dir)
        .args(["schedule", "resume", &pr_id, "--json"])
        .output()
        .unwrap();
    assert!(resume_out.status.success());
    let resumed: Value = serde_json::from_slice(&resume_out.stdout).unwrap();
    assert_eq!(resumed["enabled"], true);

    let update_out = loccle_cmd(&data_dir)
        .args([
            "schedule",
            "update",
            &pr_id,
            "--name",
            "PR summary v2",
            "--cron",
            "30 9 * * MON-FRI",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(update_out.status.success());
    let updated: Value = serde_json::from_slice(&update_out.stdout).unwrap();
    assert_eq!(updated["name"], "PR summary v2");
    assert_eq!(updated["cronPattern"], "30 9 * * MON-FRI");

    // Trigger queues a manual run visible in upcoming & history
    let trig_out = loccle_cmd(&data_dir)
        .args(["schedule", "trigger", &pr_id, "--json"])
        .output()
        .unwrap();
    assert!(trig_out.status.success());
    let queued_run: Value = serde_json::from_slice(&trig_out.stdout).unwrap();
    assert_eq!(queued_run["triggerKind"], "manual");
    assert_eq!(queued_run["status"], "queued");

    let upcoming_out = loccle_cmd(&data_dir)
        .args(["schedule", "upcoming", "--json"])
        .output()
        .unwrap();
    assert!(upcoming_out.status.success());
    let upcoming: Value = serde_json::from_slice(&upcoming_out.stdout).unwrap();
    assert_eq!(upcoming.as_array().unwrap().len(), 1);

    let hist_out = loccle_cmd(&data_dir)
        .args(["schedule", "history", &pr_id, "--json"])
        .output()
        .unwrap();
    assert!(hist_out.status.success());
    let hist: Value = serde_json::from_slice(&hist_out.stdout).unwrap();
    assert_eq!(hist.as_array().unwrap().len(), 1);

    // Invalid cron fails with non-zero exit code
    let bad_out = loccle_cmd(&data_dir)
        .args([
            "schedule",
            "create",
            "Bad",
            "--cron",
            "not a cron",
            "--prompt",
            "fail",
        ])
        .output()
        .unwrap();
    assert!(!bad_out.status.success());

    // Delete
    let del_out = loccle_cmd(&data_dir)
        .args(["schedule", "delete", &pr_id, "--json"])
        .output()
        .unwrap();
    assert!(del_out.status.success());
    let del: Value = serde_json::from_slice(&del_out.stdout).unwrap();
    assert_eq!(del["deleted"], true);
}

#[tokio::test]
async fn schedule_daemon_once_executes_against_local_mock_sse_server() {
    // Local OpenAI-compatible mock SSE server returning a clean text completion (act mode)
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        if let Ok((mut stream, _)) = listener.accept().await {
            let mut buf = [0u8; 8192];
            let _ = stream.read(&mut buf).await;
            let sse = concat!(
                "data: {\"id\":\"chatcmpl-1\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"All tests passed!\"}}]}\n\n",
                "data: {\"id\":\"chatcmpl-1\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":20,\"completion_tokens\":6}}\n\n",
                "data: [DONE]\n\n"
            );
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
                sse.len(),
                sse
            );
            let _ = stream.write_all(resp.as_bytes()).await;
            let _ = stream.shutdown().await;
        }
    });

    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().join("data");
    let repo = dir.path().join("repo");
    fs::create_dir_all(&repo).unwrap();

    // Create schedule in `act` mode (doesn't require submit_and_exit tool call)
    let created = loccle_cmd(&data_dir)
        .args([
            "schedule",
            "create",
            "Health check",
            "--cron",
            "0 */6 * * *",
            "--prompt",
            "Run the test suite and report any failures",
            "--workspace",
            repo.to_str().unwrap(),
            "--schedule-mode",
            "act",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(created.status.success());
    let sched: Value = serde_json::from_slice(&created.stdout).unwrap();
    let sched_id = sched["scheduleId"].as_str().unwrap().to_string();

    // Queue a manual run, then run `loccle schedule daemon --once` against the mock server
    let trig = loccle_cmd(&data_dir)
        .args(["schedule", "trigger", &sched_id])
        .output()
        .unwrap();
    assert!(trig.status.success());

    let base_url = format!("http://{addr}/v1");
    let daemon_out = tokio::task::spawn_blocking(move || {
        loccle_cmd(&data_dir)
            .args([
                "--provider",
                "openai-compatible",
                "--provider-url",
                &base_url,
                "--model",
                "mock-model",
                "--api-key",
                "test-key",
                "schedule",
                "daemon",
                "--once",
                "--json",
            ])
            .output()
            .unwrap()
    })
    .await
    .unwrap();

    assert!(
        daemon_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&daemon_out.stderr)
    );
    let runs: Value = serde_json::from_slice(&daemon_out.stdout).unwrap();
    assert_eq!(runs[0]["status"], "done");
    let report_path = runs[0]["reportPath"].as_str().unwrap();
    let report = fs::read_to_string(report_path).unwrap();
    assert!(report.contains("All tests passed!"));

    let _ = server.await;
}

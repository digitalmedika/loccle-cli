use clap::Parser;

use loccle_cli::cli::{Cli, Command};
use loccle_cli::config::AppConfig;
use loccle_cli::headless::run_headless;
use loccle_cli::schedule::run_schedule_command;
use loccle_cli::ui::inline::run_inline_tui;
use loccle_cli::ui::run_tui;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Capture and clear OSC7577_TOKEN before any background threads start (OpenTUI protocol).
    let osc7577_token = std::env::var("OSC7577_TOKEN").ok();
    // SAFETY: No other threads have been spawned yet in `main`.
    unsafe { std::env::remove_var("OSC7577_TOKEN") };

    let cli = Cli::parse();
    let config = AppConfig::load(&cli)?;

    match &cli.command {
        Some(Command::Run { prompt }) => {
            let prompt_text = prompt.join(" ");
            let rt = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()?;
            let code = rt.block_on(run_headless(&config, &prompt_text))?;
            if code != 0 {
                std::process::exit(code);
            }
            Ok(())
        }
        Some(Command::Schedule(args)) => {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()?;
            let code = rt.block_on(run_schedule_command(&config, &cli, args))?;
            if code != 0 {
                std::process::exit(code);
            }
            Ok(())
        }
        None => {
            let initial_prompt = cli.initial_prompt();
            if cli.inline {
                run_inline_tui(config, initial_prompt, osc7577_token)?;
            } else {
                run_tui(config, initial_prompt, osc7577_token)?;
            }
            Ok(())
        }
    }
}

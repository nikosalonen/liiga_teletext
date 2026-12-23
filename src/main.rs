// src/main.rs
mod app;
mod cli;
mod commands;
mod config;
mod constants;
mod data_fetcher;
mod error;
mod local_time;
mod logging;
mod self_update;
mod teletext_ui;
mod timezone_check;
mod ui;
mod version;

#[cfg(test)]
#[allow(dead_code)] // Shared with integration tests; the binary's own tests use only part of it
mod testing_utils;

use clap::Parser;
use cli::Args;
use commands::OnceOutcome;
use config::Config;
use error::AppError;

#[tokio::main]
async fn main() -> Result<(), AppError> {
    let args = Args::parse();

    // Validate argument combinations
    commands::validate_args(&args)?;

    // Before logging setup: that logs a line `--version` doesn't need
    if args.version {
        return commands::handle_version_command().await;
    }

    // Set up logging configuration
    let (log_file_path, _guard) = logging::setup_logging(&args).await?;
    tracing::info!("Logs are being written to: {log_file_path}");

    if args.update {
        // Returning the error from `main` would print its Debug form
        // (`Error: SelfUpdate("...")`). Print the readable message instead.
        // Drop the log guard first, because `exit` skips destructors.
        return match commands::handle_update_command().await {
            Ok(()) => Ok(()),
            Err(e) => {
                eprintln!("{e}");
                drop(_guard);
                std::process::exit(1);
            }
        };
    }

    // Handle configuration operations without version check
    if args.list_config {
        return commands::handle_list_config_command().await;
    }

    // Handle configuration updates
    if args.new_api_domain.is_some()
        || args.new_log_file_path.is_some()
        || args.clear_log_file_path
        || args.black_background.is_some()
    {
        return commands::handle_config_update_command(&args).await;
    }

    // Every game time is shown in local_time::zone(). A TZ that forces UTC or
    // can't be read, or unreadable zone data, can make that the wrong zone.
    // Catch that here so a whole page of shifted times is reported rather than
    // displayed as if it were correct.
    let timezone_problem = timezone_check::check();
    if let Some(problem) = &timezone_problem {
        tracing::warn!("Timezone problem: {}", problem.message());
    }

    // Check for new version in the background for non-config operations
    let version_check = version::spawn_version_check();

    // Load config first to fail early if there's an issue
    let config = Config::load().await?;
    teletext_ui::set_black_background(config.black_background);

    if args.reset_cache {
        let count = data_fetcher::cache::clear_all_cache_files().await;
        println!("Cleared {count} player cache file(s).");
    }

    if args.once {
        // Safe to print now: --once never takes over the terminal.
        if let Some(problem) = &timezone_problem {
            eprintln!("WARNING: {}", problem.message());
        }
        return match commands::handle_once_command(&args, version_check).await? {
            OnceOutcome::Shown => Ok(()),
            // The user has already been told. As above, drop the guard first.
            OnceOutcome::FetchFailed => {
                drop(_guard);
                std::process::exit(1);
            }
        };
    }

    // Interactive mode. The warning is handed over rather than printed here
    // because the alternate screen would wipe anything written before it opens.
    app::run_interactive(&args, version_check, timezone_problem).await
}

use crate::cli::Args;
use crate::config::Config;
use crate::config::user_prompts::{prompt_for_api_domain, test_api_with_animation};
use crate::data_fetcher::models::DayGames;
use crate::data_fetcher::{fetch_day_games, is_historical_date};
use crate::error::AppError;
use crate::self_update::{self, UpdateOutcome};
use crate::teletext_ui::TeletextPage;
use crate::ui::format_date_for_display;
use crate::ui::interactive::navigation_manager;
use crate::version;
use chrono::{Local, Utc};
use crossterm::{execute, terminal::SetTitle};
use std::io::{IsTerminal, stdout};

/// Validates command line argument combinations.
///
/// Returns an error if incompatible arguments are used together.
pub fn validate_args(args: &Args) -> Result<(), AppError> {
    if args.compact && args.wide {
        return Err(AppError::config_error(
            "Cannot use both compact (-c) and wide (-w) modes simultaneously",
        ));
    }
    let other_command = args.once
        || args.version
        || args.list_config
        || args.reset_cache
        || args.new_api_domain.is_some()
        || args.new_log_file_path.is_some()
        || args.clear_log_file_path;
    if args.update && other_command {
        return Err(AppError::config_error(
            "--update cannot be combined with other commands",
        ));
    }
    Ok(())
}

/// Handles the --version command.
///
/// In a terminal, shows the logo and a box with the version, platform and
/// update status. Otherwise prints only `liiga_teletext <version>`.
pub async fn handle_version_command() -> Result<(), AppError> {
    // Piped or captured by a script: one plain line, no escape codes and no
    // network call
    if !stdout().is_terminal() {
        println!("{}", version::plain_version());
        return Ok(());
    }

    execute!(stdout(), SetTitle("SM-LIIGA 221"))?;
    version::print_logo();

    let latest = version::fetch_latest_version(version::CRATES_IO_BASE).await;
    version::print_version_box(latest.as_ref().ok());
    if let Err(e) = latest {
        eprintln!("Failed to check for updates: {e}");
    }

    Ok(())
}

/// Handles the --update command.
pub async fn handle_update_command() -> Result<(), AppError> {
    match self_update::run_update().await? {
        UpdateOutcome::AlreadyLatest(current) => println!("Already up to date ({current})"),
        UpdateOutcome::Replaced { from, to } => println!("Updated {from} → {to}"),
        UpdateOutcome::InstalledWithCargo { to } => println!("Installed {to} with cargo"),
    }
    Ok(())
}

/// Handles the --list-config command.
///
/// Displays current configuration settings with logo.
/// Sets appropriate terminal title.
pub async fn handle_list_config_command() -> Result<(), AppError> {
    // Set terminal title for config display
    execute!(stdout(), SetTitle("SM-LIIGA 221"))?;

    version::print_logo();
    Config::display().await?;

    Ok(())
}

/// Handles configuration update commands (--config, --set-log-file, --clear-log-file).
///
/// Updates configuration based on the provided arguments and saves changes.
/// Handles domain updates, log file path changes, and clearing log file paths.
/// Tests API URL before saving when a new domain is provided.
pub async fn handle_config_update_command(args: &Args) -> Result<(), AppError> {
    use crate::constants::colors::*;
    use crossterm::style::{Print, ResetColor, SetForegroundColor};

    // Start from the saved file, not Config::load(), so LIIGA_* environment
    // overrides for this run are not written into the config file. A file
    // that can't be read or parsed stops the command rather than being
    // replaced with defaults.
    let mut config = Config::load_saved().await?.unwrap_or_default();

    if let Some(new_domain) = &args.new_api_domain {
        if new_domain.trim().is_empty() {
            // Prompt interactively (includes API testing with animation)
            let api_domain = prompt_for_api_domain().await?;
            config.api_domain = api_domain;
        } else {
            // Test the provided URL before saving (with spinner)
            match test_api_with_animation(new_domain).await {
                Ok(tested_domain) => {
                    let _ = execute!(
                        stdout(),
                        SetForegroundColor(TELETEXT_GREEN),
                        Print("  ✓ "),
                        Print("API connection successful!\n"),
                        ResetColor
                    );
                    config.api_domain = tested_domain;
                }
                Err(e) => {
                    return Err(AppError::config_error(format!(
                        "API test failed: {e}\n\nExpected format: https://example.com/api/v2"
                    )));
                }
            }
        }
    }

    if let Some(new_log_path) = &args.new_log_file_path {
        config.log_file_path = Some(new_log_path.clone());
    } else if args.clear_log_file_path {
        config.log_file_path = None;
        let _ = execute!(
            stdout(),
            SetForegroundColor(TELETEXT_YELLOW),
            Print("  Custom log file path cleared. Using default location.\n"),
            ResetColor
        );
    }

    // No saved domain: a fresh install, or LIIGA_API_DOMAIN is used instead
    // of a config file.
    if config.api_domain.is_empty() {
        config.api_domain = prompt_for_api_domain().await?;
    }

    config.validate()?;
    config.save().await?;

    let _ = execute!(
        stdout(),
        Print("\n"),
        SetForegroundColor(TELETEXT_GREEN),
        Print("  ✓ "),
        Print("Config updated successfully!\n"),
        SetForegroundColor(TELETEXT_CYAN),
        Print("  Saved to: "),
        SetForegroundColor(TELETEXT_WHITE),
        Print(Config::get_config_path()),
        Print("\n\n"),
        ResetColor
    );

    Ok(())
}

/// How a `--once` run ended.
#[derive(Debug, PartialEq, Eq)]
pub enum OnceOutcome {
    Shown,
    /// The games, or some of them, could not be fetched, and the user has been
    /// told. The process should exit with an error code, so scripts notice.
    FetchFailed,
}

/// Handles the --once command (quick view mode).
///
/// Fetches and displays game data once, then exits.
/// Handles error cases, empty games, and different page types.
/// Shows version info after display if update is available.
pub async fn handle_once_command(
    args: &Args,
    version_check: version::VersionCheck,
) -> Result<OnceOutcome, AppError> {
    // In --once mode, don't show loading messages (only show in interactive mode)

    let DayGames {
        games,
        date: fetched_date,
        complete,
    } = match fetch_day_games(args.date.clone()).await {
        Ok(day) => day,
        Err(e) => {
            let mut error_page = TeletextPage::new(221, "JÄÄKIEKKO", "SM-LIIGA")
                .with_video_links_disabled(args.disable_links)
                .with_footer(false)
                .with_ignore_height_limit(true)
                .with_compact_mode(args.compact)
                .with_wide_mode(args.wide);
            error_page.add_error_message(&format!("Virhe haettaessa otteluita: {e}"));
            // Set terminal title for non-interactive mode (error case)
            execute!(stdout(), SetTitle("SM-LIIGA 221"))?;

            error_page.render_buffered(&mut stdout())?;
            println!();
            return Ok(OnceOutcome::FetchFailed);
        }
    };

    let page = if games.is_empty() {
        let mut no_games_page = TeletextPage::new(221, "JÄÄKIEKKO", "SM-LIIGA")
            .with_video_links_disabled(args.disable_links)
            .with_footer(false)
            .with_ignore_height_limit(true)
            .with_compact_mode(args.compact)
            .with_wide_mode(args.wide);
        // Use UTC internally, convert to local time for date formatting
        let today = Utc::now()
            .with_timezone(&Local)
            .format("%Y-%m-%d")
            .to_string();
        if fetched_date == today {
            no_games_page.add_error_message("Ei otteluita tänään");
        } else {
            no_games_page.add_error_message(&format!(
                "Ei otteluita päivälle {}",
                format_date_for_display(&fetched_date)
            ));
        }
        no_games_page
    } else {
        // Try to create a future games page, fall back to regular page if not future games
        // Only show future games header if no specific date was requested
        let show_future_header = args.date.is_none();
        match navigation_manager::create_future_games_page(
            &games,
            args.disable_links,
            true,
            true,
            args.compact,
            args.wide,
            args.once || args.compact, // suppress_countdown when once or compact mode
            show_future_header,
            Some(fetched_date.clone()),
            None,
        )
        .await
        {
            Some(page) => page,
            None => {
                let mut page = navigation_manager::create_page(
                    &games,
                    args.disable_links,
                    true,
                    true,
                    args.compact,
                    args.wide,
                    args.once || args.compact, // suppress_countdown when once or compact mode
                    Some(fetched_date.clone()),
                    None,
                )
                .await;

                // Disable auto-refresh for historical dates in --once mode too
                if let Some(ref date) = args.date
                    && is_historical_date(date)
                {
                    page.set_auto_refresh_disabled(true);
                }

                page
            }
        }
    };

    // Set terminal title for non-interactive mode
    execute!(stdout(), SetTitle("SM-LIIGA 221"))?;

    page.render_buffered(&mut stdout())?;
    println!(); // Add a newline at the end

    // Show version info after display if update is available
    version::report_version_check(version_check).await;

    if !complete {
        eprintln!("WARNING: part of the fetch failed, so some games may be missing");
        return Ok(OnceOutcome::FetchFailed);
    }
    Ok(OnceOutcome::Shown)
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    fn parse(flags: &[&str]) -> Args {
        Args::parse_from(std::iter::once("liiga_teletext").chain(flags.iter().copied()))
    }

    #[test]
    fn update_alone_is_valid() {
        assert!(validate_args(&parse(&["--update"])).is_ok());
    }

    #[test]
    fn update_cannot_be_combined_with_other_commands() {
        for other in [
            ["--update", "--once"],
            ["--update", "--version"],
            ["--update", "--list-config"],
        ] {
            assert!(validate_args(&parse(&other)).is_err(), "{other:?}");
        }
    }
}

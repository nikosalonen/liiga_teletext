//! Interactive UI module for the liiga_teletext application
//!
//! This module contains the main interactive UI loop and all UI-related helper functions.
//! It handles user input, screen updates, page creation, and the main application flow.

use crate::error::AppError;
use crate::local_time;
use std::time::Duration;

// Import utilities from sibling modules
use super::event_handler::{EventHandler, EventResult};
use super::refresh_coordinator::{RefreshCoordinator, RefreshCycleConfig};
use super::state_manager::InteractiveState;
use super::terminal_manager::{TerminalConfig, TerminalManager};

// Teletext page constants (removed unused constants)

// UI timing constants (removed unused constants)

/// Runs the interactive UI with adaptive polling and change detection
pub async fn run_interactive_ui(
    date: Option<String>,
    disable_links: bool,
    debug_mode: bool,
    min_refresh_interval: Option<u64>,
    compact_mode: bool,
    wide_mode: bool,
) -> Result<(), AppError> {
    // Create terminal manager and setup terminal for interactive mode
    let terminal_manager = TerminalManager::with_config(TerminalConfig { debug_mode });
    let mut stdout = terminal_manager.setup_terminal()?;

    // Initialize all state through the state manager
    let mut state = InteractiveState::new(date);

    let event_handler = EventHandler::new();

    // Create refresh coordinator
    let mut refresh_coordinator = RefreshCoordinator::new();

    // Create refresh cycle configuration
    let refresh_config = RefreshCycleConfig {
        min_refresh_interval,
        disable_links,
        compact_mode,
        wide_mode,
    };

    // Track date to detect date navigation and reset transient empty counter
    let mut last_refresh_date: Option<String> = None;

    // Track the displayed header clock so it refreshes when the minute changes
    let mut last_clock_minute = local_time::now().strftime("%H:%M").to_string();

    loop {
        // Process pending resize events after debounce period
        if state.ui.pending_resize
            && state.timers.last_resize.elapsed() >= Duration::from_millis(200)
        {
            tracing::debug!("Processing debounced resize event");
            state.handle_resize();
            state.ui.pending_resize = false;
        }

        // Re-render when the header clock minute changes
        let clock_minute = local_time::now().strftime("%H:%M").to_string();
        if clock_minute != last_clock_minute {
            last_clock_minute = clock_minute;
            state.request_render();
        }

        // Clear stale teletext page number entry after a short timeout
        if !state.navigation.page_input.is_empty()
            && state.timers.last_page_input.elapsed() >= Duration::from_secs(4)
        {
            state.navigation.page_input.clear();
            if let Some(page) = state.current_page_mut() {
                page.set_page_input(None);
            }
            state.request_render();
        }

        // Runs next to the refresh below, so it doesn't delay the games
        refresh_coordinator.poll_bracket_check(&mut state).await;

        // Check if auto-refresh should be triggered
        if refresh_coordinator.should_trigger_refresh(&state, &refresh_config) {
            state.request_refresh();
        }

        // Data fetching with change detection using RefreshCoordinator
        if state.needs_refresh() {
            // Detect date changes (e.g. date navigation, or initial date assignment
            // on first refresh) so that transient-empty preservation is skipped —
            // last_games belong to the old date.
            let is_date_change = state.current_date() != &last_refresh_date;
            if is_date_change {
                refresh_coordinator.reset_transient_empty_counter();
            }
            let requested_date = state.current_date().clone();

            // Perform comprehensive refresh cycle
            let mut refresh_result = refresh_coordinator
                .perform_refresh_cycle(&mut state, &refresh_config, is_date_change)
                .await?;

            // Record the date only once a fetch for it succeeds. A failed fetch
            // leaves last_games from the old date, so its retry must still count
            // as a date change.
            if !refresh_result.had_error {
                last_refresh_date = requested_date;
            }

            // Set the initial fetched date once on the first successful fetch
            if state.navigation.initial_fetched_date.is_none()
                && !refresh_result.fetched_date.is_empty()
            {
                state.navigation.initial_fetched_date = Some(refresh_result.fetched_date.clone());
                tracing::info!(
                    "Initial fetched date set to: {}",
                    refresh_result.fetched_date
                );
            }

            // Update the current page if we have a new one (must be done before processing results)
            if let Some(new_page) = refresh_result.new_page.take() {
                state.set_current_page(new_page);
            }

            // Propagate bracket data availability and initial date to the current page for footer rendering
            let has_bracket = state.has_bracket_data();
            let initial_date = state.initial_fetched_date().clone();
            if let Some(page) = state.current_page_mut() {
                page.set_has_bracket_data(has_bracket);
                page.set_initial_fetched_date(initial_date);
            }

            // Process refresh results and update state
            let needs_state_render =
                refresh_coordinator.process_refresh_results(&mut state, &refresh_result);
            if needs_state_render {
                // State render was already requested by process_refresh_results
            }

            // Update refresh timing and backoff state
            refresh_coordinator.update_refresh_timing(&mut state, refresh_result.should_retry);
        }

        // Update auto-refresh indicator animation (only when active), writing
        // just the indicator cells instead of requesting a full repaint, which
        // makes some terminals flicker
        if let Some(page) = state.current_page_mut()
            && page.is_auto_refresh_indicator_active()
        {
            page.update_auto_refresh_animation();
            if let Ok((width, height)) = crossterm::terminal::size() {
                let frame = page.build_animation_frame(width, height);
                if !frame.is_empty() {
                    use std::io::Write;
                    let _ = write!(stdout, "{frame}");
                    let _ = stdout.flush();
                }
            }
        }

        // Batched UI rendering - only render when necessary
        // Use buffered rendering to minimize flickering
        if state.needs_render() {
            if let Some(page) = state.current_page() {
                page.render_buffered(&mut stdout)?;
                tracing::debug!("UI rendered with buffering");
            }
            state.clear_render_flag();
        }

        // Process events using the event handler
        match event_handler.process_events(&mut state).await? {
            EventResult::Exit => {
                tracing::info!("Exit requested through event handler");
                break;
            }
            EventResult::Handled | EventResult::Continue => {
                // Continue with the loop
            }
        }

        // Periodic cache monitoring for long-running sessions
        if refresh_coordinator.should_monitor_cache(&state) {
            tracing::debug!("Monitoring cache usage");
            refresh_coordinator.monitor_cache_usage().await;
            refresh_coordinator.update_cache_monitor_timer(&mut state);
        }

        // Small sleep to prevent tight loops when not processing events
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // Cleanup terminal
    terminal_manager.cleanup_terminal(stdout)?;
    Ok(())
}

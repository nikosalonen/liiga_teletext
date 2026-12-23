//! Refresh coordination for interactive UI
//!
//! This module coordinates all auto-refresh operations including:
//! - Data fetching with timeout and error handling
//! - Change detection and logging
//! - Game analysis and live game tracking
//! - Cache monitoring and maintenance
//! - Backoff and retry logic coordination

use crate::data_fetcher::api::calendar_api::SeasonCalendarFetch;
use crate::data_fetcher::api::standings_api::fetch_standings;
use crate::data_fetcher::models::DayGames;
use crate::data_fetcher::models::standings::StandingsEntry;
use crate::data_fetcher::{GameData, fetch_day_games, has_live_games_from_game_data};
use crate::error::AppError;
use crate::teletext_ui::{ScoreType, TeletextPage};
use std::collections::HashSet;
use std::time::{Duration, Instant};
use tracing;

use super::change_detection::{
    calculate_games_hash, calculate_standings_hash, detect_and_log_changes,
};
use super::indicators::determine_indicator_states;
use super::navigation_manager::{
    self, LoadingIndicatorConfig, PageCreationConfig, PageRestorationParams,
};
use super::refresh_manager::{
    AutoRefreshParams, calculate_auto_refresh_interval, calculate_min_refresh_interval, retry_wait,
    should_trigger_auto_refresh,
};
use super::state_manager::{InteractiveState, ViewMode};

/// Maximum consecutive transient empty API responses before accepting the empty
/// state as legitimate. Prevents showing stale data indefinitely while still
/// protecting against brief API glitches.
const MAX_TRANSIENT_EMPTY: u32 = 3;

/// Result of a refresh operation
#[derive(Debug)]
pub struct RefreshResult {
    pub games: Vec<GameData>,
    pub had_error: bool,
    pub fetched_date: String,
    /// Retry with backoff: the refresh failed, or brought `games` that may not
    /// be all of the date's games.
    pub should_retry: bool,
    pub new_page: Option<TeletextPage>,
    pub needs_render: bool,
    /// True when `process_refresh_results` should skip change detection.
    /// Set for date-mismatch discards (to avoid clearing game state),
    /// standings results (which carry no game data), and transient empty
    /// API responses (to preserve the existing display).
    pub skip_change_detection: bool,
}

/// Parameters for data fetching operations
#[derive(Debug)]
pub struct DataFetchParams<'a> {
    pub current_date: &'a Option<String>,
    pub last_games: &'a [GameData],
    pub disable_links: bool,
    pub compact_mode: bool,
    pub wide_mode: bool,
    pub preserved_page_for_restoration: Option<usize>,
    /// When true, the user navigated to a different date — transient-empty
    /// preservation should be skipped because `last_games` belongs to the
    /// previous date and is not relevant.
    pub is_date_change: bool,
    /// The page on screen has no games on it (see [`screen_lacks_games`]), so
    /// fetched games need a new page even when they are the same as last time.
    pub screen_lacks_games: bool,
}

/// Whether the screen has nothing of the games view on it: no page yet, only
/// the loading screen or the "page not found" page, or a page left by another
/// view. `entering_games_view` is true when that view was just closed, which
/// also covers its error pages.
fn screen_is_blank(state: &InteractiveState, entering_games_view: bool) -> bool {
    entering_games_view
        || state.current_page().is_none_or(|page| {
            page.is_loading_page()
                || page.is_not_found_page()
                || page.is_calendar_page()
                || page.is_standings_page()
                || page.is_bracket_page()
        })
}

/// Whether the screen shows no games: it is blank, or has a message instead
/// (a failed fetch, a day without games).
fn screen_lacks_games(state: &InteractiveState, entering_games_view: bool) -> bool {
    screen_is_blank(state, entering_games_view)
        || state
            .current_page()
            .is_some_and(TeletextPage::has_error_messages)
}

/// The games page number to open after a fetch: the one on screen when
/// refreshing its date, the first one when moving to another date.
fn games_page_to_keep(state: &InteractiveState) -> Option<usize> {
    let page_number = state.preserved_page()?;
    let same_date = state.change_detection.has_games_of(state.current_date());
    Some(if same_date { page_number } else { 0 })
}

/// Turns fetched data into a page, unless that page is on screen already.
/// On a first load it never is, even if the data was seen before.
fn page_outcome(
    data_changed: bool,
    is_auto_refresh: bool,
    build_page: impl FnOnce() -> TeletextPage,
) -> PageRefreshOutcome {
    if data_changed || !is_auto_refresh {
        PageRefreshOutcome::Updated(Box::new(build_page()))
    } else {
        PageRefreshOutcome::Unchanged
    }
}

/// Configuration for refresh cycle operations
#[derive(Debug)]
pub struct RefreshCycleConfig {
    pub min_refresh_interval: Option<u64>,
    pub disable_links: bool,
    pub compact_mode: bool,
    pub wide_mode: bool,
}

/// Cache monitoring configuration
#[derive(Debug)]
pub struct CacheMonitoringConfig {
    pub cache_monitor_interval: Duration,
}

impl Default for CacheMonitoringConfig {
    fn default() -> Self {
        Self {
            cache_monitor_interval: Duration::from_secs(300), // 5 minutes
        }
    }
}

/// Returns a page to show when a games refresh brings no page and the screen
/// has nothing useful on it: no page yet, or only the loading screen.
///
/// A failed fetch never brings a page, so a failed first fetch (with or without
/// `--date`) gets an error page here. A `--date` without games also ends up
/// here: the fetcher returns another date's games, which are discarded.
///
/// `entering_games_view` is true when the games view was just entered from
/// another view, so the page on screen (standings, bracket, calendar, or one
/// of their error pages) shows nothing of the games view.
fn page_for_blank_screen(
    state: &InteractiveState,
    result: &RefreshResult,
    config: &RefreshCycleConfig,
    entering_games_view: bool,
) -> Option<TeletextPage> {
    if !screen_is_blank(state, entering_games_view) || result.new_page.is_some() {
        return None;
    }

    if result.had_error {
        // The "page not found" page stays, with the warning in its footer. The
        // games under it may still be at hand, and 221 brings them back.
        let on_not_found_page = state
            .current_page()
            .is_some_and(TeletextPage::is_not_found_page);
        if on_not_found_page && !entering_games_view {
            return None;
        }

        let mut page = TeletextPage::new(221, "JÄÄKIEKKO", "SM-LIIGA")
            .with_video_links_disabled(config.disable_links)
            .with_compact_mode(config.compact_mode)
            .with_wide_mode(config.wide_mode);
        page.add_error_message("Otteluiden haku epäonnistui.");
        page.add_error_message("");
        page.add_error_message("Yritetään uudelleen automaattisesti,");
        page.add_error_message("tai paina 'r' päivittääksesi tiedot.");
        return Some(page);
    }

    let date = state
        .current_date()
        .clone()
        .unwrap_or_else(|| result.fetched_date.clone());
    Some(navigation_manager::create_error_page(
        &date,
        config.disable_links,
        config.compact_mode,
        config.wide_mode,
    ))
}

/// Rebuilds the games page from `last_games` when coming back to the games
/// view from another view (`preserved_games_page` is set), so the page shows
/// at once instead of after a fetch.
///
/// Returns `None` when not coming back, or when `last_games` aren't the games
/// of the date on screen: a failed fetch for a new date (say, a day picked in
/// the calendar) leaves the previous date's games there.
async fn rebuild_preserved_games_page(
    state: &mut InteractiveState,
    config: &RefreshCycleConfig,
) -> Option<RefreshResult> {
    let preserved = state.navigation.preserved_games_page.take()?;
    state.navigation.preserved_page_for_restoration = Some(preserved);
    if !state.change_detection.has_games_of(state.current_date()) {
        return None;
    }

    let fetched_date = state.current_date().clone().unwrap_or_default();
    let games: Vec<_> = state.change_detection.last_games().to_vec();
    let new_page = navigation_manager::create_or_restore_page(PageCreationConfig {
        games: &games,
        disable_links: config.disable_links,
        compact_mode: config.compact_mode,
        wide_mode: config.wide_mode,
        fetched_date: &fetched_date,
        preserved_page_for_restoration: state.preserved_page(),
        current_date: state.current_date(),
        updated_current_date: state.current_date(),
    })
    .await;

    tracing::info!(
        "Restored games page from cached data ({} games)",
        games.len()
    );
    Some(RefreshResult {
        games,
        had_error: false,
        fetched_date,
        should_retry: state.change_detection.last_games_incomplete(),
        new_page,
        needs_render: true,
        skip_change_detection: false,
    })
}

/// Check if fetched data should be discarded due to a date mismatch.
/// Returns true when a date is already set and the fetched date differs.
fn should_discard_for_date_mismatch(current_date: &Option<String>, fetched_date: &str) -> bool {
    current_date
        .as_deref()
        .is_some_and(|d| !d.trim().is_empty() && d.trim() != fetched_date.trim())
}

/// The result of a refresh that brought another date's games: the date on
/// screen has none. Clears what an earlier failed refresh left on screen.
fn discard_other_dates_games(
    state: &mut InteractiveState,
    config: &RefreshCycleConfig,
    entering_games_view: bool,
) -> RefreshResult {
    let mut discarded = RefreshResult {
        games: vec![],
        had_error: false,
        fetched_date: state.current_date().clone().unwrap_or_default(),
        should_retry: false,
        new_page: None,
        needs_render: false,
        skip_change_detection: true,
    };
    // "Haku epäonnistui" is no longer true, so it counts as a blank screen
    let shows_failure = state
        .current_page()
        .is_some_and(|page| page.is_error_warning_active() && page.has_error_messages());
    if let Some(page) = page_for_blank_screen(
        state,
        &discarded,
        config,
        entering_games_view || shows_failure,
    ) {
        discarded.new_page = Some(page);
        discarded.needs_render = true;
    }
    // Hide the auto-refresh spinner that was shown before the fetch
    if let Some(page) = state.current_page_mut() {
        page.hide_auto_refresh_indicator();
        page.hide_error_warning();
        state.request_render();
    }
    discarded
}

/// Perform the network fetch for game data with timeout.
/// This is a free function so it can be spawned as a background task,
/// allowing the UI to animate the loading indicator while waiting.
/// Returns `None` when the fetch failed.
async fn fetch_games_with_timeout(
    current_date: Option<String>,
    timeout_duration: Duration,
) -> Option<DayGames> {
    let fetch_future = fetch_day_games(current_date.clone());

    match tokio::time::timeout(timeout_duration, fetch_future).await {
        Ok(Ok(day)) => {
            tracing::debug!("Auto-refresh successful: fetched {} games", day.games.len());
            Some(day)
        }
        Ok(Err(e)) => {
            log_fetch_error(&e, &current_date);
            None
        }
        Err(_) => {
            tracing::warn!(
                "Auto-refresh timeout after {}s, continuing with existing data",
                timeout_duration.as_secs()
            );
            None
        }
    }
}

/// Whether an incomplete fetch lost a game that is on screen. It then counts
/// as a failed refresh, which keeps all games on screen with the warning.
fn lacks_games_on_screen(state: &InteractiveState, day: &DayGames) -> bool {
    let date = Some(day.date.trim().to_string());
    if day.complete || *state.current_date() != date || !state.change_detection.has_games_of(&date)
    {
        return false;
    }
    let is_missing = |shown: &GameData| {
        !day.games
            .iter()
            .any(|game| game.home_team == shown.home_team && game.away_team == shown.away_team)
    };
    let lacks_games = state.change_detection.last_games().iter().any(is_missing);
    if lacks_games {
        tracing::warn!(
            "A tournament failed and its games are missing, keeping the games on screen"
        );
    }
    lacks_games
}

/// Log fetch error details for debugging
fn log_fetch_error(e: &AppError, current_date: &Option<String>) {
    tracing::error!("Auto-refresh failed: {e}");
    tracing::error!(
        "Error details - Type: {}, Current date: {current_date:?}",
        std::any::type_name_of_val(e),
    );

    match e {
        AppError::NetworkTimeout { url } => {
            tracing::warn!("Auto-refresh timeout for URL: {url}, will retry on next cycle");
        }
        AppError::NetworkConnection { url, message } => {
            tracing::warn!(
                "Auto-refresh connection error for URL: {url}, details: {message}, will retry on next cycle"
            );
        }
        AppError::ApiServerError {
            status,
            message,
            url,
        } => {
            tracing::warn!(
                "Auto-refresh server error: HTTP {status} - {message} (URL: {url}), will retry on next cycle"
            );
        }
        AppError::ApiServiceUnavailable {
            status,
            message,
            url,
        } => {
            tracing::warn!(
                "Auto-refresh service unavailable: HTTP {status} - {message} (URL: {url}), will retry on next cycle"
            );
        }
        AppError::ApiRateLimit { message, url } => {
            tracing::warn!(
                "Auto-refresh rate limited: {message} (URL: {url}), will retry on next cycle"
            );
        }
        _ => {
            tracing::warn!("Auto-refresh error: {e}, will retry on next cycle");
        }
    }

    tracing::info!("Continuing with existing data due to auto-refresh failure");
}

/// Animate the loading spinner on the current page while waiting for a background fetch task.
/// Uses `tokio::select!` to alternate between checking the task and advancing the animation.
async fn animate_during_fetch(
    state: &mut InteractiveState,
    handle: tokio::task::JoinHandle<Option<DayGames>>,
) -> Option<DayGames> {
    match super::indicators::animate_page_during_task(&mut state.ui.current_page, handle, None)
        .await
    {
        Ok(value) => value,
        Err(join_error) => {
            tracing::error!("Background fetch task failed: {join_error}");
            None
        }
    }
}

impl RefreshResult {
    /// Result of a standings or bracket refresh. These carry no game data, so
    /// they skip change detection: otherwise `process_refresh_results` would
    /// replace `last_games` with an empty list. A failed refresh is retried
    /// with backoff.
    fn without_games(new_page: Option<TeletextPage>, had_error: bool) -> Self {
        Self {
            games: vec![],
            had_error,
            fetched_date: String::new(),
            should_retry: had_error,
            new_page,
            needs_render: true,
            skip_change_detection: true,
        }
    }
}

/// Page details a standings or bracket refresh shows while it fetches.
struct PageFetchSpec {
    page_number: u16,
    subheader: &'static str,
    loading_message: &'static str,
    /// Name used in log messages
    label: &'static str,
    /// Footer keys for the loading page, when the page flags don't say
    footer_view: Option<ViewMode>,
}

const STANDINGS_FETCH: PageFetchSpec = PageFetchSpec {
    page_number: 222,
    subheader: "SARJATAULUKKO",
    loading_message: "Haetaan sarjataulukkoa...",
    label: "standings",
    footer_view: None,
};

const BRACKET_FETCH: PageFetchSpec = PageFetchSpec {
    page_number: 223,
    subheader: "PUDOTUSPELIT",
    loading_message: "Haetaan pudotuspelejä...",
    label: "bracket",
    footer_view: None,
};

const CALENDAR_FETCH: PageFetchSpec = PageFetchSpec {
    page_number: 224,
    subheader: "OTTELUKALENTERI",
    loading_message: "Haetaan otteluohjelmaa...",
    label: "calendar",
    footer_view: Some(ViewMode::Calendar),
};

/// What a finished standings or bracket fetch means for the screen.
enum PageRefreshOutcome {
    /// The fetch failed: an API error, a timeout, or a crashed task.
    Failed,
    /// The data matches what is already on screen.
    Unchanged,
    /// New data, built into the page that replaces the current one.
    Updated(Box<TeletextPage>),
}

/// Runs `fetch` in a background task while showing progress, and returns its
/// data, or `None` when the fetch failed (the failure is logged).
///
/// An auto-refresh animates the spinner on the current page; a first load
/// shows a loading page. The only error returned is a config that can't be
/// loaded.
async fn fetch_with_progress<T, F, Fut>(
    state: &mut InteractiveState,
    spec: &PageFetchSpec,
    is_auto_refresh: bool,
    disable_links: bool,
    fetch: F,
) -> Result<Option<T>, AppError>
where
    F: FnOnce(crate::config::Config) -> Fut,
    Fut: std::future::Future<Output = Result<T, AppError>> + Send + 'static,
    T: Send + 'static,
{
    let mut loading_page = None;
    if is_auto_refresh {
        if let Some(page) = state.current_page_mut() {
            page.show_auto_refresh_indicator();
            state.request_render();
        }
        if let Some(page) = state.current_page()
            && let Err(e) = page.render_buffered(&mut std::io::stdout())
        {
            tracing::warn!(
                "Failed to render auto-refresh spinner for {}: {e}",
                spec.label
            );
        }
        state.clear_render_flag();
    } else {
        // Show the loading page right away so the UI feels responsive; the
        // animated spinner line layers on top after the grace period
        let mut page = TeletextPage::new(spec.page_number, "JÄÄKIEKKO", spec.subheader)
            .with_video_links_disabled(disable_links);
        page.add_error_message(spec.loading_message);
        if let Some(view) = spec.footer_view {
            page.set_footer_view(view);
        }
        if let Err(e) = page.render_buffered(&mut std::io::stdout()) {
            tracing::warn!("Failed to render {} loading page: {e}", spec.label);
        }
        loading_page = Some(page);
    }

    let app_config = match crate::config::Config::load().await {
        Ok(config) => config,
        Err(e) => {
            if is_auto_refresh && let Some(page) = state.current_page_mut() {
                page.hide_auto_refresh_indicator();
                state.request_render();
            }
            return Err(e);
        }
    };
    let timeout = crate::constants::http_timeout_with_margin(app_config.http_timeout_seconds);

    // Fetch in a background task so the spinner animates while waiting
    let handle = tokio::task::spawn(tokio::time::timeout(timeout, fetch(app_config)));
    let result = if is_auto_refresh {
        super::indicators::animate_page_during_task(&mut state.ui.current_page, handle, None).await
    } else {
        super::indicators::animate_page_during_task(
            &mut loading_page,
            handle,
            Some(spec.loading_message),
        )
        .await
    };

    match result {
        Ok(Ok(Ok(data))) => Ok(Some(data)),
        Ok(Ok(Err(e))) => {
            tracing::error!("Failed to fetch {}: {e}", spec.label);
            Ok(None)
        }
        Ok(Err(_)) => {
            tracing::error!(
                "{} fetch timed out after {}s (safety timeout; the HTTP client should have timed out first)",
                spec.label,
                timeout.as_secs()
            );
            Ok(None)
        }
        Err(join_error) => {
            tracing::error!("{} fetch task failed: {join_error}", spec.label);
            Ok(None)
        }
    }
}

/// Applies a finished standings or bracket refresh to the screen.
///
/// A failed auto-refresh keeps the page on screen with the footer warning and
/// is retried with backoff; a failed first load shows `error_page`. A
/// successful refresh clears the warning.
fn finish_page_refresh(
    state: &mut InteractiveState,
    is_auto_refresh: bool,
    outcome: PageRefreshOutcome,
    is_same_view: fn(&TeletextPage) -> bool,
    error_page: impl FnOnce() -> TeletextPage,
    preserved_page: Option<usize>,
) -> RefreshResult {
    if is_auto_refresh && let Some(page) = state.current_page_mut() {
        page.hide_auto_refresh_indicator();
        match outcome {
            PageRefreshOutcome::Failed => {}
            PageRefreshOutcome::Unchanged => {
                page.hide_error_warning();
                // Nothing else changes, so repaint without clearing the screen
                page.skip_next_screen_clear();
            }
            PageRefreshOutcome::Updated(_) => page.hide_error_warning(),
        }
        state.request_render();
    }

    match outcome {
        PageRefreshOutcome::Failed => {
            if is_auto_refresh
                && let Some(page) = state.current_page_mut()
                && is_same_view(page)
            {
                page.show_error_warning();
                return RefreshResult::without_games(None, true);
            }
            RefreshResult::without_games(Some(error_page()), true)
        }
        PageRefreshOutcome::Unchanged => {
            tracing::debug!("Data unchanged, skipping UI update");
            RefreshResult::without_games(None, false)
        }
        PageRefreshOutcome::Updated(mut page) => {
            // On a first load the preserved number belongs to another page
            if is_auto_refresh && let Some(saved_page) = preserved_page {
                page.set_current_page(saved_page);
            }
            RefreshResult::without_games(Some(*page), false)
        }
    }
}

/// A finished calendar fetch, for [`finish_calendar_refresh`].
struct CalendarRefresh {
    /// The fetched season, or `None` when the fetch failed
    fetched: Option<SeasonCalendarFetch>,
    cursor: chrono::NaiveDate,
    /// Whether the calendar of the cursor's season was on screen already
    is_auto_refresh: bool,
    disable_links: bool,
    terminal_size: (u16, u16),
}

/// Applies a finished calendar fetch to the screen.
///
/// A season missing a tournament's games (its fetch failed) counts as a
/// failure when that season's calendar is already on screen, because the one
/// on screen still has those games. On a first load it is shown with the
/// footer warning. Either way the fetch is retried.
fn finish_calendar_refresh(
    state: &mut InteractiveState,
    refresh: CalendarRefresh,
) -> RefreshResult {
    let CalendarRefresh {
        fetched,
        cursor,
        is_auto_refresh,
        disable_links,
        terminal_size: (terminal_width, terminal_height),
    } = refresh;

    let mut incomplete = false;
    let outcome = match fetched {
        None => PageRefreshOutcome::Failed,
        Some(fetch) if !fetch.complete && is_auto_refresh => {
            tracing::warn!("Calendar refresh is missing games; keeping the calendar on screen");
            PageRefreshOutcome::Failed
        }
        Some(SeasonCalendarFetch { calendar, complete }) => {
            incomplete = !complete;
            let changed = state.change_detection.update_calendar(calendar.clone());
            page_outcome(changed, is_auto_refresh, || {
                navigation_manager::create_calendar_page(
                    &calendar,
                    cursor,
                    disable_links,
                    terminal_width,
                    terminal_height,
                )
            })
        }
    };

    let mut result = finish_page_refresh(
        state,
        is_auto_refresh,
        outcome,
        TeletextPage::is_calendar_page,
        || calendar_error_page(disable_links),
        None,
    );
    if incomplete {
        if let Some(page) = result.new_page.as_mut() {
            page.show_error_warning();
        }
        result.had_error = true;
        result.should_retry = true;
    }
    result
}

/// The page shown when the calendar's first load fails.
fn calendar_error_page(disable_links: bool) -> TeletextPage {
    let mut page = TeletextPage::new(
        CALENDAR_FETCH.page_number,
        "JÄÄKIEKKO",
        CALENDAR_FETCH.subheader,
    )
    .with_video_links_disabled(disable_links);
    page.add_error_message("Otteluohjelman lataus epäonnistui.");
    page.add_error_message("");
    page.add_error_message("Yritetään uudelleen automaattisesti.");
    page.add_error_message("Paina 'k' palataksesi otteluihin.");
    page.set_footer_view(ViewMode::Calendar);
    page
}

/// Marks teams that play a live game in `games` as live in `standings`.
///
/// The standings API flags a team as live only once its goals change, so a
/// team in a 0-0 game needs the game data to show up as live.
fn mark_live_teams_from_games(standings: &mut [StandingsEntry], games: &[GameData]) {
    let live_team_names: HashSet<&str> = games
        .iter()
        .filter(|game| game.score_type == ScoreType::Ongoing)
        .flat_map(|game| [game.home_team.as_str(), game.away_team.as_str()])
        .collect();

    for entry in standings.iter_mut().filter(|entry| {
        !entry.live_game_active && live_team_names.contains(entry.team_name.as_str())
    }) {
        tracing::info!(
            "Marking team '{}' as live from game data (0-0 game detection)",
            entry.team_name
        );
        entry.live_game_active = true;
        entry.live_points_delta.get_or_insert(0);
    }
}

/// How long to wait before asking again after a failed bracket check.
const BRACKET_CHECK_RETRY_INTERVAL: Duration = Duration::from_secs(60);

/// Finds out whether there is a playoff bracket to show, which turns on the
/// `p` key and page 223. Runs in the background, so a slow or failing schedule
/// endpoint doesn't hold up the games, and tries again until it gets an answer.
struct BracketCheck {
    state: BracketCheckState,
}

enum BracketCheckState {
    /// Start a check at this time
    Due(Instant),
    /// The task returns `None` when the fetch failed
    Running(tokio::task::JoinHandle<Option<bool>>),
    Done,
}

impl BracketCheck {
    fn new(start_at: Instant) -> Self {
        Self {
            state: BracketCheckState::Due(start_at),
        }
    }

    /// Starts the check when it is due, and returns its answer once it has
    /// one. Never waits for the task.
    async fn poll(
        &mut self,
        now: Instant,
        spawn_check: impl FnOnce() -> tokio::task::JoinHandle<Option<bool>>,
    ) -> Option<bool> {
        match &mut self.state {
            BracketCheckState::Due(start_at) if now >= *start_at => {
                self.state = BracketCheckState::Running(spawn_check());
                None
            }
            BracketCheckState::Running(task) if task.is_finished() => {
                let answer = task.await.ok().flatten();
                self.state = match answer {
                    Some(_) => BracketCheckState::Done,
                    None => BracketCheckState::Due(now + BRACKET_CHECK_RETRY_INTERVAL),
                };
                answer
            }
            _ => None,
        }
    }
}

/// Asks the API whether there is a bracket to show, or returns `None` when it
/// can't be reached.
async fn fetch_bracket_availability() -> Option<bool> {
    let config = crate::config::Config::load_if_configured().await.ok()??;
    let timeout = crate::constants::http_timeout_with_margin(config.http_timeout_seconds);
    let fetch = crate::data_fetcher::api::bracket_api::fetch_playoff_bracket(&config);
    match tokio::time::timeout(timeout, fetch).await {
        Ok(Ok(bracket)) => {
            tracing::info!("Bracket data check: has_data={}", bracket.has_data);
            Some(bracket.has_data)
        }
        Ok(Err(e)) => {
            tracing::warn!("Bracket data check failed, trying again later: {e}");
            None
        }
        Err(_) => {
            tracing::warn!("Bracket data check timed out, trying again later");
            None
        }
    }
}

/// Coordinates all refresh operations for the interactive UI
pub struct RefreshCoordinator {
    cache_config: CacheMonitoringConfig,
    /// Tracks how many consecutive refresh cycles returned empty games while
    /// previous games existed.  After a threshold we stop treating the empty
    /// response as transient so stale data is not shown indefinitely.
    consecutive_transient_empty: u32,
    bracket_check: BracketCheck,
}

impl RefreshCoordinator {
    /// Create a new refresh coordinator
    pub fn new() -> Self {
        Self {
            cache_config: CacheMonitoringConfig::default(),
            consecutive_transient_empty: 0,
            bracket_check: BracketCheck::new(Instant::now()),
        }
    }

    /// Moves the background bracket check along, and turns on the bracket keys
    /// when it finds a bracket. Call this on every round of the main loop.
    pub async fn poll_bracket_check(&mut self, state: &mut InteractiveState) {
        let Some(has_data) = self
            .bracket_check
            .poll(
                Instant::now(),
                || tokio::spawn(fetch_bracket_availability()),
            )
            .await
        else {
            return;
        };
        state.navigation.has_bracket_data = has_data;
        if let Some(page) = state.current_page_mut() {
            page.set_has_bracket_data(has_data);
            state.request_render();
        }
    }

    /// Reset the transient empty counter.
    /// Should be called when the user navigates to a different date so that
    /// the counter doesn't carry over stale state from the previous date.
    pub fn reset_transient_empty_counter(&mut self) {
        if self.consecutive_transient_empty > 0 {
            tracing::debug!(
                "Resetting transient empty counter (was {})",
                self.consecutive_transient_empty
            );
            self.consecutive_transient_empty = 0;
        }
    }

    /// Check if auto-refresh should be triggered
    pub fn should_trigger_refresh(
        &self,
        state: &InteractiveState,
        config: &RefreshCycleConfig,
    ) -> bool {
        if !state.needs_refresh() {
            // Calculate refresh intervals
            let is_standings_live = matches!(
                state.current_view(),
                ViewMode::Standings { live_mode: true }
            );
            let is_bracket = matches!(state.current_view(), ViewMode::Bracket | ViewMode::Calendar);
            let auto_refresh_interval = if is_standings_live {
                Duration::from_secs(crate::constants::refresh::LIVE_GAMES_INTERVAL_SECONDS)
            } else if is_bracket {
                Duration::from_secs(60)
            } else {
                calculate_auto_refresh_interval(state.change_detection.last_games())
            };
            let min_interval_between_refreshes =
                calculate_min_refresh_interval(config.min_refresh_interval);

            // Debug logging for backoff enforcement
            if state.adaptive_polling.retry_backoff() > Duration::from_secs(0) {
                let backoff_remaining = state.adaptive_polling.backoff_remaining();
                if backoff_remaining > Duration::from_secs(0) {
                    tracing::trace!(
                        "Retry backoff active: {}s remaining (total backoff: {}s, elapsed since error: {}s)",
                        backoff_remaining.as_secs(),
                        state.adaptive_polling.retry_backoff().as_secs(),
                        state
                            .adaptive_polling
                            .last_backoff_hit()
                            .elapsed()
                            .as_secs()
                    );
                }
            }

            should_trigger_auto_refresh(AutoRefreshParams {
                needs_refresh: state.needs_refresh(),
                games: state.change_detection.last_games(),
                last_auto_refresh: state.timers.last_auto_refresh,
                auto_refresh_interval,
                min_interval_between_refreshes,
                last_rate_limit_hit: state.adaptive_polling.last_backoff_hit(),
                rate_limit_backoff: retry_wait(
                    state.adaptive_polling.retry_backoff(),
                    config.min_refresh_interval,
                ),
                retry_pending: !state.adaptive_polling.retry_backoff().is_zero(),
                current_date: state.current_date(),
            })
        } else {
            true // Already flagged for refresh
        }
    }

    /// Process fetched game data: change detection, page creation, and indicator cleanup.
    /// The actual network fetch is performed separately so it can run as a background task.
    async fn process_fetched_data(
        &mut self,
        params: DataFetchParams<'_>,
        games: Vec<GameData>,
        had_error: bool,
        fetched_date: String,
        should_retry: bool,
    ) -> Result<RefreshResult, AppError> {
        // Determine indicator states
        let (should_show_loading, _) =
            determine_indicator_states(params.current_date, params.last_games);

        // Initialize page state. A failed fetch brings no loading page: it would
        // cover the error page or the last good games until the next success.
        let mut current_page: Option<TeletextPage> = None;
        let mut needs_render = navigation_manager::manage_loading_indicators(
            &mut current_page,
            LoadingIndicatorConfig {
                should_show_loading: should_show_loading && !had_error,
                current_date: params.current_date,
                disable_links: params.disable_links,
                compact_mode: params.compact_mode,
                wide_mode: params.wide_mode,
            },
        );

        // Prepare the effective date for page creation (may differ from requested date on first fetch)
        let mut updated_current_date = params.current_date.clone();
        if !had_error && !fetched_date.is_empty() {
            updated_current_date = Some(fetched_date.clone());
            tracing::debug!("Updated current_date to: {:?}", updated_current_date);
        }

        // Reset the transient-empty streak on fetch errors so intermittent failures
        // don't count toward the consecutive empty counter.
        if had_error {
            self.consecutive_transient_empty = 0;
        }

        // Short-circuit transient empty responses before change detection to avoid
        // unnecessary work.  If the API returns empty games but we previously had
        // games, preserve the existing display — unless this has happened too many
        // times in a row, which indicates the empty state is permanent.
        if !had_error && games.is_empty() && !params.last_games.is_empty() && !params.is_date_change
        {
            self.consecutive_transient_empty += 1;
            if self.consecutive_transient_empty <= MAX_TRANSIENT_EMPTY {
                tracing::warn!(
                    "API returned empty games but we previously had {} games, preserving existing display ({}/{})",
                    params.last_games.len(),
                    self.consecutive_transient_empty,
                    MAX_TRANSIENT_EMPTY,
                );
                return Ok(RefreshResult {
                    games: params.last_games.to_vec(),
                    had_error,
                    fetched_date,
                    should_retry: false,
                    new_page: None,
                    needs_render: false,
                    skip_change_detection: true,
                });
            }
            tracing::warn!(
                "Empty games response persisted for {} consecutive refreshes, accepting as legitimate",
                self.consecutive_transient_empty,
            );
            // Reset counter after accepting empty as legitimate to avoid unbounded growth
            // and repeated warn! logs on every subsequent refresh.
            self.consecutive_transient_empty = 0;
            // Fall through to normal processing — the empty state will be shown to the user.
        }
        // Reset counter on any non-empty response.
        if !games.is_empty() {
            self.consecutive_transient_empty = 0;
        }

        // Perform change detection and logging
        let data_changed = detect_and_log_changes(&games, params.last_games);

        // Handle page creation/restoration based on data changes and errors
        // Always create a page if we have no games (to show the error message with navigation hints)
        // or if data changed and there was no error. Unchanged games need a page too
        // when the screen doesn't show them.
        if (data_changed || games.is_empty() || params.screen_lacks_games) && !had_error {
            if let Some(page) = navigation_manager::create_or_restore_page(PageCreationConfig {
                games: &games,
                disable_links: params.disable_links,
                compact_mode: params.compact_mode,
                wide_mode: params.wide_mode,
                fetched_date: &fetched_date,
                preserved_page_for_restoration: params.preserved_page_for_restoration,
                current_date: params.current_date,
                updated_current_date: &updated_current_date,
            })
            .await
            {
                current_page = Some(page);
                needs_render = true;
            }
        } else if had_error {
            tracing::debug!("Refresh failed; keeping the existing UI");
        }

        // Handle page restoration when loading screen was shown but data didn't change
        let restoration_render =
            navigation_manager::handle_page_restoration(PageRestorationParams {
                current_page: &mut current_page,
                data_changed,
                had_error,
                preserved_page_for_restoration: params.preserved_page_for_restoration,
                games: &games,
                last_games: params.last_games,
                disable_links: params.disable_links,
                fetched_date: &fetched_date,
                updated_current_date: &updated_current_date,
                compact_mode: params.compact_mode,
                wide_mode: params.wide_mode,
            })
            .await;
        needs_render = needs_render || restoration_render;

        Ok(RefreshResult {
            games,
            had_error,
            fetched_date,
            should_retry,
            new_page: current_page,
            needs_render,
            skip_change_detection: false,
        })
    }

    /// Perform comprehensive data fetching and refresh cycle
    pub async fn perform_refresh_cycle(
        &mut self,
        state: &mut InteractiveState,
        config: &RefreshCycleConfig,
        is_date_change: bool,
    ) -> Result<RefreshResult, AppError> {
        tracing::debug!("Fetching new data");

        // Always preserve the current page number before refresh, regardless of loading screen
        if let Some(page) = state.current_page() {
            state.preserve_page(page.position_in_view());
        }

        // Branch on view mode. Standings and Bracket are league-wide (not date-scoped),
        // so the date-mismatch discard in perform_refresh_cycle does not apply here.
        if matches!(state.current_view(), ViewMode::Bracket) {
            let preserved_page = state.preserved_page();
            return self
                .perform_bracket_refresh(state, config, preserved_page)
                .await;
        }

        if matches!(state.current_view(), ViewMode::Calendar) {
            return self.perform_calendar_refresh(state, config).await;
        }

        if let ViewMode::Standings { live_mode } = state.current_view() {
            let preserved_page = state.preserved_page();
            let last_games = state.change_detection.last_games().to_vec();
            return self
                .perform_standings_refresh(state, config, live_mode, preserved_page, &last_games)
                .await;
        }

        // Coming back to the games view from another view: rebuild the games
        // page without a fetch when the games of its date are at hand
        let entering_games_view = state.navigation.preserved_games_page.is_some();
        let lacks_games = screen_lacks_games(state, entering_games_view);
        if let Some(result) = rebuild_preserved_games_page(state, config).await {
            return Ok(result);
        }

        // Show auto-refresh spinner on the current page before fetching
        let should_show_indicator = {
            let (_, show) = determine_indicator_states(
                state.current_date(),
                state.change_detection.last_games(),
            );
            show
        };
        if should_show_indicator && let Some(page) = state.current_page_mut() {
            page.show_auto_refresh_indicator();
            state.request_render();
        }

        // Render immediately so spinner is visible during fetch
        if state.needs_render() {
            if let Some(page) = state.current_page() {
                let mut stdout = std::io::stdout();
                let _ = page.render_buffered(&mut stdout);
            }
            state.clear_render_flag();
        }

        // Spawn the network fetch as a background task so the spinner can animate.
        // Honor the configured HTTP timeout (plus safety margin) so the HTTP
        // layer reports the actual error before this outer timeout fires.
        let current_date_for_fetch = state.current_date().clone();
        let http_timeout_seconds = crate::config::Config::load()
            .await
            .map(|config| config.http_timeout_seconds)
            .unwrap_or(crate::constants::DEFAULT_HTTP_TIMEOUT_SECONDS);
        let fetch_handle = tokio::spawn(fetch_games_with_timeout(
            current_date_for_fetch,
            crate::constants::http_timeout_with_margin(http_timeout_seconds),
        ));

        // Animate the spinner while waiting for the fetch to complete
        let fetched = animate_during_fetch(state, fetch_handle)
            .await
            .filter(|day| !lacks_games_on_screen(state, day));
        let had_error = fetched.is_none();
        let should_retry = fetched.as_ref().is_none_or(|day| !day.complete);
        let (games, raw_fetched_date) =
            fetched.map(|day| (day.games, day.date)).unwrap_or_default();
        // Normalize the fetched date at the boundary to prevent whitespace
        // from poisoning current_date or causing spurious date-mismatch discards.
        let fetched_date = raw_fetched_date.trim().to_string();

        // Process the fetched data (change detection, page creation, etc.)
        let mut result = self
            .process_fetched_data(
                DataFetchParams {
                    current_date: state.current_date(),
                    last_games: state.change_detection.last_games(),
                    disable_links: config.disable_links,
                    compact_mode: config.compact_mode,
                    wide_mode: config.wide_mode,
                    preserved_page_for_restoration: games_page_to_keep(state),
                    is_date_change,
                    screen_lacks_games: lacks_games,
                },
                games,
                had_error,
                fetched_date,
                should_retry,
            )
            .await?;

        // Guard against silent date jumps during auto-refresh. The orchestrator's
        // fallback logic may return games from a completely different date (e.g.
        // jumping from today to a future date when no games exist for the requested
        // date). When a date is already set and the fetched date differs, discard
        // the results so the UI stays on the user's current date. When the fetched
        // date matches (or no date was previously set), update current_date to track
        // the actual date being displayed.
        if !result.had_error && !result.fetched_date.is_empty() {
            if should_discard_for_date_mismatch(state.current_date(), &result.fetched_date) {
                tracing::warn!(
                    "Auto-refresh returned date {} but current date is {:?}, discarding to prevent date jump",
                    result.fetched_date,
                    state.current_date()
                );
                return Ok(discard_other_dates_games(
                    state,
                    config,
                    entering_games_view,
                ));
            }
            state.set_current_date(Some(result.fetched_date.clone()));
            tracing::debug!("Updated current_date to: {:?}", state.current_date());
        }

        if let Some(page) = page_for_blank_screen(state, &result, config, entering_games_view) {
            result.new_page = Some(page);
            result.needs_render = true;
        }

        Ok(result)
    }

    /// Perform standings-specific refresh cycle.
    ///
    /// Shows a subtle spinner for auto-refreshes (when the current page is already
    /// a standings page) vs a full loading screen for initial loads. Detects unchanged
    /// data via hashing and skips UI rebuild when standings have not changed.
    async fn perform_standings_refresh(
        &self,
        state: &mut InteractiveState,
        config: &RefreshCycleConfig,
        live_mode: bool,
        preserved_page: Option<usize>,
        last_games: &[GameData],
    ) -> Result<RefreshResult, AppError> {
        tracing::info!("Fetching standings data (live_mode: {live_mode})");

        let is_auto_refresh = state.current_page().is_some_and(|p| p.is_standings_page())
            && state.change_detection.last_standings_hash().is_some();

        let fetched = fetch_with_progress(
            state,
            &STANDINGS_FETCH,
            is_auto_refresh,
            config.disable_links,
            move |app_config| async move { fetch_standings(&app_config, live_mode).await },
        )
        .await?;

        let outcome = match fetched {
            None => PageRefreshOutcome::Failed,
            Some((mut standings, playoffs_lines)) => {
                tracing::info!("Standings fetched: {} teams", standings.len());
                if live_mode {
                    mark_live_teams_from_games(&mut standings, last_games);
                }
                let new_hash = calculate_standings_hash(&standings, &playoffs_lines, live_mode);
                let changed = state.change_detection.update_standings_hash(new_hash);
                page_outcome(changed, is_auto_refresh, || {
                    navigation_manager::create_standings_page(
                        &standings,
                        &playoffs_lines,
                        live_mode,
                        config.disable_links,
                        config.compact_mode,
                        config.wide_mode,
                    )
                })
            }
        };

        Ok(finish_page_refresh(
            state,
            is_auto_refresh,
            outcome,
            TeletextPage::is_standings_page,
            || {
                let mut page = TeletextPage::new(
                    STANDINGS_FETCH.page_number,
                    "JÄÄKIEKKO",
                    STANDINGS_FETCH.subheader,
                )
                .with_video_links_disabled(config.disable_links)
                .with_compact_mode(config.compact_mode)
                .with_wide_mode(config.wide_mode);
                page.add_error_message("Sarjataulukon lataus epäonnistui.");
                page.add_error_message("Paina 's' palataksesi otteluihin.");
                page
            },
            preserved_page,
        ))
    }

    /// Perform bracket-specific refresh cycle.
    ///
    /// Shows a subtle spinner for auto-refreshes (when the current page is already
    /// a bracket page) vs a full loading screen for initial loads. Detects unchanged
    /// data via hashing and skips UI rebuild when bracket data has not changed.
    async fn perform_bracket_refresh(
        &self,
        state: &mut InteractiveState,
        config: &RefreshCycleConfig,
        preserved_page: Option<usize>,
    ) -> Result<RefreshResult, AppError> {
        tracing::info!("Fetching bracket data");

        let is_auto_refresh = state.current_page().is_some_and(|p| p.is_bracket_page())
            && state.change_detection.last_bracket_hash().is_some();

        let fetched = fetch_with_progress(
            state,
            &BRACKET_FETCH,
            is_auto_refresh,
            config.disable_links,
            |app_config| async move {
                crate::data_fetcher::api::bracket_api::fetch_playoff_bracket(&app_config).await
            },
        )
        .await?;

        let (terminal_width, terminal_height) = crossterm::terminal::size().unwrap_or((80, 24));
        let outcome = match fetched {
            None => PageRefreshOutcome::Failed,
            Some(bracket) => {
                tracing::info!("Bracket fetched: has_data={}", bracket.has_data);
                state.navigation.has_bracket_data = bracket.has_data;
                let changed = state
                    .change_detection
                    .update_bracket(&bracket, (terminal_width, terminal_height));
                page_outcome(changed, is_auto_refresh, || {
                    navigation_manager::create_bracket_page(
                        &bracket,
                        config.disable_links,
                        terminal_width,
                        terminal_height,
                    )
                })
            }
        };

        Ok(finish_page_refresh(
            state,
            is_auto_refresh,
            outcome,
            TeletextPage::is_bracket_page,
            || {
                let mut page = TeletextPage::new(
                    BRACKET_FETCH.page_number,
                    "JÄÄKIEKKO",
                    BRACKET_FETCH.subheader,
                )
                .with_video_links_disabled(config.disable_links);
                page.add_error_message("Pudotuspelien lataus epäonnistui.");
                page.add_error_message("Paina 'p' palataksesi.");
                page
            },
            preserved_page,
        ))
    }

    /// Perform calendar-specific refresh cycle: fetches the season of the
    /// selected day.
    ///
    /// When the calendar of that season is already on screen, this is an
    /// auto-refresh with a spinner; otherwise a loading page shows while the
    /// season is fetched.
    async fn perform_calendar_refresh(
        &self,
        state: &mut InteractiveState,
        config: &RefreshCycleConfig,
    ) -> Result<RefreshResult, AppError> {
        let cursor = *state
            .navigation
            .calendar_cursor
            .get_or_insert_with(|| chrono::Local::now().date_naive());
        let season = crate::data_fetcher::models::calendar::season_for_date(cursor);
        tracing::info!("Fetching calendar for season {season}");

        let is_auto_refresh = state.current_page().is_some_and(|p| p.is_calendar_page())
            && state
                .change_detection
                .last_calendar()
                .is_some_and(|calendar| calendar.covers(cursor));

        let fetched = fetch_with_progress(
            state,
            &CALENDAR_FETCH,
            is_auto_refresh,
            config.disable_links,
            move |app_config| async move {
                crate::data_fetcher::api::calendar_api::fetch_season_calendar(&app_config, season)
                    .await
            },
        )
        .await?;

        Ok(finish_calendar_refresh(
            state,
            CalendarRefresh {
                fetched,
                cursor,
                is_auto_refresh,
                disable_links: config.disable_links,
                terminal_size: crossterm::terminal::size().unwrap_or((80, 24)),
            },
        ))
    }

    /// Process refresh results and update state
    pub fn process_refresh_results(
        &self,
        state: &mut InteractiveState,
        result: &RefreshResult,
    ) -> bool {
        let mut needs_state_render = false;

        // Skip change detection for results that carry no meaningful game data
        // (date-mismatch discards, standings or bracket refreshes, or transient-empty preserves)
        // to avoid clearing last_games state
        if result.skip_change_detection {
            tracing::debug!(
                "Skipping change detection (standings, bracket, date-mismatch, or transient-empty preserve)"
            );
            // Still hide the auto-refresh spinner so it doesn't stay stuck
            if let Some(page) = state.current_page_mut()
                && page.is_auto_refresh_indicator_active()
            {
                page.hide_auto_refresh_indicator();
                page.skip_next_screen_clear();
                state.request_render();
                needs_state_render = true;
            }
            return needs_state_render;
        }

        // A failed games fetch returns an empty list. Handle it before change
        // detection: otherwise the empty list counts as a change, overwrites
        // last_games, skips the error warning, and makes the next refresh use
        // the 60 s "no games" interval. (Standings and bracket failures return
        // earlier, via skip_change_detection.)
        if result.had_error {
            tracing::debug!(
                "Refresh failed; keeping last_games and showing the error warning until a retry succeeds"
            );
            if let Some(page) = state.current_page_mut() {
                page.show_error_warning();
                if page.is_auto_refresh_indicator_active() {
                    page.hide_auto_refresh_indicator();
                    page.skip_next_screen_clear();
                }
                state.request_render();
                needs_state_render = true;
            }
            return needs_state_render;
        }

        // Change detection using a simple hash of game data
        let games_hash = calculate_games_hash(&result.games);
        let data_changed = state
            .change_detection
            .update_and_check_changes(&result.games, games_hash);

        if data_changed {
            tracing::debug!("Data changed, updating UI");

            // Log specific changes for live games to help debug game clock updates
            self.log_game_changes(state, &result.games);

            // Update the current page if we have a new one
            if let Some(_new_page) = result.new_page.as_ref() {
                // We need to take ownership of the page, not clone it
                // Since we can't clone TeletextPage, we'll need to restructure this
                // For now, we'll handle this in the calling code
            }
        } else {
            // Track ongoing games with static time to confirm API limitations
            self.analyze_ongoing_games(&result.games);

            // Check if all games are scheduled (future games) - only relevant if no ongoing games
            self.analyze_game_schedule(&result.games);

            tracing::debug!("No data changes detected, skipping UI update");
        }

        // Warn when some games may be missing. Otherwise clear any warning left
        // by an earlier failure.
        if let Some(page) = state.current_page_mut()
            && page.is_error_warning_active() != result.should_retry
        {
            if result.should_retry {
                page.show_error_warning();
            } else {
                page.hide_error_warning();
            }
            state.request_render();
            needs_state_render = true;
        }
        state
            .change_detection
            .update_state(result.games.clone(), games_hash);
        // A successful games refresh has set current_date to the fetched date
        let games_date = state.current_date().clone();
        state.change_detection.set_last_games_date(games_date);
        state
            .change_detection
            .set_last_games_incomplete(result.should_retry);

        // Hide auto-refresh spinner after fetch completes
        if let Some(page) = state.current_page_mut()
            && page.is_auto_refresh_indicator_active()
        {
            page.hide_auto_refresh_indicator();
            if !data_changed {
                page.skip_next_screen_clear();
            }
            state.request_render();
            needs_state_render = true;
        }

        needs_state_render
    }

    /// Update refresh timing and backoff state
    pub fn update_refresh_timing(&self, state: &mut InteractiveState, should_retry: bool) {
        state.clear_refresh_flag();

        // Only update last_auto_refresh if we shouldn't retry
        // This ensures that failed auto-refresh attempts will be retried on the next cycle
        if !should_retry {
            state.timers.update_auto_refresh();
            // Reset backoff window after a successful cycle
            if state.adaptive_polling.retry_backoff() > Duration::from_secs(0) {
                tracing::debug!("Resetting retry backoff after successful refresh");
            }
            state.adaptive_polling.reset_backoff();
            tracing::trace!("Auto-refresh cycle completed successfully");
        } else {
            state.adaptive_polling.apply_backoff();
            let jittered_secs = state.adaptive_polling.retry_backoff().as_secs_f64();
            tracing::debug!("Auto-refresh failed; applying retry backoff of {jittered_secs:.2}s");
        }
    }

    /// Monitor cache usage and log statistics for long-running sessions
    pub async fn monitor_cache_usage(&self) {
        // The LRU cache automatically manages memory by evicting least recently used entries
        // when it reaches capacity. We just need to log the current state for monitoring.
        use crate::data_fetcher::cache::{get_all_cache_stats, get_detailed_cache_debug_info};

        let stats = get_all_cache_stats().await;

        fn usage_percent(size: usize, capacity: usize) -> usize {
            (size * 100).checked_div(capacity).unwrap_or(0)
        }

        tracing::debug!(
            "Cache status - Player: {}/{} ({}%), Tournament: {}/{} ({}%), Detailed Game: {}/{} ({}%), Goal Events: {}/{} ({}%), HTTP Response: {}/{} ({}%)",
            stats.player_cache.size,
            stats.player_cache.capacity,
            usage_percent(stats.player_cache.size, stats.player_cache.capacity),
            stats.tournament_cache.size,
            stats.tournament_cache.capacity,
            usage_percent(stats.tournament_cache.size, stats.tournament_cache.capacity),
            stats.detailed_game_cache.size,
            stats.detailed_game_cache.capacity,
            usage_percent(
                stats.detailed_game_cache.size,
                stats.detailed_game_cache.capacity
            ),
            stats.goal_events_cache.size,
            stats.goal_events_cache.capacity,
            usage_percent(
                stats.goal_events_cache.size,
                stats.goal_events_cache.capacity
            ),
            stats.http_response_cache.size,
            stats.http_response_cache.capacity,
            usage_percent(
                stats.http_response_cache.size,
                stats.http_response_cache.capacity
            )
        );

        // Log detailed cache information for debugging if needed
        if tracing::enabled!(tracing::Level::TRACE) {
            let debug_info = get_detailed_cache_debug_info().await;
            tracing::trace!("Detailed cache debug info: {debug_info}");
        }

        // The LRU cache implementation automatically handles memory management,
        // so we don't need manual cleanup logic anymore.
        // This ensures that the oldest/least recently used entries are always removed first.
    }

    /// Check if cache monitoring should be performed
    pub fn should_monitor_cache(&self, state: &InteractiveState) -> bool {
        state.timers.cache_monitor_timer.elapsed() >= self.cache_config.cache_monitor_interval
    }

    /// Update cache monitoring timer
    pub fn update_cache_monitor_timer(&self, state: &mut InteractiveState) {
        state.timers.update_cache_monitor();
    }

    /// Log detailed changes for live games to help debug game clock updates
    fn log_game_changes(&self, state: &InteractiveState, new_games: &[GameData]) {
        if !state.change_detection.last_games().is_empty()
            && new_games.len() == state.change_detection.last_games().len()
        {
            for (i, (new_game, old_game)) in new_games
                .iter()
                .zip(state.change_detection.last_games().iter())
                .enumerate()
            {
                if new_game.played_time != old_game.played_time
                    && new_game.score_type == ScoreType::Ongoing
                {
                    tracing::info!(
                        "Game clock update detected: Game {} - {} vs {} - time changed from {}s to {}s",
                        i + 1,
                        new_game.home_team,
                        new_game.away_team,
                        old_game.played_time,
                        new_game.played_time
                    );
                }
            }
        }
    }

    /// Analyze ongoing games with static time to confirm API limitations
    fn analyze_ongoing_games(&self, games: &[GameData]) {
        let ongoing_games: Vec<_> = games
            .iter()
            .enumerate()
            .filter(|(_, game)| game.score_type == ScoreType::Ongoing)
            .collect();

        if !ongoing_games.is_empty() {
            tracing::debug!(
                "No data changes detected despite {} ongoing game(s): {}",
                ongoing_games.len(),
                ongoing_games
                    .iter()
                    .map(|(i, game)| format!(
                        "{}. {} vs {} ({}s)",
                        i + 1,
                        game.home_team,
                        game.away_team,
                        game.played_time
                    ))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
    }

    /// Analyze game schedule for future games and auto-refresh decisions
    fn analyze_game_schedule(&self, games: &[GameData]) {
        // Check if all games are scheduled (future games) - only relevant if no ongoing games
        let has_ongoing_games = has_live_games_from_game_data(games);
        let all_scheduled =
            !games.is_empty() && games.iter().all(navigation_manager::starts_after_today);

        if all_scheduled && !has_ongoing_games {
            tracing::info!("All games are scheduled - auto-refresh disabled");
        } else if has_ongoing_games {
            tracing::info!("Ongoing games detected - auto-refresh enabled");
        }
    }
}

impl Default for RefreshCoordinator {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_refresh_coordinator_creation() {
        let coordinator = RefreshCoordinator::new();
        // RefreshCoordinator should be created successfully
        assert_eq!(
            coordinator.cache_config.cache_monitor_interval,
            Duration::from_secs(300)
        );
        assert_eq!(coordinator.consecutive_transient_empty, 0);
    }

    #[test]
    fn test_refresh_coordinator_default() {
        let coordinator = RefreshCoordinator::default();
        // Should be equivalent to RefreshCoordinator::new()
        assert_eq!(
            coordinator.cache_config.cache_monitor_interval,
            Duration::from_secs(300)
        );
    }

    #[test]
    fn test_cache_monitoring_config_default() {
        let config = CacheMonitoringConfig::default();
        assert_eq!(config.cache_monitor_interval, Duration::from_secs(300));
    }

    #[test]
    fn test_data_fetch_params() {
        let current_date = Some("2024-01-15".to_string());
        let games = vec![];
        let params = DataFetchParams {
            current_date: &current_date,
            last_games: &games,
            disable_links: false,
            compact_mode: false,
            wide_mode: false,
            preserved_page_for_restoration: None,
            is_date_change: false,
            screen_lacks_games: false,
        };

        assert_eq!(params.current_date, &Some("2024-01-15".to_string()));
        assert!(!params.disable_links);
        assert!(!params.compact_mode);
        assert!(!params.wide_mode);
        assert_eq!(params.preserved_page_for_restoration, None);
    }

    #[test]
    fn test_refresh_cycle_config() {
        let config = RefreshCycleConfig {
            min_refresh_interval: Some(10),
            disable_links: true,
            compact_mode: false,
            wide_mode: true,
        };

        assert_eq!(config.min_refresh_interval, Some(10));
        assert!(config.disable_links);
        assert!(!config.compact_mode);
        assert!(config.wide_mode);
    }

    #[test]
    fn test_should_discard_for_date_mismatch_different_dates() {
        let current = Some("2025-03-13".to_string());
        assert!(should_discard_for_date_mismatch(&current, "2025-03-20"));
    }

    #[test]
    fn test_should_discard_for_date_mismatch_same_date() {
        let current = Some("2025-03-13".to_string());
        assert!(!should_discard_for_date_mismatch(&current, "2025-03-13"));
    }

    #[test]
    fn test_should_discard_for_date_mismatch_no_current_date() {
        assert!(!should_discard_for_date_mismatch(&None, "2025-03-20"));
    }

    #[test]
    fn test_should_discard_for_date_mismatch_empty_fetched() {
        let current = Some("2025-03-13".to_string());
        // Empty fetched date is guarded by the caller with `!result.fetched_date.is_empty()`,
        // but the function itself treats it as a mismatch (defense-in-depth)
        assert!(should_discard_for_date_mismatch(&current, ""));
    }

    #[test]
    fn test_should_discard_for_date_mismatch_empty_current_date() {
        // Some("") should be treated as unset, not as a date to compare against
        let current = Some("".to_string());
        assert!(!should_discard_for_date_mismatch(&current, "2025-03-20"));
    }

    #[test]
    fn test_should_discard_for_date_mismatch_whitespace_current_date() {
        // Some("  ") should be treated as unset, like Some("")
        let current = Some("  ".to_string());
        assert!(!should_discard_for_date_mismatch(&current, "2025-03-20"));
    }

    #[test]
    fn test_standings_live_mode_uses_live_refresh_interval() {
        let mut state = InteractiveState::new(Some("2025-03-13".to_string()));
        // Clear the initial refresh flag so the interval logic is exercised
        state.clear_refresh_flag();
        state.toggle_view(); // Games -> Standings { live_mode: false }
        state.toggle_live_mode(); // Standings { live_mode: true }

        let config = RefreshCycleConfig {
            min_refresh_interval: None,
            disable_links: false,
            compact_mode: false,
            wide_mode: false,
        };

        let coordinator = RefreshCoordinator::new();

        // With last_auto_refresh just now, should NOT trigger (interval not elapsed)
        state.timers.last_auto_refresh = std::time::Instant::now();
        assert!(!coordinator.should_trigger_refresh(&state, &config));

        // With last_auto_refresh 16s ago, SHOULD trigger (15s interval elapsed)
        // Use a non-historical date so is_historical_date doesn't block auto-refresh
        state.set_current_date(Some("2099-03-13".to_string()));
        state.timers.last_auto_refresh = std::time::Instant::now()
            .checked_sub(Duration::from_secs(16))
            .unwrap();
        assert!(coordinator.should_trigger_refresh(&state, &config));
    }

    #[test]
    fn test_live_interval_is_the_same_on_a_full_round() {
        // Live games are refreshed every 15 seconds however many there are
        let mut state = InteractiveState::new(Some("2099-03-13".to_string()));
        state.clear_refresh_flag();

        let teams = [
            ("TPS", "HIFK"),
            ("Ilves", "Lukko"),
            ("Tappara", "KalPa"),
            ("Pelicans", "JYP"),
            ("KooKoo", "SaiPa"),
            ("Ässät", "Sport"),
        ];
        let games: Vec<_> = teams
            .iter()
            .map(|(h, a)| {
                let mut game = crate::testing_utils::TestDataBuilder::create_basic_game(h, a);
                game.score_type = crate::teletext_ui::ScoreType::Ongoing;
                game
            })
            .collect();
        let hash = calculate_games_hash(&games);
        state.change_detection.update_state(games, hash);

        let config = |min_refresh_interval| RefreshCycleConfig {
            min_refresh_interval,
            disable_links: false,
            compact_mode: false,
            wide_mode: false,
        };
        let coordinator = RefreshCoordinator::new();
        state.timers.last_auto_refresh = std::time::Instant::now()
            .checked_sub(Duration::from_secs(16))
            .unwrap();

        assert!(coordinator.should_trigger_refresh(&state, &config(None)));
        assert!(
            !coordinator.should_trigger_refresh(&state, &config(Some(30))),
            "--min-refresh-interval still limits it"
        );

        state.toggle_view(); // Games -> Standings { live_mode: false }
        state.toggle_live_mode(); // Standings { live_mode: true }
        state.clear_refresh_flag();
        assert!(coordinator.should_trigger_refresh(&state, &config(None)));
    }

    #[tokio::test]
    async fn test_bracket_check_runs_in_the_background_and_reports_once() {
        let start = Instant::now();
        let mut check = BracketCheck::new(start);
        let (answer, wait_for_answer) = tokio::sync::oneshot::channel::<bool>();

        let running = check
            .poll(start, || tokio::spawn(async { wait_for_answer.await.ok() }))
            .await;
        assert_eq!(running, None, "the check must not hold up the first games");

        answer.send(true).unwrap();
        assert_eq!(finish_bracket_check(&mut check, start).await, Some(true));

        let later = start + Duration::from_secs(3600);
        let after = check
            .poll(later, || unreachable!("the answer is known"))
            .await;
        assert_eq!(after, None);
    }

    #[tokio::test]
    async fn test_failed_bracket_check_is_retried_after_a_pause() {
        let start = Instant::now();
        let mut check = BracketCheck::new(start);
        check.poll(start, || tokio::spawn(async { None })).await;
        assert_eq!(finish_bracket_check(&mut check, start).await, None);

        let too_early = start + BRACKET_CHECK_RETRY_INTERVAL - Duration::from_secs(1);
        check
            .poll(too_early, || unreachable!("retried too early"))
            .await;

        let retry_at = start + BRACKET_CHECK_RETRY_INTERVAL;
        check
            .poll(retry_at, || tokio::spawn(async { Some(false) }))
            .await;
        assert_eq!(
            finish_bracket_check(&mut check, retry_at).await,
            Some(false),
            "a season without a bracket is an answer too"
        );
    }

    /// Lets the running check's task finish, then polls the check.
    async fn finish_bracket_check(check: &mut BracketCheck, now: Instant) -> Option<bool> {
        while matches!(&check.state, BracketCheckState::Running(task) if !task.is_finished()) {
            tokio::task::yield_now().await;
        }
        check
            .poll(now, || unreachable!("the check is running already"))
            .await
    }

    #[test]
    fn test_standings_non_live_mode_uses_default_refresh_interval() {
        // Use a non-historical date so is_historical_date doesn't block auto-refresh
        let mut state = InteractiveState::new(Some("2099-03-13".to_string()));
        state.clear_refresh_flag();
        state.toggle_view(); // Games -> Standings { live_mode: false }

        let config = RefreshCycleConfig {
            min_refresh_interval: None,
            disable_links: false,
            compact_mode: false,
            wide_mode: false,
        };

        let coordinator = RefreshCoordinator::new();

        // With last_auto_refresh 16s ago, should NOT trigger for non-live standings
        // (falls through to calculate_auto_refresh_interval which returns 60s with no games)
        state.timers.last_auto_refresh = std::time::Instant::now()
            .checked_sub(Duration::from_secs(16))
            .unwrap();
        assert!(!coordinator.should_trigger_refresh(&state, &config));
    }

    #[test]
    fn test_process_refresh_results_skips_discarded() {
        let coordinator = RefreshCoordinator::new();
        let mut state = InteractiveState::new(Some("2025-03-13".to_string()));

        // Seed state with some games
        let mut game = crate::testing_utils::TestDataBuilder::create_basic_game("TPS", "HIFK");
        game.result = "3-2".to_string();
        let games_hash = calculate_games_hash(std::slice::from_ref(&game));
        state
            .change_detection
            .update_state(vec![game.clone()], games_hash);

        // Process a date-mismatch-discarded result
        let discarded_result = RefreshResult {
            games: vec![],
            had_error: false,
            fetched_date: "2025-03-13".to_string(),
            should_retry: false,
            new_page: None,
            needs_render: false,
            skip_change_detection: true,
        };
        coordinator.process_refresh_results(&mut state, &discarded_result);

        // last_games should be preserved, not cleared
        assert_eq!(state.change_detection.last_games().len(), 1);
        assert_eq!(state.change_detection.last_games()[0].home_team, "TPS");
    }

    #[test]
    fn test_process_refresh_results_updates_state_on_success() {
        let coordinator = RefreshCoordinator::new();
        let mut state = InteractiveState::new(Some("2025-03-13".to_string()));

        let mut game = crate::testing_utils::TestDataBuilder::create_basic_game("TPS", "HIFK");
        game.result = "3-2".to_string();

        let result = RefreshResult {
            games: vec![game.clone()],
            had_error: false,
            fetched_date: "2025-03-13".to_string(),
            should_retry: false,
            new_page: None,
            needs_render: false,
            skip_change_detection: false,
        };
        coordinator.process_refresh_results(&mut state, &result);

        assert_eq!(state.change_detection.last_games().len(), 1);
        assert_eq!(state.change_detection.last_games()[0].home_team, "TPS");
        // The games are known to be that date's, so its games page can be
        // rebuilt from them, but not another date's
        assert!(
            state
                .change_detection
                .has_games_of(&Some("2025-03-13".to_string()))
        );
        assert!(
            !state
                .change_detection
                .has_games_of(&Some("2025-03-14".to_string()))
        );
    }

    #[test]
    fn test_failed_fetch_leaves_games_of_previous_date() {
        // Picking a day in the calendar and failing to fetch it must not make
        // the old day's games pass as the new day's
        let coordinator = RefreshCoordinator::new();
        let mut state = InteractiveState::new(Some("2025-03-13".to_string()));
        let game = crate::testing_utils::TestDataBuilder::create_basic_game("TPS", "HIFK");
        let result = RefreshResult {
            games: vec![game],
            had_error: false,
            fetched_date: "2025-03-13".to_string(),
            should_retry: false,
            new_page: None,
            needs_render: false,
            skip_change_detection: false,
        };
        coordinator.process_refresh_results(&mut state, &result);

        state.set_current_date(Some("2025-03-20".to_string()));
        coordinator.process_refresh_results(&mut state, &empty_result(true));

        assert!(
            !state.change_detection.has_games_of(state.current_date()),
            "last_games still belong to 2025-03-13"
        );
    }

    fn blank_screen_test_config() -> RefreshCycleConfig {
        RefreshCycleConfig {
            min_refresh_interval: None,
            disable_links: false,
            compact_mode: false,
            wide_mode: false,
        }
    }

    fn empty_result(had_error: bool) -> RefreshResult {
        RefreshResult {
            games: vec![],
            had_error,
            fetched_date: String::new(),
            should_retry: had_error,
            new_page: None,
            needs_render: false,
            skip_change_detection: !had_error,
        }
    }

    #[test]
    fn test_blank_screen_gets_no_games_page_for_requested_date() {
        // --date on a day without games: the fetched next-game-day result is
        // discarded. Without this page, nothing is drawn.
        let state = InteractiveState::new(Some("2026-09-28".to_string()));

        let page = page_for_blank_screen(
            &state,
            &empty_result(false),
            &blank_screen_test_config(),
            false,
        )
        .expect("a blank screen should get a page");

        assert!(page.has_error_message("Ei otteluita päivälle"));
    }

    #[test]
    fn test_blank_screen_gets_error_page_when_fetch_failed() {
        let state = InteractiveState::new(Some("2026-09-28".to_string()));

        let page = page_for_blank_screen(
            &state,
            &empty_result(true),
            &blank_screen_test_config(),
            false,
        )
        .expect("a failed first fetch should get a page");

        assert!(page.has_error_message("Otteluiden haku epäonnistui"));
    }

    #[test]
    fn test_existing_page_is_not_replaced_by_blank_screen_page() {
        let mut state = InteractiveState::new(Some("2026-09-28".to_string()));
        state.set_current_page(
            TeletextPage::new(221, "JÄÄKIEKKO", "SM-LIIGA").with_ignore_height_limit(true),
        );

        assert!(
            page_for_blank_screen(
                &state,
                &empty_result(true),
                &blank_screen_test_config(),
                false
            )
            .is_none()
        );
    }

    #[test]
    fn test_calendar_left_on_screen_gets_page_for_picked_day() {
        // A day picked in the calendar whose games the games endpoint doesn't
        // have: the result is discarded, and the calendar must not stay up
        // in the games view.
        let mut state = InteractiveState::new(Some("2026-11-27".to_string()));
        let mut calendar_page = TeletextPage::new(224, "JÄÄKIEKKO", "OTTELUKALENTERI");
        calendar_page.set_calendar_page(true);
        state.set_current_page(calendar_page);

        let page = page_for_blank_screen(
            &state,
            &empty_result(false),
            &blank_screen_test_config(),
            false,
        )
        .expect("the calendar page counts as blank in the games view");

        assert!(page.has_error_message("Ei otteluita päivälle"));
    }

    fn calendar_fetch(starts: &[&str], complete: bool) -> SeasonCalendarFetch {
        let games: Vec<_> = starts
            .iter()
            .zip(1..)
            .map(|(start, id)| crate::data_fetcher::models::ScheduleApiGame {
                id,
                season: 2027,
                start: start.to_string(),
                home_team_name: "Tappara".to_string(),
                away_team_name: "HIFK".to_string(),
                serie: 1,
                finished_type: None,
                started: false,
                ended: false,
                game_time: None,
                play_off_phase: None,
                play_off_pair: None,
                play_off_req_wins: None,
                home_team_goals: 0,
                away_team_goals: 0,
            })
            .collect();
        SeasonCalendarFetch {
            calendar: crate::data_fetcher::models::calendar::SeasonCalendar::from_schedule(
                2027, &games,
            ),
            complete,
        }
    }

    fn calendar_refresh(
        fetched: Option<SeasonCalendarFetch>,
        is_auto_refresh: bool,
    ) -> CalendarRefresh {
        CalendarRefresh {
            fetched,
            cursor: chrono::NaiveDate::from_ymd_opt(2026, 11, 27).unwrap(),
            is_auto_refresh,
            disable_links: false,
            terminal_size: (100, 30),
        }
    }

    /// A state with the calendar of `stored` on screen
    fn state_showing_calendar(stored: SeasonCalendarFetch) -> InteractiveState {
        let mut state = InteractiveState::new(None);
        state.change_detection.update_calendar(stored.calendar);
        let mut page = TeletextPage::new(224, "JÄÄKIEKKO", "OTTELUKALENTERI");
        page.set_calendar_page(true);
        state.set_current_page(page);
        state
    }

    const FRIDAY_GAME: &str = "2026-11-27T15:30:00Z";
    const SATURDAY_GAME: &str = "2026-11-28T14:00:00Z";

    #[test]
    fn test_calendar_first_load_failure_shows_error_page() {
        let mut state = InteractiveState::new(None);

        let result = finish_calendar_refresh(&mut state, calendar_refresh(None, false));

        let page = result.new_page.expect("a failed first load needs a page");
        assert!(page.has_error_message("Otteluohjelman lataus epäonnistui."));
        assert!(result.should_retry);
    }

    #[test]
    fn test_calendar_auto_refresh_failure_keeps_calendar_with_warning() {
        let mut state = state_showing_calendar(calendar_fetch(&[FRIDAY_GAME], true));

        let result = finish_calendar_refresh(&mut state, calendar_refresh(None, true));

        assert!(result.new_page.is_none(), "the calendar stays on screen");
        assert!(state.current_page().unwrap().is_error_warning_active());
        assert!(result.should_retry);
    }

    #[test]
    fn test_calendar_first_load_of_stored_season_builds_page() {
        // Coming back to the calendar: the season is stored and unchanged,
        // but no calendar is on screen yet
        let mut state = InteractiveState::new(None);
        state
            .change_detection
            .update_calendar(calendar_fetch(&[FRIDAY_GAME], true).calendar);

        let result = finish_calendar_refresh(
            &mut state,
            calendar_refresh(Some(calendar_fetch(&[FRIDAY_GAME], true)), false),
        );

        let page = result.new_page.expect("the calendar must be shown");
        assert!(page.is_calendar_page());
        assert!(!result.should_retry);
    }

    #[test]
    fn test_unchanged_calendar_auto_refresh_keeps_page() {
        let mut state = state_showing_calendar(calendar_fetch(&[FRIDAY_GAME], true));

        let result = finish_calendar_refresh(
            &mut state,
            calendar_refresh(Some(calendar_fetch(&[FRIDAY_GAME], true)), true),
        );

        assert!(result.new_page.is_none());
        assert!(!result.should_retry);
    }

    #[test]
    fn test_incomplete_calendar_on_first_load_is_shown_with_warning() {
        let mut state = InteractiveState::new(None);

        let result = finish_calendar_refresh(
            &mut state,
            calendar_refresh(Some(calendar_fetch(&[FRIDAY_GAME], false)), false),
        );

        let page = result.new_page.expect("the games that came are shown");
        assert!(page.is_calendar_page());
        assert!(
            page.is_error_warning_active(),
            "the user must see that games may be missing"
        );
        assert!(result.should_retry);
    }

    #[test]
    fn test_incomplete_calendar_does_not_replace_complete_one() {
        // A failed playoffs fetch must not empty the playoff days on screen
        let mut state = state_showing_calendar(calendar_fetch(&[FRIDAY_GAME, SATURDAY_GAME], true));

        let result = finish_calendar_refresh(
            &mut state,
            calendar_refresh(Some(calendar_fetch(&[FRIDAY_GAME], false)), true),
        );

        assert!(result.new_page.is_none());
        assert!(state.current_page().unwrap().is_error_warning_active());
        assert!(result.should_retry);
        assert_eq!(
            state.change_detection.last_calendar().unwrap().game_count(),
            2,
            "the stored season keeps the missing games"
        );
    }

    #[test]
    fn test_page_of_view_being_left_counts_as_blank() {
        // Back from standings to a date whose fetch fails: the standings must
        // not stay on screen in the games view
        let mut state = InteractiveState::new(Some("2025-03-20".to_string()));
        state.set_current_page(TeletextPage::new(222, "JÄÄKIEKKO", "SARJATAULUKKO"));

        let page = page_for_blank_screen(
            &state,
            &empty_result(true),
            &blank_screen_test_config(),
            true,
        )
        .expect("the standings page shows nothing of the games view");
        assert!(page.has_error_message("Otteluiden haku epäonnistui."));
        assert!(
            page_for_blank_screen(
                &state,
                &empty_result(true),
                &blank_screen_test_config(),
                false
            )
            .is_none(),
            "a games page on screen keeps showing, with the warning"
        );
    }

    #[tokio::test]
    async fn test_games_page_is_rebuilt_only_from_games_of_its_date() {
        let coordinator = RefreshCoordinator::new();
        let mut state = InteractiveState::new(Some("2025-03-13".to_string()));
        let game = crate::testing_utils::TestDataBuilder::create_basic_game("TPS", "HIFK");
        let fetched = RefreshResult {
            games: vec![game],
            had_error: false,
            fetched_date: "2025-03-13".to_string(),
            should_retry: false,
            new_page: None,
            needs_render: false,
            skip_change_detection: false,
        };
        coordinator.process_refresh_results(&mut state, &fetched);
        let config = blank_screen_test_config();

        state.navigation.preserved_games_page = Some(0);
        let rebuilt = rebuild_preserved_games_page(&mut state, &config)
            .await
            .expect("the games of the date on screen are at hand");
        assert!(rebuilt.new_page.is_some());

        // A day picked in the calendar whose fetch failed
        state.set_current_date(Some("2025-03-20".to_string()));
        state.navigation.preserved_games_page = Some(0);
        assert!(
            rebuild_preserved_games_page(&mut state, &config)
                .await
                .is_none(),
            "2025-03-13's games must not be shown as 2025-03-20's"
        );
        assert_eq!(state.navigation.preserved_games_page, None);
    }

    fn blank_screen_test_page() -> TeletextPage {
        TeletextPage::new(221, "JÄÄKIEKKO", "SM-LIIGA")
    }

    #[test]
    fn test_successful_first_fetch_keeps_its_own_page() {
        let state = InteractiveState::new(None);
        let mut result = empty_result(false);
        result.new_page = Some(blank_screen_test_page());

        assert!(
            page_for_blank_screen(&state, &result, &blank_screen_test_config(), false).is_none(),
            "a fetch that brings a page must not have it replaced"
        );
    }

    #[test]
    fn test_loading_screen_gets_error_page_when_fetch_failed() {
        // Moving to a historical date shows the loading screen; if that fetch
        // fails, the loading screen must not stay up.
        let mut state = InteractiveState::new(Some("2024-01-15".to_string()));
        let mut loading = blank_screen_test_page();
        loading.set_is_loading_page(true);
        state.set_current_page(loading);

        let page = page_for_blank_screen(
            &state,
            &empty_result(true),
            &blank_screen_test_config(),
            false,
        )
        .expect("a loading screen should be replaced after a failed fetch");

        assert!(page.has_error_message("Otteluiden haku epäonnistui"));
    }

    #[tokio::test]
    async fn test_failed_fetch_brings_no_loading_page() {
        // Without a date (first launch) and for historical dates, a fetch
        // normally brings a loading page. After a failure it would cover the
        // error page shown by the previous failed attempt.
        for current_date in [None, Some("2024-01-15".to_string())] {
            let mut coordinator = RefreshCoordinator::new();
            let params = DataFetchParams {
                current_date: &current_date,
                last_games: &[],
                disable_links: true,
                compact_mode: false,
                wide_mode: false,
                preserved_page_for_restoration: None,
                is_date_change: false,
                screen_lacks_games: false,
            };

            let result = coordinator
                .process_fetched_data(params, vec![], true, String::new(), true)
                .await
                .unwrap();

            assert!(
                result.new_page.is_none(),
                "failed fetch for {current_date:?} must not bring a page"
            );
        }
    }

    #[test]
    fn test_error_page_survives_a_second_failed_fetch() {
        let mut state = InteractiveState::new(None);
        let first = page_for_blank_screen(
            &state,
            &empty_result(true),
            &blank_screen_test_config(),
            false,
        )
        .expect("first failure shows the error page");
        state.set_current_page(first);

        assert!(
            page_for_blank_screen(
                &state,
                &empty_result(true),
                &blank_screen_test_config(),
                false
            )
            .is_none(),
            "the error page is kept, not rebuilt or replaced"
        );
    }

    #[test]
    fn test_process_refresh_results_keeps_last_games_on_fetch_error() {
        let coordinator = RefreshCoordinator::new();
        let mut state = InteractiveState::new(Some("2025-03-13".to_string()));
        state.set_current_page(
            TeletextPage::new(221, "JÄÄKIEKKO", "SM-LIIGA").with_ignore_height_limit(true),
        );

        let mut game = crate::testing_utils::TestDataBuilder::create_basic_game("TPS", "HIFK");
        game.result = "3-2".to_string();
        let games_hash = calculate_games_hash(std::slice::from_ref(&game));
        state
            .change_detection
            .update_state(vec![game.clone()], games_hash);

        if let Some(page) = state.current_page_mut() {
            page.show_auto_refresh_indicator();
        }

        // A failed fetch carries no games. It must not replace the last good data.
        let failed_result = RefreshResult {
            games: vec![],
            had_error: true,
            fetched_date: String::new(),
            should_retry: true,
            new_page: None,
            needs_render: false,
            skip_change_detection: false,
        };
        coordinator.process_refresh_results(&mut state, &failed_result);

        assert_eq!(state.change_detection.last_games().len(), 1);
        assert_eq!(state.change_detection.last_games()[0].home_team, "TPS");
        assert!(
            state
                .current_page_mut()
                .is_some_and(|page| page.is_error_warning_active()),
            "a failed refresh should show the error warning"
        );
        assert!(
            state
                .current_page_mut()
                .is_some_and(|page| !page.is_auto_refresh_indicator_active()),
            "a failed refresh should hide the auto-refresh spinner"
        );

        // The retry succeeds: the warning goes away and the new games replace the old ones
        let mut retried_game =
            crate::testing_utils::TestDataBuilder::create_basic_game("Tappara", "Ilves");
        retried_game.result = "1-0".to_string();
        let success_result = RefreshResult {
            games: vec![retried_game],
            had_error: false,
            fetched_date: "2025-03-13".to_string(),
            should_retry: false,
            new_page: None,
            needs_render: false,
            skip_change_detection: false,
        };
        coordinator.process_refresh_results(&mut state, &success_result);

        assert_eq!(state.change_detection.last_games()[0].home_team, "Tappara");
        assert!(
            state
                .current_page_mut()
                .is_some_and(|page| !page.is_error_warning_active()),
            "a successful retry should clear the error warning"
        );
    }

    #[test]
    fn test_should_discard_for_date_mismatch_whitespace_in_fetched_date() {
        // Trailing/leading whitespace in the fetched date should be treated
        // as equal to the trimmed variant, not cause a spurious discard.
        let current = Some("2025-03-13".to_string());
        assert!(!should_discard_for_date_mismatch(&current, "2025-03-13 "));
        assert!(!should_discard_for_date_mismatch(&current, " 2025-03-13"));
        assert!(!should_discard_for_date_mismatch(&current, " 2025-03-13 "));
    }

    #[test]
    fn test_should_discard_for_date_mismatch_whitespace_in_current_date() {
        // Whitespace in current_date should also be normalized for comparison
        let current = Some("2025-03-13 ".to_string());
        assert!(!should_discard_for_date_mismatch(&current, "2025-03-13"));
    }

    #[test]
    fn test_standings_refresh_result_preserves_last_games() {
        let coordinator = RefreshCoordinator::new();
        let mut state = InteractiveState::new(Some("2025-03-13".to_string()));

        // Seed state with some games
        let game = crate::testing_utils::TestDataBuilder::create_basic_game("TPS", "HIFK");
        let games_hash = calculate_games_hash(std::slice::from_ref(&game));
        state
            .change_detection
            .update_state(vec![game.clone()], games_hash);

        // Simulate a standings refresh result with skip_change_detection set to
        // prevent process_refresh_results from overwriting last_games with an empty vec
        let standings_result = RefreshResult {
            games: vec![],
            had_error: false,
            fetched_date: String::new(),
            should_retry: false,
            new_page: None,
            needs_render: true,
            skip_change_detection: true,
        };
        coordinator.process_refresh_results(&mut state, &standings_result);

        // last_games must be preserved, not overwritten with empty vec
        assert_eq!(state.change_detection.last_games().len(), 1);
        assert_eq!(state.change_detection.last_games()[0].home_team, "TPS");
    }

    #[test]
    fn test_reset_transient_empty_counter() {
        let mut coordinator = RefreshCoordinator::new();
        assert_eq!(coordinator.consecutive_transient_empty, 0);

        coordinator.consecutive_transient_empty = 2;
        coordinator.reset_transient_empty_counter();
        assert_eq!(coordinator.consecutive_transient_empty, 0);
    }

    #[test]
    fn test_reset_transient_empty_counter_noop_when_zero() {
        let mut coordinator = RefreshCoordinator::new();
        coordinator.reset_transient_empty_counter();
        assert_eq!(coordinator.consecutive_transient_empty, 0);
    }

    #[tokio::test]
    async fn test_transient_empty_preserves_existing_games() {
        let mut coordinator = RefreshCoordinator::new();
        let current_date = Some("2025-03-13".to_string());
        let last_games = vec![crate::testing_utils::TestDataBuilder::create_basic_game(
            "TPS", "HIFK",
        )];
        let params = DataFetchParams {
            current_date: &current_date,
            last_games: &last_games,
            disable_links: true,
            compact_mode: false,
            wide_mode: false,
            preserved_page_for_restoration: None,
            is_date_change: false,
            screen_lacks_games: false,
        };

        // First empty response — should preserve existing games
        let result = coordinator
            .process_fetched_data(params, vec![], false, "2025-03-13".to_string(), false)
            .await
            .unwrap();

        assert_eq!(result.games.len(), 1);
        assert_eq!(result.games[0].home_team, "TPS");
        assert!(result.skip_change_detection);
        assert!(
            !result.should_retry,
            "transient-empty preservation is a deliberate decision, not a failure"
        );
        assert!(!result.had_error);
        assert_eq!(coordinator.consecutive_transient_empty, 1);
    }

    #[tokio::test]
    async fn test_transient_empty_propagates_had_error() {
        let mut coordinator = RefreshCoordinator::new();
        let current_date = Some("2025-03-13".to_string());
        let last_games = vec![crate::testing_utils::TestDataBuilder::create_basic_game(
            "TPS", "HIFK",
        )];
        let params = DataFetchParams {
            current_date: &current_date,
            last_games: &last_games,
            disable_links: true,
            compact_mode: false,
            wide_mode: false,
            preserved_page_for_restoration: None,
            is_date_change: false,
            screen_lacks_games: false,
        };

        // Empty response with error — should NOT enter transient-empty branch;
        // errors follow the normal processing path so stale games are not silently preserved.
        let result = coordinator
            .process_fetched_data(params, vec![], true, "2025-03-13".to_string(), false)
            .await
            .unwrap();

        assert_eq!(result.games.len(), 0);
        assert!(result.had_error);
        assert!(!result.skip_change_detection);
        // Transient empty counter should NOT have been incremented for error responses
        assert_eq!(coordinator.consecutive_transient_empty, 0);
    }

    #[tokio::test]
    async fn test_transient_empty_accepts_after_threshold() {
        let mut coordinator = RefreshCoordinator::new();
        let current_date = Some("2025-03-13".to_string());
        let last_games = vec![crate::testing_utils::TestDataBuilder::create_basic_game(
            "TPS", "HIFK",
        )];

        // Exhaust transient empty allowance (MAX_TRANSIENT_EMPTY = 3)
        for i in 0..MAX_TRANSIENT_EMPTY {
            let params = DataFetchParams {
                current_date: &current_date,
                last_games: &last_games,
                disable_links: true,
                compact_mode: false,
                wide_mode: false,
                preserved_page_for_restoration: None,
                is_date_change: false,
                screen_lacks_games: false,
            };
            let result = coordinator
                .process_fetched_data(params, vec![], false, "2025-03-13".to_string(), false)
                .await
                .unwrap();
            assert_eq!(result.games.len(), 1, "cycle {i} should preserve games");
            assert!(result.skip_change_detection);
        }

        // 4th empty response — should accept as legitimate (empty games)
        let params = DataFetchParams {
            current_date: &current_date,
            last_games: &last_games,
            disable_links: true,
            compact_mode: false,
            wide_mode: false,
            preserved_page_for_restoration: None,
            is_date_change: false,
            screen_lacks_games: false,
        };
        let result = coordinator
            .process_fetched_data(params, vec![], false, "2025-03-13".to_string(), false)
            .await
            .unwrap();
        assert!(
            result.games.is_empty(),
            "should accept empty after threshold"
        );
        assert!(!result.skip_change_detection);
        // Counter should be reset after accepting
        assert_eq!(coordinator.consecutive_transient_empty, 0);
    }

    #[tokio::test]
    async fn test_transient_empty_resets_on_nonempty_response() {
        let mut coordinator = RefreshCoordinator::new();
        let current_date = Some("2025-03-13".to_string());
        let existing_games = vec![crate::testing_utils::TestDataBuilder::create_basic_game(
            "TPS", "HIFK",
        )];

        // Simulate 2 transient empty responses
        for _ in 0..2 {
            let params = DataFetchParams {
                current_date: &current_date,
                last_games: &existing_games,
                disable_links: true,
                compact_mode: false,
                wide_mode: false,
                preserved_page_for_restoration: None,
                is_date_change: false,
                screen_lacks_games: false,
            };
            coordinator
                .process_fetched_data(params, vec![], false, "2025-03-13".to_string(), false)
                .await
                .unwrap();
        }
        assert_eq!(coordinator.consecutive_transient_empty, 2);

        // Non-empty response should reset counter
        let new_games = vec![crate::testing_utils::TestDataBuilder::create_basic_game(
            "Kärpät", "Lukko",
        )];
        let params = DataFetchParams {
            current_date: &current_date,
            last_games: &existing_games,
            disable_links: true,
            compact_mode: false,
            wide_mode: false,
            preserved_page_for_restoration: None,
            is_date_change: false,
            screen_lacks_games: false,
        };
        coordinator
            .process_fetched_data(params, new_games, false, "2025-03-13".to_string(), false)
            .await
            .unwrap();
        assert_eq!(coordinator.consecutive_transient_empty, 0);
    }

    #[tokio::test]
    async fn test_transient_empty_skipped_on_date_change() {
        let mut coordinator = RefreshCoordinator::new();
        let current_date = Some("2025-03-14".to_string());
        let last_games = vec![crate::testing_utils::TestDataBuilder::create_basic_game(
            "TPS", "HIFK",
        )];

        // Empty response on a date change — should NOT preserve old games
        let params = DataFetchParams {
            current_date: &current_date,
            last_games: &last_games,
            disable_links: true,
            compact_mode: false,
            wide_mode: false,
            preserved_page_for_restoration: None,
            is_date_change: true,
            screen_lacks_games: false,
        };
        let result = coordinator
            .process_fetched_data(params, vec![], false, "2025-03-14".to_string(), false)
            .await
            .unwrap();

        assert!(
            result.games.is_empty(),
            "date change should not preserve old games"
        );
        assert!(!result.skip_change_detection);
        assert_eq!(coordinator.consecutive_transient_empty, 0);
    }

    /// Fetches the games already on `last_games` again and returns the page
    /// that brings, if any.
    async fn page_for_unchanged_games(screen_lacks_games: bool) -> Option<TeletextPage> {
        let current_date = Some("2099-03-13".to_string());
        let games = vec![crate::testing_utils::TestDataBuilder::create_basic_game(
            "TPS", "HIFK",
        )];
        let params = DataFetchParams {
            current_date: &current_date,
            last_games: &games,
            disable_links: true,
            compact_mode: false,
            wide_mode: false,
            preserved_page_for_restoration: Some(0),
            is_date_change: false,
            screen_lacks_games,
        };
        RefreshCoordinator::new()
            .process_fetched_data(
                params,
                games.clone(),
                false,
                "2099-03-13".to_string(),
                false,
            )
            .await
            .unwrap()
            .new_page
    }

    #[tokio::test]
    async fn test_unchanged_games_bring_a_page_only_when_the_screen_lacks_them() {
        // Picking a day in the calendar after another day's fetch failed: the
        // games are the ones fetched last, but the calendar is on screen.
        assert!(page_for_unchanged_games(true).await.is_some());
        assert!(page_for_unchanged_games(false).await.is_none());
    }

    #[test]
    fn test_pages_that_lack_games() {
        let mut state = InteractiveState::new(None);
        assert!(screen_lacks_games(&state, false), "no page yet");

        let mut calendar = blank_screen_test_page();
        calendar.set_calendar_page(true);
        let mut loading = blank_screen_test_page();
        loading.set_is_loading_page(true);
        let not_found = navigation_manager::create_page_not_found_page(999, 0);
        for page in [calendar, loading, not_found, error_page_for_test()] {
            state.set_current_page(page);
            assert!(screen_lacks_games(&state, false), "{state:?}");
        }

        state.set_current_page(blank_screen_test_page());
        assert!(!screen_lacks_games(&state, false));
        assert!(screen_lacks_games(&state, true), "left by another view");
    }

    #[test]
    fn test_not_found_page_is_replaced_on_a_day_without_games() {
        let mut state = InteractiveState::new(Some("2026-09-28".to_string()));
        state.set_current_page(navigation_manager::create_page_not_found_page(999, 0));

        let page = page_for_blank_screen(
            &state,
            &empty_result(false),
            &blank_screen_test_config(),
            false,
        )
        .expect("the not-found page shows nothing of the games view");

        assert!(page.has_error_message("Ei otteluita päivälle"));
    }

    #[test]
    fn test_failed_refresh_leaves_not_found_page_on_screen() {
        // An error page here would hide the last good games: 221 brings them
        // back from the not-found page, but does nothing on an error page
        let mut state = InteractiveState::new(Some("2026-09-28".to_string()));
        state.set_current_page(navigation_manager::create_page_not_found_page(999, 0));
        let config = blank_screen_test_config();

        assert!(page_for_blank_screen(&state, &empty_result(true), &config, false).is_none());

        // 221 was typed, but there were no games to bring back
        let page = page_for_blank_screen(&state, &empty_result(true), &config, true)
            .expect("the games view needs a page of its own");
        assert!(page.has_error_message("Otteluiden haku epäonnistui."));
    }

    /// The games view of 2026-04-12 with the games of `home_teams` on screen.
    fn state_with_games_of(home_teams: &[&str]) -> InteractiveState {
        let mut state = InteractiveState::new(Some("2026-04-12".to_string()));
        state.set_current_page(blank_screen_test_page());
        let result = RefreshResult {
            fetched_date: "2026-04-12".to_string(),
            games: games_of(home_teams),
            skip_change_detection: false,
            ..empty_result(false)
        };
        RefreshCoordinator::new().process_refresh_results(&mut state, &result);
        state
    }

    fn games_of(home_teams: &[&str]) -> Vec<GameData> {
        home_teams
            .iter()
            .map(|home| crate::testing_utils::TestDataBuilder::create_basic_game(home, "HIFK"))
            .collect()
    }

    #[test]
    fn test_incomplete_fetch_must_not_drop_games_on_screen() {
        let day = |home_teams: &[&str], date: &str, complete| DayGames {
            games: games_of(home_teams),
            date: date.to_string(),
            complete,
        };
        let state = state_with_games_of(&["TPS", "Lukko"]);

        assert!(lacks_games_on_screen(
            &state,
            &day(&["TPS"], "2026-04-12", false)
        ));
        assert!(
            !lacks_games_on_screen(&state, &day(&["TPS"], "2026-04-12", true)),
            "a complete fetch may drop a game, such as a postponed one"
        );
        assert!(
            !lacks_games_on_screen(
                &state,
                &day(&["Lukko", "TPS", "Ilves"], "2026-04-12", false)
            ),
            "nothing on screen is missing"
        );
        assert!(
            !lacks_games_on_screen(&state, &day(&["TPS"], "2026-04-13", false)),
            "the games on screen are of another date"
        );
    }

    #[test]
    fn test_incomplete_games_are_shown_with_the_warning_and_retried() {
        let coordinator = RefreshCoordinator::new();
        let mut state = state_with_games_of(&["TPS"]);
        let mut result = RefreshResult {
            fetched_date: "2026-04-12".to_string(),
            games: games_of(&["TPS", "Lukko"]),
            should_retry: true,
            skip_change_detection: false,
            ..empty_result(false)
        };

        coordinator.process_refresh_results(&mut state, &result);
        assert_eq!(state.change_detection.last_games().len(), 2);
        assert!(state.current_page().unwrap().is_error_warning_active());

        result.should_retry = false;
        coordinator.process_refresh_results(&mut state, &result);
        assert!(!state.current_page().unwrap().is_error_warning_active());
    }

    #[tokio::test]
    async fn test_coming_back_to_incomplete_games_keeps_retrying() {
        // Without the retry, a day whose fetched games are all scheduled for
        // later would not be refreshed, and the missing games never show up
        for missing_games in [true, false] {
            let mut state = state_with_games_of(&["TPS"]);
            let result = RefreshResult {
                fetched_date: "2026-04-12".to_string(),
                games: games_of(&["TPS"]),
                should_retry: missing_games,
                skip_change_detection: false,
                ..empty_result(false)
            };
            RefreshCoordinator::new().process_refresh_results(&mut state, &result);
            state.navigation.preserved_games_page = Some(0);

            let rebuilt = rebuild_preserved_games_page(&mut state, &blank_screen_test_config())
                .await
                .expect("the games of the date are at hand");

            assert_eq!(rebuilt.should_retry, missing_games);
        }
    }

    #[test]
    fn test_error_page_goes_away_when_the_day_turns_out_to_have_no_games() {
        let config = blank_screen_test_config();
        let coordinator = RefreshCoordinator::new();
        let mut state = InteractiveState::new(Some("2026-09-28".to_string()));
        let failed = RefreshResult {
            skip_change_detection: false,
            ..empty_result(true)
        };
        let error_page = page_for_blank_screen(&state, &failed, &config, false).unwrap();
        state.set_current_page(error_page);
        coordinator.process_refresh_results(&mut state, &failed);

        // The API answers again, with the games of the next game day
        let page = discard_other_dates_games(&mut state, &config, false)
            .new_page
            .expect("the error page is out of date");
        assert!(page.has_error_message("Ei otteluita päivälle"));

        state.set_current_page(page);
        assert!(
            discard_other_dates_games(&mut state, &config, false)
                .new_page
                .is_none(),
            "the page is right already"
        );
    }

    #[test]
    fn test_warning_goes_away_when_another_dates_games_are_discarded() {
        let mut state = state_with_games_of(&["TPS"]);
        state.current_page_mut().unwrap().show_error_warning();

        let result = discard_other_dates_games(&mut state, &blank_screen_test_config(), false);

        assert!(result.new_page.is_none());
        assert!(!state.current_page().unwrap().is_error_warning_active());
    }

    #[test]
    fn test_games_page_number_is_kept_only_for_the_same_date() {
        let mut state = InteractiveState::new(Some("2026-12-28".to_string()));
        assert_eq!(games_page_to_keep(&state), None, "no page before");

        let game = crate::testing_utils::TestDataBuilder::create_basic_game("TPS", "HIFK");
        state.change_detection.update_state(vec![game], 1);
        state
            .change_detection
            .set_last_games_date(Some("2026-12-28".to_string()));
        state.preserve_page(1);
        assert_eq!(games_page_to_keep(&state), Some(1));

        state.set_current_date(Some("2026-12-30".to_string()));
        assert_eq!(
            games_page_to_keep(&state),
            Some(0),
            "a new date opens on its first page"
        );
    }

    #[test]
    fn test_first_load_shows_the_page_even_when_data_is_unchanged() {
        // Back from the "page not found" page: the standings were fetched
        // before, but they are not on screen.
        let outcome = page_outcome(false, false, standings_page_with_spinner);
        assert!(matches!(outcome, PageRefreshOutcome::Updated(_)));

        let outcome = page_outcome(false, true, || unreachable!("already on screen"));
        assert!(matches!(outcome, PageRefreshOutcome::Unchanged));
    }

    #[test]
    fn test_page_number_of_the_previous_view_is_not_used_on_first_load() {
        for (is_auto_refresh, expected) in [(false, 0), (true, 1)] {
            let mut state = InteractiveState::new(None);
            let mut page = standings_page_with_spinner();
            page.set_screen_height(24);
            for _ in 0..60 {
                page.add_error_message("rivi");
            }
            // The height limit has to apply for the page to split
            let page = page.with_ignore_height_limit(false);

            let result = finish_page_refresh(
                &mut state,
                is_auto_refresh,
                PageRefreshOutcome::Updated(Box::new(page)),
                TeletextPage::is_standings_page,
                || unreachable!("no error page after a successful fetch"),
                Some(1),
            );

            assert_eq!(
                result.new_page.expect("new page").get_current_page(),
                expected,
                "auto-refresh: {is_auto_refresh}"
            );
        }
    }

    fn standings_page_with_spinner() -> TeletextPage {
        let mut page =
            TeletextPage::new(222, "JÄÄKIEKKO", "SARJATAULUKKO").with_ignore_height_limit(true);
        page.set_standings_mode(true, false);
        page.show_auto_refresh_indicator();
        page
    }

    fn error_page_for_test() -> TeletextPage {
        let mut page =
            TeletextPage::new(222, "JÄÄKIEKKO", "SARJATAULUKKO").with_ignore_height_limit(true);
        page.add_error_message("Sarjataulukon lataus epäonnistui.");
        page
    }

    #[test]
    fn test_failed_auto_refresh_keeps_page_with_warning() {
        let mut state = InteractiveState::new(None);
        state.set_current_page(standings_page_with_spinner());

        let result = finish_page_refresh(
            &mut state,
            true,
            PageRefreshOutcome::Failed,
            TeletextPage::is_standings_page,
            || unreachable!("a failed auto-refresh must keep the page, not build an error page"),
            None,
        );

        assert!(result.new_page.is_none(), "the table stays on screen");
        assert!(result.had_error && result.should_retry);
        assert!(result.skip_change_detection);
        let page = state.current_page().expect("page kept");
        assert!(page.is_standings_page());
        assert!(page.is_error_warning_active());
        assert!(!page.is_auto_refresh_indicator_active());
    }

    #[test]
    fn test_failed_first_load_shows_error_page() {
        let mut state = InteractiveState::new(None);

        let result = finish_page_refresh(
            &mut state,
            false,
            PageRefreshOutcome::Failed,
            TeletextPage::is_standings_page,
            error_page_for_test,
            None,
        );

        let page = result.new_page.expect("error page");
        assert!(page.has_error_message("Sarjataulukon lataus epäonnistui."));
        assert!(result.had_error && result.should_retry);
    }

    #[test]
    fn test_failed_auto_refresh_on_other_view_shows_error_page() {
        // An auto-refresh of the bracket while a standings page is up must not
        // leave the standings page standing in for the bracket.
        let mut state = InteractiveState::new(None);
        state.set_current_page(standings_page_with_spinner());

        let result = finish_page_refresh(
            &mut state,
            true,
            PageRefreshOutcome::Failed,
            TeletextPage::is_bracket_page,
            error_page_for_test,
            None,
        );

        assert!(result.new_page.is_some());
        assert!(
            !state
                .current_page()
                .is_some_and(|page| page.is_error_warning_active())
        );
    }

    #[test]
    fn test_unchanged_auto_refresh_clears_warning_and_keeps_page() {
        let mut state = InteractiveState::new(None);
        let mut page = standings_page_with_spinner();
        page.show_error_warning();
        state.set_current_page(page);

        let result = finish_page_refresh(
            &mut state,
            true,
            PageRefreshOutcome::Unchanged,
            TeletextPage::is_standings_page,
            || unreachable!("no error page after a successful fetch"),
            None,
        );

        assert!(result.new_page.is_none());
        assert!(!result.had_error && !result.should_retry);
        let page = state.current_page().expect("page kept");
        assert!(!page.is_error_warning_active());
        assert!(!page.is_auto_refresh_indicator_active());
    }

    #[test]
    fn test_updated_refresh_returns_new_page() {
        let mut state = InteractiveState::new(None);
        state.set_current_page(standings_page_with_spinner());
        let mut new_page = standings_page_with_spinner();
        new_page.hide_auto_refresh_indicator();

        let result = finish_page_refresh(
            &mut state,
            true,
            PageRefreshOutcome::Updated(Box::new(new_page)),
            TeletextPage::is_standings_page,
            || unreachable!("no error page after a successful fetch"),
            Some(0),
        );

        assert!(result.new_page.is_some_and(|page| page.is_standings_page()));
        assert!(!result.had_error && !result.should_retry);
    }

    fn standings_entry(team_name: &str) -> StandingsEntry {
        StandingsEntry {
            team_name: team_name.to_string(),
            team_id: team_name.to_string(),
            games_played: 10,
            wins: 5,
            ot_wins: 0,
            ot_losses: 0,
            losses: 5,
            goals_for: 30,
            goals_against: 30,
            points: 15,
            live_goals_for: 30,
            live_goals_against: 30,
            live_points_delta: None,
            live_position_change: None,
            live_game_active: false,
        }
    }

    #[test]
    fn test_mark_live_teams_from_games_marks_only_ongoing_games() {
        let mut standings = vec![
            standings_entry("TPS"),
            standings_entry("HIFK"),
            standings_entry("Tappara"),
        ];
        let mut live = crate::testing_utils::TestDataBuilder::create_basic_game("TPS", "HIFK");
        live.score_type = ScoreType::Ongoing;
        let mut finished =
            crate::testing_utils::TestDataBuilder::create_basic_game("Tappara", "Ilves");
        finished.score_type = ScoreType::Final;

        mark_live_teams_from_games(&mut standings, &[live, finished]);

        assert!(standings[0].live_game_active);
        assert_eq!(standings[0].live_points_delta, Some(0));
        assert!(standings[1].live_game_active);
        assert!(!standings[2].live_game_active);
        assert_eq!(standings[2].live_points_delta, None);
    }

    #[test]
    fn test_mark_live_teams_keeps_existing_points_delta() {
        let mut standings = vec![standings_entry("TPS")];
        standings[0].live_points_delta = Some(2);
        let mut live = crate::testing_utils::TestDataBuilder::create_basic_game("TPS", "HIFK");
        live.score_type = ScoreType::Ongoing;

        mark_live_teams_from_games(&mut standings, &[live]);

        assert!(standings[0].live_game_active);
        assert_eq!(standings[0].live_points_delta, Some(2));
    }
}

//! State management for interactive UI
//!
//! This module provides structured state management for the interactive UI,
//! organizing different types of state into logical groupings and providing
//! clean interfaces for state operations.

use crate::data_fetcher::GameData;
use crate::data_fetcher::models::bracket::PlayoffBracket;
use crate::data_fetcher::models::calendar::SeasonCalendar;
use crate::teletext_ui::TeletextPage;
use chrono::NaiveDate;
use std::time::{Duration, Instant};

/// Which view mode is active in the interactive UI
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ViewMode {
    Games,
    Standings { live_mode: bool },
    Bracket,
    Calendar,
}

/// Timer state for various interactive UI operations
#[derive(Debug)]
pub struct TimerState {
    pub last_manual_refresh: Instant,
    pub last_auto_refresh: Instant,
    pub last_page_change: Instant,
    pub last_date_navigation: Instant,
    pub last_resize: Instant,
    pub last_activity: Instant,
    pub cache_monitor_timer: Instant,
    /// Last digit typed for teletext-style page number entry
    pub last_page_input: Instant,
}

impl TimerState {
    /// Initialize all timers with appropriate default values
    pub fn new() -> Self {
        let now = Instant::now();
        Self {
            last_manual_refresh: now.checked_sub(Duration::from_secs(15)).unwrap_or(now),
            last_auto_refresh: now.checked_sub(Duration::from_secs(10)).unwrap_or(now),
            last_page_change: now.checked_sub(Duration::from_millis(200)).unwrap_or(now),
            last_date_navigation: now.checked_sub(Duration::from_millis(250)).unwrap_or(now),
            last_resize: now.checked_sub(Duration::from_millis(500)).unwrap_or(now),
            last_activity: now,
            cache_monitor_timer: now,
            last_page_input: now,
        }
    }

    /// Update activity timestamp
    pub fn update_activity(&mut self) {
        self.last_activity = Instant::now();
    }

    /// Get time since last activity
    pub fn time_since_activity(&self) -> Duration {
        self.last_activity.elapsed()
    }

    /// Update auto refresh timestamp
    pub fn update_auto_refresh(&mut self) {
        self.last_auto_refresh = Instant::now();
    }

    /// Update resize timestamp
    pub fn update_resize(&mut self) {
        self.last_resize = Instant::now();
    }

    /// Update cache monitor timestamp
    pub fn update_cache_monitor(&mut self) {
        self.cache_monitor_timer = Instant::now();
    }
}

impl Default for TimerState {
    fn default() -> Self {
        Self::new()
    }
}

/// UI rendering and interaction state
#[derive(Debug)]
pub struct UIState {
    pub needs_refresh: bool,
    pub needs_render: bool,
    pub current_page: Option<TeletextPage>,
    pub pending_resize: bool,
    pub resize_timer: Instant,
}

impl UIState {
    /// Create new UI state
    pub fn new() -> Self {
        Self {
            needs_refresh: true,
            needs_render: false,
            current_page: None,
            pending_resize: false,
            resize_timer: Instant::now(),
        }
    }

    /// Mark that a refresh is needed
    pub fn request_refresh(&mut self) {
        self.needs_refresh = true;
    }

    /// Mark that a render is needed
    pub fn request_render(&mut self) {
        self.needs_render = true;
    }

    /// Clear refresh flag
    pub fn clear_refresh_flag(&mut self) {
        self.needs_refresh = false;
    }

    /// Clear render flag
    pub fn clear_render_flag(&mut self) {
        self.needs_render = false;
    }

    /// Check if refresh is needed
    pub fn needs_refresh(&self) -> bool {
        self.needs_refresh
    }

    /// Check if render is needed
    pub fn needs_render(&self) -> bool {
        self.needs_render
    }

    /// Set current page
    pub fn set_current_page(&mut self, page: TeletextPage) {
        self.current_page = Some(page);
        self.request_render();
    }

    /// Get current page reference
    pub fn current_page(&self) -> Option<&TeletextPage> {
        self.current_page.as_ref()
    }

    /// Get mutable current page reference
    pub fn current_page_mut(&mut self) -> Option<&mut TeletextPage> {
        self.current_page.as_mut()
    }

    /// Handle resize event
    pub fn handle_resize(&mut self) {
        self.pending_resize = true;
        self.resize_timer = Instant::now();

        // Immediately update the current page's layout and trigger re-render
        if let Some(page) = &mut self.current_page {
            page.handle_resize();
        }

        // Request immediate re-render to show the updated layout
        self.needs_render = true;
    }
}

impl Default for UIState {
    fn default() -> Self {
        Self::new()
    }
}

/// Navigation state for date and page management
#[derive(Debug, Clone)]
pub struct NavigationState {
    pub current_date: Option<String>,
    pub preserved_page_for_restoration: Option<usize>,
    pub current_view: ViewMode,
    /// Preserved game page number when switching to standings
    pub preserved_games_page: Option<usize>,
    /// Preserved live mode state when switching away from standings
    pub preserved_live_mode: bool,
    /// Whether the bracket API reported playoff data available
    pub has_bracket_data: bool,
    /// The date originally fetched on startup (before any manual navigation)
    pub initial_fetched_date: Option<String>,
    /// Accumulated digits for teletext-style page number entry (e.g. "22")
    pub page_input: String,
    /// The day selected in the calendar view
    pub calendar_cursor: Option<NaiveDate>,
}

impl NavigationState {
    /// Create new navigation state
    pub fn new(initial_date: Option<String>) -> Self {
        Self {
            current_date: initial_date,
            preserved_page_for_restoration: None,
            current_view: ViewMode::Games,
            preserved_games_page: None,
            preserved_live_mode: false,
            has_bracket_data: false,
            initial_fetched_date: None,
            page_input: String::new(),
            calendar_cursor: None,
        }
    }

    /// Set current date
    pub fn set_current_date(&mut self, date: Option<String>) {
        self.current_date = date;
    }

    /// Get current date reference
    pub fn current_date(&self) -> &Option<String> {
        &self.current_date
    }

    /// Preserve current page number for restoration
    pub fn preserve_page(&mut self, page_number: usize) {
        self.preserved_page_for_restoration = Some(page_number);
    }

    /// Get preserved page number without clearing
    pub fn preserved_page(&self) -> Option<usize> {
        self.preserved_page_for_restoration
    }
}

impl Default for NavigationState {
    fn default() -> Self {
        Self::new(None)
    }
}

/// Change detection state for data comparison
#[derive(Debug)]
pub struct ChangeDetectionState {
    pub last_games_hash: u64,
    pub last_games: Vec<GameData>,
    /// The date `last_games` were fetched for. A failed fetch for another
    /// date leaves them in place, so they can belong to an earlier date than
    /// the one the games view is on.
    last_games_date: Option<String>,
    /// Whether some games of the date may be missing from `last_games`,
    /// because a tournament failed.
    last_games_incomplete: bool,
    last_standings_hash: Option<u64>,
    last_bracket_hash: Option<u64>,
    /// The bracket on screen, kept so a resize can rebuild its page without
    /// fetching it again.
    last_bracket: Option<PlayoffBracket>,
    /// The last season fetched for the calendar. Kept after leaving the
    /// calendar, so moving the cursor within the season needs no fetch, and
    /// coming back shows the calendar while the refresh runs.
    last_calendar: Option<SeasonCalendar>,
}

impl ChangeDetectionState {
    /// Create new change detection state
    pub fn new() -> Self {
        Self {
            last_games_hash: 0,
            last_games: Vec::new(),
            last_games_date: None,
            last_games_incomplete: false,
            last_standings_hash: None,
            last_bracket_hash: None,
            last_bracket: None,
            last_calendar: None,
        }
    }

    /// Update state with new game data and return if data changed
    pub fn update_and_check_changes(&mut self, games: &[GameData], new_hash: u64) -> bool {
        let data_changed = new_hash != self.last_games_hash;
        if data_changed {
            self.last_games_hash = new_hash;
            self.last_games = games.to_vec();
        }
        data_changed
    }

    /// Update state without checking for changes (used after successful fetch)
    pub fn update_state(&mut self, games: Vec<GameData>, new_hash: u64) {
        self.last_games_hash = new_hash;
        self.last_games = games;
    }

    /// Get last games reference
    pub fn last_games(&self) -> &[GameData] {
        &self.last_games
    }

    /// Records the date `last_games` were fetched for.
    pub fn set_last_games_date(&mut self, date: Option<String>) {
        self.last_games_date = date;
    }

    /// Records whether some games may be missing from `last_games`.
    pub fn set_last_games_incomplete(&mut self, incomplete: bool) {
        self.last_games_incomplete = incomplete;
    }

    /// Whether some games may be missing from `last_games`.
    pub fn last_games_incomplete(&self) -> bool {
        self.last_games_incomplete
    }

    /// Whether `last_games` are the games of `date`, so the games page of
    /// that date can be rebuilt from them without a fetch.
    pub fn has_games_of(&self, date: &Option<String>) -> bool {
        !self.last_games.is_empty() && self.last_games_date == *date
    }

    /// Get last standings hash (None means never fetched)
    pub fn last_standings_hash(&self) -> Option<u64> {
        self.last_standings_hash
    }

    /// Update standings hash after a successful fetch.
    /// Returns true if the hash differs from the previously stored value,
    /// or if no previous hash exists (first fetch).
    pub fn update_standings_hash(&mut self, new_hash: u64) -> bool {
        let changed = self.last_standings_hash != Some(new_hash);
        self.last_standings_hash = Some(new_hash);
        changed
    }

    /// Reset standings hash (e.g., when switching away from standings view)
    pub fn reset_standings_hash(&mut self) {
        self.last_standings_hash = None;
    }

    /// Get last bracket hash (None means never fetched)
    pub fn last_bracket_hash(&self) -> Option<u64> {
        self.last_bracket_hash
    }

    /// Stores a bracket after a successful fetch, laid out for `terminal_size`.
    /// Returns true if it differs from the stored one (bracket data or terminal
    /// size), or if none is stored yet (first fetch).
    pub fn update_bracket(&mut self, bracket: &PlayoffBracket, terminal_size: (u16, u16)) -> bool {
        let new_hash = super::change_detection::calculate_bracket_hash(bracket, terminal_size);
        let changed = self.last_bracket_hash != Some(new_hash);
        self.last_bracket_hash = Some(new_hash);
        self.last_bracket = Some(bracket.clone());
        changed
    }

    /// The last bracket fetched, if the bracket view has one.
    pub fn last_bracket(&self) -> Option<&PlayoffBracket> {
        self.last_bracket.as_ref()
    }

    /// Stores a season calendar after a successful fetch. Returns true if it
    /// differs from the stored one, or if none is stored yet.
    pub fn update_calendar(&mut self, calendar: SeasonCalendar) -> bool {
        let changed = self.last_calendar.as_ref() != Some(&calendar);
        self.last_calendar = Some(calendar);
        changed
    }

    /// The last season calendar fetched, if any.
    pub fn last_calendar(&self) -> Option<&SeasonCalendar> {
        self.last_calendar.as_ref()
    }

    /// Forget the stored bracket (e.g., when switching away from bracket view)
    pub fn reset_bracket_hash(&mut self) {
        self.last_bracket_hash = None;
        self.last_bracket = None;
    }
}

impl Default for ChangeDetectionState {
    fn default() -> Self {
        Self::new()
    }
}

/// Adaptive polling and retry state
#[derive(Debug)]
pub struct AdaptivePollingState {
    pub retry_backoff: Duration,
    pub last_backoff_hit: Instant,
}

impl AdaptivePollingState {
    /// Create new adaptive polling state
    pub fn new() -> Self {
        let now = Instant::now();
        Self {
            retry_backoff: Duration::from_secs(0),
            last_backoff_hit: now.checked_sub(Duration::from_secs(60)).unwrap_or(now),
        }
    }

    /// Apply retry backoff after an error
    pub fn apply_backoff(&mut self) {
        let base_next = if self.retry_backoff.is_zero() {
            Duration::from_secs(2)
        } else {
            self.retry_backoff.saturating_mul(2)
        };

        // Cap the backoff at 10 seconds (base before jitter)
        let capped_next = std::cmp::min(base_next, Duration::from_secs(10));

        // Apply ±20% jitter to avoid synchronized retries across clients
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0);
        let rand_fraction = (nanos % 1000) as f64 / 1000.0; // 0.0..1.0
        let jitter_factor = 0.8_f64 + 0.4_f64 * rand_fraction; // 0.8..1.2
        let jittered_secs = (capped_next.as_secs_f64() * jitter_factor).min(10.0);

        self.retry_backoff = Duration::from_secs_f64(jittered_secs);
        self.last_backoff_hit = Instant::now();
    }

    /// Reset backoff after successful operation
    pub fn reset_backoff(&mut self) {
        self.retry_backoff = Duration::from_secs(0);
    }

    /// Get remaining backoff duration
    pub fn backoff_remaining(&self) -> Duration {
        if self.retry_backoff.is_zero() {
            Duration::from_secs(0)
        } else {
            self.retry_backoff
                .saturating_sub(self.last_backoff_hit.elapsed())
        }
    }

    /// Get retry backoff duration
    pub fn retry_backoff(&self) -> Duration {
        self.retry_backoff
    }

    /// Get last backoff hit timestamp
    pub fn last_backoff_hit(&self) -> Instant {
        self.last_backoff_hit
    }
}

impl Default for AdaptivePollingState {
    fn default() -> Self {
        Self::new()
    }
}

/// Main interactive state coordinator
#[derive(Debug)]
pub struct InteractiveState {
    pub timers: TimerState,
    pub ui: UIState,
    pub navigation: NavigationState,
    pub change_detection: ChangeDetectionState,
    pub adaptive_polling: AdaptivePollingState,
}

impl InteractiveState {
    /// Create new interactive state
    pub fn new(initial_date: Option<String>) -> Self {
        Self {
            timers: TimerState::new(),
            ui: UIState::new(),
            navigation: NavigationState::new(initial_date),
            change_detection: ChangeDetectionState::new(),
            adaptive_polling: AdaptivePollingState::new(),
        }
    }

    /// Update activity (delegates to timer state)
    pub fn update_activity(&mut self) {
        self.timers.update_activity();
    }

    /// Get time since last activity (delegates to timer state)
    pub fn time_since_activity(&self) -> Duration {
        self.timers.time_since_activity()
    }

    /// Request refresh (delegates to UI state)
    pub fn request_refresh(&mut self) {
        self.ui.request_refresh();
    }

    /// Check if refresh is needed (delegates to UI state)
    pub fn needs_refresh(&self) -> bool {
        self.ui.needs_refresh()
    }

    /// Clear refresh flag (delegates to UI state)
    pub fn clear_refresh_flag(&mut self) {
        self.ui.clear_refresh_flag();
    }

    /// Check if render is needed (delegates to UI state)
    pub fn needs_render(&self) -> bool {
        self.ui.needs_render()
    }

    /// Request render (delegates to UI state)
    pub fn request_render(&mut self) {
        self.ui.request_render();
    }

    /// Clear render flag (delegates to UI state)
    pub fn clear_render_flag(&mut self) {
        self.ui.clear_render_flag();
    }

    /// Set current page (delegates to UI state)
    pub fn set_current_page(&mut self, page: TeletextPage) {
        self.ui.set_current_page(page);
    }

    /// Get current page reference (delegates to UI state)
    pub fn current_page(&self) -> Option<&TeletextPage> {
        self.ui.current_page()
    }

    /// Get mutable current page reference (delegates to UI state)
    pub fn current_page_mut(&mut self) -> Option<&mut TeletextPage> {
        self.ui.current_page_mut()
    }

    /// Handle resize event (delegates to UI state)
    pub fn handle_resize(&mut self) {
        self.ui.handle_resize();

        let (width, height) = crossterm::terminal::size().unwrap_or((80, 24));
        match self.navigation.current_view {
            ViewMode::Bracket => self.rebuild_bracket_page(width, height),
            // The calendar is laid out to fit the screen height
            ViewMode::Calendar if self.ui.current_page().is_some_and(|p| p.is_calendar_page()) => {
                self.show_calendar_at_cursor(width, height);
            }
            _ => {}
        }
    }

    /// Shows the calendar at the selected day. Built from the stored season
    /// when it has that day, so moving the cursor around the season needs no
    /// fetch; otherwise asks for a refresh, which fetches that season.
    pub fn show_calendar_at_cursor(&mut self, terminal_width: u16, terminal_height: u16) {
        let Some(cursor) = self.navigation.calendar_cursor else {
            return;
        };
        let Some(calendar) = self
            .change_detection
            .last_calendar()
            .filter(|calendar| calendar.covers(cursor))
        else {
            self.request_refresh();
            return;
        };

        let disable_links = self
            .ui
            .current_page()
            .is_some_and(TeletextPage::video_links_disabled);
        let keep_warning = self
            .ui
            .current_page()
            .is_some_and(|page| page.is_calendar_page() && page.is_error_warning_active());
        let mut page = super::navigation_manager::create_calendar_page(
            calendar,
            cursor,
            disable_links,
            terminal_width,
            terminal_height,
        );
        if keep_warning {
            page.show_error_warning();
        }
        page.set_has_bracket_data(self.navigation.has_bracket_data);
        page.set_initial_fetched_date(self.navigation.initial_fetched_date.clone());
        self.ui.set_current_page(page);
    }

    /// Rebuilds the bracket page for a new terminal size from the stored
    /// bracket. The layout (full path, tree or stacked) is chosen when the page
    /// is built, so a resize needs a new page, but not a new fetch: a failed
    /// fetch would replace a good bracket on screen.
    fn rebuild_bracket_page(&mut self, width: u16, height: u16) {
        let Some(page) = self.ui.current_page() else {
            return;
        };
        // Loading and error pages have no bracket to lay out.
        if !page.is_bracket_page() {
            return;
        }
        let Some(bracket) = self.change_detection.last_bracket().cloned() else {
            return;
        };

        let mut new_page = super::navigation_manager::create_bracket_page(
            &bracket,
            page.video_links_disabled(),
            width,
            height,
        );
        new_page.set_current_page(page.get_current_page());
        if page.is_error_warning_active() {
            new_page.show_error_warning();
        }
        new_page.set_has_bracket_data(self.navigation.has_bracket_data);
        new_page.set_initial_fetched_date(self.navigation.initial_fetched_date.clone());

        self.change_detection
            .update_bracket(&bracket, (width, height));
        self.ui.set_current_page(new_page);
    }

    /// Set current date (delegates to navigation state)
    pub fn set_current_date(&mut self, date: Option<String>) {
        self.navigation.set_current_date(date);
    }

    /// Get current date reference (delegates to navigation state)
    pub fn current_date(&self) -> &Option<String> {
        self.navigation.current_date()
    }

    /// Preserve current page number (delegates to navigation state)
    pub fn preserve_page(&mut self, page_number: usize) {
        self.navigation.preserve_page(page_number);
    }

    /// Get preserved page number without clearing (delegates to navigation state)
    pub fn preserved_page(&self) -> Option<usize> {
        self.navigation.preserved_page()
    }

    /// Get current view mode
    pub fn current_view(&self) -> ViewMode {
        self.navigation.current_view
    }

    /// Whether the bracket API reported playoff data available
    pub fn has_bracket_data(&self) -> bool {
        self.navigation.has_bracket_data
    }

    /// Get the initial fetched date (the date originally fetched on startup)
    pub fn initial_fetched_date(&self) -> &Option<String> {
        &self.navigation.initial_fetched_date
    }
}

impl Default for InteractiveState {
    fn default() -> Self {
        Self::new(None)
    }
}

#[cfg(test)]
impl NavigationState {
    pub fn toggle_view(&mut self) {
        self.current_view = match self.current_view {
            ViewMode::Games => ViewMode::Standings { live_mode: false },
            ViewMode::Standings { .. } => ViewMode::Games,
            ViewMode::Bracket | ViewMode::Calendar => ViewMode::Games,
        };
    }

    pub fn toggle_live_mode(&mut self) {
        if let ViewMode::Standings { live_mode } = self.current_view {
            self.current_view = ViewMode::Standings {
                live_mode: !live_mode,
            };
        }
    }
}

#[cfg(test)]
impl InteractiveState {
    pub fn toggle_view(&mut self) {
        self.navigation.toggle_view();
    }

    pub fn toggle_live_mode(&mut self) {
        self.navigation.toggle_live_mode();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_bracket() -> PlayoffBracket {
        use crate::data_fetcher::models::bracket::{BracketMatchup, BracketPhase};
        PlayoffBracket {
            season: "2025-2026".to_string(),
            phases: vec![BracketPhase {
                phase_number: 1,
                name: "PUOLIVÄLIERÄT".to_string(),
                matchups: vec![BracketMatchup {
                    phase: 1,
                    pair: 1,
                    serie: 1,
                    team1: "Kärpät".to_string(),
                    team2: "Ässät".to_string(),
                    team1_wins: 2,
                    team2_wins: 1,
                    req_wins: 4,
                    is_decided: false,
                    has_live_game: false,
                    winner: None,
                }],
            }],
            has_data: true,
        }
    }

    /// A state showing `sample_bracket` laid out for a 100x30 terminal.
    fn state_showing_bracket() -> InteractiveState {
        let mut state = InteractiveState::new(None);
        state.clear_refresh_flag();
        state.navigation.current_view = ViewMode::Bracket;
        let bracket = sample_bracket();
        state.change_detection.update_bracket(&bracket, (100, 30));
        state.set_current_page(super::super::navigation_manager::create_bracket_page(
            &bracket, true, 100, 30,
        ));
        state
    }

    #[test]
    fn test_resize_in_bracket_view_rebuilds_page_without_fetch() {
        // The bracket layout is chosen when the page is built, so a resize
        // needs a new page. A fetch for it could fail and replace the good
        // bracket, so the page is rebuilt from the stored bracket instead.
        let mut state = state_showing_bracket();

        state.rebuild_bracket_page(60, 20);

        assert!(
            !state.needs_refresh(),
            "a resize must not fetch the bracket"
        );
        let page = state.current_page().expect("bracket page");
        assert!(page.is_bracket_page());
        assert!(
            !state
                .change_detection
                .update_bracket(&sample_bracket(), (60, 20)),
            "the stored layout size must follow the rebuilt page"
        );
    }

    #[test]
    fn test_resize_in_bracket_view_keeps_error_warning() {
        let mut state = state_showing_bracket();
        state.current_page_mut().unwrap().show_error_warning();

        state.rebuild_bracket_page(60, 20);

        assert!(state.current_page().unwrap().is_error_warning_active());
    }

    #[test]
    fn test_resize_on_bracket_error_page_keeps_it() {
        // An error page has no bracket to lay out; rebuilding would hide the error.
        let mut state = state_showing_bracket();
        let mut error_page =
            TeletextPage::new(223, "JÄÄKIEKKO", "PUDOTUSPELIT").with_video_links_disabled(true);
        error_page.add_error_message("Pudotuspelien lataus epäonnistui.");
        state.set_current_page(error_page);

        state.rebuild_bracket_page(60, 20);

        let page = state.current_page().unwrap();
        assert!(!page.is_bracket_page());
        assert!(page.has_error_messages());
    }

    #[test]
    fn test_resize_in_bracket_view_does_not_refetch() {
        let mut state = state_showing_bracket();

        state.handle_resize();

        assert!(!state.needs_refresh());
    }

    #[test]
    fn test_resize_in_games_view_does_not_refetch() {
        let mut state = InteractiveState::new(None);
        state.clear_refresh_flag();

        state.handle_resize();

        assert!(!state.needs_refresh());
    }

    fn day(text: &str) -> NaiveDate {
        NaiveDate::parse_from_str(text, "%Y-%m-%d").unwrap()
    }

    /// A state in the calendar view at `cursor` with the 2026-2027 season stored.
    fn state_in_calendar(cursor: &str) -> InteractiveState {
        let mut state = InteractiveState::new(None);
        state.clear_refresh_flag();
        state.navigation.current_view = ViewMode::Calendar;
        state.navigation.calendar_cursor = Some(day(cursor));
        state
            .change_detection
            .update_calendar(SeasonCalendar::from_schedule(2027, &[]));
        state
    }

    #[test]
    fn test_calendar_cursor_in_stored_season_redraws_without_fetch() {
        let mut state = state_in_calendar("2026-11-27");

        state.show_calendar_at_cursor(80, 24);

        assert!(!state.needs_refresh());
        let page = state.current_page().expect("calendar page");
        assert!(page.is_calendar_page());
    }

    #[test]
    fn test_calendar_cursor_in_another_season_fetches_it() {
        let mut state = state_in_calendar("2026-06-15");

        state.show_calendar_at_cursor(80, 24);

        assert!(state.needs_refresh());
        assert!(state.current_page().is_none());
    }

    #[test]
    fn test_calendar_redraw_keeps_error_warning() {
        let mut state = state_in_calendar("2026-11-27");
        state.show_calendar_at_cursor(80, 24);
        state.current_page_mut().unwrap().show_error_warning();

        state.navigation.calendar_cursor = Some(day("2026-11-28"));
        state.show_calendar_at_cursor(80, 24);

        assert!(state.current_page().unwrap().is_error_warning_active());
    }

    #[test]
    fn test_view_mode_default_is_games() {
        let nav = NavigationState::new(None);
        assert_eq!(nav.current_view, ViewMode::Games);
    }

    #[test]
    fn test_toggle_view_games_to_standings() {
        let mut nav = NavigationState::new(None);
        nav.toggle_view();
        assert_eq!(nav.current_view, ViewMode::Standings { live_mode: false });
    }

    #[test]
    fn test_toggle_view_standings_to_games() {
        let mut nav = NavigationState::new(None);
        nav.toggle_view(); // → Standings
        nav.toggle_view(); // → Games
        assert_eq!(nav.current_view, ViewMode::Games);
    }

    #[test]
    fn test_toggle_view_standings_with_live_returns_to_games() {
        let mut nav = NavigationState::new(None);
        nav.toggle_view(); // → Standings { live_mode: false }
        nav.toggle_live_mode(); // → Standings { live_mode: true }
        nav.toggle_view(); // → Games (live_mode state is discarded)
        assert_eq!(nav.current_view, ViewMode::Games);
    }

    #[test]
    fn test_toggle_live_mode_in_standings() {
        let mut nav = NavigationState::new(None);
        nav.toggle_view(); // → Standings { live_mode: false }
        nav.toggle_live_mode();
        assert_eq!(nav.current_view, ViewMode::Standings { live_mode: true });
        nav.toggle_live_mode();
        assert_eq!(nav.current_view, ViewMode::Standings { live_mode: false });
    }

    #[test]
    fn test_toggle_live_mode_noop_in_games() {
        let mut nav = NavigationState::new(None);
        nav.toggle_live_mode(); // should be a no-op
        assert_eq!(nav.current_view, ViewMode::Games);
    }

    #[test]
    fn test_interactive_state_view_delegates() {
        let mut state = InteractiveState::new(None);
        assert_eq!(state.current_view(), ViewMode::Games);

        state.toggle_view();
        assert_eq!(
            state.current_view(),
            ViewMode::Standings { live_mode: false }
        );

        state.toggle_live_mode();
        assert_eq!(
            state.current_view(),
            ViewMode::Standings { live_mode: true }
        );
    }

    #[test]
    fn test_update_standings_hash_first_call_returns_true() {
        let mut cd = ChangeDetectionState::new();
        assert!(
            cd.update_standings_hash(42),
            "First call should return true (no previous hash)"
        );
    }

    #[test]
    fn test_update_standings_hash_same_hash_returns_false() {
        let mut cd = ChangeDetectionState::new();
        cd.update_standings_hash(42);
        assert!(
            !cd.update_standings_hash(42),
            "Same hash should return false"
        );
    }

    #[test]
    fn test_update_standings_hash_different_hash_returns_true() {
        let mut cd = ChangeDetectionState::new();
        cd.update_standings_hash(42);
        assert!(
            cd.update_standings_hash(99),
            "Different hash should return true"
        );
    }

    #[test]
    fn test_reset_standings_hash_clears_state() {
        let mut cd = ChangeDetectionState::new();
        cd.update_standings_hash(42);
        cd.reset_standings_hash();
        assert_eq!(cd.last_standings_hash(), None, "Reset should clear hash");
        assert!(
            cd.update_standings_hash(42),
            "After reset, same hash should return true again"
        );
    }

    #[test]
    fn test_preserved_games_page() {
        let mut nav = NavigationState::new(None);
        assert_eq!(nav.preserved_games_page, None);

        nav.preserved_games_page = Some(3);
        assert_eq!(nav.preserved_games_page, Some(3));
    }
}

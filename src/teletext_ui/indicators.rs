// src/teletext_ui/indicators.rs - Loading indicators, error warnings, and state management utilities

use super::core::TeletextPage;
use super::layout::ansi::on_black;
use crate::ui::teletext::loading_indicator::LoadingIndicator;

impl TeletextPage {
    /// Shows a loading indicator with the specified message
    pub fn show_loading(&mut self, message: String) {
        self.loading_indicator = Some(LoadingIndicator::new(message));
    }

    /// Hides the loading indicator
    pub fn hide_loading(&mut self) {
        self.loading_indicator = None;
    }

    /// Shows a subtle auto-refresh indicator in the footer
    pub fn show_auto_refresh_indicator(&mut self) {
        self.auto_refresh_indicator = Some(LoadingIndicator::new("Päivitetään...".to_string()));
    }

    /// Hides the auto-refresh indicator
    pub fn hide_auto_refresh_indicator(&mut self) {
        self.auto_refresh_indicator = None;
    }

    /// Updates the auto-refresh indicator animation
    pub fn update_auto_refresh_animation(&mut self) {
        if let Some(ref mut indicator) = self.auto_refresh_indicator {
            indicator.next_frame();
        }
    }

    /// Checks if the auto-refresh indicator is active
    pub fn is_auto_refresh_indicator_active(&self) -> bool {
        self.auto_refresh_indicator.is_some()
    }

    /// Checks if the loading indicator is active
    pub fn is_loading_indicator_active(&self) -> bool {
        self.loading_indicator.is_some()
    }

    /// Builds the minimal escape sequence that redraws only the active
    /// indicator rows (the loading line above the footer and/or the footer's
    /// corner spinner cell). Animation ticks write this instead of repainting
    /// the whole page, because full repaints make some terminals (e.g.
    /// Ghostty) flicker. Returns an empty string when there is nothing to
    /// draw, or when `height` no longer matches the height the last full
    /// render used (drawing after a resize would overwrite content rows).
    pub fn build_animation_frame(&self, width: u16, height: u16) -> String {
        let mut buffer = String::new();
        if !self.show_footer || self.ignore_height_limit || height != self.screen_height {
            return buffer;
        }
        let footer_y = self.screen_height.saturating_sub(1) as usize;
        if let Some(ref loading) = self.loading_indicator {
            super::footer::render_loading_line(&mut buffer, footer_y, width as usize, loading);
        }
        if let Some(ref auto_refresh) = self.auto_refresh_indicator {
            super::footer::render_corner_spinner(
                &mut buffer,
                footer_y,
                width as usize,
                auto_refresh.current_frame(),
            );
        }
        on_black(&buffer)
    }

    /// Shows an error warning indicator in the footer
    pub fn show_error_warning(&mut self) {
        self.error_warning_active = true;
    }

    /// Hides the error warning indicator in the footer
    pub fn hide_error_warning(&mut self) {
        self.error_warning_active = false;
    }

    /// Returns whether the error warning indicator is active
    pub fn is_error_warning_active(&self) -> bool {
        self.error_warning_active
    }

    /// Sets whether auto-refresh should be disabled for this page.
    /// Useful for pages showing only future/scheduled games that don't need frequent updates.
    pub fn set_auto_refresh_disabled(&mut self, disabled: bool) {
        self.auto_refresh_disabled = disabled;
    }

    /// Sets whether this page is a standings page
    pub fn set_standings_mode(&mut self, is_standings: bool, live_mode: bool) {
        self.is_standings_page = is_standings;
        self.standings_live_mode = live_mode;
    }

    /// Sets the playoff separator line positions (from API playoffsLines field)
    pub fn set_playoffs_lines(&mut self, lines: &[u16]) {
        self.playoffs_lines = lines.to_vec();
    }

    /// Requests that the next render skip the screen clear.
    /// Used to avoid flicker when hiding the auto-refresh spinner with unchanged data.
    /// The flag is automatically consumed (reset to false) by the next call to
    /// `render_buffered` in interactive mode.
    pub fn skip_next_screen_clear(&mut self) {
        self.skip_screen_clear.set(true);
    }

    /// Returns whether this page is a standings page.
    pub fn is_standings_page(&self) -> bool {
        self.is_standings_page
    }

    /// Gets whether auto-refresh is disabled for this page.
    /// Returns true if automatic updates are disabled.
    pub fn is_auto_refresh_disabled(&self) -> bool {
        self.auto_refresh_disabled
    }

    /// Sets the screen height for testing purposes.
    /// This method is primarily used in tests to avoid terminal size detection issues.
    #[allow(dead_code)] // Used by integration tests
    pub fn set_screen_height(&mut self, height: u16) {
        self.screen_height = height;
    }

    /// Sets the fetched date to display in the header.
    /// This helps users understand which date's data they're viewing.
    pub fn set_fetched_date(&mut self, date: String) {
        self.fetched_date = Some(date);
    }

    /// Sets whether this page is a bracket display page.
    pub fn set_bracket_page(&mut self, is_bracket: bool) {
        self.is_bracket_page = is_bracket;
    }

    /// Returns whether this page is a bracket display page.
    pub fn is_bracket_page(&self) -> bool {
        self.is_bracket_page
    }

    /// Sets whether this page is the calendar page.
    pub fn set_calendar_page(&mut self, is_calendar: bool) {
        self.is_calendar_page = is_calendar;
    }

    /// Returns whether this page is the calendar page.
    pub fn is_calendar_page(&self) -> bool {
        self.is_calendar_page
    }

    /// Marks this page as the one shown for a page number that isn't in use.
    /// It covers a page that was at `covered_position`.
    pub fn set_not_found_page(&mut self, covered_position: usize) {
        self.covered_position = Some(covered_position);
    }

    /// Returns whether this page says that a typed page number isn't in use.
    pub fn is_not_found_page(&self) -> bool {
        self.covered_position.is_some()
    }

    /// The position to open when the current view is shown again: this page's
    /// own, or that of the page under the "page not found" page.
    pub fn position_in_view(&self) -> usize {
        self.covered_position
            .unwrap_or_else(|| self.get_current_page())
    }

    /// Makes the footer list the keys of `view`, for a page shown in that
    /// view that isn't its usual page, such as a loading or error page.
    pub fn set_footer_view(&mut self, view: crate::ui::interactive::state_manager::ViewMode) {
        self.footer_view = Some(view);
    }

    /// Returns whether clickable video links are turned off for this page.
    pub fn video_links_disabled(&self) -> bool {
        self.disable_video_links
    }

    /// Sets whether bracket data is available.
    pub fn set_has_bracket_data(&mut self, has_data: bool) {
        self.has_bracket_data = has_data;
    }

    /// Sets the initial fetched date (the date originally fetched on startup).
    pub fn set_initial_fetched_date(&mut self, date: Option<String>) {
        self.initial_fetched_date = date;
    }
}

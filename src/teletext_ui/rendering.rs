// src/teletext_ui/rendering.rs - Rendering utilities for TeletextPage display operations

use super::core::get_ansi_code;
use super::core::{TeletextPage, TeletextRow};
use super::game_display::{
    format_team_series_indicator, is_highlighted_goal, result_with_suffix, time_and_score_display,
};
use super::layout::{IntelligentTruncator, ansi};
use crate::data_fetcher::GoalEventData;
use crate::teletext_ui::{CONTENT_MARGIN, ScoreType};
use crate::ui::teletext::colors::*;

impl TeletextPage {
    /// Renders content in wide mode with two columns.
    /// Handles header/footer spanning full width and two-column layout rendering.
    ///
    /// # Arguments
    /// * `buffer` - The string buffer to append rendered content to
    /// * `visible_rows` - The rows to render
    /// * `width` - Terminal width
    /// * `current_line` - Current line position (mutable reference)
    /// * `text_fg_code` - Text foreground color code
    /// * `subheader_fg_code` - Subheader foreground color code
    pub fn render_wide_mode_content(
        &self,
        buffer: &mut String,
        visible_rows: &[&TeletextRow],
        width: u16,
        current_line: &mut usize,
        text_fg_code: u8,
        subheader_fg_code: u8,
    ) {
        // Check if we can actually fit two columns
        if !self.can_fit_two_pages() {
            // Show warning about insufficient width
            let required_width: usize = 122;
            let current_width: usize = width as usize;
            let shortfall = required_width.saturating_sub(current_width);

            let warning_message = format!(
                "Terminal too narrow for wide mode ({current_width} chars, need {required_width} chars, short {shortfall} chars)"
            );

            buffer.push_str(&ansi::text_at(
                *current_line,
                CONTENT_MARGIN + 1,
                text_fg_code,
                &warning_message,
            ));
            *current_line += 1;

            // Add suggestion for minimum terminal width
            let suggestion = format!(
                "Resize terminal to at least {required_width} characters wide for wide mode"
            );
            buffer.push_str(&ansi::text_at(
                *current_line,
                CONTENT_MARGIN + 1,
                text_fg_code,
                &suggestion,
            ));
            *current_line += 1;

            // Fallback to normal rendering
            self.render_normal_content(
                buffer,
                visible_rows,
                width,
                current_line,
                text_fg_code,
                subheader_fg_code,
            );
            return;
        }

        // Distribute visible rows between left and right columns using the shared distribution logic
        let (left_games, right_games) = self.distribute_games_for_wide_display();

        // Calculate column widths for wide mode using the layout system
        let left_column_start = 2;
        let gap_between_columns = 8; // Good separation between columns

        // Use the layout system to determine optimal column width
        let column_width = 60; // Standard wide mode column width

        // Create layout manager for wide mode columns
        use super::layout::ColumnLayoutManager;
        let wide_layout_manager = ColumnLayoutManager::new_for_wide_mode_column(column_width, 2);
        let games_for_layout = self.extract_games_for_layout(visible_rows);
        let wide_layout_config = wide_layout_manager.calculate_wide_mode_layout(&games_for_layout);

        let right_column_start = left_column_start + column_width + gap_between_columns;
        let columns = [
            (&left_games, left_column_start),
            (&right_games, right_column_start),
        ];
        let mut bottom_line = *current_line;
        for (rows, column_start) in columns {
            let column_end = self.render_wide_column(
                buffer,
                rows,
                *current_line,
                column_start,
                &wide_layout_config,
            );
            bottom_line = bottom_line.max(column_end);
        }

        // Update current line to the maximum of left and right column heights
        *current_line = bottom_line;
    }

    /// Draws one wide-mode column from `start_line` down and returns the line
    /// below the last one drawn.
    ///
    /// Pagination gives a game taller than the whole column a column of its
    /// own, so stop above the loading line and footer and use the last line
    /// that fits to say how many goals are not shown.
    fn render_wide_column(
        &self,
        buffer: &mut String,
        rows: &[&TeletextRow],
        start_line: usize,
        column_start: usize,
        layout_config: &super::layout::LayoutConfig,
    ) -> usize {
        let last_content_line = self.last_content_line();
        let mut line = start_line;

        for (row_index, row) in rows.iter().enumerate() {
            if line > last_content_line {
                break;
            }
            let formatted = self.format_game_for_wide_column(row, layout_config);
            let row_lines: Vec<&str> = formatted.lines().collect();

            let room = (last_content_line - line).saturating_add(1);
            let clipped = row_lines.len() > room;
            // The result line comes first, then scorer lines. With room for
            // only the result line there is no room for the marker either.
            let shown_lines = if clipped && room >= 2 {
                room - 1
            } else {
                row_lines.len().min(room)
            };

            for row_line in &row_lines[..shown_lines] {
                buffer.push_str(&ansi::position_code(line, column_start));
                buffer.push_str(row_line);
                line += 1;
            }

            if clipped && room >= 2 {
                let shown_scorer_lines = shown_lines - 1;
                let hidden_goals = match row {
                    TeletextRow::GameResult { goal_events, .. } => {
                        let home = goal_events.iter().filter(|e| e.is_home_team).count();
                        let away = goal_events.len() - home;
                        goal_events.len()
                            - home.min(shown_scorer_lines)
                            - away.min(shown_scorer_lines)
                    }
                    _ => 0,
                };
                let goal_type_fg_code = get_ansi_code(goal_type_fg(), 226);
                buffer.push_str(&ansi::position_code(line, column_start));
                buffer.push_str(&format!(
                    "\x1b[38;5;{goal_type_fg_code}m{}\x1b[0m",
                    super::game_display::hidden_goals_text(hidden_goals)
                ));
                line += 1;
            }

            // Blank line between rows (not after the last one)
            if row_index + 1 < rows.len() {
                line += 1;
            }
        }

        line
    }

    /// Renders content in normal mode (fallback for wide mode when width insufficient).
    ///
    /// # Arguments
    /// * `buffer` - The string buffer to append rendered content to
    /// * `visible_rows` - The rows to render
    /// * `width` - Terminal width
    /// * `current_line` - Current line position (mutable reference)
    /// * `text_fg_code` - Text foreground color code
    /// * `subheader_fg_code` - Subheader foreground color code
    pub fn render_normal_content(
        &self,
        buffer: &mut String,
        visible_rows: &[&TeletextRow],
        _width: u16,
        current_line: &mut usize,
        text_fg_code: u8,
        subheader_fg_code: u8,
    ) {
        // Use the new layout system from game_display.rs
        // Convert color codes to match the new method signature
        let result_fg_code = get_ansi_code(result_fg(), 46);

        self.render_normal_mode_content(
            buffer,
            visible_rows,
            current_line,
            text_fg_code,
            result_fg_code,
            subheader_fg_code,
        );
    }

    /// Formats a game for display in a wide-mode column.
    ///
    /// # Arguments
    /// * `game` - The game result to format
    /// * `layout_config` - Layout configuration for wide mode columns
    ///
    /// # Returns
    /// * `String` - Formatted game string for wide column display with ANSI color codes
    pub fn format_game_for_wide_column(
        &self,
        game: &TeletextRow,
        layout_config: &super::layout::LayoutConfig,
    ) -> String {
        match game {
            TeletextRow::GameResult {
                home_team,
                away_team,
                time,
                result,
                score_type,
                is_overtime,
                is_shootout,
                goal_events,
                played_time,
                series_score,
            } => {
                let text_fg_code = get_ansi_code(text_fg(), 231);
                let result_fg_code = get_ansi_code(result_fg(), 46);
                let home_scorer_fg_code = get_ansi_code(home_scorer_fg(), 51);
                let away_scorer_fg_code = get_ansi_code(away_scorer_fg(), 51);
                let winning_goal_fg_code = get_ansi_code(winning_goal_fg(), 201);
                let goal_type_fg_code = get_ansi_code(goal_type_fg(), 226);

                // Format the main game line
                // Pre-allocate lines vector with estimated capacity (1 team line + potential goal lines)
                let estimated_goals = goal_events.len().min(30); // Cap estimate at 30 total goals
                let mut lines = Vec::with_capacity(1 + estimated_goals);

                // Team names and score line using proper teletext layout within column
                let team_score_line = {
                    let (time_display, score_display) = time_and_score_display(
                        score_type,
                        time,
                        result_with_suffix(result, *is_overtime, *is_shootout),
                        *played_time,
                    );

                    let result_color = match score_type {
                        ScoreType::Final => result_fg_code,
                        _ => text_fg_code,
                    };

                    // A scheduled game shows its start time where others show
                    // the score, and only a live game has a clock as well
                    let (clock, score) = if score_display.is_empty() {
                        (String::new(), time_display)
                    } else {
                        (time_display, score_display)
                    };

                    // The name and, in playoffs, the team's series dots, padded
                    // to the team column
                    let team_field = |name: &str, wins: Option<(u8, u8)>, width: usize| {
                        let dots = wins
                            .map(|(wins, req_wins)| format_team_series_indicator(wins, req_wins));
                        let dots_width = dots.as_ref().map_or(0, |d| d.chars().count() + 1);
                        let name =
                            truncate_team_name_gracefully(name, width.saturating_sub(dots_width));
                        let padding =
                            " ".repeat(width.saturating_sub(name.chars().count() + dots_width));
                        match dots {
                            Some(dots) => format!(
                                "{name} \x1b[38;5;{goal_type_fg_code}m{dots}\x1b[38;5;{text_fg_code}m{padding}"
                            ),
                            None => format!("{name}{padding}"),
                        }
                    };
                    let series = series_score.as_ref().filter(|score| score.req_wins > 1);
                    let home_field = team_field(
                        home_team,
                        series.map(|s| (s.home_team_wins, s.req_wins)),
                        layout_config.home_team_width,
                    );
                    let away_field = team_field(
                        away_team,
                        series.map(|s| (s.away_team_wins, s.req_wins)),
                        layout_config.away_team_width,
                    );

                    // Columns are 1-based and count from the start of the half
                    let teams_width = layout_config.home_team_width
                        + layout_config.separator_width
                        + layout_config.away_team_width;
                    let score_gap =
                        " ".repeat(layout_config.score_column.saturating_sub(teams_width + 1));
                    let score_and_clock = if clock.is_empty() {
                        score
                    } else {
                        let score_width = layout_config
                            .clock_column
                            .saturating_sub(layout_config.score_column + 1);
                        format!("{score:<score_width$} {clock}")
                    };

                    format!(
                        "\x1b[38;5;{text_fg_code}m{home_field} - {away_field}{score_gap}\x1b[38;5;{result_color}m{score_and_clock}\x1b[0m"
                    )
                };
                lines.push(team_score_line);

                // Goal events - scorers start under their team names
                // Limit goal scorers for performance (max 15 per team to prevent excessive rendering)
                if !goal_events.is_empty() {
                    const MAX_SCORERS_PER_TEAM: usize = 15;

                    let home_scorers: Vec<_> = goal_events
                        .iter()
                        .filter(|e| e.is_home_team)
                        .take(MAX_SCORERS_PER_TEAM)
                        .collect();
                    let away_scorers: Vec<_> = goal_events
                        .iter()
                        .filter(|e| !e.is_home_team)
                        .take(MAX_SCORERS_PER_TEAM)
                        .collect();
                    let max_scorers = home_scorers.len().max(away_scorers.len());

                    // Pre-allocate lines vector with estimated capacity
                    lines.reserve(max_scorers + 1);

                    let name_width = layout_config.max_player_name_width;
                    let goal_types_width = layout_config.max_goal_types_width;
                    // The away scorers start where the away team name does
                    let home_side_width =
                        layout_config.home_team_width + layout_config.separator_width;

                    // One scorer and the number of columns it takes
                    let scorer_field = |event: &GoalEventData, team_color: u8| {
                        let color = if is_highlighted_goal(event, *is_overtime, *is_shootout) {
                            winning_goal_fg_code
                        } else {
                            team_color
                        };
                        let minute = format!("{:2}", event.minute);
                        let name = IntelligentTruncator::truncate_player_name(
                            &event.scorer_name,
                            name_width,
                            Some(5),
                        );
                        // The ▶ icon in the team color. Its column stays empty
                        // without a video link, so goal types stay aligned
                        let icon = if self.shows_video_link(event) {
                            format!("\x1b[38;5;{team_color}m▶\x1b[0m")
                        } else {
                            " ".to_string()
                        };
                        let goal_type = event.get_goal_type_display();
                        let mut field =
                            format!("\x1b[38;5;{color}m{minute} {name:<name_width$}\x1b[0m{icon}");
                        // minute, space, name and icon
                        let mut width =
                            minute.chars().count() + 2 + name.chars().count().max(name_width);
                        if !goal_type.is_empty() {
                            field.push_str(&format!(
                                " \x1b[38;5;{goal_type_fg_code}m{goal_type:<goal_types_width$}\x1b[0m"
                            ));
                            width += 1 + goal_type.chars().count().max(goal_types_width);
                        }
                        (field, width)
                    };

                    for i in 0..max_scorers {
                        let (mut scorer_line, width) = home_scorers
                            .get(i)
                            .map(|event| scorer_field(event, home_scorer_fg_code))
                            .unwrap_or_default();

                        if let Some(event) = away_scorers.get(i) {
                            scorer_line
                                .push_str(&" ".repeat(home_side_width.saturating_sub(width)));
                            scorer_line.push_str(&scorer_field(event, away_scorer_fg_code).0);
                        }

                        lines.push(scorer_line);
                    }
                }

                lines.join("\n")
            }
            TeletextRow::ErrorMessage(message) => {
                let text_fg_code = get_ansi_code(text_fg(), 231);
                format!("\x1b[38;5;{text_fg_code}m{message}\x1b[0m")
            }
            TeletextRow::FutureGamesHeader(header_text)
            | TeletextRow::PlayoffPhaseHeader(header_text)
            | TeletextRow::SeriesHeader(header_text) => {
                let subheader_fg_code = get_ansi_code(subheader_fg(), 46);
                format!("\x1b[38;5;{subheader_fg_code}m{header_text}\x1b[0m")
            }
            TeletextRow::StandingsHeader | TeletextRow::StandingsRow { .. } => {
                // Standings rows are rendered in normal mode only (not wide column mode)
                String::new()
            }
            TeletextRow::BracketLine(line) => line.clone(),
            TeletextRow::BracketPageBreak => String::new(),
        }
    }
}

/// Truncates team names gracefully: cuts at the first space or hyphen within
/// the limit, or at the limit itself when there is none.
///
/// # Arguments
/// * `team_name` - Original team name
/// * `max_length` - Maximum allowed length
///
/// # Returns
/// * `String` - Truncated team name
pub fn truncate_team_name_gracefully(team_name: &str, max_length: usize) -> String {
    if team_name.chars().count() <= max_length {
        return team_name.to_string();
    }

    // Count characters, not bytes, so names with Ä/Ö cut at the right place.
    let best_pos = team_name
        .chars()
        .take(max_length)
        .position(|c| c == ' ' || c == '-')
        .unwrap_or(max_length);

    team_name.chars().take(best_pos).collect()
}

#[cfg(test)]
mod tests {
    use super::truncate_team_name_gracefully;
    use crate::data_fetcher::GoalEventData;
    use crate::data_fetcher::models::{GameData, PlayoffSeriesScore};
    use crate::teletext_ui::layout::ColumnLayoutManager;
    use crate::teletext_ui::{GameResultData, TeletextPage};
    use crate::testing_utils::{TestDataBuilder, column_of, screen_rows};

    /// The screen rows of `game` drawn in one 60-column half of wide mode.
    fn wide_lines(game: &GameData) -> Vec<String> {
        let layout = ColumnLayoutManager::new_for_wide_mode_column(60, 2)
            .calculate_wide_mode_layout(std::slice::from_ref(game));
        let mut page = TeletextPage::new(221, "JÄÄKIEKKO", "RUNKOSARJA");
        page.add_game_result(GameResultData::new(game));
        screen_rows(&page.format_game_for_wide_column(&page.content_rows[0], &layout))
    }

    fn goal(scorer: &str, minute: i32, is_home_team: bool, types: &[&str]) -> GoalEventData {
        let mut goal = TestDataBuilder::create_goal_event(scorer, minute, 1, 1, is_home_team);
        goal.goal_types = types.iter().map(|t| t.to_string()).collect();
        goal
    }

    #[test]
    fn test_wide_scorers_start_under_their_team_names() {
        let mut game = TestDataBuilder::create_basic_game("KalPa", "Tappara");
        game.result = "2-3".to_string();
        game.goal_events = vec![
            goal("Koivu", 21, true, &[]),
            goal("Virtanen", 29, false, &[]),
        ];

        let lines = wide_lines(&game);

        assert_eq!(column_of(&lines[0], "KalPa"), Some(1));
        assert_eq!(column_of(&lines[1], "21"), Some(1));
        assert_eq!(column_of(&lines[0], "Tappara"), Some(25));
        assert_eq!(column_of(&lines[1], "29"), Some(25));
        assert_eq!(column_of(&lines[0], "2-3"), Some(47));
    }

    #[test]
    fn test_wide_goal_types_stay_whole_next_to_long_names() {
        let mut game = TestDataBuilder::create_basic_game("KalPa", "Tappara");
        let types = ["YV", "AV", "TM"];
        game.goal_events = vec![
            goal("Abcdefghijklmnopqrst", 21, true, &types),
            goal("Abcdefghijklmnopqrst", 29, false, &types),
        ];

        let lines = wide_lines(&game);

        assert_eq!(lines[1].matches("YV AV TM").count(), 2);
        assert_eq!(column_of(&lines[1], "29"), Some(25));
    }

    #[test]
    fn test_wide_twelve_letter_names_stay_whole_next_to_two_goal_types() {
        let mut game = TestDataBuilder::create_basic_game("KalPa", "Tappara");
        let types = ["AV", "TM"];
        game.goal_events = vec![
            goal("Krastenbergs", 21, true, &types),
            goal("Koivistoinen", 29, false, &types),
        ];

        let lines = wide_lines(&game);

        assert!(lines[1].contains("Krastenbergs"), "{}", lines[1]);
        assert!(lines[1].contains("Koivistoinen"), "{}", lines[1]);
        assert_eq!(lines[1].matches("AV TM").count(), 2);
        assert_eq!(column_of(&lines[1], "29"), Some(25));
    }

    #[test]
    fn test_wide_live_playoff_game_fits_its_half() {
        let mut game = TestDataBuilder::create_live_game("KalPa", "Tappara", "2-1");
        game.played_time = 1872;
        game.series_score = Some(PlayoffSeriesScore {
            home_team_wins: 2,
            away_team_wins: 1,
            req_wins: 4,
        });

        let lines = wide_lines(&game);

        assert!(lines[0].starts_with("KalPa ●●○○"));
        assert_eq!(column_of(&lines[0], "Tappara ●○○○"), Some(25));
        assert_eq!(column_of(&lines[0], "31:12"), Some(55));
        assert!(lines[0].trim_end().chars().count() <= 60);
    }

    #[test]
    fn truncation_cuts_finnish_names_at_the_space() {
        // The space in "Kärpät Oulu" is character 6 but byte 8; mixing the two
        // produced "Kärpät O".
        assert_eq!(truncate_team_name_gracefully("Kärpät Oulu", 9), "Kärpät");
    }

    #[test]
    fn truncation_keeps_names_that_fit_by_display_width() {
        // 11 columns but 13 bytes: measuring bytes cut a name that fits.
        assert_eq!(
            truncate_team_name_gracefully("Kärpät Oulu", 11),
            "Kärpät Oulu"
        );
    }
}

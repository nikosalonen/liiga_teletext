use crate::data_fetcher::models::{GameData, GoalEvent, GoalEventData, ScheduleGame, ScheduleTeam};
use crate::teletext_ui::ScoreType;

/// The text a terminal would show for `rendered`, one string per row; index 0
/// is row 1. Follows `ESC[row;colH` moves and newlines, and drops colors and
/// links.
pub fn screen_rows(rendered: &str) -> Vec<String> {
    let mut screen: Vec<Vec<char>> = Vec::new();
    let (mut row, mut col) = (0, 0);
    let mut chars = rendered.chars();
    while let Some(c) = chars.next() {
        match c {
            '\n' => {
                row += 1;
                col = 0;
            }
            '\x1b' => match chars.next() {
                Some('[') => {
                    let mut params = String::new();
                    for n in chars.by_ref() {
                        if n.is_ascii_alphabetic() {
                            if n == 'H' {
                                let mut parts = params.split(';').map(|p| p.parse().unwrap_or(1));
                                row = parts.next().unwrap_or(1usize).saturating_sub(1);
                                col = parts.next().unwrap_or(1usize).saturating_sub(1);
                            }
                            break;
                        }
                        params.push(n);
                    }
                }
                Some(']') => {
                    for n in chars.by_ref() {
                        if n == '\x07' {
                            break;
                        }
                    }
                }
                _ => {}
            },
            _ => {
                if screen.len() <= row {
                    screen.resize(row + 1, Vec::new());
                }
                if screen[row].len() <= col {
                    screen[row].resize(col + 1, ' ');
                }
                screen[row][col] = c;
                col += 1;
            }
        }
    }
    screen.into_iter().map(String::from_iter).collect()
}

/// The 1-based screen column where `text` starts in `row`. Counts characters,
/// not bytes, so names with Ä and Ö don't shift the result.
pub fn column_of(row: &str, text: &str) -> Option<usize> {
    row.find(text).map(|byte| row[..byte].chars().count() + 1)
}

/// Test utilities for creating mock data and testing scenarios
pub struct TestDataBuilder;

impl TestDataBuilder {
    /// Creates a basic game data for testing
    pub fn create_basic_game(home_team: &str, away_team: &str) -> GameData {
        GameData {
            home_team: home_team.to_string(),
            away_team: away_team.to_string(),
            time: "18:30".to_string(),
            result: "1-0".to_string(),
            score_type: ScoreType::Final,
            is_overtime: false,
            is_shootout: false,
            serie: "runkosarja".to_string(),
            goal_events: vec![],
            played_time: 3600,
            start: "2024-01-15T18:30:00Z".to_string(),
            play_off_phase: None,
            play_off_pair: None,
            play_off_req_wins: None,
            series_score: None,
            is_placeholder: false,
        }
    }

    /// Creates a basic game data with custom fields for testing
    pub fn create_custom_game(
        _id: i32, // Kept for backwards compatibility but unused
        home_team: &str,
        away_team: &str,
        result: &str,
        serie: &str,
    ) -> GameData {
        GameData {
            home_team: home_team.to_string(),
            away_team: away_team.to_string(),
            time: "18:30".to_string(),
            result: result.to_string(),
            score_type: ScoreType::Final,
            is_overtime: false,
            is_shootout: false,
            serie: serie.to_string(),
            goal_events: vec![],
            played_time: 3600,
            start: "2024-01-15T18:30:00Z".to_string(),
            play_off_phase: None,
            play_off_pair: None,
            play_off_req_wins: None,
            series_score: None,
            is_placeholder: false,
        }
    }

    /// Creates a game with overtime
    pub fn create_overtime_game(home_team: &str, away_team: &str) -> GameData {
        GameData {
            home_team: home_team.to_string(),
            away_team: away_team.to_string(),
            time: "18:30".to_string(),
            result: "2-1".to_string(),
            score_type: ScoreType::Final,
            is_overtime: true,
            is_shootout: false,
            serie: "runkosarja".to_string(),
            goal_events: vec![],
            played_time: 3900, // 65 minutes
            start: "2024-01-15T18:30:00Z".to_string(),
            play_off_phase: None,
            play_off_pair: None,
            play_off_req_wins: None,
            series_score: None,
            is_placeholder: false,
        }
    }

    /// Creates a game with shootout
    pub fn create_shootout_game(home_team: &str, away_team: &str) -> GameData {
        GameData {
            home_team: home_team.to_string(),
            away_team: away_team.to_string(),
            time: "18:30".to_string(),
            result: "3-2".to_string(),
            score_type: ScoreType::Final,
            is_overtime: false,
            is_shootout: true,
            serie: "runkosarja".to_string(),
            goal_events: vec![],
            played_time: 3900, // 65 minutes
            start: "2024-01-15T18:30:00Z".to_string(),
            play_off_phase: None,
            play_off_pair: None,
            play_off_req_wins: None,
            series_score: None,
            is_placeholder: false,
        }
    }

    /// Creates a live game
    pub fn create_live_game(home_team: &str, away_team: &str, current_score: &str) -> GameData {
        GameData {
            home_team: home_team.to_string(),
            away_team: away_team.to_string(),
            time: "18:30".to_string(),
            result: current_score.to_string(),
            score_type: ScoreType::Ongoing,
            is_overtime: false,
            is_shootout: false,
            serie: "runkosarja".to_string(),
            goal_events: vec![],
            played_time: 2400, // 40 minutes
            start: "2024-01-15T18:30:00Z".to_string(),
            play_off_phase: None,
            play_off_pair: None,
            play_off_req_wins: None,
            series_score: None,
            is_placeholder: false,
        }
    }

    /// Creates a placeholder game (teams not yet determined, e.g. unresolved playoff matchups)
    pub fn create_placeholder_game(home_placeholder: &str, away_placeholder: &str) -> GameData {
        GameData {
            home_team: home_placeholder.to_string(),
            away_team: away_placeholder.to_string(),
            time: "18:30".to_string(),
            result: "0-0".to_string(),
            score_type: ScoreType::Scheduled,
            is_overtime: false,
            is_shootout: false,
            serie: "playoffs".to_string(),
            goal_events: vec![],
            played_time: 0,
            start: "2024-04-15T18:30:00Z".to_string(),
            play_off_phase: Some(1),
            play_off_pair: None,
            play_off_req_wins: None,
            series_score: None,
            is_placeholder: true,
        }
    }

    /// Creates a goal event for testing
    pub fn create_goal_event(
        scorer_name: &str,
        minute: i32,
        home_score: i32,
        away_score: i32,
        is_home_team: bool,
    ) -> GoalEventData {
        GoalEventData {
            scorer_player_id: 12345,
            scorer_name: scorer_name.to_string(),
            minute,
            home_team_score: home_score,
            away_team_score: away_score,
            is_winning_goal: false,
            goal_types: vec![],
            is_home_team,
            video_clip_url: None,
        }
    }

    /// Creates a power play goal event
    pub fn create_powerplay_goal(
        scorer_name: &str,
        minute: i32,
        home_score: i32,
        away_score: i32,
        is_home_team: bool,
    ) -> GoalEventData {
        GoalEventData {
            scorer_player_id: 12345,
            scorer_name: scorer_name.to_string(),
            minute,
            home_team_score: home_score,
            away_team_score: away_score,
            is_winning_goal: false,
            goal_types: vec!["YV".to_string()], // Power play
            is_home_team,
            video_clip_url: Some("https://example.com/video.mp4".to_string()),
        }
    }

    /// Creates a winning goal event
    pub fn create_winning_goal(
        scorer_name: &str,
        minute: i32,
        home_score: i32,
        away_score: i32,
        is_home_team: bool,
    ) -> GoalEventData {
        GoalEventData {
            scorer_player_id: 12345,
            scorer_name: scorer_name.to_string(),
            minute,
            home_team_score: home_score,
            away_team_score: away_score,
            is_winning_goal: true,
            goal_types: vec![],
            is_home_team,
            video_clip_url: None,
        }
    }

    /// Creates multiple games for pagination testing
    pub fn create_multiple_games(count: usize) -> Vec<GameData> {
        (0..count)
            .map(|i| {
                Self::create_basic_game(&format!("Team {}", i * 2), &format!("Team {}", i * 2 + 1))
            })
            .collect()
    }

    /// Creates games with different tournament types
    pub fn create_tournament_games() -> Vec<GameData> {
        let tournaments = vec!["runkosarja", "playoffs", "playout", "qualifications"];
        tournaments
            .into_iter()
            .enumerate()
            .map(|(i, tournament)| {
                let mut game = Self::create_basic_game(
                    &format!("Team {}", i * 2),
                    &format!("Team {}", i * 2 + 1),
                );
                game.serie = tournament.to_string();
                game
            })
            .collect()
    }
}

// Re-export for backwards compatibility with tests expecting 5-parameter signature
pub fn create_basic_game(
    id: i32,
    home_team: &str,
    away_team: &str,
    result: &str,
    serie: &str,
) -> GameData {
    TestDataBuilder::create_custom_game(id, home_team, away_team, result, serie)
}

// --- Raw API model fixtures shared by the model unit tests ---

/// A goal event with fixed sample values (even-strength goal with a video clip).
pub fn create_test_goal_event() -> GoalEvent {
    GoalEvent {
        scorer_player_id: 12345,
        log_time: "18:30:00".to_string(),
        game_time: 900,
        period: 1,
        event_id: 1,
        home_team_score: 1,
        away_team_score: 0,
        winning_goal: false,
        goal_types: vec!["EV".to_string()],
        assistant_player_ids: vec![67890, 11111],
        video_clip_url: Some("https://example.com/video.mp4".to_string()),
        scorer_player: None,
    }
}

/// The HIFK schedule team with one goal from `create_test_goal_event`.
pub fn create_test_schedule_team() -> ScheduleTeam {
    ScheduleTeam {
        team_id: Some("HIFK".to_string()),
        team_placeholder: None,
        team_name: Some("HIFK Helsinki".to_string()),
        goals: 2,
        time_out: None,
        powerplay_instances: 3,
        powerplay_goals: 1,
        short_handed_instances: 1,
        short_handed_goals: 0,
        ranking: Some(5),
        game_start_date_time: Some("2024-01-15T18:30:00Z".to_string()),
        goal_events: vec![create_test_goal_event()],
    }
}

/// A finished regular-season game; both sides are `create_test_schedule_team`.
pub fn create_test_schedule_game() -> ScheduleGame {
    ScheduleGame {
        id: 12345,
        season: 2024,
        start: "2024-01-15T18:30:00Z".to_string(),
        end: Some("2024-01-15T21:00:00Z".to_string()),
        home_team: create_test_schedule_team(),
        away_team: create_test_schedule_team(),
        finished_type: Some("ENDED_DURING_REGULAR_TIME".to_string()),
        started: true,
        ended: true,
        game_time: 3600,
        serie: "runkosarja".to_string(),
        play_off_phase: None,
        play_off_pair: None,
        play_off_req_wins: None,
    }
}

/// Property-based testing utilities
pub struct PropertyTesting;

impl PropertyTesting {
    /// Validates that a game data structure is consistent
    pub fn validate_game_data(game: &GameData) -> Result<(), String> {
        // Check that team names are not empty
        if game.home_team.is_empty() {
            return Err("Home team name cannot be empty".to_string());
        }
        if game.away_team.is_empty() {
            return Err("Away team name cannot be empty".to_string());
        }

        // Check that time format is reasonable
        if game.time.is_empty() {
            return Err("Game time cannot be empty".to_string());
        }

        // Check that result format is reasonable for finished games
        if matches!(game.score_type, ScoreType::Final) && game.result.is_empty() {
            return Err("Final game must have a result".to_string());
        }

        // Check that overtime and shootout flags are mutually exclusive
        if game.is_overtime && game.is_shootout {
            return Err("Game cannot be both overtime and shootout".to_string());
        }

        // Check that played time is reasonable
        if game.played_time < 0 {
            return Err("Played time cannot be negative".to_string());
        }

        // For overtime games, played time should be more than 60 minutes
        if game.is_overtime && game.played_time <= 3600 {
            return Err("Overtime game should have more than 60 minutes played".to_string());
        }

        // Check that start time is a valid ISO 8601 format
        if game.start.parse::<jiff::Timestamp>().is_err() {
            return Err("Start time must be valid ISO 8601 format".to_string());
        }

        Ok(())
    }

    /// Validates that goal events are consistent with game data
    pub fn validate_goal_events(game: &GameData) -> Result<(), String> {
        for (i, goal) in game.goal_events.iter().enumerate() {
            // Check that scorer name is not empty
            if goal.scorer_name.is_empty() {
                return Err(format!("Goal {i} scorer name cannot be empty"));
            }

            // Check that minute is reasonable
            if goal.minute < 0 || goal.minute > 200 {
                return Err(format!("Goal {i} minute {} is unreasonable", goal.minute));
            }

            // Check that scores are non-negative
            if goal.home_team_score < 0 || goal.away_team_score < 0 {
                return Err(format!("Goal {i} scores cannot be negative"));
            }

            // Check that scores are progressing logically
            if i > 0 {
                let prev_goal = &game.goal_events[i - 1];
                let total_prev = prev_goal.home_team_score + prev_goal.away_team_score;
                let total_current = goal.home_team_score + goal.away_team_score;

                if total_current != total_prev + 1 {
                    return Err(format!(
                        "Goal {i} score progression is invalid: {total_prev} -> {total_current}"
                    ));
                }
            }
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_create_basic_game() {
        let game = TestDataBuilder::create_basic_game("HIFK", "Jokerit");
        assert_eq!(game.home_team, "HIFK");
        assert_eq!(game.away_team, "Jokerit");
        assert_eq!(game.score_type, ScoreType::Final);
        assert!(!game.is_overtime);
        assert!(!game.is_shootout);
    }

    #[test]
    fn test_create_overtime_game() {
        let game = TestDataBuilder::create_overtime_game("HIFK", "Jokerit");
        assert!(game.is_overtime);
        assert!(!game.is_shootout);
        assert!(game.played_time > 3600);
    }

    #[test]
    fn test_create_shootout_game() {
        let game = TestDataBuilder::create_shootout_game("HIFK", "Jokerit");
        assert!(!game.is_overtime);
        assert!(game.is_shootout);
    }

    #[test]
    fn test_create_live_game() {
        let game = TestDataBuilder::create_live_game("HIFK", "Jokerit", "1-1");
        assert_eq!(game.score_type, ScoreType::Ongoing);
        assert_eq!(game.result, "1-1");
    }

    #[test]
    fn test_create_goal_event() {
        let goal = TestDataBuilder::create_goal_event("Koivu", 15, 1, 0, true);
        assert_eq!(goal.scorer_name, "Koivu");
        assert_eq!(goal.minute, 15);
        assert_eq!(goal.home_team_score, 1);
        assert_eq!(goal.away_team_score, 0);
        assert!(goal.is_home_team);
    }

    #[test]
    fn test_create_powerplay_goal() {
        let goal = TestDataBuilder::create_powerplay_goal("Koivu", 15, 1, 0, true);
        assert_eq!(goal.goal_types, vec!["YV"]);
        assert!(goal.video_clip_url.is_some());
    }

    #[test]
    fn test_create_winning_goal() {
        let goal = TestDataBuilder::create_winning_goal("Koivu", 58, 2, 1, true);
        assert!(goal.is_winning_goal);
    }

    #[test]
    fn test_create_multiple_games() {
        let games = TestDataBuilder::create_multiple_games(5);
        assert_eq!(games.len(), 5);
        assert_eq!(games[0].home_team, "Team 0");
        assert_eq!(games[0].away_team, "Team 1");
        assert_eq!(games[4].home_team, "Team 8");
        assert_eq!(games[4].away_team, "Team 9");
    }

    #[test]
    fn test_create_tournament_games() {
        let games = TestDataBuilder::create_tournament_games();
        assert_eq!(games.len(), 4);
        assert_eq!(games[0].serie, "runkosarja");
        assert_eq!(games[1].serie, "playoffs");
        assert_eq!(games[2].serie, "playout");
        assert_eq!(games[3].serie, "qualifications");
    }

    #[test]
    fn test_validate_game_data_valid() {
        let game = TestDataBuilder::create_basic_game("HIFK", "Jokerit");
        assert!(PropertyTesting::validate_game_data(&game).is_ok());
    }

    #[test]
    fn test_validate_game_data_invalid_empty_team() {
        let mut game = TestDataBuilder::create_basic_game("", "Jokerit");
        let result = PropertyTesting::validate_game_data(&game);
        assert!(result.is_err());
        assert!(
            result
                .unwrap_err()
                .contains("Home team name cannot be empty")
        );

        game.home_team = "HIFK".to_string();
        game.away_team = "".to_string();
        let result = PropertyTesting::validate_game_data(&game);
        assert!(result.is_err());
        assert!(
            result
                .unwrap_err()
                .contains("Away team name cannot be empty")
        );
    }

    #[test]
    fn test_validate_game_data_invalid_overtime_and_shootout() {
        let mut game = TestDataBuilder::create_basic_game("HIFK", "Jokerit");
        game.is_overtime = true;
        game.is_shootout = true;
        let result = PropertyTesting::validate_game_data(&game);
        assert!(result.is_err());
        assert!(
            result
                .unwrap_err()
                .contains("cannot be both overtime and shootout")
        );
    }

    #[test]
    fn test_validate_goal_events_valid() {
        let game = TestDataBuilder::create_basic_game("HIFK", "Jokerit");
        assert!(PropertyTesting::validate_goal_events(&game).is_ok());
    }

    #[test]
    fn test_validate_goal_events_invalid_empty_scorer() {
        let mut game = TestDataBuilder::create_basic_game("HIFK", "Jokerit");
        let goal = TestDataBuilder::create_goal_event("", 15, 1, 0, true);
        game.goal_events.push(goal);
        let result = PropertyTesting::validate_goal_events(&game);
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("scorer name cannot be empty"));
    }

    #[test]
    fn test_validate_goal_events_invalid_minute() {
        let mut game = TestDataBuilder::create_basic_game("HIFK", "Jokerit");
        let goal = TestDataBuilder::create_goal_event("Koivu", -5, 1, 0, true);
        game.goal_events.push(goal);
        let result = PropertyTesting::validate_goal_events(&game);
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("minute -5 is unreasonable"));
    }
}

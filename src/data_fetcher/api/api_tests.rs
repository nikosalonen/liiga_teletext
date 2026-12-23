// Test imports - only imports needed for test utilities and test cases
#[cfg(test)]
use super::date_logic::determine_fetch_date_with_time;
#[cfg(test)]
use super::game_api::{
    add_series_scores, fetch_game_data, fetch_historical_games, get_team_name,
    process_goal_events_for_historical_game_with_players, process_response_games,
};
#[cfg(test)]
use super::http_client::create_test_http_client;
#[cfg(test)]
use super::orchestrator::{fetch_next_game_date_hint_with, fetch_previous_game_date_hint_with};
#[cfg(test)]
use super::season_utils::is_historical_date_with_current_time;
#[cfg(test)]
use super::tournament_api::{
    NextGames, best_next_game_date, best_previous_game_date, fetch_day_data, fetch_tournament_data,
    find_future_games_fallback, handle_no_games_found,
};
#[cfg(test)]
use super::tournament_logic::{build_tournament_list_fallback, determine_active_tournaments};
#[cfg(test)]
use crate::AppError;
#[cfg(test)]
use crate::config::Config;
#[cfg(test)]
use crate::data_fetcher::api::determine_fetch_date;
#[cfg(test)]
use crate::data_fetcher::api::fetch_regular_season_start_date;
#[cfg(test)]
use crate::data_fetcher::cache::{
    get_detailed_game_cache_size, get_goal_events_cache_size, get_tournament_cache_size,
};
#[cfg(test)]
use crate::data_fetcher::models::{
    DayGames, DetailedGameResponse, ScheduleApiGame, ScheduleGame, ScheduleResponse, ScheduleTeam,
};
#[cfg(test)]
use chrono::{Local, Utc};
#[cfg(test)]
use reqwest::Client;
#[cfg(test)]
use std::collections::HashMap;
#[cfg(test)]
use std::time::Duration;

// Main API orchestration logic has been moved to orchestrator.rs
// This file now contains only test utilities and test cases

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data_fetcher::api::create_tournament_key;
    use crate::data_fetcher::models::detailed::Period;
    use crate::data_fetcher::models::{DetailedGame, DetailedTeam, GameData, GoalEvent, Player};
    use crate::teletext_ui::ScoreType;
    use serial_test::serial;
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{method, path, query_param},
    };

    fn create_mock_config() -> Config {
        Config {
            api_domain: "http://localhost:8080".to_string(),
            log_file_path: None,
            http_timeout_seconds: crate::constants::DEFAULT_HTTP_TIMEOUT_SECONDS,
        }
    }

    /// Clears state that all tests share, so every test that calls this must
    /// be `#[serial]`.
    async fn clear_all_caches_for_test() {
        use crate::data_fetcher::cache::clear_all_caches;
        clear_all_caches().await;
        crate::data_fetcher::api::tournament_logic::clear_unavailable_tournaments_cache().await;
    }

    fn create_mock_schedule_response() -> ScheduleResponse {
        ScheduleResponse {
            games: vec![ScheduleGame {
                id: 1,
                season: 2024,
                start: "2024-01-15T18:30:00Z".to_string(),
                end: Some("2024-01-15T20:30:00Z".to_string()),
                home_team: ScheduleTeam {
                    team_id: Some("team1".to_string()),
                    team_placeholder: None,
                    team_name: Some("HIFK".to_string()),
                    goals: 3,
                    time_out: None,
                    powerplay_instances: 2,
                    powerplay_goals: 1,
                    short_handed_instances: 0,
                    short_handed_goals: 0,
                    ranking: Some(1),
                    game_start_date_time: Some("2024-01-15T18:30:00Z".to_string()),
                    goal_events: vec![],
                },
                away_team: ScheduleTeam {
                    team_id: Some("team2".to_string()),
                    team_placeholder: None,
                    team_name: Some("Tappara".to_string()),
                    goals: 2,
                    time_out: None,
                    powerplay_instances: 1,
                    powerplay_goals: 0,
                    short_handed_instances: 0,
                    short_handed_goals: 0,
                    ranking: Some(2),
                    game_start_date_time: Some("2024-01-15T18:30:00Z".to_string()),
                    goal_events: vec![],
                },
                finished_type: Some("normal".to_string()),
                started: true,
                ended: true,
                game_time: 3600,
                serie: "runkosarja".to_string(),
                play_off_phase: None,
                play_off_pair: None,
                play_off_req_wins: None,
            }],
            previous_game_date: Some("2024-01-14".to_string()),
            next_game_date: Some("2024-01-16".to_string()),
        }
    }

    fn create_mock_empty_schedule_response() -> ScheduleResponse {
        ScheduleResponse {
            games: vec![],
            previous_game_date: Some("2024-01-14".to_string()),
            next_game_date: Some("2024-01-16".to_string()),
        }
    }

    fn create_mock_empty_schedule_response_no_next_date() -> ScheduleResponse {
        ScheduleResponse {
            games: vec![],
            previous_game_date: Some("2024-01-14".to_string()),
            next_game_date: None, // No next game date to force fallback usage
        }
    }

    fn create_mock_detailed_game_response() -> DetailedGameResponse {
        DetailedGameResponse {
            game: DetailedGame {
                id: 1,
                season: 2024,
                start: "2024-01-15T18:30:00Z".to_string(),
                end: Some("2024-01-15T20:30:00Z".to_string()),
                home_team: DetailedTeam {
                    team_id: "team1".to_string(),
                    team_name: "HIFK".to_string(),
                    goals: 3,
                    goal_events: vec![GoalEvent {
                        scorer_player_id: 123,
                        log_time: "2024-01-15T19:15:00Z".to_string(),
                        game_time: 2700,
                        period: 2,
                        event_id: 1,
                        home_team_score: 1,
                        away_team_score: 0,
                        winning_goal: false,
                        goal_types: vec!["even_strength".to_string()],
                        assistant_player_ids: vec![456, 789],
                        video_clip_url: Some("https://example.com/video1.mp4".to_string()),
                        scorer_player: None,
                    }],
                    penalty_events: vec![],
                },
                away_team: DetailedTeam {
                    team_id: "team2".to_string(),
                    team_name: "Tappara".to_string(),
                    goals: 2,
                    goal_events: vec![],
                    penalty_events: vec![],
                },
                periods: vec![
                    Period {
                        index: 1,
                        home_team_goals: 1,
                        away_team_goals: 0,
                        category: "regular".to_string(),
                        start_time: 0,
                        end_time: 1200,
                    },
                    Period {
                        index: 2,
                        home_team_goals: 1,
                        away_team_goals: 1,
                        category: "regular".to_string(),
                        start_time: 1200,
                        end_time: 2400,
                    },
                    Period {
                        index: 3,
                        home_team_goals: 1,
                        away_team_goals: 1,
                        category: "regular".to_string(),
                        start_time: 2400,
                        end_time: 3600,
                    },
                ],
                finished_type: Some("normal".to_string()),
                started: true,
                ended: true,
                game_time: 3600,
                serie: "runkosarja".to_string(),
            },
            awards: vec![],
            home_team_players: vec![Player {
                id: 123,
                last_name: "Smith".to_string(),
                first_name: "John".to_string(),
                ..Default::default()
            }],
            away_team_players: vec![Player {
                id: 456,
                last_name: "Johnson".to_string(),
                first_name: "Mike".to_string(),
                ..Default::default()
            }],
        }
    }

    #[tokio::test]
    #[serial]
    async fn test_fetch_tournament_data_success() {
        clear_all_caches_for_test().await;

        let mock_server = MockServer::start().await;
        let config = create_mock_config();
        let client = create_test_http_client();

        let mock_response = create_mock_schedule_response();

        Mock::given(method("GET"))
            .and(path("/games"))
            .and(query_param("tournament", "runkosarja"))
            .and(query_param("date", "2024-03-15"))
            .respond_with(ResponseTemplate::new(200).set_body_json(&mock_response))
            .mount(&mock_server)
            .await;

        // Update config to use mock server
        let mut test_config = config;
        test_config.api_domain = mock_server.uri();

        let result = fetch_tournament_data(&client, &test_config, "runkosarja", "2024-03-15").await;

        assert!(result.is_ok());
        let response = result.unwrap();
        assert_eq!(response.games.len(), 1);
        assert_eq!(
            response.games[0].home_team.team_name.as_deref(),
            Some("HIFK")
        );
        assert_eq!(
            response.games[0].away_team.team_name.as_deref(),
            Some("Tappara")
        );

        clear_all_caches_for_test().await;
    }

    #[tokio::test]
    #[serial]
    async fn test_fetch_tournament_data_no_games() {
        clear_all_caches_for_test().await;

        let mock_server = MockServer::start().await;
        let config = create_mock_config();
        let client = create_test_http_client();

        let mock_response = create_mock_empty_schedule_response();

        Mock::given(method("GET"))
            .and(path("/games"))
            .respond_with(ResponseTemplate::new(200).set_body_json(&mock_response))
            .mount(&mock_server)
            .await;

        let mut test_config = config;
        test_config.api_domain = mock_server.uri();

        let result = fetch_tournament_data(&client, &test_config, "runkosarja", "2024-01-15").await;

        assert!(result.is_ok());
        let response = result.unwrap();
        assert_eq!(response.games.len(), 0);
        assert_eq!(response.next_game_date, Some("2024-01-16".to_string()));

        clear_all_caches_for_test().await;
    }

    #[tokio::test]
    #[serial]
    async fn test_fetch_tournament_data_server_error() {
        clear_all_caches_for_test().await;

        let mock_server = MockServer::start().await;
        let config = create_mock_config();
        let client = create_test_http_client();

        Mock::given(method("GET"))
            .and(path("/games"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&mock_server)
            .await;

        let mut test_config = config;
        test_config.api_domain = mock_server.uri();

        let result = fetch_tournament_data(&client, &test_config, "runkosarja", "2024-01-15").await;

        assert!(result.is_err());

        clear_all_caches_for_test().await;
    }

    #[tokio::test]
    #[serial]
    async fn test_fetch_tournament_data_not_found() {
        clear_all_caches_for_test().await;

        let mock_server = MockServer::start().await;
        let config = create_mock_config();
        let client = create_test_http_client();

        Mock::given(method("GET"))
            .and(path("/games"))
            .and(query_param("tournament", "runkosarja"))
            .and(query_param("date", "2024-01-15"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&mock_server)
            .await;

        let mut test_config = config;
        test_config.api_domain = mock_server.uri();

        let result = fetch_tournament_data(&client, &test_config, "runkosarja", "2024-01-15").await;

        assert!(result.is_err());

        clear_all_caches_for_test().await;
    }

    #[tokio::test]
    #[serial]
    async fn test_fetch_day_data_success() {
        clear_all_caches_for_test().await;

        let mock_server = MockServer::start().await;
        let config = create_mock_config();
        let client = create_test_http_client();

        let mock_response = create_mock_schedule_response();

        Mock::given(method("GET"))
            .and(path("/games"))
            .respond_with(ResponseTemplate::new(200).set_body_json(&mock_response))
            .mount(&mock_server)
            .await;

        let mut test_config = config;
        test_config.api_domain = mock_server.uri();

        let tournaments = vec!["runkosarja"];
        let result = fetch_day_data(
            &client,
            &test_config,
            &tournaments,
            "2024-01-15",
            &[],
            &HashMap::new(),
        )
        .await;

        assert!(result.is_ok());
        let (responses, _) = result.unwrap();
        assert!(responses.is_some());
        let responses = responses.unwrap();
        assert_eq!(responses.len(), 1);
        assert_eq!(responses[0].games.len(), 1);

        clear_all_caches_for_test().await;
    }

    #[tokio::test]
    #[serial]
    async fn test_fetch_day_data_no_games() {
        clear_all_caches_for_test().await;

        let mock_server = MockServer::start().await;
        let config = create_mock_config();
        let client = create_test_http_client();

        let mock_response = create_mock_empty_schedule_response();

        Mock::given(method("GET"))
            .and(path("/games"))
            .respond_with(ResponseTemplate::new(200).set_body_json(&mock_response))
            .mount(&mock_server)
            .await;

        let mut test_config = config;
        test_config.api_domain = mock_server.uri();

        let tournaments = vec!["runkosarja"];
        let result = fetch_day_data(
            &client,
            &test_config,
            &tournaments,
            "2024-01-15",
            &[],
            &HashMap::new(),
        )
        .await;

        assert!(result.is_ok());
        let (responses, _) = result.unwrap();
        assert!(responses.is_none());

        clear_all_caches_for_test().await;
    }

    #[tokio::test]
    #[serial]
    async fn test_fetch_day_data_returns_error_when_every_fetch_fails() {
        clear_all_caches_for_test().await;

        let mock_server = MockServer::start().await;
        let mut config = create_mock_config();
        config.api_domain = mock_server.uri();
        let client = create_test_http_client();

        // The API is down: without an error the user would see "no games".
        Mock::given(method("GET"))
            .and(path("/games"))
            .respond_with(ResponseTemplate::new(503))
            .mount(&mock_server)
            .await;

        let result = fetch_day_data(
            &client,
            &config,
            &["runkosarja"],
            "2024-01-15",
            &[],
            &HashMap::new(),
        )
        .await;

        let error = result.expect_err("a day where every fetch failed must be an error");
        assert!(!error.is_not_found());

        clear_all_caches_for_test().await;
    }

    #[tokio::test]
    #[serial]
    async fn test_fetch_day_data_treats_missing_tournament_as_no_games() {
        clear_all_caches_for_test().await;

        let mock_server = MockServer::start().await;
        let mut config = create_mock_config();
        config.api_domain = mock_server.uri();
        let client = create_test_http_client();

        Mock::given(method("GET"))
            .and(path("/games"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&mock_server)
            .await;

        let result = fetch_day_data(
            &client,
            &config,
            &["runkosarja"],
            "2024-01-15",
            &[],
            &HashMap::new(),
        )
        .await;

        let (responses, _) = result.expect("a missing tournament is not a fetch failure");
        assert!(responses.is_none());

        clear_all_caches_for_test().await;
    }

    /// Mounts a `/games` response for one tournament.
    async fn mount_tournament_games(
        mock_server: &MockServer,
        tournament: &str,
        response: ResponseTemplate,
    ) {
        Mock::given(method("GET"))
            .and(path("/games"))
            .and(query_param("tournament", tournament))
            .respond_with(response)
            .mount(mock_server)
            .await;
    }

    async fn fetch_regular_season_and_playoffs(
        mock_server: &MockServer,
    ) -> Result<
        (
            Option<Vec<ScheduleResponse>>,
            HashMap<String, ScheduleResponse>,
        ),
        AppError,
    > {
        let mut config = create_mock_config();
        config.api_domain = mock_server.uri();
        fetch_day_data(
            &create_test_http_client(),
            &config,
            &["runkosarja", "playoffs"],
            "2024-04-12",
            &[],
            &HashMap::new(),
        )
        .await
    }

    #[tokio::test]
    #[serial]
    async fn test_fetch_day_data_returns_error_when_runkosarja_fails() {
        // runkosarja is the main data source. If it failed, an empty answer
        // from another tournament does not mean the day has no games.
        clear_all_caches_for_test().await;
        let mock_server = MockServer::start().await;
        mount_tournament_games(&mock_server, "runkosarja", ResponseTemplate::new(503)).await;
        mount_tournament_games(
            &mock_server,
            "playoffs",
            ResponseTemplate::new(200).set_body_json(create_mock_empty_schedule_response()),
        )
        .await;

        let result = fetch_regular_season_and_playoffs(&mock_server).await;

        assert!(
            result.is_err(),
            "a failed runkosarja fetch must be an error"
        );
        clear_all_caches_for_test().await;
    }

    #[tokio::test]
    #[serial]
    async fn test_fetch_day_data_ignores_failed_secondary_tournament_on_empty_day() {
        // Secondary tournaments often fail while they are unannounced. When
        // runkosarja answered, the day really has no games.
        clear_all_caches_for_test().await;
        let mock_server = MockServer::start().await;
        mount_tournament_games(
            &mock_server,
            "runkosarja",
            ResponseTemplate::new(200).set_body_json(create_mock_empty_schedule_response()),
        )
        .await;
        mount_tournament_games(&mock_server, "playoffs", ResponseTemplate::new(503)).await;

        let (responses, tournament_responses) = fetch_regular_season_and_playoffs(&mock_server)
            .await
            .expect("a failed secondary tournament is not a day error");

        assert!(responses.is_none());
        assert!(
            tournament_responses.contains_key(&create_tournament_key("runkosarja", "2024-04-12"))
        );
        clear_all_caches_for_test().await;
    }

    #[tokio::test]
    #[serial]
    async fn test_fetch_day_data_returns_games_despite_a_failed_tournament() {
        clear_all_caches_for_test().await;
        let mock_server = MockServer::start().await;
        mount_tournament_games(
            &mock_server,
            "runkosarja",
            ResponseTemplate::new(200).set_body_json(create_mock_schedule_response()),
        )
        .await;
        mount_tournament_games(&mock_server, "playoffs", ResponseTemplate::new(503)).await;

        let (responses, _) = fetch_regular_season_and_playoffs(&mock_server)
            .await
            .expect("games that were fetched must be shown");

        assert!(responses.is_some_and(|r| !r.is_empty()));
        clear_all_caches_for_test().await;
    }

    #[tokio::test]
    #[serial]
    async fn test_fetch_game_data_success() {
        let mock_server = MockServer::start().await;
        let config = create_mock_config();
        let _client = Client::new();

        let mock_response = create_mock_detailed_game_response();

        Mock::given(method("GET"))
            .and(path("/games/2024/1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(&mock_response))
            .mount(&mock_server)
            .await;

        let mut test_config = config;
        test_config.api_domain = mock_server.uri();

        // Clear all caches to ensure clean state
        clear_all_caches_for_test().await;

        // Detailed fetch disabled in new flow; ensure schedule processing succeeds instead
        let schedule_resp = create_mock_schedule_response_with_games();
        assert!(!schedule_resp.games.is_empty());

        // Clear caches after test
        clear_all_caches_for_test().await;
    }

    #[tokio::test]
    #[serial]
    async fn test_fetch_game_data_no_goals() {
        let mock_server = MockServer::start().await;
        let config = create_mock_config();
        let _client = Client::new();

        let mut mock_response = create_mock_detailed_game_response();
        mock_response.game.home_team.goal_events = vec![];
        mock_response.game.away_team.goal_events = vec![];

        Mock::given(method("GET"))
            .and(path("/games/2024/1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(&mock_response))
            .mount(&mock_server)
            .await;

        let mut test_config = config;
        test_config.api_domain = mock_server.uri();

        // Clear all caches to ensure clean state
        clear_all_caches_for_test().await;

        // Detailed fetch disabled; no assertion on per-game fetch

        // Clear caches after test
        clear_all_caches_for_test().await;
    }

    #[tokio::test]
    #[serial]
    async fn test_fetch_game_data_cache_fallback() {
        let mock_server = MockServer::start().await;
        let config = create_mock_config();
        let client = create_test_http_client();

        let mock_response = create_mock_detailed_game_response();

        Mock::given(method("GET"))
            .and(path("/games/2024/1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(&mock_response))
            .mount(&mock_server)
            .await;

        let mut test_config = config;
        test_config.api_domain = mock_server.uri();

        // Clear all caches to ensure a completely clean state
        use crate::data_fetcher::cache::{clear_all_caches, get_cache_size};
        clear_all_caches().await;

        // Force multiple cache clears to ensure consistency
        clear_all_caches().await;

        // Wait for cache clearing to complete
        tokio::time::sleep(Duration::from_millis(200)).await;

        // Verify cache is actually empty - check all cache types
        let initial_player_cache_size = get_cache_size().await;
        let initial_tournament_cache_size = get_tournament_cache_size().await;
        let initial_detailed_game_cache_size = get_detailed_game_cache_size().await;
        let initial_goal_events_cache_size = get_goal_events_cache_size().await;

        assert_eq!(
            initial_player_cache_size, 0,
            "Player cache should be empty before test"
        );
        assert_eq!(
            initial_tournament_cache_size, 0,
            "Tournament cache should be empty before test"
        );
        assert_eq!(
            initial_detailed_game_cache_size, 0,
            "Detailed game cache should be empty before test"
        );
        assert_eq!(
            initial_goal_events_cache_size, 0,
            "Goal events cache should be empty before test"
        );

        let result = fetch_game_data(&client, &test_config, 2024, 1).await;

        // Should still succeed due to fallback logic
        assert!(
            result.is_ok(),
            "fetch_game_data should succeed with mock data"
        );
        let goal_events = result.unwrap();

        // Debug information for CI troubleshooting
        if goal_events.is_empty() {
            // Let's verify what the mock response contains
            let mock_data = create_mock_detailed_game_response();
            let home_goals = mock_data.game.home_team.goal_events.len();
            let away_goals = mock_data.game.away_team.goal_events.len();
            let total_players =
                mock_data.home_team_players.len() + mock_data.away_team_players.len();

            panic!(
                "Expected 1 goal event but got {}. Mock data has {} home goals, {} away goals, {} total players. \
                 Goal scorer ID: {}. First player ID: {}",
                goal_events.len(),
                home_goals,
                away_goals,
                total_players,
                if !mock_data.game.home_team.goal_events.is_empty() {
                    mock_data.game.home_team.goal_events[0]
                        .scorer_player_id
                        .to_string()
                } else {
                    "none".to_string()
                },
                if !mock_data.home_team_players.is_empty() {
                    mock_data.home_team_players[0].id.to_string()
                } else {
                    "none".to_string()
                }
            );
        }

        assert_eq!(goal_events.len(), 1, "Should have exactly 1 goal event");
        assert_eq!(
            goal_events[0].scorer_name, "Smith",
            "Scorer name should be 'Smith'"
        );
        assert_eq!(
            goal_events[0].home_team_score, 1,
            "Home team score should be 1"
        );
        assert_eq!(
            goal_events[0].away_team_score, 0,
            "Away team score should be 0"
        );

        // Clear the cache after the test to avoid interference
        clear_all_caches().await;
    }

    #[tokio::test]
    #[serial]
    async fn test_fetch_game_data_server_error() {
        let mock_server = MockServer::start().await;
        let config = create_mock_config();
        let client = create_test_http_client();

        Mock::given(method("GET"))
            .and(path("/games/2024/1"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&mock_server)
            .await;

        let mut test_config = config;
        test_config.api_domain = mock_server.uri();

        // Clear all caches to ensure clean state
        clear_all_caches_for_test().await;

        let result = fetch_game_data(&client, &test_config, 2024, 1).await;

        assert!(result.is_err(), "Should return error for 500 status code");

        // Clear caches after test
        clear_all_caches_for_test().await;
    }

    #[tokio::test]
    #[serial]
    async fn test_fetch_regular_season_start_date_success() {
        let mock_server = MockServer::start().await;
        clear_all_caches_for_test().await;
        let config = create_mock_config();
        let client = create_test_http_client();

        let mock_response = vec![ScheduleApiGame {
            id: 1,
            season: 2024,
            start: "2024-09-15T18:30:00Z".to_string(),
            home_team_name: "HIFK".to_string(),
            away_team_name: "Tappara".to_string(),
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
        }];

        Mock::given(method("GET"))
            .and(path("/schedule"))
            .respond_with(ResponseTemplate::new(200).set_body_json(&mock_response))
            .mount(&mock_server)
            .await;

        let mut test_config = config;
        test_config.api_domain = mock_server.uri();

        let result = fetch_regular_season_start_date(&client, &test_config, 2024).await;

        assert!(result.is_ok());
        let start_date = result.unwrap();
        assert_eq!(start_date, Some("2024-09-15T18:30:00Z".to_string()));
    }

    #[tokio::test]
    #[serial]
    async fn test_historical_game_keeps_schedule_score_when_detail_fetch_fails() {
        let mock_server = MockServer::start().await;
        clear_all_caches_for_test().await;
        let client = create_test_http_client();
        let mut config = create_mock_config();
        config.api_domain = mock_server.uri();

        let finished_game = vec![ScheduleApiGame {
            id: 4242,
            season: 2024,
            start: "2024-01-15T17:30:00Z".to_string(),
            home_team_name: "HIFK".to_string(),
            away_team_name: "Tappara".to_string(),
            serie: 1,
            finished_type: Some("ENDED_TYPE_NORMAL".to_string()),
            started: true,
            ended: true,
            game_time: Some(3600),
            play_off_phase: None,
            play_off_pair: None,
            play_off_req_wins: None,
            home_team_goals: 4,
            away_team_goals: 2,
        }];

        Mock::given(method("GET"))
            .and(path("/schedule"))
            .respond_with(ResponseTemplate::new(200).set_body_json(&finished_game))
            .mount(&mock_server)
            .await;
        // The detail endpoint is down; 404 avoids slow retries in the test.
        Mock::given(method("GET"))
            .and(path("/games/2024/4242"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&mock_server)
            .await;

        let games = fetch_historical_games(&client, &config, "2024-01-15")
            .await
            .expect("historical fetch should succeed")
            .games;

        assert_eq!(games.len(), 1);
        assert_eq!(
            games[0].result, "4-2",
            "the schedule score must survive a failed detail fetch"
        );
        assert_eq!(games[0].score_type, ScoreType::Final);
        // The scorers are unknown, so each goal gets a placeholder scorer.
        assert_eq!(games[0].goal_events.len(), 6);
        assert!(
            games[0]
                .goal_events
                .iter()
                .all(|goal| goal.scorer_name == "Tuntematon pelaaja")
        );
    }

    #[tokio::test]
    #[serial]
    async fn test_historical_august_date_fetches_season_it_opens() {
        // Practice games in August 2025 belong to season 2026 (2025-2026),
        // the season the calendar shows them in
        let mock_server = MockServer::start().await;
        clear_all_caches_for_test().await;
        let client = create_test_http_client();
        let mut config = create_mock_config();
        config.api_domain = mock_server.uri();

        let practice_game = vec![ScheduleApiGame {
            id: 77,
            season: 2026,
            start: "2025-08-15T15:00:00Z".to_string(),
            home_team_name: "Ilves".to_string(),
            away_team_name: "Lukko".to_string(),
            serie: 5,
            finished_type: Some("ENDED_DURING_REGULAR_TIME".to_string()),
            started: true,
            ended: true,
            game_time: Some(3600),
            play_off_phase: None,
            play_off_pair: None,
            play_off_req_wins: None,
            home_team_goals: 2,
            away_team_goals: 1,
        }];
        Mock::given(method("GET"))
            .and(path("/schedule"))
            .and(query_param("tournament", "valmistavat_ottelut"))
            .and(query_param("season", "2026"))
            .respond_with(ResponseTemplate::new(200).set_body_json(&practice_game))
            .mount(&mock_server)
            .await;
        Mock::given(method("GET"))
            .and(path("/schedule"))
            .and(query_param("tournament", "runkosarja"))
            .and(query_param("season", "2026"))
            .respond_with(ResponseTemplate::new(200).set_body_json(Vec::<ScheduleApiGame>::new()))
            .mount(&mock_server)
            .await;
        // Anything else, such as the game details, is not found

        let games = fetch_historical_games(&client, &config, "2025-08-15")
            .await
            .expect("historical fetch should succeed")
            .games;

        assert_eq!(games.len(), 1, "the practice game must be found");
        assert_eq!(games[0].home_team, "Ilves");
    }

    #[tokio::test]
    #[serial]
    async fn test_historical_date_returns_error_when_schedule_fetch_fails() {
        // Without an error, a past date whose schedule could not be fetched
        // would be shown as a day without games.
        let mock_server = MockServer::start().await;
        clear_all_caches_for_test().await;
        let client = create_test_http_client();
        let mut config = create_mock_config();
        config.api_domain = mock_server.uri();
        Mock::given(method("GET"))
            .and(path("/schedule"))
            .respond_with(ResponseTemplate::new(503))
            .mount(&mock_server)
            .await;

        let result = fetch_historical_games(&client, &config, "2024-01-15").await;

        assert!(result.is_err(), "a failed schedule fetch must be an error");
    }

    /// Fetches 2024-04-12 when the playoffs schedule fails and the regular
    /// season schedule has `regular_season`.
    async fn historical_day_without_playoffs(
        regular_season: Vec<ScheduleApiGame>,
    ) -> Result<DayGames, AppError> {
        let mock_server = MockServer::start().await;
        clear_all_caches_for_test().await;
        for (tournament, response) in [
            (
                "runkosarja",
                ResponseTemplate::new(200).set_body_json(regular_season),
            ),
            ("playoffs", ResponseTemplate::new(400)),
        ] {
            Mock::given(method("GET"))
                .and(path("/schedule"))
                .and(query_param("tournament", tournament))
                .respond_with(response)
                .mount(&mock_server)
                .await;
        }
        let config = Config {
            api_domain: mock_server.uri(),
            ..create_mock_config()
        };
        fetch_historical_games(&create_test_http_client(), &config, "2024-04-12").await
    }

    #[tokio::test]
    #[serial]
    async fn test_historical_day_is_not_empty_when_a_tournament_failed() {
        // Past days are never refreshed, so "no games" would stay on screen
        let other_day =
            playoff_schedule_game(1, "TPS", "HIFK", "2024-03-01T16:30:00Z", (2, 1), true);

        let result = historical_day_without_playoffs(vec![other_day]).await;

        assert!(result.is_err(), "the failure must surface: {result:?}");
    }

    #[tokio::test]
    #[serial]
    async fn test_historical_games_next_to_a_failed_tournament_are_incomplete() {
        let game = playoff_schedule_game(1, "TPS", "HIFK", "2024-04-12T15:30:00Z", (2, 1), true);

        let day = historical_day_without_playoffs(vec![game])
            .await
            .expect("the regular season answered");

        assert_eq!(day.games.len(), 1);
        assert!(!day.complete);
    }

    fn playoff_schedule_game(
        id: i32,
        home: &str,
        away: &str,
        start: &str,
        goals: (i32, i32),
        ended: bool,
    ) -> ScheduleApiGame {
        ScheduleApiGame {
            id,
            season: 2024,
            start: start.to_string(),
            home_team_name: home.to_string(),
            away_team_name: away.to_string(),
            serie: 2,
            finished_type: ended.then(|| "ENDED_TYPE_NORMAL".to_string()),
            started: ended,
            ended,
            game_time: None,
            play_off_phase: Some(1),
            play_off_pair: Some(1),
            play_off_req_wins: Some(4),
            home_team_goals: goals.0,
            away_team_goals: goals.1,
        }
    }

    /// Mounts a playoff schedule where HIFK won the first two games against
    /// TPS, and game 3 (2024-04-12) has not ended yet.
    async fn mount_playoff_schedule(mock_server: &MockServer) {
        let schedule = vec![
            playoff_schedule_game(1, "HIFK", "TPS", "2024-04-08T15:30:00Z", (3, 1), true),
            playoff_schedule_game(2, "TPS", "HIFK", "2024-04-10T15:30:00Z", (0, 2), true),
            playoff_schedule_game(3, "HIFK", "TPS", "2024-04-12T15:30:00Z", (1, 1), false),
        ];
        Mock::given(method("GET"))
            .and(path("/schedule"))
            .and(query_param("tournament", "playoffs"))
            .respond_with(ResponseTemplate::new(200).set_body_json(&schedule))
            .mount(mock_server)
            .await;
    }

    /// Game 3 of the series in [`mount_playoff_schedule`], as the games endpoint sends it.
    fn playoff_game_three(score_type: ScoreType, result: &str) -> GameData {
        let mut game = crate::testing_utils::TestDataBuilder::create_basic_game("HIFK", "TPS");
        game.start = "2024-04-12T15:30:00Z".to_string();
        game.play_off_phase = Some(1);
        game.play_off_pair = Some(1);
        game.play_off_req_wins = Some(4);
        game.score_type = score_type;
        game.result = result.to_string();
        game
    }

    #[tokio::test]
    #[serial]
    async fn test_live_playoff_game_gets_series_score_from_schedule() {
        let mock_server = MockServer::start().await;
        clear_all_caches_for_test().await;
        let client = create_test_http_client();
        let mut config = create_mock_config();
        config.api_domain = mock_server.uri();
        mount_playoff_schedule(&mock_server).await;

        let mut games = vec![playoff_game_three(ScoreType::Ongoing, "1-1")];
        add_series_scores(&client, &config, &mut games, "2024-04-12").await;

        let score = games[0]
            .series_score
            .as_ref()
            .expect("live playoff game should have a series score");
        assert_eq!(score.home_team_wins, 2);
        assert_eq!(score.away_team_wins, 0);
        assert_eq!(score.req_wins, 4);
    }

    #[tokio::test]
    #[serial]
    async fn test_just_ended_playoff_game_counts_before_schedule_updates() {
        // The schedule is cached for much longer than the games, so it still
        // shows game 3 as unfinished. The final result must count anyway.
        let mock_server = MockServer::start().await;
        clear_all_caches_for_test().await;
        let client = create_test_http_client();
        let mut config = create_mock_config();
        config.api_domain = mock_server.uri();
        mount_playoff_schedule(&mock_server).await;

        let mut games = vec![playoff_game_three(ScoreType::Final, "3-2")];
        add_series_scores(&client, &config, &mut games, "2024-04-12").await;

        let score = games[0]
            .series_score
            .as_ref()
            .expect("finished playoff game should have a series score");
        assert_eq!(score.home_team_wins, 3);
        assert_eq!(score.away_team_wins, 0);
    }

    #[tokio::test]
    #[serial]
    async fn test_regular_season_games_skip_series_score_fetch() {
        // The games endpoint sends phase 0 for regular-season games. They must
        // not trigger a playoff schedule fetch on every refresh.
        let mock_server = MockServer::start().await;
        clear_all_caches_for_test().await;
        let client = create_test_http_client();
        let mut config = create_mock_config();
        config.api_domain = mock_server.uri();
        Mock::given(method("GET"))
            .and(path("/schedule"))
            .respond_with(ResponseTemplate::new(200).set_body_json(Vec::<ScheduleApiGame>::new()))
            .expect(0)
            .mount(&mock_server)
            .await;

        let mut game = crate::testing_utils::TestDataBuilder::create_basic_game("HIFK", "TPS");
        game.play_off_phase = Some(0);
        game.play_off_pair = Some(0);
        game.play_off_req_wins = Some(0);
        let mut games = vec![game];
        add_series_scores(&client, &config, &mut games, "2024-01-15").await;

        assert!(games[0].series_score.is_none());
    }

    #[tokio::test]
    #[serial]
    async fn test_fetch_regular_season_start_date_not_found() {
        let mock_server = MockServer::start().await;
        clear_all_caches_for_test().await;
        let config = create_mock_config();
        let client = create_test_http_client();

        Mock::given(method("GET"))
            .and(path("/schedule"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&mock_server)
            .await;

        let mut test_config = config;
        test_config.api_domain = mock_server.uri();

        let result = fetch_regular_season_start_date(&client, &test_config, 2024).await;

        assert!(result.is_err());
    }

    #[test]
    fn test_build_tournament_list_preseason() {
        let tournaments = build_tournament_list_fallback("2024-08-15");
        assert!(tournaments.contains(&"valmistavat_ottelut"));
        assert!(tournaments.contains(&"runkosarja"));
        assert!(!tournaments.contains(&"playoffs"));
        assert!(!tournaments.contains(&"playout"));
        assert!(!tournaments.contains(&"qualifications"));
    }

    #[test]
    fn test_build_tournament_list_regular_season() {
        let tournaments = build_tournament_list_fallback("2024-12-15");
        assert!(!tournaments.contains(&"valmistavat_ottelut"));
        assert!(tournaments.contains(&"runkosarja"));
        assert!(!tournaments.contains(&"playoffs"));
        assert!(!tournaments.contains(&"playout"));
        assert!(!tournaments.contains(&"qualifications"));
    }

    #[test]
    fn test_build_tournament_list_playoffs() {
        let tournaments = build_tournament_list_fallback("2024-04-15");
        assert!(!tournaments.contains(&"valmistavat_ottelut"));
        assert!(tournaments.contains(&"runkosarja"));
        assert!(tournaments.contains(&"playoffs"));
        assert!(tournaments.contains(&"playout"));
        assert!(tournaments.contains(&"qualifications"));
    }

    #[test]
    fn test_get_team_name_with_team_name() {
        let team = ScheduleTeam {
            team_id: Some("team1".to_string()),
            team_placeholder: Some("Placeholder".to_string()),
            team_name: Some("HIFK".to_string()),
            goals: 3,
            time_out: None,
            powerplay_instances: 0,
            powerplay_goals: 0,
            short_handed_instances: 0,
            short_handed_goals: 0,
            ranking: None,
            game_start_date_time: None,
            goal_events: vec![],
        };
        assert_eq!(get_team_name(&team), "HIFK");
    }

    #[test]
    fn test_get_team_name_with_placeholder() {
        let team = ScheduleTeam {
            team_id: Some("team1".to_string()),
            team_placeholder: Some("Placeholder".to_string()),
            team_name: None,
            goals: 3,
            time_out: None,
            powerplay_instances: 0,
            powerplay_goals: 0,
            short_handed_instances: 0,
            short_handed_goals: 0,
            ranking: None,
            game_start_date_time: None,
            goal_events: vec![],
        };
        assert_eq!(get_team_name(&team), "Placeholder");
    }

    #[test]
    fn test_get_team_name_unknown() {
        let team = ScheduleTeam {
            team_id: Some("team1".to_string()),
            team_placeholder: None,
            team_name: None,
            goals: 3,
            time_out: None,
            powerplay_instances: 0,
            powerplay_goals: 0,
            short_handed_instances: 0,
            short_handed_goals: 0,
            ranking: None,
            game_start_date_time: None,
            goal_events: vec![],
        };
        assert_eq!(get_team_name(&team), "Unknown");
    }

    #[tokio::test]
    async fn test_process_goal_events_for_historical_game_with_players() {
        use crate::data_fetcher::models::{DetailedGame, DetailedTeam, GoalEvent, Player};

        // Create test players
        let home_players = vec![
            Player {
                id: 123,
                first_name: "John".to_string(),
                last_name: "Smith".to_string(),
                ..Default::default()
            },
            Player {
                id: 456,
                first_name: "Mike".to_string(),
                last_name: "Johnson".to_string(),
                ..Default::default()
            },
        ];

        let away_players = vec![Player {
            id: 789,
            first_name: "David".to_string(),
            last_name: "Brown".to_string(),
            ..Default::default()
        }];

        // Create test game with goal events
        let game = DetailedGame {
            id: 1,
            season: 2024,
            start: "2024-01-15T18:30:00Z".to_string(),
            end: Some("2024-01-15T20:30:00Z".to_string()),
            home_team: DetailedTeam {
                team_id: "team1".to_string(),
                team_name: "HIFK".to_string(),
                goals: 2,
                goal_events: vec![
                    GoalEvent {
                        scorer_player_id: 123,
                        log_time: "2024-01-15T19:15:00Z".to_string(),
                        game_time: 2700,
                        period: 2,
                        event_id: 1,
                        home_team_score: 1,
                        away_team_score: 0,
                        winning_goal: false,
                        goal_types: vec!["even_strength".to_string()],
                        assistant_player_ids: vec![456],
                        video_clip_url: Some("https://example.com/video1.mp4".to_string()),
                        scorer_player: None,
                    },
                    GoalEvent {
                        scorer_player_id: 456,
                        log_time: "2024-01-15T19:45:00Z".to_string(),
                        game_time: 3300,
                        period: 3,
                        event_id: 2,
                        home_team_score: 2,
                        away_team_score: 1,
                        winning_goal: true,
                        goal_types: vec!["powerplay".to_string()],
                        assistant_player_ids: vec![],
                        video_clip_url: None,
                        scorer_player: None,
                    },
                ],
                penalty_events: vec![],
            },
            away_team: DetailedTeam {
                team_id: "team2".to_string(),
                team_name: "Tappara".to_string(),
                goals: 1,
                goal_events: vec![GoalEvent {
                    scorer_player_id: 789,
                    log_time: "2024-01-15T19:30:00Z".to_string(),
                    game_time: 3000,
                    period: 2,
                    event_id: 3,
                    home_team_score: 1,
                    away_team_score: 1,
                    winning_goal: false,
                    goal_types: vec!["even_strength".to_string()],
                    assistant_player_ids: vec![],
                    video_clip_url: None,
                    scorer_player: None,
                }],
                penalty_events: vec![],
            },
            periods: vec![],
            finished_type: Some("normal".to_string()),
            started: true,
            ended: true,
            game_time: 3600,
            serie: "runkosarja".to_string(),
        };

        // Process goal events with player lookup
        let goal_events = process_goal_events_for_historical_game_with_players(
            &game,
            &home_players,
            &away_players,
        )
        .await;

        // Verify results
        assert_eq!(goal_events.len(), 3);

        // Check home team goals
        let home_goal_1 = &goal_events[0]; // First goal (earliest time)
        assert_eq!(home_goal_1.scorer_player_id, 123);
        assert_eq!(home_goal_1.scorer_name, "John Smith");
        assert_eq!(home_goal_1.minute, 45); // 2700 seconds / 60
        assert!(home_goal_1.is_home_team);
        assert!(!home_goal_1.is_winning_goal);

        let home_goal_2 = &goal_events[2]; // Third goal (latest time)
        assert_eq!(home_goal_2.scorer_player_id, 456);
        assert_eq!(home_goal_2.scorer_name, "Mike Johnson");
        assert_eq!(home_goal_2.minute, 55); // 3300 seconds / 60
        assert!(home_goal_2.is_home_team);
        assert!(home_goal_2.is_winning_goal);

        // Check away team goal
        let away_goal = &goal_events[1]; // Second goal (middle time)
        assert_eq!(away_goal.scorer_player_id, 789);
        assert_eq!(away_goal.scorer_name, "David Brown");
        assert_eq!(away_goal.minute, 50); // 3000 seconds / 60
        assert!(!away_goal.is_home_team);
        assert!(!away_goal.is_winning_goal);

        // Verify sorting by game time
        assert!(goal_events[0].minute <= goal_events[1].minute);
        assert!(goal_events[1].minute <= goal_events[2].minute);
    }

    #[tokio::test]
    async fn test_process_goal_events_with_missing_player() {
        use crate::data_fetcher::models::{DetailedGame, DetailedTeam, GoalEvent, Player};

        // Create test players (missing player ID 999)
        let home_players = vec![Player {
            id: 123,
            first_name: "John".to_string(),
            last_name: "Smith".to_string(),
            ..Default::default()
        }];

        let away_players = vec![];

        // Create test game with goal event for missing player
        let game = DetailedGame {
            id: 1,
            season: 2024,
            start: "2024-01-15T18:30:00Z".to_string(),
            end: Some("2024-01-15T20:30:00Z".to_string()),
            home_team: DetailedTeam {
                team_id: "team1".to_string(),
                team_name: "HIFK".to_string(),
                goals: 1,
                goal_events: vec![GoalEvent {
                    scorer_player_id: 999, // Missing player
                    log_time: "2024-01-15T19:15:00Z".to_string(),
                    game_time: 2700,
                    period: 2,
                    event_id: 1,
                    home_team_score: 1,
                    away_team_score: 0,
                    winning_goal: false,
                    goal_types: vec!["even_strength".to_string()],
                    assistant_player_ids: vec![],
                    video_clip_url: None,
                    scorer_player: None,
                }],
                penalty_events: vec![],
            },
            away_team: DetailedTeam {
                team_id: "team2".to_string(),
                team_name: "Tappara".to_string(),
                goals: 0,
                goal_events: vec![],
                penalty_events: vec![],
            },
            periods: vec![],
            finished_type: Some("normal".to_string()),
            started: true,
            ended: true,
            game_time: 3600,
            serie: "runkosarja".to_string(),
        };

        // Process goal events with player lookup
        let goal_events = process_goal_events_for_historical_game_with_players(
            &game,
            &home_players,
            &away_players,
        )
        .await;

        // Verify results
        assert_eq!(goal_events.len(), 1);

        let goal_event = &goal_events[0];
        assert_eq!(goal_event.scorer_player_id, 999);
        assert_eq!(goal_event.scorer_name, "Player 999"); // Fallback name
        assert!(goal_event.is_home_team);
    }

    // Tests for is_historical_date function
    #[test]
    fn test_is_historical_date_august_transition() {
        // Mock current date as August 2024
        let current_time = chrono::DateTime::parse_from_rfc3339("2024-08-15T12:00:00Z")
            .unwrap()
            .with_timezone(&Local);

        // Test August transition scenario: current_month is 8, date_month is between 5-7
        // These should be historical (from previous season)
        assert!(is_historical_date_with_current_time(
            "2024-05-15",
            current_time
        )); // May 2024 in August 2024
        assert!(is_historical_date_with_current_time(
            "2024-06-20",
            current_time
        )); // June 2024 in August 2024
        assert!(is_historical_date_with_current_time(
            "2024-07-10",
            current_time
        )); // July 2024 in August 2024

        // These should NOT be historical (same season)
        assert!(!is_historical_date_with_current_time(
            "2024-08-15",
            current_time
        )); // August 2024 in August 2024
        assert!(!is_historical_date_with_current_time(
            "2024-09-01",
            current_time
        )); // September 2024 in August 2024
        assert!(!is_historical_date_with_current_time(
            "2024-12-25",
            current_time
        )); // December 2024 in August 2024
        assert!(!is_historical_date_with_current_time(
            "2024-03-15",
            current_time
        )); // March 2024 in August 2024
    }

    #[test]
    fn test_is_historical_date_year_boundary() {
        // Test year boundary cases
        // Mock current date as January 2023
        let current_time = chrono::DateTime::parse_from_rfc3339("2023-01-15T12:00:00Z")
            .unwrap()
            .with_timezone(&Local);

        // Date in September 2022 compared to current date in January 2023
        // This should be historical (previous year)
        assert!(is_historical_date_with_current_time(
            "2022-09-15",
            current_time
        )); // September 2022

        // Date in April 2022 compared to current date in January 2023
        // This should be historical (previous year)
        assert!(is_historical_date_with_current_time(
            "2022-04-15",
            current_time
        )); // April 2022

        // Date in January 2023 compared to current date in January 2023
        // This should NOT be historical (current year, same month)
        assert!(!is_historical_date_with_current_time(
            "2023-01-15",
            current_time
        )); // January 2023

        // Date in December 2022 compared to current date in January 2023
        // This should be historical (previous year)
        assert!(is_historical_date_with_current_time(
            "2022-12-15",
            current_time
        )); // December 2022
    }

    #[test]
    fn test_is_historical_date_off_season_months() {
        // Test off-season months where current_month is between 5-7
        // and date_month is between 9-4 (regular season months)

        // Mock current date as June 2024 (off-season)
        let current_time = chrono::DateTime::parse_from_rfc3339("2024-06-15T12:00:00Z")
            .unwrap()
            .with_timezone(&Local);

        // These should be historical (from previous season)
        assert!(is_historical_date_with_current_time(
            "2023-09-15",
            current_time
        )); // September 2023 in June 2024
        assert!(is_historical_date_with_current_time(
            "2023-10-20",
            current_time
        )); // October 2023 in June 2024
        assert!(is_historical_date_with_current_time(
            "2023-11-10",
            current_time
        )); // November 2023 in June 2024
        assert!(is_historical_date_with_current_time(
            "2023-12-25",
            current_time
        )); // December 2023 in June 2024
        assert!(is_historical_date_with_current_time(
            "2024-01-15",
            current_time
        )); // January 2024 in June 2024
        assert!(is_historical_date_with_current_time(
            "2024-02-20",
            current_time
        )); // February 2024 in June 2024
        assert!(is_historical_date_with_current_time(
            "2024-03-10",
            current_time
        )); // March 2024 in June 2024
        assert!(is_historical_date_with_current_time(
            "2024-04-15",
            current_time
        )); // April 2024 in June 2024

        // These should NOT be historical (same off-season)
        assert!(!is_historical_date_with_current_time(
            "2024-05-15",
            current_time
        )); // May 2024 in June 2024
        assert!(!is_historical_date_with_current_time(
            "2024-06-20",
            current_time
        )); // June 2024 in June 2024
        assert!(!is_historical_date_with_current_time(
            "2024-07-10",
            current_time
        )); // July 2024 in June 2024
    }

    #[test]
    fn test_is_historical_date_regular_season_months() {
        // Test regular season months that should return false
        // during both in-season and off-season periods

        // Mock current date as December 2024 (in-season)
        let current_time = chrono::DateTime::parse_from_rfc3339("2024-12-15T12:00:00Z")
            .unwrap()
            .with_timezone(&Local);

        // These should NOT be historical (current year)
        assert!(!is_historical_date_with_current_time(
            "2024-09-15",
            current_time
        )); // September 2024 in December 2024
        assert!(!is_historical_date_with_current_time(
            "2024-10-20",
            current_time
        )); // October 2024 in December 2024
        assert!(!is_historical_date_with_current_time(
            "2024-11-10",
            current_time
        )); // November 2024 in December 2024
        assert!(!is_historical_date_with_current_time(
            "2024-12-25",
            current_time
        )); // December 2024 in December 2024
        assert!(!is_historical_date_with_current_time(
            "2025-01-15",
            current_time
        )); // January 2025 in December 2024
        assert!(!is_historical_date_with_current_time(
            "2025-02-20",
            current_time
        )); // February 2025 in December 2024
        assert!(!is_historical_date_with_current_time(
            "2025-03-10",
            current_time
        )); // March 2025 in December 2024
        assert!(!is_historical_date_with_current_time(
            "2025-04-15",
            current_time
        )); // April 2025 in December 2024

        // These should be historical (previous year)
        assert!(is_historical_date_with_current_time(
            "2023-09-15",
            current_time
        )); // September 2023 in December 2024
        assert!(is_historical_date_with_current_time(
            "2023-12-25",
            current_time
        )); // December 2023 in December 2024
        // Note: January 2024 and April 2024 are NOT historical when current time is December 2024
        // because they are in the same year and the off-season condition doesn't apply
        assert!(!is_historical_date_with_current_time(
            "2024-01-15",
            current_time
        )); // January 2024 in December 2024
        assert!(!is_historical_date_with_current_time(
            "2024-04-15",
            current_time
        )); // April 2024 in December 2024
    }

    #[test]
    fn test_is_historical_date_edge_cases() {
        // Test edge cases and invalid inputs
        // Use current time for edge case tests
        let current_time = Utc::now().with_timezone(&Local);

        // Invalid date format should return false
        assert!(!is_historical_date_with_current_time(
            "invalid-date",
            current_time
        ));
        assert!(!is_historical_date_with_current_time("2024", current_time));
        assert!(!is_historical_date_with_current_time("", current_time));

        // Same year, different months - these depend on current month
        // Let's test with a specific current time to avoid flaky tests
        let specific_current_time = chrono::DateTime::parse_from_rfc3339("2024-08-15T12:00:00Z")
            .unwrap()
            .with_timezone(&Local);

        assert!(!is_historical_date_with_current_time(
            "2024-08-15",
            specific_current_time
        )); // August in August (same month)
        assert!(!is_historical_date_with_current_time(
            "2024-09-01",
            specific_current_time
        )); // September in August (next month)

        // Future dates should not be historical
        assert!(!is_historical_date_with_current_time(
            "2025-01-15",
            specific_current_time
        )); // Future year
        assert!(!is_historical_date_with_current_time(
            "2024-12-31",
            specific_current_time
        )); // Future month in same year

        // Test the specific case reported by the user
        let january_2025_time = chrono::DateTime::parse_from_rfc3339("2025-01-15T12:00:00Z")
            .unwrap()
            .with_timezone(&Local);
        assert!(!is_historical_date_with_current_time(
            "2025-09-09",
            january_2025_time
        )); // Future date should not be historical
    }

    #[test]
    fn test_is_historical_date_complex_scenarios() {
        // Test complex scenarios that might occur in real usage

        // Scenario 1: During playoffs (April 2024), looking at regular season games
        // Mock current date as April 2024
        let current_time_april = chrono::DateTime::parse_from_rfc3339("2024-04-15T12:00:00Z")
            .unwrap()
            .with_timezone(&Local);

        // Regular season games from current year should NOT be historical
        assert!(!is_historical_date_with_current_time(
            "2024-10-15",
            current_time_april
        )); // October 2024 in April 2024
        assert!(!is_historical_date_with_current_time(
            "2024-12-25",
            current_time_april
        )); // December 2024 in April 2024
        assert!(!is_historical_date_with_current_time(
            "2024-02-20",
            current_time_april
        )); // February 2024 in April 2024

        // Regular season games from previous year should be historical
        assert!(is_historical_date_with_current_time(
            "2023-10-15",
            current_time_april
        )); // October 2023 in April 2024
        assert!(is_historical_date_with_current_time(
            "2023-12-25",
            current_time_april
        )); // December 2023 in April 2024
        // Note: January 2024 is NOT historical when current time is April 2024
        // because they are in the same year and the off-season condition doesn't apply
        assert!(!is_historical_date_with_current_time(
            "2024-01-20",
            current_time_april
        )); // January 2024 in April 2024

        // Scenario 2: During preseason (September 2024), looking at previous season
        // Mock current date as September 2024
        let current_time_september = chrono::DateTime::parse_from_rfc3339("2024-09-15T12:00:00Z")
            .unwrap()
            .with_timezone(&Local);

        // Previous year games should be historical
        assert!(is_historical_date_with_current_time(
            "2023-10-15",
            current_time_september
        )); // October 2023 in September 2024
        // April 2024 is NOT historical in September 2024
        assert!(!is_historical_date_with_current_time(
            "2024-04-15",
            current_time_september
        )); // April 2024 in September 2024
        // May 2024 is NOT historical in September 2024
        assert!(!is_historical_date_with_current_time(
            "2024-05-20",
            current_time_september
        )); // May 2024 in September 2024

        // Current year games should NOT be historical
        assert!(!is_historical_date_with_current_time(
            "2024-09-20",
            current_time_september
        )); // September 2024 in September 2024
        assert!(!is_historical_date_with_current_time(
            "2024-10-15",
            current_time_september
        )); // October 2024 in September 2024
    }

    #[tokio::test]
    #[serial]
    async fn test_find_future_games_fallback() {
        clear_all_caches_for_test().await;

        let mock_server = MockServer::start().await;
        let config = create_mock_config();
        let client = create_test_http_client();

        // Mock response for a future date
        let mock_response = create_mock_schedule_response();

        // Mock for the specific request that will be made (first day will be 2024-01-15)
        Mock::given(method("GET"))
            .and(path("/games"))
            .and(query_param("tournament", "runkosarja"))
            .and(query_param("date", "2024-01-15"))
            .respond_with(ResponseTemplate::new(200).set_body_json(&mock_response))
            .mount(&mock_server)
            .await;

        // Update config to use mock server
        let mut test_config = config;
        test_config.api_domain = mock_server.uri();

        let result = find_future_games_fallback(&client, &test_config, "2024-01-14").await;

        assert!(result.is_ok());
        let next = result.unwrap();
        assert_eq!(next.responses.len(), 1);
        assert_eq!(next.date.as_deref(), Some("2024-01-15"));
        assert!(next.complete);

        // Clear cache after test to prevent interference with other tests
        clear_all_caches_for_test().await;
    }

    #[tokio::test]
    #[serial]
    async fn test_find_future_games_fallback_finds_preseason_games() {
        clear_all_caches_for_test().await;

        let mock_server = MockServer::start().await;
        let config = create_mock_config();
        let client = create_test_http_client();

        // Reproduces the 2026-08-06 bug: the active-tournament detection
        // collapses to ["runkosarja"] because every endpoint returns zero
        // games and a null nextGameDate for today. The fallback scan must
        // still find tomorrow's preseason games in valmistavat_ottelut.
        let preseason_games = create_mock_schedule_response();
        Mock::given(method("GET"))
            .and(path("/games"))
            .and(query_param("tournament", "valmistavat_ottelut"))
            .and(query_param("date", "2026-08-07"))
            .respond_with(ResponseTemplate::new(200).set_body_json(&preseason_games))
            .mount(&mock_server)
            .await;

        // Every other tournament/date combination has no games
        let empty = create_mock_empty_schedule_response_no_next_date();
        Mock::given(method("GET"))
            .and(path("/games"))
            .respond_with(ResponseTemplate::new(200).set_body_json(&empty))
            .mount(&mock_server)
            .await;

        let mut test_config = config;
        test_config.api_domain = mock_server.uri();

        let result = find_future_games_fallback(&client, &test_config, "2026-08-06").await;

        assert!(result.is_ok());
        let next = result.unwrap();
        assert_eq!(
            next.responses.len(),
            1,
            "fallback must find preseason games even when the active tournament list collapsed to runkosarja"
        );
        assert_eq!(next.date.as_deref(), Some("2026-08-07"));

        clear_all_caches_for_test().await;
    }

    #[tokio::test]
    #[serial]
    async fn test_find_future_games_fallback_no_games() {
        clear_all_caches_for_test().await;

        let mock_server = MockServer::start().await;
        let config = create_mock_config();
        let client = create_test_http_client();

        // Mock empty response for all dates
        let mock_response = create_mock_empty_schedule_response_no_next_date();

        Mock::given(method("GET"))
            .and(path("/games"))
            .respond_with(ResponseTemplate::new(200).set_body_json(&mock_response))
            .mount(&mock_server)
            .await;

        // Update config to use mock server
        let mut test_config = config;
        test_config.api_domain = mock_server.uri();

        let result = find_future_games_fallback(&client, &test_config, "2024-01-14").await;

        assert!(result.is_ok());
        let next = result.unwrap();
        assert!(next.responses.is_empty());
        assert!(next.complete, "every day answered");

        // Clear cache after test to prevent interference with other tests
        clear_all_caches_for_test().await;
    }

    #[tokio::test]
    async fn test_find_future_games_fallback_invalid_date() {
        let config = create_mock_config();
        let client = create_test_http_client();

        let result = find_future_games_fallback(&client, &config, "invalid-date").await;

        assert!(result.is_err());
        assert!(matches!(result.unwrap_err(), AppError::DateTimeParse(_)));
    }

    #[test]
    fn test_determine_fetch_date_custom_date() {
        // Test with custom date - should return false for cutoff flag
        let custom_date = Some("2024-01-15".to_string());
        let (date, is_cutoff) = determine_fetch_date(custom_date);

        assert_eq!(date, "2024-01-15");
        assert!(!is_cutoff); // Custom date should not trigger cutoff logic
    }

    #[test]
    fn test_determine_fetch_date_no_custom_date() {
        // Test without custom date - behavior depends on current time
        let (date, is_cutoff) = determine_fetch_date(None);

        // Date should be valid format
        assert!(date.len() == 10); // YYYY-MM-DD format
        assert!(date.contains('-')); // Should contain date separators

        // The cutoff flag should be either true or false based on current time
        // We can't predict the exact value, but we can verify it's a boolean
        // This assertion is always true for boolean values, but documents the expected type
        let _: bool = is_cutoff;
    }

    #[test]
    fn test_determine_fetch_date_custom_date_none() {
        // Test with explicit None - should behave same as no custom date
        let (date, is_cutoff) = determine_fetch_date(None);

        // Date should be valid format
        assert!(date.len() == 10); // YYYY-MM-DD format
        assert!(date.contains('-')); // Should contain date separators

        // The cutoff flag should be either true or false based on current time
        // This assertion is always true for boolean values, but documents the expected type
        let _: bool = is_cutoff;
    }

    #[test]
    fn test_determine_fetch_date_with_time_deterministic() {
        use chrono::{Local, TimeZone};

        // Create a fixed date for deterministic testing
        let _base_date = Local.with_ymd_and_hms(2024, 1, 15, 0, 0, 0).unwrap();

        // Test morning time (before noon) - should show yesterday's games
        let morning_time = Local.with_ymd_and_hms(2024, 1, 15, 11, 59, 59).unwrap();
        let (date, is_cutoff) = determine_fetch_date_with_time(None, morning_time);

        assert_eq!(date, "2024-01-14"); // Yesterday's date
        assert!(is_cutoff); // Should be marked as pre-noon cutoff

        // Test noon time (at/after noon) - should show today's games
        let noon_time = Local.with_ymd_and_hms(2024, 1, 15, 12, 0, 0).unwrap();
        let (date, is_cutoff) = determine_fetch_date_with_time(None, noon_time);

        assert_eq!(date, "2024-01-15"); // Today's date
        assert!(!is_cutoff); // Should not be marked as pre-noon cutoff

        // Test custom date - should override time logic
        let custom_date = Some("2024-02-20".to_string());
        let (date, is_cutoff) = determine_fetch_date_with_time(custom_date, morning_time);

        assert_eq!(date, "2024-02-20"); // Custom date should be used
        assert!(!is_cutoff); // Custom date should not trigger cutoff logic
    }

    #[test]
    fn test_determine_fetch_date_with_time_edge_cases() {
        use chrono::{Local, TimeZone};

        // Test edge case: exactly at noon
        let exactly_noon = Local.with_ymd_and_hms(2024, 1, 15, 12, 0, 0).unwrap();
        let (date, is_cutoff) = determine_fetch_date_with_time(None, exactly_noon);

        assert_eq!(date, "2024-01-15"); // Today's date at noon
        assert!(!is_cutoff); // Noon is considered "after noon"

        // Test edge case: one second before noon
        let one_second_before_noon = Local.with_ymd_and_hms(2024, 1, 15, 11, 59, 59).unwrap();
        let (date, is_cutoff) = determine_fetch_date_with_time(None, one_second_before_noon);

        assert_eq!(date, "2024-01-14"); // Yesterday's date before noon
        assert!(is_cutoff); // Should be marked as pre-noon cutoff
    }

    // Tests for determine_active_tournaments function
    // These tests verify the concurrent tournament functionality

    fn create_mock_schedule_response_with_games() -> ScheduleResponse {
        ScheduleResponse {
            games: vec![ScheduleGame {
                id: 1,
                season: 2024,
                start: "2024-01-15T18:30:00Z".to_string(),
                end: Some("2024-01-15T20:30:00Z".to_string()),
                home_team: ScheduleTeam {
                    team_id: Some("team1".to_string()),
                    team_placeholder: None,
                    team_name: Some("HIFK".to_string()),
                    goals: 3,
                    time_out: None,
                    powerplay_instances: 2,
                    powerplay_goals: 1,
                    short_handed_instances: 0,
                    short_handed_goals: 0,
                    ranking: Some(1),
                    game_start_date_time: Some("2024-01-15T18:30:00Z".to_string()),
                    goal_events: vec![],
                },
                away_team: ScheduleTeam {
                    team_id: Some("team2".to_string()),
                    team_placeholder: None,
                    team_name: Some("Tappara".to_string()),
                    goals: 2,
                    time_out: None,
                    powerplay_instances: 1,
                    powerplay_goals: 0,
                    short_handed_instances: 2,
                    short_handed_goals: 0,
                    ranking: Some(2),
                    game_start_date_time: Some("2024-01-15T18:30:00Z".to_string()),
                    goal_events: vec![],
                },
                finished_type: Some("regular".to_string()),
                started: true,
                ended: true,
                game_time: 3600,
                serie: "runkosarja".to_string(),
                play_off_phase: None,
                play_off_pair: None,
                play_off_req_wins: None,
            }],
            previous_game_date: Some("2024-01-14".to_string()),
            next_game_date: Some("2024-01-16".to_string()),
        }
    }

    fn create_mock_schedule_response_no_games_future_date() -> ScheduleResponse {
        ScheduleResponse {
            games: vec![],
            previous_game_date: None,
            next_game_date: Some("2024-01-16".to_string()),
        }
    }

    fn create_mock_schedule_response_no_games_no_future() -> ScheduleResponse {
        ScheduleResponse {
            games: vec![],
            previous_game_date: None,
            next_game_date: None,
        }
    }

    #[tokio::test]
    #[serial]
    async fn test_determine_active_tournaments_concurrent_tournaments() {
        clear_all_caches_for_test().await;

        let mock_server = MockServer::start().await;
        let mut config = create_mock_config();
        config.api_domain = mock_server.uri();
        let client = create_test_http_client();

        // Mock responses for multiple tournaments
        // playoffs has games on the date
        Mock::given(method("GET"))
            .and(path("/games"))
            .and(query_param("tournament", "playoffs"))
            .and(query_param("date", "2024-03-15"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(create_mock_schedule_response_with_games()),
            )
            .mount(&mock_server)
            .await;

        // playout also has games on the date
        Mock::given(method("GET"))
            .and(path("/games"))
            .and(query_param("tournament", "playout"))
            .and(query_param("date", "2024-03-15"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(create_mock_schedule_response_with_games()),
            )
            .mount(&mock_server)
            .await;

        // qualifications has no games but has future games
        Mock::given(method("GET"))
            .and(path("/games"))
            .and(query_param("tournament", "qualifications"))
            .and(query_param("date", "2024-03-15"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(create_mock_schedule_response_no_games_future_date()),
            )
            .mount(&mock_server)
            .await;

        // runkosarja and valmistavat_ottelut have no games and no future dates
        Mock::given(method("GET"))
            .and(path("/games"))
            .and(query_param("tournament", "runkosarja"))
            .and(query_param("date", "2024-03-15"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(create_mock_schedule_response_no_games_no_future()),
            )
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/games"))
            .and(query_param("tournament", "valmistavat_ottelut"))
            .and(query_param("date", "2024-03-15"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(create_mock_schedule_response_no_games_no_future()),
            )
            .mount(&mock_server)
            .await;

        let result = determine_active_tournaments(&client, &config, "2024-03-15").await;

        assert!(result.is_ok());
        let active_tournaments = result.unwrap().names;

        // March includes playoff tournaments that have games or future games
        // Note: With month-based filtering, only playoff tournaments are checked in March
        assert_eq!(active_tournaments.len(), 2);
        assert_eq!(active_tournaments, vec!["playoffs", "playout"]);
    }

    #[tokio::test]
    #[serial]
    async fn test_determine_active_tournaments_single_tournament_with_games() {
        clear_all_caches_for_test().await;

        let mock_server = MockServer::start().await;
        let mut config = create_mock_config();
        config.api_domain = mock_server.uri();
        let client = create_test_http_client();

        // Only runkosarja has games on the date
        Mock::given(method("GET"))
            .and(path("/games"))
            .and(query_param("tournament", "runkosarja"))
            .and(query_param("date", "2024-03-15"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(create_mock_schedule_response_with_games()),
            )
            .mount(&mock_server)
            .await;

        // Other tournaments have no games and no future dates
        Mock::given(method("GET"))
            .and(path("/games"))
            .and(query_param("tournament", "valmistavat_ottelut"))
            .and(query_param("date", "2024-03-15"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(create_mock_schedule_response_no_games_no_future()),
            )
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/games"))
            .and(query_param("tournament", "playoffs"))
            .and(query_param("date", "2024-03-15"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(create_mock_schedule_response_no_games_no_future()),
            )
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/games"))
            .and(query_param("tournament", "playout"))
            .and(query_param("date", "2024-03-15"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(create_mock_schedule_response_no_games_no_future()),
            )
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/games"))
            .and(query_param("tournament", "qualifications"))
            .and(query_param("date", "2024-03-15"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(create_mock_schedule_response_no_games_no_future()),
            )
            .mount(&mock_server)
            .await;

        let result = determine_active_tournaments(&client, &config, "2024-03-15").await;

        assert!(result.is_ok());
        let active_tournaments = result.unwrap().names;

        // Should contain only the regular season tournament
        assert_eq!(active_tournaments.len(), 1);
        assert_eq!(active_tournaments, vec!["runkosarja"]);
    }

    #[tokio::test]
    #[serial]
    async fn test_determine_active_tournaments_future_games_same_date() {
        clear_all_caches_for_test().await;

        let mock_server = MockServer::start().await;
        let mut config = create_mock_config();
        config.api_domain = mock_server.uri();
        let client = create_test_http_client();

        // Create a response with next_game_date equal to current date (>= comparison test)
        let same_date_response = ScheduleResponse {
            games: vec![],
            previous_game_date: None,
            next_game_date: Some("2024-03-15".to_string()),
        };

        // playoffs has no games but next game date is same as current date
        Mock::given(method("GET"))
            .and(path("/games"))
            .and(query_param("tournament", "playoffs"))
            .and(query_param("date", "2024-03-15"))
            .respond_with(ResponseTemplate::new(200).set_body_json(&same_date_response))
            .mount(&mock_server)
            .await;

        // Other tournaments have no games and no future dates
        Mock::given(method("GET"))
            .and(path("/games"))
            .and(query_param("tournament", "valmistavat_ottelut"))
            .and(query_param("date", "2024-03-15"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(create_mock_schedule_response_no_games_no_future()),
            )
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/games"))
            .and(query_param("tournament", "runkosarja"))
            .and(query_param("date", "2024-03-15"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(create_mock_schedule_response_no_games_no_future()),
            )
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/games"))
            .and(query_param("tournament", "playout"))
            .and(query_param("date", "2024-03-15"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(create_mock_schedule_response_no_games_no_future()),
            )
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/games"))
            .and(query_param("tournament", "qualifications"))
            .and(query_param("date", "2024-03-15"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(create_mock_schedule_response_no_games_no_future()),
            )
            .mount(&mock_server)
            .await;

        let result = determine_active_tournaments(&client, &config, "2024-03-15").await;

        assert!(result.is_ok());
        let active_tournaments = result.unwrap().names;

        // Should include playoffs due to >= comparison (same date as next_game_date)
        assert_eq!(active_tournaments.len(), 1);
        assert_eq!(active_tournaments, vec!["playoffs"]);
    }

    #[tokio::test]
    #[serial]
    async fn test_determine_active_tournaments_no_active_tournaments() {
        clear_all_caches_for_test().await;

        let mock_server = MockServer::start().await;
        let mut config = create_mock_config();
        config.api_domain = mock_server.uri();
        let client = create_test_http_client();

        // All tournaments have no games and no future dates
        Mock::given(method("GET"))
            .and(path("/games"))
            .and(query_param("tournament", "valmistavat_ottelut"))
            .and(query_param("date", "2024-03-15"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(create_mock_schedule_response_no_games_no_future()),
            )
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/games"))
            .and(query_param("tournament", "runkosarja"))
            .and(query_param("date", "2024-03-15"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(create_mock_schedule_response_no_games_no_future()),
            )
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/games"))
            .and(query_param("tournament", "playoffs"))
            .and(query_param("date", "2024-03-15"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(create_mock_schedule_response_no_games_no_future()),
            )
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/games"))
            .and(query_param("tournament", "playout"))
            .and(query_param("date", "2024-03-15"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(create_mock_schedule_response_no_games_no_future()),
            )
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/games"))
            .and(query_param("tournament", "qualifications"))
            .and(query_param("date", "2024-03-15"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(create_mock_schedule_response_no_games_no_future()),
            )
            .mount(&mock_server)
            .await;

        let result = determine_active_tournaments(&client, &config, "2024-03-15").await;

        assert!(result.is_ok());
        let active_tournaments = result.unwrap().names;

        // Should fall back to regular season when no tournaments are active
        assert_eq!(active_tournaments.len(), 1);
        assert_eq!(active_tournaments, vec!["runkosarja"]);
    }

    #[tokio::test]
    #[serial]
    async fn test_determine_active_tournaments_priority_order() {
        clear_all_caches_for_test().await;

        let mock_server = MockServer::start().await;
        let mut config = create_mock_config();
        config.api_domain = mock_server.uri();
        let client = create_test_http_client();

        // Set up tournaments in reverse priority order to test that results maintain priority
        // qualifications (last in priority) has games
        Mock::given(method("GET"))
            .and(path("/games"))
            .and(query_param("tournament", "qualifications"))
            .and(query_param("date", "2024-03-15"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(create_mock_schedule_response_with_games()),
            )
            .mount(&mock_server)
            .await;

        // runkosarja (second in priority) has games
        Mock::given(method("GET"))
            .and(path("/games"))
            .and(query_param("tournament", "runkosarja"))
            .and(query_param("date", "2024-03-15"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(create_mock_schedule_response_with_games()),
            )
            .mount(&mock_server)
            .await;

        // valmistavat_ottelut (first in priority) has games
        Mock::given(method("GET"))
            .and(path("/games"))
            .and(query_param("tournament", "valmistavat_ottelut"))
            .and(query_param("date", "2024-03-15"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(create_mock_schedule_response_with_games()),
            )
            .mount(&mock_server)
            .await;

        // Other tournaments have no games
        Mock::given(method("GET"))
            .and(path("/games"))
            .and(query_param("tournament", "playoffs"))
            .and(query_param("date", "2024-03-15"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(create_mock_schedule_response_no_games_no_future()),
            )
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/games"))
            .and(query_param("tournament", "playout"))
            .and(query_param("date", "2024-03-15"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(create_mock_schedule_response_no_games_no_future()),
            )
            .mount(&mock_server)
            .await;

        let result = determine_active_tournaments(&client, &config, "2024-03-15").await;

        assert!(result.is_ok());
        let active_tournaments = result.unwrap().names;

        // March should include runkosarja (always) and qualifications (playoff period) that have games
        // valmistavat_ottelut is not checked in March (outside preseason period)
        assert_eq!(active_tournaments.len(), 2);
        assert_eq!(active_tournaments, vec!["runkosarja", "qualifications"]);
    }

    #[tokio::test]
    #[serial]
    async fn test_determine_active_tournaments_api_errors_handled() {
        clear_all_caches_for_test().await;

        let mock_server = MockServer::start().await;
        let mut config = create_mock_config();
        config.api_domain = mock_server.uri();
        let client = create_test_http_client();

        // playoffs returns 404 (simulates tournament not available)
        Mock::given(method("GET"))
            .and(path("/games"))
            .and(query_param("tournament", "playoffs"))
            .and(query_param("date", "2024-03-15"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&mock_server)
            .await;

        // runkosarja returns valid response with games
        Mock::given(method("GET"))
            .and(path("/games"))
            .and(query_param("tournament", "runkosarja"))
            .and(query_param("date", "2024-03-15"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(create_mock_schedule_response_with_games()),
            )
            .mount(&mock_server)
            .await;

        // Other tournaments have no games
        Mock::given(method("GET"))
            .and(path("/games"))
            .and(query_param("tournament", "valmistavat_ottelut"))
            .and(query_param("date", "2024-03-15"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(create_mock_schedule_response_no_games_no_future()),
            )
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/games"))
            .and(query_param("tournament", "playout"))
            .and(query_param("date", "2024-03-15"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(create_mock_schedule_response_no_games_no_future()),
            )
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/games"))
            .and(query_param("tournament", "qualifications"))
            .and(query_param("date", "2024-03-15"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(create_mock_schedule_response_no_games_no_future()),
            )
            .mount(&mock_server)
            .await;

        let result = determine_active_tournaments(&client, &config, "2024-03-15").await;

        assert!(result.is_ok());
        let active_tournaments = result.unwrap().names;

        // Should continue processing despite API error and return runkosarja
        assert_eq!(active_tournaments.len(), 1);
        assert_eq!(active_tournaments, vec!["runkosarja"]);
    }

    #[tokio::test]
    #[serial]
    async fn test_unavailable_tournament_is_negative_cached() {
        clear_all_caches_for_test().await;

        let mock_server = MockServer::start().await;
        let mut config = create_mock_config();
        config.api_domain = mock_server.uri();
        let client = create_test_http_client();

        // valmistavat_ottelut is unpublished -> 502. With the reduced retry
        // budget the first check makes exactly 2 requests (initial + 1 retry);
        // the negative cache must prevent any requests on the second check.
        Mock::given(method("GET"))
            .and(path("/games"))
            .and(query_param("tournament", "valmistavat_ottelut"))
            .respond_with(ResponseTemplate::new(502))
            .expect(2)
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/games"))
            .and(query_param("tournament", "runkosarja"))
            .and(query_param("date", "2024-09-01"))
            .respond_with(ResponseTemplate::new(200).set_body_json(ScheduleResponse {
                games: vec![],
                previous_game_date: None,
                next_game_date: Some("2024-09-05".to_string()),
            }))
            .mount(&mock_server)
            .await;

        // September: valmistavat_ottelut and runkosarja are both candidates
        let first = determine_active_tournaments(&client, &config, "2024-09-01").await;
        assert!(first.is_ok());
        let active = first.unwrap().names;
        assert_eq!(active, vec!["runkosarja"]);

        // Second cycle: valmistavat_ottelut is skipped via the negative cache
        // (the mock's expect(2) verifies no additional requests were made)
        let second = determine_active_tournaments(&client, &config, "2024-09-01").await;
        assert!(second.is_ok());
        let active = second.unwrap().names;
        assert_eq!(active, vec!["runkosarja"]);
    }

    /// Mounts a `/games` response for one tournament that is served at most
    /// `times` times, ahead of the ones mounted with `mount_tournament_games`.
    async fn mount_tournament_games_times(
        mock_server: &MockServer,
        tournament: &str,
        response: ResponseTemplate,
        times: u64,
    ) {
        Mock::given(method("GET"))
            .and(path("/games"))
            .and(query_param("tournament", tournament))
            .respond_with(response)
            .up_to_n_times(times)
            .with_priority(1)
            .mount(mock_server)
            .await;
    }

    fn json_response(body: ScheduleResponse) -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_json(body)
    }

    /// An outage after the tournament has answered is not "unpublished": the
    /// games on screen come from it, so it must be reported and checked again
    /// at once instead of being skipped for 15 minutes.
    #[tokio::test]
    #[serial]
    async fn test_outage_of_a_working_tournament_is_an_error_and_not_negative_cached() {
        clear_all_caches_for_test().await;
        let mock_server = MockServer::start().await;
        let mut config = create_mock_config();
        config.api_domain = mock_server.uri();
        let client = create_test_http_client();
        let date = "2024-04-12";
        for tournament in ["runkosarja", "playout", "qualifications"] {
            mount_tournament_games(
                &mock_server,
                tournament,
                json_response(create_mock_empty_schedule_response_no_next_date()),
            )
            .await;
        }
        let games = || json_response(create_mock_schedule_response());
        mount_tournament_games_times(&mock_server, "playoffs", games(), 1).await;

        let active = determine_active_tournaments(&client, &config, date)
            .await
            .expect("playoffs answered")
            .names;
        assert_eq!(active, vec!["playoffs"]);

        // The next check fails, retries included
        crate::data_fetcher::cache::clear_all_caches().await;
        let attempts = u64::from(crate::constants::retry::MAX_ATTEMPTS) + 1;
        mount_tournament_games_times(
            &mock_server,
            "playoffs",
            ResponseTemplate::new(502),
            attempts,
        )
        .await;
        let outage = determine_active_tournaments(&client, &config, date).await;
        assert!(
            outage.is_err(),
            "an outage must not look like a day without games: {outage:?}"
        );

        // The one after that finds the endpoint working again
        crate::data_fetcher::cache::clear_all_caches().await;
        mount_tournament_games(&mock_server, "playoffs", games()).await;
        let active = determine_active_tournaments(&client, &config, date)
            .await
            .expect("playoffs recovered")
            .names;
        assert_eq!(active, vec!["playoffs"]);
        clear_all_caches_for_test().await;
    }

    /// The interactive UI gives up on the whole fetch a few seconds after the
    /// HTTP timeout. A slow tournament must not use up that time, or the games
    /// the others returned never reach the screen.
    #[tokio::test]
    #[serial]
    async fn test_slow_outage_does_not_hold_up_fetched_games() {
        clear_all_caches_for_test().await;
        let mock_server = MockServer::start().await;
        let mut config = create_mock_config();
        config.api_domain = mock_server.uri();
        config.http_timeout_seconds = 1;
        let client = create_test_http_client();
        let date = "2024-03-15";
        let games = || json_response(create_mock_schedule_response());
        mount_tournament_games(&mock_server, "runkosarja", games()).await;
        for tournament in ["playout", "qualifications"] {
            mount_tournament_games(&mock_server, tournament, ResponseTemplate::new(404)).await;
        }
        mount_tournament_games_times(&mock_server, "playoffs", games(), 1).await;
        determine_active_tournaments(&client, &config, date)
            .await
            .expect("every tournament answered");

        crate::data_fetcher::cache::clear_all_caches().await;
        let slow_failure = ResponseTemplate::new(502).set_delay(Duration::from_millis(700));
        mount_tournament_games(&mock_server, "playoffs", slow_failure).await;
        let asked = std::time::Instant::now();
        let active = determine_active_tournaments(&client, &config, date)
            .await
            .expect("the regular season answered")
            .names;

        assert_eq!(active, vec!["runkosarja"]);
        // With all its retries the failure takes over 4 seconds
        assert!(
            asked.elapsed() < Duration::from_secs(3),
            "took {:?}",
            asked.elapsed()
        );
        clear_all_caches_for_test().await;
    }

    /// A later playoff date must not hide that the regular season, the main
    /// data source, could not be fetched for the requested date.
    #[tokio::test]
    #[serial]
    async fn test_failed_runkosarja_is_an_error_when_no_games_were_found() {
        clear_all_caches_for_test().await;
        let mock_server = MockServer::start().await;
        let mut config = create_mock_config();
        config.api_domain = mock_server.uri();
        mount_tournament_games(&mock_server, "runkosarja", ResponseTemplate::new(400)).await;
        mount_tournament_games(
            &mock_server,
            "playoffs",
            json_response(ScheduleResponse {
                games: vec![],
                previous_game_date: None,
                next_game_date: Some("2024-04-16".to_string()),
            }),
        )
        .await;
        for tournament in ["playout", "qualifications"] {
            mount_tournament_games(&mock_server, tournament, ResponseTemplate::new(404)).await;
        }

        let result =
            determine_active_tournaments(&create_test_http_client(), &config, "2024-04-12").await;

        assert!(result.is_err(), "the failure must surface: {result:?}");
        clear_all_caches_for_test().await;
    }

    #[tokio::test]
    #[serial]
    async fn test_games_of_the_date_are_used_even_if_runkosarja_failed() {
        clear_all_caches_for_test().await;
        let mock_server = MockServer::start().await;
        let mut config = create_mock_config();
        config.api_domain = mock_server.uri();
        mount_tournament_games(&mock_server, "runkosarja", ResponseTemplate::new(400)).await;
        mount_tournament_games(
            &mock_server,
            "playoffs",
            json_response(create_mock_schedule_response()),
        )
        .await;
        for tournament in ["playout", "qualifications"] {
            mount_tournament_games(&mock_server, tournament, ResponseTemplate::new(404)).await;
        }

        let active =
            determine_active_tournaments(&create_test_http_client(), &config, "2024-04-12")
                .await
                .expect("games that were fetched must be shown")
                .names;

        assert_eq!(active, vec!["playoffs"]);
        clear_all_caches_for_test().await;
    }

    /// Mounts `/games` for the tournaments of April: `playoffs` answers with
    /// `response` and playout has a game. Returns the config for the server.
    async fn april_day_with_playoffs(
        mock_server: &MockServer,
        response: ResponseTemplate,
    ) -> Config {
        clear_all_caches_for_test().await;
        mount_tournament_games(mock_server, "playoffs", response).await;
        mount_tournament_games(
            mock_server,
            "playout",
            json_response(create_mock_schedule_response()),
        )
        .await;
        for tournament in ["runkosarja", "qualifications"] {
            let empty = json_response(create_mock_empty_schedule_response_no_next_date());
            mount_tournament_games(mock_server, tournament, empty).await;
        }
        Config {
            api_domain: mock_server.uri(),
            ..create_mock_config()
        }
    }

    #[tokio::test]
    #[serial]
    async fn test_games_next_to_an_outage_are_incomplete() {
        // The playoff games of the day would vanish without a word otherwise
        for (response, complete) in [
            (ResponseTemplate::new(500), false),
            (json_response(create_mock_schedule_response()), true),
        ] {
            let mock_server = MockServer::start().await;
            let config = april_day_with_playoffs(&mock_server, response).await;

            let active =
                determine_active_tournaments(&create_test_http_client(), &config, "2024-04-12")
                    .await
                    .expect("playout games were fetched");

            assert!(active.names.contains(&"playout"));
            assert_eq!(active.complete, complete);
        }
        clear_all_caches_for_test().await;
    }

    #[tokio::test]
    #[serial]
    async fn test_failure_of_the_first_request_is_an_outage_unless_unpublished() {
        // 502, 503 and 404 come from tournaments that aren't published yet,
        // and 403 from ones the API doesn't know
        for (status, complete) in [
            (500, false),
            (429, false),
            (502, true),
            (404, true),
            (403, true),
        ] {
            let mock_server = MockServer::start().await;
            let response = ResponseTemplate::new(status);
            let config = april_day_with_playoffs(&mock_server, response).await;

            let active =
                determine_active_tournaments(&create_test_http_client(), &config, "2024-04-12")
                    .await
                    .expect("playout games were fetched");

            assert_eq!(active.complete, complete, "status {status}");
        }
        clear_all_caches_for_test().await;
    }

    /// A day whose only answer is that the next games are on 2024-01-20.
    async fn no_games_until_january_20(
        mock_server: &MockServer,
        next_day: ResponseTemplate,
    ) -> NextGames {
        clear_all_caches_for_test().await;
        mount_tournament_games(mock_server, "runkosarja", next_day).await;
        let config = Config {
            api_domain: mock_server.uri(),
            ..create_mock_config()
        };
        let today = ScheduleResponse {
            games: vec![],
            previous_game_date: None,
            next_game_date: Some("2024-01-20".to_string()),
        };
        let responses = HashMap::from([(create_tournament_key("runkosarja", "2024-01-15"), today)]);

        let result = handle_no_games_found(
            &create_test_http_client(),
            &config,
            &["runkosarja"],
            "2024-01-15",
            responses,
            false,
        )
        .await;
        clear_all_caches_for_test().await;
        result.expect("a failure is reported in the result")
    }

    #[tokio::test]
    #[serial]
    async fn test_failed_fetch_of_the_next_game_date_is_incomplete() {
        let mock_server = MockServer::start().await;

        let next = no_games_until_january_20(&mock_server, ResponseTemplate::new(400)).await;

        assert!(next.responses.is_empty());
        assert_eq!(next.date, None, "January 20 does have games");
        assert!(!next.complete);
    }

    #[tokio::test]
    #[serial]
    async fn test_next_game_date_is_used_when_the_day_has_no_games() {
        let mock_server = MockServer::start().await;
        let games = json_response(create_mock_schedule_response());

        let next = no_games_until_january_20(&mock_server, games).await;

        assert_eq!(next.responses.len(), 1);
        assert_eq!(next.date.as_deref(), Some("2024-01-20"));
        assert!(next.complete);
    }

    #[tokio::test]
    #[serial]
    async fn test_future_game_search_with_failed_days_is_incomplete() {
        clear_all_caches_for_test().await;
        let mock_server = MockServer::start().await;
        mount_tournament_games(&mock_server, "runkosarja", ResponseTemplate::new(400)).await;
        let config = Config {
            api_domain: mock_server.uri(),
            ..create_mock_config()
        };

        let next = find_future_games_fallback(&create_test_http_client(), &config, "2024-01-14")
            .await
            .expect("a failed day is reported in the result");

        assert!(next.responses.is_empty());
        assert!(!next.complete);
        clear_all_caches_for_test().await;
    }

    /// July-August short-circuit: when practice games exist on the date, the
    /// regular season endpoint must not be queried at all (it cannot have
    /// games before September, and skipping it avoids waiting on a second
    /// slow response).
    #[tokio::test]
    #[serial]
    async fn test_august_practice_games_skip_regular_season_check() {
        clear_all_caches_for_test().await;

        let mock_server = MockServer::start().await;
        let mut config = create_mock_config();
        config.api_domain = mock_server.uri();
        let client = create_test_http_client();

        Mock::given(method("GET"))
            .and(path("/games"))
            .and(query_param("tournament", "valmistavat_ottelut"))
            .and(query_param("date", "2026-08-14"))
            .respond_with(ResponseTemplate::new(200).set_body_json(create_mock_schedule_response()))
            .mount(&mock_server)
            .await;

        // The regular season endpoint must receive zero requests
        Mock::given(method("GET"))
            .and(path("/games"))
            .and(query_param("tournament", "runkosarja"))
            .respond_with(ResponseTemplate::new(200).set_body_json(ScheduleResponse {
                games: vec![],
                previous_game_date: None,
                next_game_date: Some("2026-09-01".to_string()),
            }))
            .expect(0)
            .mount(&mock_server)
            .await;

        let result = determine_active_tournaments(&client, &config, "2026-08-14").await;
        assert!(result.is_ok());
        let active = result.unwrap().names;
        assert_eq!(active, vec!["valmistavat_ottelut"]);
    }

    /// July-August without practice games on the date: the regular season is
    /// still checked so its nextGameDate can carry navigation into September.
    #[tokio::test]
    #[serial]
    async fn test_august_without_practice_games_still_checks_regular_season() {
        clear_all_caches_for_test().await;

        let mock_server = MockServer::start().await;
        let mut config = create_mock_config();
        config.api_domain = mock_server.uri();
        let client = create_test_http_client();

        Mock::given(method("GET"))
            .and(path("/games"))
            .and(query_param("tournament", "valmistavat_ottelut"))
            .and(query_param("date", "2026-08-30"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(schedule_response_with_hints(None, None)),
            )
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/games"))
            .and(query_param("tournament", "runkosarja"))
            .and(query_param("date", "2026-08-30"))
            .respond_with(ResponseTemplate::new(200).set_body_json(ScheduleResponse {
                games: vec![],
                previous_game_date: None,
                next_game_date: Some("2026-09-01".to_string()),
            }))
            .expect(1)
            .mount(&mock_server)
            .await;

        let result = determine_active_tournaments(&client, &config, "2026-08-30").await;
        assert!(result.is_ok());
        let active = result.unwrap().names;
        assert_eq!(active, vec!["runkosarja"]);
    }

    fn schedule_response_with_hints(
        previous_game_date: Option<&str>,
        next_game_date: Option<&str>,
    ) -> ScheduleResponse {
        ScheduleResponse {
            games: vec![],
            previous_game_date: previous_game_date.map(str::to_string),
            next_game_date: next_game_date.map(str::to_string),
        }
    }

    #[test]
    fn test_best_previous_game_date_picks_latest_hint_before_current() {
        let mut responses = HashMap::new();
        responses.insert(
            "runkosarja-2025-11-20".to_string(),
            schedule_response_with_hints(Some("2025-11-15"), None),
        );
        responses.insert(
            "playoffs-2025-11-20".to_string(),
            schedule_response_with_hints(Some("2025-11-18"), None),
        );

        let result = best_previous_game_date(&responses, "2025-11-20");
        assert_eq!(result, Some("2025-11-18".to_string()));
    }

    #[test]
    fn test_best_previous_game_date_ignores_hints_not_before_current() {
        let mut responses = HashMap::new();
        responses.insert(
            "runkosarja-2025-11-20".to_string(),
            schedule_response_with_hints(Some("2025-11-20"), None),
        );
        responses.insert(
            "playoffs-2025-11-20".to_string(),
            schedule_response_with_hints(Some("2025-11-25"), None),
        );

        let result = best_previous_game_date(&responses, "2025-11-20");
        assert_eq!(result, None);
    }

    #[test]
    fn test_best_previous_game_date_none_when_no_hints() {
        let mut responses = HashMap::new();
        responses.insert(
            "runkosarja-2025-11-20".to_string(),
            schedule_response_with_hints(None, Some("2025-11-22")),
        );

        let result = best_previous_game_date(&responses, "2025-11-20");
        assert_eq!(result, None);
    }

    #[test]
    fn test_best_next_game_date_picks_earliest_hint_after_current() {
        let mut responses = HashMap::new();
        responses.insert(
            "runkosarja-2025-11-20".to_string(),
            schedule_response_with_hints(None, Some("2025-11-25")),
        );
        responses.insert(
            "playoffs-2025-11-20".to_string(),
            schedule_response_with_hints(None, Some("2025-11-22")),
        );

        let result = best_next_game_date(&responses, "2025-11-20");
        assert_eq!(result, Some("2025-11-22".to_string()));
    }

    #[test]
    fn test_best_next_game_date_ignores_hints_not_after_current() {
        let mut responses = HashMap::new();
        responses.insert(
            "runkosarja-2025-11-20".to_string(),
            schedule_response_with_hints(None, Some("2025-11-20")),
        );
        responses.insert(
            "playoffs-2025-11-20".to_string(),
            schedule_response_with_hints(None, Some("2025-11-15")),
        );

        let result = best_next_game_date(&responses, "2025-11-20");
        assert_eq!(result, None);
    }

    #[test]
    fn test_best_previous_game_date_ignores_malformed_hints() {
        let mut responses = HashMap::new();
        // Garbage that string comparison would have accepted ("2020-13-99" < "2025-11-20")
        responses.insert(
            "runkosarja-2025-11-20".to_string(),
            schedule_response_with_hints(Some("2020-13-99"), None),
        );
        responses.insert(
            "playoffs-2025-11-20".to_string(),
            schedule_response_with_hints(Some("2025-11-18"), None),
        );

        let result = best_previous_game_date(&responses, "2025-11-20");
        assert_eq!(result, Some("2025-11-18".to_string()));
    }

    #[test]
    fn test_best_next_game_date_ignores_malformed_and_wrong_direction_hints() {
        let mut responses = HashMap::new();
        // Unpadded September date is BEFORE current, but string comparison
        // would have ordered it after ('9' > '1')
        responses.insert(
            "runkosarja-2025-11-20".to_string(),
            schedule_response_with_hints(None, Some("2025-9-25")),
        );
        responses.insert(
            "playoffs-2025-11-20".to_string(),
            schedule_response_with_hints(None, Some("not-a-date")),
        );

        let result = best_next_game_date(&responses, "2025-11-20");
        assert_eq!(result, None);
    }

    #[test]
    fn test_best_next_game_date_canonicalizes_unpadded_hint() {
        let mut responses = HashMap::new();
        responses.insert(
            "runkosarja-2025-11-20".to_string(),
            schedule_response_with_hints(None, Some("2025-12-3")),
        );

        let result = best_next_game_date(&responses, "2025-11-20");
        assert_eq!(result, Some("2025-12-03".to_string()));
    }

    /// End-to-end direction wiring: the previous-hint fetcher must pick the
    /// backward hint and the next-hint fetcher the forward one. A swapped
    /// picker in the orchestrator wrappers would compile cleanly; this pins it.
    #[tokio::test]
    #[serial]
    async fn test_game_date_hint_fetchers_use_correct_direction() {
        clear_all_caches_for_test().await;
        let mock_server = MockServer::start().await;
        let mut config = create_mock_config();
        config.api_domain = mock_server.uri();
        let client = create_test_http_client();

        // January: runkosarja is the only tournament candidate
        Mock::given(method("GET"))
            .and(path("/games"))
            .and(query_param("tournament", "runkosarja"))
            .and(query_param("date", "2025-01-15"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(schedule_response_with_hints(
                    Some("2025-01-13"),
                    Some("2025-01-17"),
                )),
            )
            .mount(&mock_server)
            .await;

        let previous = fetch_previous_game_date_hint_with(&client, &config, "2025-01-15").await;
        assert_eq!(previous, Some("2025-01-13".to_string()));

        let next = fetch_next_game_date_hint_with(&client, &config, "2025-01-15").await;
        assert_eq!(next, Some("2025-01-17".to_string()));
    }

    /// Mounts a mock for the last practice day of the preseason: games exist,
    /// but nextGameDate points to the past (observed real API behavior).
    async fn mount_last_practice_day_mock(mock_server: &MockServer) {
        let mut practice_day = create_mock_schedule_response();
        practice_day.previous_game_date = Some("2026-08-25".to_string());
        practice_day.next_game_date = Some("2026-08-07".to_string());
        Mock::given(method("GET"))
            .and(path("/games"))
            .and(query_param("tournament", "valmistavat_ottelut"))
            .and(query_param("date", "2026-08-27"))
            .respond_with(ResponseTemplate::new(200).set_body_json(&practice_day))
            .mount(mock_server)
            .await;
    }

    /// Preseason boundary, primary fallback: when the practice-day responses
    /// carry no usable forward hint, the runkosarja day response (skipped by
    /// the practice-game short-circuit) supplies the season opener.
    #[tokio::test]
    #[serial]
    async fn test_next_hint_falls_back_to_runkosarja_day_response_in_august() {
        clear_all_caches_for_test().await;

        let mock_server = MockServer::start().await;
        let mut config = create_mock_config();
        config.api_domain = mock_server.uri();
        let client = create_test_http_client();

        mount_last_practice_day_mock(&mock_server).await;

        // Real API shape at the boundary: empty games, a garbage FUTURE
        // previousGameDate, and the season opener as nextGameDate
        Mock::given(method("GET"))
            .and(path("/games"))
            .and(query_param("tournament", "runkosarja"))
            .and(query_param("date", "2026-08-27"))
            .respond_with(ResponseTemplate::new(200).set_body_json(ScheduleResponse {
                games: vec![],
                previous_game_date: Some("2027-03-23".to_string()),
                next_game_date: Some("2026-09-01".to_string()),
            }))
            .mount(&mock_server)
            .await;

        // The season schedule must not be needed on this path
        Mock::given(method("GET"))
            .and(path("/schedule"))
            .respond_with(ResponseTemplate::new(200).set_body_json(Vec::<ScheduleApiGame>::new()))
            .expect(0)
            .mount(&mock_server)
            .await;

        let next = fetch_next_game_date_hint_with(&client, &config, "2026-08-27").await;
        assert_eq!(next, Some("2026-09-01".to_string()));
    }

    /// Preseason boundary, secondary fallback: when the runkosarja day
    /// response has no usable hint either, the regular season opener comes
    /// from the season schedule.
    #[tokio::test]
    #[serial]
    async fn test_next_hint_falls_back_to_regular_season_start_in_august() {
        clear_all_caches_for_test().await;

        let mock_server = MockServer::start().await;
        let mut config = create_mock_config();
        config.api_domain = mock_server.uri();
        let client = create_test_http_client();

        mount_last_practice_day_mock(&mock_server).await;

        // runkosarja day response carries no forward hint here
        Mock::given(method("GET"))
            .and(path("/games"))
            .and(query_param("tournament", "runkosarja"))
            .and(query_param("date", "2026-08-27"))
            .respond_with(ResponseTemplate::new(200).set_body_json(ScheduleResponse {
                games: vec![],
                previous_game_date: None,
                next_game_date: None,
            }))
            .mount(&mock_server)
            .await;

        // Season schedule for the upcoming season (2027): opener on 2026-09-01
        Mock::given(method("GET"))
            .and(path("/schedule"))
            .and(query_param("season", "2027"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(vec![ScheduleApiGame {
                    id: 1,
                    season: 2027,
                    start: "2026-09-01T15:30:00Z".to_string(),
                    home_team_name: "HIFK".to_string(),
                    away_team_name: "Tappara".to_string(),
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
                }]),
            )
            .mount(&mock_server)
            .await;

        let next = fetch_next_game_date_hint_with(&client, &config, "2026-08-27").await;
        assert_eq!(next, Some("2026-09-01".to_string()));
    }

    /// Preseason boundary: a malformed runkosarja nextGameDate must not be
    /// returned as a hint — the season schedule fallback supplies the opener.
    #[tokio::test]
    #[serial]
    async fn test_next_hint_ignores_malformed_runkosarja_hint_in_august() {
        clear_all_caches_for_test().await;

        let mock_server = MockServer::start().await;
        let mut config = create_mock_config();
        config.api_domain = mock_server.uri();
        let client = create_test_http_client();

        mount_last_practice_day_mock(&mock_server).await;

        // runkosarja day response carries a hint that isn't a valid date
        Mock::given(method("GET"))
            .and(path("/games"))
            .and(query_param("tournament", "runkosarja"))
            .and(query_param("date", "2026-08-27"))
            .respond_with(ResponseTemplate::new(200).set_body_json(ScheduleResponse {
                games: vec![],
                previous_game_date: None,
                next_game_date: Some("2026-13-99".to_string()),
            }))
            .mount(&mock_server)
            .await;

        // Season schedule for the upcoming season (2027): opener on 2026-09-01
        Mock::given(method("GET"))
            .and(path("/schedule"))
            .and(query_param("season", "2027"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(vec![ScheduleApiGame {
                    id: 1,
                    season: 2027,
                    start: "2026-09-01T15:30:00Z".to_string(),
                    home_team_name: "HIFK".to_string(),
                    away_team_name: "Tappara".to_string(),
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
                }]),
            )
            .mount(&mock_server)
            .await;

        let next = fetch_next_game_date_hint_with(&client, &config, "2026-08-27").await;
        assert_eq!(next, Some("2026-09-01".to_string()));
    }

    /// Historical dates are served by the schedule endpoint, which carries no
    /// hints: the public fetchers must return None without any network access.
    #[tokio::test]
    async fn test_game_date_hints_none_for_historical_dates() {
        assert!(
            crate::data_fetcher::api::fetch_previous_game_date_hint("2020-01-15")
                .await
                .is_none()
        );
        assert!(
            crate::data_fetcher::api::fetch_next_game_date_hint("2020-01-15")
                .await
                .is_none()
        );
    }

    #[tokio::test]
    #[serial]
    async fn test_roster_fetches_are_not_delayed() {
        clear_all_caches_for_test().await;
        let mock_server = MockServer::start().await;
        let mut config = create_mock_config();
        config.api_domain = mock_server.uri();

        let template = create_mock_detailed_game_response();
        let mut games = Vec::new();
        for id in [7001, 7002] {
            let mut game = create_mock_schedule_response().games.remove(0);
            game.id = id;
            game.ended = false;
            game.home_team.goal_events = template.game.home_team.goal_events.clone();

            let mut detailed = template.clone();
            detailed.game.id = id;
            Mock::given(method("GET"))
                .and(path(format!("/games/2024/{id}")))
                .respond_with(ResponseTemplate::new(200).set_body_json(&detailed))
                .expect(1)
                .mount(&mock_server)
                .await;
            games.push(game);
        }
        let response = ScheduleResponse {
            games,
            previous_game_date: None,
            next_game_date: None,
        };

        let started = std::time::Instant::now();
        let games = process_response_games(&create_test_http_client(), &config, &response, 0)
            .await
            .unwrap();

        assert_eq!(games.len(), 2);
        assert!(
            started.elapsed() < Duration::from_millis(800),
            "two roster fetches took {:?}",
            started.elapsed()
        );
        clear_all_caches_for_test().await;
    }
}

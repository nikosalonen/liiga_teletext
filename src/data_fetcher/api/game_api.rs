// Game-specific API operations
// This module contains functions for fetching, processing, and converting game data

use crate::config::Config;
use crate::data_fetcher::cache::{
    cache_detailed_game_data, cache_goal_events_data, cache_players,
    cache_players_with_disambiguation, get_cached_detailed_game_data, get_cached_goal_events_data,
    get_cached_players,
    persistence::{PLAYER_NAME_STORE, PlayerName},
};
use crate::data_fetcher::models::{
    DayGames, DetailedGame, DetailedGameResponse, GameData, GoalEvent, GoalEventData, Player,
    ScheduleApiGame, ScheduleGame, ScheduleResponse, ScheduleTeam,
};
use crate::data_fetcher::player_names::format_for_display;
use crate::data_fetcher::processors::{
    create_basic_goal_events, create_goal_events_with_rosters, determine_game_status, format_time,
    process_goal_events,
};
use crate::error::AppError;
use crate::teletext_ui::ScoreType;
use futures;
use reqwest::Client;
use std::collections::HashMap;
use tracing::{debug, error, info, warn};

// Import from sibling modules
use super::date_logic::parse_date_and_season;
use super::fetch_utils::fetch;
use super::tournament_logic::{
    TournamentGames, TournamentType, fetch_tournament_games, fetch_tournament_games_with_failures,
    historical_tournaments_for_month,
};
use super::urls::build_game_url;
use crate::data_fetcher::models::calendar::season_for_date;

/// Helper function to extract team name from a ScheduleTeam, with fallback logic.
/// Returns the team_name if available, otherwise team_placeholder, or "Unknown" as last resort.
pub(super) fn get_team_name(team: &ScheduleTeam) -> &str {
    team.team_name
        .as_deref()
        .or(team.team_placeholder.as_deref())
        .unwrap_or("Unknown")
}

/// Returns true if the name is a real team name: non-empty and not a
/// placeholder-style code like "RS5".
fn is_real_name(name: &Option<String>) -> bool {
    name.as_ref()
        .is_some_and(|n| !n.is_empty() && !is_placeholder_name(n))
}

/// Label for a side whose team is not yet determined.
///
/// Preseason tournaments name the slot in `teamPlaceholder` (e.g. "? #2" for
/// the second seed), which is what liiga.fi shows and what makes otherwise
/// identical TBA matchups tellable apart. Bracket codes ("RS5", "QF2") are
/// rejected — they read as noise — as is a missing label, both yielding "?".
fn undetermined_label(team: &ScheduleTeam) -> &str {
    team.team_placeholder
        .as_deref()
        .map(str::trim)
        .filter(|placeholder| !placeholder.is_empty() && !is_placeholder_name(placeholder))
        .unwrap_or("?")
}

/// Detects placeholder-style team names like "RS5", "QF1", "SF2", etc.
/// These are short uppercase codes followed by digits that the API uses
/// for not-yet-determined playoff matchups.
fn is_placeholder_name(name: &str) -> bool {
    let trimmed = name.trim();
    if trimmed.len() > 6 || trimmed.is_empty() {
        return false;
    }
    let mut saw_alpha = false;
    let mut saw_digit = false;
    for ch in trimmed.chars() {
        if ch.is_ascii_uppercase() && !saw_digit {
            saw_alpha = true;
        } else if ch.is_ascii_digit() && saw_alpha {
            saw_digit = true;
        } else {
            return false;
        }
    }
    saw_alpha && saw_digit
}

/// Processes a single game and returns GameData.
pub(super) async fn process_single_game(
    client: &Client,
    config: &Config,
    game: ScheduleGame,
    game_idx: usize,
    response_idx: usize,
) -> Result<GameData, AppError> {
    let home_real = is_real_name(&game.home_team.team_name);
    let away_real = is_real_name(&game.away_team.team_name);
    // Playoff-type games with any undetermined side stay hidden: their
    // bracket codes ("RS5", "QF2") carry meaning and the matchup isn't set.
    // Elsewhere (practice/preseason tournaments) an undetermined side shows the
    // API's slot label, so e.g. a PITSITURNAUS bracket lists as "? #2 - ? #1".
    // Only games with nothing to show on either side are hidden.
    let is_playoff_serie = matches!(
        game.serie.to_ascii_lowercase().as_str(),
        "playoffs" | "playout" | "qualifications"
    );
    let home_team_name = if home_real {
        get_team_name(&game.home_team)
    } else {
        undetermined_label(&game.home_team)
    };
    let away_team_name = if away_real {
        get_team_name(&game.away_team)
    } else {
        undetermined_label(&game.away_team)
    };
    let is_placeholder = if is_playoff_serie {
        !home_real || !away_real
    } else {
        // Both sides unknown and neither carries a readable slot label: the row
        // would read "? - ?" and tell the reader nothing.
        !home_real && !away_real && home_team_name == "?" && away_team_name == "?"
    };

    // Short-circuit games with any undetermined side — there are no rosters or
    // goals to fetch yet, whether or not the game ends up displayed.
    if !home_real || !away_real {
        debug!(
            "Skipping detail fetch for undetermined game: {} vs {} (hidden: {is_placeholder})",
            home_team_name, away_team_name
        );
        return Ok(GameData {
            home_team: home_team_name.to_string(),
            away_team: away_team_name.to_string(),
            time: format_time(&game.start).unwrap_or_else(|e| {
                warn!(
                    "Failed to format time for placeholder game #{} in response #{}: {e}",
                    game_idx + 1,
                    response_idx + 1
                );
                String::new()
            }),
            result: format!("{}-{}", game.home_team.goals, game.away_team.goals),
            score_type: ScoreType::Scheduled,
            is_overtime: false,
            is_shootout: false,
            serie: game.serie,
            goal_events: vec![],
            played_time: game.game_time,
            start: game.start.clone(),
            play_off_phase: game.play_off_phase,
            play_off_pair: game.play_off_pair,
            play_off_req_wins: game.play_off_req_wins,
            series_score: None,
            is_placeholder,
        });
    }

    // Use enhanced game state detection for time formatting
    let (score_type, is_overtime, is_shootout) = determine_game_status(&game);

    let time = if matches!(score_type, ScoreType::Scheduled) {
        format_time(&game.start).unwrap_or_else(|e| {
            warn!(
                "Failed to format time for game #{} in response #{}: {e}",
                game_idx + 1,
                response_idx + 1
            );
            String::new()
        })
    } else {
        String::new()
    };

    let result = format!("{}-{}", game.home_team.goals, game.away_team.goals);

    // Try to get goal events, checking persistent player name store first for completed games
    let goal_events = if game.ended {
        if let Some(cached_players) = PLAYER_NAME_STORE
            .get_players(
                game.home_team.team_id.as_deref(),
                game.away_team.team_id.as_deref(),
            )
            .await
        {
            debug!(
                "Game ID {}: using persistent player name cache ({} players)",
                game.id,
                cached_players.len()
            );
            process_goal_events(&game, &cached_players)
        } else {
            resolve_goal_events_with_roster(client, config, &game, &score_type).await
        }
    } else {
        resolve_goal_events_with_roster(client, config, &game, &score_type).await
    };

    Ok(GameData {
        home_team: home_team_name.to_string(),
        away_team: away_team_name.to_string(),
        time,
        result,
        score_type,
        is_overtime,
        is_shootout,
        serie: game.serie,
        goal_events,
        played_time: game.game_time,
        start: game.start.clone(),
        play_off_phase: game.play_off_phase,
        play_off_pair: game.play_off_pair,
        play_off_req_wins: game.play_off_req_wins,
        series_score: None,
        is_placeholder,
    })
}

/// Persists raw player names from rosters into the player name store, keyed by team.
///
/// Names are stored unformatted; the store disambiguates on read so that a
/// player's display name tracks the full accumulated roster rather than the
/// single game that happened to cache them first.
async fn persist_team_rosters(
    home_team_id: Option<&str>,
    away_team_id: Option<&str>,
    home_roster: &[Player],
    away_roster: &[Player],
) {
    let to_names = |roster: &[Player]| -> HashMap<i64, PlayerName> {
        roster
            .iter()
            .map(|p| (p.id, PlayerName::new(&p.first_name, &p.last_name)))
            .collect()
    };

    if let Some(team_id) = home_team_id {
        PLAYER_NAME_STORE
            .insert_team(team_id, to_names(home_roster))
            .await;
    } else if !home_roster.is_empty() {
        debug!(
            "Cannot persist home team roster ({} players): team_id is None",
            home_roster.len()
        );
    }
    if let Some(team_id) = away_team_id {
        PLAYER_NAME_STORE
            .insert_team(team_id, to_names(away_roster))
            .await;
    } else if !away_roster.is_empty() {
        debug!(
            "Cannot persist away team roster ({} players): team_id is None",
            away_roster.len()
        );
    }
}

/// Turns a freshly obtained roster into goal events, routing through the player
/// name store so live and finished games share one disambiguation scope.
///
/// Falls back to disambiguating against this game's roster alone when the store
/// cannot serve the pair — which happens only when a team ID is missing.
async fn goal_events_from_roster(
    game: &ScheduleGame,
    home_roster: &[Player],
    away_roster: &[Player],
) -> Vec<GoalEventData> {
    persist_team_rosters(
        game.home_team.team_id.as_deref(),
        game.away_team.team_id.as_deref(),
        home_roster,
        away_roster,
    )
    .await;

    if let Some(names) = PLAYER_NAME_STORE
        .get_players(
            game.home_team.team_id.as_deref(),
            game.away_team.team_id.as_deref(),
        )
        .await
    {
        return process_goal_events(game, &names);
    }

    debug!(
        "Game ID {}: player name store unavailable, disambiguating against this game's roster",
        game.id
    );
    create_goal_events_with_rosters(game, home_roster, away_roster)
}

/// Resolves goal events using roster data from cache or API, populating the
/// persistent player name store along the way.
async fn resolve_goal_events_with_roster(
    client: &Client,
    config: &Config,
    game: &ScheduleGame,
    score_type: &ScoreType,
) -> Vec<GoalEventData> {
    // Check in-memory detailed game cache first
    if let Some(cached_detailed) = get_cached_detailed_game_data(game.season, game.id).await {
        return goal_events_from_roster(
            game,
            &cached_detailed.home_team_players,
            &cached_detailed.away_team_players,
        )
        .await;
    }

    // Try to fetch detailed game data for roster-based disambiguation
    let should_fetch_roster = !matches!(score_type, ScoreType::Scheduled)
        && (!game.home_team.goal_events.is_empty() || !game.away_team.goal_events.is_empty());

    // No delay between roster fetches: process_response_games runs at most
    // 3 games at once, and fetch() backs off on 429
    if should_fetch_roster {
        let game_url = build_game_url(&config.api_domain, game.season, game.id);

        match fetch::<DetailedGameResponse>(client, &game_url).await {
            Ok(detailed_response) => {
                debug!(
                    "Game ID {}: fetched roster ({} home, {} away players)",
                    game.id,
                    detailed_response.home_team_players.len(),
                    detailed_response.away_team_players.len()
                );

                let is_live = detailed_response.game.started && !detailed_response.game.ended;
                cache_detailed_game_data(game.season, game.id, detailed_response.clone(), is_live)
                    .await;

                goal_events_from_roster(
                    game,
                    &detailed_response.home_team_players,
                    &detailed_response.away_team_players,
                )
                .await
            }
            Err(e) => {
                warn!(
                    "Game ID {}: Failed to fetch roster data, using scorer-only disambiguation: {}",
                    game.id, e
                );
                create_basic_goal_events(game, &config.api_domain).await
            }
        }
    } else {
        create_basic_goal_events(game, &config.api_domain).await
    }
}

/// Processes all games in a single response with rate limiting to avoid API throttling.
///
/// Uses a semaphore to limit concurrent detailed game API requests to 3 at a time,
/// preventing 429 rate limit errors when processing multiple games.
pub(super) async fn process_response_games(
    client: &Client,
    config: &Config,
    response: &ScheduleResponse,
    response_idx: usize,
) -> Result<Vec<GameData>, AppError> {
    if response.games.is_empty() {
        return Ok(Vec::new());
    }

    debug!(
        "Processing response #{} with {} games",
        response_idx + 1,
        response.games.len()
    );

    // Create a semaphore to limit concurrent API requests
    // This prevents overwhelming the API with too many simultaneous requests
    use std::sync::Arc;
    use tokio::sync::Semaphore;

    let semaphore = Arc::new(Semaphore::new(3)); // Max 3 concurrent requests

    let game_futures: Vec<_> = response
        .games
        .clone()
        .into_iter()
        .enumerate()
        .map(|(game_idx, game)| {
            let client = client.clone();
            let config = config.clone();
            let sem = Arc::clone(&semaphore);

            async move {
                // Acquire semaphore permit before making request
                let _permit = sem.acquire().await.unwrap();

                process_single_game(&client, &config, game, game_idx, response_idx).await
            }
        })
        .collect();

    let games = futures::future::try_join_all(game_futures).await?;
    Ok(games)
}

/// Processes games from all responses and returns a flat list of GameData.
pub(super) async fn process_games(
    client: &Client,
    config: &Config,
    response_data: Vec<ScheduleResponse>,
) -> Result<Vec<GameData>, AppError> {
    let mut all_games = Vec::new();

    if response_data.is_empty() {
        return Ok(all_games);
    }

    for (i, response) in response_data.iter().enumerate() {
        let games = process_response_games(client, config, response, i).await?;
        all_games.extend(games);
    }

    debug!("Total games processed: {}", all_games.len());
    Ok(all_games)
}

/// Fetches detailed game data including goal events for a specific game.
/// Uses caching to improve performance and reduce API calls.
/// This function is disabled in normal operation but preserved for testing.
#[cfg_attr(not(test), allow(dead_code))]
pub(super) async fn fetch_game_data(
    client: &Client,
    config: &Config,
    season: i32,
    game_id: i32,
) -> Result<Vec<GoalEventData>, AppError> {
    // Check goal events cache first
    if let Some(cached_events) = get_cached_goal_events_data(season, game_id).await {
        return Ok(cached_events);
    }

    // Check detailed game cache
    if let Some(cached_response) = get_cached_detailed_game_data(season, game_id).await {
        let events = process_game_response_with_cache(cached_response, game_id).await;
        return Ok(events);
    }

    let url = build_game_url(&config.api_domain, season, game_id);

    let game_response: DetailedGameResponse = match fetch(client, &url).await {
        Ok(response) => response,
        Err(e) => {
            error!("Failed to fetch game ID {game_id}: {e}");

            // Transform API not found errors to game-specific errors
            return match &e {
                AppError::ApiNotFound { .. } => Err(AppError::api_game_not_found(game_id, season)),
                _ => Err(e),
            };
        }
    };

    // Cache the detailed game response
    let is_live_game = game_response.game.started && !game_response.game.ended;
    cache_detailed_game_data(season, game_id, game_response.clone(), is_live_game).await;

    // Process the response and cache the goal events
    let events = process_game_response_with_cache(game_response, game_id).await;
    cache_goal_events_data(season, game_id, events.clone(), is_live_game).await;

    Ok(events)
}

/// Helper function to process game response with player caching and team-scoped disambiguation
#[cfg_attr(not(test), allow(dead_code))]
pub(super) async fn process_game_response_with_cache(
    game_response: DetailedGameResponse,
    game_id: i32,
) -> Vec<GoalEventData> {
    // Check player cache first
    if let Some(cached_players) = get_cached_players(game_id).await {
        return process_goal_events(&game_response.game, &cached_players);
    }

    let mut home_players = HashMap::new();
    let mut away_players = HashMap::new();

    // Process home team players with error handling for missing data
    for player in &game_response.home_team_players {
        if player.first_name.trim().is_empty() && player.last_name.trim().is_empty() {
            warn!("Player {} has empty name, skipping", player.id);
            continue;
        }

        let first_name = if player.first_name.trim().is_empty() {
            String::new()
        } else {
            player.first_name.clone()
        };

        let last_name = if player.last_name.trim().is_empty() {
            warn!("Player {} has empty last name, using fallback", player.id);
            format!("Player{}", player.id)
        } else {
            player.last_name.clone()
        };

        home_players.insert(player.id, (first_name, last_name));
    }

    // Process away team players with error handling for missing data
    for player in &game_response.away_team_players {
        if player.first_name.trim().is_empty() && player.last_name.trim().is_empty() {
            warn!("Player {} has empty name, skipping", player.id);
            continue;
        }

        let first_name = if player.first_name.trim().is_empty() {
            String::new()
        } else {
            player.first_name.clone()
        };

        let last_name = if player.last_name.trim().is_empty() {
            warn!("Player {} has empty last name, using fallback", player.id);
            format!("Player{}", player.id)
        } else {
            player.last_name.clone()
        };

        away_players.insert(player.id, (first_name, last_name));
    }

    // Apply team-scoped disambiguation and cache the results
    cache_players_with_disambiguation(game_id, home_players, away_players).await;

    // Get the disambiguated names from cache for processing
    let disambiguated_players = match get_cached_players(game_id).await {
        Some(players) => players,
        None => {
            error!(
                "Failed to retrieve cached player data for game ID {} after disambiguation caching. This should not happen.",
                game_id
            );
            // Fallback: create basic player names without disambiguation
            let mut fallback_players = HashMap::new();
            for player in &game_response.home_team_players {
                if !player.last_name.trim().is_empty() {
                    fallback_players.insert(player.id, format_for_display(&player.last_name));
                } else {
                    fallback_players.insert(player.id, format!("Player{}", player.id));
                }
            }
            for player in &game_response.away_team_players {
                if !player.last_name.trim().is_empty() {
                    fallback_players.insert(player.id, format_for_display(&player.last_name));
                } else {
                    fallback_players.insert(player.id, format!("Player{}", player.id));
                }
            }
            fallback_players
        }
    };

    process_goal_events(&game_response.game, &disambiguated_players)
}

/// Filters games to match the requested date
pub(super) fn filter_games_by_date(
    games: Vec<ScheduleApiGame>,
    target_date: &str,
) -> Vec<ScheduleApiGame> {
    let matching_games: Vec<ScheduleApiGame> = games
        .into_iter()
        .filter(|game| {
            game.start
                .split('T')
                .next()
                .is_some_and(|date_part| date_part == target_date)
        })
        .collect();

    debug!(
        "Found {} games matching date {target_date}",
        matching_games.len()
    );

    matching_games
}

/// Converts a GoalEventData to GoalEvent with proper period and event_id handling
fn convert_goal_event_data_to_goal_event(
    event: &GoalEventData,
    detailed_game: &DetailedGame,
) -> GoalEvent {
    // Try to find the actual period and event_id from the detailed game data
    let (period, event_id) = find_period_and_event_id_for_goal(event, detailed_game);

    GoalEvent {
        scorer_player_id: event.scorer_player_id,
        log_time: format!("{:02}:{:02}:00", event.minute / 60, event.minute % 60),
        game_time: event.minute * 60, // Convert back to seconds
        period,
        event_id,
        home_team_score: event.home_team_score,
        away_team_score: event.away_team_score,
        winning_goal: event.is_winning_goal,
        goal_types: event.goal_types.clone(),
        assistant_player_ids: vec![], // TODO: Extract from detailed game data if available
        video_clip_url: event.video_clip_url.clone(),
        scorer_player: None,
    }
}

/// Finds the actual period and event_id for a goal event from detailed game data
/// Falls back to defaults if the information is not available
fn find_period_and_event_id_for_goal(
    event: &GoalEventData,
    detailed_game: &DetailedGame,
) -> (i32, i32) {
    let game_time_seconds = event.minute * 60;

    // Try to determine period from game time and periods data
    let period = if !detailed_game.periods.is_empty() {
        detailed_game
            .periods
            .iter()
            .find(|p| game_time_seconds >= p.start_time && game_time_seconds <= p.end_time)
            .map(|p| p.index)
            .unwrap_or(1) // Default to period 1 if not found
    } else {
        1 // Default period if no period data available
    };

    // Try to find the actual event_id from the detailed game goal events
    let event_id = detailed_game
        .home_team
        .goal_events
        .iter()
        .chain(detailed_game.away_team.goal_events.iter())
        .find(|ge| {
            ge.scorer_player_id == event.scorer_player_id
                && ge.game_time == game_time_seconds
                && ge.home_team_score == event.home_team_score
                && ge.away_team_score == event.away_team_score
        })
        .map(|ge| ge.event_id)
        .unwrap_or(0); // Default event ID if not found

    (period, event_id)
}

/// Helper to convert goal events for a team
fn convert_goal_events_for_team(
    goal_events: &[GoalEventData],
    is_home_team: bool,
    detailed_game: &DetailedGame,
) -> Vec<GoalEvent> {
    goal_events
        .iter()
        .filter(|event| event.is_home_team == is_home_team)
        .map(|event| convert_goal_event_data_to_goal_event(event, detailed_game))
        .collect()
}

/// Helper to build a ScheduleTeam from API and detailed data
fn build_schedule_team_from_api_and_detailed(
    team_name: String,
    goals: i32,
    start_time: String,
    goal_events: Vec<GoalEvent>,
) -> ScheduleTeam {
    ScheduleTeam {
        team_id: None,
        team_placeholder: None,
        team_name: Some(team_name),
        goals,
        time_out: None,
        powerplay_instances: 0,
        powerplay_goals: 0,
        short_handed_instances: 0,
        short_handed_goals: 0,
        ranking: None,
        game_start_date_time: Some(start_time),
        goal_events,
    }
}

/// Converts a ScheduleApiGame to a ScheduleGame with full details
async fn convert_api_game_to_schedule_game(
    client: &Client,
    config: &Config,
    api_game: ScheduleApiGame,
    season: i32,
) -> ScheduleGame {
    let start_time = api_game.start.clone();

    // 1. Fetch detailed game data. If that fails, keep the score the schedule
    // already gave us rather than 0-0. The goals then get unknown scorers.
    let Some(detailed_game_data) =
        fetch_detailed_game_data_for_historical_game(client, config, season, api_game.id).await
    else {
        let home_team = build_schedule_team_from_api_and_detailed(
            api_game.home_team_name.clone(),
            api_game.home_team_goals,
            start_time.clone(),
            Vec::new(),
        );
        let away_team = build_schedule_team_from_api_and_detailed(
            api_game.away_team_name.clone(),
            api_game.away_team_goals,
            start_time.clone(),
            Vec::new(),
        );
        return schedule_game_from_api_game(api_game, home_team, away_team);
    };

    // 2. Create a player name mapping from the resolved goal events to preserve player names
    // Only cache if we don't already have player data (to avoid overwriting detailed disambiguation)
    if get_cached_players(api_game.id).await.is_none() {
        // Format the names properly for teletext display (last name only, properly capitalized)
        let mut player_names = HashMap::new();
        for event in &detailed_game_data.goal_events {
            let formatted_name = format_for_display(&event.scorer_name);
            player_names.insert(event.scorer_player_id, formatted_name);
        }

        // 3. Cache the player names for this game so they're available during later processing
        cache_players(api_game.id, player_names).await;
    }

    // 4. Convert goal events for home and away teams
    let home_goal_events = convert_goal_events_for_team(
        &detailed_game_data.goal_events,
        true,
        &detailed_game_data.detailed_game,
    );
    let away_goal_events = convert_goal_events_for_team(
        &detailed_game_data.goal_events,
        false,
        &detailed_game_data.detailed_game,
    );

    // 5. Build ScheduleTeam structs
    let home_team = build_schedule_team_from_api_and_detailed(
        api_game.home_team_name.clone(),
        detailed_game_data.home_goals,
        start_time.clone(),
        home_goal_events,
    );
    let away_team = build_schedule_team_from_api_and_detailed(
        api_game.away_team_name.clone(),
        detailed_game_data.away_goals,
        start_time.clone(),
        away_goal_events,
    );

    schedule_game_from_api_game(api_game, home_team, away_team)
}

/// Builds a ScheduleGame from a schedule API game and its two teams. Shared by
/// the normal path and the fallback used when the detail fetch fails.
fn schedule_game_from_api_game(
    api_game: ScheduleApiGame,
    home_team: ScheduleTeam,
    away_team: ScheduleTeam,
) -> ScheduleGame {
    let tournament = TournamentType::from_serie(api_game.serie);

    ScheduleGame {
        id: api_game.id,
        season: api_game.season,
        start: api_game.start,
        end: None, // Not available in schedule API
        home_team,
        away_team,
        finished_type: api_game.finished_type,
        started: api_game.started,
        ended: api_game.ended,
        game_time: api_game.game_time.unwrap_or(0),
        serie: tournament.as_str().to_string(),
        play_off_phase: api_game.play_off_phase,
        play_off_pair: api_game.play_off_pair,
        play_off_req_wins: api_game.play_off_req_wins,
    }
}

/// Fetches games for a specific date from a historical season using the schedule endpoint.
/// This is used when the date-based games endpoint doesn't support historical data.
///
/// Returns an error when no games were found and a tournament failed, because
/// its games may be the ones that are missing.
pub(super) async fn fetch_historical_games(
    client: &Client,
    config: &Config,
    date: &str,
) -> Result<DayGames, AppError> {
    info!("Fetching historical games for date: {date}");

    // August practice games belong to the season they open, so split seasons
    // at July like the calendar (page 224) does. `parse_date_and_season`
    // splits at September and would look for them a season too early.
    let (_, month, september_season) = parse_date_and_season(date);
    let season =
        jiff::civil::Date::strptime("%Y-%m-%d", date).map_or(september_season, season_for_date);

    // Determine which tournaments to check based on the month
    let tournaments = historical_tournaments_for_month(month);

    // Fetch games from all relevant tournaments
    let TournamentGames {
        games: all_schedule_games,
        mut failed,
    } = fetch_tournament_games_with_failures(client, config, &tournaments, season).await?;
    let day_games = |games, complete| DayGames {
        games,
        date: date.to_string(),
        complete,
    };

    // Check if any games have playoff data before cloning for series calculation
    let has_playoff_games = all_schedule_games
        .iter()
        .any(|g| g.play_off_phase.is_some());
    let full_schedule = if has_playoff_games {
        Some(all_schedule_games.clone())
    } else {
        None
    };

    // Filter games to match the requested date
    let matching_games = filter_games_by_date(all_schedule_games, date);

    if matching_games.is_empty() {
        debug!("No games on {date} in the fetched schedules of season {season}");
        return match failed.pop() {
            Some((_, error)) => Err(error),
            None => Ok(day_games(Vec::new(), true)),
        };
    }

    // Convert ScheduleApiGame to ScheduleGame format with detailed data
    use futures::future::join_all;
    let conversion_futures = matching_games
        .into_iter()
        .map(|api_game| convert_api_game_to_schedule_game(client, config, api_game, season));
    let schedule_games = join_all(conversion_futures).await;

    // Create a ScheduleResponse with the filtered games
    let schedule_response = ScheduleResponse {
        games: schedule_games,
        previous_game_date: None,
        next_game_date: None,
    };

    // Process the games using the existing logic
    let response_data = vec![schedule_response];
    let mut games = process_games(client, config, response_data).await?;

    // Calculate series scores for playoff games
    if let Some(ref schedule) = full_schedule
        && games.iter().any(|g| g.play_off_phase.is_some())
    {
        use crate::data_fetcher::processors::playoff_series::calculate_series_scores;
        calculate_series_scores(schedule, &mut games, date);
    }

    Ok(day_games(games, failed.is_empty()))
}

/// Fills in playoff series scores for games from the date-based games endpoint.
///
/// That endpoint carries no series standings, so this counts wins from the
/// season schedule of the tournaments that are played as series. Does nothing
/// when no game is a playoff game. Dates served by the schedule endpoint (past
/// seasons and past playoffs) get their series scores in
/// [`fetch_historical_games`], which already has the full schedule.
///
/// The scores are optional: if the schedule cannot be fetched in time, the
/// games are shown without them.
pub(super) async fn add_series_scores(
    client: &Client,
    config: &Config,
    games: &mut [GameData],
    date: &str,
) {
    // The games endpoint sends phase 0 for regular-season games; real playoff
    // phases start at 1.
    if !games
        .iter()
        .any(|g| g.play_off_phase.is_some_and(|p| p > 0))
    {
        return;
    }

    let (_, _, season) = parse_date_and_season(date);
    let series_tournaments = [
        TournamentType::Playoffs,
        TournamentType::Playout,
        TournamentType::Qualifications,
    ];
    let time_limit =
        std::time::Duration::from_secs(crate::constants::SERIES_SCORE_FETCH_TIMEOUT_SECONDS);
    let mut schedule = match tokio::time::timeout(
        time_limit,
        fetch_tournament_games(client, config, &series_tournaments, season),
    )
    .await
    {
        Ok(Ok(schedule)) => schedule,
        Ok(Err(e)) => {
            warn!("Playoff schedule fetch failed: {e}; series scores are not shown");
            return;
        }
        Err(_) => {
            warn!("Playoff schedule fetch took over {time_limit:?}; series scores are not shown");
            return;
        }
    };
    if schedule.is_empty() {
        warn!("No playoff schedule for season {season}; series scores are not shown");
        return;
    }

    apply_final_results_to_schedule(&mut schedule, games);

    use crate::data_fetcher::processors::playoff_series::calculate_series_scores;
    calculate_series_scores(&schedule, games, date);
}

/// Copies the results of finished games onto their schedule entries.
///
/// The schedule is cached much longer than the games, so a game that just
/// ended may still be unfinished there. Without this, the series score would
/// not count that game until the schedule cache expires.
fn apply_final_results_to_schedule(schedule: &mut [ScheduleApiGame], games: &[GameData]) {
    for game in games.iter().filter(|g| g.score_type == ScoreType::Final) {
        let Some((home_goals, away_goals)) = game
            .result
            .split_once('-')
            .and_then(|(home, away)| Some((home.trim().parse().ok()?, away.trim().parse().ok()?)))
        else {
            continue;
        };
        if let Some(entry) = schedule
            .iter_mut()
            .find(|s| s.home_team_name == game.home_team && s.start == game.start)
        {
            entry.started = true;
            entry.ended = true;
            entry.home_team_goals = home_goals;
            entry.away_team_goals = away_goals;
        }
    }
}

/// Fetches detailed game data for a historical game to get actual scores and goal events.
/// Returns `None` if the fetch fails, so the caller can fall back to the schedule's score.
async fn fetch_detailed_game_data_for_historical_game(
    client: &Client,
    config: &Config,
    season: i32,
    game_id: i32,
) -> Option<DetailedGameData> {
    let url = build_game_url(&config.api_domain, season, game_id);

    match fetch::<DetailedGameResponse>(client, &url).await {
        Ok(response) => {
            // Process goal events to get scorer information with player lookup
            let goal_events = process_goal_events_for_historical_game_with_players(
                &response.game,
                &response.home_team_players,
                &response.away_team_players,
            )
            .await;

            Some(DetailedGameData {
                home_goals: response.game.home_team.goals,
                away_goals: response.game.away_team.goals,
                goal_events,
                detailed_game: response.game,
            })
        }
        Err(e) => {
            warn!(
                "Failed to fetch detailed game data for game ID {game_id}: {e}. Using the schedule's score with unknown scorers."
            );
            None
        }
    }
}

/// Process goal events for historical games to extract scorer information with player lookup
/// Uses the player data from the detailed game response to resolve actual player names
pub(super) async fn process_goal_events_for_historical_game_with_players(
    game: &DetailedGame,
    home_team_players: &[Player],
    away_team_players: &[Player],
) -> Vec<GoalEventData> {
    let mut all_goal_events = Vec::new();

    // Create player lookup maps for efficient name resolution
    let home_player_map: HashMap<i64, &Player> = home_team_players
        .iter()
        .map(|player| (player.id, player))
        .collect();
    let away_player_map: HashMap<i64, &Player> = away_team_players
        .iter()
        .map(|player| (player.id, player))
        .collect();

    // Helper function to get player name with fallback
    let get_player_name = |player_id: i64, player_map: &HashMap<i64, &Player>| {
        player_map
            .get(&player_id)
            .map(|player| format!("{} {}", player.first_name, player.last_name))
            .unwrap_or_else(|| format!("Player {player_id}"))
    };

    // Process home team goal events
    for event in &game.home_team.goal_events {
        let scorer_name = get_player_name(event.scorer_player_id, &home_player_map);
        let goal_event = GoalEventData {
            scorer_player_id: event.scorer_player_id,
            scorer_name,
            minute: event.game_time / 60, // Convert seconds to minutes
            home_team_score: event.home_team_score,
            away_team_score: event.away_team_score,
            is_winning_goal: event.winning_goal,
            goal_types: event.goal_types.clone(),
            is_home_team: true,
            video_clip_url: event.video_clip_url.clone(),
        };
        all_goal_events.push(goal_event);
    }

    // Process away team goal events
    for event in &game.away_team.goal_events {
        let scorer_name = get_player_name(event.scorer_player_id, &away_player_map);
        let goal_event = GoalEventData {
            scorer_player_id: event.scorer_player_id,
            scorer_name,
            minute: event.game_time / 60, // Convert seconds to minutes
            home_team_score: event.home_team_score,
            away_team_score: event.away_team_score,
            is_winning_goal: event.winning_goal,
            goal_types: event.goal_types.clone(),
            is_home_team: false,
            video_clip_url: event.video_clip_url.clone(),
        };
        all_goal_events.push(goal_event);
    }

    // Sort by game time
    all_goal_events.sort_by_key(|event| event.minute);
    all_goal_events
}

/// Enhanced struct to hold game data including goal events and detailed game information
struct DetailedGameData {
    home_goals: i32,
    away_goals: i32,
    goal_events: Vec<GoalEventData>,
    detailed_game: DetailedGame,
}

#[cfg(test)]
mod tests {
    use super::*;

    // --- is_placeholder_name tests ---

    #[test]
    fn test_is_placeholder_name_typical_codes() {
        assert!(is_placeholder_name("RS5"));
        assert!(is_placeholder_name("RS12"));
        assert!(is_placeholder_name("QF1"));
        assert!(is_placeholder_name("SF2"));
        assert!(is_placeholder_name("F1"));
    }

    #[test]
    fn test_is_placeholder_name_real_team_names() {
        assert!(!is_placeholder_name("HIFK Helsinki"));
        assert!(!is_placeholder_name("TPS Turku"));
        assert!(!is_placeholder_name("Kärpät"));
        assert!(!is_placeholder_name("Ilves"));
        assert!(!is_placeholder_name("JYP"));
    }

    #[test]
    fn test_is_placeholder_name_edge_cases() {
        assert!(!is_placeholder_name(""));
        assert!(!is_placeholder_name("   "));
        assert!(!is_placeholder_name("123")); // digits only
        assert!(!is_placeholder_name("ABC")); // letters only
        assert!(!is_placeholder_name("5RS")); // digit before letters
        assert!(!is_placeholder_name("RS5extra")); // too long / has lowercase
    }

    // --- has_real_teams tests ---

    fn make_team(team_name: Option<&str>, placeholder: Option<&str>) -> ScheduleTeam {
        ScheduleTeam {
            team_id: None,
            team_placeholder: placeholder.map(|s| s.to_string()),
            team_name: team_name.map(|s| s.to_string()),
            goals: 0,
            time_out: None,
            powerplay_instances: 0,
            powerplay_goals: 0,
            short_handed_instances: 0,
            short_handed_goals: 0,
            ranking: None,
            game_start_date_time: None,
            goal_events: vec![],
        }
    }

    fn make_game(home: ScheduleTeam, away: ScheduleTeam) -> ScheduleGame {
        make_game_with_serie(home, away, "playoffs")
    }

    fn make_game_with_serie(home: ScheduleTeam, away: ScheduleTeam, serie: &str) -> ScheduleGame {
        ScheduleGame {
            id: 1,
            season: 2024,
            start: "2024-01-15T18:30:00Z".to_string(),
            end: None,
            home_team: home,
            away_team: away,
            finished_type: None,
            started: false,
            ended: false,
            game_time: 0,
            serie: serie.to_string(),
            play_off_phase: None,
            play_off_pair: None,
            play_off_req_wins: None,
        }
    }

    #[test]
    fn test_is_real_name() {
        assert!(is_real_name(&Some("HIFK Helsinki".to_string())));
        assert!(is_real_name(&Some("TPS Turku".to_string())));
        assert!(!is_real_name(&None));
        assert!(!is_real_name(&Some("".to_string())));
        // Placeholder-style bracket codes in the team_name field are not real
        assert!(!is_real_name(&Some("RS5".to_string())));
        assert!(!is_real_name(&Some("QF1".to_string())));
    }

    #[tokio::test]
    async fn test_half_known_playoff_game_stays_hidden() {
        // Playoff bracket codes ("RS5", "SF2") carry bracket meaning; a
        // half-known playoff matchup stays hidden until both teams are set,
        // never rendered as "Team - ?".
        let game = make_game(
            make_team(Some("RS5"), None),
            make_team(Some("TPS Turku"), None),
        );
        let client = reqwest::Client::new();
        let config = make_test_config();

        let result = process_single_game(&client, &config, game, 0, 0)
            .await
            .unwrap();

        assert!(
            result.is_placeholder,
            "half-known playoff games must stay hidden"
        );
    }

    // --- partially known games (one side TBA) ---

    fn make_test_config() -> crate::config::Config {
        crate::config::Config {
            api_domain: "http://localhost:0".to_string(),
            log_file_path: None,
            http_timeout_seconds: 1,
            ..Config::default()
        }
    }

    #[tokio::test]
    async fn test_partially_known_practice_game_is_shown_with_slot_label() {
        // Preseason placement games (e.g. Pitsiturnaus) have a real home team
        // but a TBA opponent ("? #1"). They must be rendered, not hidden.
        for serie in ["PRACTICE", "PITSITURNAUS"] {
            let game = make_game_with_serie(
                make_team(Some("Ilves"), None),
                make_team(None, Some("? #1")),
                serie,
            );
            let client = reqwest::Client::new();
            let config = make_test_config();

            let result = process_single_game(&client, &config, game, 0, 0)
                .await
                .unwrap();

            assert!(
                !result.is_placeholder,
                "a {serie} game with one known team must not be hidden"
            );
            assert_eq!(result.home_team, "Ilves");
            // The API's slot label is kept rather than flattened to "?"
            assert_eq!(result.away_team, "? #1");
        }
    }

    #[tokio::test]
    async fn test_preseason_game_with_two_slot_labels_is_shown() {
        // The PITSITURNAUS bracket lists its unplayed rounds as "? #2 - ? #1".
        // liiga.fi shows these, and the seed numbers tell the rounds apart.
        let game = make_game_with_serie(
            make_team(None, Some("? #2")),
            make_team(None, Some("? #1")),
            "PITSITURNAUS",
        );
        let client = reqwest::Client::new();
        let config = make_test_config();

        let result = process_single_game(&client, &config, game, 0, 0)
            .await
            .unwrap();

        assert!(!result.is_placeholder);
        assert_eq!(result.home_team, "? #2");
        assert_eq!(result.away_team, "? #1");
    }

    #[tokio::test]
    async fn test_preseason_game_with_bracket_codes_stays_hidden() {
        // Bracket codes are noise to a reader, so a non-playoff game carrying
        // only those on both sides is still hidden rather than shown as
        // "RS5 - QF2".
        let game = make_game_with_serie(
            make_team(None, Some("RS5")),
            make_team(None, Some("QF2")),
            "PITSITURNAUS",
        );
        let client = reqwest::Client::new();
        let config = make_test_config();

        let result = process_single_game(&client, &config, game, 0, 0)
            .await
            .unwrap();

        assert!(result.is_placeholder);
    }

    #[tokio::test]
    async fn test_preseason_game_with_no_labels_stays_hidden() {
        let game =
            make_game_with_serie(make_team(None, None), make_team(None, None), "PITSITURNAUS");
        let client = reqwest::Client::new();
        let config = make_test_config();

        let result = process_single_game(&client, &config, game, 0, 0)
            .await
            .unwrap();

        assert!(result.is_placeholder);
    }

    #[tokio::test]
    async fn test_playoff_game_with_slot_labels_stays_hidden() {
        // Playoff behaviour is unchanged: any undetermined side hides the game,
        // regardless of how readable its label is.
        let game = make_game_with_serie(
            make_team(Some("Ilves"), None),
            make_team(None, Some("? #1")),
            "playoffs",
        );
        let client = reqwest::Client::new();
        let config = make_test_config();

        let result = process_single_game(&client, &config, game, 0, 0)
            .await
            .unwrap();

        assert!(result.is_placeholder);
    }

    #[tokio::test]
    async fn test_fully_unknown_game_is_hidden() {
        // Playoff bracket codes on both sides ("RS5" vs "QF2") stay hidden.
        let game = make_game(make_team(None, Some("RS5")), make_team(None, Some("QF2")));
        let client = reqwest::Client::new();
        let config = make_test_config();

        let result = process_single_game(&client, &config, game, 0, 0)
            .await
            .unwrap();

        assert!(result.is_placeholder);
    }
}

use crate::config::Config;
use crate::data_fetcher::GameData;
use crate::data_fetcher::api::{create_http_client_with_timeout, fetch_regular_season_start_date};
use chrono::{DateTime, Datelike, Local, NaiveDate, Utc};
use reqwest::Client;
use std::sync::LazyLock;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

/// Calculates the number of days until the regular season starts.
/// Returns None if the regular season has already started or if we can't determine the start date.
/// Uses UTC internally for consistent calculations across timezone changes.
///
/// # Arguments
/// * `client` - HTTP client for API requests
/// * `config` - Configuration containing API domain
/// * `current_year` - Optional current year (defaults to current UTC year)
pub async fn calculate_days_until_regular_season(
    client: &Client,
    config: &Config,
    current_year: Option<i32>,
) -> Option<i64> {
    // Use UTC for consistent year calculation, convert to local for display logic
    let current_year = current_year.unwrap_or_else(|| Utc::now().with_timezone(&Local).year());

    // Try current year first
    match fetch_regular_season_start_date(client, config, current_year).await {
        Ok(Some(start_date)) => {
            // Parse the ISO 8601 date from the API
            if let Ok(season_start) = DateTime::parse_from_rfc3339(&start_date) {
                let today = Utc::now();
                let days_until =
                    (season_start.naive_utc().date() - today.naive_utc().date()).num_days();

                if days_until > 0 {
                    return Some(days_until);
                }
            }
        }
        Ok(None) => {
            // No games found for current year, try next year
        }
        Err(_) => {
            // API call failed, we can't determine the start date
            return None;
        }
    }

    // Try next year if current year failed or no games found
    match fetch_regular_season_start_date(client, config, current_year + 1).await {
        Ok(Some(start_date)) => {
            // Parse the ISO 8601 date from the API
            if let Ok(season_start) = DateTime::parse_from_rfc3339(&start_date) {
                let today = Utc::now();
                let days_until =
                    (season_start.naive_utc().date() - today.naive_utc().date()).num_days();

                if days_until > 0 {
                    return Some(days_until);
                }
            }
        }
        Ok(None) => {
            // No games found for next year either
        }
        Err(_) => {
            // API call failed, we can't determine the start date
            return None;
        }
    }

    // If all API calls failed or no valid dates found, return None
    None
}

/// Whether the games on the page call for a countdown to the regular season:
/// there are games, and none of them is a regular season game.
pub fn wants_season_countdown(games: &[GameData]) -> bool {
    !games.is_empty()
        && !games
            .iter()
            .any(|game| game.serie.eq_ignore_ascii_case("RUNKOSARJA"))
}

/// How long a countdown lookup is reused. The games page is rebuilt every 15
/// seconds during live games, and a failed lookup isn't in the HTTP cache.
const LOOKUP_REUSE_TIME: Duration = Duration::from_secs(10 * 60);

struct CountdownLookup {
    api_domain: String,
    made_at: Instant,
    made_on: NaiveDate,
    days: Option<i64>,
}

impl CountdownLookup {
    /// `today` is the UTC date, like in the day count: it changes at midnight.
    fn is_reusable(&self, api_domain: &str, today: NaiveDate) -> bool {
        self.api_domain == api_domain
            && self.made_on == today
            && self.made_at.elapsed() < LOOKUP_REUSE_TIME
    }
}

static LAST_LOOKUP: LazyLock<Mutex<Option<CountdownLookup>>> = LazyLock::new(|| Mutex::new(None));

#[cfg(test)]
async fn clear_last_lookup() {
    *LAST_LOOKUP.lock().await = None;
}

/// Days until the regular season starts, or `None` when it has started, isn't
/// published yet, or can't be fetched within `time_limit`. The page waits for
/// this, so the limit should be short.
pub async fn days_until_regular_season(config: &Config, time_limit: Duration) -> Option<i64> {
    let today = Utc::now().date_naive();
    let mut last_lookup = LAST_LOOKUP.lock().await;
    if let Some(lookup) = last_lookup.as_ref()
        && lookup.is_reusable(&config.api_domain, today)
    {
        return lookup.days;
    }

    let client = create_http_client_with_timeout(config.http_timeout_seconds).ok()?;
    let days = tokio::time::timeout(
        time_limit,
        calculate_days_until_regular_season(&client, config, None),
    )
    .await
    .unwrap_or_else(|_| {
        tracing::warn!("Season countdown skipped: the schedule took too long");
        None
    });
    *last_lookup = Some(CountdownLookup {
        api_domain: config.api_domain.clone(),
        made_at: Instant::now(),
        made_on: today,
        days,
    });
    days
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing_utils::TestDataBuilder;
    use serial_test::serial;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const TIME_LIMIT: Duration = Duration::from_secs(3);

    fn game_of(serie: &str) -> GameData {
        let mut game = TestDataBuilder::create_basic_game("TPS", "HIFK");
        game.serie = serie.to_string();
        game
    }

    #[test]
    fn countdown_is_for_days_with_only_other_than_regular_season_games() {
        assert!(!wants_season_countdown(&[]));
        assert!(wants_season_countdown(&[game_of("PRACTICE")]));
        // Games of past seasons spell the series in lower case
        for regular_season in ["RUNKOSARJA", "runkosarja"] {
            assert!(!wants_season_countdown(&[
                game_of("PRACTICE"),
                game_of(regular_season)
            ]));
        }
    }

    #[test]
    fn day_count_is_not_reused_on_the_next_day() {
        let today = Utc::now().date_naive();
        let lookup = CountdownLookup {
            api_domain: "https://api.test".to_string(),
            made_at: Instant::now(),
            made_on: today,
            days: Some(12),
        };

        assert!(lookup.is_reusable("https://api.test", today));
        assert!(!lookup.is_reusable("https://other.test", today));
        assert!(!lookup.is_reusable("https://api.test", today.succ_opt().unwrap()));
    }

    async fn config_for(server: &MockServer, response: ResponseTemplate) -> Config {
        crate::data_fetcher::cache::clear_all_caches().await;
        clear_last_lookup().await;
        Mock::given(method("GET"))
            .and(path("/schedule"))
            .respond_with(response)
            .mount(server)
            .await;
        Config {
            api_domain: server.uri(),
            ..Config::default()
        }
    }

    fn schedule_starting_in(days: i64) -> ResponseTemplate {
        let start = Utc::now() + chrono::Duration::days(days);
        ResponseTemplate::new(200).set_body_json(serde_json::json!([{
            "id": 1,
            "season": 2027,
            "start": start.to_rfc3339(),
            "homeTeamName": "TPS",
            "awayTeamName": "HIFK",
            "serie": 1,
            "finishedType": null,
            "started": false,
            "ended": false,
            "gameTime": null
        }]))
    }

    #[tokio::test]
    #[serial]
    async fn counts_days_with_the_configured_api() {
        let server = MockServer::start().await;
        crate::data_fetcher::cache::clear_all_caches().await;
        let config = config_for(&server, schedule_starting_in(12)).await;

        assert_eq!(
            days_until_regular_season(&config, TIME_LIMIT).await,
            Some(12)
        );
    }

    #[tokio::test]
    #[serial]
    async fn slow_schedule_does_not_hold_up_the_page() {
        let server = MockServer::start().await;
        crate::data_fetcher::cache::clear_all_caches().await;
        let slow = schedule_starting_in(12).set_delay(Duration::from_secs(5));
        let config = config_for(&server, slow).await;

        let asked = std::time::Instant::now();
        let days = days_until_regular_season(&config, Duration::from_millis(100)).await;

        assert_eq!(days, None);
        assert!(asked.elapsed() < Duration::from_secs(2));
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
    }

    #[tokio::test]
    #[serial]
    async fn unpublished_season_is_not_asked_for_on_every_page() {
        // During the playoffs the next season isn't published, and the games
        // page is rebuilt every 15 seconds
        let server = MockServer::start().await;
        crate::data_fetcher::cache::clear_all_caches().await;
        let config = config_for(&server, ResponseTemplate::new(404)).await;

        assert_eq!(days_until_regular_season(&config, TIME_LIMIT).await, None);
        let first = server.received_requests().await.unwrap().len();
        assert!(first > 0);
        assert_eq!(days_until_regular_season(&config, TIME_LIMIT).await, None);

        assert_eq!(server.received_requests().await.unwrap().len(), first);
    }
}

use crate::local_time;
use jiff::ZonedDateTime;

/// Determines whether to show today's games or yesterday's games.
/// Uses a consistent 12:00 (noon) local-time cutoff year-round for authentic teletext-style behavior.
///
/// The cutoff is evaluated in the system's local timezone; noon is treated as the instant the
/// local clock shows 12:00. This matches user expectations and is stable across DST transitions.
///
/// Before noon: Shows yesterday's games (morning preference)
/// After noon: Shows today's games
///
/// This provides consistent user experience regardless of season, allowing users to see
/// previous day's results in the morning and current day's games in the afternoon.
///
/// # Returns
///
/// `true` if today's games should be shown, `false` if yesterday's games should be shown.
///
/// # Examples
///
/// ```
/// use liiga_teletext::data_fetcher::processors::should_show_todays_games;
///
/// let show_today = should_show_todays_games();
/// if show_today {
///     println!("Showing today's games");
/// } else {
///     println!("Showing yesterday's games");
/// }
/// ```
pub fn should_show_todays_games() -> bool {
    should_show_todays_games_with_time(&local_time::now())
}

/// Determines whether to show today's games or yesterday's games based on a specific time.
/// This is a deterministic helper function that takes a local time and computes the noon cutoff.
///
/// # Arguments
///
/// * `now_local` - The local time to evaluate against the noon cutoff
///
/// # Returns
///
/// `true` if the given time is after noon (12:00), `false` if before noon
///
/// # Examples
///
/// ```
/// use liiga_teletext::data_fetcher::processors::should_show_todays_games_with_time;
/// use liiga_teletext::local_time;
///
/// let show_today = should_show_todays_games_with_time(&local_time::now());
/// ```
pub fn should_show_todays_games_with_time(now_local: &ZonedDateTime) -> bool {
    // Year-round cutoff at 12:00 local time (timezone-aware)
    let noon = now_local.date().at(12, 0, 0, 0);
    now_local
        .time_zone()
        .to_ambiguous_zoned_datetime(noon)
        .later() // if a clock change repeats noon, the second one counts
        .is_ok_and(|cutoff| *now_local >= cutoff)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_should_show_todays_games_deterministic_examples() {
        let today = local_time::today();

        let morning = today
            .at(11, 59, 59, 0)
            .to_zoned_datetime(local_time::zone())
            .unwrap();
        assert!(
            !should_show_todays_games_with_time(&morning),
            "Before noon should show yesterday's games"
        );

        let noon = today
            .at(12, 0, 0, 0)
            .to_zoned_datetime(local_time::zone())
            .unwrap();
        assert!(
            should_show_todays_games_with_time(&noon),
            "At/after noon should show today's games"
        );
    }

    #[test]
    fn test_should_show_todays_games_consistency() {
        // Multiple evaluations against the same captured time must be equal
        let now_local = local_time::now();
        let result1 = should_show_todays_games_with_time(&now_local);
        let result2 = should_show_todays_games_with_time(&now_local);
        assert_eq!(result1, result2);
    }

    #[test]
    fn test_noon_cutoff_behavior() {
        // Test that we use noon (12:00) cutoff year-round for consistent teletext behavior
        // This test is now deterministic by capturing the time once and using the helper function

        let now_local = local_time::now();
        let is_after_noon = now_local.hour() >= 12;

        // Use the helper function with the captured time to ensure deterministic behavior
        let result = should_show_todays_games_with_time(&now_local);

        // Year-round behavior: result should match whether we're after noon
        assert_eq!(
            result, is_after_noon,
            "Year-round: result should match whether we're after noon"
        );
    }
}

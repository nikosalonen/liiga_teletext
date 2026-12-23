//! Pins how the API's UTC times become local dates and times, above all where
//! it is easy to get wrong: summer time changes, noon, midnight and July.
//!
//! These tests need a known time zone, but the app always uses the system's.
//! `in_zone` therefore runs a test again in a process of its own with `TZ` set.

// The app ignores `TZ` on Windows.
#![cfg(unix)]

use jiff::civil::Date;
use jiff::tz::{Offset, TimeZone};
use jiff::{Timestamp, ZonedDateTime};
use liiga_teletext::data_fetcher::api::{
    determine_fetch_date_with_time, is_historical_date_with_current_time,
    should_use_schedule_for_playoffs_with_current_time,
};
use liiga_teletext::data_fetcher::models::ScheduleApiGame;
use liiga_teletext::data_fetcher::models::calendar::{SeasonCalendar, season_for_date};
use liiga_teletext::data_fetcher::processors::{format_time, should_show_todays_games_with_time};
use liiga_teletext::error::AppError;
use liiga_teletext::local_time;
use liiga_teletext::testing_utils::TestDataBuilder;
use liiga_teletext::timezone_check::{self, TimezoneProblem};
use liiga_teletext::ui::interactive::navigation_manager::starts_after_today;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::process::Command;

const FINLAND: Option<&str> = Some("Europe/Helsinki");
const CHILD_MARKER: &str = "LIIGA_TEST_ZONE_CHILD";

fn is_child() -> bool {
    std::env::var_os(CHILD_MARKER).is_some()
}

/// Runs the test called `test` in a new process with `TZ` set to `zone`
/// (`None` removes it) and returns what it printed.
fn run_child(zone: Option<&OsStr>, test: &str) -> String {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args([test, "--exact", "--nocapture"])
        .env(CHILD_MARKER, "1")
        .env_remove("TZ");
    if let Some(zone) = zone {
        command.env("TZ", zone);
    }
    let output = command.output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "{test} failed with TZ={zone:?}:\n{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    stdout
}

fn in_zone(zone: Option<&str>, test: &str, body: impl FnOnce()) {
    if is_child() {
        body();
    } else {
        run_child(zone.map(OsStr::new), test);
    }
}

/// The moment `text` (RFC 3339), in the system time zone.
fn local(text: &str) -> ZonedDateTime {
    let time: Timestamp = text.parse().unwrap();
    time.to_zoned_datetime(TimeZone::system())
}

fn date(text: &str) -> Date {
    text.parse().unwrap()
}

fn game(start: &str) -> ScheduleApiGame {
    serde_json::from_value(serde_json::json!({
        "id": 1, "season": 2027, "start": start, "homeTeamName": "TPS", "awayTeamName": "HIFK",
        "serie": 1, "started": false, "ended": false
    }))
    .unwrap()
}

#[test]
fn start_times_follow_finnish_summer_time() {
    in_zone(FINLAND, "start_times_follow_finnish_summer_time", || {
        for (utc, shown) in [
            ("2026-12-19T15:30:00Z", "17.30"),
            ("2026-08-14T15:30:00Z", "18.30"),
            // 29 March 2026: 02.59 is followed by 04.00
            ("2026-03-29T00:59:59Z", "02.59"),
            ("2026-03-29T01:00:00Z", "04.00"),
            // 25 October 2026: 03.30 comes twice
            ("2026-10-25T00:30:00Z", "03.30"),
            ("2026-10-25T01:30:00Z", "03.30"),
            ("2026-10-25T02:00:00Z", "04.00"),
            ("2026-12-31T22:00:00Z", "00.00"),
        ] {
            assert_eq!(format_time(utc).unwrap(), shown, "{utc}");
        }
    });
}

#[test]
fn start_times_are_read_as_rfc_3339() {
    in_zone(FINLAND, "start_times_are_read_as_rfc_3339", || {
        for text in [
            "2026-12-19T15:30:00Z",
            "2026-12-19T15:30:00.000Z",
            "2026-12-19T15:30:59.999999Z",
            "2026-12-19T15:30:00+00:00",
            "2026-12-19T17:30:00+02:00",
            "2026-12-19T10:30:00-05:00",
        ] {
            assert_eq!(format_time(text).unwrap(), "17.30", "{text}");
        }
        for text in [
            "",
            "2026-12-19",
            "2026-12-19T15:30:00",
            "2026-12-19 15:30",
            "2026-02-30T15:30:00Z",
            "2026-12-19T25:30:00Z",
        ] {
            let error = format_time(text).expect_err(text);
            assert!(matches!(error, AppError::DateTimeParse(_)), "{text}");
        }
    });
}

#[test]
fn noon_is_the_cutoff_on_summer_time_days_too() {
    in_zone(
        FINLAND,
        "noon_is_the_cutoff_on_summer_time_days_too",
        || {
            for (now, todays_games) in [
                ("2026-12-19T11:59:59+02:00", false),
                ("2026-12-19T12:00:00+02:00", true),
                ("2026-03-29T00:00:00+02:00", false),
                ("2026-03-29T11:59:59+03:00", false),
                ("2026-03-29T12:00:00+03:00", true),
                ("2026-10-25T00:00:00+03:00", false),
                ("2026-10-25T11:59:59+02:00", false),
                ("2026-10-25T12:00:00+02:00", true),
                ("2026-10-25T23:59:59+02:00", true),
            ] {
                assert_eq!(
                    should_show_todays_games_with_time(&local(now)),
                    todays_games,
                    "{now}"
                );
            }
        },
    );
}

#[test]
fn morning_shows_the_previous_local_date() {
    in_zone(FINLAND, "morning_shows_the_previous_local_date", || {
        for (now, fetched) in [
            ("2026-03-29T08:00:00+03:00", "2026-03-28"),
            ("2026-03-30T00:00:00+03:00", "2026-03-29"),
            ("2026-10-25T03:30:00+02:00", "2026-10-24"),
            ("2026-10-26T00:00:00+02:00", "2026-10-25"),
            // Still the previous year in UTC
            ("2027-01-01T00:00:00+02:00", "2026-12-31"),
            ("2028-03-01T08:00:00+02:00", "2028-02-29"),
        ] {
            let expected = (fetched.to_string(), true);
            assert_eq!(
                determine_fetch_date_with_time(None, &local(now)),
                expected,
                "{now}"
            );
        }
        assert_eq!(
            determine_fetch_date_with_time(None, &local("2027-01-01T12:00:00+02:00")),
            ("2027-01-01".to_string(), false)
        );
    });
}

#[test]
fn calendar_days_change_at_local_midnight() {
    in_zone(FINLAND, "calendar_days_change_at_local_midnight", || {
        for (start, day, time) in [
            ("2026-12-19T21:59:59Z", "2026-12-19", "23.59"),
            ("2026-12-19T22:00:00Z", "2026-12-20", "00.00"),
            // The 23-hour day
            ("2026-03-28T22:00:00Z", "2026-03-29", "00.00"),
            ("2026-03-29T20:59:59Z", "2026-03-29", "23.59"),
            ("2026-03-29T21:00:00Z", "2026-03-30", "00.00"),
            // The 25-hour day
            ("2026-10-24T21:00:00Z", "2026-10-25", "00.00"),
            ("2026-10-25T21:59:59Z", "2026-10-25", "23.59"),
            ("2026-10-25T22:00:00Z", "2026-10-26", "00.00"),
            ("2026-12-31T22:00:00Z", "2027-01-01", "00.00"),
        ] {
            let calendar = SeasonCalendar::from_schedule(2027, &[game(start)]);
            let games = calendar.games_on(date(day));
            assert_eq!(games.len(), 1, "{start} should be on {day}");
            assert_eq!(games[0].start_time, time, "{start}");
        }
    });
}

#[test]
fn games_of_the_repeated_hour_stay_in_start_order() {
    in_zone(
        FINLAND,
        "games_of_the_repeated_hour_stay_in_start_order",
        || {
            // 03.45 summer time comes before 03.15 winter time
            let mut first = game("2026-10-25T00:45:00Z");
            first.home_team_name = "Ilves".to_string();
            let calendar =
                SeasonCalendar::from_schedule(2027, &[game("2026-10-25T01:15:00Z"), first]);
            let times: Vec<_> = calendar
                .games_on(date("2026-10-25"))
                .iter()
                .map(|game| game.start_time.as_str())
                .collect();
            assert_eq!(times, ["03.45", "03.15"]);
        },
    );
}

#[test]
fn season_changes_at_local_midnight_before_july() {
    in_zone(
        FINLAND,
        "season_changes_at_local_midnight_before_july",
        || {
            let june = SeasonCalendar::from_schedule(2026, &[game("2026-06-30T20:59:59Z")]);
            assert!(june.has_games_on(date("2026-06-30")));
            assert_eq!(season_for_date(date("2026-06-30")), 2026);

            let july = SeasonCalendar::from_schedule(2027, &[game("2026-06-30T21:00:00Z")]);
            assert!(july.has_games_on(date("2026-07-01")));
            assert_eq!(season_for_date(date("2026-07-01")), 2027);
        },
    );
}

#[test]
fn past_seasons_are_told_by_the_local_date() {
    in_zone(FINLAND, "past_seasons_are_told_by_the_local_date", || {
        let historical = |date, now| is_historical_date_with_current_time(date, &local(now));
        // August ends at local midnight, 21:00 UTC
        assert!(historical("2026-06-10", "2026-08-31T23:59:59+03:00"));
        assert!(!historical("2026-06-10", "2026-09-01T00:00:00+03:00"));
        // The year ends at local midnight, 22:00 UTC
        assert!(!historical("2026-12-30", "2026-12-31T23:59:59+02:00"));
        assert!(historical("2026-12-30", "2027-01-01T00:00:00+02:00"));
        // A future date never is
        assert!(!historical("2026-10-01", "2026-07-15T12:00:00+03:00"));

        let from_schedule =
            |date, now| should_use_schedule_for_playoffs_with_current_time(date, &local(now));
        assert!(!from_schedule("2026-04-10", "2026-05-31T23:59:59+03:00"));
        assert!(from_schedule("2026-04-10", "2026-06-01T00:00:00+03:00"));
        assert!(from_schedule("2026-04-10", "2026-08-31T23:59:59+03:00"));
        assert!(!from_schedule("2026-04-10", "2026-09-01T00:00:00+03:00"));
    });
}

#[test]
fn now_and_today_are_in_the_zone_of_the_user() {
    // It is never the UTC date in both places at once
    for zone in ["Pacific/Kiritimati", "Pacific/Pago_Pago"] {
        in_zone(
            Some(zone),
            "now_and_today_are_in_the_zone_of_the_user",
            || {
                let zone = TimeZone::get(&std::env::var("TZ").unwrap()).unwrap();
                let expected = || Timestamp::now().to_zoned_datetime(zone.clone());
                assert_eq!(local_time::now().offset(), expected().offset());

                let before = expected().date();
                let today = local_time::today();
                assert!((before..=expected().date()).contains(&today), "{today}");
            },
        );
    }
}

#[test]
fn a_game_is_after_today_from_the_next_local_midnight() {
    in_zone(
        FINLAND,
        "a_game_is_after_today_from_the_next_local_midnight",
        || {
            let is_after_today = |date: Date, hour, minute| {
                let mut game = TestDataBuilder::create_basic_game("TPS", "HIFK");
                let start = date.at(hour, minute, 0, 0);
                let start = start.to_zoned_datetime(TimeZone::system()).unwrap();
                game.start = start.timestamp().to_string();
                starts_after_today(&game)
            };
            let today = local_time::today();
            assert!(!is_after_today(today, 23, 59));
            // 21:00 or 22:00 UTC, which is still today in UTC
            assert!(is_after_today(today.tomorrow().unwrap(), 0, 0));
        },
    );
}

/// Checks nothing on a machine that is at UTC+00:00 now. CI runs this file
/// again with the machine set to Finland.
#[test]
fn tz_forcing_utc_is_reported() {
    for tz in [
        "UTC",
        "",
        "utc",
        ":UTC",
        "UTC0",
        "/usr/share/zoneinfo/Etc/UTC",
    ] {
        in_zone(Some(tz), "tz_forcing_utc_is_reported", || {
            let tz = std::env::var("TZ").unwrap();
            let machine_zone = TimeZone::try_system_with_tz_env(None).unwrap_or(TimeZone::UTC);
            let machine_offset = Timestamp::now().to_zoned_datetime(machine_zone).offset();
            if machine_offset == Offset::UTC {
                return;
            }
            let problem = timezone_check::check();
            assert!(
                matches!(&problem, Some(TimezoneProblem::TzEnvForcesUtc { tz_value, .. }) if *tz_value == tz),
                "{problem:?}"
            );
        });
    }
}

/// Can't fail on a machine set to UTC. CI runs this file again with the machine
/// set to Finland.
#[test]
fn tz_naming_a_real_zone_is_not_reported() {
    // Europe/London is at UTC+00:00 in winter only, Reykjavik always
    for tz in ["Europe/London", "Atlantic/Reykjavik", "America/New_York"] {
        in_zone(Some(tz), "tz_naming_a_real_zone_is_not_reported", || {
            assert_eq!(timezone_check::check(), None);
        });
    }
}

#[test]
fn unreadable_tz_is_reported_with_the_zone_used_instead() {
    for tz in ["helsinki", "EET-2EEST"] {
        in_zone(
            Some(tz),
            "unreadable_tz_is_reported_with_the_zone_used_instead",
            || {
                let tz = std::env::var("TZ").unwrap();
                let message = timezone_check::check().expect("no warning").message();
                assert!(message.contains(&format!("'{tz}'")), "{message}");

                // A copied /etc/localtime has no zone name
                let name = local_time::zone().iana_name().map(str::to_string);
                let shown = name.unwrap_or("now UTC".to_string());
                let shown = format!("shown in your system timezone ({shown}");
                assert!(message.contains(&shown), "{message}");
            },
        );
    }
}

#[test]
fn tz_that_is_not_utf_8_is_reported() {
    if is_child() {
        let problem = timezone_check::check();
        assert!(
            matches!(problem, Some(TimezoneProblem::TzEnvUnreadable { .. })),
            "{problem:?}"
        );
    } else {
        let tz = OsStr::from_bytes(b"Europe/\xFF");
        run_child(Some(tz), "tz_that_is_not_utf_8_is_reported");
    }
}

/// Checks nothing on a machine whose zone is at UTC+00:00 in December. CI runs
/// this file again with the machine set to Finland.
#[test]
fn unreadable_tz_falls_back_to_the_zone_of_the_machine() {
    const TEST: &str = "unreadable_tz_falls_back_to_the_zone_of_the_machine";
    if is_child() {
        println!("shown={}", format_time("2026-12-19T15:30:00Z").unwrap());
        return;
    }
    let shown = |zone: Option<&str>| {
        let output = run_child(zone.map(OsStr::new), TEST);
        let (_, time) = output.split_once("shown=").unwrap();
        time[..5].to_string()
    };
    assert_eq!(shown(Some("Not/AZone")), shown(None));
}

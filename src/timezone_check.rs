//! Startup check that game times are shown in the machine's time zone.
//!
//! Every game time on screen goes through
//! [`format_time`](crate::data_fetcher::processors::format_time), which uses
//! [`local_time::zone`](crate::local_time::zone). `jiff` resolves that zone
//! from `TZ`, or from `/etc/localtime` when `TZ` isn't set. Three things can
//! make it a zone the user didn't expect, which shifts the whole page with
//! nothing to indicate it: an 18.30 game renders as 15.30 and looks perfectly
//! plausible.
//!
//! - `TZ` is set to UTC, or to an empty value, on a machine that is configured
//!   for another zone. `jiff` obeys `TZ`, so this is not an error to it.
//! - `TZ` can't be read, as in `TZ=helsinki`. `local_time::zone` then uses the
//!   machine's zone. This is reported whatever that zone is: on a server it is
//!   usually UTC, but any other zone is just as wrong for someone who asked for
//!   Helsinki.
//! - The machine's zone data can't be read. `TimeZone::try_system()` returns an
//!   error then, and `local_time::zone` falls back to UTC. This is rare: `jiff`
//!   looks the zone up by name in the system's time zone database, or in the
//!   binary's own copy when the system has no database at all, and if that
//!   fails it reads `/etc/localtime` itself.
//!
//! # Reading the machine's zone without going through `TZ`
//!
//! The comparison only works against a source of truth that `TZ` cannot move.
//! The `/etc/localtime` symlink names the configured zone whatever `TZ` says,
//! and it does so even when that zone's data can't be read. `jiff` can also
//! look past `TZ` (`TimeZone::try_system_with_tz_env(None)`), but it gives no
//! name for a zone it couldn't load.

#[cfg(unix)]
use crate::local_time;
use jiff::Timestamp;
use jiff::tz::{Offset, TimeZone};

/// Marks the start of the zone name inside a `/etc/localtime` symlink target,
/// e.g. `/var/db/timezone/zoneinfo/Europe/Helsinki` on macOS.
#[cfg(unix)]
const ZONEINFO_MARKER: &str = "/zoneinfo/";

/// A reason the process is rendering times in another zone than the user
/// expects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TimezoneProblem {
    /// `TZ` resolves to UTC and overrides the machine's configured zone. Covers
    /// both an explicit `TZ=UTC` and an empty `TZ`, which `jiff` reads as UTC,
    /// as most Unix tools do, and which usually comes from a shell or wrapper
    /// exporting a variable that was never assigned.
    TzEnvForcesUtc {
        tz_value: String,
        system_zone: String,
    },
    /// `TZ` is set to something that is neither a zone name, a rule nor a zone
    /// file, so `zone_used` is used instead.
    TzEnvUnreadable { tz_value: String, zone_used: String },
    /// No `TZ` was set and `jiff` found no data for the machine's zone, so
    /// times fell back to UTC.
    ZoneDataUnreadable { system_zone: String },
}

impl TimezoneProblem {
    /// An explanation aimed at the person running the app, naming the zone they
    /// expected and what to do about it.
    pub fn message(&self) -> String {
        match self {
            TimezoneProblem::TzEnvForcesUtc {
                tz_value,
                system_zone,
            } => {
                let setting = if tz_value.is_empty() {
                    "TZ is set to an empty value".to_string()
                } else {
                    format!("TZ is set to '{tz_value}'")
                };
                format!(
                    "{setting}, so game times are being shown at UTC+00:00 instead of \
                     your system timezone ({system_zone}). Unset TZ, or set it to a real \
                     zone name, to see correct start times."
                )
            }
            TimezoneProblem::TzEnvUnreadable {
                tz_value,
                zone_used,
            } => format!(
                "TZ is set to '{tz_value}', which could not be read as a timezone, so \
                 game times are being shown in {zone_used} instead. Set TZ to a real \
                 zone name, such as Europe/Helsinki, or unset it to use your system \
                 timezone."
            ),
            TimezoneProblem::ZoneDataUnreadable { system_zone } => format!(
                "Timezone data for {system_zone} could not be read, so game times are \
                 being shown at UTC+00:00 and will be wrong by your local UTC offset. \
                 Check that /etc/localtime and /usr/share/zoneinfo are readable."
            ),
        }
    }
}

/// Checks whether this process resolved a usable local timezone.
///
/// Returns `None` when everything is fine, or when the situation is merely
/// suspicious rather than demonstrably wrong.
///
/// Only meaningful on Unix: Windows has no `/etc/localtime` to compare with, and
/// `local_time::zone` ignores `TZ` there, so the check is a no-op.
#[cfg(unix)]
pub fn check() -> Option<TimezoneProblem> {
    // `var` would take a value that isn't UTF-8 for no value at all
    let tz_env = std::env::var_os("TZ").map(|tz| tz.to_string_lossy().into_owned());
    let system_zone = configured_system_zone();

    diagnose(
        &local_time::zone(),
        tz_env.as_deref(),
        system_zone.as_deref(),
        TimeZone::try_system().is_ok(),
    )
}

#[cfg(not(unix))]
pub fn check() -> Option<TimezoneProblem> {
    None
}

/// The zone the machine is configured for, read from the `/etc/localtime`
/// symlink so that `TZ` cannot influence the answer.
///
/// Returns `None` when `/etc/localtime` is a plain copy of the zone file rather
/// than a symlink, which carries no zone name.
#[cfg(unix)]
fn configured_system_zone() -> Option<String> {
    let target = std::fs::read_link("/etc/localtime").ok()?;
    zone_name_from_link_target(target.to_str()?)
}

/// Extracts `Europe/Helsinki` from a target such as
/// `/var/db/timezone/zoneinfo/Europe/Helsinki`.
#[cfg(unix)]
fn zone_name_from_link_target(target: &str) -> Option<String> {
    let start = target.rfind(ZONEINFO_MARKER)? + ZONEINFO_MARKER.len();
    let name = target.get(start..)?;
    if name.is_empty() {
        return None;
    }
    Some(name.to_string())
}

/// The decision itself, split out from environment access so it can be tested
/// without mutating process-global state.
///
/// `zone` is the zone in use. `system_zone` must come from a `TZ`-independent
/// source; see the module docs. `zone_readable` is false when `TZ`, or the
/// machine's zone when there is no `TZ`, couldn't be read.
fn diagnose(
    zone: &TimeZone,
    tz_env: Option<&str>,
    system_zone: Option<&str>,
    zone_readable: bool,
) -> Option<TimezoneProblem> {
    if let Some(tz_value) = tz_env
        && !zone_readable
    {
        return Some(TimezoneProblem::TzEnvUnreadable {
            tz_value: tz_value.to_string(),
            zone_used: describe(zone),
        });
    }

    // Everything below is about times shown in UTC by mistake.
    if !is_utc(zone) {
        return None;
    }

    // Without a zone name there is nothing to contradict the UTC result, so we
    // have no grounds to claim it is wrong.
    let system_zone = system_zone?;
    if is_utc_equivalent(system_zone) {
        return None;
    }

    match tz_env {
        Some(tz_value) => Some(TimezoneProblem::TzEnvForcesUtc {
            tz_value: tz_value.to_string(),
            system_zone: system_zone.to_string(),
        }),
        None if !zone_readable => Some(TimezoneProblem::ZoneDataUnreadable {
            system_zone: system_zone.to_string(),
        }),
        None => None,
    }
}

/// The name of `zone`, or its current offset when it has none, which is the
/// case when `/etc/localtime` is a copy of a zone file.
fn describe(zone: &TimeZone) -> String {
    match zone.iana_name() {
        Some(name) => name.to_string(),
        None => Timestamp::now()
            .to_zoned_datetime(zone.clone())
            .strftime("your system timezone (now UTC%:z)")
            .to_string(),
    }
}

/// Whether `zone` is UTC itself, and not a zone that happens to be at UTC+00:00
/// now, such as Europe/London in winter.
///
/// A zone without a name usually comes from a rule in `TZ`. `UTC0` is UTC, but
/// `GMT0BST,M3.5.0/1,M10.5.0` has summer time and so isn't.
fn is_utc(zone: &TimeZone) -> bool {
    match zone.iana_name() {
        Some(name) => is_utc_equivalent(name),
        None => {
            let now = Timestamp::now();
            zone.to_offset(now) == Offset::UTC && zone.following(now).next().is_none()
        }
    }
}

/// Zone names that are exactly UTC, where rendering at UTC is correct.
///
/// Matched exactly rather than by prefix: `Etc/GMT+5` is UTC-05:00, not UTC.
fn is_utc_equivalent(zone: &str) -> bool {
    matches!(
        zone,
        "UTC"
            | "Etc/UTC"
            | "UCT"
            | "Etc/UCT"
            | "GMT"
            | "GMT0"
            | "GMT+0"
            | "GMT-0"
            | "Etc/GMT"
            | "Etc/GMT0"
            | "Etc/GMT+0"
            | "Etc/GMT-0"
            | "Greenwich"
            | "Etc/Greenwich"
            | "Universal"
            | "Etc/Universal"
            | "Zulu"
            | "Etc/Zulu"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zone(name: &str) -> TimeZone {
        TimeZone::get(name).unwrap()
    }

    #[test]
    fn resolved_non_utc_offset_is_never_a_problem() {
        assert_eq!(
            diagnose(
                &zone("Europe/Helsinki"),
                None,
                Some("Europe/Helsinki"),
                true
            ),
            None,
            "A non-zero offset means a real zone was resolved"
        );
    }

    #[test]
    fn tz_set_to_utc_over_a_non_utc_system_zone_is_reported() {
        // The case observed in macOS Terminal.app: TZ=UTC while /etc/localtime
        // still points at Europe/Helsinki, shifting every game time by 3 hours.
        assert_eq!(
            diagnose(&TimeZone::UTC, Some("UTC"), Some("Europe/Helsinki"), true),
            Some(TimezoneProblem::TzEnvForcesUtc {
                tz_value: "UTC".to_string(),
                system_zone: "Europe/Helsinki".to_string(),
            })
        );
    }

    #[test]
    fn empty_tz_env_with_non_utc_system_zone_is_reported() {
        assert_eq!(
            diagnose(&TimeZone::UTC, Some(""), Some("Europe/Helsinki"), true),
            Some(TimezoneProblem::TzEnvForcesUtc {
                tz_value: String::new(),
                system_zone: "Europe/Helsinki".to_string(),
            })
        );
    }

    #[test]
    fn tz_forcing_utc_is_fine_when_the_machine_really_is_on_utc() {
        for zone in ["UTC", "Etc/UTC", "GMT", "Etc/GMT", "Universal", "Zulu"] {
            assert_eq!(
                diagnose(&TimeZone::UTC, Some("UTC"), Some(zone), true),
                None,
                "{zone} is UTC, so rendering at UTC is correct"
            );
        }
    }

    #[test]
    fn a_tz_naming_a_real_zone_is_not_reported() {
        assert_eq!(
            diagnose(
                &zone("Europe/Helsinki"),
                Some("Europe/Helsinki"),
                Some("Europe/Helsinki"),
                true
            ),
            None
        );
    }

    #[test]
    fn a_tz_naming_a_real_zone_at_utc_now_is_not_reported() {
        // Europe/London is at +00:00 in winter only, the other two always
        for tz in ["Europe/London", "Atlantic/Reykjavik", "Africa/Abidjan"] {
            for system_zone in ["Europe/Helsinki", "Europe/London"] {
                assert_eq!(
                    diagnose(&zone(tz), Some(tz), Some(system_zone), true),
                    None,
                    "TZ={tz} on a machine set to {system_zone}"
                );
            }
        }
    }

    #[test]
    fn a_tz_rule_with_summer_time_is_not_utc() {
        let tz = "GMT0BST,M3.5.0/1,M10.5.0";
        let zone = TimeZone::posix(tz).unwrap();
        assert_eq!(
            diagnose(&zone, Some(tz), Some("Europe/Helsinki"), true),
            None
        );
    }

    #[test]
    fn every_way_to_write_utc_in_tz_is_reported() {
        let rule = |tz| TimeZone::posix(tz).unwrap();
        for (tz, zone) in [
            ("Etc/UTC", zone("Etc/UTC")),
            ("GMT", zone("GMT")),
            ("utc", zone("utc")),
            ("etc/utc", zone("etc/utc")),
            ("UTC0", rule("UTC0")),
            ("<+00>0", rule("<+00>0")),
            ("Etc/Unknown", TimeZone::unknown()),
        ] {
            assert!(
                matches!(
                    diagnose(&zone, Some(tz), Some("Europe/Helsinki"), true),
                    Some(TimezoneProblem::TzEnvForcesUtc { .. })
                ),
                "TZ={tz}"
            );
        }
    }

    #[test]
    fn unreadable_tz_is_reported_whatever_the_machine_is_set_to() {
        for system_zone in ["Etc/UTC", "Europe/Helsinki", "America/New_York"] {
            assert_eq!(
                diagnose(
                    &zone(system_zone),
                    Some("helsinki"),
                    Some(system_zone),
                    false
                ),
                Some(TimezoneProblem::TzEnvUnreadable {
                    tz_value: "helsinki".to_string(),
                    zone_used: system_zone.to_string(),
                })
            );
        }
    }

    #[test]
    fn unreadable_tz_is_reported_when_the_machine_zone_has_no_name() {
        let problem = diagnose(
            &TimeZone::fixed(jiff::tz::offset(2)),
            Some("helsinki"),
            None,
            false,
        );
        let message = problem.expect("no warning").message();
        assert!(message.contains("UTC+02:00"), "{message}");
    }

    #[test]
    fn unreadable_zone_data_with_no_tz_env_is_reported() {
        assert_eq!(
            diagnose(&TimeZone::UTC, None, Some("Europe/Helsinki"), false),
            Some(TimezoneProblem::ZoneDataUnreadable {
                system_zone: "Europe/Helsinki".to_string(),
            })
        );
    }

    #[test]
    fn zones_that_are_legitimately_at_utc_are_not_reported() {
        // Europe/London in winter and Atlantic/Reykjavik year-round sit at
        // +00:00 with perfectly healthy zone data and no TZ override. Warning
        // here would be a false positive, which is worse than staying quiet.
        for name in ["Europe/London", "Atlantic/Reykjavik"] {
            assert_eq!(
                diagnose(&zone(name), None, Some(name), true),
                None,
                "{name}"
            );
        }
    }

    #[test]
    fn etc_gmt_offset_zones_are_not_treated_as_utc() {
        // "Etc/GMT+5" is UTC-05:00, not UTC, so a UTC result there is suspect.
        assert_eq!(
            diagnose(&TimeZone::UTC, Some(""), Some("Etc/GMT+5"), true),
            Some(TimezoneProblem::TzEnvForcesUtc {
                tz_value: String::new(),
                system_zone: "Etc/GMT+5".to_string(),
            })
        );
    }

    #[test]
    fn nothing_is_reported_without_a_system_zone_to_compare_against() {
        for (tz_env, zone_readable) in [(Some(""), true), (None, false)] {
            assert_eq!(
                diagnose(&TimeZone::UTC, tz_env, None, zone_readable),
                None,
                "Without a system zone we cannot prove the UTC result is wrong"
            );
        }
    }

    #[test]
    fn messages_name_the_zone_and_the_tz_value() {
        let message = TimezoneProblem::TzEnvForcesUtc {
            tz_value: "UTC".to_string(),
            system_zone: "Europe/Helsinki".to_string(),
        }
        .message();
        assert!(message.contains("Europe/Helsinki"), "{message}");
        assert!(message.contains("'UTC'"), "{message}");

        let message = TimezoneProblem::TzEnvForcesUtc {
            tz_value: String::new(),
            system_zone: "Europe/Helsinki".to_string(),
        }
        .message();
        assert!(message.contains("empty value"), "{message}");

        let message = TimezoneProblem::TzEnvUnreadable {
            tz_value: "helsinki".to_string(),
            zone_used: "Etc/UTC".to_string(),
        }
        .message();
        assert!(message.contains("'helsinki'"), "{message}");
        assert!(message.contains("shown in Etc/UTC"), "{message}");

        let message = TimezoneProblem::ZoneDataUnreadable {
            system_zone: "Europe/Helsinki".to_string(),
        }
        .message();
        assert!(message.contains("Europe/Helsinki"), "{message}");
        assert!(message.contains("UTC"), "{message}");
    }

    #[cfg(unix)]
    #[test]
    fn zone_names_are_parsed_from_symlink_targets() {
        // macOS
        assert_eq!(
            zone_name_from_link_target("/var/db/timezone/zoneinfo/Europe/Helsinki").as_deref(),
            Some("Europe/Helsinki")
        );
        // Linux
        assert_eq!(
            zone_name_from_link_target("/usr/share/zoneinfo/Europe/Helsinki").as_deref(),
            Some("Europe/Helsinki")
        );
        // Relative target, as used by some distributions
        assert_eq!(
            zone_name_from_link_target("../usr/share/zoneinfo/UTC").as_deref(),
            Some("UTC")
        );
        assert_eq!(zone_name_from_link_target("/etc/some/other/path"), None);
        assert_eq!(zone_name_from_link_target("/usr/share/zoneinfo/"), None);
    }

    #[test]
    fn check_agrees_with_the_running_environment() {
        // The test process has a working timezone, so the real check must be
        // quiet. This guards against the check misfiring on developer machines
        // and in CI.
        assert_eq!(check(), None);
    }
}

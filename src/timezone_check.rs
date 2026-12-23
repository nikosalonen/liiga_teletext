//! Startup check that game times aren't shown in the wrong time zone by mistake.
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
//! - The machine's zone can't be read, so `local_time::zone` falls back to UTC.
//!   This is rare: `jiff` looks the zone up by name in the system's time zone
//!   database, or in the binary's own copy when the system has no database at
//!   all, and if that fails it reads `/etc/localtime` itself.
//!
//! # Reading the machine's zone without going through `TZ`
//!
//! The comparison only works against a source of truth that `TZ` cannot move.
//! `TimeZone::try_system_with_tz_env(None)` looks past `TZ`. It follows a chain
//! of links and reads a plain copy of a zone file, which has no zone name. When
//! it fails, the `/etc/localtime` link can still name the zone.

use jiff::Timestamp;
use jiff::tz::{Offset, TimeZone};
#[cfg(unix)]
use std::io::ErrorKind;

#[cfg(unix)]
const LOCALTIME: &str = "/etc/localtime";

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
    /// `TZ` is set to something `jiff` can't read, so the machine's zone is used
    /// instead. `system_zone` is `None` when that can't be read either, which
    /// leaves UTC.
    TzEnvUnreadable {
        tz_value: String,
        system_zone: Option<String>,
    },
    /// No `TZ` was set and `jiff` found no data for the machine's zone, so
    /// times fell back to UTC. `system_zone` is `None` when `/etc/localtime`
    /// doesn't name the zone.
    ZoneDataUnreadable { system_zone: Option<String> },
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
                    format!("TZ is set to '{}'", tz_value.escape_debug())
                };
                format!(
                    "{setting}, so game times are being shown at UTC+00:00 instead of \
                     your system timezone ({system_zone}). Unset TZ, or set it to a real \
                     zone name, to see correct start times."
                )
            }
            TimezoneProblem::TzEnvUnreadable {
                tz_value,
                system_zone,
            } => {
                let shown = match system_zone {
                    Some(zone) => format!("in your system timezone ({zone})"),
                    None => "at UTC+00:00".to_string(),
                };
                // Control characters, such as the carriage return of a Windows
                // line ending, would garble the warning
                let tz_value = tz_value.escape_debug();
                format!(
                    "TZ is set to '{tz_value}', which could not be read as a timezone, so \
                     game times are being shown {shown} instead. Set TZ to a real zone \
                     name, such as Europe/Helsinki, or unset it. If the name is right, \
                     check that /usr/share/zoneinfo has it."
                )
            }
            TimezoneProblem::ZoneDataUnreadable { system_zone } => {
                let system_zone = system_zone.as_deref().unwrap_or("your system timezone");
                format!(
                    "Timezone data for {system_zone} could not be read, so game times are \
                     being shown at UTC+00:00 and will be wrong by your local UTC offset. \
                     Check that /etc/localtime and /usr/share/zoneinfo are readable."
                )
            }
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

    diagnose(
        tz_env.as_deref(),
        TimeZone::try_system().ok().as_ref(),
        &SystemZone::read(),
    )
}

#[cfg(not(unix))]
pub fn check() -> Option<TimezoneProblem> {
    None
}

/// The zone the machine is configured for, whatever `TZ` says.
enum SystemZone {
    Readable(TimeZone),
    /// Holds the zone's name if `/etc/localtime` is a link that gives it.
    Unreadable(Option<String>),
}

impl SystemZone {
    #[cfg(unix)]
    fn read() -> Self {
        if let Ok(zone) = TimeZone::try_system_with_tz_env(None) {
            return SystemZone::Readable(zone);
        }
        match std::fs::read_link(LOCALTIME) {
            // By convention a Unix machine without this file is on UTC
            Err(e) if e.kind() == ErrorKind::NotFound => SystemZone::Readable(TimeZone::UTC),
            link => SystemZone::Unreadable(
                link.ok()
                    .and_then(|target| zone_name_from_link_target(target.to_str()?)),
            ),
        }
    }

    /// How a message calls the zone, or `None` if it is UTC or not known.
    fn unless_utc(&self) -> Option<String> {
        match self {
            SystemZone::Readable(zone) if is_utc(zone) => None,
            SystemZone::Readable(zone) => Some(describe(zone)),
            SystemZone::Unreadable(name) => name.clone().filter(|name| !is_utc_equivalent(name)),
        }
    }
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
/// `zone` is the zone `TZ` asks for, or the machine's when there is no `TZ`. It
/// is `None` when that couldn't be read.
fn diagnose(
    tz_env: Option<&str>,
    zone: Option<&TimeZone>,
    system_zone: &SystemZone,
) -> Option<TimezoneProblem> {
    match (tz_env, zone) {
        (Some(tz_value), None) => Some(TimezoneProblem::TzEnvUnreadable {
            tz_value: tz_value.to_string(),
            system_zone: match system_zone {
                SystemZone::Readable(zone) => Some(describe(zone)),
                SystemZone::Unreadable(_) => None,
            },
        }),
        (Some(tz_value), Some(zone)) if is_utc(zone) => Some(TimezoneProblem::TzEnvForcesUtc {
            tz_value: tz_value.to_string(),
            system_zone: system_zone.unless_utc()?,
        }),
        (None, None) => match system_zone {
            SystemZone::Unreadable(name) if !name.as_deref().is_some_and(is_utc_equivalent) => {
                Some(TimezoneProblem::ZoneDataUnreadable {
                    system_zone: name.clone(),
                })
            }
            _ => None,
        },
        _ => None,
    }
}

/// The name of `zone`, or its current offset when it has none, which is the
/// case when `/etc/localtime` is a copy of a zone file.
fn describe(zone: &TimeZone) -> String {
    match zone.iana_name() {
        Some(name) => name.to_string(),
        None => Timestamp::now()
            .to_zoned_datetime(zone.clone())
            .strftime("now UTC%:z")
            .to_string(),
    }
}

/// Whether `zone` is UTC itself, and not a zone that happens to be at UTC+00:00
/// now, such as Europe/London in winter.
///
/// A zone without a name comes from a rule in `TZ` or from a zone file. It is
/// UTC if it is at UTC+00:00 now and never changes again: `UTC0` is, but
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
/// `Factory` stands for a zone that was never set.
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
            | "Factory"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::tz::TimeZoneDatabase;

    /// Doesn't use the system's zone data: Ubuntu's has no `Universal` or `Zulu`.
    fn zone(name: &str) -> TimeZone {
        TimeZoneDatabase::bundled().get(name).unwrap()
    }

    /// The time zone that a rule such as `EET-2` in `TZ` gives. It has no name.
    fn rule(rule: &str) -> TimeZone {
        TimeZone::posix(rule).unwrap()
    }

    fn machine(name: &str) -> SystemZone {
        SystemZone::Readable(zone(name))
    }

    fn forces_utc(tz_value: &str, system_zone: &str) -> Option<TimezoneProblem> {
        Some(TimezoneProblem::TzEnvForcesUtc {
            tz_value: tz_value.to_string(),
            system_zone: system_zone.to_string(),
        })
    }

    #[test]
    fn a_readable_machine_zone_is_not_reported() {
        // Europe/London in winter and Atlantic/Reykjavik year-round sit at
        // +00:00. Warning there would be a false positive, which is worse than
        // staying quiet.
        for name in [
            "Europe/Helsinki",
            "Europe/London",
            "Atlantic/Reykjavik",
            "Etc/UTC",
        ] {
            assert_eq!(
                diagnose(None, Some(&zone(name)), &machine(name)),
                None,
                "{name}"
            );
        }
    }

    #[test]
    fn tz_set_to_utc_over_a_non_utc_system_zone_is_reported() {
        // The case observed in macOS Terminal.app: TZ=UTC while /etc/localtime
        // still points at Europe/Helsinki, shifting every game time by 3 hours.
        for tz in ["UTC", ""] {
            assert_eq!(
                diagnose(Some(tz), Some(&TimeZone::UTC), &machine("Europe/Helsinki")),
                forces_utc(tz, "Europe/Helsinki")
            );
        }
    }

    #[test]
    fn tz_set_to_utc_is_reported_when_only_the_name_of_the_system_zone_is_known() {
        let system_zone = SystemZone::Unreadable(Some("Europe/Helsinki".to_string()));
        assert_eq!(
            diagnose(Some("UTC"), Some(&TimeZone::UTC), &system_zone),
            forces_utc("UTC", "Europe/Helsinki")
        );
    }

    #[test]
    fn tz_forcing_utc_is_fine_when_the_machine_really_is_on_utc() {
        for name in ["UTC", "Etc/UTC", "GMT", "Etc/GMT", "Universal", "Zulu"] {
            for system_zone in [
                machine(name),
                SystemZone::Unreadable(Some(name.to_string())),
            ] {
                assert_eq!(
                    diagnose(Some("UTC"), Some(&TimeZone::UTC), &system_zone),
                    None,
                    "{name} is UTC, so rendering at UTC is correct"
                );
            }
        }
    }

    #[test]
    fn a_tz_naming_a_real_zone_is_not_reported() {
        // Europe/London is at +00:00 in winter only, the last two always
        for tz in [
            "Europe/Helsinki",
            "Europe/London",
            "Atlantic/Reykjavik",
            "Africa/Abidjan",
        ] {
            for system_zone in ["Europe/Helsinki", "Europe/London"] {
                assert_eq!(
                    diagnose(Some(tz), Some(&zone(tz)), &machine(system_zone)),
                    None,
                    "TZ={tz} on a machine set to {system_zone}"
                );
            }
        }
    }

    #[test]
    fn a_tz_rule_that_is_not_always_at_utc_is_not_reported() {
        // The first is at +00:00 in winter, the second in summer, so one of them
        // is there whenever this runs. The third never is.
        for tz in [
            "GMT0BST,M3.5.0/1,M10.5.0",
            "<+00>0<+01>,M10.1.0,M3.5.0",
            "EET-2",
        ] {
            assert_eq!(
                diagnose(Some(tz), Some(&rule(tz)), &machine("Europe/Helsinki")),
                None,
                "TZ={tz}"
            );
        }
    }

    #[test]
    fn every_way_to_write_utc_in_tz_is_reported() {
        for (tz, zone) in [
            ("Etc/UTC", zone("Etc/UTC")),
            ("GMT", zone("GMT")),
            ("utc", zone("utc")),
            ("etc/utc", zone("etc/utc")),
            ("Factory", zone("Factory")),
            ("UTC0", rule("UTC0")),
            ("<+00>0", rule("<+00>0")),
            ("Etc/Unknown", TimeZone::unknown()),
        ] {
            assert_eq!(
                diagnose(Some(tz), Some(&zone), &machine("Europe/Helsinki")),
                forces_utc(tz, "Europe/Helsinki")
            );
        }
    }

    #[test]
    fn etc_gmt_offset_zones_are_not_treated_as_utc() {
        // "Etc/GMT+5" is UTC-05:00, not UTC, so a UTC result there is suspect.
        assert_eq!(
            diagnose(Some(""), Some(&TimeZone::UTC), &machine("Etc/GMT+5")),
            forces_utc("", "Etc/GMT+5")
        );
    }

    #[test]
    fn tz_set_to_utc_is_reported_when_the_system_zone_has_no_name() {
        // What a copy of a zone file in /etc/localtime gives
        let system_zone = SystemZone::Readable(rule("EET-2"));
        let problem = diagnose(Some("UTC"), Some(&TimeZone::UTC), &system_zone);
        let message = problem.expect("no warning").message();
        assert!(
            message.contains("instead of your system timezone (now UTC+02:00)"),
            "{message}"
        );
    }

    #[test]
    fn tz_set_to_utc_is_not_reported_when_nothing_is_known_about_the_machine() {
        assert_eq!(
            diagnose(
                Some("UTC"),
                Some(&TimeZone::UTC),
                &SystemZone::Unreadable(None)
            ),
            None,
            "Without a system zone we cannot prove the UTC result is wrong"
        );
    }

    #[test]
    fn unreadable_tz_is_reported_whatever_the_machine_is_set_to() {
        for system_zone in ["Etc/UTC", "Europe/Helsinki", "America/New_York"] {
            assert_eq!(
                diagnose(Some("helsinki"), None, &machine(system_zone)),
                Some(TimezoneProblem::TzEnvUnreadable {
                    tz_value: "helsinki".to_string(),
                    system_zone: Some(system_zone.to_string()),
                })
            );
        }
    }

    #[test]
    fn unreadable_tz_message_names_the_zone_in_use() {
        for (system_zone, shown) in [
            (
                machine("America/New_York"),
                "shown in your system timezone (America/New_York)",
            ),
            (
                SystemZone::Readable(rule("EET-2")),
                "shown in your system timezone (now UTC+02:00)",
            ),
            (SystemZone::Unreadable(None), "shown at UTC+00:00"),
            (
                SystemZone::Unreadable(Some("Europe/Nowhere".to_string())),
                "shown at UTC+00:00",
            ),
        ] {
            let problem = diagnose(Some("helsinki"), None, &system_zone);
            let message = problem.expect("no warning").message();
            assert!(message.contains(shown), "{message}");
            assert!(message.contains("'helsinki'"), "{message}");
        }
    }

    #[test]
    fn unreadable_machine_zone_is_reported() {
        for (name, named_in_message) in [
            (Some("Europe/Helsinki"), "Europe/Helsinki"),
            (None, "your system timezone"),
        ] {
            let name = name.map(str::to_string);
            let problem = diagnose(None, None, &SystemZone::Unreadable(name.clone()));
            assert_eq!(
                problem,
                Some(TimezoneProblem::ZoneDataUnreadable { system_zone: name })
            );
            let message = problem.unwrap().message();
            assert!(message.contains(named_in_message), "{message}");
            assert!(message.contains("UTC+00:00"), "{message}");
        }
    }

    #[test]
    fn a_machine_on_utc_without_zone_data_is_not_reported() {
        for system_zone in [
            // No /etc/localtime at all
            SystemZone::Readable(TimeZone::UTC),
            SystemZone::Unreadable(Some("Etc/UTC".to_string())),
        ] {
            assert_eq!(diagnose(None, None, &system_zone), None);
        }
    }

    #[test]
    fn messages_show_control_characters_in_tz() {
        // A carriage return would hide the start of the warning
        let tz = "Europe/Helsinki\r";
        let problem = diagnose(Some(tz), None, &machine("Etc/UTC"));
        let message = problem.expect("no warning").message();
        assert!(message.contains(r"'Europe/Helsinki\r'"), "{message}");
        assert!(!message.contains('\r'), "{message}");
    }

    #[test]
    fn tz_forcing_utc_message_names_the_zone_and_the_tz_value() {
        let message = forces_utc("UTC", "Europe/Helsinki").unwrap().message();
        assert!(message.contains("(Europe/Helsinki)"), "{message}");
        assert!(message.contains("'UTC'"), "{message}");

        let message = forces_utc("", "Europe/Helsinki").unwrap().message();
        assert!(message.contains("empty value"), "{message}");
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

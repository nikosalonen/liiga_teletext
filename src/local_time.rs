//! The current time in the user's time zone.

use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{Timestamp, ZonedDateTime};

/// The time zone every date and time on screen is in: the one `TZ` names, else
/// the one the machine is set to, else UTC. On Windows `TZ` is ignored.
///
/// Use this instead of `TimeZone::system()` and `ZonedDateTime::now()`. Those
/// go straight to UTC when `TZ` can't be read, so a typo in it would shift
/// every game time. `timezone_check` warns about such a `TZ`.
pub fn zone() -> TimeZone {
    let machine_zone = || TimeZone::try_system_with_tz_env(None);
    if cfg!(windows) {
        machine_zone()
    } else {
        TimeZone::try_system().or_else(|_| machine_zone())
    }
    .unwrap_or(TimeZone::UTC)
}

pub fn now() -> ZonedDateTime {
    Timestamp::now().to_zoned_datetime(zone())
}

pub fn today() -> Date {
    now().date()
}

#[cfg(test)]
mod tests {
    use jiff::tz::TimeZoneDatabase;

    #[test]
    fn binary_carries_its_own_zone_data() {
        // Without jiff's `tzdb-bundle-always` feature, a system that names its
        // zone but has no /usr/share/zoneinfo shows game times in UTC
        assert!(TimeZoneDatabase::bundled().get("Europe/Helsinki").is_ok());
    }
}

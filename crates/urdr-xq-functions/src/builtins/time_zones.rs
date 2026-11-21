//! A small table of time zones, for the `$place` argument of
//! `fn:format-dateTime` and its date and time variants (F&O 3.1, section
//! 9.8.4.8): the zones of a few countries, with their names and the
//! daylight-saving rules in use since 2007 (United States) and 1996
//! (European Union). It is not the IANA database: a zone or country it
//! does not list is ignored, as the specification allows.

use urdr_xdm::datetime::days_from_civil;
use urdr_xsd_types::days_in_month;

/// When a zone keeps daylight-saving time.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Rule {
    /// Never.
    None,
    /// From 02:00 local time on the second Sunday of March to 02:00 local
    /// time on the first Sunday of November.
    Us,
    /// From 01:00 UTC on the last Sunday of March to 01:00 UTC on the
    /// last Sunday of October.
    Eu,
}

/// A time zone: its IANA name, its standard offset from UTC in minutes,
/// and its names in standard and daylight-saving time.
pub(super) struct Zone {
    id: &'static str,
    standard: i16,
    standard_name: &'static str,
    daylight_name: &'static str,
    rule: Rule,
}

const fn zone(
    id: &'static str,
    standard: i16,
    standard_name: &'static str,
    daylight_name: &'static str,
    rule: Rule,
) -> Zone {
    Zone {
        id,
        standard,
        standard_name,
        daylight_name,
        rule,
    }
}

/// The zones Urdr knows. The order matters where two have the same
/// offset: the first is the name a country code gives.
const ZONES: &[Zone] = &[
    zone("UTC", 0, "UTC", "UTC", Rule::None),
    zone("Etc/UTC", 0, "UTC", "UTC", Rule::None),
    zone("America/New_York", -300, "EST", "EDT", Rule::Us),
    zone("America/Chicago", -360, "CST", "CDT", Rule::Us),
    zone("America/Denver", -420, "MST", "MDT", Rule::Us),
    zone("America/Phoenix", -420, "MST", "MST", Rule::None),
    zone("America/Los_Angeles", -480, "PST", "PDT", Rule::Us),
    zone("America/Anchorage", -540, "AKST", "AKDT", Rule::Us),
    zone("Pacific/Honolulu", -600, "HST", "HST", Rule::None),
    zone("Europe/London", 0, "GMT", "BST", Rule::Eu),
    zone("Europe/Paris", 60, "CET", "CEST", Rule::Eu),
    zone("Europe/Berlin", 60, "CET", "CEST", Rule::Eu),
    zone("Europe/Prague", 60, "CET", "CEST", Rule::Eu),
    zone("Europe/Rome", 60, "CET", "CEST", Rule::Eu),
    zone("Europe/Madrid", 60, "CET", "CEST", Rule::Eu),
    zone("Europe/Amsterdam", 60, "CET", "CEST", Rule::Eu),
    zone("Europe/Brussels", 60, "CET", "CEST", Rule::Eu),
    zone("Europe/Vienna", 60, "CET", "CEST", Rule::Eu),
    zone("Europe/Zurich", 60, "CET", "CEST", Rule::Eu),
    zone("Europe/Warsaw", 60, "CET", "CEST", Rule::Eu),
    zone("Europe/Stockholm", 60, "CET", "CEST", Rule::Eu),
    zone("Europe/Helsinki", 120, "EET", "EEST", Rule::Eu),
    zone("Europe/Athens", 120, "EET", "EEST", Rule::Eu),
    zone("Asia/Kolkata", 330, "IST", "IST", Rule::None),
    zone("Asia/Shanghai", 480, "CST", "CST", Rule::None),
    zone("Asia/Tokyo", 540, "JST", "JST", Rule::None),
];

/// The zones of each country, by ISO 3166 code.
const COUNTRIES: &[(&str, &[&str])] = &[
    (
        "us",
        &[
            "America/New_York",
            "America/Chicago",
            "America/Denver",
            "America/Phoenix",
            "America/Los_Angeles",
            "America/Anchorage",
            "Pacific/Honolulu",
        ],
    ),
    ("gb", &["Europe/London"]),
    ("fr", &["Europe/Paris"]),
    ("de", &["Europe/Berlin"]),
    ("cz", &["Europe/Prague"]),
    ("it", &["Europe/Rome"]),
    ("es", &["Europe/Madrid"]),
    ("nl", &["Europe/Amsterdam"]),
    ("be", &["Europe/Brussels"]),
    ("at", &["Europe/Vienna"]),
    ("ch", &["Europe/Zurich"]),
    ("pl", &["Europe/Warsaw"]),
    ("se", &["Europe/Stockholm"]),
    ("fi", &["Europe/Helsinki"]),
    ("gr", &["Europe/Athens"]),
    ("in", &["Asia/Kolkata"]),
    ("cn", &["Asia/Shanghai"]),
    ("jp", &["Asia/Tokyo"]),
];

/// The zone an IANA name such as `America/New_York` names, if Urdr knows
/// it.
pub(super) fn named(place: &str) -> Option<&'static Zone> {
    ZONES.iter().find(|z| z.id == place)
}

fn find(id: &str) -> Option<&'static Zone> {
    ZONES.iter().find(|z| z.id == id)
}

/// Sunday is 0, for a day numbered as `days_from_civil` numbers them.
/// 1970-01-01 was a Thursday.
fn weekday(day: i64) -> i64 {
    (day - days_from_civil(1970, 1, 1) + 4).rem_euclid(7)
}

/// The day number of the `n`th Sunday of a month, from 1.
fn nth_sunday(year: i64, month: u8, n: i64) -> i64 {
    let first = days_from_civil(year, month, 1);
    first + (7 - weekday(first)) % 7 + 7 * (n - 1)
}

fn last_sunday(year: i64, month: u8) -> i64 {
    let last = days_from_civil(year, month, days_in_month(year, month));
    last - weekday(last)
}

impl Zone {
    /// The offset and name in force at `utc`, seconds in UTC counted as
    /// [`DateTime::instant`](urdr_xdm::DateTime::instant) counts them;
    /// `None` gives standard time (a time of day without a date).
    pub(super) fn at(&self, utc: Option<i64>) -> (i16, &'static str) {
        let daylight = utc.is_some_and(|t| self.daylight(t));
        if daylight {
            (self.standard + 60, self.daylight_name)
        } else {
            (self.standard, self.standard_name)
        }
    }

    fn daylight(&self, utc: i64) -> bool {
        let year = urdr_xdm::datetime::civil_from_days(utc.div_euclid(86_400)).0;
        let at = |day: i64, minute_utc: i64| day * 86_400 + minute_utc * 60;
        let (start, end) = match self.rule {
            Rule::None => return false,
            Rule::Us if year >= 2007 => {
                let standard = i64::from(self.standard);
                (
                    at(nth_sunday(year, 3, 2), 120 - standard),
                    at(nth_sunday(year, 11, 1), 120 - standard - 60),
                )
            }
            Rule::Eu if year >= 1996 => {
                (at(last_sunday(year, 3), 60), at(last_sunday(year, 10), 60))
            }
            _ => return false,
        };
        (start..end).contains(&utc)
    }
}

/// The name of the timezone `offset` (minutes) at `utc` for `place`: the
/// zone `place` names, or the zone of country `place` with that offset,
/// or else any known zone with it. `None` when no zone fits.
pub(super) fn name(offset: i16, utc: Option<i64>, place: &str) -> Option<&'static str> {
    if let Some(z) = named(place) {
        let (o, name) = z.at(utc);
        return (o == offset).then_some(name);
    }
    let country = place.to_ascii_lowercase();
    let local = COUNTRIES
        .iter()
        .find(|(c, _)| *c == country)
        .map(|(_, ids)| *ids)
        .unwrap_or_default();
    let fits = |z: &&Zone| z.at(utc).0 == offset;
    local
        .iter()
        .filter_map(|id| find(id))
        .find(fits)
        .or_else(|| ZONES.iter().find(fits))
        .map(|z| z.at(utc).1)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).
    use super::*;

    fn utc(y: i64, m: u8, d: u8, h: i64) -> i64 {
        days_from_civil(y, m, d) * 86_400 + h * 3_600
    }

    #[test]
    fn daylight_saving_follows_the_rules() {
        let ny = named("America/New_York").unwrap();
        assert_eq!(ny.at(Some(utc(2018, 1, 1, 12))), (-300, "EST"));
        assert_eq!(ny.at(Some(utc(2018, 7, 1, 12))), (-240, "EDT"));
        // 2018-03-11 is the second Sunday of March: 02:00 EST is 07:00 UTC.
        assert_eq!(ny.at(Some(utc(2018, 3, 11, 6))).1, "EST");
        assert_eq!(ny.at(Some(utc(2018, 3, 11, 7))).1, "EDT");
        // 2018-11-04: 02:00 EDT is 06:00 UTC.
        assert_eq!(ny.at(Some(utc(2018, 11, 4, 5))).1, "EDT");
        assert_eq!(ny.at(Some(utc(2018, 11, 4, 6))).1, "EST");
        let london = named("Europe/London").unwrap();
        // 2018-03-25 and 2018-10-28 are the last Sundays.
        assert_eq!(london.at(Some(utc(2018, 3, 25, 0))).1, "GMT");
        assert_eq!(london.at(Some(utc(2018, 3, 25, 1))).1, "BST");
        assert_eq!(london.at(Some(utc(2018, 10, 28, 1))).1, "GMT");
        assert_eq!(london.at(None).1, "GMT");
    }

    #[test]
    fn names_for_a_country() {
        let winter = Some(utc(2018, 1, 1, 12));
        let summer = Some(utc(2018, 7, 1, 12));
        assert_eq!(name(-300, winter, "us"), Some("EST"));
        assert_eq!(name(-300, summer, "us"), Some("CDT"));
        assert_eq!(name(-600, winter, "us"), Some("HST"));
        assert_eq!(name(0, summer, "us"), Some("UTC"));
        assert_eq!(name(330, winter, "us"), Some("IST"));
        assert_eq!(name(780, winter, "us"), None);
        assert_eq!(name(60, summer, "gb"), Some("BST"));
        assert_eq!(name(-300, summer, "America/New_York"), None);
    }
}

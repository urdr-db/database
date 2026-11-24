//! Time zones for the `$place` argument of `fn:format-dateTime` and its
//! date and time variants (F&O 3.1, section 9.8.4.8). An IANA name such
//! as `America/New_York` is looked up in the IANA time zone database that
//! Urdr carries (through `jiff`, so it does not depend on the host's
//! files), which gives the offset and the abbreviation in force at any
//! instant. A country code chooses among that country's zones in a small
//! table; a place Urdr does not know is ignored, as the specification
//! allows.

use jiff::Timestamp;
use jiff::tz::TimeZone;
use urdr_xdm::datetime::days_from_civil;

/// The zones named when a country code or no known place is given, in
/// order of preference: the first zone with the right offset gives the
/// name.
const KNOWN: &[&str] = &[
    "UTC",
    "America/New_York",
    "America/Chicago",
    "America/Denver",
    "America/Phoenix",
    "America/Los_Angeles",
    "America/Anchorage",
    "Pacific/Honolulu",
    "Europe/London",
    "Europe/Paris",
    "Europe/Helsinki",
    "Asia/Kolkata",
    "Asia/Shanghai",
    "Asia/Tokyo",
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

/// A time zone of the IANA database.
pub(super) struct Zone(TimeZone);

/// The zone an IANA name such as `America/New_York` names, if the
/// database has it.
pub(super) fn named(place: &str) -> Option<Zone> {
    // Only names that look like IANA identifiers: a country code such as
    // `us` must not find a zone of that name.
    if !(place.contains('/') || place.eq_ignore_ascii_case("UTC")) {
        return None;
    }
    jiff::tz::db().get(place).ok().map(Zone)
}

/// Seconds since 1970 in UTC, for the start of 1 January and 1 July of 2001.
const JANUARY: i64 = 978_307_200;
const JULY: i64 = 993_945_600;

impl Zone {
    /// The offset (minutes) and abbreviation in force at `utc`, seconds
    /// in UTC counted as
    /// [`DateTime::instant`](urdr_xdm::DateTime::instant) counts them;
    /// `None` gives standard time (a time of day without a date).
    pub(super) fn at(&self, utc: Option<i64>) -> (i16, String) {
        // Unix seconds.
        let at = |t: i64| {
            let ts = Timestamp::from_second(t).unwrap_or(Timestamp::UNIX_EPOCH);
            self.0.to_offset_info(ts)
        };
        let info = match utc {
            // `instant` counts from 0000-03-01.
            Some(t) => at(t - days_from_civil(1970, 1, 1) * 86_400),
            // Standard time: whichever of January and July is not
            // daylight-saving time in this hemisphere.
            None => {
                let january = at(JANUARY);
                if january.dst().is_dst() {
                    at(JULY)
                } else {
                    january
                }
            }
        };
        let minutes = i16::try_from(info.offset().seconds() / 60).unwrap_or(0);
        (minutes, info.abbreviation().to_owned())
    }
}

/// The name of the timezone `offset` (minutes) at `utc` for `place`: the
/// zone `place` names, or the zone of country `place` with that offset,
/// or else any known zone with it. `None` when no zone fits.
pub(super) fn name(offset: i16, utc: Option<i64>, place: &str) -> Option<String> {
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
    local
        .iter()
        .chain(KNOWN)
        .filter_map(|id| named(id))
        .map(|z| z.at(utc))
        .find(|(o, _)| *o == offset)
        .map(|(_, name)| name)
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
        assert_eq!(ny.at(Some(utc(2018, 1, 1, 12))), (-300, "EST".to_owned()));
        assert_eq!(ny.at(Some(utc(2018, 7, 1, 12))), (-240, "EDT".to_owned()));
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
        // Any zone of the database, in either hemisphere.
        let sydney = named("Australia/Sydney").unwrap();
        assert_eq!(
            sydney.at(Some(utc(2018, 1, 1, 0))),
            (660, "AEDT".to_owned())
        );
        assert_eq!(sydney.at(None), (600, "AEST".to_owned()));
        assert!(named("us").is_none());
        assert!(named("Nowhere/Atlantis").is_none());
    }

    #[test]
    fn names_for_a_country() {
        let winter = Some(utc(2018, 1, 1, 12));
        let summer = Some(utc(2018, 7, 1, 12));
        assert_eq!(name(-300, winter, "us"), Some("EST".to_owned()));
        assert_eq!(name(-300, summer, "us"), Some("CDT".to_owned()));
        assert_eq!(name(-600, winter, "us"), Some("HST".to_owned()));
        assert_eq!(name(0, summer, "us"), Some("UTC".to_owned()));
        assert_eq!(name(330, winter, "us"), Some("IST".to_owned()));
        assert_eq!(name(780, winter, "us"), None);
        assert_eq!(name(60, summer, "gb"), Some("BST".to_owned()));
        assert_eq!(name(-300, summer, "America/New_York"), None);
    }
}

//! Texts for numbers, times, paths, and changes.

use std::path::{MAIN_SEPARATOR, Path};

use jiff::{Timestamp, tz::TimeZone};
use nenrin_git::ChangeKind;

const MINUTE: i64 = 60;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;
/// Older events show their date instead of their age.
const DATE_AFTER: i64 = 7 * DAY;
/// The text in place of a password.
const HIDDEN: &str = "•••";

/// Returns the letter that marks how a file changed.
pub const fn change_letter(kind: ChangeKind) -> &'static str {
    match kind {
        ChangeKind::Added => "A",
        ChangeKind::Modified => "M",
        ChangeKind::Deleted => "D",
        ChangeKind::Renamed => "R",
        ChangeKind::Copied => "C",
        ChangeKind::TypeChanged => "T",
        ChangeKind::Untracked => "U",
    }
}

/// Returns the word that tells how a file changed.
pub const fn change_name(kind: ChangeKind) -> &'static str {
    match kind {
        ChangeKind::Added => "Added",
        ChangeKind::Modified => "Modified",
        ChangeKind::Deleted => "Deleted",
        ChangeKind::Renamed => "Renamed",
        ChangeKind::Copied => "Copied",
        ChangeKind::TypeChanged => "Type changed",
        ChangeKind::Untracked => "Untracked",
    }
}

/// Returns the address of a remote without its password.
///
/// The name of a user can be an access token too. Only SSH never has a secret
/// name, and the name `git` belongs to most of its addresses.
pub fn address(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_owned();
    };
    let (server, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    match server.rsplit_once('@') {
        Some((user, host)) if user.contains(':') || !scheme.to_lowercase().contains("ssh") => {
            format!("{scheme}://{HIDDEN}@{host}{path}")
        }
        _ => url.to_owned(),
    }
}

/// Returns the current time in seconds since 1970.
pub fn now() -> i64 {
    Timestamp::now().as_second()
}

/// Describes a time by its distance from now, such as "5 min" or "12 Mar 2025".
pub fn age(time: i64, now: i64) -> String {
    age_in(time, now, &TimeZone::system())
}

fn age_in(time: i64, now: i64, zone: &TimeZone) -> String {
    let distance = now - time;
    match distance {
        // The clocks of two computers can differ.
        i64::MIN..MINUTE if distance > -DAY => "now".to_owned(),
        MINUTE..HOUR => format!("{} min", distance / MINUTE),
        HOUR..DAY => format!("{} h", distance / HOUR),
        DAY..DATE_AFTER => count((distance / DAY) as usize, "day"),
        _ => {
            let year = |time| date_with("%Y", time, zone);
            let format = if year(time) == year(now) {
                "%-d %b"
            } else {
                "%-d %b %Y"
            };
            date_with(format, time, zone)
        }
    }
}

/// Returns the complete date and time, such as "12 March 2026, 14:05".
pub fn date_time(time: i64) -> String {
    date_with("%-d %B %Y, %H:%M", time, &TimeZone::system())
}

fn date_with(format: &str, time: i64, zone: &TimeZone) -> String {
    Timestamp::from_second(time)
        .map(|time| {
            time.to_zoned_datetime(zone.clone())
                .strftime(format)
                .to_string()
        })
        .unwrap_or_default()
}

/// Returns a number with its noun, such as "1 file" or "2 files".
pub fn count(number: usize, noun: &str) -> String {
    let digits = digits(number);
    match (number, noun.strip_suffix('y')) {
        (1, _) => format!("{digits} {noun}"),
        // A vowel before the last letter keeps the letter, as in "days".
        (_, Some(stem)) if !stem.ends_with(['a', 'e', 'o', 'u']) => format!("{digits} {stem}ies"),
        _ if noun.ends_with(['h', 's', 'x']) => format!("{digits} {noun}es"),
        _ => format!("{digits} {noun}s"),
    }
}

/// Returns a number with a separator between the thousands.
pub fn digits(number: usize) -> String {
    let digits = number.to_string();
    let mut text = String::with_capacity(digits.len() + digits.len() / 3);
    for (position, digit) in digits.chars().enumerate() {
        if position > 0 && (digits.len() - position).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

/// Returns the size of a file in the units of the Finder, such as "4.2 MB".
pub fn size(bytes: u64) -> String {
    /// The units with their number of bytes.
    const UNITS: [(u64, &str); 4] = [
        (1_000, "KB"),
        (1_000_000, "MB"),
        (1_000_000_000, "GB"),
        (1_000_000_000_000, "TB"),
    ];
    if bytes < UNITS[0].0 {
        let ending = if bytes == 1 { "" } else { "s" };
        return format!("{bytes} byte{ending}");
    }
    // The text has at most one digit after the point.
    let tenths = |unit: u64| bytes.saturating_add(unit / 20) / (unit / 10);
    let is_readable = |(unit, _): &&(u64, &str)| tenths(*unit) < 10_000;
    let (unit, name) = UNITS.iter().find(is_readable).unwrap_or(&UNITS[3]);
    match (tenths(*unit) / 10, tenths(*unit) % 10) {
        (whole, 0) => format!("{whole} {name}"),
        (whole, tenth) => format!("{whole}.{tenth} {name}"),
    }
}

/// Returns a path with `~` instead of the home folder.
pub fn path(path: &Path) -> String {
    std::env::home_dir()
        .and_then(|home| {
            let rest = path.strip_prefix(home).ok()?;
            Some(if rest.as_os_str().is_empty() {
                "~".to_owned()
            } else {
                format!("~{MAIN_SEPARATOR}{}", rest.display())
            })
        })
        .unwrap_or_else(|| path.display().to_string())
}

/// Returns the name of a folder and the short path of its parent.
pub fn name_and_location(path: &Path) -> (String, String) {
    let location = path.parent().map(self::path).unwrap_or_default();
    (folder_and_name(path).1, location)
}

/// Returns the folder and the name of a file. The folder ends with a slash.
pub fn folder_and_name(path: &Path) -> (String, String) {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let folder = path
        .parent()
        .filter(|folder| !folder.as_os_str().is_empty())
        .map(|folder| format!("{}{MAIN_SEPARATOR}", folder.display()))
        .unwrap_or_default();
    (folder, name)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 31 December 2026, 12:00 UTC.
    const NOW: i64 = 1_798_718_400;

    fn age_utc(distance: i64) -> String {
        age_in(NOW - distance, NOW, &TimeZone::UTC)
    }

    #[test]
    fn recent_times_are_distances() {
        assert_eq!(age_utc(0), "now");
        assert_eq!(age_utc(59), "now");
        assert_eq!(age_utc(-30), "now");
        assert_eq!(age_utc(MINUTE), "1 min");
        assert_eq!(age_utc(HOUR - 1), "59 min");
        assert_eq!(age_utc(DAY - 1), "23 h");
        assert_eq!(age_utc(DAY), "1 day");
        assert_eq!(age_utc(6 * DAY), "6 days");
    }

    #[test]
    fn earlier_times_are_dates() {
        assert_eq!(age_utc(DATE_AFTER), "24 Dec");
        assert_eq!(age_utc(400 * DAY), "26 Nov 2025");
        assert_eq!(age_utc(-2 * DAY), "2 Jan 2027");
    }

    #[test]
    fn numbers_have_a_noun() {
        assert_eq!(count(0, "file"), "0 files");
        assert_eq!(count(1, "file"), "1 file");
        assert_eq!(count(12_345, "commit"), "12,345 commits");
        assert_eq!(count(2, "branch"), "2 branches");
        assert_eq!(count(3, "repository"), "3 repositories");
        assert_eq!(count(3, "day"), "3 days");
        assert_eq!(count(2, "stash"), "2 stashes");
    }

    #[test]
    fn digits_have_separators() {
        assert_eq!(digits(999), "999");
        assert_eq!(digits(1_000), "1,000");
        assert_eq!(digits(1_234_567), "1,234,567");
    }

    #[test]
    fn a_size_has_the_largest_unit_that_fits() {
        for (bytes, text) in [
            (0, "0 bytes"),
            (1, "1 byte"),
            (999, "999 bytes"),
            (1_000, "1 KB"),
            (1_549, "1.5 KB"),
            (999_949, "999.9 KB"),
            (999_950, "1 MB"),
            (5_000_000_000, "5 GB"),
            (2_500_000_000_000_000, "2500 TB"),
        ] {
            assert_eq!(size(bytes), text);
        }
    }

    #[test]
    fn an_address_hides_the_user_and_the_password() {
        for (url, shown) in [
            ("https://user:pa@ss@a.com/b/c", "https://•••@a.com/b/c"),
            ("https://token@a.com:80/b/c", "https://•••@a.com:80/b/c"),
            ("HTTPS://token@a.com", "HTTPS://•••@a.com"),
            ("ssh://user:secret@a.com/b", "ssh://•••@a.com/b"),
        ] {
            assert_eq!(address(url), shown);
        }
        for url in [
            "https://a.com/@b/c",
            "ssh://git@a.com:22/b/c",
            "git@a.com:b/c",
            "/srv/a@b:c/d",
            "",
        ] {
            assert_eq!(address(url), url);
        }
    }

    #[test]
    fn a_path_has_a_folder_and_a_name() {
        let parts = |path: &str| folder_and_name(Path::new(path));
        assert_eq!(
            parts("src/ui/a.rs"),
            ("src/ui/".to_owned(), "a.rs".to_owned())
        );
        assert_eq!(parts("a.rs"), (String::new(), "a.rs".to_owned()));
    }

    #[test]
    fn a_folder_has_a_name_and_a_location() {
        let parts = |path: &str| name_and_location(Path::new(path));
        assert_eq!(parts("/tmp/app"), ("app".to_owned(), "/tmp".to_owned()));
        let home = std::env::home_dir().unwrap();
        assert_eq!(
            name_and_location(&home.join("work/app")),
            ("app".to_owned(), "~/work".to_owned())
        );
    }

    #[test]
    fn the_home_folder_is_short() {
        let home = std::env::home_dir().unwrap();
        assert_eq!(path(&home), "~");
        assert_eq!(path(&home.join("work/app")), "~/work/app");
        assert_eq!(path(Path::new("/tmp")), "/tmp");
    }
}

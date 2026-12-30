//! The file name a job is saved under: the sender's job name if Quick Send's
//! rule for a name from the network takes it and it does not start with a
//! dot, else "Printed <date>".

use std::time::{SystemTime, UNIX_EPOCH};

use openplay_abilities::quick_send::sanitize_file_name;

use crate::gate::Format;

/// The name for a job. `job_name` is what the sender called it, if anything.
/// The result always passes `sanitize_file_name` and always ends with the
/// extension of what the document really is, so a PDF named `photo.exe` is
/// saved as `photo.exe.pdf`.
pub fn file_name(job_name: Option<&str>, format: Format, now: SystemTime) -> String {
    let extension = format.extension();
    let fits = |name: &str| {
        let lower = name.to_lowercase();
        lower.ends_with(&format!(".{extension}"))
            || (format == Format::Jpeg && lower.ends_with(".jpeg"))
    };
    job_name
        .and_then(|raw| sanitize_file_name(raw).ok())
        // A name that starts with a dot is a hidden file on Linux and macOS,
        // and some such names are read by programs.
        .filter(|name| !name.starts_with('.'))
        .map(|name| {
            if fits(&name) {
                name
            } else {
                format!("{name}.{extension}")
            }
        })
        // Again, with the extension: it must still fit the length limit.
        .and_then(|name| sanitize_file_name(&name).ok())
        .unwrap_or_else(|| format!("Printed {}.{extension}", date(now)))
}

/// `2026-12-30`, in UTC: the standard library knows no time zone.
fn date(now: SystemTime) -> String {
    let seconds = now.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (year, month, day) = civil(seconds / 86_400);
    format!("{year:04}-{month:02}-{day:02}")
}

/// Year, month and day of a day counted from 1 January 1970 (the usual
/// arithmetic on 400-year eras that start on 1 March).
fn civil(days: u64) -> (u64, u64, u64) {
    let z = days + 719_468;
    let era = z / 146_097;
    let day_of_era = z % 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era + era * 400 + u64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn at(seconds: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(seconds)
    }

    #[test]
    fn days_become_dates() {
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(civil(58), (1970, 2, 28));
        assert_eq!(civil(59), (1970, 3, 1));
        assert_eq!(civil(364), (1970, 12, 31));
        assert_eq!(civil(11_016), (2000, 2, 29));
        assert_eq!(civil(11_017), (2000, 3, 1));
        assert_eq!(civil(19_782), (2024, 2, 29));
        assert_eq!(civil(20_817), (2026, 12, 30));
        assert_eq!(civil(47_540), (2100, 2, 28));
        assert_eq!(civil(47_541), (2100, 3, 1));
        assert_eq!(date(at(1_798_654_846)), "2026-12-30");
    }

    #[test]
    fn a_safe_job_name_is_kept_with_the_real_extension() {
        let now = at(0);
        assert_eq!(
            file_name(Some("Holiday.pdf"), Format::Pdf, now),
            "Holiday.pdf"
        );
        assert_eq!(
            file_name(Some("Holiday.PDF"), Format::Pdf, now),
            "Holiday.PDF"
        );
        assert_eq!(file_name(Some("Holiday"), Format::Pdf, now), "Holiday.pdf");
        assert_eq!(
            file_name(Some("IMG_0001.JPEG"), Format::Jpeg, now),
            "IMG_0001.JPEG"
        );
        assert_eq!(
            file_name(Some("IMG_0001.jpg"), Format::Jpeg, now),
            "IMG_0001.jpg"
        );
        assert_eq!(
            file_name(Some("IMG_0001"), Format::Jpeg, now),
            "IMG_0001.jpg"
        );
        // The name cannot make the file look like another kind.
        assert_eq!(
            file_name(Some("photo.exe"), Format::Pdf, now),
            "photo.exe.pdf"
        );
        assert_eq!(file_name(Some("a.pdf"), Format::Jpeg, now), "a.pdf.jpg");
        assert_eq!(
            file_name(Some("  Report. "), Format::Pdf, now),
            "Report.pdf"
        );
    }

    #[test]
    fn a_refused_or_missing_name_becomes_printed_and_the_date() {
        let now = at(1_798_654_846);
        let long = "x".repeat(300);
        let just_too_long = "x".repeat(198);
        for bad in [
            None,
            Some(""),
            Some("   "),
            Some(".."),
            Some("../../etc/passwd"),
            Some("a/b.pdf"),
            Some("a\\b.pdf"),
            Some("C:evil.pdf"),
            Some("a\0b.pdf"),
            Some("a\nb.pdf"),
            Some("invoice\u{202e}fdp.exe"),
            Some("what?.pdf"),
            Some("CON"),
            Some("nul.pdf"),
            Some(".openplay-print-00000000-1.part"),
            // Hidden on Linux and macOS, and some names there are read by
            // programs: no name that starts with a dot is taken.
            Some(".bashrc"),
            Some(".profile.pdf"),
            Some("  .hidden"),
            Some(long.as_str()),
            // Fits alone, not with ".pdf" added.
            Some(just_too_long.as_str()),
        ] {
            assert_eq!(
                file_name(bad, Format::Pdf, now),
                "Printed 2026-12-30.pdf",
                "{bad:?}"
            );
        }
        assert_eq!(file_name(None, Format::Jpeg, now), "Printed 2026-12-30.jpg");
    }
}

//! Dates of Delphi: days since 30 December 1899, the time of day as a fraction.

use session::Declared;

const MILLISECONDS: i64 = 86_400_000;
/// The first day of the calendar and the first one behind it, as in Delphi.
const FIRST_DAY: f64 = -693_593.0;
const END: f64 = 2_958_466.0;
/// From 1980 to 2099. A number outside is hardly a date in a shop.
const USUAL: std::ops::Range<f64> = 29_221.0..73_051.0;
/// From the first of March of the year 0 to day zero.
const DAYS_BEFORE: i64 = 693_899;
/// 400 years.
const ERA: i64 = 146_097;

struct Moment {
    day: String,
    time: String,
    is_midnight: bool,
}

/// A number of a type that says it is a date. Nothing when it is not.
pub fn describe_declared(number: f64, as_type: Declared) -> Option<String> {
    if as_type == Declared::Number {
        return None;
    }
    let Some(moment) = read_moment(number) else {
        return Some(format!("{number:?} (poza zakresem dat)"));
    };
    let Moment { day, time, .. } = &moment;
    let has_day = number.trunc() != 0.0;
    Some(match as_type {
        Declared::Time if has_day => format!("{time} (razem z datą {day})"),
        Declared::Time => time.clone(),
        _ if number == 0.0 => format!("0 ({day})"),
        // A time in a date makes two equal days different.
        Declared::Date if !moment.is_midnight => format!("{day} (razem z godziną {time})"),
        Declared::Date => day.clone(),
        _ => format!("{day} {time}"),
    })
}

/// A number whose type does not tell whether it is a date.
pub fn guess(number: f64) -> Option<String> {
    let moment = read_moment(number).filter(|_| USUAL.contains(&number))?;
    Some(format!("{} {}", moment.day, moment.time))
}

fn read_moment(number: f64) -> Option<Moment> {
    if !(FIRST_DAY..END).contains(&number) {
        return None;
    }
    // Delphi rounds to milliseconds first. The time of a day before 1899 counts
    // forward too, though the number is negative.
    #[allow(clippy::cast_possible_truncation, reason = "the range is checked")]
    let whole = (number * 86_400_000.0).round() as i64;
    let (day, rest) = (whole / MILLISECONDS, whole.unsigned_abs() % 86_400_000);
    let (seconds, thousandths) = (rest / 1000, rest % 1000);
    let mut time = format!(
        "{:02}:{:02}:{:02}",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    );
    if thousandths > 0 {
        time.push_str(&format!(".{thousandths:03}"));
    }
    Some(Moment {
        day: describe_day(day),
        time,
        is_midnight: rest == 0,
    })
}

/// Years begin in March here, so that the day added in leap years comes last.
fn describe_day(day: i64) -> String {
    let day = day + DAYS_BEFORE;
    let (era, day) = (day.div_euclid(ERA), day.rem_euclid(ERA));
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let day = day - (153 * month + 2) / 5 + 1;
    let (month, next) = match month {
        0..10 => (month + 3, 0),
        _ => (month - 9, 1),
    };
    format!("{:04}-{month:02}-{day:02}", 400 * era + year + next)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_dates_as_their_types_mean() {
        let show = |number, as_type| describe_declared(number, as_type).unwrap_or_default();
        for (number, moment, day, time) in [
            (
                45_000.5,
                "2023-03-15 12:00:00",
                "2023-03-15 (razem z godziną 12:00:00)",
                "12:00:00 (razem z datą 2023-03-15)",
            ),
            (
                45_000.0,
                "2023-03-15 00:00:00",
                "2023-03-15",
                "00:00:00 (razem z datą 2023-03-15)",
            ),
            (0.0, "0 (1899-12-30)", "0 (1899-12-30)", "00:00:00"),
            (
                0.25,
                "1899-12-30 06:00:00",
                "1899-12-30 (razem z godziną 06:00:00)",
                "06:00:00",
            ),
            // Before day zero the time still counts forward.
            (
                -1.25,
                "1899-12-29 06:00:00",
                "1899-12-29 (razem z godziną 06:00:00)",
                "06:00:00 (razem z datą 1899-12-29)",
            ),
        ] {
            assert_eq!(show(number, Declared::DateTime), moment, "{number}");
            assert_eq!(show(number, Declared::Date), day, "{number}");
            assert_eq!(show(number, Declared::Time), time, "{number}");
        }
        assert_eq!(describe_declared(45_000.5, Declared::Number), None);
        for number in [f64::NAN, f64::INFINITY, -693_594.0, 2_958_466.0] {
            assert!(show(number, Declared::DateTime).ends_with("(poza zakresem dat)"));
        }
    }

    #[test]
    fn knows_the_calendar() {
        for (day, date) in [
            (-693_593, "0001-01-01"),
            (1, "1899-12-31"),
            (2, "1900-01-01"),
            (60, "1900-02-28"),
            (61, "1900-03-01"),
            (36_584, "2000-02-28"),
            (36_585, "2000-02-29"),
            (36_586, "2000-03-01"),
            (45_351, "2024-02-29"),
            (45_657, "2024-12-31"),
            (2_958_465, "9999-12-31"),
        ] {
            assert_eq!(describe_day(day), date);
        }
    }

    #[test]
    fn guesses_only_usual_dates() {
        assert_eq!(guess(29_220.99), None);
        assert_eq!(guess(29_221.0).as_deref(), Some("1980-01-01 00:00:00"));
        assert_eq!(guess(73_050.5).as_deref(), Some("2099-12-31 12:00:00"));
        assert_eq!(guess(73_051.0), None);
        assert_eq!(guess(8.5), None);
        // One second, which has no exact fraction, and one thousandth.
        assert_eq!(
            guess(45_000.0 + 1.0 / 86_400.0).as_deref(),
            Some("2023-03-15 00:00:01")
        );
        assert_eq!(
            guess(45_000.0 + 0.001 / 86_400.0).as_deref(),
            Some("2023-03-15 00:00:00.001")
        );
    }
}

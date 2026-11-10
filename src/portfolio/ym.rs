//! Calendar arithmetic over `"YYYY-MM"` month labels.
//!
//! The Portfolio Engine never asks the host what day it is — every date comes
//! from an explicit month label in the request. These helpers are the only
//! place that parses and formats one.

use crate::error::XfingineError;

/// A calendar month, as a year and a 1-12 month number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Ym {
    /// Calendar year.
    pub year: i32,
    /// Calendar month, 1-12.
    pub month: u32,
}

impl Ym {
    /// Parse `"YYYY-MM"`, or the `"YYYY-MM-DD"` a date picker produces — the
    /// day is ignored, because the engine steps a month at a time.
    ///
    /// `field` names the offending input in the error, using the `camelCase`
    /// spelling the caller actually passed.
    pub fn parse(text: &str, field: &str) -> Result<Self, XfingineError> {
        let bad = || {
            XfingineError::InvalidInput(format!(
                "{field} must be a \"YYYY-MM\" month, got {text:?}"
            ))
        };
        let mut parts = text.split('-');
        let year: i32 = parts.next().ok_or_else(bad)?.parse().map_err(|_| bad())?;
        let month: u32 = parts.next().ok_or_else(bad)?.parse().map_err(|_| bad())?;
        if !(1..=12).contains(&month) {
            return Err(XfingineError::InvalidInput(format!(
                "{field} month must be between 01 and 12, got {text:?}"
            )));
        }
        Ok(Self { year, month })
    }

    /// This month advanced by `offset` whole months.
    pub fn plus(self, offset: u32) -> Self {
        let total = self.month as i64 - 1 + offset as i64;
        Self {
            year: self.year + (total / 12) as i32,
            month: (total % 12) as u32 + 1,
        }
    }

    /// Whole months from `self` to `other`, counting both ends — the same
    /// count the UI's `monthsBetween` produces.
    pub fn span_to(self, other: Self) -> i64 {
        (other.year as i64 - self.year as i64) * 12 + other.month as i64 - self.month as i64 + 1
    }

    /// The `"YYYY-MM"` label.
    pub fn label(self) -> String {
        format!("{:04}-{:02}", self.year, self.month)
    }
}

/// Parse an English month name (`"January"`, `"jan"`) into 1-12.
pub fn month_number(name: &str, field: &str) -> Result<u32, XfingineError> {
    const NAMES: [&str; 12] = [
        "january",
        "february",
        "march",
        "april",
        "may",
        "june",
        "july",
        "august",
        "september",
        "october",
        "november",
        "december",
    ];
    let lower = name.trim().to_ascii_lowercase();
    if let Ok(n) = lower.parse::<u32>() {
        if (1..=12).contains(&n) {
            return Ok(n);
        }
    }
    NAMES
        .iter()
        .position(|candidate| {
            *candidate == lower || candidate.starts_with(&lower) && lower.len() >= 3
        })
        .map(|index| index as u32 + 1)
        .ok_or_else(|| {
            XfingineError::InvalidInput(format!("{field} is not a month name, got {name:?}"))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_months_and_dates() {
        assert_eq!(
            Ym::parse("2007-01", "startMonth").unwrap(),
            Ym {
                year: 2007,
                month: 1
            }
        );
        assert_eq!(
            Ym::parse("2007-01-05", "period.from").unwrap(),
            Ym {
                year: 2007,
                month: 1
            }
        );
        assert!(Ym::parse("2007-13", "startMonth").is_err());
        assert!(Ym::parse("nope", "startMonth").is_err());
    }

    #[test]
    fn spans_and_steps() {
        let start = Ym::parse("2007-01", "startMonth").unwrap();
        let end = Ym::parse("2026-09", "endMonth").unwrap();
        assert_eq!(start.span_to(end), 237);
        assert_eq!(start.plus(236), end);
        assert_eq!(start.plus(12).label(), "2008-01");
    }

    #[test]
    fn month_names() {
        assert_eq!(month_number("January", "month").unwrap(), 1);
        assert_eq!(month_number("dec", "month").unwrap(), 12);
        assert_eq!(month_number("7", "month").unwrap(), 7);
        assert!(month_number("Smarch", "month").is_err());
    }
}

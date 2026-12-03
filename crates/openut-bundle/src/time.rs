//! Deterministic bundle timestamps. Callers supply the date and UTC offset.

use std::fmt;

const MICROS_PER_SECOND: i128 = 1_000_000;
const SECONDS_PER_DAY: i128 = 86_400;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Date {
    pub year: i32,
    pub month: u8,
    pub day: u8,
}

impl Date {
    pub fn new(year: i32, month: u8, day: u8) -> Option<Self> {
        let length = match month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 if leap(year) => 29,
            2 => 28,
            _ => return None,
        };
        (day > 0 && day <= length).then_some(Self { year, month, day })
    }

    fn days_since_epoch(self) -> Option<i128> {
        Self::new(self.year, self.month, self.day)?;
        let year = i128::from(self.year);
        // Leap years before January 1, including year zero in this calendar.
        let before_year = 365 * year + (year + 3).div_euclid(4) - (year + 99).div_euclid(100)
            + (year + 399).div_euclid(400);
        let before_month = [0_i128, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334]
            [usize::from(self.month - 1)];
        Some(
            before_year
                + before_month
                + i128::from(self.month > 2 && leap(self.year))
                + i128::from(self.day - 1)
                - 719_528,
        )
    }
}

impl Default for Date {
    fn default() -> Self {
        Self {
            year: 1970,
            month: 1,
            day: 1,
        }
    }
}

impl fmt::Display for Date {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.year < 0 {
            write!(
                f,
                "-{:04}-{:02}-{:02}",
                -i64::from(self.year),
                self.month,
                self.day
            )
        } else {
            write!(f, "{:04}-{:02}-{:02}", self.year, self.month, self.day)
        }
    }
}

fn leap(year: i32) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum TimeBase {
    Absolute,
    Relative,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Timestamp {
    pub micros: i64,
    pub base: TimeBase,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct TimeConfig {
    pub date: Date,
    pub utc_offset_minutes: i16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TimeError {
    UnknownFormat,
    InvalidValue,
}

impl fmt::Display for TimeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::UnknownFormat => "unknown time format",
            Self::InvalidValue => "invalid time value",
        })
    }
}

impl std::error::Error for TimeError {}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum NumericUnit {
    Micros,
    Millis,
    Seconds,
    Relative,
}

impl NumericUnit {
    fn decimal_scale(self) -> i128 {
        match self {
            Self::Micros => 0,
            Self::Millis => 3,
            Self::Seconds | Self::Relative => 6,
        }
    }

    fn base(self) -> TimeBase {
        if self == Self::Relative {
            TimeBase::Relative
        } else {
            TimeBase::Absolute
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Format {
    Numeric(NumericUnit),
    FullDate,
    MonthDay,
}

#[derive(Clone, Debug)]
pub struct TimeParser {
    config: TimeConfig,
    format: Option<Format>,
}

impl TimeParser {
    pub fn new(config: TimeConfig) -> Self {
        Self {
            config,
            format: None,
        }
    }

    pub fn parse(&mut self, text: &str) -> Result<Timestamp, TimeError> {
        let text = text.trim();
        // Nonfinite numeric values cannot select a magnitude bucket.
        if [
            "nan",
            "+nan",
            "-nan",
            "inf",
            "+inf",
            "-inf",
            "infinity",
            "+infinity",
            "-infinity",
        ]
        .iter()
        .any(|value| text.eq_ignore_ascii_case(value))
        {
            return Err(TimeError::InvalidValue);
        }
        let bytes = text.as_bytes();
        let number = Decimal::parse(bytes);
        let format = if let Some(number) = &number {
            Format::Numeric(number.unit())
        } else if bytes.get(4) == Some(&b'-')
            && bytes.get(7) == Some(&b'-')
            && bytes.get(10) == Some(&b' ')
        {
            Format::FullDate
        } else if bytes.get(2) == Some(&b'-') && bytes.get(5) == Some(&b' ') {
            Format::MonthDay
        } else {
            return Err(if self.format.is_some() {
                TimeError::InvalidValue
            } else {
                TimeError::UnknownFormat
            });
        };
        if self.format.is_some_and(|previous| previous != format) {
            return Err(TimeError::InvalidValue);
        }
        // Recognizable but invalid first values still select the file's shape.
        self.format = Some(format);
        let (micros, base) = match format {
            Format::Numeric(unit) => (
                number.ok_or(TimeError::InvalidValue)?.micros(unit)?,
                unit.base(),
            ),
            Format::FullDate | Format::MonthDay => {
                (self.local_micros(bytes, format)?, TimeBase::Absolute)
            }
        };
        Ok(Timestamp { micros, base })
    }

    fn local_micros(&self, bytes: &[u8], format: Format) -> Result<i64, TimeError> {
        let invalid = TimeError::InvalidValue;
        let (date, clock, fraction_required) = if format == Format::FullDate {
            let year = digits(bytes.get(..4).ok_or(invalid)?).ok_or(invalid)?;
            let month = digits(bytes.get(5..7).ok_or(invalid)?).ok_or(invalid)?;
            let day = digits(bytes.get(8..10).ok_or(invalid)?).ok_or(invalid)?;
            (
                Date::new(year as i32, month as u8, day as u8).ok_or(invalid)?,
                bytes.get(11..).ok_or(invalid)?,
                false,
            )
        } else {
            Date::new(
                self.config.date.year,
                self.config.date.month,
                self.config.date.day,
            )
            .ok_or(invalid)?;
            let month = digits(bytes.get(..2).ok_or(invalid)?).ok_or(invalid)? as u8;
            let day = digits(bytes.get(3..5).ok_or(invalid)?).ok_or(invalid)? as u8;
            let year = if (month, day) > (self.config.date.month, self.config.date.day) {
                self.config.date.year.checked_sub(1).ok_or(invalid)?
            } else {
                self.config.date.year
            };
            (
                Date::new(year, month, day).ok_or(invalid)?,
                bytes.get(6..).ok_or(invalid)?,
                true,
            )
        };
        if (clock.len() != 12 && (fraction_required || clock.len() != 8))
            || clock.get(2) != Some(&b':')
            || clock.get(5) != Some(&b':')
        {
            return Err(invalid);
        }
        let hour = digits(clock.get(..2).ok_or(invalid)?).ok_or(invalid)?;
        let minute = digits(clock.get(3..5).ok_or(invalid)?).ok_or(invalid)?;
        let second = digits(clock.get(6..8).ok_or(invalid)?).ok_or(invalid)?;
        if hour > 23 || minute > 59 || second > 59 {
            return Err(invalid);
        }
        let fraction = if clock.len() == 12 {
            if clock[8] != b'.' {
                return Err(invalid);
            }
            digits(&clock[9..]).ok_or(invalid)? * 1_000
        } else {
            0
        };
        let seconds = date.days_since_epoch().ok_or(invalid)? * SECONDS_PER_DAY
            + i128::from(hour * 3_600 + minute * 60 + second)
            - i128::from(self.config.utc_offset_minutes) * 60;
        i64::try_from(seconds * MICROS_PER_SECOND + i128::from(fraction)).map_err(|_| invalid)
    }
}

fn digits(bytes: &[u8]) -> Option<u32> {
    if bytes.is_empty() {
        return None;
    }
    bytes.iter().try_fold(0_u32, |value, byte| {
        byte.is_ascii_digit().then_some(())?;
        value.checked_mul(10)?.checked_add(u32::from(byte - b'0'))
    })
}

struct Decimal<'a> {
    mantissa: &'a [u8],
    negative: bool,
    integer_digits: usize,
    fractional_digits: usize,
    exponent: i128,
    leading_zeros: usize,
    significant_digits: usize,
}

impl<'a> Decimal<'a> {
    fn parse(bytes: &'a [u8]) -> Option<Self> {
        let negative = bytes.first() == Some(&b'-');
        let begin = usize::from(matches!(bytes.first(), Some(b'+' | b'-')));
        let mut cursor = begin;
        while bytes.get(cursor).is_some_and(u8::is_ascii_digit) {
            cursor += 1;
        }
        let integer_digits = cursor - begin;
        let mut fractional_digits = 0;
        if bytes.get(cursor) == Some(&b'.') {
            cursor += 1;
            let fraction_begin = cursor;
            while bytes.get(cursor).is_some_and(u8::is_ascii_digit) {
                cursor += 1;
            }
            fractional_digits = cursor - fraction_begin;
        }
        if integer_digits + fractional_digits == 0 {
            return None;
        }
        let mantissa = &bytes[begin..cursor];
        let mut exponent = 0_i128;
        if matches!(bytes.get(cursor), Some(b'e' | b'E')) {
            cursor += 1;
            let negative_exponent = bytes.get(cursor) == Some(&b'-');
            if matches!(bytes.get(cursor), Some(b'+' | b'-')) {
                cursor += 1;
            }
            let exponent_begin = cursor;
            while let Some(byte) = bytes.get(cursor).filter(|byte| byte.is_ascii_digit()) {
                exponent = exponent
                    .saturating_mul(10)
                    .saturating_add(i128::from(*byte - b'0'));
                cursor += 1;
            }
            if cursor == exponent_begin {
                return None;
            }
            if negative_exponent {
                exponent = -exponent;
            }
        }
        if cursor != bytes.len() {
            return None;
        }
        let leading_zeros = mantissa
            .iter()
            .filter(|byte| byte.is_ascii_digit())
            .take_while(|byte| **byte == b'0')
            .count();
        let significant_digits = integer_digits + fractional_digits - leading_zeros;
        Some(Self {
            mantissa,
            negative,
            integer_digits,
            fractional_digits,
            exponent,
            leading_zeros,
            significant_digits,
        })
    }

    fn unit(&self) -> NumericUnit {
        let order = self
            .exponent
            .saturating_add(self.integer_digits as i128)
            .saturating_sub(self.leading_zeros as i128)
            .saturating_sub(1);
        if self.significant_digits == 0 {
            NumericUnit::Relative
        } else if order >= 15 {
            NumericUnit::Micros
        } else if order >= 12 {
            NumericUnit::Millis
        } else if order >= 9 {
            NumericUnit::Seconds
        } else {
            NumericUnit::Relative
        }
    }

    fn micros(&self, unit: NumericUnit) -> Result<i64, TimeError> {
        let invalid = TimeError::InvalidValue;
        if self.significant_digits == 0 {
            return Ok(0);
        }
        let scale = self
            .exponent
            .saturating_sub(self.fractional_digits as i128)
            .saturating_add(unit.decimal_scale());
        let count = (self.significant_digits as i128).saturating_add(scale);
        if count <= 0 {
            return Ok(0);
        }
        if count > 19 {
            return Err(invalid);
        }
        let count = usize::try_from(count).map_err(|_| invalid)?;
        let mut value = 0_i128;
        let mut significant = self
            .mantissa
            .iter()
            .filter(|byte| byte.is_ascii_digit())
            .skip(self.leading_zeros);
        for _ in 0..count {
            let digit = significant.next().map_or(0, |byte| *byte - b'0');
            value = value * 10 + i128::from(digit);
        }
        if self.negative {
            value = -value;
        }
        i64::try_from(value).map_err(|_| invalid)
    }
}

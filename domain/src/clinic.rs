//! Pure rules shared by admission and clinical intake.
use serde::{Deserialize, Serialize};
use time::{Date, macros::format_description};
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

pub fn date(input: &str) -> Option<Date> {
    let day = Date::parse(input, format_description!("[year]-[month]-[day]")).ok()?;
    (day.year() > 0 && day.to_string() == input).then_some(day)
}

pub fn clean(input: &str) -> String {
    single_space(visible_chars(input).nfc())
}

// Appointment free text round-trips precomposed and decomposed Vietnamese
// exactly; the existing whitespace and invisible-character policy still applies.
pub fn clean_preserving_composition(input: &str) -> String {
    single_space(visible_chars(input))
}

fn visible_chars(input: &str) -> impl Iterator<Item = char> {
    input.chars().filter(|c| {
        !matches!(
            c,
            '\u{200b}' | '\u{200c}' | '\u{200d}' | '\u{feff}' | '\u{ad}'
        )
    })
}

fn single_space(chars: impl Iterator<Item = char>) -> String {
    chars
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

// Keep the prefix for display. PostgreSQL phone_key maps national and +84 forms.
pub fn compact_phone(input: &str) -> Option<String> {
    let value: String = input
        .chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, '-' | '.' | '(' | ')' | '/'))
        .collect();
    let digits = value.strip_prefix('+').unwrap_or(&value);
    ((7..=15).contains(&digits.len()) && digits.bytes().all(|c| c.is_ascii_digit()))
        .then_some(value)
}

// Accent folding is for patient lookup only, never for matching drugs.
pub fn search_key(input: &str) -> String {
    clean(input)
        .to_lowercase()
        .nfd()
        .filter(|c| !is_combining_mark(*c))
        .map(|c| if c == 'đ' { 'd' } else { c })
        .collect()
}

#[derive(Deserialize, Serialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Allergy {
    Unknown,
    None,
    Present,
}

impl Allergy {
    pub fn code(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::None => "none",
            Self::Present => "present",
        }
    }
    pub fn valid(self, details: Option<&str>) -> bool {
        match (self, details) {
            (Self::Present, Some(text)) => {
                (1..=1000).contains(&text.chars().count()) && !text.contains('\0')
            }
            (Self::Unknown | Self::None, None) => true,
            _ => false,
        }
    }
}

pub fn can_transition(from: &str, to: &str) -> bool {
    matches!(
        (from, to),
        ("registered", "waiting")
            | ("waiting", "in_progress")
            | ("in_progress", "completed")
            | ("waiting" | "in_progress", "cancelled")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_and_clinical_text_are_distinct() {
        let value = " Đa\u{306}\u{323}ng\u{200b}\u{200c}\u{200d}\u{feff}\u{ad}\u{a0}  Mẫu ";
        assert_eq!(clean(value), "Đặng Mẫu");
        assert_eq!(search_key(value), "dang mau");
        assert!(!Allergy::Present.valid(Some(&clean(" \u{200b} "))));
        assert!(!Allergy::None.valid(Some("x")));
        assert!(Allergy::Unknown.valid(None));
    }

    #[test]
    fn closed_is_final() {
        for from in ["cancelled", "completed"] {
            for to in [
                "registered",
                "waiting",
                "in_progress",
                "completed",
                "cancelled",
            ] {
                assert!(!can_transition(from, to));
            }
        }
    }
}

/// Integer tenths of kg and cm. Result in tenths of kg/m².
pub fn bmi_tenths(weight: i64, height: i64) -> Option<i64> {
    if !(1..=5000).contains(&weight) || !(200..=2600).contains(&height) {
        return None;
    }
    let square = height * height;
    Some((weight * 1_000_000 + square / 2) / square)
}

#[test]
fn bmi_half_up() {
    assert_eq!(bmi_tenths(801, 2000), Some(200));
    assert_eq!(bmi_tenths(802, 2000), Some(201));
    assert_eq!(bmi_tenths(803, 2000), Some(201));
    assert_eq!(bmi_tenths(800, 0), None);
}

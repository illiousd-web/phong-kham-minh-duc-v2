//! K8 matching rules. Never replace the original display text with this key.
use unicode_normalization::UnicodeNormalization;
use unicode_properties::{GeneralCategory, UnicodeGeneralCategory};

/// One key for catalog uniqueness, lookup and allergy text. Keep punctuation
/// and word boundaries; this is not a clinical synonym or similarity matcher.
pub fn drug_key(input: &str) -> String {
    use GeneralCategory::{Control, EnclosingMark, Format, NonspacingMark, SpacingMark};
    let mut key = String::new();
    let mut space = false;
    for c in input.nfkd().flat_map(char::to_lowercase) {
        if c.is_whitespace() {
            space = !key.is_empty();
            continue;
        }
        // Cf includes soft hyphen, BOM, zero-width and bidi controls. Also
        // remove marks, non-whitespace controls, blank fillers and reserved
        // default-ignorables that aren't assigned to those categories.
        if matches!(
            c.general_category(),
            Format | Control | NonspacingMark | SpacingMark | EnclosingMark
        ) || matches!(c, '\u{115f}' | '\u{1160}' | '\u{2065}' | '\u{2800}'
                | '\u{fff0}'..='\u{fff8}' | '\u{e0000}'..='\u{e0fff}')
        {
            continue;
        }
        if space {
            key.push(' ');
            space = false;
        }
        match c {
            'đ' => key.push('d'),
            'ß' => key.push_str("ss"),
            'ς' => key.push('σ'),
            _ => key.push(c),
        }
    }
    key
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folds_vietnamese_compatibility_and_space_without_losing_boundaries() {
        for s in [
            "ThUốC ĐỎ",
            "  Thuo\u{302}\u{301}c\u{a0} \tđo\u{309}  ",
            "ＴＨＵＯＣ\u{202f}ＤＯ",
        ] {
            assert_eq!(drug_key(s), "thuoc do");
        }
        assert_ne!(drug_key("A B"), drug_key("AB"));
        assert_ne!(drug_key("A+B"), drug_key("A-B"));
    }

    #[test]
    fn ignores_format_controls_marks_and_fillers_inside_words() {
        for c in [
            '\u{ad}',
            '\u{34f}',
            '\u{61c}',
            '\u{180e}',
            '\u{200b}',
            '\u{200c}',
            '\u{200d}',
            '\u{200e}',
            '\u{202e}',
            '\u{2060}',
            '\u{2067}',
            '\u{2800}',
            '\u{3164}',
            '\u{fe0f}',
            '\u{feff}',
            '\u{fff9}',
            '\u{1d173}',
            '\u{e0061}',
            '\u{e0100}',
        ] {
            assert_eq!(drug_key(&format!("Đ{c}ỏ")), "do");
            assert_eq!(drug_key(&format!(" {c} ")), "");
        }
    }
}

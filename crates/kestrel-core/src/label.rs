#[derive(Debug, Clone, Default)]
pub struct ElementSources {
    pub accessible_name: Option<String>,
    pub visible_text: Option<String>,
    pub ocr_text: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum LabelSource {
    AccessibleName,
    VisibleText,
    OcrText,
    Synthetic,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Label {
    pub text: String,
    pub source: LabelSource,
}

fn non_empty(opt: &Option<String>) -> Option<String> {
    opt.as_ref()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub fn resolve_label(sources: &ElementSources, synthetic_code: &str) -> Label {
    if let Some(name) = non_empty(&sources.accessible_name) {
        return Label { text: name, source: LabelSource::AccessibleName };
    }
    if let Some(text) = non_empty(&sources.visible_text) {
        return Label { text, source: LabelSource::VisibleText };
    }
    if let Some(text) = non_empty(&sources.ocr_text) {
        return Label { text, source: LabelSource::OcrText };
    }
    Label { text: synthetic_code.to_string(), source: LabelSource::Synthetic }
}

pub struct SyntheticAlphabet {
    letters: Vec<char>,
}

impl SyntheticAlphabet {
    pub fn home_row_biased() -> Self {
        let letters = "fjdkslaghertyuwqpnmcvbxz".chars().collect();
        SyntheticAlphabet { letters }
    }

    pub fn generate_codes(&self, count: usize) -> Vec<String> {
        if count == 0 {
            return Vec::new();
        }
        let base = self.letters.len();
        let mut length = 1usize;
        while base.pow(length as u32) < count {
            length += 1;
        }
        let mut codes = Vec::with_capacity(count);
        for i in 0..count {
            let mut n = i;
            let mut chars = vec!['\0'; length];
            for pos in (0..length).rev() {
                chars[pos] = self.letters[n % base];
                n /= base;
            }
            codes.push(chars.into_iter().collect());
        }
        codes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accessible_name_wins_when_present() {
        let sources = ElementSources {
            accessible_name: Some("Send".to_string()),
            visible_text: Some("ignored".to_string()),
            ocr_text: Some("ignored".to_string()),
        };
        let label = resolve_label(&sources, "aa");
        assert_eq!(label, Label { text: "Send".to_string(), source: LabelSource::AccessibleName });
    }

    #[test]
    fn whitespace_only_accessible_name_is_treated_as_absent() {
        let sources = ElementSources {
            accessible_name: Some("   ".to_string()),
            visible_text: Some("Terms of Service".to_string()),
            ocr_text: None,
        };
        let label = resolve_label(&sources, "aa");
        assert_eq!(label, Label { text: "Terms of Service".to_string(), source: LabelSource::VisibleText });
    }

    #[test]
    fn falls_back_to_ocr_text() {
        let sources = ElementSources {
            accessible_name: None,
            visible_text: None,
            ocr_text: Some("Submit".to_string()),
        };
        let label = resolve_label(&sources, "aa");
        assert_eq!(label, Label { text: "Submit".to_string(), source: LabelSource::OcrText });
    }

    #[test]
    fn falls_back_to_synthetic_code_when_all_sources_empty() {
        let sources = ElementSources::default();
        let label = resolve_label(&sources, "fj");
        assert_eq!(label, Label { text: "fj".to_string(), source: LabelSource::Synthetic });
    }

    #[test]
    fn home_row_biased_first_nine_codes_are_home_row_letters_in_order() {
        let alphabet = SyntheticAlphabet::home_row_biased();
        let codes = alphabet.generate_codes(9);
        assert_eq!(codes, vec!["f", "j", "d", "k", "s", "l", "a", "g", "h"]);
    }

    #[test]
    fn codes_beyond_alphabet_size_use_fixed_two_char_length() {
        let alphabet = SyntheticAlphabet::home_row_biased();
        let codes = alphabet.generate_codes(25);
        assert_eq!(&codes[0..3], &["ff".to_string(), "fj".to_string(), "fd".to_string()]);
        assert!(codes.iter().all(|c| c.chars().count() == 2));
    }

    #[test]
    fn generated_codes_are_unique_and_prefix_free() {
        let alphabet = SyntheticAlphabet::home_row_biased();
        let codes = alphabet.generate_codes(50);
        let unique: std::collections::HashSet<_> = codes.iter().collect();
        assert_eq!(unique.len(), codes.len());
        let len = codes[0].chars().count();
        assert!(codes.iter().all(|c| c.chars().count() == len));
    }
}

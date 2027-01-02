//! The flags of the languages a source is heard in, on its row. Drawn
//! (FlagMark in app.slint): Windows has none among its letters.

use stremio_mobile::app::languages_heard;

use crate::Flag;

/// The languages images/flags has a drawing for.
const DRAWN: &[&str] = &[
    "cs", "da", "de", "el", "en", "es", "es-MX", "fi", "fr", "hi", "hu", "it",
    "ja", "ko", "nl", "no", "pl", "pt-BR", "pt-PT", "ro", "ru", "sv", "tr", "uk",
    "zh",
];
/// The rest are a number.
const MOST: usize = 4;

/// `original`: the language the title was made in, when known.
pub fn of(text: &str, original: Option<&str>) -> Vec<Flag> {
    let languages = languages_heard::heard(text, original);
    let mut flags: Vec<Flag> = languages
        .iter()
        .take(MOST)
        .map(|language| Flag {
            language: language.into(),
            code: if DRAWN.contains(&language.as_str()) { String::new() } else { language.to_uppercase() }.into(),
        })
        .collect();
    if languages.len() > MOST {
        flags.push(Flag { language: Default::default(), code: format!("+{}", languages.len() - MOST).into() });
    }
    flags
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drawing_a_code_and_a_number() {
        let flags = of("Film [2021]\n🇬🇧 / 🇧🇬", None);
        assert_eq!((flags[0].language.as_str(), flags[0].code.as_str(), flags[1].code.as_str()), ("en", "", "BG"));
        assert_eq!(of("🇬🇧🇮🇹🇫🇷🇪🇸🇩🇪", None).last().unwrap().code.as_str(), "+1");
    }
}

//! Subtitle and audio languages: addon codes ("pob", "por", "eng", "pt-BR",
//! "en") to one key each, and the name shown. Brazil's and Portugal's
//! Portuguese stay apart.

const NAMES: &[(&str, &[&str], &str)] = &[
    ("pob", &["pob", "pt-br", "ptbr", "pt_br", "pb", "bra", "brazilian"], "Português (Brasil)"),
    ("por", &["por", "pt", "pt-pt", "pt_pt", "portuguese"], "Português (Portugal)"),
    ("eng", &["eng", "en", "en-us", "en-gb", "english"], "English"),
    ("spa", &["spa", "es", "es-es", "es-419", "es-mx", "spanish", "spl", "spn", "ea"], "Español"),
    ("fre", &["fre", "fra", "fr", "fr-fr", "fr-ca", "french"], "Français"),
    ("ger", &["ger", "deu", "de", "german"], "Deutsch"),
    ("ita", &["ita", "it", "italian"], "Italiano"),
    ("jpn", &["jpn", "ja", "japanese"], "日本語"),
    ("kor", &["kor", "ko", "korean"], "한국어"),
    ("chi", &["chi", "zho", "zh", "zh-cn", "zh-tw", "chinese", "ze"], "中文"),
    ("rus", &["rus", "ru", "russian"], "Русский"),
    ("ara", &["ara", "ar", "arabic"], "العربية"),
    ("pol", &["pol", "pl", "polish"], "Polski"),
    ("tur", &["tur", "tr", "turkish"], "Türkçe"),
    ("dut", &["dut", "nld", "nl", "dutch"], "Nederlands"),
    ("swe", &["swe", "sv", "swedish"], "Svenska"),
    ("nor", &["nor", "no", "nb", "norwegian"], "Norsk"),
    ("dan", &["dan", "da", "danish"], "Dansk"),
    ("fin", &["fin", "fi", "finnish"], "Suomi"),
    ("gre", &["gre", "ell", "el", "greek"], "Ελληνικά"),
    ("heb", &["heb", "he", "hebrew"], "עברית"),
    ("hin", &["hin", "hi", "hindi"], "हिन्दी"),
    ("hun", &["hun", "hu", "hungarian"], "Magyar"),
    ("cze", &["cze", "ces", "cs", "czech"], "Čeština"),
    ("rum", &["rum", "ron", "ro", "romanian"], "Română"),
    ("ukr", &["ukr", "uk", "ukrainian"], "Українська"),
    ("vie", &["vie", "vi", "vietnamese"], "Tiếng Việt"),
    ("tha", &["tha", "th", "thai"], "ไทย"),
    ("ind", &["ind", "id", "indonesian"], "Bahasa Indonesia"),
    ("may", &["may", "msa", "ms", "malay"], "Bahasa Melayu"),
    ("hrv", &["hrv", "hr", "croatian"], "Hrvatski"),
    ("srp", &["srp", "scc", "sr", "serbian"], "Српски"),
    ("bul", &["bul", "bg", "bulgarian"], "Български"),
    ("slv", &["slv", "sl", "slovenian"], "Slovenščina"),
    ("slo", &["slo", "slk", "sk", "slovak"], "Slovenčina"),
    ("per", &["per", "fas", "fa", "persian"], "فارسی"),
];

/// One key per language ("pob", "por", "eng"...), or the code itself when unknown.
pub fn key(code: &str) -> String {
    let lower = code.trim().to_lowercase();
    let known = |c: &str| NAMES.iter().find(|(_, codes, _)| codes.contains(&c)).map(|(k, _, _)| (*k).to_owned());
    if let Some(k) = known(&lower) {
        return k;
    }
    // Some addons send names: "PORTUGUESE (BR)", "Portuguese (Brazil)",
    // "Português do Brasil", "English (US)".
    if lower.contains("portug") {
        let brazil = ["br", "brazil", "brasil", "brazilian"];
        let words: Vec<&str> = lower.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
        return if words.iter().any(|w| brazil.contains(w)) { "pob" } else { "por" }.into();
    }
    lower
        .split(|c: char| !c.is_alphanumeric() && c != '-')
        .find(|w| !w.is_empty())
        .and_then(known)
        .unwrap_or(lower)
}

pub fn name(key_or_code: &str) -> String {
    let k = key(key_or_code);
    NAMES
        .iter()
        .find(|(name_key, _, _)| *name_key == k)
        .map(|(_, _, n)| (*n).to_owned())
        .unwrap_or_else(|| if k.is_empty() { "Outro idioma".into() } else { k.to_uppercase() })
}

/// The key of the account's subtitle language ("por" in the profile means
/// Portuguese; a Brazilian interface means Brazil's).
pub fn preferred(profile_code: Option<&str>) -> String {
    match profile_code.map(key).as_deref() {
        Some("por") | None => "pob".into(),
        Some(k) => k.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_both_portugueses_apart() {
        assert_eq!(key("pob"), "pob");
        assert_eq!(key("pt-BR"), "pob");
        assert_eq!(key("por"), "por");
        assert_eq!(key("PORTUGUESE (BR)"), "pob");
        assert_eq!(key("Portuguese (Brazil)"), "pob");
        assert_eq!(key("Português do Brasil"), "pob");
        assert_eq!(key("Portuguese"), "por");
        assert_eq!(key("English (US)"), "eng");
        assert_eq!(key("pt"), "por");
        assert_eq!(name("pob"), "Português (Brasil)");
        assert_eq!(name("eng"), "English");
    }
}

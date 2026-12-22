//! Language codes as found in stream tags and subtitle file names.
//!
//! Everything is normalised to ISO 639-2/B three-letter codes ("ger", not
//! "deu"), which is what Matroska files use, so tracks from different
//! sources can be compared.

struct Language {
    /// ISO 639-1 two-letter codes.
    short: &'static [&'static str],
    /// ISO 639-2/B code, the normalised form.
    code: &'static str,
    /// Other three-letter codes (ISO 639-2/T, macrolanguage members).
    alternatives: &'static [&'static str],
    /// English and native names, lowercase and without accents.
    names: &'static [&'static str],
}

const fn lang(
    short: &'static [&'static str],
    code: &'static str,
    alternatives: &'static [&'static str],
    names: &'static [&'static str],
) -> Language {
    Language {
        short,
        code,
        alternatives,
        names,
    }
}

const LANGUAGES: &[Language] = &[
    lang(&["en"], "eng", &[], &["english"]),
    lang(&["sv"], "swe", &[], &["swedish", "svenska"]),
    lang(
        &["no", "nb", "nn"],
        "nor",
        &["nob", "nno"],
        &["norwegian", "norsk", "bokmal", "nynorsk"],
    ),
    lang(&["da"], "dan", &[], &["danish", "dansk"]),
    lang(&["fi"], "fin", &[], &["finnish", "suomi"]),
    lang(&["is"], "ice", &["isl"], &["icelandic", "islenska"]),
    lang(&["de"], "ger", &["deu"], &["german", "deutsch"]),
    lang(&["fr"], "fre", &["fra"], &["french", "francais"]),
    lang(
        &["es"],
        "spa",
        &[],
        &["spanish", "espanol", "castellano", "latino"],
    ),
    lang(&["it"], "ita", &[], &["italian", "italiano"]),
    lang(
        &["pt"],
        "por",
        &[],
        &["portuguese", "portugues", "brazilian"],
    ),
    lang(
        &["nl"],
        "dut",
        &["nld"],
        &["dutch", "nederlands", "flemish"],
    ),
    lang(&["pl"], "pol", &[], &["polish", "polski"]),
    lang(&["cs"], "cze", &["ces"], &["czech", "cesky", "cestina"]),
    lang(&["sk"], "slo", &["slk"], &["slovak", "slovencina"]),
    lang(
        &["sl"],
        "slv",
        &[],
        &["slovenian", "slovene", "slovenscina"],
    ),
    lang(&["hr"], "hrv", &[], &["croatian", "hrvatski"]),
    lang(&["sr"], "srp", &[], &["serbian", "srpski"]),
    lang(&["bs"], "bos", &[], &["bosnian", "bosanski"]),
    lang(&["hu"], "hun", &[], &["hungarian", "magyar"]),
    lang(&["ro"], "rum", &["ron"], &["romanian", "romana"]),
    lang(&["bg"], "bul", &[], &["bulgarian"]),
    lang(&["el"], "gre", &["ell"], &["greek"]),
    lang(&["tr"], "tur", &[], &["turkish", "turkce"]),
    lang(&["ru"], "rus", &[], &["russian"]),
    lang(&["uk"], "ukr", &[], &["ukrainian"]),
    lang(&["et"], "est", &[], &["estonian", "eesti"]),
    lang(&["lv"], "lav", &[], &["latvian", "latviesu"]),
    lang(&["lt"], "lit", &[], &["lithuanian", "lietuviu"]),
    lang(&["ar"], "ara", &[], &["arabic"]),
    lang(&["he", "iw"], "heb", &[], &["hebrew"]),
    lang(&["fa"], "per", &["fas"], &["persian", "farsi"]),
    lang(&["hi"], "hin", &[], &["hindi"]),
    lang(&["th"], "tha", &[], &["thai"]),
    lang(&["vi"], "vie", &[], &["vietnamese"]),
    lang(&["id", "in"], "ind", &[], &["indonesian"]),
    lang(&["ms"], "may", &["msa"], &["malay"]),
    lang(
        &["zh"],
        "chi",
        &["zho", "cmn", "yue"],
        &["chinese", "mandarin", "cantonese", "chs", "cht"],
    ),
    lang(&["ja"], "jpn", &[], &["japanese"]),
    lang(&["ko"], "kor", &[], &["korean"]),
    lang(&["ca"], "cat", &[], &["catalan", "catala"]),
    lang(&["eu"], "baq", &["eus"], &["basque", "euskara"]),
    lang(&["gl"], "glg", &[], &["galician", "galego"]),
    lang(&["ga"], "gle", &[], &["irish"]),
    lang(&["cy"], "wel", &["cym"], &["welsh"]),
    lang(&["sq"], "alb", &["sqi"], &["albanian"]),
    lang(&["mk"], "mac", &["mkd"], &["macedonian"]),
    lang(&["ta"], "tam", &[], &["tamil"]),
    lang(&["te"], "tel", &[], &["telugu"]),
    lang(&["bn"], "ben", &[], &["bengali"]),
    lang(&["ur"], "urd", &[], &["urdu"]),
    lang(&["tl"], "tgl", &["fil"], &["tagalog", "filipino"]),
    lang(&["la"], "lat", &[], &["latin"]),
];

/// Codes meaning "no particular language".
const NO_LANGUAGE: &[&str] = &["und", "zxx", "mis", "mul", "unk"];

fn find(token: &str) -> Option<&'static Language> {
    LANGUAGES.iter().find(|language| {
        language.code == token
            || language.short.contains(&token)
            || language.alternatives.contains(&token)
            || language.names.contains(&token)
    })
}

/// Normalises a language tag from a stream ("eng", "deu", "en-US",
/// "pt_BR") to ISO 639-2/B. Unknown three-letter codes are kept as they are;
/// anything else, and "undetermined", gives `None`.
pub fn normalize(tag: &str) -> Option<String> {
    let primary = tag
        .split(['-', '_'])
        .next()
        .unwrap_or(tag)
        .trim()
        .to_ascii_lowercase();
    if primary.is_empty() || NO_LANGUAGE.contains(&primary.as_str()) {
        return None;
    }
    match find(&primary) {
        Some(language) => Some(language.code.to_string()),
        None if primary.len() == 3 && primary.chars().all(|c| c.is_ascii_lowercase()) => {
            Some(primary)
        }
        None => None,
    }
}

/// The ISO 639-1 two-letter code for a normalised language, where there is
/// one ("swe" → "sv").
pub fn to_short(code: &str) -> Option<&'static str> {
    LANGUAGES
        .iter()
        .find(|language| language.code == code)
        .and_then(|language| language.short.first().copied())
}

/// English name of a normalised language.
pub fn english_name(code: &str) -> Option<&'static str> {
    LANGUAGES
        .iter()
        .find(|language| language.code == code)
        .and_then(|language| language.names.first().copied())
}

/// Reads a language from one word of a file name ("en", "swe", "English",
/// "Svenska"). Only known languages count, so ordinary words are ignored.
pub fn from_word(word: &str) -> Option<&'static str> {
    let lower = word.to_lowercase();
    let folded = fold_accents(&lower);
    find(&folded).map(|language| language.code)
}

/// Strips the accents used in the native language names above.
fn fold_accents(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            'á' | 'à' | 'â' | 'ä' | 'ã' | 'å' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ó' | 'ò' | 'ô' | 'ö' | 'õ' | 'ø' => 'o',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            'ç' | 'č' => 'c',
            'ñ' => 'n',
            'š' => 's',
            'ž' => 'z',
            'ý' => 'y',
            'ř' => 'r',
            other => other,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_stream_tags() {
        assert_eq!(normalize("eng").as_deref(), Some("eng"));
        assert_eq!(normalize("deu").as_deref(), Some("ger"));
        assert_eq!(normalize("ger").as_deref(), Some("ger"));
        assert_eq!(normalize("en-US").as_deref(), Some("eng"));
        assert_eq!(normalize("pt_BR").as_deref(), Some("por"));
        assert_eq!(normalize("sv").as_deref(), Some("swe"));
        assert_eq!(normalize("nob").as_deref(), Some("nor"));
        assert_eq!(normalize("und"), None);
        assert_eq!(normalize(""), None);
        // Unknown but well-formed codes survive.
        assert_eq!(normalize("khm").as_deref(), Some("khm"));
        assert_eq!(normalize("x1"), None);
    }

    #[test]
    fn reads_words_from_file_names() {
        assert_eq!(from_word("en"), Some("eng"));
        assert_eq!(from_word("English"), Some("eng"));
        assert_eq!(from_word("svenska"), Some("swe"));
        assert_eq!(from_word("Français"), Some("fre"));
        assert_eq!(from_word("fra"), Some("fre"));
        assert_eq!(from_word("Commentary"), None);
        assert_eq!(from_word("1080p"), None);
    }

    #[test]
    fn converts_to_short_codes() {
        assert_eq!(to_short("swe"), Some("sv"));
        assert_eq!(to_short("ger"), Some("de"));
        assert_eq!(to_short("nor"), Some("no"));
        assert_eq!(to_short("khm"), None);
        assert_eq!(english_name("dut"), Some("dutch"));
    }
}

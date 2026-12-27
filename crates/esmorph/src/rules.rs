//! Analyses of tokens that the dictionary does not have: punctuation, symbols, numbers in digits,
//! Roman numerals and words with a capital letter (names, acronyms, initials). Parts of speech,
//! features and lemmas follow the UD guidelines and the treebanks UD Spanish AnCora and GSD; the
//! shares of ambiguous analyses come from their training parts

use crate::ud::UdTags;

/// Signs of punctuation with the same `PunctType` and `PunctSide`
const SIGNS: [(&str, &str, &str); 13] = [
    (",", "Comm", ""),
    (".", "Peri", ""),
    (":/", "Colo", ""),
    (";", "Semi", ""),
    ("…", "Elip", ""),
    ("-‐‑‒–—―", "Dash", ""),
    ("\"'«»“”„‟‘’‚‹›`´", "Quot", ""),
    ("([{", "Brck", "Ini"),
    (")]}", "Brck", "Fin"),
    ("¿", "Qest", "Ini"),
    ("?", "Qest", "Fin"),
    ("¡", "Excl", "Ini"),
    ("!‼", "Excl", "Fin"),
];

/// Symbols out of the symbol blocks of Unicode that are `SYM`, not `PUNCT`; the superscripts and
/// the ordinal indicators are a letter and digits for Unicode but signs for the treebanks
/// (`m²`, `25 º`)
const SYMBOLS: &[char] = &[
    '%', '‰', '$', '£', '¥', '¢', '°', '+', '=', '<', '>', '±', '×', '÷', '§', '©', '®', '&', '@',
    '#', '*', '~', '^', '|', '\\', '¶', '¬', '¹', '²', '³', 'º', 'ª',
];

/// Shares of the analyses of a Roman numeral the dictionary does not have, of several letters and
/// of one: a number or a name, by AnCora and GSD train
const ROMAN: [(f64, f64); 2] = [(363.0, 24.0), (32.0, 27.0)];
/// The longest Roman numeral below 4000: `MMMDCCCLXXXVIII`
const LONGEST_ROMAN: usize = 15;

/// Shares of a name among the analyses of a token with a capital letter that splits as a verb with
/// clitics, by AnCora and GSD train: of an imperative without an accent (`Mandela`, `Portela`: 45 of
/// 48), of an infinitive, a gerund or an imperative with an accent (`Hacerlo`, `Déjame`: 4 of 36),
/// taken for a finite form with an accent too (`Levantóse`), and of a finite form without an accent
/// (`Vila`, `Irala`: 33 of 33, with one count left to the verb, which opens sentences of prose)
pub(crate) const CLITICS_NAME: [f64; 3] = [45.0 / 48.0, 4.0 / 36.0, 33.0 / 34.0];

/// Share of a name among the analyses of a word with a capital letter and without accents that the
/// dictionary has only with them (`Angel`, `Perez`), by AnCora and GSD train (882 of 933)
pub(crate) const RESTORED_NAME: f64 = 882.0 / 933.0;

/// Share of a name among the analyses of a word with a capital letter or in capitals that only the
/// extra source of the dictionary has (`Navas`, `NAVAS`), by AnCora and GSD train (491 of 510)
pub(crate) const EXTRA_NAME: f64 = 491.0 / 510.0;

/// Share of a name among the analyses of a capital letter with a period that the dictionary knows
/// (`D.`, `V.`): an initial mostly, by AnCora and GSD train (48 of 63)
pub(crate) const INITIAL_NAME: f64 = 48.0 / 63.0;

/// Shares of a number and of a name among the analyses of a Roman numeral of one letter that the
/// dictionary knows (`I`, `X`), by AnCora and GSD train: 62 and 14 of 108
pub(crate) const ROMAN_LETTER: [f64; 2] = [62.0 / 108.0, 14.0 / 108.0];

/// Weight of the names among the analyses of a lowercase token: such a token is a name in 142 of
/// 21 442 in AnCora and GSD train, while the counts of the dictionary do not tell its case
pub(crate) const LOWER_NAME: f64 = 142.0 / 21442.0;

/// Shares of a name among the analyses of a word in capitals that the dictionary knows without
/// one, by AnCora and GSD train: a word of up to `SHORT_CAPS` letters is mostly an acronym (`ETA`,
/// `PP`), a longer one and a word of a closed class mostly a word of a headline (`CAMIONES`, `EL`)
pub(crate) const CAPS_NAME: [f64; 3] = [890.0 / 1079.0, 81.0 / 295.0, 39.0 / 252.0];
pub(crate) const SHORT_CAPS: usize = 4;

/// Endings of ordinal numbers in digits after the number and a possible period (`1.º`, `2ª`, `3er`,
/// `4to`) and their genders and numbers, by the places in `ORDINAL_FEATS`; the masculine singular
/// ending is the lemma
const ORDINALS: &[(&str, usize, &str)] = &[
    ("º", 0, "º"),
    ("ª", 1, "º"),
    ("ºs", 2, "º"),
    ("ªs", 3, "º"),
    ("o", 0, "o"),
    ("a", 1, "o"),
    ("os", 2, "o"),
    ("as", 3, "o"),
    ("er", 0, "er"),
    ("ro", 0, "ro"),
    ("ra", 1, "ro"),
    ("do", 0, "do"),
    ("da", 1, "do"),
    ("to", 0, "to"),
    ("ta", 1, "to"),
    ("vo", 0, "vo"),
    ("va", 1, "vo"),
    ("no", 0, "no"),
    ("na", 1, "no"),
    ("mo", 0, "mo"),
    ("ma", 1, "mo"),
];
const ORDINAL_FEATS: [(&str, &str); 4] = [
    ("Masc", "Sing"),
    ("Fem", "Sing"),
    ("Masc", "Plur"),
    ("Fem", "Plur"),
];

/// Symbols of units after a number in one token: `500cc` is the number `500`. A symbol of one
/// letter is one as written (`3G` is no gram), a longer one in any case (`5Kg`, `8GB`, `-5ºC`)
const UNITS: &[&str] = &[
    "cc", "cm", "g", "gb", "ghz", "h", "hz", "kb", "kg", "km", "kw", "l", "L", "m", "mb", "mg",
    "mhz", "min", "ml", "mm", "w", "W", "°c", "ºc",
];

/// Whether `text` is the symbol of a unit of `UNITS`
fn is_unit(text: &str, unit: &str) -> bool {
    if unit.chars().nth(1).is_none() {
        text == unit
    } else {
        text.eq_ignore_ascii_case(unit)
    }
}

/// UD tags of the analyses by the rules, by their numbers in the tags of the dictionary
#[derive(Clone, Debug, Default)]
pub(crate) struct RuleTags {
    punct: u16,
    signs: [u16; SIGNS.len()],
    symbol: u16,
    cardinal: u16,
    ordinals: [u16; ORDINAL_FEATS.len()],
    roman: u16,
    noun: u16,
    pub name: u16,
    /// The noun and the name of an abbreviation, with `Abbr=Yes`: `fig.`, `W.`, `DNI`
    abbreviated_noun: u16,
    abbreviated_name: u16,
    /// A token that nothing else analyzes: `X` without features
    pub other: u16,
}

/// The kind of an analysis by a rule
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Rule {
    Punct,
    /// A sign of `SIGNS`, by its place there
    Sign(usize),
    Symbol,
    Cardinal,
    /// An ordinal number in digits, by its gender and number in `ORDINAL_FEATS`
    Ordinal(usize),
    Roman,
    /// An abbreviation or a letter: `fig.`, `b`
    Noun,
    Name,
}

impl RuleTags {
    /// Finds the tags in `tags` and adds the missing ones; `None` if the table of tags is full
    pub fn add(tags: &mut UdTags) -> Option<Self> {
        let mut signs = [0; SIGNS.len()];
        for (number, &(_, kind, side)) in signs.iter_mut().zip(&SIGNS) {
            let feats: &[(&str, &str)] = if side.is_empty() {
                &[("PunctType", kind)]
            } else {
                &[("PunctSide", side), ("PunctType", kind)]
            };
            *number = tags.find_or_add("PUNCT", feats)?;
        }
        let mut ordinals = [0; ORDINAL_FEATS.len()];
        for (number, &(gender, count)) in ordinals.iter_mut().zip(&ORDINAL_FEATS) {
            // In the order of CoNLL-U: by name without regard to case
            let feats = [
                ("Gender", gender),
                ("Number", count),
                ("NumForm", "Digit"),
                ("NumType", "Ord"),
            ];
            *number = tags.find_or_add("ADJ", &feats)?;
        }
        Some(RuleTags {
            punct: tags.find_or_add("PUNCT", &[])?,
            signs,
            symbol: tags.find_or_add("SYM", &[])?,
            cardinal: tags.find_or_add("NUM", &[("NumForm", "Digit"), ("NumType", "Card")])?,
            ordinals,
            roman: tags.find_or_add("NUM", &[("NumForm", "Roman"), ("NumType", "Card")])?,
            noun: tags.find_or_add("NOUN", &[])?,
            name: tags.find_or_add("PROPN", &[])?,
            abbreviated_noun: tags.find_or_add("NOUN", &[("Abbr", "Yes")])?,
            abbreviated_name: tags.find_or_add("PROPN", &[("Abbr", "Yes")])?,
            other: tags.find_or_add("X", &[])?,
        })
    }

    /// The tag of a name, of an acronym or not
    pub fn name(&self, acronym: bool) -> u16 {
        if acronym {
            self.abbreviated_name
        } else {
            self.name
        }
    }

    /// The tag of an analysis of `token` by `rule`: a noun or a name has `Abbr=Yes` when the
    /// token is an abbreviation, and the name of a Roman numeral none (`XXI`)
    pub fn number(&self, rule: Rule, token: &str) -> u16 {
        match rule {
            Rule::Noun if abbreviated(token) => return self.abbreviated_noun,
            Rule::Name if abbreviated(token) && !roman(token) => return self.abbreviated_name,
            _ => {}
        }
        match rule {
            Rule::Punct => self.punct,
            Rule::Sign(at) => self.signs[at],
            Rule::Symbol => self.symbol,
            Rule::Cardinal => self.cardinal,
            Rule::Ordinal(at) => self.ordinals[at],
            Rule::Roman => self.roman,
            Rule::Noun => self.noun,
            Rule::Name => self.name,
        }
    }
}

/// Signs that follow a number in one token as a word of their own
const NUMBER_SIGNS: [char; 4] = ['%', '‰', '‱', '°'];

/// A number and a sign or a unit after it in one token, two words: `60%` is `60` and `%`, `-3,5‰`
/// is `-3,5` and `‰`, `5kg` is `5` and `kg`
pub(crate) fn number_and_unit(token: &str) -> Option<(&str, &str)> {
    let at = match token.chars().next_back() {
        Some(sign) if NUMBER_SIGNS.contains(&sign) => token.len() - sign.len_utf8(),
        _ => {
            // Of the units that end the token, the one after a number: `kg`, not `g`, in `5kg`
            let unit = UNITS.iter().find(|unit| {
                let at = token.len().saturating_sub(unit.len());
                token.is_char_boundary(at) && is_unit(&token[at..], unit) && {
                    let digits = &token[..at];
                    digits.ends_with(|c: char| c.is_ascii_digit()) && number(digits).is_some()
                }
            })?;
            token.len() - unit.len()
        }
    };
    let number_part = &token[..at];
    number(number_part)?;
    Some((number_part, &token[at..]))
}

/// A unit with its period and a number in one token, two words: `km.24` is `km.` and `24`
pub(crate) fn unit_and_number(token: &str) -> Option<(&str, &str)> {
    let (unit, digits) = token.rsplit_once('.')?;
    (UNITS.iter().any(|known| is_unit(unit, known))
        && !digits.is_empty()
        && digits.bytes().all(|b| b.is_ascii_digit()))
    .then(|| token.split_at(unit.len() + 1))
}

/// Analyses of a token by the rules: the lemma, the rule and the share; empty if no rule fits
pub(crate) fn rules(token: &str) -> Vec<(String, Rule, f64)> {
    // A replacement character is a lost character of the text, not a sign
    if token.is_empty() || (token.chars()).any(|c| c.is_control() || c == '\u{FFFD}') {
        return Vec::new();
    }
    // Spaces part only the thousands of a number: `10 000`
    if spaced_number(token) {
        return vec![(token.to_owned(), Rule::Cardinal, 1.0)];
    }
    if token.chars().any(char::is_whitespace) {
        return Vec::new();
    }
    if token.chars().all(|c| !c.is_alphanumeric() || symbol(c)) {
        let rule = if token.chars().any(symbol) {
            Rule::Symbol
        } else {
            punctuation(token)
        };
        return vec![(token.to_owned(), rule, 1.0)];
    }
    if let Some(lemma) = number(token) {
        return vec![(lemma, Rule::Cardinal, 1.0)];
    }
    if let Some((lemma, at)) = ordinal(token) {
        return vec![(lemma, Rule::Ordinal(at), 1.0)];
    }
    if roman(token) {
        let (number, name) = roman_shares(token);
        return vec![
            (token.to_owned(), Rule::Roman, number),
            (token.to_owned(), Rule::Name, name),
        ];
    }
    if token.chars().any(char::is_uppercase) {
        return vec![(token.to_owned(), Rule::Name, 1.0)];
    }
    // An address is a symbol (`www.aeat.es`, `#hola`), a Roman numeral may be in lower case
    // (`xii`), and an abbreviation with a period, one that gave its last period to the end of the
    // sentence and a letter are nouns (`fig.`, `p.m`, `b`)
    let rule = if address(token) {
        Rule::Symbol
    } else if token.len() > 1 && roman(&token.to_uppercase()) {
        Rule::Roman
    } else if abbreviation(token)
        || inner_periods(token)
        || (token.chars().count() == 1 && token.chars().all(char::is_lowercase))
    {
        Rule::Noun
    } else {
        return Vec::new();
    };
    vec![(token.to_owned(), rule, 1.0)]
}

/// Whether a lowercase token is an address: a link (`www.aeat.es`, `https://…`), an email, a
/// hashtag or a mention (`#hola`, `@usuario`)
fn address(token: &str) -> bool {
    let tagged = |mark: char| {
        token.strip_prefix(mark).is_some_and(|rest| {
            !rest.is_empty() && rest.chars().all(|c| c.is_alphanumeric() || c == '_')
        })
    };
    let email = token.split_once('@').is_some_and(|(name, domain)| {
        !name.is_empty()
            && domain.contains('.')
            && !domain.starts_with('.')
            && !domain.ends_with('.')
    });
    token.contains("://") || token.starts_with("www.") || email || tagged('#') || tagged('@')
}

/// Whether a token is written as an abbreviation: letters and periods with a period or an ordinal
/// indicator last (`fig.`, `W.`, `EE.UU.`, `D.ª`, `Mª`) or capitals of an acronym, also with the
/// `s` of its plural (`DNI`, `PSOE`, `ONGs`)
pub(crate) fn abbreviated(token: &str) -> bool {
    let dotted = token.ends_with(['.', 'ª', 'º'])
        && (token.chars()).any(char::is_alphabetic)
        && (token.chars()).all(|c| c.is_alphabetic() || c == '.');
    let capitals =
        capitals(token).is_some_and(|stem| (2..=SHORT_CAPS).contains(&stem.chars().count()));
    dotted || capitals || inner_periods(token)
}

/// The capitals of a token in capitals, without the `s` of a plural after them: `ONG` of `ONGs`
pub(crate) fn capitals(token: &str) -> Option<&str> {
    let stem = token.strip_suffix('s').unwrap_or(token);
    (stem.chars())
        .all(|c| c.is_alphabetic() && c.is_uppercase())
        .then_some(stem)
}

/// Whether a token is an abbreviation whose last period the segmenter took for the end of a
/// sentence: short groups of letters between periods (`EE.UU`, `a.C`, `p.m`)
pub(crate) fn inner_periods(token: &str) -> bool {
    let mut groups = token.split('.');
    token.contains('.')
        && groups.all(|group| {
            (1..=3).contains(&group.chars().count()) && group.chars().all(char::is_alphabetic)
        })
}

/// Whether a lowercase token is an abbreviation: letters and periods, a period last (`fig.`, `p.ej.`)
fn abbreviation(token: &str) -> bool {
    token.ends_with('.')
        && token.chars().any(char::is_alphabetic)
        && token.chars().all(|c| c.is_alphabetic() || c == '.')
}

/// The lemma of an ordinal number in digits and the place of its gender and number in
/// `ORDINAL_FEATS`: the lemma is the masculine singular in the same writing (`3.ª` is `3.º`)
fn ordinal(token: &str) -> Option<(String, usize)> {
    let digits = token.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    let (number, ending) = token.split_at(digits);
    let (period, ending) = match ending.strip_prefix('.') {
        Some(rest) => (".", rest),
        None => ("", ending),
    };
    let &(_, at, lemma) = ORDINALS.iter().find(|&&(known, ..)| known == ending)?;
    Some((format!("{number}{period}{lemma}"), at))
}

/// Whether a token is a number whose thousands are parted by spaces (`10 000`, `1 234,5`); its
/// lemma keeps them, as the treebanks do
fn spaced_number(token: &str) -> bool {
    const SPACES: [char; 4] = [' ', '\u{A0}', '\u{2009}', '\u{202F}'];
    if !token.contains(SPACES) {
        return false;
    }
    let (whole, fraction) = token.split_once(',').unwrap_or((token, ""));
    let mut groups = whole.split(SPACES);
    let digits = |group: &str| !group.is_empty() && group.bytes().all(|b| b.is_ascii_digit());
    groups
        .next()
        .is_some_and(|first| digits(first) && first.len() <= 3)
        && groups.all(|group| group.len() == 3 && digits(group))
        && (fraction.is_empty() || digits(fraction))
}

/// Shares of a Roman numeral and of a name for a Roman numeral
pub(crate) fn roman_shares(token: &str) -> (f64, f64) {
    let (number, name) = ROMAN[usize::from(token.len() == 1)];
    (number / (number + name), name / (number + name))
}

/// Whether a token is a word in capitals: two letters at least and no lowercase one (`ETA`, `PP`,
/// `TV3`)
pub(crate) fn caps(token: &str) -> bool {
    !token.chars().any(char::is_lowercase)
        && token.chars().filter(|c| c.is_alphabetic()).count() >= 2
}

/// The kind of punctuation of a token of signs: the sign of `SIGNS` that all its characters are,
/// an ellipsis for several periods
fn punctuation(token: &str) -> Rule {
    if token.len() > 1 && token.bytes().all(|b| b == b'.') {
        return Rule::Sign(
            SIGNS
                .iter()
                .position(|&(_, kind, _)| kind == "Elip")
                .unwrap_or(0),
        );
    }
    let sign = |c: char| SIGNS.iter().position(|&(signs, ..)| signs.contains(c));
    match token.chars().next().and_then(sign) {
        Some(at) if token.chars().all(|c| sign(c) == Some(at)) => Rule::Sign(at),
        _ => Rule::Punct,
    }
}

/// A symbol: the signs of `SYMBOLS` and the symbol blocks of Unicode - currencies, letterlike
/// symbols, arrows, mathematical operators, technical and geometric signs, emoji
fn symbol(c: char) -> bool {
    SYMBOLS.contains(&c)
        || matches!(
            c,
            '\u{2070}'..='\u{209F}'
                | '\u{20A0}'..='\u{20CF}'
                | '\u{2100}'..='\u{214F}'
                | '\u{2190}'..='\u{23FF}'
                | '\u{25A0}'..='\u{27BF}'
                | '\u{2B00}'..='\u{2BFF}'
                | '\u{1F000}'..='\u{1FAFF}'
        )
}

/// The lemma of a number in digits: groups of digits joined by `.`, `,`, `:`, `/`, `'` or a dash
/// (`3,14`, `15:00`, `1990/92`, `2-1`, `2'70`), maybe with a sign (`-5`), a fraction (`37½`), a
/// power (`10²`) or a unit (`500cc`, whose lemma is `500`); the periods between thousands go away
/// (`10.000` is `10000`), the rest stays as written
fn number(token: &str) -> Option<String> {
    match token.strip_prefix(['+', '-', '−', '±']) {
        Some(rest) => {
            let sign = &token[..token.len() - rest.len()];
            unsigned(rest).map(|lemma| format!("{sign}{lemma}"))
        }
        None => unsigned(token),
    }
}

/// The lemma of a number in digits without a sign
fn unsigned(token: &str) -> Option<String> {
    let fraction = |c: char| matches!(c, '¼'..='¾' | '\u{2150}'..='\u{215E}');
    let power = |c: char| matches!(c, '¹' | '²' | '³' | '\u{2070}'..='\u{2079}');
    let plain = token.trim_end_matches(|c| fraction(c) || power(c));
    if plain.len() < token.len() {
        let digits = plain.bytes().all(|b| b.is_ascii_digit());
        let alone = plain.is_empty() && token.chars().all(fraction);
        return (alone || (!plain.is_empty() && digits)).then(|| token.to_owned());
    }
    // Of the units that end the token, the one after the digits: `kg`, not `g`, in `5kg`
    let unit = (UNITS.iter())
        .filter_map(|unit| token.strip_suffix(unit))
        .find(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()));
    if let Some(digits) = unit {
        return Some(digits.to_owned());
    }
    if !(token.split(['.', ',', ':', '/', '\'', '-', '–', '‒', '—', '‑']))
        .all(|group| !group.is_empty() && group.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    let (whole, fraction) = token.split_once(',').unwrap_or((token, ""));
    let mut parts = whole.split('.');
    let first = parts.next().unwrap_or_default();
    let thousands = whole.contains('.')
        && (1..=3).contains(&first.len())
        && first.bytes().all(|b| b.is_ascii_digit())
        && parts.all(|group| group.len() == 3 && group.bytes().all(|b| b.is_ascii_digit()));
    if !thousands {
        return Some(token.to_owned());
    }
    let mut lemma = whole.replace('.', "");
    if token.contains(',') {
        lemma.push(',');
        lemma.push_str(fraction);
    }
    Some(lemma)
}

/// A Roman numeral in capitals in its canonical spelling, below 4000: `XIV`, `MMXXVI`, not `IIII`
pub(crate) fn roman(token: &str) -> bool {
    const DIGITS: [(&str, u32); 13] = [
        ("M", 1000),
        ("CM", 900),
        ("D", 500),
        ("CD", 400),
        ("C", 100),
        ("XC", 90),
        ("L", 50),
        ("XL", 40),
        ("X", 10),
        ("IX", 9),
        ("V", 5),
        ("IV", 4),
        ("I", 1),
    ];
    if token.is_empty()
        || token.len() > LONGEST_ROMAN
        || !token.chars().all(|c| "MDCLXVI".contains(c))
    {
        return false;
    }
    let mut value = 0;
    let mut rest = token;
    while let Some(&(digit, amount)) = DIGITS.iter().find(|(digit, _)| rest.starts_with(digit)) {
        value += amount;
        rest = &rest[digit.len()..];
    }
    if !rest.is_empty() || value == 0 || value >= 4000 {
        return false;
    }
    let mut canonical = String::new();
    let mut left = value;
    for (digit, amount) in DIGITS {
        while left >= amount {
            canonical.push_str(digit);
            left -= amount;
        }
    }
    canonical == token
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(token: &str) -> Vec<(String, Rule)> {
        rules(token)
            .into_iter()
            .map(|(lemma, rule, _)| (lemma, rule))
            .collect()
    }

    fn sign(kind: &str, side: &str) -> Rule {
        Rule::Sign(
            SIGNS
                .iter()
                .position(|&(_, k, s)| k == kind && s == side)
                .unwrap(),
        )
    }

    #[test]
    fn punctuation_and_symbols() {
        assert_eq!(kinds(","), [(",".into(), sign("Comm", ""))]);
        assert_eq!(kinds("¿"), [("¿".into(), sign("Qest", "Ini"))]);
        assert_eq!(kinds(")"), [(")".into(), sign("Brck", "Fin"))]);
        assert_eq!(kinds("«"), [("«".into(), sign("Quot", ""))]);
        assert_eq!(kinds("..."), [("...".into(), sign("Elip", ""))]);
        assert_eq!(kinds("—"), [("—".into(), sign("Dash", ""))]);
        assert_eq!(kinds("--"), [("--".into(), sign("Dash", ""))]);
        // Signs of different kinds and signs out of the table have no features
        assert_eq!(kinds("?!"), [("?!".into(), Rule::Punct)]);
        assert_eq!(kinds("/"), [("/".into(), sign("Colo", ""))]);
        assert_eq!(kinds("…/"), [("…/".into(), Rule::Punct)]);
        for symbol in ["%", "€", "+", "&", "→", "😀", "²", "º", "ª", "⁴"] {
            assert_eq!(kinds(symbol), [(symbol.into(), Rule::Symbol)], "{symbol}");
        }
    }

    #[test]
    fn numbers() {
        assert_eq!(kinds("1999"), [("1999".into(), Rule::Cardinal)]);
        assert_eq!(kinds("10.000"), [("10000".into(), Rule::Cardinal)]);
        assert_eq!(kinds("1.234.567"), [("1234567".into(), Rule::Cardinal)]);
        assert_eq!(kinds("1.234,5"), [("1234,5".into(), Rule::Cardinal)]);
        // Not a group of thousands: a decimal point stays
        assert_eq!(kinds("3.14"), [("3.14".into(), Rule::Cardinal)]);
        assert_eq!(kinds("3,14"), [("3,14".into(), Rule::Cardinal)]);
        assert_eq!(kinds("15:00"), [("15:00".into(), Rule::Cardinal)]);
        assert_eq!(kinds("2-1"), [("2-1".into(), Rule::Cardinal)]);
        assert_eq!(kinds("1990/92"), [("1990/92".into(), Rule::Cardinal)]);
        for word in ["1.", "3,", ".5", "1..2", "1a"] {
            assert!(
                !kinds(word).iter().any(|(_, rule)| *rule == Rule::Cardinal),
                "{word}"
            );
        }
    }

    #[test]
    fn numbers_with_signs_fractions_powers_and_units() {
        for number in [
            "-5",
            "+34",
            "−5",
            "1990—2000",
            "2'70",
            "½",
            "37½",
            "10²",
            "10 000",
        ] {
            assert_eq!(kinds(number), [(number.into(), Rule::Cardinal)], "{number}");
        }
        assert_eq!(kinds("1 234,5"), [("1 234,5".into(), Rule::Cardinal)]);
        assert_eq!(kinds("500cc"), [("500".into(), Rule::Cardinal)]);
        assert_eq!(kinds("3km"), [("3".into(), Rule::Cardinal)]);
        // A unit that ends in another one
        for (word, lemma) in [
            ("5kg", "5"),
            ("10mm", "10"),
            ("100mg", "100"),
            ("100ml", "100"),
        ] {
            assert_eq!(kinds(word), [(lemma.into(), Rule::Cardinal)], "{word}");
        }
        // One sign only, and a long run of signs is no deep recursion
        assert!(kinds("--5").is_empty());
        let signs = format!("{}5", "-".repeat(20_000));
        let run = std::thread::Builder::new().stack_size(1 << 21);
        assert!(
            run.spawn(move || kinds(&signs))
                .unwrap()
                .join()
                .unwrap()
                .is_empty()
        );
        // Spaces part only groups of three digits
        for word in ["1 23", "12345 678", "a 000", "½a"] {
            assert!(
                !kinds(word).iter().any(|(_, rule)| *rule == Rule::Cardinal),
                "{word}"
            );
        }
    }

    #[test]
    fn a_number_with_a_sign_or_a_unit_is_two_words() {
        for (token, number, sign) in [
            ("60%", "60", "%"),
            ("-3,5‰", "-3,5", "‰"),
            ("5kg", "5", "kg"),
            ("+10mm", "+10", "mm"),
            ("2,5kg", "2,5", "kg"),
            ("1.200m", "1.200", "m"),
            ("5Kg", "5", "Kg"),
            ("8GB", "8", "GB"),
            ("20W", "20", "W"),
            ("900MHz", "900", "MHz"),
            ("-5ºC", "-5", "ºC"),
            ("40°", "40", "°"),
        ] {
            assert_eq!(number_and_unit(token), Some((number, sign)), "{token}");
        }
        for token in [
            "%", "a%", "1..2%", "--5%", "5", "5k", "kg", "--5kg", "½kg", "5²m", "3G", "4B",
        ] {
            assert_eq!(number_and_unit(token), None, "{token}");
        }
        assert_eq!(unit_and_number("km.24"), Some(("km.", "24")));
        assert_eq!(unit_and_number("KM.24"), Some(("KM.", "24")));
        for token in ["km.", "km.2a", "art.24", "24.km"] {
            assert_eq!(unit_and_number(token), None, "{token}");
        }
    }

    #[test]
    fn ordinal_numbers() {
        assert_eq!(kinds("25º"), [("25º".into(), Rule::Ordinal(0))]);
        assert_eq!(kinds("2.ª"), [("2.º".into(), Rule::Ordinal(1))]);
        assert_eq!(kinds("1.ºs"), [("1.º".into(), Rule::Ordinal(2))]);
        assert_eq!(kinds("3er"), [("3er".into(), Rule::Ordinal(0))]);
        assert_eq!(kinds("6ta"), [("6to".into(), Rule::Ordinal(1))]);
        assert_eq!(kinds("2as"), [("2o".into(), Rule::Ordinal(3))]);
        // A degree is no ordinal
        assert!(kinds("20°").is_empty());
    }

    #[test]
    fn abbreviations_by_spelling() {
        for token in ["fig.", "W.", "EE.UU.", "D.ª", "Mª", "DNI", "PSOE", "ONGs"] {
            assert!(abbreviated(token), "{token}");
        }
        for token in ["casa", "Josep", "CiU", "UNESCO", "TV-3", ".", "b", "Ns"] {
            assert!(!abbreviated(token), "{token}");
        }
    }

    #[test]
    fn addresses_abbreviations_and_letters() {
        for address in [
            "www.aeat.es",
            "https://a.es/b",
            "user@mail.com",
            "#hola",
            "@usuario",
        ] {
            assert_eq!(
                kinds(address),
                [(address.into(), Rule::Symbol)],
                "{address}"
            );
        }
        // With a capital letter it is a name
        assert_eq!(kinds("#Hola"), [("#Hola".into(), Rule::Name)]);
        for word in ["fig.", "p.ej.", "p.m", "b"] {
            assert_eq!(kinds(word), [(word.into(), Rule::Noun)], "{word}");
        }
        assert_eq!(kinds("xii"), [("xii".into(), Rule::Roman)]);
        // A character of a script without case is no lowercase letter
        for word in ["casa", "@", "#", "円", "が"] {
            assert!(
                !kinds(word)
                    .iter()
                    .any(|(_, rule)| matches!(rule, Rule::Noun | Rule::Roman)),
                "{word}"
            );
        }
    }

    #[test]
    fn roman_numerals() {
        for word in ["II", "XIV", "XXI", "MMXXVI", "CD", "I"] {
            assert!(roman(word), "{word}");
        }
        for word in ["IIII", "IC", "VX", "XXXX", "ii", "", "MMMM"] {
            assert!(!roman(word), "{word}");
        }
        assert!(roman("MMMDCCCLXXXVIII"));
        // A long token is no numeral and is not summed
        assert!(!roman(&"M".repeat(5_000_000)));
        let analyses = rules("XXI");
        assert_eq!(analyses[0].1, Rule::Roman);
        assert_eq!(analyses[1].1, Rule::Name);
        assert!(analyses[0].2 > 0.9);
        let letter = rules("V");
        assert!(letter[0].2 > letter[1].2 && letter[1].2 > 0.4);
    }

    #[test]
    fn names() {
        for word in [
            "Josep",
            "CiU",
            "OTAN",
            "W.",
            "TV-3",
            "A21",
            "d'Esquadra",
            "Macapagal-Arroyo",
        ] {
            assert_eq!(kinds(word), [(word.into(), Rule::Name)], "{word}");
        }
        assert!(rules("qzxw").is_empty());
        assert!(rules("a b").is_empty());
        assert!(rules("").is_empty());
        assert!(caps("ETA") && caps("TV3") && caps("EE.UU."));
        assert!(!caps("Eta") && !caps("A") && !caps("F1") && !caps("1999"));
    }

    #[test]
    fn tags_of_the_rules() {
        let mut tags = UdTags::default();
        let rules = RuleTags::add(&mut tags).unwrap();
        let tag = tags.get(rules.number(sign("Qest", "Ini"), "¿")).unwrap();
        assert_eq!(tag.pos(), "PUNCT");
        assert_eq!(tag.feats_string(), "PunctSide=Ini|PunctType=Qest");
        let number = tags.get(rules.number(Rule::Cardinal, "5")).unwrap();
        assert_eq!(number.feats_string(), "NumForm=Digit|NumType=Card");
        // Adding again finds the same tags
        let count = tags.len();
        RuleTags::add(&mut tags).unwrap();
        assert_eq!(tags.len(), count);
    }
}

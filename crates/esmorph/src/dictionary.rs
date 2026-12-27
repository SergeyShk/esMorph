use std::borrow::Cow;
use std::cmp::Reverse;
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

use fst::Map;

use crate::Error;
use crate::alphabet::{Alphabet, Key};
use crate::format::{
    self, EXTRA, HAS_PROBABILITIES, LEMMA_ONLY, LIST_FLAGS, Layout, MAX_LIST, MAX_SPELLINGS, OLD,
    ONLY_NAME, PROBABILITY_SCALE, SPOKEN, SPOKEN_FORM_SHIFT, Slice, Storage, Strings, UD_BITS,
    VARIANT, WIDE_SPELLINGS, WordValue, unpack_spelling,
};
use crate::rules::{
    self, CAPS_NAME, CLITICS_NAME, EXTRA_NAME, INITIAL_NAME, LOWER_NAME, RESTORED_NAME,
    ROMAN_LETTER, Rule, RuleTags, SHORT_CAPS,
};
use crate::ud::{UdTag, UdTags};
use crate::{clitics, colloquial};
use once::BuildOnce;

mod annotate;
mod constraints;
mod context;
mod guess;
mod once;
mod own;
mod paradigm;
mod weights;

#[cfg(any(test, feature = "build"))]
pub(crate) use context::Model;
#[cfg(any(test, feature = "build"))]
pub(crate) use context::sources as context_sources;
#[cfg(any(test, feature = "build"))]
pub(crate) use paradigm::Model as ParadigmModel;
#[cfg(any(test, feature = "build"))]
pub(crate) use paradigm::sources as paradigm_sources;

use annotate::SENTENCE_PIECE;
#[doc(hidden)]
pub use annotate::{Fields, Split, space_entry};
#[cfg(feature = "cli")]
pub(crate) use annotate::{PART_GROUP, one_line, set_fields};
#[doc(hidden)]
pub use guess::GuessCandidate;
pub use own::Sample;

/// Where an analysis comes from
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Source {
    /// The word form is in the dictionary
    Dictionary,
    /// The word form is a verb of the dictionary with enclitic pronouns
    Clitics,
    /// A rule gives the analysis: of a token that is not in the dictionary (punctuation, a symbol,
    /// a number, an ordinal number, a Roman numeral, a name, an address, an abbreviation, a letter)
    /// or the name and the Roman numeral of a word with a capital letter that the dictionary has
    /// (`Estados`, `ETA`, `X`)
    Rule,
    /// A lowercase word that is not in the dictionary, guessed: by its last part after a hyphen,
    /// by the word without a known prefix, as a verb with clitics of a guessed host or by the words
    /// of the dictionary with its ending
    Guess,
}

impl Source {
    /// Name of the source: `dictionary`, `clitics`, `rule` or `guess`
    pub fn as_str(self) -> &'static str {
        match self {
            Source::Dictionary => "dictionary",
            Source::Clitics => "clitics",
            Source::Rule => "rule",
            Source::Guess => "guess",
        }
    }
}

/// Analysis of a word form in the dictionary: a form of an inflection table. The numbers are valid
/// only for the dictionary that gave them: with another one they give other forms
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Entry {
    /// Number of the table
    pub table: u16,
    /// Number of the form in the paradigm of the table
    pub form: u16,
}

impl Entry {
    /// A form of a table by the numbers that an analysis of the same dictionary had
    pub fn new(table: u16, form: u16) -> Self {
        Entry { table, form }
    }
}

/// Analysis of a word form
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Analysis {
    /// The word form as the dictionary spells it: with its accents, the standard word of a
    /// colloquial spelling (`trabajado` of `trabajao`); a verb with clitics as written, in lower
    /// case
    pub word: String,
    /// The lemma
    pub lemma: String,
    /// Number of the UD tag for `Dictionary::ud_tag`
    pub ud: u16,
    /// Share of the analysis among the analyses of the word: by the counts of treebanks; for a word
    /// they did not see equal, unless it is a form of several verbs they saw in other forms; of
    /// `Dictionary::analyze_sentence` - the score of the context model in the sentence
    pub prob: f64,
    /// Where the analysis comes from
    pub source: Source,
    /// The form of the inflection table
    pub entry: Option<Entry>,
    /// Words of a token of several: a verb and its clitics (`da`, `me`, `lo`), a contraction (`de`,
    /// `el`) or a number and its sign or unit (`60`, `%`); empty for a token of one word. The
    /// analysis describes the first of them
    pub words: Vec<String>,
}

impl Analysis {
    /// An analysis from its fields, as `Dictionary::analyze` gave them: for an analysis kept apart
    /// from the dictionary, whose forms are then asked for. `ud` and `entry` are numbers of the
    /// dictionary that gave the analysis and are valid only for it
    pub fn new(
        word: String,
        lemma: String,
        ud: u16,
        prob: f64,
        source: Source,
        entry: Option<Entry>,
        words: Vec<String>,
    ) -> Self {
        Analysis {
            word,
            lemma,
            ud,
            prob,
            source,
            entry,
            words,
        }
    }

    /// Source of the forms of the lexeme of the analysis: the forms of a guessed word are guessed,
    /// the others are words of the dictionary
    fn forms_source(&self) -> Source {
        match self.source {
            Source::Guess => Source::Guess,
            _ => Source::Dictionary,
        }
    }
}

/// Dictionary of word forms
///
/// The dictionary file is mapped into memory: processes with one dictionary share its memory, and
/// a copy (`clone`) shares the mapped file. While a dictionary is open, its file must not be
/// overwritten in place. A dictionary is trusted data, like code: loading rejects a damaged file,
/// but a deliberately crafted one may make the analysis panic, though memory safety holds;
/// [`Dictionary::verify`] rejects such a file
#[derive(Clone)]
pub struct Dictionary {
    storage: Arc<Storage>,
    layout: Layout,
    meta: String,
    ud: UdTags,
    alphabet: Alphabet,
    suffixes: Strings,
    /// Start of every inflection table in `tables`
    table_offsets: Vec<u32>,
    words: Map<Slice>,
    /// Automaton of the endings that guess unknown words
    guesses: Map<Slice>,
    word_count: usize,
    /// Which hosts of clitics a UD tag gives, by number
    hosts: Vec<Host>,
    /// Whether a UD tag is of a name, by number
    names: Vec<bool>,
    /// Whether a UD tag is of a noun, a name, an adjective, a determiner, a pronoun or a numeral,
    /// by number
    nominal: Vec<bool>,
    /// Numbers of the names `Gender` and `Number` in the strings of the tags
    gender_number: [Option<u16>; 2],
    /// Tags of the analyses by rules
    rule_tags: RuleTags,
    /// The tag of every noun with `Abbr=Yes`, by the number of its tag; another tag is itself
    abbreviated: Arc<[u16]>,
    /// The tag of every tag with `Abbr=Yes` without it, for a guessed word; another tag is itself
    plain: Arc<[u16]>,
    /// Made on the first annotation and shared by the copies
    feats: Arc<BuildOnce<TagFeats>>,
    /// The context model, read on the first analysis of a sentence and shared by the copies
    context: Arc<BuildOnce<Result<context::Context, String>>>,
    /// The paradigm model, read on the first guess and shared by the copies
    paradigms: Arc<BuildOnce<Result<paradigm::Paradigms, String>>>,
    /// Own words of the copy (`Dictionary::with_words`)
    own_words: Arc<own::OwnWords>,
    /// Places of the fields of every line of the section of diminutives: the starts of the lemma,
    /// the part of speech and the word, and the end
    diminutives: Arc<[[u32; 4]]>,
    /// Places of the fields of every line of the section of verbs: the starts of the lemma and the
    /// count, and the end
    verbs: Arc<[[u32; 3]]>,
}

/// The features of every UD tag in CoNLL-U, `None` without them
type TagFeats = Box<[Option<Box<str>>]>;

/// Analyses of one spelling of the host of a split
struct HostAnalyses {
    found: Vec<Analysis>,
    /// The analyses whose form the token stresses where its accent is
    stressed: Vec<Analysis>,
    /// Whether the dictionary has the spelling as written
    written: bool,
}

/// Parts of speech whose forms without a gender or a number take any
const NOMINAL: [&str; 6] = ["NOUN", "PROPN", "ADJ", "DET", "PRON", "NUM"];

/// A form that takes clitics
#[derive(Clone, Copy, PartialEq, Eq)]
enum Host {
    No,
    /// An infinitive or a gerund
    NonFinite,
    Imperative,
    /// A finite form of the indicative, the subjunctive or the conditional: it takes enclitics
    /// in older and literary writing (`díjole`, `levantóse`)
    Finite,
}

impl std::fmt::Debug for Dictionary {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Dictionary")
            .field("meta", &self.meta)
            .field("word_count", &self.word_count)
            .field("ud_tags", &self.ud.len())
            .finish_non_exhaustive()
    }
}

/// Spellings of one key: places of the accents, the start of the list of analyses and the weight
/// among the spellings
enum Spellings<'a> {
    Single { marks: u64, records: u32 },
    Many(SpellingList<'a>),
}

/// Spellings of a key in the section `variants`: two numbers each or, if wide, four
#[derive(Clone, Copy)]
struct SpellingList<'a> {
    numbers: &'a [u32],
    wide: bool,
}

impl SpellingList<'_> {
    fn len(&self) -> usize {
        self.numbers.len() / if self.wide { 4 } else { 2 }
    }

    fn iter(&self) -> impl Iterator<Item = (u64, u32, u32)> {
        let (narrow, wide) = if self.wide {
            (&[][..], self.numbers.as_chunks::<4>().0)
        } else {
            (self.numbers.as_chunks::<2>().0, &[][..])
        };
        narrow
            .iter()
            .map(|&spelling| unpack_spelling(spelling))
            .chain(wide.iter().map(|&[low, high, offset, weight]| {
                (u64::from(low) | u64::from(high) << 32, offset, weight)
            }))
    }
}

impl Spellings<'_> {
    fn iter(&self) -> impl Iterator<Item = (u64, u32, u32)> {
        let (single, many) = match self {
            Spellings::Single { marks, records } => (Some((*marks, *records, 1)), None),
            Spellings::Many(list) => (None, Some(list.iter())),
        };
        single.into_iter().chain(many.into_iter().flatten())
    }

    /// The spelling of a query: the exact one and, if there is none, all spellings of the key.
    /// Spanish spells its accents: an exact word is not looked for under other accents, as
    /// `publico` is not `público`, while a word absent as written may have lost or moved one
    fn matching(&self, marks: u64) -> impl Iterator<Item = (u64, u32, u32)> {
        let exact = self.iter().any(|(own, ..)| own == marks);
        self.iter().filter(move |&(own, ..)| !exact || own == marks)
    }
}

impl Dictionary {
    /// Reads a dictionary from a file: a regular file is mapped into memory, while a pipe, a device
    /// and a file that cannot be mapped are read
    pub fn open(path: impl AsRef<Path>) -> Result<Self, Error> {
        let file = std::fs::File::open(path)?;
        let metadata = file.metadata()?;
        if metadata.is_file() && metadata.len() > 0 {
            // SAFETY: the mapping is only read; the file must not be overwritten while the dictionary
            // is open (see the documentation of `Dictionary`)
            if let Ok(map) = unsafe { memmap2::Mmap::map(&file) } {
                return Self::from_storage(Storage::Mapped(map), true);
            }
        }
        Self::from_storage(format::read(file)?, true)
    }

    /// Reads a dictionary from the bytes of a dictionary file; as with `open`, the bytes must come
    /// from a trusted source
    pub fn from_bytes(data: &[u8]) -> Result<Self, Error> {
        Self::from_storage(Storage::copy(data), true)
    }

    /// Reads a dictionary from the data of the program (`include_bytes!`): bytes aligned to 8 are
    /// read without a copy
    pub fn from_static(data: &'static [u8]) -> Result<Self, Error> {
        Self::from_storage(Storage::of_static(data), true)
    }

    /// The dictionary of esMorph from the crate `esmorph-dict-es`; its structure is checked on every
    /// call, so it is made once and shared between threads. Its checksum is not: the bytes are part
    /// of the program
    #[cfg(feature = "bundled")]
    #[cfg_attr(docsrs, doc(cfg(feature = "bundled")))]
    pub fn bundled() -> Result<Self, Error> {
        if esmorph_dict_es::DICTIONARY.is_empty() {
            return Err(Error::Format(
                "the crate esmorph-dict-es is built without a dictionary file: build it with \
                 `make dictionary` in the repository of esMorph"
                    .into(),
            ));
        }
        Self::from_storage(Storage::of_static(esmorph_dict_es::DICTIONARY), false)
    }

    /// The dictionary of the bytes of a file; `checked` - the checksum of the file is compared
    fn from_storage(storage: Storage, checked: bool) -> Result<Self, Error> {
        let layout = format::layout(storage.bytes(), checked)?;
        let storage = Arc::new(storage.native(&layout));
        let bytes = |range: &Range<usize>| &storage.bytes()[range.clone()];
        let text = |range: &Range<usize>| {
            std::str::from_utf8(bytes(range))
                .map_err(|_| Error::Format("a string is not in UTF-8".into()))
        };
        let ud_tags: Vec<u16> = bytes(&layout.ud_tags)
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&pair| u16::from_le_bytes(pair))
            .collect();
        let mut dictionary = Dictionary {
            meta: text(&layout.meta)?.to_owned(),
            ud: UdTags::read(&Strings::read(bytes(&layout.ud_strings))?, &ud_tags)?,
            alphabet: Alphabet::new(text(&layout.alphabet)?)?,
            suffixes: Strings::read(bytes(&layout.suffixes))?,
            words: automaton(&storage, &layout.words)?,
            guesses: automaton(&storage, &layout.guesses)?,
            table_offsets: Vec::new(),
            word_count: 0,
            hosts: Vec::new(),
            names: Vec::new(),
            nominal: Vec::new(),
            gender_number: [None; 2],
            rule_tags: RuleTags::default(),
            abbreviated: Arc::default(),
            plain: Arc::default(),
            feats: Arc::default(),
            context: Arc::default(),
            paradigms: Arc::default(),
            own_words: Arc::default(),
            diminutives: diminutive_fields(text(&layout.diminutives)?)?,
            verbs: verb_fields(text(&layout.verbs)?)?,
            layout,
            storage: Arc::clone(&storage),
        };
        dictionary.check_paradigms()?;
        dictionary.table_offsets = dictionary.check_tables()?;
        let forms = dictionary.table_forms();
        dictionary.check_records(&forms)?;
        dictionary.check_guesses(&forms)?;
        // A weight is the frequency of the tag plus one: a zero would give probabilities NaN
        if dictionary.tag_weights().len() != dictionary.ud.len()
            || dictionary.tag_weights().contains(&0)
        {
            return Err(Error::Format(
                "the weights of the tags do not match the tags".into(),
            ));
        }
        drop(forms);
        // The number of keys is in the footer of the automaton, which `verify` checks
        dictionary.word_count = (dictionary.words.len())
            .checked_add(dictionary.check_variants()?)
            .ok_or_else(|| Error::Format("wrong number of word forms".into()))?;
        dictionary.rule_tags = RuleTags::add(&mut dictionary.ud)
            .ok_or_else(|| Error::Format("no room for the UD tags of the rules".into()))?;
        dictionary.abbreviated = abbreviated_nouns(&mut dictionary.ud).into();
        dictionary.plain = plain_tags(&mut dictionary.ud).into();
        dictionary.names = (dictionary.ud.iter())
            .map(|tag| tag.pos() == "PROPN")
            .collect();
        dictionary.nominal = (dictionary.ud.iter())
            .map(|tag| NOMINAL.contains(&tag.pos()))
            .collect();
        dictionary.gender_number = ["Gender", "Number"].map(|name| dictionary.ud.number(name));
        dictionary.hosts = dictionary
            .ud
            .iter()
            .map(|tag| {
                if !matches!(tag.pos(), "VERB" | "AUX") {
                    Host::No
                } else if matches!(tag.feat("VerbForm"), Some("Inf" | "Ger")) {
                    Host::NonFinite
                } else if tag.feat("Mood") == Some("Imp") {
                    Host::Imperative
                } else if matches!(tag.feat("Mood"), Some("Ind" | "Sub" | "Cnd")) {
                    Host::Finite
                } else {
                    Host::No
                }
            })
            .collect();
        Ok(dictionary)
    }

    /// The word of which the lexeme of an analysis is a diminutive, as Wiktionary gives it in the
    /// first sense of the word: `casita` and `casitas` are of `casa`, `poquito` of `poco`, while
    /// `señorita` and `granito`, mostly words of their own, are of none
    pub fn diminutive_of(&self, analysis: &Analysis) -> Option<&str> {
        let tag = self.ud_tag(analysis.ud)?;
        self.diminutive(&analysis.lemma, tag.pos())
    }

    /// The word of which a lexeme of a lemma and a part of speech is a diminutive
    #[doc(hidden)]
    pub fn diminutive(&self, lemma: &str, pos: &str) -> Option<&str> {
        let text = &self.storage.bytes()[self.layout.diminutives.clone()];
        let field = |start: u32, end: u32| &text[start as usize..end as usize];
        let at = (self.diminutives)
            .binary_search_by(|&[lemma_at, pos_at, base_at, _]| {
                (field(lemma_at, pos_at - 1), field(pos_at, base_at - 1))
                    .cmp(&(lemma.as_bytes(), pos.as_bytes()))
            })
            .ok()?;
        let [_, _, base_at, end] = self.diminutives[at];
        std::str::from_utf8(field(base_at, end)).ok()
    }

    /// How often AnCora has a verb as a verb in all its forms
    pub(crate) fn verb_frequency(&self, lemma: &str) -> u32 {
        let text = &self.storage.bytes()[self.layout.verbs.clone()];
        let field = |start: u32, end: u32| &text[start as usize..end as usize];
        (self.verbs)
            .binary_search_by(|&[lemma_at, count_at, _]| {
                field(lemma_at, count_at - 1).cmp(lemma.as_bytes())
            })
            .ok()
            .and_then(|at| {
                let [_, count_at, end] = self.verbs[at];
                std::str::from_utf8(field(count_at, end)).ok()?.parse().ok()
            })
            .unwrap_or(0)
    }

    /// Description of the source of the dictionary
    pub fn meta(&self) -> &str {
        &self.meta
    }

    /// Checks every node of the automata as a lookup reads it and reads the context and the
    /// paradigm models, for a dictionary of a source that is not trusted: loading checks the
    /// checksum and the structure of the tables, while a crafted automaton with a right checksum
    /// loads and makes the analysis panic. Takes tens of milliseconds. A panic of the walk becomes an error, so it needs the
    /// default `panic = "unwind"`; the panic hook may still print its message
    ///
    /// # Errors
    ///
    /// [`Error::Format`] if an automaton or a model is damaged
    pub fn verify(&self) -> Result<(), Error> {
        for (name, map) in [("word forms", &self.words), ("endings", &self.guesses)] {
            let walked =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| walk(map.as_fst())));
            if !matches!(walked, Ok(true)) {
                return Err(Error::Format(format!("the automaton of {name} is damaged")));
            }
        }
        if self.has_context() {
            self.context()?;
        }
        self.paradigm_model()?;
        Ok(())
    }

    /// Checksum of the dictionary file: dictionaries with one checksum are one dictionary, so the
    /// numbers of the tags and the forms of their analyses agree
    pub fn checksum(&self) -> u32 {
        self.layout.checksum
    }

    /// Number of word forms in the dictionary
    pub fn len(&self) -> usize {
        self.word_count
    }

    /// Whether the dictionary has no word forms
    pub fn is_empty(&self) -> bool {
        self.word_count == 0
    }

    /// The UD tag of an analysis
    pub fn ud_tag(&self, number: u16) -> Option<UdTag<'_>> {
        self.ud.get(number)
    }

    /// UD tags of the dictionary
    pub fn ud_tags(&self) -> impl ExactSizeIterator<Item = UdTag<'_>> {
        self.ud.iter()
    }

    /// Analyses of a word form, the most probable first. Case does not matter for finding the word,
    /// though a token with a capital letter may also be a name. A word spelled as in the dictionary
    /// gives the analyses of that spelling; a word absent as written is a verb with clitics
    /// (`dámelo`) or is looked for without its accents and with a lost diaeresis; a lowercase word
    /// that is neither may be a colloquial or an older spelling of a word of the dictionary
    /// (`trabajao`, `caridá`, `juerza`, `estranjero`), as a participle without its `d` is before
    /// other accents (`perdío` is `perdido`, not `perdió`). A token that is none of these and
    /// splits as a finite form stressed on its last syllable with an enclitic without an accent is
    /// first of all that verb (`quedose`), with a capital letter a name first unless the enclitic is
    /// `se`, `me` or `le` (`Vase`). A lowercase word without a period that the dictionary has only
    /// with one is that abbreviation (`etc` is `etc.`), and so is a word with an ordinal indicator
    /// without the period before it (`nº` is `n.º`). A token that is none
    /// of these gets the analyses of the rules:
    /// punctuation, a symbol, a number, an ordinal number in digits, a Roman numeral, a name with a
    /// capital letter, an address, an abbreviation. A lowercase word that is none of these is
    /// guessed: by its last part after a hyphen, by the word without a known prefix, as a verb with
    /// clitics of a guessed host or by the dictionary words with its ending. A token that nothing
    /// analyzes (`qzxw`, an empty string) is `X` without features, its lemma the token in lower
    /// case: the list is never empty
    pub fn analyze(&self, word: &str) -> Vec<Analysis> {
        let mut analyses = self.analyze_word(word, true);
        if analyses.is_empty() {
            analyses.push(self.fallback(word));
        }
        analyses
    }

    /// The analysis of a token that nothing else analyzes; a token of invisible characters keeps
    /// them
    fn fallback(&self, token: &str) -> Analysis {
        let normal = normalized(token);
        let word = if normal.is_empty() { token } else { &normal };
        Analysis {
            word: word.to_owned(),
            lemma: word.to_lowercase(),
            ud: self.rule_tags.other,
            prob: 1.0,
            source: Source::Rule,
            entry: None,
            words: Vec::new(),
        }
    }

    /// `analyze` without the fallback, `end` - whether the word may have given its last period to
    /// the end of the sentence
    fn analyze_word(&self, word: &str, end: bool) -> Vec<Analysis> {
        let mut analyses = self.analyze_spelling(word, end);
        // An acronym of the dictionary is one in capitals, the `s` of its plural aside: `ONU`,
        // `CDs`, but not `Sao` or `okey`
        if !word.contains(['.', 'ª', 'º'])
            && word.chars().any(char::is_lowercase)
            && rules::capitals(word).is_none()
        {
            for analysis in &mut analyses {
                if analysis.source == Source::Dictionary && !analysis.word.contains('.') {
                    analysis.ud =
                        (self.plain.get(usize::from(analysis.ud)).copied()).unwrap_or(analysis.ud);
                }
            }
        }
        analyses
    }

    /// `analyze_word` but for the case of an acronym
    fn analyze_spelling(&self, word: &str, end: bool) -> Vec<Analysis> {
        let word = normalized(word);
        let upper = word.chars().any(char::is_uppercase);
        let (found, exact) = self.spelled(&word);
        // A word absent as written is a verb with clitics before it is a word with other accents:
        // `verte` is `ver` + `te`, not `verté`; a few words of the dictionary are such verbs
        // mostly (`verse`). Clitics follow a verb: a token without letters has none
        let homonym = exact && clitics::homonym(&word);
        let extra_only = self.extra_only(&found);
        // A word of only the extra source whose lemma is such a verb is one first too: `abrázala`
        // is `abraza` + `la`, while `fresales` stays the plural of `fresal`
        let extra = exact
            && !homonym
            && extra_only
            && clitics::may_split(&word)
            && (found.iter()).any(|analysis| !self.with_clitics(&analysis.lemma).is_empty());
        if (!exact || homonym || extra) && word.chars().any(char::is_alphabetic) {
            let mut analyses = self.with_clitics(&word);
            if !analyses.is_empty() {
                // A word the dictionary has is a name as rarely as any other: `Vete`, `Trátase`;
                // a word of only the extra source is none of them
                let known = !found.is_empty() && !extra;
                // An imperative stressed before its last syllable takes an accent with a clitic
                // (`levánteme`), while the spelling of 2010 writes a preterite with one without it:
                // `levanteme` is first of all `levanté` + `me`
                let accented_imperative = (analyses.iter()).all(|analysis| {
                    self.hosts.get(usize::from(analysis.ud)) == Some(&Host::Imperative)
                        && (analysis.words.first())
                            .is_some_and(|host| !clitics::stressed_last(host))
                });
                let finite = match accented_imperative && !homonym && !extra {
                    true => self.finite_with_enclitic(&word),
                    false => Vec::new(),
                };
                if !finite.is_empty() {
                    for analysis in &mut analyses {
                        analysis.prob *= 1.0 - clitics::FINITE_ENCLITIC_SHARE;
                    }
                    analyses.extend(finite.into_iter().map(|analysis| Analysis {
                        prob: analysis.prob * clitics::FINITE_ENCLITIC_SHARE,
                        ..analysis
                    }));
                    analyses.sort_by(|a, b| b.prob.total_cmp(&a.prob));
                }
                if homonym || extra {
                    for analysis in &mut analyses {
                        analysis.prob *= clitics::HOMONYM_SHARE;
                    }
                    analyses.extend(found.into_iter().map(|analysis| Analysis {
                        prob: analysis.prob * (1.0 - clitics::HOMONYM_SHARE),
                        ..analysis
                    }));
                    analyses.sort_by(|a, b| b.prob.total_cmp(&a.prob));
                }
                if upper {
                    let share = if known {
                        CAPS_NAME[2]
                    } else {
                        self.clitics_name(&word, &analyses)
                    };
                    self.add_rules(&word, &[(Rule::Name, share)], &mut analyses);
                }
                return analyses;
            }
        }
        let mut analyses = found;
        // An abbreviation with a period is the noun or symbol of the dictionary without it: `kg.`
        // is `kg`, `pág.` and `Pág.` are `pág`, but one in capitals stays (`BROS.`) and an initial
        // is no letter (`J.`)
        if analyses.is_empty()
            && let Some(stem) = word.strip_suffix('.')
            && stem.chars().all(char::is_alphabetic)
            && (stem.chars().skip(1)).all(|c| !c.is_uppercase())
            && (!upper || stem.chars().nth(1).is_some())
        {
            let known = self.found(stem);
            // A word of the dictionary with the period of a sentence is no abbreviation: `come.`
            if !upper
                && !known.is_empty()
                && !(known.iter()).any(|analysis| {
                    (self.ud.get(analysis.ud))
                        .is_some_and(|tag| matches!(tag.pos(), "NOUN" | "SYM"))
                })
            {
                return Vec::new();
            }
            // ... and a noun of it is an abbreviation: `Abbr=Yes`
            analyses = (known.into_iter())
                .filter(|analysis| {
                    (self.ud.get(analysis.ud))
                        .is_some_and(|tag| matches!(tag.pos(), "NOUN" | "SYM"))
                })
                .map(|analysis| Analysis {
                    ud: self.abbreviated_tag(analysis.ud),
                    ..analysis
                })
                .collect();
            let total: f64 = analyses.iter().map(|analysis| analysis.prob).sum();
            for analysis in &mut analyses {
                analysis.prob /= total;
            }
        }
        // An abbreviation with an ordinal indicator after a letter has its period before it: `nº`
        // is `n.º`, and a degree sign after a letter is the indicator (`n°`)
        if analyses.is_empty()
            && let Some(stem) = word.strip_suffix(['ª', 'º', '°'])
            && stem.chars().next_back().is_some_and(char::is_alphabetic)
        {
            let indicator = if word.ends_with('ª') { 'ª' } else { 'º' };
            analyses = self.found(&format!("{stem}.{indicator}"));
        }
        // An abbreviation whose last period the segmenter took for the end of a sentence: `etc`
        // is `etc.`, but `clas` is no `clás.`
        if analyses.is_empty()
            && end
            && !word.ends_with('.')
            && word.chars().all(|c| c.is_alphabetic() || c == '.')
            && !upper
            && word.chars().nth(1).is_some()
            && let (dotted, true) = self.spelled(&format!("{word}."))
        {
            analyses = dotted;
        }
        // The accent of a participle without its `d` is no lost one: `perdío` is `perdido`, not
        // `perdió`, `marío` is `marido`, not `Mario`; a word of only the extra source is no
        // colloquial spelling of a word of the main one only if it has none: `juera` is `fuera`
        if !upper
            && (analyses.is_empty()
                || (!exact && colloquial::is_participle(&word))
                || (extra_only && colloquial::may_be_spelling(&word)))
        {
            let standard = self.colloquial(&word);
            if !standard.is_empty() {
                analyses = standard;
            }
        }
        if analyses.is_empty() {
            let mut enclitic = self.finite_with_enclitic(&word);
            if !enclitic.is_empty() {
                if upper {
                    let share = self.clitics_name(&word, &enclitic);
                    self.add_rules(&word, &[(Rule::Name, share)], &mut enclitic);
                } else {
                    let guessed = self.guess(&word);
                    if !guessed.is_empty() {
                        for analysis in &mut enclitic {
                            analysis.prob *= clitics::FINITE_ENCLITIC_SHARE;
                        }
                        enclitic.extend(guessed.into_iter().map(|analysis| Analysis {
                            prob: analysis.prob * (1.0 - clitics::FINITE_ENCLITIC_SHARE),
                            ..analysis
                        }));
                        enclitic.sort_by(|a, b| b.prob.total_cmp(&a.prob));
                    }
                }
                return enclitic;
            }
            let ruled = self.ruled(&word);
            return if ruled.is_empty() {
                self.guess(&word)
            } else {
                ruled
            };
        }
        // A contraction has its words, and so does a spoken spelling of one: `der` is `de` + `el`
        for analysis in &mut analyses {
            if let Some(words) = clitics::contraction(&analysis.word)
                && analysis.lemma == words[0]
            {
                analysis.words = words.iter().map(|&word| word.to_owned()).collect();
            }
        }
        if rules::caps(&word) {
            self.add_name(&word, &mut analyses);
        } else if word.len() == 1 && rules::roman(&word) {
            // A Roman numeral of one letter that the dictionary knows (`I`, `X`)
            let [number, name] = ROMAN_LETTER;
            let rules = [(Rule::Roman, number), (Rule::Name, name)];
            self.add_rules(&word, &rules, &mut analyses);
        } else if upper {
            self.add_capital_name(&word, &mut analyses, exact);
        } else {
            self.lower_names(&mut analyses);
        }
        for analysis in &mut analyses {
            if analysis.source == Source::Dictionary && self.is_name(analysis) {
                analysis.lemma = name_lemma(&word, &analysis.lemma);
            }
        }
        analyses
    }

    /// Analyses of a lowercase word that the dictionary has not as a colloquial spelling: those of
    /// the first standard spelling it has that is not only an old form (`trabajao` is `trabajado`,
    /// `caridá` is `caridad`, `juy` is `huy`, not `fuy` of `ser`). A word with a capital letter is
    /// mostly a name: `Julita` is no `fulita`
    fn colloquial(&self, word: &str) -> Vec<Analysis> {
        colloquial::standard(word)
            .map(|(standard, accents)| match self.spelled(&standard) {
                (found, exact) if exact || !accents => found,
                _ => Vec::new(),
            })
            .find(|analyses| {
                analyses.iter().any(|analysis| {
                    (analysis.entry)
                        .and_then(|entry| self.cell(entry))
                        .is_some_and(|cell| cell & OLD == 0)
                })
            })
            .unwrap_or_default()
    }

    /// Whether analyses of a word are only those of the extra source of the dictionary
    fn extra_only(&self, analyses: &[Analysis]) -> bool {
        !analyses.is_empty()
            && analyses.iter().all(|analysis| {
                analysis.source == Source::Dictionary
                    && (analysis.entry)
                        .and_then(|entry| self.cell(entry))
                        .is_some_and(|cell| cell & EXTRA != 0)
                    // The costlier check last: forms of the extra source are few
                    && !self.is_own_analysis(analysis)
            })
    }

    /// The cell of a form that a record of the dictionary gives, without decoding its lexeme: the
    /// records are checked on loading to give forms of their tables
    fn cell(&self, entry: Entry) -> Option<u32> {
        let start = *self.table_offsets.get(usize::from(entry.table))? as usize;
        (self.tables())
            .get(start + 1 + usize::from(entry.form))
            .copied()
    }

    fn is_name(&self, analysis: &Analysis) -> bool {
        self.names
            .get(usize::from(analysis.ud))
            .copied()
            .unwrap_or(false)
    }

    /// Share of a name among the analyses of a token with a capital letter that splits as a verb
    /// with clitics: an imperative or a finite form without an accent mostly is a name (`Mandela`,
    /// `Portela`, `Vila`), an infinitive, a gerund, an imperative or a finite form with an accent
    /// mostly are verbs (`Hacerlo`, `Déjame`, `Levantóse`)
    fn clitics_name(&self, token: &str, analyses: &[Analysis]) -> f64 {
        let host = analyses
            .first()
            .and_then(|analysis| self.hosts.get(usize::from(analysis.ud)));
        let accented =
            (token.chars().flat_map(char::to_lowercase)).any(|c| clitics::without_acute(c) != c);
        // A finite form with `se`, `me` or `le` is a verb, mostly a stage direction (`Vase`)
        let reflexive = (analyses.first())
            .and_then(|analysis| analysis.words.last())
            .is_some_and(|clitic| matches!(clitic.as_str(), "se" | "me" | "le"));
        match host {
            Some(Host::Imperative) if !accented => CLITICS_NAME[0],
            Some(Host::Finite) if !accented && !reflexive => CLITICS_NAME[2],
            _ => CLITICS_NAME[1],
        }
    }

    /// Adds the analysis of a name to the analyses of a word with a capital letter that the
    /// dictionary knows without a name of its spelling: an initial (`D.`), a word without accents
    /// that the dictionary has only with them (`Angel`, `Perez`) and a word of only its extra source
    /// (`Navas`) are mostly names, another word only sometimes (`Estados`, `Comisión`), so its name
    /// usually goes after the analyses of the dictionary
    fn add_capital_name(&self, token: &str, analyses: &mut Vec<Analysis>, exact: bool) {
        let written = |analysis: &Analysis| lower_eq(token, &analysis.word);
        if (analyses.iter()).any(|analysis| written(analysis) && self.is_name(analysis)) {
            return;
        }
        // A spoken spelling is written as the dictionary has it, though its analysis is another
        // word: `Er` is `el`
        let restored = !(token.chars().flat_map(char::to_lowercase))
            .any(|c| c != clitics::without_acute(c) || c == 'ü')
            && !exact;
        let mut letters = token.chars();
        let initial = letters.next().is_some_and(char::is_uppercase) && letters.as_str() == ".";
        let share = if initial {
            INITIAL_NAME
        } else if restored {
            RESTORED_NAME
        } else if self.extra_only(analyses) {
            EXTRA_NAME
        } else {
            CAPS_NAME[2]
        };
        self.add_rules(token, &[(Rule::Name, share)], analyses);
    }

    /// Lowers the names among the analyses of a lowercase token: the counts of the dictionary do
    /// not tell `Miró` from `miró`, while a lowercase token is a name rarely
    fn lower_names(&self, analyses: &mut [Analysis]) {
        if !analyses.iter().any(|analysis| self.is_name(analysis)) {
            return;
        }
        for analysis in analyses.iter_mut() {
            if self.is_name(analysis) {
                analysis.prob *= LOWER_NAME;
            }
        }
        let total: f64 = analyses.iter().map(|analysis| analysis.prob).sum();
        if total > 0.0 {
            for analysis in analyses.iter_mut() {
                analysis.prob /= total;
            }
        }
        analyses.sort_by(|a, b| b.prob.total_cmp(&a.prob));
    }

    /// Analyses of a token by the rules
    fn ruled(&self, token: &str) -> Vec<Analysis> {
        // Only a token with a digit is a number with a sign or a unit
        if token.bytes().any(|b| b.is_ascii_digit())
            && let Some(analyses) = self.number_with_unit(token)
        {
            return analyses;
        }
        rules::rules(token)
            .into_iter()
            .map(|(lemma, rule, share)| Analysis {
                word: token.to_owned(),
                lemma,
                ud: self.rule_tags.number(rule, token),
                prob: share,
                source: Source::Rule,
                entry: None,
                words: Vec::new(),
            })
            .collect()
    }

    /// Analyses of a token of a number and a sign or a unit, two words; `None` for another token
    fn number_with_unit(&self, token: &str) -> Option<Vec<Analysis>> {
        // A unit with its period and a number: its analyses are those of the unit as a noun or a
        // symbol, `m.` of `m.36` is no adjective `masculino`
        if let Some((unit, number)) = rules::unit_and_number(token) {
            let mut analyses: Vec<Analysis> = (self.analyze(unit).into_iter())
                .filter(|analysis| {
                    (self.ud.get(analysis.ud))
                        .is_some_and(|tag| matches!(tag.pos(), "NOUN" | "SYM"))
                })
                .map(|analysis| Analysis {
                    words: vec![unit.to_owned(), number.to_owned()],
                    ..analysis
                })
                .collect();
            let total: f64 = analyses.iter().map(|analysis| analysis.prob).sum();
            for analysis in &mut analyses {
                analysis.prob /= total;
            }
            if !analyses.is_empty() {
                return Some(analyses);
            }
        }
        // A number with a sign or a unit: its analyses are those of the number
        let (number, sign) = rules::number_and_unit(token)?;
        Some(
            (self.ruled(number).into_iter())
                .map(|analysis| Analysis {
                    word: token.to_owned(),
                    words: vec![number.to_owned(), sign.to_owned()],
                    ..analysis
                })
                .collect(),
        )
    }

    /// Adds the analysis of a name to the analyses of a word in capitals that has none, by its
    /// share: a short word and a word of only the extra source are mostly an acronym or a name, so
    /// their name usually goes first, while a longer word and a word of a closed class are mostly
    /// words of a headline, so their name usually goes after the analyses of the dictionary. A
    /// Roman numeral in `I` of an open class gets the analyses of a numeral instead: `VI`, `XI`.
    /// The name of a short word is an acronym but for a title without a period (`DON`, not `SR.`),
    /// and in Roman letters only if the dictionary has the word as one (`CD`)
    fn add_name(&self, token: &str, analyses: &mut Vec<Analysis>) {
        let pos = |analysis: &Analysis| self.ud.get(analysis.ud).map(|tag| tag.pos());
        if analyses
            .iter()
            .any(|analysis| pos(analysis) == Some("PROPN"))
        {
            return;
        }
        let closed = analyses.iter().any(|analysis| {
            matches!(
                pos(analysis),
                Some("ADP" | "DET" | "CCONJ" | "SCONJ" | "PRON" | "AUX")
            )
        });
        let letters = token.chars().filter(|c| c.is_alphabetic()).count();
        let share = if self.extra_only(analyses) {
            EXTRA_NAME
        } else {
            CAPS_NAME[if closed {
                2
            } else {
                usize::from(letters > SHORT_CAPS)
            }]
        };
        if !closed && token.ends_with('I') && rules::roman(token) {
            let (number, name) = rules::roman_shares(token);
            let rules = [(Rule::Roman, share * number), (Rule::Name, share * name)];
            self.add_rules(token, &rules, analyses);
            return;
        }
        let title = analyses.iter().any(|analysis| {
            pos(analysis) == Some("NOUN") && constraints::TITLES.contains(&analysis.lemma.as_str())
        });
        let acronym = rules::abbreviated(token)
            && (!title || token.contains('.'))
            && (!rules::roman(token) || self.abbreviation(analyses));
        self.add_rules(token, &[(Rule::Name, share)], analyses);
        for analysis in analyses.iter_mut().filter(|a| a.source == Source::Rule) {
            analysis.ud = self.rule_tags.name(acronym);
        }
    }

    /// Adds analyses of rules with their shares to the analyses of a token, which keep the rest;
    /// the order stays by the probability
    fn add_rules(&self, token: &str, rules: &[(Rule, f64)], analyses: &mut Vec<Analysis>) {
        let taken: f64 = rules.iter().map(|&(_, share)| share).sum();
        for analysis in analyses.iter_mut() {
            analysis.prob *= 1.0 - taken;
        }
        for &(rule, share) in rules {
            let at = analyses
                .iter()
                .position(|analysis| analysis.prob < share)
                .unwrap_or(analyses.len());
            analyses.insert(
                at,
                Analysis {
                    word: token.to_owned(),
                    lemma: token.to_owned(),
                    ud: self.rule_tags.number(rule, token),
                    prob: share,
                    source: Source::Rule,
                    entry: None,
                    words: Vec::new(),
                },
            );
        }
    }

    /// Analyses of the tokens of a sentence, the most probable in the context first: the analyses
    /// of `analyze` ordered by the context model of the dictionary, the probability is its score;
    /// a few rules of Spanish then put first another analysis where only it fits, with the scores
    /// of the model kept. The model and the rules read an older or colloquial spelling as the word
    /// it stands for (`fué` as `fue`). The tokens are those of one sentence in order, as `analyze` takes them (`del`, `dámelo`);
    /// a sentence of one token is analyzed as `analyze`, one longer than `SENTENCE_CHUNK` tokens
    /// by parts of about `SENTENCE_CHUNK` ([`sentence_parts`]), and the rules see pieces of up to
    /// 8192 tokens, as in `annotate`. The model is read on the first call
    ///
    /// ```
    /// # #[cfg(feature = "bundled")] {
    /// let dictionary = esmorph::Dictionary::bundled()?;
    /// let sentence = dictionary.analyze_sentence(&["Ella", "la", "vio"])?;
    /// let pos = |analysis: &esmorph::Analysis| dictionary.ud_tag(analysis.ud).unwrap().pos();
    /// assert_eq!(pos(&sentence[1][0]), "PRON");
    /// # }
    /// # Ok::<(), esmorph::Error>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`Error::Context`] if the dictionary has no context model, [`Error::Format`] if its model
    /// is damaged
    pub fn analyze_sentence<S: AsRef<str>>(
        &self,
        words: &[S],
    ) -> Result<Vec<Vec<Analysis>>, Error> {
        let parts: Vec<(&[S], bool)> = (sentence_pieces(words.len()))
            .map(|(range, start)| (&words[range], start))
            .collect();
        let parts = self.analyze_sentence_parts(&parts)?;
        Ok(parts.into_iter().flatten().collect())
    }

    /// `analyze_sentence` of a part of a sentence, `start` - whether the part starts it: the pieces
    /// of a sentence by [`sentence_parts`] of a multiple of `SENTENCE_CHUNK` get the analyses of
    /// the whole
    #[doc(hidden)]
    pub fn analyze_sentence_part<S: AsRef<str>>(
        &self,
        words: &[S],
        start: bool,
    ) -> Result<Vec<Vec<Analysis>>, Error> {
        let mut sentences = self.analyze_sentence_parts(&[(words, start)])?;
        Ok(sentences.pop().unwrap_or_default())
    }

    /// `analyze_sentence_part` of several parts of sentences at once: the model runs over four
    /// of them together, and the analyses are those of every part alone
    #[doc(hidden)]
    pub fn analyze_sentence_parts<S: AsRef<str>>(
        &self,
        parts: &[(&[S], bool)],
    ) -> Result<Vec<Vec<Vec<Analysis>>>, Error> {
        let context = self.context()?;
        // The model sees a token as `analyze` reads it: without invisible characters and with
        // combined accents
        let normal: Vec<Vec<Cow<str>>> = (parts.iter())
            .map(|(words, _)| words.iter().map(|word| normalized(word.as_ref())).collect())
            .collect();
        // ... and an older or colloquial spelling as the word it stands for: `fué` as `fue`
        let mut seen: Vec<Vec<Cow<str>>> = Vec::with_capacity(parts.len());
        // What the counts say of every word, before the model scores
        let mut counts = Vec::with_capacity(parts.len());
        // The analyses of the pieces of the parts by `sentence_parts`: the number of the part,
        // the tokens and whether the piece starts the sentence
        let mut pieces = Vec::new();
        // ... and a word of a part in capitals as it would be written in lower case
        let caps: Vec<bool> = normal.iter().map(|words| in_capitals(words)).collect();
        for (number, ((words, start), normal)) in parts.iter().zip(&normal).enumerate() {
            let opening = (normal.iter())
                .position(|word| word.chars().any(char::is_alphanumeric))
                .filter(|_| *start);
            let mut part_seen = Vec::with_capacity(words.len());
            let mut part_counts = Vec::with_capacity(words.len());
            for (piece, range) in sentence_parts(words.len(), SENTENCE_CHUNK).enumerate() {
                let analyses: Vec<Vec<Analysis>> = (range.clone())
                    .map(|at| self.analyze_in_sentence(words, at))
                    .collect();
                part_counts.extend(analyses.iter().map(|list| self.counts(list)));
                for (at, list) in range.clone().zip(&analyses) {
                    let word = normal[at].as_ref();
                    let standard = match caps[number] {
                        // An acronym of the dictionary and a name of the treebanks: `EL IVA`, `LA OTAN`
                        true if !word.contains('.')
                            && (self.abbreviation(list) || self.name_in_capitals(word, list)) =>
                        {
                            None
                        }
                        true => lower_case_word(word, list, opening == Some(at)),
                        false => standard_word(word, list, opening == Some(at)),
                    };
                    part_seen.push(match standard {
                        Some(standard) => Cow::Owned(standard),
                        None => Cow::Borrowed(word),
                    });
                }
                pieces.push((number, range, analyses, *start && piece == 0));
            }
            seen.push(part_seen);
            counts.push(part_counts);
        }
        // Without neighbors the model chooses worse than the counts of the dictionary
        let ranked = |range: &Range<usize>| range.len() >= 2;
        let sentences = (pieces.iter_mut())
            .filter(|(_, range, _, _)| ranked(range))
            .map(|(number, range, analyses, first)| context::Sentence {
                words: seen[*number][range.clone()]
                    .iter()
                    .map(AsRef::as_ref)
                    .collect(),
                analyses: std::mem::take(analyses),
                first: *first,
            })
            .collect();
        let mut ordered = context.rank(sentences).into_iter();
        let mut result: Vec<Vec<Vec<Analysis>>> = (parts.iter())
            .map(|(words, _)| Vec::with_capacity(words.len()))
            .collect();
        for (number, range, analyses, _) in pieces {
            let analyses = match ranked(&range) {
                true => ordered.next().unwrap_or_default(),
                false => analyses,
            };
            result[number].extend(analyses);
        }
        for ((((sentence, seen), counts), (words, start)), &caps) in result
            .iter_mut()
            .zip(&seen)
            .zip(&counts)
            .zip(parts)
            .zip(&caps)
        {
            // In a sentence in capitals the capitals of a name are no sign of an acronym (`DON`),
            // while an acronym of the dictionary stays one (`EL IVA`)
            if caps {
                for (list, word) in sentence.iter_mut().zip(words.iter()) {
                    if word.as_ref().contains('.') || self.abbreviation(list) {
                        continue;
                    }
                    for analysis in list.iter_mut().filter(|a| a.source == Source::Rule) {
                        analysis.ud = (self.plain.get(usize::from(analysis.ud)).copied())
                            .unwrap_or(analysis.ud);
                    }
                }
            }
            if words.len() > 1 {
                let seen: Vec<&str> = seen.iter().map(AsRef::as_ref).collect();
                self.constrain(&seen, sentence, counts, *start, caps);
            }
            // The model and the rules see such a token without analyses; alone it may still be an
            // abbreviation without its period: `dr`
            for (list, word) in sentence.iter_mut().zip(words.iter()) {
                if list.is_empty() {
                    *list = self.analyze(word.as_ref());
                }
            }
        }
        Ok(result)
    }

    /// `analyze` of a word of a sentence: only a word before punctuation may be an abbreviation
    /// that gave its own period to it (`etc .`, `etc ,`, but `de gro negro`), and there a word is
    /// also such an abbreviation of the dictionary if the lemma of the first of its analyses is
    /// one of it (`Ud` is `Ud.`, but `mar` no `mar.` of `marzo`) or if it is a letter after an
    /// initial (the `C` of `a. C`, the `m` of `p. m`). A spelling of a contraction between `van`
    /// or `von` and a capitalized word is one word of a name: `von der Leyen`, but `der Banco`
    fn analyze_in_sentence<S: AsRef<str>>(&self, words: &[S], at: usize) -> Vec<Analysis> {
        let word = words[at].as_ref();
        let end = (words.get(at + 1))
            .is_none_or(|next| !next.as_ref().chars().any(char::is_alphanumeric));
        let mut analyses = self.analyze_word(word, end);
        if at > 0
            && (["van", "von"].iter()).any(|name| words[at - 1].as_ref().eq_ignore_ascii_case(name))
            && (words.get(at + 1)).is_some_and(|next| next.as_ref().starts_with(char::is_uppercase))
            && clitics::contraction(word).is_none()
        {
            for analysis in &mut analyses {
                if clitics::contraction(&analysis.word).is_some() {
                    analysis.words.clear();
                }
            }
        }
        if !end || !word.chars().all(char::is_alphabetic) {
            return analyses;
        }
        let dotted = format!("{word}.");
        let initial = |word: &str| {
            word.strip_suffix('.')
                .is_some_and(|letter| letter.chars().count() == 1)
        };
        let letter = word.chars().nth(1).is_none() && at > 0 && initial(words[at - 1].as_ref());
        let abbreviation = (analyses.first()).is_some_and(|first| {
            (self.found(&dotted).iter()).any(|analysis| analysis.lemma == first.lemma)
        });
        match letter || abbreviation {
            true => Some(self.analyze_word(&dotted, true)).filter(|dotted| !dotted.is_empty()),
            false => None,
        }
        .unwrap_or(analyses)
    }

    /// Whether a word in capitals that a rule reads as a name is one: the treebanks have it only
    /// as a name (`OTAN`, not `otan` of `otar`)
    pub(crate) fn name_in_capitals(&self, word: &str, analyses: &[Analysis]) -> bool {
        (analyses.iter()).any(|analysis| {
            analysis.source == Source::Rule
                && self
                    .ud_tag(analysis.ud)
                    .is_some_and(|tag| tag.pos() == "PROPN")
        }) && self.only_name(word)
    }

    /// Whether the treebanks have a word only as a name: `otan` of `OTAN`
    fn only_name(&self, word: &str) -> bool {
        let Some((key, spellings, _)) = self.lookup(&normalized(word)) else {
            return false;
        };
        let lists = self.records();
        spellings.matching(key.marks).any(|(_, records, _)| {
            (lists.get(records as usize)).is_some_and(|&head| head & ONLY_NAME != 0)
        })
    }

    /// Whether the first analysis of the dictionary among `analyses` is an abbreviation
    fn abbreviation(&self, analyses: &[Analysis]) -> bool {
        (analyses
            .iter()
            .find(|analysis| analysis.source != Source::Rule))
        .is_some_and(|analysis| {
            (self.ud_tag(analysis.ud)).is_some_and(|tag| tag.feat("Abbr") == Some("Yes"))
        })
    }

    /// Whether the dictionary has a context model for `analyze_sentence`
    pub fn has_context(&self) -> bool {
        !self.layout.context.is_empty()
    }

    /// The context model of the dictionary: read once for the dictionary and its copies, by one
    /// thread when several need it at once
    fn context(&self) -> Result<&context::Context, Error> {
        let context = self.context.get_or_build(|| {
            let bytes = &self.storage.bytes()[self.layout.context.clone()];
            if bytes.is_empty() {
                Err(
                    "the dictionary has no context model: a sentence cannot be analyzed in context"
                        .into(),
                )
            } else {
                // The message without the prefix of `Error::Format`, which wraps it below
                context::Model::parse(bytes)
                    .map(|model| context::Context::new(model, &self.ud))
                    .map_err(|err| match err {
                        Error::Format(message) => message,
                        err => err.to_string(),
                    })
            }
        });
        context.as_ref().map_err(|message| {
            if self.has_context() {
                Error::Format(message.clone())
            } else {
                Error::Context(message.clone())
            }
        })
    }

    /// The paradigm model of the dictionary, `None` without it: read once for the dictionary and
    /// its copies, as the context model
    fn paradigm_model(&self) -> Result<Option<&paradigm::Paradigms>, Error> {
        let bytes = &self.storage.bytes()[self.layout.paradigm_model.clone()];
        if bytes.is_empty() {
            return Ok(None);
        }
        let model = self.paradigms.get_or_build(|| {
            paradigm::Model::parse(bytes)
                .map(|model| paradigm::Paradigms::new(model, &self.ud, &self.suffixes))
                .map_err(|err| match err {
                    Error::Format(message) => message,
                    err => err.to_string(),
                })
        });
        model
            .as_ref()
            .map(Some)
            .map_err(|message| Error::Format(message.clone()))
    }

    /// Whether the dictionary has a paradigm model for guessing unknown words
    #[doc(hidden)]
    pub fn has_paradigm_model(&self) -> bool {
        !self.layout.paradigm_model.is_empty()
    }

    /// Tags of the parts of speech and features of the dictionary that the dictionary of the
    /// training of its context model had not: with them the model must be trained again. The tag of
    /// `fallback` is none of them unless words of the dictionary have it: the model does not see
    /// that analysis
    #[cfg(feature = "build")]
    #[doc(hidden)]
    pub fn context_gaps(&self) -> Result<Vec<String>, Error> {
        let (words, fallback) = (self.tag_weights().len(), usize::from(self.rule_tags.other));
        let tags = (self.ud.iter().enumerate())
            .filter(|&(number, _)| number < words || number != fallback)
            .map(|(_, tag)| tag);
        Ok(self.context()?.gaps(tags))
    }

    /// Whether the dictionary has the word form, as written or as a verb of the dictionary with
    /// clitics; the analyses of the rules and the guesses, colloquial spellings (`trabajao`) and a
    /// finite form with an enclitic without an accent (`quedose`) do not count
    pub fn is_known(&self, word: &str) -> bool {
        let word = normalized(word);
        self.lookup(&word).is_some() || self.is_own(&word) || !self.with_clitics(&word).is_empty()
    }

    /// Analyses of a verb with clitics: of the first split into a host and clitics, the most
    /// clitics first, whose host is an infinitive, a gerund or an imperative of the dictionary. A
    /// finite form is a host only of a token whose accent it stresses and no other host does:
    /// enclitics after it belong to older and literary writing (`díjole`, `levantóse`, `quedéme`,
    /// whose imperative would be `quédeme`)
    fn with_clitics(&self, word: &str) -> Vec<Analysis> {
        let token = word.to_lowercase();
        // The accent that clitics put on a host marks its stressed vowel: in `piénselo` the host
        // is `piense`, not `píen`. Without an accent, a host as written goes before one with an
        // accent restored: `alientelo` is `aliente` + `lo`, not `alíen` + `te` + `lo`
        let accent = token.chars().position(|c| "áéíóú".contains(c));
        let splits = clitics::splits(&token);
        let mut fallback = None;
        for split in &splits {
            for host in self.host_analyses(split, accent, false) {
                if accent.is_some() && !host.stressed.is_empty() {
                    return with_clitics(&token, split, host.stressed);
                }
                if accent.is_none() && host.written {
                    return with_clitics(&token, split, host.found);
                }
                if fallback.is_none() {
                    fallback = Some((split, host.found));
                }
            }
        }
        if accent.is_some() {
            for split in &splits {
                for host in self.host_analyses(split, accent, true) {
                    if !host.stressed.is_empty() {
                        return with_clitics(&token, split, host.stressed);
                    }
                }
            }
        }
        if let Some((split, hosts)) = fallback {
            return with_clitics(&token, split, hosts);
        }
        Vec::new()
    }

    /// A finite form with one enclitic that the spelling of 2010 writes without an accent: the host
    /// is stressed on its last syllable, so the word is stressed on the penultimate one
    /// (`quedose` is `quedó` + `se`, `vase` is `va` + `se`); a host stressed elsewhere would need
    /// the accent (`díjole`)
    fn finite_with_enclitic(&self, word: &str) -> Vec<Analysis> {
        // Most tokens have no clitic at their end
        if !clitics::may_split(word) {
            return Vec::new();
        }
        let token = word.to_lowercase();
        if token.chars().any(|c| clitics::without_acute(c) != c) {
            return Vec::new();
        }
        for split in clitics::single_splits(&token) {
            // `-ete`, `-ote` and `-eos` end nouns and adjectives (`anisete`, `picote`, `deos`), and
            // so does `-nos` after the first person (`macarenos`)
            if matches!(split.clitics[0], "te" | "os") {
                continue;
            }
            for host in self.host_analyses(&split, None, true) {
                let first = |analysis: &Analysis| {
                    (self.ud.get(analysis.ud)).and_then(|tag| tag.feat("Person")) == Some("1")
                };
                let finite: Vec<Analysis> = (host.found.into_iter())
                    .filter(|analysis| {
                        self.hosts.get(usize::from(analysis.ud)) == Some(&Host::Finite)
                            && clitics::stressed_last(&analysis.word)
                            && !(split.clitics[0] == "nos" && first(analysis))
                    })
                    .collect();
                if !finite.is_empty() {
                    return with_clitics(&token, &split, finite);
                }
            }
        }
        Vec::new()
    }

    /// Analyses of the host of a split by the spellings of the host that are hosts of the clitics:
    /// those the token stresses on the vowel `accent`, and whether the dictionary has the spelling
    /// as written; finite forms only if `finite` is asked for
    fn host_analyses(
        &self,
        split: &clitics::Split,
        accent: Option<usize>,
        finite: bool,
    ) -> Vec<HostAnalyses> {
        let mut result = Vec::new();
        for host in clitics::hosts(split.host, split.clitics[0]) {
            let found: Vec<Analysis> = (self.found(&host).into_iter())
                .filter(|analysis| self.takes(analysis, split, finite))
                .collect();
            if found.is_empty() {
                continue;
            }
            let stressed = match accent {
                Some(at) => (found.iter())
                    .filter(|analysis| clitics::stressed(&analysis.word) == Some(at))
                    .cloned()
                    .collect(),
                None => Vec::new(),
            };
            result.push(HostAnalyses {
                written: found.iter().any(|analysis| analysis.word == host),
                stressed,
                found,
            });
        }
        result
    }

    /// Whether the form of an analysis takes the clitics of a split
    fn takes(&self, analysis: &Analysis, split: &clitics::Split, finite: bool) -> bool {
        let first = split.clitics[0];
        let feat = |name| self.ud.get(analysis.ud).and_then(|tag| tag.feat(name));
        match self.hosts.get(usize::from(analysis.ud)) {
            Some(Host::NonFinite) => true,
            Some(Host::Imperative) => {
                if first == "os" {
                    // `os` follows only the imperative of `vosotros`, which loses its `d`:
                    // `cuéntenos` is `cuente` + `nos`, `distribuídos` is no imperative at all
                    analysis.word.ends_with('d') && !split.host.ends_with('d')
                } else if first == "te" {
                    // `te` follows the imperative of `tú`: `siéntate` is of `sentar`, not `sentir`
                    feat("Person") == Some("2") && feat("Number") == Some("Sing")
                } else if split.clitics == ["se"] {
                    feat("Person") != Some("2")
                } else {
                    true
                }
            }
            // A lone `se` is of the third person: `finesse` is no `finés` + `se`
            Some(Host::Finite) => {
                finite && !(split.clitics == ["se"] && matches!(feat("Person"), Some("1" | "2")))
            }
            _ => false,
        }
    }

    /// Analyses of a word form in the dictionary
    fn found(&self, word: &str) -> Vec<Analysis> {
        self.spelled(word).0
    }

    /// Analyses of a word form in the dictionary and its own words, and whether they have it as
    /// written
    fn spelled(&self, word: &str) -> (Vec<Analysis>, bool) {
        let (analyses, exact) = self.spelled_in_automaton(word);
        if self.own_words.is_empty() {
            return (analyses, exact);
        }
        self.with_own(word, analyses, exact)
    }

    /// Analyses of a word form in the automaton and whether it has the word as written
    fn spelled_in_automaton(&self, word: &str) -> (Vec<Analysis>, bool) {
        let Some((key, spellings, as_written)) = self.lookup(word) else {
            return (Vec::new(), false);
        };
        let exact = as_written && spellings.iter().any(|(marks, ..)| marks == key.marks);
        let (count, total) = spellings
            .matching(key.marks)
            .fold((0, 0.0), |(count, total), (.., weight)| {
                (count + 1, total + f64::from(weight))
            });
        let mut analyses = Vec::with_capacity(4);
        for (marks, records, weight) in spellings.matching(key.marks) {
            let mut spelling = self.alphabet.spelling(&key, marks);
            // The exact spelling takes the whole query, as `weight / total` is one
            let weight = f64::from(weight);
            let (records, probabilities) = analyses_at(self.records(), records).unwrap_or_default();
            for (at, &record) in records.iter().enumerate() {
                let entry = Entry {
                    table: (record >> 16) as u16,
                    form: record as u16,
                };
                // Without counts, every analysis of the key has exactly the same share: the sort
                // below then keeps the order of the spellings
                let share = match probabilities.get(at) {
                    Some(&millionths) => {
                        f64::from(millionths) / f64::from(PROBABILITY_SCALE) * (weight / total)
                    }
                    None => weight / records.len() as f64 / total,
                };
                // The last analysis of a spelling takes its string
                let word = if at + 1 == records.len() {
                    std::mem::take(&mut spelling)
                } else {
                    spelling.clone()
                };
                if let Some(analysis) = self.analysis(word, entry, share) {
                    analyses.push(analysis);
                }
            }
        }
        // Shares are stored in millionths: their sum may miss 1 by a few of them
        let sum: f64 = analyses.iter().map(|analysis| analysis.prob).sum();
        if sum > 0.0 {
            for analysis in &mut analyses {
                analysis.prob /= sum;
            }
        }
        if count > 1 {
            analyses.sort_by(|a, b| b.prob.total_cmp(&a.prob));
        }
        (analyses, exact)
    }

    /// The key of a word, its spellings and whether the key is as written: the key as written,
    /// then with a lost diaeresis restored
    fn lookup(&self, word: &str) -> Option<(Key, Spellings<'_>, bool)> {
        let key = self.alphabet.input_key(word)?;
        if let Some(spellings) = self.spellings(&key) {
            return Some((key, spellings, true));
        }
        self.alphabet
            .diaeresis_keys(&key)
            .into_iter()
            .find_map(|key| {
                let spellings = self.spellings(&key)?;
                Some((key, spellings, false))
            })
    }

    fn spellings(&self, key: &Key) -> Option<Spellings<'_>> {
        Some(match WordValue::unpack(self.words.get(key.bytes())?) {
            WordValue::Single { marks, records } => Spellings::Single { marks, records },
            WordValue::Many(offset) => {
                let lists = self.variants().get(offset as usize..)?;
                Spellings::Many(spelling_list(lists)?.0)
            }
        })
    }

    /// Analysis of a spelling by a form of a table; a spoken spelling is the form of its features
    fn analysis(&self, word: String, entry: Entry, prob: f64) -> Option<Analysis> {
        let lexeme = self.lexeme(entry, &word)?;
        let (lemma, ud) = (
            lexeme.spell(&self.suffixes, 0)?,
            lexeme.ud(usize::from(entry.form))?,
        );
        let standard = (lexeme.cells.get(usize::from(entry.form)))
            .filter(|&&cell| cell & SPOKEN != 0)
            .and_then(|&cell| standard_form(lexeme.cells, cell))
            .and_then(|form| Some((lexeme.spell(&self.suffixes, form)?, form as u16)));
        let (word, entry) = match standard {
            Some((word, form)) => (word, Entry { form, ..entry }),
            None => (word, entry),
        };
        Some(Analysis {
            word,
            lemma,
            ud,
            prob,
            source: Source::Dictionary,
            entry: Some(entry),
            words: Vec::new(),
        })
    }

    /// Forms of the lexeme of an analysis in the order of its paradigm: the lemma, the main forms by
    /// their features, then the variants; the probability of each is one. A verb with clitics
    /// gives the forms of its verb, without clitics; an abbreviation read by its word without the
    /// period gives them with the period if the lexeme is its own (`pág.`, `págs.`), but only
    /// itself with it among the forms of a full word (`página`, `páginas`, `p.`, `pág.`); an
    /// analysis without a table, of a rule, is its only form
    pub fn forms(&self, analysis: &Analysis) -> Vec<Analysis> {
        if analysis.entry.is_none() {
            return vec![Analysis {
                prob: 1.0,
                ..analysis.clone()
            }];
        }
        let Some(lexeme) = self.lexeme_of(analysis) else {
            return Vec::new();
        };
        let own = self.is_own_analysis(analysis);
        let dotted = self.dotted(analysis, &lexeme);
        (0..lexeme.cells.len())
            .filter(|&form| self.takes_form(&lexeme, form, own))
            .filter_map(|form| {
                let found = self.form(&lexeme, form, analysis.forms_source())?;
                Some(self.with_period(with_lemma(found, &analysis.lemma), dotted(form)))
            })
            .collect()
    }

    /// Whether an analysis is an abbreviation read by its word without the period (`pág.` of
    /// `pág`) or a form of one with the period (`págs.`): its tag has an `Abbr` that its form in
    /// the table has not
    fn read_short(&self, analysis: &Analysis) -> bool {
        (self.ud.get(analysis.ud)).is_some_and(|tag| tag.feat("Abbr").is_some())
            && (analysis.entry)
                .and_then(|entry| self.cell(entry))
                .and_then(|cell| self.ud.get((cell & UD_BITS) as u16))
                .is_some_and(|form| form.feat("Abbr").is_none())
    }

    /// Which forms of the lexeme of an analysis take the period of an abbreviation read by its
    /// word without it: all of its own lexeme or of one whose main form it is (`pág`, `págs`,
    /// `abril`), only itself as a variant of a full word (`pág` of `página`)
    fn dotted(&self, analysis: &Analysis, lexeme: &Lexeme) -> impl Fn(usize) -> bool {
        let short = self.read_short(analysis);
        let read = analysis.entry.map(|entry| usize::from(entry.form));
        let variant = short
            && read.is_some_and(|form| {
                (lexeme.cells.get(form)).is_some_and(|&cell| cell & VARIANT != 0)
                    && lexeme.spell(&self.suffixes, form) != lexeme.spell(&self.suffixes, 0)
            });
        move |form| short && (!variant || Some(form) == read)
    }

    /// A form with the period of an abbreviation read by its word without it, if it takes the
    /// period and has none: `págs.`, but `abr.` of `abril`
    fn with_period(&self, mut form: Analysis, dotted: bool) -> Analysis {
        if dotted && !form.word.ends_with('.') {
            form.word.push('.');
            form.ud = self.abbreviated_tag(form.ud);
        }
        form
    }

    /// The tag with `Abbr=Yes` of a noun or a symbol without it, otherwise the tag itself
    fn abbreviated_tag(&self, ud: u16) -> u16 {
        (self.abbreviated.get(usize::from(ud)).copied()).unwrap_or(ud)
    }

    /// The form of the lexeme of an analysis with the features `feats` ("name", "value"): of the
    /// forms that have them, the one that keeps most of the other features of the analysis, then
    /// changes fewest of them (`chulitos` in the singular is `chulito`, not `chulita`) and, for a
    /// noun, a name, an adjective, a determiner, a pronoun or a numeral, has fewest features more
    /// and lacks no gender or number of the analysis (`lo` in the dative is `le`, not `se`), then a
    /// variant only for a variant, unless a main form of such a word is closer in spelling, then a
    /// form of the tag of the analysis, then the first in the paradigm; of the forms with equal
    /// features, the closest in spelling to the analysis if it has such forms too, as `hablase` and
    /// `hablara`. An infinitive and a gerund asked for features they have not become finite forms:
    /// `hablar` with `Tense=Past` is `hablé`. A form of such a part of speech without a gender or a
    /// number takes any, though a form that has it goes first: `grande` with `Gender=Fem` is
    /// `grande`. A value of a form may list several (`Case=Acc,Nom`): any of them matches. A verb
    /// with clitics inflects as its verb, without clitics, an abbreviation read by its word without
    /// the period gives one of its `forms` (`pág.` in the plural is `págs.`, as `página` it is
    /// `páginas`); an analysis of a rule gives itself if it has the features or, as a nominal,
    /// lacks the gender or number
    pub fn inflect(&self, analysis: &Analysis, feats: &[(&str, &str)]) -> Option<Analysis> {
        if analysis.entry.is_none() {
            let tag = self.ud.get(analysis.ud)?;
            let nominal = NOMINAL.contains(&tag.pos());
            return (feats.iter())
                .all(|&(name, value)| {
                    has(tag.feat(name), value)
                        || (nominal
                            && matches!(name, "Gender" | "Number")
                            && tag.feat(name).is_none())
                })
                .then(|| Analysis {
                    prob: 1.0,
                    ..analysis.clone()
                });
        }
        let lexeme = self.lexeme_of(analysis)?;
        let own_form = usize::from(analysis.entry?.form);
        // A form of the extra source and a main one with the same features are one cell
        let cell = |form: usize| lexeme.cells[form] & !EXTRA;
        let own = *lexeme.cells.get(own_form)? & !EXTRA;
        let tag = self.ud.get(analysis.ud)?;
        let dotted = self.dotted(analysis, &lexeme);
        // Names and values as numbers of the strings of the tags, compared as numbers; a name
        // without a number is in no tag
        let feats: Vec<(Option<u16>, Value)> = (feats.iter())
            .map(|&(name, text)| (self.ud.number(name), self.value(text)))
            .collect();
        let mut wanted: Vec<(Option<u16>, Value)> = (tag.feat_pairs())
            .map(|(name, number)| {
                let text = tag.text(number);
                (
                    Some(name),
                    Value {
                        number: Some(number),
                        text,
                    },
                )
            })
            .collect();
        let mut want = |name, value| match wanted.iter_mut().find(|(known, _)| *known == name) {
            Some(feat) => feat.1 = value,
            None => wanted.push((name, value)),
        };
        let verb_form = self.ud.number("VerbForm");
        if matches!(tag.feat("VerbForm"), Some("Inf" | "Ger"))
            && feats.iter().all(|&(name, _)| name != verb_form)
            && feats
                .iter()
                .any(|&(name, value)| !has_value(tag, name, value))
        {
            want(verb_form, self.value("Fin"));
        }
        for &(name, value) in &feats {
            want(name, value);
        }
        // Of the forms of one tag the closest in spelling to the analysis, if its own tag has
        // several: `hablase` with `Person=3` is `hablase`, `elegido` with `Gender=Fem` is
        // `elegida`, not `electa`; of equally close ones the analysis itself: `paga` stays `paga`,
        // not `pagada`, and `ha` stays `ha`, not `hay`
        let several = (0..lexeme.cells.len())
            .filter(|&form| cell(form) == own)
            .count()
            > 1;
        let own_word = lexeme.spell(&self.suffixes, own_form)?;
        // A clitic gives a clitic: `le` in the accusative is `lo`, not `él`
        let own_clitic = clitics::is_clitic(&own_word);
        let other_word = |form: usize| {
            own_clitic
                && !(lexeme.spell(&self.suffixes, form))
                    .is_some_and(|word| clitics::is_clitic(&word))
        };
        let common_prefix = |form: usize| {
            let word = lexeme.spell(&self.suffixes, form).unwrap_or_default();
            let common = |same: fn(char, char) -> bool| {
                (own_word.chars().zip(word.chars()))
                    .take_while(|&(a, b)| same(a, b))
                    .count()
            };
            let plain = common(|a, b| clitics::without_acute(a) == clitics::without_acute(b));
            (plain, common(|a, b| a == b))
        };
        let closeness = |form: usize| if several { common_prefix(form) } else { (0, 0) };
        // Forms of one tag are one group in the place of its first form
        let group = |form: usize| {
            (0..lexeme.cells.len())
                .position(|other| cell(other) == cell(form))
                .unwrap_or(form)
        };
        let own_tag = tag;
        let either = |name: Option<u16>| name.is_some() && self.gender_number.contains(&name);
        let lacks = |tag: UdTag<'_>, name: Option<u16>| {
            name.and_then(|name| tag.feat_value(name)).is_none()
        };
        let own_word = self.is_own_analysis(analysis);
        let candidates = (0..lexeme.cells.len())
            .filter(|&form| self.takes_form(&lexeme, form, own_word))
            .filter_map(|form| {
                let number = (lexeme.cells[form] & UD_BITS) as u16;
                // A form with the period of the abbreviation has its `Abbr`
                let number = match dotted(form) {
                    true => self.abbreviated_tag(number),
                    false => number,
                };
                let tag = self.ud.get(number)?;
                let nominal = self
                    .nominal
                    .get(usize::from(number))
                    .copied()
                    .unwrap_or(false);
                let fits = feats.iter().all(|&(name, value)| {
                    has_value(tag, name, value) || (nominal && either(name) && lacks(tag, name))
                });
                if !fits {
                    return None;
                }
                // A form with another value of a kept feature is worse than one without it
                // (`chulitos` in the singular is `chulito`, not `chulita`); of equally fitting
                // forms the one with the gender and number that the analysis has goes first:
                // `lo` in the dative is `le`, not `se`, while `ustedes` in the feminine stays
                // `ustedes`
                let (mut contradicted, mut missed, mut absent) = (0, 0, 0);
                for &(name, value) in &wanted {
                    match name.and_then(|name| tag.feat_value(name)) {
                        Some(_) if has_value(tag, name, value) => {}
                        // A value of several parts shares one: `Acc` of `Acc,Nom`
                        Some(known) if shares_part(tag.text(known), value.text) => missed += 1,
                        Some(_) => {
                            contradicted += 1;
                            missed += 1;
                        }
                        None => {
                            missed += 1;
                            if nominal && either(name) && !lacks(own_tag, name) {
                                absent += 1;
                            }
                        }
                    }
                }
                // A pronoun with a feature more is another word: `vos` is not `usted`
                let extra = (tag.feat_names())
                    .filter(|&name| nominal && !either(Some(name)))
                    .filter(|&name| wanted.iter().all(|&(known, _)| known != Some(name)))
                    .count();
                let key = (
                    missed,
                    contradicted,
                    other_word(form),
                    extra,
                    absent,
                    variety(cell(form), own),
                    cell(form) != own,
                    group(form),
                    Reverse(closeness(form)),
                    form != own_form,
                    form,
                );
                Some((key, form))
            });
        // The best form and the best main form for a variant
        let (mut best, mut other) = (None, None);
        for candidate in candidates {
            if candidate.0.5 == MAIN_FORM && other.is_none_or(|known| candidate < known) {
                other = Some(candidate);
            }
            if best.is_none_or(|known| candidate < known) {
                best = Some(candidate);
            }
        }
        let (key, mut best) = best?;
        // A nominal variant takes a main form closer in spelling than its variants: `buen` in the
        // plural is `buenos`, not the older `bones`; a verb keeps its variety: `sigás` gives `seguí`
        if let Some((main_key, main)) = other
            && own & VARIANT != 0
            && NOMINAL.contains(&tag.pos())
            && key.5 == SAME_KIND
            && (main_key.0, main_key.1, main_key.2, main_key.3, main_key.4)
                == (key.0, key.1, key.2, key.3, key.4)
            && common_prefix(main) > common_prefix(best)
        {
            best = main;
        }
        let form = self.form(&lexeme, best, analysis.forms_source())?;
        Some(self.with_period(with_lemma(form, &analysis.lemma), dotted(best)))
    }

    /// A value of a feature with the number of its string
    fn value<'t>(&self, text: &'t str) -> Value<'t> {
        Value {
            number: self.ud.number(text),
            text,
        }
    }

    /// Lexeme of an analysis: of its verb for a verb with clitics, of the word without the period
    /// for a form with the period of an abbreviation read without it (`págs.`)
    fn lexeme_of<'a>(&'a self, analysis: &'a Analysis) -> Option<Lexeme<'a>> {
        let word = match analysis.source {
            Source::Clitics => analysis.words.first()?,
            Source::Guess if !analysis.words.is_empty() => &analysis.words[0],
            _ => &analysis.word,
        };
        let word = match self.read_short(analysis) {
            true => word.strip_suffix('.').unwrap_or(word),
            false => word,
        };
        self.lexeme(analysis.entry?, word)
    }

    /// Lexeme of the word form `word`, the form `entry` of a table
    fn lexeme<'a>(&'a self, entry: Entry, word: &'a str) -> Option<Lexeme<'a>> {
        let start = *self.table_offsets.get(usize::from(entry.table))? as usize;
        let tables = self.tables();
        let paradigm = self.paradigm(*tables.get(start)?)?;
        let cells = tables.get(start + 1..start + 1 + paradigm.len())?;
        let suffix = self
            .suffixes
            .get(*paradigm.get(usize::from(entry.form))? as usize)?;
        Some(Lexeme {
            table: entry.table,
            stem: word.strip_suffix(suffix)?,
            paradigm,
            cells,
        })
    }

    /// Analysis of a form of a lexeme
    fn form(&self, lexeme: &Lexeme, form: usize, source: Source) -> Option<Analysis> {
        let word = lexeme.spell(&self.suffixes, form)?;
        let lemma = lexeme.spell(&self.suffixes, 0)?;
        let words = match clitics::contraction(&word) {
            Some(words) if words[0] == lemma => words.iter().map(|&word| word.to_owned()).collect(),
            _ => Vec::new(),
        };
        Some(Analysis {
            word,
            lemma,
            ud: lexeme.ud(form)?,
            prob: 1.0,
            source,
            entry: Some(Entry {
                table: lexeme.table,
                form: form as u16,
            }),
            words,
        })
    }

    fn paradigm(&self, number: u32) -> Option<&[u32]> {
        let offsets = self.paradigm_offsets();
        let at = number as usize;
        let (start, end) = (*offsets.get(at)? as usize, *offsets.get(at + 1)? as usize);
        self.paradigms().get(start..end)
    }

    fn numbers<T: bytemuck::Pod>(&self, range: &Range<usize>) -> &[T] {
        format::numbers(&self.storage.bytes()[range.clone()])
    }

    fn paradigm_offsets(&self) -> &[u32] {
        self.numbers(&self.layout.paradigm_offsets)
    }

    fn paradigms(&self) -> &[u32] {
        self.numbers(&self.layout.paradigms)
    }

    fn tables(&self) -> &[u32] {
        self.numbers(&self.layout.tables)
    }

    fn records(&self) -> &[u32] {
        self.numbers(&self.layout.records)
    }

    fn variants(&self) -> &[u32] {
        self.numbers(&self.layout.variants)
    }

    fn guess_records(&self) -> &[u32] {
        self.numbers(&self.layout.guess_records)
    }

    /// How often texts have every UD tag, plus one, by the number of the tag
    #[doc(hidden)]
    pub fn tag_weights(&self) -> &[u32] {
        self.numbers(&self.layout.tag_weights)
    }

    /// Paradigms refer only to existing suffixes
    fn check_paradigms(&self) -> Result<(), Error> {
        let (offsets, paradigms) = (self.paradigm_offsets(), self.paradigms());
        let invalid = |msg: &str| Err(Error::Format(msg.into()));
        if offsets.first() != Some(&0)
            || offsets.last().map(|&end| end as usize) != Some(paradigms.len())
        {
            return invalid("the bounds of paradigms do not match the table of paradigms");
        }
        if offsets.windows(2).any(|bounds| bounds[1] <= bounds[0]) {
            return invalid("a paradigm of a wrong length");
        }
        if paradigms
            .iter()
            .any(|&suffix| suffix as usize >= self.suffixes.len())
        {
            return invalid("a paradigm refers outside the table of suffixes");
        }
        Ok(())
    }

    /// Inflection tables refer to existing paradigms, forms and UD tags; returns the starts of the tables
    fn check_tables(&self) -> Result<Vec<u32>, Error> {
        let invalid = |msg: &str| Err(Error::Format(msg.into()));
        let (tables, offsets) = (self.tables(), self.paradigm_offsets());
        let mut starts = Vec::new();
        let mut start = 0;
        while start < tables.len() {
            if starts.len() > usize::from(u16::MAX) {
                return invalid("more than 65 536 inflection tables");
            }
            let paradigm = tables[start] as usize;
            let Some(&[begin, end]) = paradigm
                .checked_add(2)
                .and_then(|stop| offsets.get(paradigm..stop))
            else {
                return invalid("a table refers to a missing paradigm");
            };
            let count = (end - begin) as usize;
            let Some(cells) = tables.get(start + 1..start + 1 + count) else {
                return invalid("an inflection table is truncated");
            };
            // A spoken spelling keeps the place of its form in the upper bits; an old form is a
            // variant
            let flags = |cell: u32| match cell & SPOKEN {
                0 if cell & (OLD | VARIANT) == OLD => OLD,
                0 => cell & !(UD_BITS | VARIANT | LEMMA_ONLY | OLD | EXTRA),
                _ => cell & !(UD_BITS | VARIANT | SPOKEN) & ((1 << SPOKEN_FORM_SHIFT) - 1),
            };
            if cells
                .iter()
                .any(|&cell| flags(cell) != 0 || (cell & UD_BITS) as usize >= self.ud.len())
            {
                return invalid("a table refers to a missing UD tag or has unknown flags");
            }
            if (cells.iter())
                .any(|&cell| cell & SPOKEN != 0 && standard_form(cells, cell).is_none())
            {
                return invalid("a spoken spelling refers to no form of its features");
            }
            starts.push(start as u32);
            start += 1 + count;
        }
        Ok(starts)
    }

    /// The flags and UD tags of the forms of every table: tables and paradigms are checked already
    fn table_forms(&self) -> Vec<&[u32]> {
        let (tables, offsets) = (self.tables(), self.paradigm_offsets());
        (self.table_offsets.iter())
            .map(|&start| {
                let start = start as usize;
                let paradigm = tables[start] as usize;
                let count = (offsets[paradigm + 1] - offsets[paradigm]) as usize;
                &tables[start + 1..start + 1 + count]
            })
            .collect()
    }

    /// Lists of analyses exactly cover their section, are not longer than `MAX_LIST`, their tables
    /// and forms exist and are word forms, not only lemmas, and their probabilities are no more
    /// than one
    fn check_records(&self, table_forms: &[&[u32]]) -> Result<(), Error> {
        let lists = self.records();
        let invalid = |msg: &str| Err(Error::Format(msg.into()));
        let mut start = 0;
        while start < lists.len() {
            let head = lists[start];
            let count = (head & !LIST_FLAGS) as usize;
            if count > MAX_LIST {
                return invalid("a list is longer than 255 items");
            }
            let items_end = start + 1 + count;
            let end = items_end
                + if head & HAS_PROBABILITIES != 0 {
                    count
                } else {
                    0
                };
            let (Some(items), Some(probabilities)) =
                (lists.get(start + 1..items_end), lists.get(items_end..end))
            else {
                return invalid("a list is truncated");
            };
            if probabilities.iter().any(|&value| value > PROBABILITY_SCALE) {
                return invalid("a probability is greater than one");
            }
            let exists = |&record: &u32| {
                table_forms
                    .get((record >> 16) as usize)
                    .and_then(|cells| cells.get((record & 0xFFFF) as usize))
                    .is_some_and(|&cell| cell & LEMMA_ONLY == 0)
            };
            if !items.iter().all(exists) {
                return invalid("a list refers to a missing table or form or to a lemma");
            }
            start = end;
        }
        Ok(())
    }

    /// Number of word forms over the keys of the automaton: the keys with several spellings in the
    /// section `variants`; lengths, references to the lists of analyses and weights are checked
    fn check_variants(&self) -> Result<usize, Error> {
        let invalid = |msg: &str| Err(Error::Format(msg.into()));
        let records = self.records().len();
        let mut extra = 0;
        let mut rest = self.variants();
        while !rest.is_empty() {
            let Some((variants, after)) = spelling_list(rest) else {
                return invalid("a list of spellings is truncated");
            };
            if variants.len() == 0
                || variants.len() > MAX_SPELLINGS
                || variants
                    .iter()
                    .any(|(_, offset, weight)| offset as usize >= records || weight == 0)
            {
                return invalid("a wrong list of spellings");
            }
            extra += variants.len() - 1;
            rest = after;
        }
        Ok(extra)
    }

    /// Lists of forms for guessing exactly cover their section, are not longer than `MAX_LIST` and
    /// refer to word forms of existing tables with numbers above zero. An ending of the automaton
    /// that refers inside a list gives forms that the guessing checks as it reads them
    fn check_guesses(&self, table_forms: &[&[u32]]) -> Result<(), Error> {
        let invalid = |msg: &str| Err(Error::Format(msg.into()));
        let lists = self.guess_records();
        let mut start = 0;
        while start < lists.len() {
            let Some(list) = guess_list(lists, start as u64) else {
                return invalid("a list of guesses is truncated");
            };
            let fits = |&[record, count]: &[u32; 2]| {
                count > 0
                    && (table_forms.get((record >> 16) as usize))
                        .and_then(|cells| cells.get((record & 0xFFFF) as usize))
                        .is_some_and(|&cell| cell & LEMMA_ONLY == 0)
            };
            if list.is_empty() || list.len() > MAX_LIST || !list.iter().all(fits) {
                return invalid("a wrong list of guesses");
            }
            start += 1 + 2 * list.len();
        }
        Ok(())
    }
}

/// List of forms for guessing from the place `offset` of the section: `(table << 16) | form` and
/// the number of word forms of each
fn guess_list(lists: &[u32], offset: u64) -> Option<&[[u32; 2]]> {
    let start = usize::try_from(offset).ok()?;
    let count = *lists.get(start)? as usize;
    let list = lists.get(start + 1..)?.get(..2 * count)?;
    Some(list.as_chunks::<2>().0)
}

/// Forms of an inflection table with the stem of a word form
struct Lexeme<'a> {
    table: u16,
    stem: &'a str,
    /// Numbers of the suffixes of the forms
    paradigm: &'a [u32],
    /// Flags and UD tags of the forms
    cells: &'a [u32],
}

impl Lexeme<'_> {
    fn spell(&self, suffixes: &Strings, form: usize) -> Option<String> {
        let suffix = suffixes.get(*self.paradigm.get(form)? as usize)?;
        let mut word = String::with_capacity(self.stem.len() + suffix.len());
        word.push_str(self.stem);
        word.push_str(suffix);
        Some(word)
    }

    fn ud(&self, form: usize) -> Option<u16> {
        Some((*self.cells.get(form)? & UD_BITS) as u16)
    }
}

/// The lemma of a name of the dictionary for a token: the token if it is the lemma in another case
/// (`PSOE`, `EE.UU.`), otherwise the lemma with a capital letter (`Madrid`)
fn name_lemma(token: &str, lemma: &str) -> String {
    if token.chars().any(char::is_uppercase) && lower_eq(token, lemma) {
        return token.to_owned();
    }
    let mut chars = lemma.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// Kinds of a form of a table for inflection from another one: of the same kind, a main form, a
/// form of another kind
const SAME_KIND: u8 = 0;
const MAIN_FORM: u8 = 1;
const OTHER_KIND: u8 = 2;

/// Kind of the form `cell` for inflection from the form `own`: a variant of the standard language
/// (`hablás`) and an old form (`trujo`) give forms of their kind, then main ones
fn variety(cell: u32, own: u32) -> u8 {
    let kind = |cell: u32| cell & (VARIANT | OLD);
    if kind(cell) == kind(own) {
        SAME_KIND
    } else if kind(cell) == 0 {
        MAIN_FORM
    } else {
        OTHER_KIND
    }
}

/// The form of a table that the spoken spelling of the cell `cell` stands for: the place it keeps,
/// if that form has its tag
fn standard_form(cells: &[u32], cell: u32) -> Option<usize> {
    let at = (cell >> SPOKEN_FORM_SHIFT) as usize;
    cells
        .get(at)
        .filter(|&&other| other & UD_BITS == cell & UD_BITS && other & (LEMMA_ONLY | SPOKEN) == 0)
        .map(|_| at)
}

/// Whether a token in lower case is `lower`
fn lower_eq(token: &str, lower: &str) -> bool {
    token.chars().flat_map(char::to_lowercase).eq(lower.chars())
}

/// A form with the lemma of the analysis it comes from, which may be the lemma of the table in
/// another case: the forms of `Madrid` have the lemma `Madrid`
fn with_lemma(mut form: Analysis, lemma: &str) -> Analysis {
    if form.lemma != lemma && form.lemma == lemma.to_lowercase() {
        form.lemma = lemma.to_owned();
    }
    form
}

/// Whether a value of a feature is `wanted` or lists it: `Acc,Nom` has `Acc`
fn has(value: Option<&str>, wanted: &str) -> bool {
    value.is_some_and(|value| value == wanted || value.split(',').any(|part| part == wanted))
}

/// A value of a feature: the number of its string in the strings of the tags, if it has one
#[derive(Clone, Copy)]
struct Value<'a> {
    number: Option<u16>,
    text: &'a str,
}

/// Whether a tag has the value of the feature whose name has the number `name`, as `has`: the
/// numbers of equal strings are equal
fn has_value(tag: UdTag<'_>, name: Option<u16>, value: Value) -> bool {
    let Some(known) = name.and_then(|name| tag.feat_value(name)) else {
        return false;
    };
    Some(known) == value.number || {
        let text = tag.text(known);
        text.contains(',') && text.split(',').any(|part| part == value.text)
    }
}

/// Whether two values of a feature share a part: `Acc` and `Acc,Nom`
fn shares_part(value: &str, other: &str) -> bool {
    (value.split(',')).any(|part| other.split(',').any(|known| known == part))
}

/// Analyses of a token by the analyses of its host and its clitics
fn with_clitics(token: &str, split: &clitics::Split, hosts: Vec<Analysis>) -> Vec<Analysis> {
    with_host_source(token, split, hosts, Source::Clitics)
}

/// Analyses of a token by the analyses of its host and its clitics, with their source
fn with_host_source(
    token: &str,
    split: &clitics::Split,
    hosts: Vec<Analysis>,
    source: Source,
) -> Vec<Analysis> {
    let total: f64 = hosts.iter().map(|analysis| analysis.prob).sum();
    hosts
        .into_iter()
        .map(|host| {
            let mut words = Vec::with_capacity(1 + split.clitics.len());
            words.push(host.word);
            words.extend(split.clitics.iter().map(|&clitic| clitic.to_owned()));
            Analysis {
                word: token.to_owned(),
                lemma: host.lemma,
                ud: host.ud,
                prob: host.prob / total,
                source,
                entry: host.entry,
                words,
            }
        })
        .collect()
}

/// List of analyses from the place `offset` of the section: the analyses and their probabilities,
/// empty if the list has none
fn analyses_at(lists: &[u32], offset: u32) -> Option<(&[u32], &[u32])> {
    let start = offset as usize + 1;
    let head = *lists.get(start - 1)?;
    let count = (head & !LIST_FLAGS) as usize;
    if count > MAX_LIST {
        return None;
    }
    let (records, rest) = lists.get(start..)?.split_at_checked(count)?;
    let probabilities = if head & HAS_PROBABILITIES != 0 {
        rest.get(..count)?
    } else {
        &[]
    };
    Some((records, probabilities))
}

/// List of spellings "length, four numbers of each" at the start of `lists` and the rest after it
fn spelling_list(lists: &[u32]) -> Option<(SpellingList<'_>, &[u32])> {
    let (&count, rest) = lists.split_first()?;
    let wide = count & WIDE_SPELLINGS != 0;
    let count = usize::try_from(count & !WIDE_SPELLINGS)
        .ok()
        .filter(|&count| count <= MAX_LIST)?;
    let (numbers, rest) = rest.split_at_checked(if wide { 4 } else { 2 } * count)?;
    Some((SpellingList { numbers, wide }, rest))
}

/// Places of the fields of the lines of the section of diminutives: lines of a lemma, a part of
/// speech and a word, ordered by lemma and part of speech, each ending with a line break
fn diminutive_fields(text: &str) -> Result<Arc<[[u32; 4]]>, Error> {
    let wrong = || Error::Format("wrong section of diminutives".into());
    if !text.is_empty() && !text.ends_with('\n') {
        return Err(wrong());
    }
    let mut lines = Vec::new();
    let mut previous: Option<(&str, &str)> = None;
    let mut start = 0;
    for line in text.split_terminator('\n') {
        let mut fields = line.split('\t');
        let (Some(lemma), Some(pos), Some(base), None) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            return Err(wrong());
        };
        if [lemma, pos, base].iter().any(|field| field.is_empty())
            || previous.is_some_and(|previous| previous >= (lemma, pos))
        {
            return Err(wrong());
        }
        previous = Some((lemma, pos));
        // The section is part of a file below 2 GiB
        let at = |offset: usize| (start + offset) as u32;
        let pos_at = lemma.len() + 1;
        let base_at = pos_at + pos.len() + 1;
        lines.push([at(0), at(pos_at), at(base_at), at(line.len())]);
        start += line.len() + 1;
    }
    Ok(lines.into())
}

/// Places of the fields of the lines of the section of verbs: lines of a lemma and a count, in the
/// order of lemmas, each ending with a line break
fn verb_fields(text: &str) -> Result<Arc<[[u32; 3]]>, Error> {
    let wrong = || Error::Format("wrong section of verbs".into());
    if !text.is_empty() && !text.ends_with('\n') {
        return Err(wrong());
    }
    let mut lines = Vec::new();
    let mut previous: Option<&str> = None;
    let mut start = 0;
    for line in text.split_terminator('\n') {
        let Some((lemma, count)) = line.split_once('\t') else {
            return Err(wrong());
        };
        if lemma.is_empty()
            || count.parse::<u32>().is_err()
            || previous.is_some_and(|previous| previous >= lemma)
        {
            return Err(wrong());
        }
        previous = Some(lemma);
        // The section is part of a file below 2 GiB
        let at = |offset: usize| (start + offset) as u32;
        lines.push([at(0), at(lemma.len() + 1), at(line.len())]);
        start += line.len() + 1;
    }
    Ok(lines.into())
}

/// Automaton of a section of a dictionary. A damaged automaton loads without errors but panics when
/// walked; the checksum of the file catches damage, and the address of the root is checked here:
/// `Fst::new` checks it only for an empty automaton
fn automaton(storage: &Arc<Storage>, range: &Range<usize>) -> Result<Map<Slice>, Error> {
    let slice = Slice {
        storage: Arc::clone(storage),
        range: range.clone(),
    };
    let map = Map::new(slice).map_err(|err| Error::Format(err.to_string()))?;
    // The root is written last and is followed by 20 bytes: the number of keys, the address of the
    // root and a checksum
    let bytes = map.as_fst().as_bytes();
    let end = bytes.len() - 4;
    let root = u64::from_le_bytes(bytes[end - 8..end].try_into().unwrap_or_default());
    let empty = root == 0 && bytes.len() == 36;
    if !empty && root.checked_add(21) != Some(bytes.len() as u64) {
        return Err(Error::Format(
            "wrong address of the root of the automaton".into(),
        ));
    }
    Ok(map)
}

/// Reads every node of an automaton reachable from its root as `Map::get` reads it: its transitions,
/// the lookup of every byte it has and of one it has not (and of all 256 bytes in a node with an
/// index of bytes) and its final output. `false` if a lookup does not find a transition of the node,
/// a transition leads to a node written after its own, as no automaton of fst does, or the outputs
/// along a path overflow
fn walk(fst: &fst::raw::Fst<Slice>) -> bool {
    // fst indexes the bytes of a node with more transitions
    const INDEXED: usize = 32;
    let mut seen = vec![0u64; fst.as_bytes().len() / 64 + 1];
    let mut nodes = Vec::new();
    let mut stack = vec![fst.root().addr()];
    while let Some(addr) = stack.pop() {
        let Some(word) = seen.get_mut(addr / 64) else {
            return false;
        };
        if *word & (1 << (addr % 64)) != 0 {
            continue;
        }
        *word |= 1 << (addr % 64);
        nodes.push(addr);
        let node = fst.node(addr);
        let mut inputs = [false; 256];
        for i in 0..node.len() {
            let transition = node.transition(i);
            inputs[usize::from(transition.inp)] = true;
            if transition.addr >= addr || node.find_input(transition.inp) != Some(i) {
                return false;
            }
            stack.push(transition.addr);
        }
        // The values are kept: a lookup that the optimizer leaves out would not panic
        if node.len() > INDEXED {
            for byte in 0..=u8::MAX {
                std::hint::black_box(node.find_input(byte));
            }
        } else if let Some(absent) = (0..=u8::MAX).find(|&byte| !inputs[usize::from(byte)]) {
            std::hint::black_box(node.find_input(absent));
        }
    }
    // The largest output from every node to the end of a key and the number of keys after it,
    // from the nodes written first: the number of keys in the footer is not checked by fst
    nodes.sort_unstable();
    let mut largest = vec![0u64; nodes.len()];
    let mut keys = vec![0u64; nodes.len()];
    for (index, &addr) in nodes.iter().enumerate() {
        let node = fst.node(addr);
        let (mut most, mut count) = match node.is_final() {
            true => (node.final_output().value(), 1u64),
            false => (0, 0),
        };
        for transition in node.transitions() {
            let Ok(next) = nodes.binary_search(&transition.addr) else {
                return false;
            };
            match transition.out.value().checked_add(largest[next]) {
                Some(total) => most = most.max(total),
                None => return false,
            }
            match count.checked_add(keys[next]) {
                Some(total) => count = total,
                None => return false,
            }
        }
        largest[index] = most;
        keys[index] = count;
    }
    (nodes.binary_search(&fst.root().addr())).is_ok_and(|root| keys[root] == fst.len() as u64)
}

/// Length of a part of a sentence in `Dictionary::analyze_sentence`: the model analyzes a long
/// sentence by parts, so its memory does not grow with the input
pub const SENTENCE_CHUNK: usize = 256;

/// Pieces of a sentence of `len` tokens that the rules after the model see at a time in every
/// analysis in context, by [`sentence_parts`] of 8192 tokens, and whether a piece starts the
/// sentence
#[doc(hidden)]
pub fn sentence_pieces(len: usize) -> impl Iterator<Item = (Range<usize>, bool)> {
    sentence_parts(len, SENTENCE_PIECE).map(|range| {
        let start = range.start == 0;
        (range, start)
    })
}

/// Parts of a sentence of `len` tokens of `size` tokens each, except a tail of one token: without
/// neighbors the model chooses worse, so the last two parts are of `size - 1` and 2 tokens. The
/// parts of every piece by `sentence_parts` of a multiple of `SENTENCE_CHUNK` are those of the
/// whole sentence
#[doc(hidden)]
pub fn sentence_parts(len: usize, size: usize) -> impl Iterator<Item = Range<usize>> {
    debug_assert!(size > 2);
    let count = len.div_ceil(size);
    let last = (count.max(1) - 1) * size;
    let bound = move |at: usize| at - usize::from(at == last && len > 1 && len % size == 1);
    (0..count).map(move |part| bound(part * size)..bound(((part + 1) * size).min(len)))
}

/// The spelling of the dictionary that a token stands for: the one word of all its analyses but
/// those of the rules, if it is spelled otherwise (`fué` is `fue`, `trabajao` is `trabajado`). A
/// capital letter keeps the spelling of a name (`Ramon`, `Joe`) unless it starts the sentence and
/// is a name less likely than a word (`Fué` is `Fue`, `Angel` stays); a token with a period, as an
/// abbreviation, keeps its own
fn standard_word(token: &str, analyses: &[Analysis], opening: bool) -> Option<String> {
    let mut words = (analyses.iter())
        .filter(|analysis| analysis.source != Source::Rule)
        .map(|analysis| analysis.word.as_str());
    let word = words.next()?;
    if token.contains('.') || words.any(|other| other != word) || lower_eq(token, word) {
        return None;
    }
    let mut letters = token.chars().filter(|c| c.is_alphabetic());
    let first = letters.next()?.is_uppercase();
    if letters.any(char::is_uppercase) {
        return None;
    }
    if !first {
        return Some(word.to_owned());
    }
    if !opening || analyses.first()?.source == Source::Rule {
        return None;
    }
    let mut chars = word.chars();
    let initial = chars.next()?;
    Some(initial.to_uppercase().chain(chars).collect())
}

/// A part of speech and features in CoNLL-U order
type OwnedTag = (String, Vec<(String, String)>);

/// The number of the twin of every tag of `ud` by `twin`, added when missing; a tag without one, a
/// tag with labels and one the full table has no room for stay themselves
fn twin_tags(
    ud: &mut UdTags,
    twin: impl Fn(&str, &[(String, String)]) -> Option<OwnedTag>,
) -> Vec<u16> {
    let twins: Vec<(usize, OwnedTag)> = (ud.iter().enumerate())
        .filter(|(_, tag)| tag.labels().len() == 0)
        .filter_map(|(number, tag)| {
            let feats: Vec<(String, String)> = (tag.feats())
                .map(|(name, value)| (name.to_owned(), value.to_owned()))
                .collect();
            Some((number, twin(tag.pos(), &feats)?))
        })
        .collect();
    let mut numbers: Vec<u16> = (0..ud.len()).map(|number| number as u16).collect();
    for (number, (pos, feats)) in twins {
        let feats: Vec<(&str, &str)> = (feats.iter())
            .map(|(name, value)| (name.as_str(), value.as_str()))
            .collect();
        if let Some(found) = ud.find_or_add(&pos, &feats) {
            numbers[number] = found;
        }
    }
    numbers
}

/// The tag with `Abbr=Yes` of every noun and symbol of `ud` without it
fn abbreviated_nouns(ud: &mut UdTags) -> Vec<u16> {
    twin_tags(ud, |pos, feats| {
        if !matches!(pos, "NOUN" | "SYM") || feats.iter().any(|(name, _)| name == "Abbr") {
            return None;
        }
        let mut feats = feats.to_vec();
        feats.push(("Abbr".to_owned(), "Yes".to_owned()));
        // In the order of CoNLL-U: by name without regard to case
        feats.sort_by_key(|(name, _)| name.to_lowercase());
        Some((pos.to_owned(), feats))
    })
}

/// The tag without `Abbr` of every tag of `ud` with it
fn plain_tags(ud: &mut UdTags) -> Vec<u16> {
    twin_tags(ud, |pos, feats| {
        let plain: Vec<(String, String)> = (feats.iter())
            .filter(|(name, _)| name != "Abbr")
            .cloned()
            .collect();
        (plain.len() < feats.len()).then(|| (pos.to_owned(), plain))
    })
}

/// Whether the words of a part of a sentence are in capitals: no lowercase letter that has a capital
/// (`ª` and `º` have none: `LA 2ª GUERRA`), and at least two words of two letters or more (`EL
/// MINISTRO HABLÓ`, not `ONU` or `A. B.`)
fn in_capitals<S: AsRef<str>>(words: &[S]) -> bool {
    let mut long = 0;
    for word in words {
        let word = word.as_ref();
        if word
            .chars()
            .any(|c| c.is_lowercase() && c.to_uppercase().next() != Some(c))
        {
            return false;
        }
        // ... and a Roman numeral of one letter: `CAPÍTULO I`
        long += usize::from(
            word.chars().filter(|c| c.is_alphabetic()).nth(1).is_some() || rules::roman(word),
        );
    }
    long >= 2
}

/// The word in capitals of a part in capitals as the model sees it: in lower case, or capitalized
/// when its first analysis of the dictionary is a name or it opens the sentence; a word without
/// one stays, a name by its capitals
fn lower_case_word(token: &str, analyses: &[Analysis], opening: bool) -> Option<String> {
    let known = analyses
        .iter()
        .find(|analysis| analysis.source != Source::Rule)?;
    let name = known.lemma.chars().next().is_some_and(char::is_uppercase);
    let mut chars = token.chars().flat_map(char::to_lowercase);
    let initial: String = match name || opening {
        true => chars.next()?.to_uppercase().collect(),
        false => String::new(),
    };
    Some(initial + &chars.collect::<String>())
}

/// A query in the terms of the dictionary: invisible characters are dropped, a combining mark
/// joins its letter (also the dotless `ı` that a PDF of LaTeX gives an accented `i`), a hyphen of
/// Unicode is the hyphen-minus and a ligature of a PDF its letters (`ﬁn` is `fin`). Tokens of a
/// text keep them
fn normalized(word: &str) -> Cow<'_, str> {
    if word.is_ascii()
        || !word.chars().any(|c| {
            is_invisible(c) || is_hyphen(c) || ligature(c).is_some() || combined(' ', c).is_some()
        })
    {
        return Cow::Borrowed(word);
    }
    let mut out = String::with_capacity(word.len());
    for c in word.chars() {
        if is_invisible(c) {
            continue;
        }
        if is_hyphen(c) {
            out.push('-');
            continue;
        }
        if let Some(letters) = ligature(c) {
            out.push_str(letters);
            continue;
        }
        match out.chars().next_back().and_then(|last| combined(last, c)) {
            Some(joined) => {
                out.pop();
                out.push(joined);
            }
            None => out.push(c),
        }
    }
    Cow::Owned(out)
}

/// The letters of a Latin ligature of Unicode, which text taken from a PDF often has
fn ligature(c: char) -> Option<&'static str> {
    match c {
        '\u{FB00}' => Some("ff"),
        '\u{FB01}' => Some("fi"),
        '\u{FB02}' => Some("fl"),
        '\u{FB03}' => Some("ffi"),
        '\u{FB04}' => Some("ffl"),
        '\u{FB05}' | '\u{FB06}' => Some("st"),
        _ => None,
    }
}

/// Soft hyphen, zero width characters, marks of the direction of text, invisible operators,
/// the combining grapheme joiner and the byte order mark
fn is_invisible(c: char) -> bool {
    matches!(
        c,
        '\u{AD}'
            | '\u{34F}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{2069}'
            | '\u{FEFF}'
    )
}

/// The hyphen and the non-breaking hyphen of Unicode
fn is_hyphen(c: char) -> bool {
    matches!(c, '\u{2010}' | '\u{2011}')
}

/// The letter of a base and a combining mark of Spanish; the base `' '` tells only the mark apart
fn combined(base: char, mark: char) -> Option<char> {
    let table: &[(char, char)] = match mark {
        '\u{301}' => &[
            ('a', 'á'),
            ('e', 'é'),
            ('i', 'í'),
            ('ı', 'í'),
            ('o', 'ó'),
            ('u', 'ú'),
            ('A', 'Á'),
            ('E', 'É'),
            ('I', 'Í'),
            ('O', 'Ó'),
            ('U', 'Ú'),
            (' ', ' '),
        ],
        '\u{303}' => &[('n', 'ñ'), ('N', 'Ñ'), (' ', ' ')],
        '\u{308}' => &[('u', 'ü'), ('U', 'Ü'), (' ', ' ')],
        _ => return None,
    };
    table
        .iter()
        .find(|&&(letter, _)| letter == base)
        .map(|&(_, joined)| joined)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::builder::Builder;
    use crate::format::tests::with_checksum;

    const FORMS: &[(&str, &str, &str, &str)] = &[
        ("casa", "NOUN", "casa", "Gender=Fem|Number=Sing"),
        ("casa", "NOUN", "casas", "Gender=Fem|Number=Plur"),
        (
            "casar",
            "VERB",
            "casas",
            "Mood=Ind|Number=Sing|Person=2|Tense=Pres|VerbForm=Fin",
        ),
        ("casar", "VERB", "casar", "VerbForm=Inf"),
        ("camión", "NOUN", "camión", "Gender=Masc|Number=Sing"),
        ("camión", "NOUN", "camiones", "Gender=Masc|Number=Plur"),
        ("público", "ADJ", "público", "Gender=Masc|Number=Sing"),
        (
            "publicar",
            "VERB",
            "publico",
            "Mood=Ind|Number=Sing|Person=1|Tense=Pres|VerbForm=Fin",
        ),
        (
            "publicar",
            "VERB",
            "publicó",
            "Mood=Ind|Number=Sing|Person=3|Tense=Past|VerbForm=Fin",
        ),
        ("más", "ADV", "más", ""),
        ("mas", "CCONJ", "mas", ""),
        ("pingüino", "NOUN", "pingüino", "Gender=Masc|Number=Sing"),
        (
            "averiguar",
            "VERB",
            "averigüé",
            "Mood=Ind|Number=Sing|Person=1|Tense=Past|VerbForm=Fin",
        ),
        ("ambigú", "NOUN", "ambigúes", "Gender=Masc|Number=Plur"),
        ("año", "NOUN", "año", "Gender=Masc|Number=Sing"),
        ("ano", "NOUN", "ano", "Gender=Masc|Number=Sing"),
        ("yo", "PRON", "me", "Person=1"),
        ("guión", "NOUN", "guiones", "Number=Plur"),
        (
            "ver",
            "VERB",
            "vi",
            "Mood=Ind|Number=Sing|Person=1|Tense=Past|VerbForm=Fin",
        ),
    ];

    fn ranked_dictionary() -> Dictionary {
        let mut builder = Builder::new();
        builder.meta("{}");
        for &(lemma, pos, form, feats) in FORMS {
            builder.add_form(lemma, pos, form, feats).unwrap();
        }
        builder
            .add_form("medicar", "VERB", "medicó", "Tense=Past")
            .unwrap();
        builder
            .add_form("médico", "NOUN", "médico", "Number=Sing")
            .unwrap();
        let casas = "Mood=Ind|Number=Sing|Person=2|Tense=Pres|VerbForm=Fin";
        builder
            .place("casar", "VERB", "casas", casas, 0, Some(0.75))
            .unwrap();
        let plural = "Gender=Fem|Number=Plur";
        builder
            .place("casa", "NOUN", "casas", plural, 1, Some(0.25))
            .unwrap();
        Dictionary::from_bytes(&builder.build().unwrap()).unwrap()
    }

    #[test]
    fn parts_of_sentences() {
        let parts = |len| sentence_parts(len, SENTENCE_CHUNK).collect::<Vec<_>>();
        assert!(parts(0).is_empty());
        assert_eq!(parts(1), vec![0..1]);
        assert_eq!(parts(256), vec![0..256]);
        assert_eq!(parts(257), [0..255, 255..257]);
        assert_eq!(parts(258), [0..256, 256..258]);
        assert_eq!(parts(513), [0..256, 256..511, 511..513]);
        // Pieces of a multiple of the part by the same rule give the parts of the whole
        for len in [257, 8191, 8193, 8449, 16385, 20000] {
            let pieces: Vec<Range<usize>> = sentence_parts(len, 32 * SENTENCE_CHUNK)
                .flat_map(|piece| {
                    sentence_parts(piece.len(), SENTENCE_CHUNK)
                        .map(move |part| piece.start + part.start..piece.start + part.end)
                })
                .collect();
            assert_eq!(pieces, parts(len), "{len}");
        }
    }

    #[test]
    fn the_model_sees_the_word_a_spelling_stands_for() {
        let of = |word: &str, source| {
            Analysis::new(word.into(), word.into(), 0, 0.5, source, None, Vec::new())
        };
        let fue = [of("fue", Source::Dictionary), of("fue", Source::Dictionary)];
        assert_eq!(standard_word("fué", &fue, false).as_deref(), Some("fue"));
        // A capital letter is a name's, unless the word opens the sentence and no rule goes first
        assert_eq!(standard_word("Fué", &fue, true).as_deref(), Some("Fue"));
        assert_eq!(standard_word("Fué", &fue, false), None);
        assert_eq!(standard_word("FUÉ", &fue, true), None);
        let name = [of("Ramon", Source::Rule), of("ramón", Source::Dictionary)];
        assert_eq!(standard_word("Ramon", &name, true), None);
        // Analyses of different words, a word as written and an abbreviation stay
        let tos = [
            of("tos", Source::Dictionary),
            of("todos", Source::Dictionary),
        ];
        assert_eq!(standard_word("tos", &tos, false), None);
        assert_eq!(standard_word("fue", &fue, false), None);
        assert_eq!(
            standard_word("kg.", &[of("kg", Source::Dictionary)], false),
            None
        );
    }

    #[test]
    fn places_order_the_analyses_and_keep_probabilities() {
        let analyses = ranked_dictionary().analyze("casas");
        let summary: Vec<_> = analyses
            .iter()
            .map(|a| (a.lemma.as_str(), a.prob))
            .collect();
        assert_eq!(summary, [("casar", 0.75), ("casa", 0.25)]);
    }

    #[test]
    fn a_list_without_probabilities_has_equal_shares() {
        let analyses = dictionary().analyze("casas");
        assert_eq!(analyses.len(), 2);
        assert!(analyses.iter().all(|analysis| analysis.prob == 0.5));
        assert_eq!(dictionary().analyze("camión")[0].prob, 1.0);
    }

    #[test]
    fn several_spellings_share_the_probability() {
        let analyses = ranked_dictionary().analyze("medico");
        let summary: Vec<_> = analyses.iter().map(|a| (a.word.as_str(), a.prob)).collect();
        assert_eq!(summary.len(), 2);
        assert!(summary.iter().all(|&(_, prob)| prob == 0.5));
    }

    fn clitic_dictionary() -> Dictionary {
        let mut builder = Builder::new();
        builder.meta("{}");
        let imperative = "Mood=Imp|Number=Sing|Person=2|VerbForm=Fin";
        builder.add_form("dar", "VERB", "da", imperative).unwrap();
        builder
            .add_form("dar", "VERB", "da", "Mood=Ind|Person=3")
            .unwrap();
        builder
            .add_form("dar", "VERB", "dar", "VerbForm=Inf")
            .unwrap();
        builder
            .add_form("ir", "VERB", "vamos", "Mood=Imp|Person=1")
            .unwrap();
        builder
            .add_form("cometer", "VERB", "comete", "Mood=Ind")
            .unwrap();
        builder
            .add_form("comer", "VERB", "come", imperative)
            .unwrap();
        for (form, person) in [("cuente", "3"), ("cuenten", "3")] {
            let feats = format!("Mood=Imp|Person={person}");
            builder.add_form("contar", "VERB", form, &feats).unwrap();
        }
        builder
            .add_form("sentar", "VERB", "sentad", "Mood=Imp|Person=2")
            .unwrap();
        builder.add_form("de", "ADP", "del", "").unwrap();
        builder.add_form("casa", "NOUN", "casa", "").unwrap();
        let past = "Mood=Ind|Number=Sing|Person=3|Tense=Past|VerbForm=Fin";
        builder.add_form("decir", "VERB", "dijo", past).unwrap();
        builder
            .add_form("sentar", "VERB", "sienta", imperative)
            .unwrap();
        let polite = "Mood=Imp|Number=Sing|Person=3|VerbForm=Fin";
        builder
            .add_form("sentir", "VERB", "sienta", polite)
            .unwrap();
        builder
            .add_form("ver", "VERB", "ver", "VerbForm=Inf")
            .unwrap();
        builder
            .add_form("verter", "VERB", "verté", imperative)
            .unwrap();
        builder.add_form("versar", "VERB", "verse", polite).unwrap();
        builder
            .add_form("alentar", "VERB", "aliente", polite)
            .unwrap();
        let plural = "Mood=Imp|Number=Plur|Person=3|VerbForm=Fin";
        builder.add_form("aliar", "VERB", "alíen", plural).unwrap();
        let vosotros = "Mood=Imp|Number=Plur|Person=2|VerbForm=Fin";
        (builder.add_form("distribuir", "VERB", "distribuid", vosotros)).unwrap();
        let participle = "Gender=Masc|Number=Plur|Tense=Past|VerbForm=Part";
        (builder.add_form("distribuir", "VERB", "distribuidos", participle)).unwrap();
        Dictionary::from_bytes(&builder.build().unwrap()).unwrap()
    }

    #[test]
    fn a_colloquial_spelling_has_the_analyses_of_the_standard_word() {
        let mut builder = Builder::new();
        builder.meta("{}");
        let participle = "Gender=Masc|Number=Sing|Tense=Past|VerbForm=Part";
        let forms = [
            ("trabajar", "VERB", "trabajado", participle),
            ("caer", "VERB", "caído", participle),
            ("perder", "VERB", "perdido", participle),
            (
                "perder",
                "VERB",
                "perdió",
                "Mood=Ind|Number=Sing|Person=3|Tense=Past|VerbForm=Fin",
            ),
            ("verdad", "NOUN", "verdad", "Gender=Fem|Number=Sing"),
            ("fuera", "ADV", "fuera", ""),
            ("huero", "ADJ", "huera", "Gender=Fem|Number=Sing"),
            ("huevo", "NOUN", "huevo", "Gender=Masc|Number=Sing"),
            (
                "sentar",
                "VERB",
                "sentad",
                "Mood=Imp|Number=Plur|Person=2|VerbForm=Fin",
            ),
            (
                "sentar",
                "VERB",
                "sentados",
                "Gender=Masc|Number=Plur|Tense=Past|VerbForm=Part",
            ),
            ("cacao", "NOUN", "cacao", "Gender=Masc|Number=Sing"),
        ];
        for (lemma, pos, form, feats) in forms {
            builder.add_form(lemma, pos, form, feats).unwrap();
        }
        let dictionary = Dictionary::from_bytes(&builder.build().unwrap()).unwrap();
        let first = |token: &str| {
            let analyses = dictionary.analyze(token);
            let analysis = analyses.first().unwrap();
            (
                analysis.word.clone(),
                analysis.lemma.clone(),
                analysis.source,
            )
        };
        let standard =
            |word: &str, lemma: &str| (word.to_owned(), lemma.to_owned(), Source::Dictionary);
        assert_eq!(first("trabajao"), standard("trabajado", "trabajar"));
        assert_eq!(first("verdá"), standard("verdad", "verdad"));
        assert_eq!(first("juevo"), standard("huevo", "huevo"));
        // The standard word gets its accents back
        assert_eq!(first("caío"), standard("caído", "caer"));
        // A participle goes before a word with other accents
        assert_eq!(first("perdío"), standard("perdido", "perder"));
        // The first rule with a word of the dictionary
        assert_eq!(first("juera"), standard("fuera", "fuera"));
        assert_eq!(dictionary.analyze("juera").len(), 1);
        // A word of the dictionary and a verb with clitics stay themselves
        assert_eq!(first("cacao"), standard("cacao", "cacao"));
        let sentaos = dictionary.analyze("sentaos");
        assert_eq!(sentaos[0].source, Source::Clitics);
        assert_eq!(sentaos[0].words, ["sentad", "os"]);
        // A word with a capital letter is a name
        assert_eq!(dictionary.analyze("Trabajao")[0].source, Source::Rule);
        assert!(
            !dictionary
                .analyze("ju")
                .iter()
                .any(|a| a.source == Source::Dictionary)
        );
    }

    #[test]
    fn a_spoken_spelling_is_its_standard_form() {
        let mut builder = Builder::new();
        builder.meta("{}");
        let (masc, fem) = ("Gender=Masc|Number=Sing", "Gender=Fem|Number=Sing");
        let forms = [
            ("bueno", "ADJ", "bueno", masc),
            ("bueno", "ADJ", "buena", fem),
            ("bueno", "ADJ", "güeno", masc),
            ("bueno", "ADJ", "güena", fem),
            ("tos", "NOUN", "tos", fem),
            ("todo", "PRON", "todos", "Number=Plur"),
            ("todo", "PRON", "tos", "Number=Plur"),
            // Two forms of one tag: the spelling stands for the second
            ("mucho", "ADV", "mucho", ""),
            ("mucho", "ADV", "muy", ""),
            ("mucho", "ADV", "mu", ""),
        ];
        for (lemma, pos, form, feats) in forms {
            builder.add_form(lemma, pos, form, feats).unwrap();
        }
        for (lemma, pos, form, feats, standard) in [
            ("bueno", "ADJ", "güeno", masc, "bueno"),
            ("bueno", "ADJ", "güena", fem, "buena"),
            ("todo", "PRON", "tos", "Number=Plur", "todos"),
            ("mucho", "ADV", "mu", "", "muy"),
        ] {
            builder
                .mark_spoken(lemma, pos, form, feats, standard)
                .unwrap();
        }
        let dictionary = Dictionary::from_bytes(&builder.build().unwrap()).unwrap();
        dictionary.verify().unwrap();
        let analysis = dictionary.analyze("güena").remove(0);
        assert_eq!(
            (analysis.word.as_str(), analysis.lemma.as_str()),
            ("buena", "bueno")
        );
        assert_eq!(analysis, dictionary.analyze("buena").remove(0));
        assert_eq!(dictionary.analyze("mu")[0].word, "muy");
        // The forms and inflection give no spoken spelling
        let forms: Vec<String> = (dictionary.forms(&analysis).into_iter())
            .map(|form| form.word)
            .collect();
        assert_eq!(forms, ["bueno", "buena"]);
        let masculine = dictionary
            .inflect(&analysis, &[("Gender", "Masc")])
            .unwrap();
        assert_eq!(masculine.word, "bueno");
        // A spelling of another word keeps its own analyses
        let words: Vec<(String, String)> = (dictionary.analyze("tos").into_iter())
            .map(|analysis| (analysis.word, analysis.lemma))
            .collect();
        assert_eq!(words.len(), 2);
        assert!(words.contains(&("tos".into(), "tos".into())));
        assert!(words.contains(&("todos".into(), "todo".into())));
        // A spelling with a capital letter is no restored name
        assert_eq!(dictionary.analyze("Güena")[0].word, "buena");
    }

    #[test]
    fn a_verb_with_clitics_is_its_host() {
        let dictionary = clitic_dictionary();
        let analyses = dictionary.analyze("dámelo");
        assert_eq!(analyses.len(), 1, "only the imperative takes clitics");
        let analysis = &analyses[0];
        assert_eq!(analysis.word, "dámelo");
        assert_eq!(analysis.lemma, "dar");
        assert_eq!(analysis.words, ["da", "me", "lo"]);
        assert_eq!(analysis.source, Source::Clitics);
        assert_eq!(analysis.prob, 1.0);
        assert_eq!(dictionary.analyze("darlo")[0].words, ["dar", "lo"]);
        assert_eq!(dictionary.analyze("vámonos")[0].words, ["vamos", "nos"]);
        assert_eq!(dictionary.analyze("cuéntenos")[0].words, ["cuente", "nos"]);
        assert_eq!(dictionary.analyze("sentaos")[0].words, ["sentad", "os"]);
        assert_eq!(dictionary.analyze("daros")[0].words, ["dar", "os"]);
        assert!(dictionary.is_known("dámelo"));
    }

    #[test]
    fn a_token_with_a_capital_that_splits_may_be_a_name() {
        let dictionary = clitic_dictionary();
        let sources = |word| {
            let analyses = dictionary.analyze(word);
            let total: f64 = analyses.iter().map(|analysis| analysis.prob).sum();
            assert!((total - 1.0).abs() < 1e-9, "{word}: {total}");
            (analyses.into_iter())
                .map(|analysis| (analysis.lemma, analysis.source))
                .collect::<Vec<_>>()
        };
        // An imperative without an accent is mostly a name (`Mandela`), an imperative with one
        // and an infinitive mostly a verb
        assert_eq!(
            sources("Dame"),
            [
                ("Dame".into(), Source::Rule),
                ("dar".into(), Source::Clitics)
            ]
        );
        for word in ["Dámelo", "Darlo"] {
            assert_eq!(
                sources(word),
                [("dar".into(), Source::Clitics), (word.into(), Source::Rule)]
            );
        }
        assert_eq!(dictionary.analyze("Díjole")[0].source, Source::Clitics);
        assert_eq!(dictionary.analyze("DÁMELO")[0].source, Source::Clitics);
    }

    #[test]
    fn a_finite_form_takes_clitics_with_its_accent() {
        let dictionary = clitic_dictionary();
        let analyses = dictionary.analyze("díjole");
        assert_eq!(analyses[0].lemma, "decir");
        assert_eq!(analyses[0].words, ["dijo", "le"]);
        assert_eq!(analyses[0].source, Source::Clitics);
        assert!(dictionary.is_known("díjole"));
        // Without the accent of the token it takes none
        assert!(dictionary.analyze_word("dijole", true).is_empty());
    }

    #[test]
    fn clitics_agree_with_the_person_of_the_imperative() {
        let dictionary = clitic_dictionary();
        let lemmas: Vec<String> = (dictionary.analyze("siéntate").into_iter())
            .map(|analysis| analysis.lemma)
            .collect();
        assert_eq!(lemmas, ["sentar"]);
        let lemmas: Vec<String> = (dictionary.analyze("siéntase").into_iter())
            .map(|analysis| analysis.lemma)
            .collect();
        assert_eq!(lemmas, ["sentir"]);
    }

    #[test]
    fn a_verb_with_clitics_goes_before_other_accents() {
        let dictionary = clitic_dictionary();
        // `verte` is `ver` + `te`, not the imperative `verté`
        assert_eq!(dictionary.analyze("verte")[0].words, ["ver", "te"]);
        // `verse` is mostly `ver` + `se`, though the dictionary has it
        let analyses = dictionary.analyze("verse");
        assert_eq!(analyses[0].words, ["ver", "se"]);
        assert_eq!(analyses[1].lemma, "versar");
        assert!(analyses.windows(2).all(|pair| pair[0].prob >= pair[1].prob));
        // A word the dictionary has is no more a name for its clitics
        let capital = dictionary.analyze("Verse");
        assert_eq!(capital[0].words, ["ver", "se"]);
        assert!(capital.windows(2).all(|pair| pair[0].prob >= pair[1].prob));
        let total: f64 = analyses.iter().map(|analysis| analysis.prob).sum();
        assert!((total - 1.0).abs() < 1e-9, "{total}");
        // Without an accent, a host as written goes first
        assert_eq!(dictionary.analyze("alientelo")[0].lemma, "alentar");
        // The `d` of the imperative does not stay before `os`
        let analyses = dictionary.analyze("distribuídos");
        assert!(analyses.iter().all(|analysis| analysis.words.is_empty()));
        assert_eq!(analyses[0].lemma, "distribuir");
    }

    #[test]
    fn a_word_of_the_dictionary_is_not_split() {
        let dictionary = clitic_dictionary();
        let analyses = dictionary.analyze("comete");
        assert_eq!(analyses[0].lemma, "cometer");
        assert!(analyses[0].words.is_empty());
        assert_eq!(
            dictionary.analyze("cómetelo")[0].words,
            ["come", "te", "lo"]
        );
        // No host: a noun takes no clitics
        assert!(dictionary.analyze_word("casalo", true).is_empty());
        assert!(!dictionary.is_known("casalo"));
    }

    fn inflection_dictionary() -> Dictionary {
        let mut builder = Builder::new();
        builder.meta("{}");
        let fin = |mood: &str, tense: &str, person: &str, number: &str| {
            let tense = if tense.is_empty() {
                String::new()
            } else {
                format!("|Tense={tense}")
            };
            format!("Mood={mood}|Number={number}|Person={person}{tense}|VerbForm=Fin")
        };
        let verb = [
            ("hablar", "VerbForm=Inf".to_owned()),
            ("hablando", "VerbForm=Ger".to_owned()),
            (
                "hablado",
                "Gender=Masc|Number=Sing|Tense=Past|VerbForm=Part".to_owned(),
            ),
            (
                "habladas",
                "Gender=Fem|Number=Plur|Tense=Past|VerbForm=Part".to_owned(),
            ),
            ("hablo", fin("Ind", "Pres", "1", "Sing")),
            ("hablas", fin("Ind", "Pres", "2", "Sing")),
            ("hablás", fin("Ind", "Pres", "2", "Sing")),
            ("habla", fin("Ind", "Pres", "3", "Sing")),
            ("hablamos", fin("Ind", "Pres", "1", "Plur")),
            ("hablé", fin("Ind", "Past", "1", "Sing")),
            ("habló", fin("Ind", "Past", "3", "Sing")),
            ("hablara", fin("Sub", "Imp", "1", "Sing")),
            ("hablase", fin("Sub", "Imp", "1", "Sing")),
            ("hablara", fin("Sub", "Imp", "3", "Sing")),
            ("hablase", fin("Sub", "Imp", "3", "Sing")),
            ("habla", fin("Imp", "", "2", "Sing")),
            ("hablá", fin("Imp", "", "2", "Sing")),
            ("hablad", fin("Imp", "", "2", "Plur")),
            ("fablar", "VerbForm=Inf".to_owned()),
            ("fablo", fin("Ind", "Pres", "1", "Sing")),
            ("fablas", fin("Ind", "Pres", "2", "Sing")),
        ];
        for (form, feats) in &verb {
            builder.add_form("hablar", "VERB", form, feats).unwrap();
        }
        for (form, feats) in [
            ("hablás", fin("Ind", "Pres", "2", "Sing")),
            ("hablá", fin("Imp", "", "2", "Sing")),
            ("fablar", "VerbForm=Inf".to_owned()),
        ] {
            builder
                .mark_variant("hablar", "VERB", form, &feats)
                .unwrap();
        }
        for (form, feats) in [
            ("fablo", fin("Ind", "Pres", "1", "Sing")),
            ("fablas", fin("Ind", "Pres", "2", "Sing")),
        ] {
            builder.mark_old("hablar", "VERB", form, &feats).unwrap();
        }
        for (form, feats) in [
            ("gatos", "Gender=Masc|Number=Plur"),
            ("gata", "Gender=Fem|Number=Sing"),
            ("gato", "Gender=Masc|Number=Sing"),
            ("gatas", "Gender=Fem|Number=Plur"),
        ] {
            builder.add_form("gato", "NOUN", form, feats).unwrap();
        }
        for (form, feats) in [
            ("yo", "Case=Nom|Number=Sing|Person=1"),
            ("me", "Case=Acc|Number=Sing|Person=1"),
            ("nosotros", "Case=Acc,Nom|Number=Plur|Person=1"),
        ] {
            builder.add_form("yo", "PRON", form, feats).unwrap();
        }
        builder
            .add_form("guión", "NOUN", "guiones", "Number=Plur")
            .unwrap();
        builder.add_form("a", "ADP", "a", "").unwrap();
        builder.add_form("a", "ADP", "al", "").unwrap();
        Dictionary::from_bytes(&builder.build().unwrap()).unwrap()
    }

    fn analysis_of(dictionary: &Dictionary, word: &str, feats: &str) -> Analysis {
        dictionary
            .analyze(word)
            .into_iter()
            .find(|a| dictionary.ud_tag(a.ud).unwrap().feats_string() == feats)
            .unwrap()
    }

    fn inflected(dictionary: &Dictionary, analysis: &Analysis, feats: &[(&str, &str)]) -> String {
        dictionary.inflect(analysis, feats).unwrap().word
    }

    #[test]
    fn forms_go_in_the_order_of_the_paradigm() {
        let dictionary = inflection_dictionary();
        let forms: Vec<String> = dictionary
            .forms(&dictionary.analyze("habló")[0])
            .into_iter()
            .map(|form| form.word)
            .collect();
        assert_eq!(
            forms,
            [
                "hablar", "hablando", "hablado", "habladas", "hablo", "hablas", "habla",
                "hablamos", "hablé", "habló", "hablara", "hablase", "hablara", "hablase", "habla",
                "hablad", "fablar", "hablás", "hablá", "fablo", "fablas"
            ]
        );
        let gato = dictionary.forms(&dictionary.analyze("gatas")[0]);
        let words: Vec<&str> = gato.iter().map(|form| form.word.as_str()).collect();
        assert_eq!(words, ["gato", "gata", "gatos", "gatas"]);
        assert!(
            gato.iter()
                .all(|form| form.lemma == "gato" && form.prob == 1.0)
        );
        assert_eq!(
            gato[1],
            analysis_of(&dictionary, "gata", "Gender=Fem|Number=Sing")
        );
    }

    #[test]
    fn the_more_frequent_of_equal_forms_goes_first() {
        let present = "Mood=Ind|Number=Sing|Person=3|Tense=Pres|VerbForm=Fin";
        let build = |counts: &[(&str, u32)]| {
            let mut builder = Builder::new();
            for form in ["haber", "ha", "hay"] {
                let feats = if form == "haber" {
                    "VerbForm=Inf"
                } else {
                    present
                };
                builder.add_form("haber", "VERB", form, feats).unwrap();
            }
            for &(form, count) in counts {
                builder
                    .set_count("haber", "VERB", form, present, count)
                    .unwrap();
            }
            let dictionary = Dictionary::from_bytes(&builder.build().unwrap()).unwrap();
            let haber = &dictionary.analyze("haber")[0];
            let ha = &dictionary.analyze("ha")[0];
            (
                inflected(&dictionary, haber, &[("Tense", "Pres"), ("Person", "3")]),
                // The analysis that starts the more frequent form stays itself
                inflected(&dictionary, ha, &[]),
                inflected(&dictionary, ha, &[("Person", "3")]),
            )
        };
        let ha = ("ha".to_owned(), "ha".to_owned(), "ha".to_owned());
        assert_eq!(build(&[]), ha);
        assert_eq!(
            build(&[("hay", 30), ("ha", 2)]),
            ("hay".to_owned(), ha.1.clone(), ha.2.clone())
        );
        // A difference within chance does not count
        assert_eq!(build(&[("hay", 3), ("ha", 1)]), ha);
        assert_eq!(build(&[("ha", 2)]), ha);
    }

    #[test]
    fn equal_forms_go_by_their_place_in_the_source() {
        let present = "Mood=Ind|Number=Sing|Person=1|Tense=Pres|VerbForm=Fin";
        let build = |ranks: &[(&str, u32)]| {
            let mut builder = Builder::new();
            builder
                .add_form("ser", "VERB", "ser", "VerbForm=Inf")
                .unwrap();
            for form in ["seigo", "soy"] {
                builder.add_form("ser", "VERB", form, present).unwrap();
            }
            for &(form, rank) in ranks {
                builder
                    .set_rank("ser", "VERB", form, present, rank)
                    .unwrap();
            }
            let dictionary = Dictionary::from_bytes(&builder.build().unwrap()).unwrap();
            let ser = &dictionary.analyze("ser")[0];
            inflected(&dictionary, ser, &[("Mood", "Ind"), ("Person", "1")])
        };
        // Without places the letters decide; a form with a place goes before one without
        assert_eq!(build(&[]), "seigo");
        assert_eq!(build(&[("soy", 5)]), "soy");
        assert_eq!(build(&[("soy", 5), ("seigo", 2)]), "seigo");
    }

    #[test]
    fn equal_forms_keep_the_spelling_of_the_analysis() {
        let mut builder = Builder::new();
        let part = |gender: &str| format!("Gender={gender}|Number=Sing|Tense=Past|VerbForm=Part");
        builder
            .add_form("elegir", "VERB", "elegir", "VerbForm=Inf")
            .unwrap();
        for (form, gender) in [
            ("elegido", "Masc"),
            ("electo", "Masc"),
            ("elegida", "Fem"),
            ("electa", "Fem"),
        ] {
            builder
                .add_form("elegir", "VERB", form, &part(gender))
                .unwrap();
        }
        // Only the masculine has a count: the feminine goes in the order of letters
        builder
            .set_count("elegir", "VERB", "elegido", &part("Masc"), 18)
            .unwrap();
        let pronoun = "Case=Nom|Number=Sing|Person=3";
        builder.add_form("él", "PRON", "él", pronoun).unwrap();
        builder
            .add_form(
                "él",
                "PRON",
                "ella",
                "Case=Nom|Gender=Fem|Number=Sing|Person=3",
            )
            .unwrap();
        builder.add_form("él", "PRON", "ello", pronoun).unwrap();
        let dictionary = Dictionary::from_bytes(&builder.build().unwrap()).unwrap();
        let fem = [("Gender", "Fem")];
        assert_eq!(
            inflected(&dictionary, &dictionary.analyze("elegido")[0], &fem),
            "elegida"
        );
        assert_eq!(
            inflected(&dictionary, &dictionary.analyze("electo")[0], &fem),
            "electa"
        );
        // Without a form of its own tag to keep, the first form of the paradigm
        let elegir = &dictionary.analyze("elegir")[0];
        assert_eq!(
            inflected(&dictionary, elegir, &[("VerbForm", "Part")]),
            "elegido"
        );
        // The lemma first in the table is still one of its group
        assert_eq!(
            inflected(&dictionary, &dictionary.analyze("ello")[0], &[]),
            "ello"
        );
        assert_eq!(
            inflected(&dictionary, &dictionary.analyze("él")[0], &[]),
            "él"
        );
    }

    #[test]
    fn a_pronoun_with_a_feature_more_is_another_word() {
        let mut builder = Builder::new();
        for (form, feats) in [
            ("tú", "Case=Nom|Number=Sing|Person=2"),
            ("usted", "Case=Nom|Number=Sing|Person=2|Polite=Form"),
            ("vos", "Case=Nom|Number=Sing|Person=2"),
            ("vosotros", "Case=Nom|Number=Plur|Person=2"),
            ("ustedes", "Case=Nom|Number=Plur|Person=2|Polite=Form"),
        ] {
            builder.add_form("tú", "PRON", form, feats).unwrap();
        }
        let dictionary = Dictionary::from_bytes(&builder.build().unwrap()).unwrap();
        let plural = [("Number", "Plur")];
        assert_eq!(
            inflected(&dictionary, &dictionary.analyze("tú")[0], &plural),
            "vosotros"
        );
        assert_eq!(
            inflected(&dictionary, &dictionary.analyze("vos")[0], &[]),
            "vos"
        );
        let usted = &dictionary.analyze("usted")[0];
        assert_eq!(inflected(&dictionary, usted, &plural), "ustedes");
    }

    #[test]
    fn marks_need_an_added_form() {
        let mut builder = Builder::new();
        builder.add_form("a", "X", "a", "").unwrap();
        assert!(builder.mark_variant("a", "X", "b", "").is_err());
        assert!(builder.set_count("a", "Y", "a", "", 1).is_err());
        assert!(builder.mark_variant("a", "X", "a", "Number").is_err());
        assert!(builder.set_count("a", "X", "a", "", 1).is_ok());
    }

    #[test]
    fn features_are_those_of_universal_dependencies() {
        let mut builder = Builder::new();
        let error = builder.add_form("a", "X", "a", "Gendr=Fem").unwrap_err();
        assert!(error.to_string().contains("\"Gendr\""), "{error}");
        assert!(
            builder
                .add_tag_frequency("X", "Number=Sing|Numbr=Plur", 1)
                .is_err()
        );
        assert!(
            builder
                .add_form("a", "X", "a", "PrepCase=Npr|PunctType=Comm")
                .is_ok()
        );
        // A layered feature of a known one
        let mut layered = |feats| builder.add_form("b", "X", "b", feats).is_ok();
        assert!(layered("Number[psor]=Plur"));
        assert!(!layered("Numbr[psor]=Plur") && !layered("Number[]=Plur"));
    }

    #[test]
    fn unknown_flags_of_a_table_are_an_error() {
        let clean = bytes();
        let tables = format::layout(&clean, true).unwrap().tables;
        // The second form of the first table, `ambigúes` of `ambigú`: its UD tag and no flags
        let at = tables.start + 8;
        let mut damaged = clean.clone();
        damaged[at + 2] |= 0x20;
        let error = Dictionary::from_bytes(&with_checksum(damaged)).unwrap_err();
        assert!(error.to_string().contains("flags"), "{error}");
        // An old form is a variant
        let mut old = clean.clone();
        old[at + 2] |= 0x08;
        let error = Dictionary::from_bytes(&with_checksum(old)).unwrap_err();
        assert!(error.to_string().contains("flags"), "{error}");
        let mut lemma_only = clean.clone();
        lemma_only[at + 2] |= 0x02;
        let error = Dictionary::from_bytes(&with_checksum(lemma_only)).unwrap_err();
        assert!(error.to_string().contains("lemma"), "{error}");
    }

    #[test]
    fn a_lemma_that_is_no_form_is_left_out() {
        let dictionary = inflection_dictionary();
        let forms = dictionary.forms(&dictionary.analyze("guiones")[0]);
        assert_eq!(forms.len(), 1);
        assert_eq!(
            (forms[0].word.as_str(), forms[0].lemma.as_str()),
            ("guiones", "guión")
        );
        let analysis = &dictionary.analyze("guiones")[0];
        assert!(
            dictionary
                .inflect(analysis, &[("Number", "Sing")])
                .is_none()
        );
    }

    #[test]
    fn inflect_keeps_the_other_features() {
        let dictionary = inflection_dictionary();
        let gata = &dictionary.analyze("gata")[0];
        assert_eq!(inflected(&dictionary, gata, &[("Number", "Plur")]), "gatas");
        assert_eq!(inflected(&dictionary, gata, &[("Gender", "Masc")]), "gato");
        assert_eq!(inflected(&dictionary, gata, &[]), "gata");
        assert!(dictionary.inflect(gata, &[("Number", "Dual")]).is_none());
        assert!(dictionary.inflect(gata, &[("Tense", "Past")]).is_none());
        // A form without a gender takes any gender, but not any tense
        let yo = &dictionary.analyze("yo")[0];
        assert_eq!(inflected(&dictionary, yo, &[("Gender", "Fem")]), "yo");
        assert!(dictionary.inflect(yo, &[("Tense", "Past")]).is_none());
        // A form with the gender goes first; a verb has no form without a gender
        assert_eq!(inflected(&dictionary, gata, &[("Number", "Sing")]), "gata");
        let hablar = &dictionary.analyze("hablar")[0];
        assert_eq!(
            inflected(&dictionary, hablar, &[("Gender", "Fem")]),
            "habladas"
        );
        let hablamos = analysis_of(
            &dictionary,
            "hablamos",
            "Mood=Ind|Number=Plur|Person=1|Tense=Pres|VerbForm=Fin",
        );
        assert_eq!(
            inflected(&dictionary, &hablamos, &[("Number", "Sing")]),
            "hablo"
        );
        assert_eq!(
            inflected(
                &dictionary,
                &hablamos,
                &[("Tense", "Past"), ("Number", "Sing")]
            ),
            "hablé"
        );
        let participle = &dictionary.analyze("hablado")[0];
        assert_eq!(
            inflected(
                &dictionary,
                participle,
                &[("Gender", "Fem"), ("Number", "Plur")]
            ),
            "habladas"
        );
    }

    #[test]
    fn an_infinitive_becomes_a_finite_form() {
        let dictionary = inflection_dictionary();
        let hablar = &dictionary.analyze("hablar")[0];
        assert_eq!(
            inflected(&dictionary, hablar, &[("Tense", "Past")]),
            "hablé"
        );
        assert_eq!(
            inflected(&dictionary, hablar, &[("Person", "3"), ("Tense", "Past")]),
            "habló"
        );
        assert_eq!(inflected(&dictionary, hablar, &[("Mood", "Imp")]), "habla");
        assert_eq!(
            inflected(&dictionary, hablar, &[("VerbForm", "Ger")]),
            "hablando"
        );
        assert_eq!(
            inflected(&dictionary, hablar, &[("VerbForm", "Inf")]),
            "hablar"
        );
        let gerund = &dictionary.analyze("hablando")[0];
        assert_eq!(
            inflected(&dictionary, gerund, &[("Number", "Plur")]),
            "hablamos"
        );
    }

    #[test]
    fn inflect_keeps_variants_and_the_place_among_equal_forms() {
        let dictionary = inflection_dictionary();
        let main = analysis_of(
            &dictionary,
            "hablas",
            "Mood=Ind|Number=Sing|Person=2|Tense=Pres|VerbForm=Fin",
        );
        let vos = &dictionary.analyze("hablás")[0];
        assert_eq!(inflected(&dictionary, &main, &[("Mood", "Imp")]), "habla");
        assert_eq!(inflected(&dictionary, vos, &[("Mood", "Imp")]), "hablá");
        assert_eq!(inflected(&dictionary, vos, &[("Person", "1")]), "hablo");
        // An old form gives old forms, a form of `vos` and a main form never give them
        let old = &dictionary.analyze("fablas")[0];
        assert_eq!(inflected(&dictionary, old, &[("Person", "1")]), "fablo");
        assert_eq!(inflected(&dictionary, old, &[("Mood", "Imp")]), "habla");
        assert_eq!(inflected(&dictionary, &main, &[("Person", "1")]), "hablo");
        assert_eq!(
            inflected(&dictionary, &dictionary.analyze("fablar")[0], &[]),
            "fablar"
        );
        let se = analysis_of(
            &dictionary,
            "hablase",
            "Mood=Sub|Number=Sing|Person=1|Tense=Imp|VerbForm=Fin",
        );
        assert_eq!(inflected(&dictionary, &se, &[("Person", "3")]), "hablase");
        let ra = analysis_of(
            &dictionary,
            "hablara",
            "Mood=Sub|Number=Sing|Person=1|Tense=Imp|VerbForm=Fin",
        );
        assert_eq!(inflected(&dictionary, &ra, &[("Person", "3")]), "hablara");
    }

    #[test]
    fn a_variant_takes_a_closer_main_form() {
        let mut builder = Builder::new();
        builder.meta("{}");
        let forms = [
            ("bueno", "Gender=Masc|Number=Sing", false),
            ("buen", "Gender=Masc|Number=Sing", true),
            ("bon", "Gender=Masc|Number=Sing", true),
            ("buenos", "Gender=Masc|Number=Plur", false),
            ("bones", "Gender=Masc|Number=Plur", true),
        ];
        for (form, feats, variant) in forms {
            builder.add_form("buen", "ADJ", form, feats).unwrap();
            if variant {
                builder.mark_variant("buen", "ADJ", form, feats).unwrap();
            }
        }
        let dictionary = Dictionary::from_bytes(&builder.build().unwrap()).unwrap();
        let plural = [("Number", "Plur")];
        let buen = &dictionary.analyze("buen")[0];
        assert_eq!(inflected(&dictionary, buen, &plural), "buenos");
        let bon = &dictionary.analyze("bon")[0];
        assert_eq!(inflected(&dictionary, bon, &plural), "bones");
    }

    #[test]
    fn a_value_may_list_several() {
        let dictionary = inflection_dictionary();
        let yo = &dictionary.analyze("yo")[0];
        assert_eq!(
            inflected(&dictionary, yo, &[("Number", "Plur")]),
            "nosotros"
        );
        assert_eq!(inflected(&dictionary, yo, &[("Case", "Acc")]), "me");
        let we = &dictionary.analyze("nosotros")[0];
        assert_eq!(inflected(&dictionary, we, &[("Number", "Sing")]), "yo");
    }

    #[test]
    fn a_verb_with_clitics_inflects_as_its_verb() {
        let dictionary = clitic_dictionary();
        let token = &dictionary.analyze("dámelo")[0];
        let forms: Vec<String> = (dictionary.forms(token).into_iter())
            .map(|form| form.word)
            .collect();
        assert!(forms.contains(&"dar".to_owned()) && forms.contains(&"da".to_owned()));
        let infinitive = dictionary.inflect(token, &[("VerbForm", "Inf")]).unwrap();
        assert_eq!(infinitive.word, "dar");
        assert_eq!(infinitive.source, Source::Dictionary);
        assert!(infinitive.words.is_empty());
    }

    #[test]
    fn a_form_of_a_contraction_has_its_words() {
        let dictionary = inflection_dictionary();
        let forms = dictionary.forms(&dictionary.analyze("a")[0]);
        let words: Vec<(&str, Vec<String>)> = forms
            .iter()
            .map(|form| (form.word.as_str(), form.words.clone()))
            .collect();
        assert_eq!(
            words,
            [("a", vec![]), ("al", vec!["a".into(), "el".into()])]
        );
    }

    #[test]
    fn an_analysis_without_its_table_has_no_forms() {
        let dictionary = inflection_dictionary();
        let mut analysis = dictionary.analyze("gata")[0].clone();
        analysis.word = "perro".into();
        assert!(dictionary.forms(&analysis).is_empty());
        assert!(dictionary.inflect(&analysis, &[]).is_none());
    }

    #[test]
    fn tokens_out_of_the_dictionary_get_the_analyses_of_the_rules() {
        let dictionary = dictionary();
        let summary = |token: &str| -> Vec<(String, String, String, &'static str)> {
            dictionary
                .analyze(token)
                .into_iter()
                .map(|analysis| {
                    let tag = dictionary.ud_tag(analysis.ud).unwrap();
                    let pos = format!("{} {}", tag.pos(), tag.feats_string());
                    (analysis.word, analysis.lemma, pos, analysis.source.as_str())
                })
                .collect()
        };
        assert_eq!(
            summary("¿"),
            [(
                "¿".into(),
                "¿".into(),
                "PUNCT PunctSide=Ini|PunctType=Qest".into(),
                "rule"
            )]
        );
        assert_eq!(
            summary("10.000"),
            [(
                "10.000".into(),
                "10000".into(),
                "NUM NumForm=Digit|NumType=Card".into(),
                "rule"
            )]
        );
        assert_eq!(
            summary("Josep"),
            [("Josep".into(), "Josep".into(), "PROPN ".into(), "rule")]
        );
        assert_eq!(summary("XXI")[0].2, "NUM NumForm=Roman|NumType=Card");
        // A number with a sign or a unit is two words, the analysis is of the number
        for (token, number, sign) in [("60%", "60", "%"), ("5kg", "5", "kg")] {
            let found = &dictionary.analyze(token)[0];
            let tag = dictionary.ud_tag(found.ud).unwrap();
            assert_eq!(
                (found.word.as_str(), found.lemma.as_str(), tag.pos()),
                (token, number, "NUM")
            );
            assert_eq!(found.words, [number, sign]);
        }
        assert!(dictionary.analyze("1999")[0].words.is_empty());
        assert_eq!(
            summary("qzxw"),
            [("qzxw".into(), "qzxw".into(), "X ".into(), "rule")]
        );
        // The rules give analyses, not words of the dictionary
        assert!(!dictionary.is_known("Josep") && !dictionary.is_known(","));
        // A Roman numeral in `I` that the dictionary knows is a numeral first
        let summary_vi: Vec<String> = (dictionary.analyze("VI").into_iter())
            .map(|analysis| dictionary.ud_tag(analysis.ud).unwrap().pos().to_owned())
            .collect();
        assert_eq!(summary_vi, ["NUM", "VERB", "PROPN"]);
        // A known word in capitals of a closed class is a name last
        let me = dictionary.analyze("ME");
        assert_eq!(me.len(), 2);
        assert_eq!((me[1].lemma.as_str(), me[1].source), ("ME", Source::Rule));
        let total: f64 = me.iter().map(|analysis| analysis.prob).sum();
        assert!((total - 1.0).abs() < 1e-9, "{total}");
    }

    #[test]
    fn an_analysis_without_a_lexeme_is_its_only_form() {
        let dictionary = inflection_dictionary();
        let number = &dictionary.analyze("10.000")[0];
        assert_eq!(number.entry, None);
        let forms = dictionary.forms(number);
        assert_eq!(forms.len(), 1);
        assert_eq!((forms[0].word.as_str(), forms[0].prob), ("10.000", 1.0));
        let card = [("NumType", "Card")];
        assert_eq!(dictionary.inflect(number, &card).unwrap().word, "10.000");
        // Without a gender or a number it takes any, as a form of a table does
        let plural = [("Number", "Plur")];
        assert_eq!(dictionary.inflect(number, &plural).unwrap().word, "10.000");
        assert!(dictionary.inflect(number, &[("NumType", "Ord")]).is_none());
    }

    #[test]
    fn a_contraction_has_its_words() {
        assert_eq!(clitic_dictionary().analyze("del")[0].words, ["de", "el"]);
        assert!(clitic_dictionary().analyze("casa")[0].words.is_empty());
    }

    #[test]
    fn frequencies_decide_between_spellings() {
        let mut builder = Builder::new();
        builder.meta("{}");
        builder
            .add_form("fotografía", "NOUN", "fotografía", "")
            .unwrap();
        builder
            .add_form("fotografía", "X", "fotografía", "")
            .unwrap();
        builder
            .add_form("fotografiar", "VERB", "fotografiá", "")
            .unwrap();
        builder.set_frequency("fotografía", 6);
        let dictionary = Dictionary::from_bytes(&builder.build().unwrap()).unwrap();
        let analyses = dictionary.analyze("fotografia");
        assert_eq!(analyses[0].word, "fotografía");
        assert_eq!(analyses.last().unwrap().word, "fotografiá");
        let total: f64 = analyses.iter().map(|analysis| analysis.prob).sum();
        assert!((total - 1.0).abs() < 1e-5, "{total}");
        // The exact spelling keeps the whole query
        assert_eq!(dictionary.analyze("fotografiá")[0].prob, 1.0);
    }

    #[test]
    fn spellings_without_frequencies_stay_in_their_order() {
        // Whichever spelling has more analyses, the order of accent places decides
        for (one, two) in [("autonóma", "autónoma"), ("autónoma", "autonóma")] {
            let mut builder = Builder::new();
            builder.meta("{}");
            builder.add_form("a", "NOUN", one, "").unwrap();
            builder.add_form("b", "NOUN", two, "").unwrap();
            builder.add_form("c", "NOUN", two, "").unwrap();
            let dictionary = Dictionary::from_bytes(&builder.build().unwrap()).unwrap();
            let analyses = dictionary.analyze("autonoma");
            assert_eq!(analyses.len(), 3);
            assert!(
                analyses
                    .iter()
                    .all(|analysis| analysis.prob == analyses[0].prob)
            );
            assert_eq!(analyses[0].word, "autónoma");
        }
    }

    #[test]
    fn a_word_of_names_is_known_in_any_case() {
        // `otan` is a word of the dictionary that the treebanks have only as a name, `vida` is not
        let mut builder = Builder::new();
        builder.meta("{}");
        builder.add_form("otar", "VERB", "otan", "").unwrap();
        builder.add_form("vida", "NOUN", "vida", "").unwrap();
        builder.mark_name("otan");
        let dictionary = Dictionary::from_bytes(&builder.build().unwrap()).unwrap();
        assert!(dictionary.only_name("OTAN") && dictionary.only_name("otan"));
        assert!(!dictionary.only_name("VIDA") && !dictionary.only_name("xyz"));
    }

    #[test]
    fn a_zero_weight_of_a_spelling_is_an_error() {
        let mut builder = Builder::new();
        builder.meta("{}");
        builder.add_form("a", "NOUN", "ána", "").unwrap();
        builder.add_form("b", "NOUN", "aná", "").unwrap();
        builder.set_frequency("ána", 123_456_789);
        let bytes = builder.build().unwrap();
        let at = bytes
            .windows(4)
            .position(|window| window == 123_456_790u32.to_le_bytes())
            .unwrap();
        let mut damaged = bytes.clone();
        damaged[at..at + 4].copy_from_slice(&0u32.to_le_bytes());
        let error = Dictionary::from_bytes(&with_checksum(damaged)).unwrap_err();
        assert!(error.to_string().contains("spellings"), "{error}");
    }

    #[test]
    fn a_wrong_probability_is_an_error() {
        let bytes = {
            let mut builder = Builder::new();
            builder.meta("{}");
            builder.add_form("a", "X", "a", "").unwrap();
            builder.add_form("a", "Y", "a", "").unwrap();
            builder.place("a", "X", "a", "", 0, Some(1.0)).unwrap();
            builder.place("a", "Y", "a", "", 1, Some(0.0)).unwrap();
            builder.build().unwrap()
        };
        assert!(Dictionary::from_bytes(&bytes).is_ok());
        // The list "2 | flag, two analyses, 1 000 000, 0": a probability over one is refused
        let million = PROBABILITY_SCALE.to_le_bytes();
        let at = bytes
            .windows(4)
            .position(|window| window == million)
            .unwrap();
        let mut damaged = bytes.clone();
        damaged[at..at + 4].copy_from_slice(&(PROBABILITY_SCALE + 1).to_le_bytes());
        let error = Dictionary::from_bytes(&with_checksum(damaged)).unwrap_err();
        assert!(error.to_string().contains("probability"), "{error}");
    }

    pub(crate) fn bytes() -> Vec<u8> {
        let mut builder = Builder::new();
        builder.meta("{}");
        for &(lemma, pos, form, feats) in FORMS {
            builder.add_form(lemma, pos, form, feats).unwrap();
        }
        builder.build().unwrap()
    }

    #[test]
    fn features_in_conllu_order() {
        // By name without regard to case, the tags of the rules too: `Number` before `NumForm`
        let check = |dictionary: Dictionary| {
            for tag in dictionary.ud_tags() {
                let names: Vec<String> = tag.feats().map(|(name, _)| name.to_lowercase()).collect();
                assert!(names.is_sorted(), "{}", tag.feats_string());
            }
        };
        check(dictionary());
        #[cfg(feature = "bundled")]
        check(Dictionary::bundled().unwrap());
    }

    fn dictionary() -> Dictionary {
        Dictionary::from_bytes(&bytes()).unwrap()
    }

    fn summary(dictionary: &Dictionary, word: &str) -> Vec<(String, String, String)> {
        dictionary
            .analyze(word)
            .into_iter()
            .map(|analysis| {
                let tag = dictionary.ud_tag(analysis.ud).unwrap();
                (analysis.word, analysis.lemma, tag.pos().to_owned())
            })
            .collect()
    }

    fn lemmas(dictionary: &Dictionary, word: &str) -> Vec<String> {
        summary(dictionary, word)
            .into_iter()
            .map(|row| row.1)
            .collect()
    }

    #[test]
    fn verb_frequencies() {
        let mut builder = Builder::new();
        builder.meta("{}");
        for &(lemma, pos, form, feats) in FORMS {
            builder.add_form(lemma, pos, form, feats).unwrap();
        }
        builder.set_verb_frequency("casar", 7).unwrap();
        assert!(builder.set_verb_frequency("ca\tsar", 1).is_err());
        let dictionary = Dictionary::from_bytes(&builder.build().unwrap()).unwrap();
        assert_eq!(dictionary.verb_frequency("casar"), 7);
        assert_eq!(dictionary.verb_frequency("comer"), 0);
    }

    #[test]
    fn wrong_section_of_verbs() {
        assert!(verb_fields("").unwrap().is_empty());
        assert_eq!(verb_fields("a\t1\nb\t2\n").unwrap().len(), 2);
        for text in [
            "a\t1",
            "a\tx\n",
            "\t1\n",
            "a\n",
            "b\t1\na\t2\n",
            "a\t1\na\t2\n",
        ] {
            assert!(verb_fields(text).is_err(), "{text:?}");
        }
    }

    #[test]
    fn diminutives() {
        let mut builder = Builder::new();
        builder.meta("{}");
        for &(lemma, pos, form, feats) in FORMS {
            builder.add_form(lemma, pos, form, feats).unwrap();
        }
        for (form, number) in [("casita", "Sing"), ("casitas", "Plur")] {
            let feats = format!("Gender=Fem|Number={number}");
            builder.add_form("casita", "NOUN", form, &feats).unwrap();
        }
        builder.add_diminutive("casita", "NOUN", "casa").unwrap();
        // A lexeme that the dictionary does not have is left out
        builder.add_diminutive("gatito", "NOUN", "gato").unwrap();
        assert!(builder.add_diminutive("casita", "NOUN", "Casa").is_err());
        let dictionary = Dictionary::from_bytes(&builder.build().unwrap()).unwrap();
        assert_eq!(
            dictionary.diminutive_of(&dictionary.analyze("casitas")[0]),
            Some("casa")
        );
        assert_eq!(
            dictionary.diminutive_of(&dictionary.analyze("casas")[0]),
            None
        );
        assert_eq!(dictionary.diminutive("casita", "ADJ"), None);
        assert_eq!(dictionary.diminutive("gatito", "NOUN"), None);
    }

    #[test]
    fn wrong_section_of_diminutives() {
        assert!(diminutive_fields("").unwrap().is_empty());
        assert_eq!(
            diminutive_fields("a\tNOUN\tb\nc\tNOUN\td\n").unwrap().len(),
            2
        );
        for text in [
            "a\tNOUN\tb",
            "a\tNOUN\n",
            "a\tNOUN\tb\tc\n",
            "\tNOUN\tb\n",
            "c\tNOUN\td\na\tNOUN\tb\n",
            "a\tNOUN\tb\na\tNOUN\tc\n",
        ] {
            assert!(diminutive_fields(text).is_err(), "{text:?}");
        }
    }

    #[test]
    fn analyses_of_a_form() {
        let dictionary = dictionary();
        let analyses = dictionary.analyze("casas");
        assert_eq!(analyses.len(), 2);
        assert_eq!(analyses[0].source.as_str(), "dictionary");
        assert_eq!(lemmas(&dictionary, "casas"), ["casa", "casar"]);
        let tag = dictionary.ud_tag(analyses[0].ud).unwrap();
        assert_eq!(tag.pos(), "NOUN");
        assert_eq!(tag.feats_string(), "Gender=Fem|Number=Plur");
        assert!(dictionary.analyze_word("qzx", true).is_empty());
        assert!(!dictionary.is_known("perro"));
        assert!(dictionary.analyze_word("", true).is_empty());
        assert!(!dictionary.is_empty());
        assert_eq!(dictionary.meta(), "{}");
    }

    #[test]
    fn lemma_with_another_accent() {
        let dictionary = dictionary();
        // The accent moves inside the suffix
        assert_eq!(lemmas(&dictionary, "camiones"), ["camión"]);
        assert_eq!(lemmas(&dictionary, "camión"), ["camión"]);
    }

    #[test]
    fn lemma_with_no_common_start() {
        let dictionary = dictionary();
        assert_eq!(
            summary(&dictionary, "me"),
            [("me".into(), "yo".into(), "PRON".into())]
        );
        // The lemma has no row of its own: it is no word form of the dictionary
        assert!(dictionary.analyze_word("yo", true).is_empty());
        assert!(dictionary.analyze_word("guión", true).is_empty());
        assert_eq!(lemmas(&dictionary, "guiones"), ["guión"]);
    }

    #[test]
    fn case_does_not_matter() {
        let dictionary = dictionary();
        // A word with a capital letter may be a name too, after the dictionary
        for word in ["Camión", "cAmIóN"] {
            assert_eq!(lemmas(&dictionary, word), ["camión", word], "{word}");
        }
        // A word in capitals may be a name too: after the dictionary for a long word, first for a
        // short one
        assert_eq!(lemmas(&dictionary, "CAMIÓN"), ["camión", "CAMIÓN"]);
        assert_eq!(lemmas(&dictionary, "PINGÜINO"), ["pingüino", "PINGÜINO"]);
        assert_eq!(lemmas(&dictionary, "AÑO"), ["AÑO", "año"]);
    }

    fn name_dictionary() -> Dictionary {
        let mut builder = Builder::new();
        builder.meta("{}");
        builder.add_form("madrid", "PROPN", "madrid", "").unwrap();
        builder.add_form("psoe", "PROPN", "psoe", "").unwrap();
        let noun = "Gender=Fem|Number=Sing";
        builder.add_form("rosa", "NOUN", "rosa", noun).unwrap();
        builder.add_form("rosa", "PROPN", "rosa", "").unwrap();
        let noun = "Gender=Masc|Number=Sing";
        builder.add_form("ángel", "NOUN", "ángel", noun).unwrap();
        builder.add_form("x", "PRON", "x", "").unwrap();
        builder.add_form("don", "NOUN", "d.", "").unwrap();
        Dictionary::from_bytes(&builder.build().unwrap()).unwrap()
    }

    #[test]
    fn names_keep_their_case() {
        let dictionary = name_dictionary();
        assert_eq!(lemmas(&dictionary, "Madrid"), ["Madrid"]);
        assert_eq!(lemmas(&dictionary, "madrid"), ["Madrid"]);
        assert_eq!(lemmas(&dictionary, "PSOE"), ["PSOE"]);
        let analysis = &dictionary.analyze("Madrid")[0];
        assert_eq!(dictionary.forms(analysis)[0].lemma, "Madrid");
        assert_eq!(dictionary.inflect(analysis, &[]).unwrap().lemma, "Madrid");
    }

    #[test]
    fn a_word_with_a_capital_may_be_a_name() {
        let dictionary = name_dictionary();
        // A word without accents that the dictionary has only with them is mostly a name
        assert_eq!(
            summary(&dictionary, "Angel"),
            [
                ("Angel".into(), "Angel".into(), "PROPN".into()),
                ("ángel".into(), "ángel".into(), "NOUN".into())
            ]
        );
        // An initial is mostly a name
        assert_eq!(summary(&dictionary, "D.")[0].2, "PROPN");
        // A word with a name of its spelling gets no other
        assert_eq!(dictionary.analyze("Rosa").len(), 2);
        // A lowercase word is a name rarely
        assert_eq!(summary(&dictionary, "rosa")[0].2, "NOUN");
    }

    #[test]
    fn words_of_the_extra_source_give_way() {
        let mut builder = Builder::new();
        builder.meta("{}");
        for (lemma, pos, form, feats, extra) in [
            ("fuera", "ADV", "fuera", "", false),
            ("juera", "INTJ", "juera", "", true),
            ("nava", "NOUN", "nava", "Gender=Fem|Number=Sing", true),
            ("nava", "NOUN", "navas", "Gender=Fem|Number=Plur", true),
            (
                "abrazar",
                "VERB",
                "abraza",
                "Mood=Imp|Number=Sing|Person=2|VerbForm=Fin",
                false,
            ),
            (
                "abrázala",
                "NOUN",
                "abrázala",
                "Gender=Fem|Number=Sing",
                true,
            ),
            (
                "fresar",
                "VERB",
                "fresa",
                "Mood=Imp|Number=Sing|Person=2|VerbForm=Fin",
                false,
            ),
            ("fresal", "NOUN", "fresal", "Gender=Masc|Number=Sing", true),
            (
                "fresal",
                "NOUN",
                "fresales",
                "Gender=Masc|Number=Plur",
                true,
            ),
        ] {
            builder.add_form(lemma, pos, form, feats).unwrap();
            if extra {
                builder.mark_extra(lemma, pos, form, feats).unwrap();
            }
        }
        for lemma in ["erisipela", "carapela", "sopela", "tomapela"] {
            for (form, feats) in [
                (lemma.to_owned(), "Gender=Fem|Number=Sing"),
                (format!("{lemma}s"), "Gender=Fem|Number=Plur"),
            ] {
                builder.add_form(lemma, "NOUN", &form, feats).unwrap();
                builder.mark_extra(lemma, "NOUN", &form, feats).unwrap();
            }
        }
        let dictionary = Dictionary::from_bytes(&builder.build().unwrap()).unwrap();
        assert_eq!(lemmas(&dictionary, "navas"), ["nava"]);
        // A colloquial spelling of a word of the main source goes first: `juera` is `fuera`
        assert_eq!(lemmas(&dictionary, "juera"), ["fuera"]);
        // A verb with clitics goes first too: `abrázala` is `abraza` + `la`
        assert_eq!(lemmas(&dictionary, "abrázala"), ["abrazar", "abrázala"]);
        assert_eq!(summary(&dictionary, "ABRÁZALA")[0].1, "abrazar");
        // unless its lemma is no such verb: `fresales` is no `fresa` + `les`
        assert_eq!(lemmas(&dictionary, "fresales")[0], "fresal");
        // With a capital letter a word of only the extra source is mostly a name, a word of the
        // main source is not
        for token in ["Navas", "NAVAS"] {
            let found = summary(&dictionary, token);
            assert_eq!((found[0].1.as_str(), found[0].2.as_str()), (token, "PROPN"));
            assert_eq!(found[1].1, "nava");
        }
        assert_eq!(summary(&dictionary, "Fuera")[0].2, "ADV");
        // A form of the extra source shares the cell of a main form with its features: `abniego`
        // keeps its stem, `abnego` its own
        let first =
            |person: &str| format!("Mood=Ind|Number=Sing|Person={person}|Tense=Pres|VerbForm=Fin");
        let mut builder = Builder::new();
        builder.meta("{}");
        builder
            .add_form("abnegar", "VERB", "abnegar", "VerbForm=Inf")
            .unwrap();
        for (form, person, extra) in [
            ("abnego", "1", false),
            ("abnega", "3", false),
            ("abniego", "1", true),
            ("abniega", "3", true),
        ] {
            builder
                .add_form("abnegar", "VERB", form, &first(person))
                .unwrap();
            if extra {
                (builder.mark_extra("abnegar", "VERB", form, &first(person))).unwrap();
            }
        }
        let dictionary = Dictionary::from_bytes(&builder.build().unwrap()).unwrap();
        for (word, form) in [("abniego", "abniega"), ("abnego", "abnega")] {
            let analysis = &dictionary.analyze(word)[0];
            assert_eq!(inflected(&dictionary, analysis, &[("Person", "3")]), form);
        }
        // A form of the extra source guesses no unknown word
        let guessed = dictionary.analyze_word("trapela", true);
        assert!(guessed.iter().all(|analysis| analysis.lemma != "trapela"));
    }

    #[test]
    fn forms_of_the_extra_source_part_no_lexeme_from_its_table_in_guessing() {
        // Three nouns of one table guess `trapela`, though one of them has a form of the extra
        // source and so a table of its own
        let mut builder = Builder::new();
        builder.meta("{}");
        for lemma in ["carapela", "sopela", "tomapela"] {
            for (form, feats) in [
                (lemma.to_owned(), "Gender=Fem|Number=Sing"),
                (format!("{lemma}s"), "Gender=Fem|Number=Plur"),
            ] {
                builder.add_form(lemma, "NOUN", &form, feats).unwrap();
            }
        }
        let feats = "Gender=Fem|Number=Sing";
        builder
            .add_form("sopela", "NOUN", "sopiela", feats)
            .unwrap();
        builder
            .mark_extra("sopela", "NOUN", "sopiela", feats)
            .unwrap();
        let dictionary = Dictionary::from_bytes(&builder.build().unwrap()).unwrap();
        assert_eq!(lemmas(&dictionary, "trapelas"), ["trapela"]);
        assert_eq!(lemmas(&dictionary, "sopiela"), ["sopela"]);
    }

    #[test]
    fn a_roman_letter_of_the_dictionary_is_a_number_too() {
        let dictionary = name_dictionary();
        let poses: Vec<String> = (summary(&dictionary, "X").into_iter())
            .map(|row| row.2)
            .collect();
        assert_eq!(poses, ["NUM", "PRON", "PROPN"]);
        assert_eq!(summary(&dictionary, "x")[0].2, "PRON");
    }

    #[test]
    fn exact_spelling_wins_over_other_accents() {
        let dictionary = dictionary();
        assert_eq!(lemmas(&dictionary, "mas"), ["mas"]);
        assert_eq!(lemmas(&dictionary, "más"), ["más"]);
        assert_eq!(lemmas(&dictionary, "publico"), ["publicar"]);
        assert_eq!(lemmas(&dictionary, "público"), ["público"]);
        assert_eq!(summary(&dictionary, "publicó")[0].0, "publicó");
    }

    #[test]
    fn word_absent_as_written_looks_through_accents() {
        let dictionary = dictionary();
        // A lost accent
        assert_eq!(lemmas(&dictionary, "camion"), ["camión"]);
        assert_eq!(summary(&dictionary, "camion")[0].0, "camión");
        // A moved accent gives all spellings of the key
        // A grave accent is no accent of Spanish: the word is not in the dictionary
        assert!(
            (dictionary.analyze("pùblico").iter()).all(|analysis| analysis.source == Source::Guess)
        );
        let all: Vec<String> = summary(&dictionary, "públicó")
            .into_iter()
            .map(|row| row.0)
            .collect();
        assert_eq!(all, ["publico", "público", "publicó"]);
        assert!(dictionary.is_known("camion") && dictionary.is_known("públicó"));
        // A tilde is no accent: n and ñ are different letters
        assert_eq!(lemmas(&dictionary, "ano"), ["ano"]);
        assert_eq!(lemmas(&dictionary, "año"), ["año"]);
    }

    #[test]
    fn lost_diaeresis() {
        let dictionary = dictionary();
        assert_eq!(summary(&dictionary, "pinguino")[0].0, "pingüino");
        assert_eq!(summary(&dictionary, "averigué")[0].0, "averigüé");
        assert_eq!(summary(&dictionary, "averigue")[0].0, "averigüé");
        assert!(dictionary.is_known("pinguino"));
        // A form with `gú` is no `gü`
        assert_eq!(summary(&dictionary, "ambigúes")[0].0, "ambigúes");
        assert_eq!(summary(&dictionary, "ambigues")[0].0, "ambigúes");
        assert!(!dictionary.is_known("guerra"));
    }

    #[test]
    fn normalizes_queries() {
        let dictionary = dictionary();
        // Combining marks after the letter, also in capitals
        assert_eq!(lemmas(&dictionary, "camio\u{301}n"), ["camión"]);
        assert_eq!(lemmas(&dictionary, "CAMIO\u{301}N")[0], "camión");
        assert_eq!(lemmas(&dictionary, "an\u{303}o"), ["año"]);
        assert_eq!(lemmas(&dictionary, "pingu\u{308}ino"), ["pingüino"]);
        // Invisible characters
        assert_eq!(lemmas(&dictionary, "ca\u{AD}sa"), ["casa"]);
        assert_eq!(lemmas(&dictionary, "\u{FEFF}casa\u{200B}"), ["casa"]);
        assert!(dictionary.is_known("ca\u{AD}sa"));
        assert!(dictionary.analyze_word("\u{AD}", true).is_empty());
        // A ligature of a PDF
        assert_eq!(normalized("\u{FB01}n"), "fin");
        assert_eq!(normalized("a\u{FB03}cio\u{FB06}"), "afficiost");
        // The dotless i with an acute of a PDF of LaTeX
        assert_eq!(normalized("magn\u{131}\u{301}\u{FB01}co"), "magnífico");
        // A mark on a letter that does not take it
        assert!(dictionary.analyze_word("cas\u{301}a", true).is_empty());
        assert_eq!(normalized("casa"), Cow::Borrowed("casa"));
        assert_eq!(normalized("camión"), Cow::Borrowed("camión"));
        // A lone mark has nothing to join
        assert_eq!(normalized("\u{301}a"), "\u{301}a");
    }

    #[test]
    fn counts_spellings_as_word_forms() {
        let dictionary = dictionary();
        // Every form of the table once: casa and casas, casar, camión, camiones, público, publico,
        // publicó, más, mas, pingüino, averigüé, ambigúes, año, ano, me, guiones, vi
        assert_eq!(dictionary.len(), 18);
    }

    #[test]
    fn long_spelling_goes_to_variants() {
        // An accent beyond the bits of the value of the automaton
        let word = format!("{}á", "a".repeat(45));
        let mut builder = Builder::new();
        builder.add_form(&word, "NOUN", &word, "").unwrap();
        let dictionary = Dictionary::from_bytes(&builder.build().unwrap()).unwrap();
        assert_eq!(lemmas(&dictionary, &word), std::slice::from_ref(&word));
        assert_eq!(dictionary.len(), 1);
    }

    #[test]
    fn empty_dictionary() {
        let bytes = Builder::new().build().unwrap();
        let dictionary = Dictionary::from_bytes(&bytes).unwrap();
        assert!(dictionary.is_empty());
        assert!(dictionary.analyze_word("casa", true).is_empty());
        assert!(!dictionary.is_known("casa"));
    }

    #[test]
    fn opens_files() {
        let dir = std::env::temp_dir().join(format!("esmorph-open-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("es.dict");
        std::fs::write(&path, bytes()).unwrap();
        let dictionary = Dictionary::open(&path).unwrap();
        assert_eq!(lemmas(&dictionary, "casas"), ["casa", "casar"]);
        // A copy and an analysis outlive the original
        let copy = dictionary.clone();
        drop(dictionary);
        assert_eq!(lemmas(&copy, "casas"), ["casa", "casar"]);
        assert!(matches!(
            Dictionary::open(dir.join("none")),
            Err(Error::Io(_))
        ));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn reads_static_data() {
        let data: &'static [u8] = Box::leak(bytes().into_boxed_slice());
        let dictionary = Dictionary::from_static(data).unwrap();
        assert_eq!(lemmas(&dictionary, "casas"), ["casa", "casar"]);
        assert!(Dictionary::from_static(&[]).is_err());
    }

    #[test]
    fn number_of_keys_is_verified() {
        // The footer of an automaton: the number of keys, the address of the root, a checksum
        let clean = bytes();
        let at = format::layout(&clean, true).unwrap().words.end - 20;
        let keys = u64::from_le_bytes(clean[at..at + 8].try_into().unwrap());
        let with_keys = |keys: u64| {
            let mut data = clean.clone();
            data[at..at + 8].copy_from_slice(&keys.to_le_bytes());
            Dictionary::from_bytes(&with_checksum(data))
        };
        let dictionary = with_keys(keys).unwrap();
        assert_eq!(dictionary.words.len() as u64, keys);
        assert!(dictionary.verify().is_ok());
        let fewer = with_keys(keys - 1).unwrap();
        assert!(fewer.verify().is_err());
        assert!(with_keys(u64::MAX).is_err());
    }

    #[test]
    fn verified_automata_never_panic() {
        // A damaged automaton with the checksum written anew loads: `verify` rejects every one on
        // which the analysis of the words and of guessed words would panic
        let clean = bytes();
        let layout = format::layout(&clean, true).unwrap();
        let words: Vec<String> = (FORMS.iter())
            .flat_map(|&(_, _, form, _)| {
                [form.to_owned(), format!("zz{form}"), form.to_uppercase()]
            })
            .collect();
        let analyze = |dictionary: &Dictionary| {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                for word in &words {
                    let _ = dictionary.analyze(word);
                    let _ = dictionary.is_known(word);
                }
            }))
            .is_ok()
        };
        let (mut rejected, mut caught) = (0, 0);
        for at in layout.words.clone().chain(layout.guesses.clone()) {
            for flip in [0x01, 0x02, 0x04, 0x08, 0x10, 0x20, 0x40, 0x80, 0xFF] {
                let mut damaged = clean.clone();
                damaged[at] ^= flip;
                let Ok(dictionary) = Dictionary::from_bytes(&with_checksum(damaged)) else {
                    continue;
                };
                if dictionary.verify().is_err() {
                    rejected += 1;
                    caught += usize::from(!analyze(&dictionary));
                    continue;
                }
                assert!(analyze(&dictionary), "byte {at} ^ {flip:#04x}");
            }
        }
        assert!(caught > 0 && rejected >= caught, "{rejected} {caught}");
        assert!(Dictionary::from_bytes(&clean).unwrap().verify().is_ok());
    }

    #[test]
    fn damaged_files_never_panic() {
        // Any byte of any section, with the checksum written anew so the checks of the sections are
        // reached; the automata are left out: only the checksum catches damage in them
        let clean = bytes();
        let layout = format::layout(&clean, true).unwrap();
        let automata = |at: &usize| layout.words.contains(at) || layout.guesses.contains(at);
        for at in (16..clean.len()).filter(|at| !automata(at)) {
            for flip in [0x01, 0x10, 0xFF] {
                let mut damaged = clean.clone();
                damaged[at] ^= flip;
                let Ok(dictionary) = Dictionary::from_bytes(&with_checksum(damaged)) else {
                    continue;
                };
                for &(_, _, form, _) in FORMS {
                    let _ = dictionary.analyze(form);
                    let _ = dictionary.is_known(form);
                }
            }
        }
    }
}

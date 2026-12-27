//! Python module `esmorph._esmorph`

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::ffi::OsString;
use std::fs::File;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{ErrorKind, Read};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, TryLockError, Weak};
use std::time::SystemTime;

use pyo3::create_exception;
use pyo3::exceptions::{
    PyAttributeError, PyLookupError, PyOSError, PyOverflowError, PyTypeError, PyValueError,
};
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{
    PyBool, PyByteArray, PyBytes, PyDict, PyFloat, PyInt, PyIterator, PyList, PyString, PyTuple,
    PyWeakrefMethods, PyWeakrefReference,
};

/// Tokens of one word that take the words of their analysis, by their indices, and the words
type TokenWords = Vec<(usize, Vec<String>)>;

/// Whether a document has heads or enhanced dependencies: they refer to the numbers of its words,
/// which other words would change
fn fixed_ids(document: &Bound<'_, PyAny>) -> PyResult<bool> {
    let py = document.py();
    for name in [&PyString::intern(py, "head"), &PyString::intern(py, "deps")] {
        let column = document.call_method1(PyString::intern(py, "column"), (name,))?;
        for value in column.try_iter()? {
            if !value?.is_none() {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// The words of a document that keep their token whole: they have XPOS or MISC beyond the spaces
/// around a token, which other words would lose
fn kept_words(document: &Bound<'_, PyAny>, count: usize) -> PyResult<Vec<bool>> {
    let py = document.py();
    let mut kept = vec![false; count];
    for name in [&PyString::intern(py, "xpos"), &PyString::intern(py, "misc")] {
        let column = document.call_method1(PyString::intern(py, "column"), (name,))?;
        for (word, value) in column.try_iter()?.enumerate() {
            let value = value?;
            if value.is_none() || word >= count {
                continue;
            }
            let text: String = value.extract()?;
            if name.to_str()? == "xpos" || text.split('|').any(|entry| !esmorph::space_entry(entry))
            {
                kept[word] = true;
            }
        }
    }
    Ok(kept)
}

/// How many words `analyze_many` and `lemmatize` read and analyze at a time without the GIL: the
/// input is not copied whole, and Ctrl+C is checked between the chunks
const CHUNK: usize = 8192;
/// `errno` of an invalid argument, the same on POSIX and in the C runtime of Windows
const EINVAL: i32 = 22;

/// Dictionaries loaded in the process
static LOADED: Mutex<LoadedFiles> = Mutex::new(LoadedFiles {
    files: Vec::new(),
    last: None,
});
/// The analyzer of the dictionary of the package that pickle restores: one for the process
static PACKAGE: PyOnceLock<Py<Analyzer>> = PyOnceLock::new();
/// Analyzers of dictionary files that pickle saved or restored, by path; a weak reference lets an
/// analyzer go with its file
static FILES: Mutex<BTreeMap<PathBuf, Py<PyWeakrefReference>>> = Mutex::new(BTreeMap::new());
/// Analyzers with own words that pickle saved or restored: the path that pickle keeps, the words
/// and a weak reference
static OWN: Mutex<Vec<OwnAnalyzer>> = Mutex::new(Vec::new());
/// Analyzers with own words that unpickling made, kept: a worker of a pool unpickles the analyzer
/// of every task, and making it anew takes long
static KEPT: Mutex<VecDeque<Py<Analyzer>>> = Mutex::new(VecDeque::new());
/// How many analyzers with own words unpickling keeps
const KEPT_ANALYZERS: usize = 2;
/// The functions that restore an analysis and an analyzer from pickle
static RESTORE_ANALYSIS: PyOnceLock<Py<PyAny>> = PyOnceLock::new();
static RESTORE_ANALYZER: PyOnceLock<Py<PyAny>> = PyOnceLock::new();
static RESTORE_ANALYSES_ANALYZER: PyOnceLock<Py<PyAny>> = PyOnceLock::new();

/// The data of a mutex, taken only by a thread attached to the interpreter: fork waits for attached
/// threads, so no process starts with a lock of a thread it does not have
fn lock<'a, T>(py: Python<'_>, mutex: &'a Mutex<T>) -> MutexGuard<'a, T> {
    loop {
        match mutex.try_lock() {
            Ok(guard) => return guard,
            Err(TryLockError::Poisoned(poisoned)) => return poisoned.into_inner(),
            Err(TryLockError::WouldBlock) => py.detach(std::thread::yield_now),
        }
    }
}

/// The value of a cell, made before the cell is taken: `get_or_init` takes it detached from the
/// interpreter, and a process forked meanwhile would wait for the busy cell forever. PyO3 has such
/// cells in `intern!` and in a path given to Python, so neither is used
fn once<'a, T>(
    py: Python<'_>,
    cell: &'a PyOnceLock<T>,
    make: impl FnOnce() -> PyResult<T>,
) -> PyResult<&'a T> {
    if let Some(known) = cell.get(py) {
        return Ok(known);
    }
    let made = make()?;
    // The value of another thread that was first stays
    let _ = cell.set(py, made);
    Ok(cell.get(py).expect("the cell is set"))
}

/// A dictionary file that analyzers share, with the tables of its tags
struct DictionaryFile {
    dictionary: Arc<esmorph::Dictionary>,
    tags: Vec<Arc<Tag>>,
    /// Numbers of the tags, for unpickling
    tag_numbers: HashMap<Arc<Tag>, u16>,
    /// The part of speech and the features of every tag for pickle, made once
    tag_strings: PyOnceLock<Vec<(Py<PyString>, Py<PyString>)>>,
    /// Values of every feature of the dictionary; a value that lists several (`Acc,Nom`) gives
    /// each of them too
    features: BTreeMap<String, BTreeSet<String>>,
    /// `Dictionary::verify` has passed
    verified: AtomicBool,
}

impl DictionaryFile {
    fn new(dictionary: esmorph::Dictionary) -> Self {
        let tags: Vec<Arc<Tag>> = dictionary
            .ud_tags()
            .map(|tag| {
                Arc::new(Tag {
                    pos: tag.pos().to_owned(),
                    feats: tag.feats_string(),
                })
            })
            .collect();
        let mut features: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for tag in dictionary.ud_tags() {
            for (name, value) in tag.feats() {
                let values = features.entry(name.to_owned()).or_default();
                values.insert(value.to_owned());
                values.extend(value.split(',').map(str::to_owned));
            }
        }
        let tag_numbers = (tags.iter().enumerate())
            .filter_map(|(ud, tag)| Some((Arc::clone(tag), u16::try_from(ud).ok()?)))
            .collect();
        DictionaryFile {
            dictionary: Arc::new(dictionary),
            tags,
            tag_numbers,
            tag_strings: PyOnceLock::new(),
            features,
            verified: AtomicBool::new(false),
        }
    }

    /// Verifies the dictionary, once
    fn verify(&self) -> Result<(), esmorph::Error> {
        if !self.verified.load(Ordering::Relaxed) {
            self.dictionary.verify()?;
            self.verified.store(true, Ordering::Relaxed);
        }
        Ok(())
    }
}

/// The dictionaries of the files that analyzers use, and the last one taken: it stays loaded
/// without analyzers, or an analyzer made for one call would load it every time
struct LoadedFiles {
    files: Vec<(FileKey, Weak<DictionaryFile>)>,
    last: Option<Arc<DictionaryFile>>,
}

/// A file as it is now: a file replaced or written again is another one
#[derive(Clone, PartialEq, Eq)]
struct FileKey {
    id: FileId,
    size: u64,
    modified: Option<SystemTime>,
    created: Option<SystemTime>,
}

/// The device and the number of the file: a symbolic link leads to the same file
#[cfg(unix)]
type FileId = (u64, u64);

#[cfg(not(unix))]
type FileId = PathBuf;

impl FileKey {
    fn new(path: &Path) -> Option<Self> {
        let metadata = std::fs::metadata(path).ok()?;
        #[cfg(unix)]
        let id = {
            use std::os::unix::fs::MetadataExt;
            (metadata.dev(), metadata.ino())
        };
        #[cfg(not(unix))]
        let id = std::fs::canonicalize(path).ok()?;
        Some(FileKey {
            id,
            size: metadata.len(),
            modified: metadata.modified().ok(),
            created: metadata.created().ok(),
        })
    }
}

/// The dictionary of the file `key` that the process has; `loaded` becomes it if there is none
fn shared_file(
    py: Python<'_>,
    key: &FileKey,
    loaded: Option<Arc<DictionaryFile>>,
) -> Option<Arc<DictionaryFile>> {
    let mut known = lock(py, &LOADED);
    let found = (known.files.iter())
        .find(|(file, _)| file == key)
        .and_then(|(_, dictionary)| dictionary.upgrade());
    let dictionary = match found {
        Some(dictionary) => dictionary,
        None => {
            let loaded = loaded?;
            (known.files).retain(|(_, dictionary)| dictionary.strong_count() > 0);
            known.files.push((key.clone(), Arc::downgrade(&loaded)));
            loaded
        }
    };
    let previous = known.last.replace(Arc::clone(&dictionary));
    // Another dictionary is let go after the lock: freeing it takes a while
    drop(known);
    drop(previous);
    Some(dictionary)
}

create_exception!(
    esmorph,
    FormNotFoundError,
    PyLookupError,
    "The lexeme has no form with the requested features"
);

/// Part of speech and features of a UD tag as text, shared by all analyses with this tag
#[derive(PartialEq, Eq, Hash)]
struct Tag {
    pos: String,
    feats: String,
}

impl Tag {
    fn pairs(&self) -> impl Iterator<Item = (&str, &str)> {
        self.feats
            .split('|')
            .filter_map(|feat| feat.split_once('='))
    }
}

/// The analyzer of the analyses of one thread. Analyses hold their analyzer through the handle of
/// their thread: in Python without the GIL a reference count of a shared object that several
/// threads change slows the analysis several times
struct Handle {
    analyzer: Py<Analyzer>,
}

/// How many handles a thread keeps: a thread uses few analyzers by turns, and a long list would
/// make unpickling thousands of analyses quadratic
const HANDLE_SLOTS: usize = 4;

/// Handles of the analyzers of a thread: the address of the analyzer object and a weak reference,
/// so a handle lives as long as its analyses and does not keep the analyzer longer; a new handle
/// takes the place of a dead one or the next place in turn
struct Handles {
    slots: [(usize, Weak<Handle>); HANDLE_SLOTS],
    next: usize,
}

thread_local! {
    static HANDLES: RefCell<Handles> = const {
        RefCell::new(Handles {
            slots: [const { (0, Weak::new()) }; HANDLE_SLOTS],
            next: 0,
        })
    };
}

/// The tag of an analysis: the number of a tag of the dictionary of its analyzer, whose objects it
/// shares, or its own for an analysis pickled with another dictionary
enum AnalysisTag {
    Dictionary(u16),
    Own(Box<Tag>),
}

/// Analysis of a word form
///
/// Description:
///     Analyses are immutable and hashable; they are compared without the probability, so an
///     analysis equals its form from forms(). An analysis keeps its analyzer; pickle saves the
///     path of its dictionary, and unpickling takes the analyzer of that path the process has
///     loaded, or the dictionary of the package if the file is gone
///
/// Attributes:
///     word (str): The word form as the dictionary spells it, with its accents, the standard
///         word of a colloquial spelling (`trabajado` of `trabajao`); a verb with clitics as
///         written, in lower case; a token of the rules as written
///     lemma (str): The lemma
///     pos (str): The part of speech of Universal Dependencies
///     feats (dict[str, str]): The Universal Dependencies features
///     prob (float): Share of the analysis among the analyses of the word, by the counts of
///         treebanks; for a word they did not see equal, unless it is a form of several verbs
///         they saw in other forms; of analyze_sentence - the score of the context model in the
///         sentence
///     words (tuple[str, ...]): Words of the token: a verb and its clitics, the words of a
///         contraction, a number and its sign or unit, or the word itself; the analysis describes
///         the first of them
///     source (str): Where the analysis comes from: "dictionary", "clitics" for a verb of the
///         dictionary with clitics, "rule" for a token out of the dictionary (punctuation, a
///         symbol, a number, a Roman numeral, a name) and for the name or the Roman numeral of a
///         word with a capital letter that the dictionary has, "guess" for a guessed lowercase word
///     diminutive_of (str | None): The word of which the lemma is a diminutive, as Wiktionary
///         gives it in the first sense of the word: "casita" and "casitas" are of "casa",
///         "poquito" of "poco"; None for another word and for a diminutive that is mostly a word
///         of its own ("señorita", "granito")
///
/// Example:
///     >>> from esmorph import Analyzer
///     >>> analysis = Analyzer().analyze("camion")[0]
///     >>> analysis.word, analysis.lemma, analysis.pos, analysis.feats
///     ('camión', 'camión', 'NOUN', {'Gender': 'Masc', 'Number': 'Sing'})
///     >>> analysis = Analyzer().analyze("dámelo")[0]
///     >>> analysis.lemma, analysis.pos, analysis.words
///     ('dar', 'VERB', ('da', 'me', 'lo'))
///     >>> Analyzer().analyze("casitas")[0].diminutive_of
///     'casa'
#[pyclass(frozen, module = "esmorph")]
struct Analysis {
    #[pyo3(get)]
    word: String,
    #[pyo3(get)]
    lemma: String,
    #[pyo3(get)]
    prob: f64,
    #[pyo3(get)]
    source: &'static str,
    tag: AnalysisTag,
    /// Words of a token of several; empty for one word
    words: Vec<String>,
    /// The analyzer that gave the analysis, through the handle of a thread: its dictionary has
    /// the forms of the lexeme
    handle: Arc<Handle>,
    /// The form of the inflection table of the analysis; an unpickled analysis finds it on first use
    entry: OnceLock<Option<esmorph::Entry>>,
}

impl Analysis {
    /// Part of speech and features of the analysis
    fn tag(&self) -> &Tag {
        match &self.tag {
            AnalysisTag::Dictionary(ud) => &self.handle.analyzer.get().file.tags[usize::from(*ud)],
            AnalysisTag::Own(tag) => tag,
        }
    }

    /// Number of the tag in the dictionary of the analyzer; `None` if it has no such tag
    fn ud(&self) -> Option<u16> {
        match self.tag {
            AnalysisTag::Dictionary(ud) => Some(ud),
            AnalysisTag::Own(_) => None,
        }
    }

    /// The analysis as the core has it: the forms of its lexeme come from it. An analysis of a
    /// lexeme that the dictionary does not have (pickled with another one) has none
    fn core(&self) -> Option<esmorph::Analysis> {
        let source = source(self.source)?;
        let ud = self.ud()?;
        let entry = *self.entry.get_or_init(|| self.find_entry(ud, source));
        if entry.is_none() && source != esmorph::Source::Rule {
            return None;
        }
        Some(esmorph::Analysis::new(
            self.word.clone(),
            self.lemma.clone(),
            ud,
            self.prob,
            source,
            entry,
            self.words.clone(),
        ))
    }

    /// The form of the table of an unpickled analysis: the one of the same analysis in the
    /// dictionary of its analyzer
    fn find_entry(&self, ud: u16, source: esmorph::Source) -> Option<esmorph::Entry> {
        let dictionary = &self.handle.analyzer.get().dictionary;
        // The lemma of a name may differ in case: `Madrid` of the token `madrid`
        let lemma = self.lemma.to_lowercase();
        (dictionary.analyze(&self.word).into_iter())
            .find(|analysis| {
                analysis.lemma.to_lowercase() == lemma
                    && analysis.ud == ud
                    && analysis.words == self.words
                    && analysis.source == source
            })
            .and_then(|analysis| analysis.entry)
            // A guessed form is a guess of its lexeme, not of its word: `blorpeás` of `blorpear`
            .or_else(|| {
                if source != esmorph::Source::Guess {
                    return None;
                }
                (dictionary.analyze(&self.lemma).into_iter())
                    .flat_map(|analysis| dictionary.forms(&analysis))
                    .find(|form| {
                        form.word == self.word
                            && form.ud == ud
                            && form.source == source
                            && form.lemma.to_lowercase() == lemma
                    })
                    .and_then(|form| form.entry)
            })
    }
}

/// The source of an analysis by its name
fn source(name: &str) -> Option<esmorph::Source> {
    [
        esmorph::Source::Dictionary,
        esmorph::Source::Clitics,
        esmorph::Source::Rule,
        esmorph::Source::Guess,
    ]
    .into_iter()
    .find(|source| source.as_str() == name)
}

#[pymethods]
impl Analysis {
    #[getter]
    fn pos(&self) -> &str {
        &self.tag().pos
    }

    #[getter]
    fn feats<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
        let feats = PyDict::new(py);
        for (name, value) in self.tag().pairs() {
            feats.set_item(name, value)?;
        }
        Ok(feats)
    }

    #[getter]
    fn words<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyTuple>> {
        if self.words.is_empty() {
            PyTuple::new(py, [&self.word])
        } else {
            PyTuple::new(py, &self.words)
        }
    }

    #[getter]
    fn diminutive_of(&self) -> Option<String> {
        let analyzer = self.handle.analyzer.get();
        (analyzer.dictionary)
            .diminutive(&self.lemma, &self.tag().pos)
            .map(str::to_owned)
    }

    /// Forms of the lexeme
    ///
    /// Description:
    ///     The lemma, then the forms in the order of the paradigm: the infinitive, the gerund,
    ///     the participles, the finite forms by mood, tense, number and person; for a noun or an
    ///     adjective by number and gender. The probability of every form is 1. A verb with
    ///     clitics gives the forms of its verb, without clitics; an analysis of a rule is its
    ///     only form
    ///
    /// Returns:
    ///     list[Analysis]: The forms
    ///
    /// Example:
    ///     >>> from esmorph import Analyzer
    ///     >>> [form.word for form in Analyzer().analyze("gatos")[0].forms()]
    ///     ['gato', 'gata', 'gatos', 'gatas']
    fn forms(&self, py: Python<'_>) -> PyResult<Vec<Py<Analysis>>> {
        let Some(found) = self.core() else {
            return Ok(Vec::new());
        };
        let analyzer = self.handle.analyzer.get();
        analyzer.convert(py, &self.handle, analyzer.dictionary.forms(&found))
    }

    /// The form with the given features
    ///
    /// Description:
    ///     Of the forms of the lexeme with the given UD features, the one that keeps most of the
    ///     other features of the analysis: "gata" in the plural is "gatas". An infinitive or a
    ///     gerund asked for a tense, a mood, a person or a number gives a finite form. A variant
    ///     (a form of vos, an old spelling) comes only from a variant
    ///
    /// Arguments:
    ///     **feats (str): UD features and their values: Number="Plur", Tense="Past"
    ///
    /// Returns:
    ///     str: The word form as the dictionary spells it
    ///
    /// Raises:
    ///     FormNotFoundError: If the lexeme has no form with these features, or the dictionary has
    ///         no lexeme of the analysis
    ///     ValueError: If the dictionary has no such feature or value
    ///     TypeError: If a value is not a string
    ///
    /// Example:
    ///     >>> from esmorph import Analyzer
    ///     >>> morph = Analyzer()
    ///     >>> morph.analyze("gata")[0].inflect(Number="Plur")
    ///     'gatas'
    ///     >>> morph.analyze("hablar")[0].inflect(Tense="Past", Person="3", Number="Plur")
    ///     'hablaron'
    #[pyo3(signature = (**feats))]
    fn inflect(&self, py: Python<'_>, feats: Option<&Bound<'_, PyDict>>) -> PyResult<String> {
        let analyzer = self.handle.analyzer.get();
        let mut requested: Vec<(String, String)> = Vec::new();
        for (name, value) in feats.into_iter().flatten() {
            let name: String = name.extract()?;
            let Ok(value) = value.cast::<PyString>() else {
                return Err(type_error(
                    &format!("The value of the feature {name} must be a string"),
                    &value,
                ));
            };
            // The parts of a value with several are in the order of letters: `Acc,Nom`
            let given = value.to_str()?;
            let mut parts: Vec<&str> = given.split(',').collect();
            parts.sort_unstable();
            let value = parts.join(",");
            let Some(values) = analyzer.file.features.get(&name) else {
                return Err(PyValueError::new_err(format!(
                    "Unknown UD feature {name}; the dictionary has {}",
                    listed(analyzer.file.features.keys())
                )));
            };
            if !values.contains(&value) {
                return Err(PyValueError::new_err(format!(
                    "Unknown value of the feature {name}: {given}; the dictionary has {}",
                    listed(values)
                )));
            }
            requested.push((name, value));
        }
        requested.sort();
        let pairs: Vec<(&str, &str)> = requested
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
            .collect();
        let Some(core) = self.core() else {
            return Err(FormNotFoundError::new_err(format!(
                "The dictionary of the analyzer has no lexeme of {}",
                py_repr(py, &self.word)?
            )));
        };
        if let Some(form) = analyzer.dictionary.inflect(&core, &pairs) {
            return Ok(form.word);
        }
        let feats: Vec<String> = requested
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect();
        Err(FormNotFoundError::new_err(format!(
            "The lexeme of {} has no form {}",
            py_repr(py, &self.word)?,
            feats.join("|")
        )))
    }

    fn __repr__(&self, py: Python<'_>) -> PyResult<String> {
        Ok(format!(
            "Analysis(word={}, lemma={}, pos={}, feats={}, prob={}, words={}, source={})",
            py_repr(py, &self.word)?,
            py_repr(py, &self.lemma)?,
            py_repr(py, &self.tag().pos)?,
            self.feats(py)?.repr()?,
            // Six significant digits: a tiny probability is not 0.000000
            PyFloat::new(
                py,
                format!("{:.5e}", self.prob).parse().unwrap_or(self.prob)
            )
            .repr()?,
            self.words(py)?.repr()?,
            py_repr(py, self.source)?
        ))
    }

    /// The type is checked here: PyO3 would make an error of it, and the first one takes a cell (see [`once`])
    fn __eq__(&self, other: &Bound<'_, PyAny>) -> Py<PyAny> {
        let py = other.py();
        let Ok(other) = other.cast::<Self>() else {
            return py.NotImplemented();
        };
        let other = other.get();
        let equal = self.word == other.word
            && self.lemma == other.lemma
            && self.tag() == other.tag()
            && self.words == other.words
            && self.source == other.source;
        PyBool::new(py, equal).to_owned().into_any().unbind()
    }

    fn __hash__(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        (
            &self.word,
            &self.lemma,
            self.tag(),
            &self.words,
            self.source,
        )
            .hash(&mut hasher);
        hasher.finish()
    }

    fn __copy__(slf: Bound<'_, Self>) -> Bound<'_, Self> {
        slf
    }

    fn __deepcopy__<'py>(slf: Bound<'py, Self>, _memo: &Bound<'py, PyAny>) -> Bound<'py, Self> {
        slf
    }

    fn __reduce__<'py>(&self, py: Python<'py>) -> PyResult<(Bound<'py, PyAny>, AnalysisState)> {
        let analyzer = &self.handle.analyzer;
        // One object for every string that analyses share: pickle writes it once
        let (pos, feats) = match &self.tag {
            AnalysisTag::Dictionary(ud) => {
                let (pos, feats) = &Analyzer::tag_strings(analyzer.bind(py))?[usize::from(*ud)];
                (pos.clone_ref(py), feats.clone_ref(py))
            }
            AnalysisTag::Own(tag) => (
                PyString::new(py, &tag.pos).unbind(),
                PyString::new(py, &tag.feats).unbind(),
            ),
        };
        Ok((
            restorer(py, &RESTORE_ANALYSIS, "_analysis")?,
            (
                self.word.clone(),
                self.lemma.clone(),
                pos,
                feats,
                self.prob,
                self.words.clone(),
                PyString::intern(py, self.source).unbind(),
                // Pickle keeps the analyzer once for all the analyses of a list
                Some(Analyzer::saved_for_analyses(analyzer.bind(py))?.into_any()),
                (self.entry.get())
                    .map(|&entry| saved_entry(analyzer.get().dictionary.checksum(), entry)),
                analyzer.get().verified.load(Ordering::Relaxed),
            ),
        ))
    }
}

/// The form of the table of an analysis in pickle, if known: the checksum of the dictionary in
/// the high 32 bits, the table and the form in the low ones, all ones for no table
type SavedEntry = Option<u64>;

const NO_ENTRY: u64 = 0xFFFF_FFFF;

fn saved_entry(checksum: u32, entry: Option<esmorph::Entry>) -> u64 {
    let low = entry.map_or(NO_ENTRY, |entry| {
        u64::from(entry.table) << 16 | u64::from(entry.form)
    });
    u64::from(checksum) << 32 | low
}

/// The path of a dictionary that pickle saves (`None` for the dictionary of the package) or, for an
/// analysis, the analyzer itself
type SavedPath = Option<Py<PyAny>>;

/// Arguments of `_analysis`: the fields of an analysis and the path of its dictionary for pickle
type AnalysisState = (
    String,
    String,
    Py<PyString>,
    Py<PyString>,
    f64,
    Vec<String>,
    Py<PyString>,
    SavedPath,
    SavedEntry,
    bool,
);

/// Restores an analysis from pickle with the analyzer of `path` (`None` for the dictionary of the
/// package), verified with `verify`; if that file cannot be read, with the dictionary of the
/// package. The form of its table is taken from `entry` if that is for the same dictionary,
/// otherwise found on first use
#[pyfunction]
#[pyo3(signature = (word, lemma, pos, feats, prob, words, source, path=None, entry=None, verify=false))]
#[allow(clippy::too_many_arguments)]
fn _analysis(
    py: Python<'_>,
    word: String,
    lemma: String,
    pos: String,
    feats: String,
    prob: f64,
    words: Vec<String>,
    source: &str,
    path: Option<&Bound<'_, PyAny>>,
    entry: SavedEntry,
    verify: bool,
) -> PyResult<Py<Analysis>> {
    let Some(source) = self::source(source).map(esmorph::Source::as_str) else {
        return Err(PyValueError::new_err(format!(
            "Unknown source of an analysis: {source}"
        )));
    };
    // The analyzer restored by pickle, its description, or the path of its dictionary in a pickle
    // of an earlier version
    let analyzer = match path {
        Some(path) => match (path.cast::<Analyzer>(), path.cast::<SavedAnalyzer>()) {
            (Ok(analyzer), _) => analyzer.clone().unbind(),
            (_, Ok(saved)) => {
                let saved = saved.get();
                _analyses_analyzer(
                    py,
                    saved.path.clone().map(PathBuf::from),
                    saved.verify.load(Ordering::Relaxed),
                    saved.words.as_ref().map(|words| words.bind(py).as_any()),
                )?
            }
            _ => _analyses_analyzer(py, Some(path.extract()?), verify, None)?,
        },
        None => _analyses_analyzer(py, None, verify, None)?,
    }
    .into_bound(py);
    // The tag of the dictionary is shared by its analyses
    let this = analyzer.get();
    let tag = Tag { pos, feats };
    // A pickle of an earlier version may have the features in another order: those of ordinals
    // had `Number` last
    let ud = (this.file.tag_numbers.get(&tag).copied()).or_else(|| {
        let mut feats: Vec<&str> = tag.feats.split('|').collect();
        feats.sort_by_cached_key(|feat| feat.split('=').next().unwrap_or_default().to_lowercase());
        let sorted = Tag {
            pos: tag.pos.clone(),
            feats: feats.join("|"),
        };
        this.file.tag_numbers.get(&sorted).copied()
    });
    let handle = Analyzer::handle(&analyzer);
    let tag = match ud {
        Some(ud) => AnalysisTag::Dictionary(ud),
        None => AnalysisTag::Own(Box::new(tag)),
    };
    // The form of its table, unless pickle has it for this dictionary, is found on first use:
    // unpickling a list of analyses stays cheap
    let entry = match entry {
        _ if ud.is_none() => OnceLock::from(None),
        Some(saved) if saved >> 32 == u64::from(this.dictionary.checksum()) => {
            let low = saved & NO_ENTRY;
            OnceLock::from(
                (low != NO_ENTRY).then_some(esmorph::Entry::new((low >> 16) as u16, low as u16)),
            )
        }
        _ => OnceLock::new(),
    };
    untracked(
        py,
        Analysis {
            word,
            lemma,
            prob,
            source,
            tag,
            words,
            handle,
            entry,
        },
    )
}

/// Restores an analyzer from pickle: the analyzer of the dictionary of the package or of the file
/// at `path`, with own words `words`, that the process has, otherwise a new one; `verify` - the
/// dictionary is verified
#[pyfunction]
#[pyo3(signature = (path=None, verify=false, words=None))]
fn _analyzer(
    py: Python<'_>,
    path: Option<PathBuf>,
    verify: bool,
    words: Option<&Bound<'_, PyAny>>,
) -> PyResult<Py<Analyzer>> {
    if let Some(analyzer) = known_own(py, &path, verify, words)? {
        return Ok(analyzer);
    }
    let words = saved_words(words)?;
    if words.is_empty() {
        return shared(py, path, verify);
    }
    with_own_words(py, path, verify, words)
}

/// The analyzer with own words of the dictionary of the package or of the file at `path` that the
/// process has, found by the text of its words in pickle: the text is read only for a new one
fn known_own(
    py: Python<'_>,
    path: &Option<PathBuf>,
    verify: bool,
    words: Option<&Bound<'_, PyAny>>,
) -> PyResult<Option<Py<Analyzer>>> {
    let Some(text) = words.and_then(|words| words.cast::<PyString>().ok()) else {
        return Ok(None);
    };
    let known: Vec<Bound<'_, Analyzer>> = lock(py, &OWN)
        .iter()
        .filter(|own| own.path == *path)
        .filter_map(|own| own.analyzer.bind(py).upgrade())
        .filter_map(|analyzer| analyzer.cast_into::<Analyzer>().ok())
        .collect();
    // The texts are compared after the lock: making one runs code of Python
    for analyzer in known {
        if analyzer.get().words_text(py)?.bind(py).as_any().eq(text)? {
            verified(&analyzer, verify)?;
            return Ok(Some(analyzer.unbind()));
        }
    }
    Ok(None)
}

/// An analyzer with own words that pickle saved or restored: the path that pickle keeps (`None`
/// for the dictionary of the package) and the words identify it
struct OwnAnalyzer {
    path: Option<PathBuf>,
    words: Arc<OwnWordList>,
    analyzer: Py<PyWeakrefReference>,
}

/// The analyzer with own words `words` of the dictionary of the package or of the file at `path`
/// that the process has, otherwise a new one, kept for later unpickling
fn with_own_words(
    py: Python<'_>,
    path: Option<PathBuf>,
    verify: bool,
    words: OwnWordList,
) -> PyResult<Py<Analyzer>> {
    let found = lock(py, &OWN)
        .iter()
        .filter(|own| own.path == path && *own.words == words)
        .find_map(|own| own.analyzer.bind(py).upgrade());
    let analyzer = match found {
        Some(analyzer) => analyzer.cast_into::<Analyzer>()?,
        None => {
            // The analyzer is made without the lock: adding many words lets other threads run
            let analyzer = Bound::new(py, Analyzer::create(py, path, verify, words)?)?;
            Analyzer::saved_path(&analyzer)?;
            let mut kept = lock(py, &KEPT);
            let dropped = (kept.len() == KEPT_ANALYZERS)
                .then(|| kept.pop_front())
                .flatten();
            kept.push_back(analyzer.clone().unbind());
            // An analyzer is let go after the lock: freeing it runs code of Python
            drop(kept);
            drop(dropped);
            analyzer
        }
    };
    verified(&analyzer, verify)?;
    Ok(analyzer.unbind())
}

/// The analyzer of analyses in pickle: kept once for all the analyses of a list, it restores the
/// analyzer of the dictionary of the package or of the file at `path` with its own words, and if
/// that file cannot be read, the analyzer of the dictionary of the package
#[pyclass(frozen, module = "esmorph")]
struct SavedAnalyzer {
    /// A string, as a path of `pathlib` of one system does not unpickle on another
    path: Option<OsString>,
    /// Set when the analyzer is verified, also after the first pickle
    verify: AtomicBool,
    /// The own words of the analyzer as pickle keeps them, one object for all its analyses
    words: Option<Py<PyString>>,
}

#[pymethods]
impl SavedAnalyzer {
    fn __reduce__<'py>(
        &self,
        py: Python<'py>,
    ) -> PyResult<(Bound<'py, PyAny>, Bound<'py, PyTuple>)> {
        let restore = restorer(py, &RESTORE_ANALYSES_ANALYZER, "_analyses_analyzer")?;
        let (path, verify) = (self.path.clone(), self.verify.load(Ordering::Relaxed));
        // Without own words the arguments are those of earlier versions
        let state = match &self.words {
            Some(words) => (path, verify, words.clone_ref(py)).into_pyobject(py)?,
            None => (path, verify).into_pyobject(py)?,
        };
        Ok((restore, state))
    }
}

/// Restores the analyzer of analyses from pickle, as `SavedAnalyzer` describes it
#[pyfunction]
#[pyo3(signature = (path=None, verify=false, words=None))]
fn _analyses_analyzer(
    py: Python<'_>,
    path: Option<PathBuf>,
    verify: bool,
    words: Option<&Bound<'_, PyAny>>,
) -> PyResult<Py<Analyzer>> {
    if let Some(analyzer) = known_own(py, &path, verify, words)? {
        return Ok(analyzer);
    }
    let words = saved_words(words)?;
    let restore = |path: Option<PathBuf>| match words.is_empty() {
        true => shared(py, path, verify),
        false => with_own_words(py, path, verify, words.clone()),
    };
    let Some(path) = path else {
        return restore(None);
    };
    match restore(Some(path.clone())) {
        Ok(analyzer) => Ok(analyzer),
        // A file that is gone or of another version of the format: the dictionary of the package
        Err(err) if err.is_instance_of::<PyOSError>(py) || other_version(&path) => restore(None),
        Err(err) => Err(err),
    }
}

/// Whether the file is a dictionary of another version of the format
fn other_version(path: &Path) -> bool {
    let mut header = [0; 12];
    (File::open(path).and_then(|mut file| file.read_exact(&mut header)))
        .is_ok_and(|()| esmorph::other_version(&header))
}

/// The analyzer of the dictionary of the package, or of the file at `path`, shared in the process;
/// with `verify` its dictionary is verified, once
fn shared(py: Python<'_>, path: Option<PathBuf>, verify: bool) -> PyResult<Py<Analyzer>> {
    let analyzer = match path {
        None => once(py, &PACKAGE, || {
            Py::new(py, Analyzer::new(py, None, false, None)?)
        })?
        .clone_ref(py),
        Some(path) => {
            let known = lock(py, &FILES)
                .get(&path)
                .and_then(|reference| reference.bind(py).upgrade());
            match known {
                Some(analyzer) => analyzer.cast_into::<Analyzer>()?.unbind(),
                None => {
                    // The dictionary is loaded without the lock: the loading lets other threads run
                    let analyzer = Bound::new(py, Analyzer::new(py, Some(path), verify, None)?)?;
                    Analyzer::saved_path(&analyzer)?;
                    analyzer.unbind()
                }
            }
        }
    };
    verified(analyzer.bind(py), verify)?;
    Ok(analyzer)
}

/// Verifies the dictionary of an analyzer with `verify`, once
fn verified(analyzer: &Bound<'_, Analyzer>, verify: bool) -> PyResult<()> {
    let (py, this) = (analyzer.py(), analyzer.get());
    if verify && !this.verified.load(Ordering::Relaxed) {
        py.detach(|| this.file.verify())
            .map_err(|err| load_error(&this.path, err))?;
        this.verified.store(true, Ordering::Relaxed);
        if let Some(saved) = this.saved_for_analyses.get(py) {
            saved.get().verify.store(true, Ordering::Relaxed);
        }
    }
    Ok(())
}

/// Morphological analyzer of Spanish
///
/// Description:
///     Finds the analyses of a word form in the dictionary, the most probable first. Case does not
///     matter for finding a word, though a word with a capital letter may also be a name. A word
///     spelled as in the dictionary gives the analyses of that spelling; a word absent as written
///     is looked for without its accents and with a lost diaeresis. A word absent from the
///     dictionary may be a verb with clitics (`dámelo`, `quedose`) or, in lower case, a colloquial
///     or an older spelling of a word of the dictionary (`trabajao`, `caridá`, `juerza`,
///     `estranjero`; `perdío` is `perdido`, not `perdió`); other tokens get the analyses of rules
///     (punctuation, symbols, numbers, Roman numerals and names), and other lowercase words are
///     guessed. Analyzers of one dictionary file share the dictionary, and the last one stays
///     loaded without analyzers; an analyzer can be used from several threads
///
/// Arguments:
///     path (str | os.PathLike | None): Path to a dictionary file; by default the dictionary of the
///         package
///     verify (bool): Check the whole dictionary, for a file of a source that is not trusted: a
///         deliberately crafted file with a right checksum may otherwise make the analysis fail.
///         Takes tens of milliseconds; pickle keeps it
///     words (Mapping[str, str | Sequence[str]] | None): Own words and their samples: a word
///         takes the forms of the lexemes of a word of the dictionary in the same form, usually the
///         lemma (`{"tiktokear": "bloguear"}` gives `tiktokeo`, `tiktokeó`), with the part of
///         speech in a pair, a tuple or a list, if the sample has lexemes of several
///         (`{"zajo": ("bajo", "NOUN")}`; several are separated by commas: `"ADJ,NOUN"`; an empty
///         one is none). A sample may be an own word given earlier. The analyses of own words are
///         those of words of the dictionary; pickle keeps the words
///
/// Raises:
///     FileNotFoundError: If there is no dictionary file
///     OSError: If the dictionary file cannot be read or is not a file
///     ValueError: If the file is no dictionary of esMorph or is damaged, the path has a NUL
///         character, or an own word does not follow its sample (the sample is not in the
///         dictionary, has lexemes of several parts of speech and none is given, has no lexemes
///         of a given part of speech, has another ending, the parts of speech have an empty one
///         between commas, or the word has a space)
///     TypeError: If the path is neither a string nor os.PathLike, verify is not a bool, or words
///         is no mapping of strings to strings or pairs of strings
///
/// Example:
///     >>> from esmorph import Analyzer
///     >>> morph = Analyzer()
///     >>> sorted({analysis.lemma for analysis in morph.analyze("hablamos")})
///     ['hablar']
#[pyclass(frozen, weakref, module = "esmorph")]
struct Analyzer {
    /// The dictionary of the file, or its copy with own words: they share the mapped file and the
    /// context model
    dictionary: Arc<esmorph::Dictionary>,
    file: Arc<DictionaryFile>,
    path: PathBuf,
    /// The path was given: otherwise pickle does not keep it, and another environment takes the
    /// dictionary of its own package
    explicit: bool,
    /// The path that pickle saves, made once: one object for all analyses of a list
    saved: PyOnceLock<Option<Py<PyAny>>>,
    /// The analyzer of its analyses in pickle, made once: one object for all analyses of a list
    saved_for_analyses: PyOnceLock<Py<SavedAnalyzer>>,
    /// The analyzer was asked to verify its dictionary: pickle keeps it
    verified: AtomicBool,
    /// Own words with their samples and parts of speech, in the order given
    words: Arc<OwnWordList>,
    /// The own words for pickle, made once: one object for the analyzer and all its analyses
    words_text: PyOnceLock<Py<PyString>>,
}

/// Own words, their samples and the parts of speech of the samples in the order given: the fields
/// one after another in one string and their ends, NO_POS in the end of a part of speech not given
#[derive(Clone, Default, PartialEq, Eq)]
struct OwnWordList {
    text: String,
    ends: Vec<u32>,
}

/// The bit of the end of a part of speech that is not given
const NO_POS: u32 = 1 << 31;

impl OwnWordList {
    fn push(&mut self, word: &str, sample: &str, pos: Option<&str>) -> PyResult<()> {
        // The parts of speech without spaces around them, as the dictionary reads them
        let pos = pos.map(|pos| match pos.split(',').all(|part| part.trim() == part) {
            true => Cow::Borrowed(pos),
            false => Cow::Owned(pos.split(',').map(str::trim).collect::<Vec<_>>().join(",")),
        });
        for (field, given) in [
            (word, true),
            (sample, true),
            (pos.as_deref().unwrap_or_default(), pos.is_some()),
        ] {
            self.text.push_str(field);
            let end = (u32::try_from(self.text.len()).ok())
                .filter(|&end| end < NO_POS)
                .ok_or_else(|| PyValueError::new_err("the own words are too long"))?;
            self.ends.push(if given { end } else { end | NO_POS });
        }
        Ok(())
    }

    fn is_empty(&self) -> bool {
        self.ends.is_empty()
    }

    /// The words as pickle keeps them: a line of each, its word, sample and part of speech, if
    /// given, separated by tabs. No field of the words of an analyzer has a tab or a line break:
    /// the dictionary refuses such a word or sample, and a part of speech is trimmed
    fn text(&self) -> String {
        let mut text = String::with_capacity(self.text.len() + self.ends.len());
        for (word, sample, pos) in self.iter() {
            text.extend([word, "\t", sample]);
            if let Some(pos) = pos {
                text.extend(["\t", pos]);
            }
            text.push('\n');
        }
        text
    }

    /// The words of the text that `text` makes
    fn from_text(text: &str) -> PyResult<Self> {
        let mut own = OwnWordList {
            text: String::with_capacity(text.len()),
            ends: Vec::with_capacity(3 * text.matches('\n').count()),
        };
        for line in text.split_terminator('\n') {
            let mut fields = line.splitn(3, '\t');
            let (Some(word), Some(sample)) = (fields.next(), fields.next()) else {
                return Err(PyValueError::new_err(
                    "the own words of the pickle are damaged",
                ));
            };
            own.push(word, sample, fields.next())?;
        }
        Ok(own)
    }

    /// Own words: the word, the sample and the part of speech of each
    fn iter(&self) -> impl Iterator<Item = (&str, &str, Option<&str>)> {
        let field = |start: u32, end: u32| self.text.get(start as usize..(end & !NO_POS) as usize);
        (self.ends.as_chunks::<3>().0.iter())
            .enumerate()
            .map(move |(at, ends)| {
                let start = if at == 0 {
                    0
                } else {
                    self.ends[3 * at - 1] & !NO_POS
                };
                let (word, sample) = (ends[0], ends[1]);
                (
                    field(start, word).unwrap_or_default(),
                    field(word, sample).unwrap_or_default(),
                    (ends[2] & NO_POS == 0).then(|| field(sample, ends[2]).unwrap_or_default()),
                )
            })
    }
}

/// Own words of pickle: its text, or a mapping in a pickle of an earlier version
fn saved_words(words: Option<&Bound<'_, PyAny>>) -> PyResult<OwnWordList> {
    match words.map(|words| words.cast::<PyString>()) {
        Some(Ok(text)) => OwnWordList::from_text(&text.to_cow()?),
        _ => own_words(words),
    }
}

/// Own words of a mapping "word - sample or (sample, part of speech)"; the pair is a tuple or a list,
/// as JSON gives it
fn own_words(words: Option<&Bound<'_, PyAny>>) -> PyResult<OwnWordList> {
    let Some(words) = words.filter(|words| !words.is_none()) else {
        return Ok(OwnWordList::default());
    };
    let wrong = || PyTypeError::new_err("words must map strings to strings or pairs of strings");
    let items = words
        .call_method0(PyString::intern(words.py(), "items"))
        .map_err(|_| wrong())?;
    let mut own = OwnWordList::default();
    for item in items.try_iter()? {
        let (word, sample): (Bound<'_, PyAny>, Bound<'_, PyAny>) = item?.extract()?;
        let word: String = word.extract().map_err(|_| wrong())?;
        let (sample, pos) = match sample.extract::<String>() {
            Ok(sample) => (sample, None),
            Err(_) => {
                let pair: Vec<String> = sample.extract().map_err(|_| wrong())?;
                let [sample, pos] = <[String; 2]>::try_from(pair).map_err(|_| wrong())?;
                (sample, Some(pos))
            }
        };
        own.push(&word, &sample, pos.as_deref())?;
    }
    Ok(own)
}

#[pymethods]
impl Analyzer {
    #[new]
    #[pyo3(signature = (path=None, *, verify=false, words=None))]
    fn new(
        py: Python<'_>,
        path: Option<PathBuf>,
        verify: bool,
        words: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<Self> {
        let words = own_words(words)?;
        Analyzer::create(py, path, verify, words)
    }

    fn __copy__(slf: Bound<'_, Self>) -> Bound<'_, Self> {
        slf
    }

    fn __deepcopy__<'py>(slf: Bound<'py, Self>, _memo: &Bound<'py, PyAny>) -> Bound<'py, Self> {
        slf
    }

    fn __reduce__<'py>(
        slf: &Bound<'py, Self>,
    ) -> PyResult<(Bound<'py, PyAny>, Bound<'py, PyTuple>)> {
        let py = slf.py();
        let restore = restorer(py, &RESTORE_ANALYZER, "_analyzer")?;
        let this = slf.get();
        let (path, verified) = (
            Analyzer::saved_path(slf)?,
            this.verified.load(Ordering::Relaxed),
        );
        // Without own words the arguments are those of earlier versions
        if this.words.is_empty() {
            return Ok((restore, (path, verified).into_pyobject(py)?));
        }
        let words = this.words_text(py)?;
        Ok((restore, (path, verified, words).into_pyobject(py)?))
    }

    /// Path to the dictionary file
    #[getter]
    fn path<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        py.import("pathlib")?
            .call_method1("Path", (self.path.as_os_str(),))
    }

    /// Analyses of a word form
    ///
    /// Description:
    ///     A token that the dictionary does not have gets the analyses of the rules: punctuation,
    ///     a symbol, a number in digits, an ordinal number in digits, a Roman numeral, a name with
    ///     a capital letter, an address, an abbreviation. A word with a capital letter that the
    ///     dictionary knows may be a name too (`ETA`, `Angel`), and a name of the dictionary has a
    ///     lemma with a capital letter (`Madrid`). A lowercase word out of the dictionary is
    ///     guessed: by its last part after a hyphen, by the word without a known prefix, as a verb
    ///     with clitics of a guessed host or by the dictionary words with its ending
    ///
    /// Arguments:
    ///     word (str): The word form
    ///
    /// Returns:
    ///     list[Analysis]: The analyses
    ///
    /// Raises:
    ///     TypeError: If the word is not a string
    ///
    /// Example:
    ///     >>> from esmorph import Analyzer
    ///     >>> morph = Analyzer()
    ///     >>> [(analysis.lemma, analysis.pos) for analysis in morph.analyze("camiones")]
    ///     [('camión', 'NOUN')]
    ///     >>> [(analysis.lemma, analysis.pos, analysis.source) for analysis in morph.analyze("10.000")]
    ///     [('10000', 'NUM', 'rule')]
    ///     >>> [(analysis.lemma, analysis.source) for analysis in morph.analyze("supergallos")]
    ///     [('supergallo', 'guess')]
    ///     >>> morph.analyze("qzxw")
    ///     []
    fn analyze(slf: &Bound<'_, Self>, word: &Bound<'_, PyAny>) -> PyResult<Vec<Py<Analysis>>> {
        let word = text(word)?;
        let this = slf.get();
        this.convert(
            slf.py(),
            &Analyzer::handle(slf),
            this.dictionary.analyze(&word),
        )
    }

    /// Analyses of a list of word forms
    ///
    /// Description:
    ///     The same as analyze for every word form. The analyses are Python objects, so threads
    ///     speed it up little; lemmatize releases the GIL
    ///
    /// Arguments:
    ///     words (Iterable[str]): The word forms
    ///
    /// Returns:
    ///     list[list[Analysis]]: The analyses of every word form
    ///
    /// Raises:
    ///     TypeError: If a string or bytes are given instead of a collection of words, or a word is
    ///         not a string
    ///
    /// Example:
    ///     >>> from esmorph import Analyzer
    ///     >>> analyses = Analyzer().analyze_many(["camiones", "qzxw"])
    ///     >>> [analysis.lemma for analysis in analyses[0]], analyses[1]
    ///     (['camión'], [])
    fn analyze_many<'py>(
        slf: &Bound<'py, Self>,
        words: &Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, PyList>> {
        let py = slf.py();
        let this = slf.get();
        let handle = Analyzer::handle(slf);
        let mut words = Words::new(words)?;
        let result = PyList::empty(py);
        while words.next_chunk()? {
            let analyses = py.detach(|| {
                (words.texts.iter())
                    .map(|word| this.dictionary.analyze(word))
                    .collect::<Vec<_>>()
            });
            for analyses in analyses {
                let list = PyList::new(py, this.convert(py, &handle, analyses)?)?;
                // A list of analyses refers to no tracked object, and a list per word would make
                // the collector go over all of them again and again
                // SAFETY: the pointer is a live list, a type with `Py_TPFLAGS_HAVE_GC`, which may be
                // untracked at any time; its deallocation untracks it again safely
                unsafe { pyo3::ffi::PyObject_GC_UnTrack(list.as_ptr().cast()) };
                result.append(list)?;
            }
            py.check_signals()?;
        }
        Ok(result)
    }

    /// Lemmas of a list of word forms
    ///
    /// Description:
    ///     The lemma of the first analysis; a word without analyses comes back in lower case. The
    ///     analysis goes without the GIL
    ///
    /// Arguments:
    ///     words (Iterable[str]): The word forms
    ///
    /// Returns:
    ///     list[str]: The lemmas
    ///
    /// Raises:
    ///     TypeError: If a string or bytes are given instead of a collection of words, or a word is
    ///         not a string
    ///
    /// Example:
    ///     >>> from esmorph import Analyzer
    ///     >>> Analyzer().lemmatize(["CAMIONES", "Bush", "qzxw"])
    ///     ['camión', 'Bush', 'qzxw']
    fn lemmatize<'py>(
        &self,
        py: Python<'py>,
        words: &Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, PyList>> {
        let mut words = Words::new(words)?;
        // Equal lemmas are one string object: a list of the lemmas of a corpus takes much less memory
        let mut strings: HashMap<String, Py<PyString>> = HashMap::new();
        let result = PyList::empty(py);
        while words.next_chunk()? {
            let lemmas = py.detach(|| {
                (words.texts.iter())
                    .map(|word| {
                        let analysis = self.dictionary.analyze(word).into_iter().next();
                        analysis.map(|analysis| analysis.lemma)
                    })
                    .collect::<Vec<_>>()
            });
            for (number, lemma) in lemmas.into_iter().enumerate() {
                let lemma = match lemma {
                    Some(lemma) => lemma,
                    // A word with lone surrogates comes back with them
                    None => match words.original(number) {
                        Some(word) => {
                            result.append(word.call_method0("lower")?)?;
                            continue;
                        }
                        None => words.texts[number].to_lowercase(),
                    },
                };
                let object = match strings.get(&lemma) {
                    Some(object) => object.clone_ref(py),
                    None => {
                        let object = PyString::new(py, &lemma).unbind();
                        strings.insert(lemma, object.clone_ref(py));
                        object
                    }
                };
                result.append(object)?;
            }
            py.check_signals()?;
        }
        Ok(result)
    }

    /// Analyses of the tokens of a sentence in context
    ///
    /// Description:
    ///     The analyses of analyze ordered by the context model: the first is the one the model
    ///     chose by the tokens around, the probability is its score in this sentence; a few rules
    ///     of Spanish then put first another analysis where only it fits, with the scores of the
    ///     model kept. The model and the rules read an older or colloquial spelling as the word it
    ///     stands for ("fué" as "fue"). The tokens are those of one sentence in order, as analyze
    ///     takes them ("del", "dámelo"); a sentence
    ///     of one token is analyzed as analyze, one longer than 256 tokens by parts of about 256.
    ///     The analysis goes without the GIL
    ///
    /// Arguments:
    ///     words (Iterable[str]): The tokens of the sentence
    ///
    /// Returns:
    ///     list[list[Analysis]]: The analyses of every token
    ///
    /// Raises:
    ///     TypeError: If a string or bytes are given instead of a collection of tokens, or a token
    ///         is not a string
    ///     ValueError: If the dictionary has no context model
    ///
    /// Example:
    ///     >>> from esmorph import Analyzer
    ///     >>> sentence = Analyzer().analyze_sentence(["Ella", "la", "vio"])
    ///     >>> [(analyses[0].lemma, analyses[0].pos) for analyses in sentence]
    ///     [('él', 'PRON'), ('él', 'PRON'), ('ver', 'VERB')]
    fn analyze_sentence<'py>(
        slf: &Bound<'py, Self>,
        words: &Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, PyList>> {
        let py = slf.py();
        let this = slf.get();
        let handle = Analyzer::handle(slf);
        let mut words = Words::new(words)?;
        let mut texts = Vec::new();
        // An iterator of C code runs no Python code that would see Ctrl+C
        while words.next_chunk()? {
            texts.append(&mut words.texts);
            py.check_signals()?;
        }
        drop(words);
        let result = PyList::empty(py);
        // A sentence without tokens checks that the dictionary has a model too
        if texts.is_empty() {
            (this.dictionary.analyze_sentence::<&str>(&[]))
                .map_err(|err| PyValueError::new_err(err.to_string()))?;
        }
        // By the pieces of the rules after the model: Ctrl+C is checked between them
        for (range, start) in esmorph::sentence_pieces(texts.len()) {
            let piece = &texts[range];
            let sentence = py
                .detach(|| this.dictionary.analyze_sentence_part(piece, start))
                .map_err(|err| PyValueError::new_err(err.to_string()))?;
            for analyses in sentence {
                let list = PyList::new(py, this.convert(py, &handle, analyses)?)?;
                // SAFETY: as in analyze_many, a list of analyses refers to no tracked object
                unsafe { pyo3::ffi::PyObject_GC_UnTrack(list.as_ptr().cast()) };
                result.append(list)?;
            }
            py.check_signals()?;
        }
        Ok(result)
    }

    /// Analysis of a document of the anySeg segmenter
    ///
    /// Description:
    ///     Fills the columns lemma, upos and feats of the words of the document with the most
    ///     probable analysis of every word in the context of its sentence, as analyze_sentence
    ///     orders the analyses of its tokens, and returns the document. A token that the
    ///     segmenter leaves as one word and whose analysis has several gets these words:
    ///     "pónganselo" becomes the multiword token "pongan", "se", "lo", the imperative of
    ///     "poner" and two pronouns. Then a new document with these words (with_words) is
    ///     returned, and the given one is filled too, such a token with the analysis of the
    ///     whole; a document whose words cannot change (it has heads, enhanced dependencies or
    ///     empty nodes, or no with_words) keeps its words, and so does a token whose word has
    ///     xpos or misc other than the spaces after a token; a number with a unit stays one
    ///     word. The words of a multiword
    ///     token are analyzed by the token: "dime" split into "di" and "me" is the imperative of
    ///     "decir" with the pronoun "me", and clitics after a verb are pronouns. Without context
    ///     the analyses of a token are ordered as analyze orders them. A word without analyses
    ///     gets its lower case as the lemma and the part of speech X; the earlier values of the
    ///     columns are replaced. The document is an anyseg.Document or an object with the same
    ///     column("form"), multiword_tokens (a token has text and words, a word has index),
    ///     sentences (a sentence has words) and set_columns; without sentences the document is
    ///     one sentence. The analysis goes without the GIL
    ///
    /// Arguments:
    ///     document (anyseg.Document): The document
    ///     context (bool): Order the analyses by the context model
    ///
    /// Returns:
    ///     anyseg.Document: The document filled, the given one or a new one with other words
    ///
    /// Raises:
    ///     ValueError: If the words of the multiword tokens or the first words of the sentences
    ///         are not words of the document in order, or the analysis is in context and the
    ///         dictionary has no context model
    ///     TypeError: If the object is not a document, a form or the text of a token is not a
    ///         string, or the index of a word is not an integer
    ///
    /// Example:
    ///     >>> from anyseg import Segmenter
    ///     >>> from esmorph import Analyzer
    ///     >>> document = Analyzer().annotate(Segmenter("es").segment("Pónganselo ya."))
    ///     >>> [(word.form, word.lemma, word.upos) for word in document.words]
    ///     [('Pongan', 'poner', 'VERB'), ('se', 'él', 'PRON'), ('lo', 'él', 'PRON'), ('ya', 'ya', 'ADV'), ('.', '.', 'PUNCT')]
    #[pyo3(signature = (document, *, context = true))]
    fn annotate<'py>(
        &self,
        py: Python<'py>,
        document: &Bound<'py, PyAny>,
        context: bool,
    ) -> PyResult<Bound<'py, PyAny>> {
        let column = document_attribute(document, &PyString::intern(py, "column"))?;
        let set_columns = document_attribute(document, &PyString::intern(py, "set_columns"))?;
        let mut words = Words::new(&column.call1(("form",))?)?;
        let mut forms = Vec::new();
        while words.next_chunk()? {
            forms.append(&mut words.texts);
            py.check_signals()?;
        }
        drop(words);
        let multiword = multiword_tokens(document, forms.len())?;
        // Without context the sentences do not matter, and the document needs none
        let starts = match context {
            true => sentence_starts(document, forms.len())?,
            false => Vec::new(),
        };
        if context && !self.dictionary.has_context() {
            return Err(PyValueError::new_err(
                "the dictionary has no context model: annotate with context=False",
            ));
        }
        // Every token: the text of a multiword token or none, and its words
        let mut tokens: Vec<(Option<&str>, Range<usize>)> = Vec::new();
        let mut multiword = multiword.iter().peekable();
        let mut word = 0;
        while word < forms.len() {
            match multiword.next_if(|(_, range)| range.start == word) {
                Some((text, range)) => {
                    tokens.push((Some(text.as_str()), range.clone()));
                    word = range.end;
                }
                None => {
                    tokens.push((None, word..word + 1));
                    word += 1;
                }
            }
        }
        // The sentences by tokens: a sentence starts with the token of its first word
        let mut bounds = vec![0];
        let mut next_start = starts
            .iter()
            .copied()
            .skip_while(|&start| start == 0)
            .peekable();
        for (number, (_, range)) in tokens.iter().enumerate() {
            if next_start.next_if(|&start| start <= range.start).is_some() {
                while next_start.next_if(|&start| start <= range.start).is_some() {}
                bounds.push(number);
            }
        }
        bounds.push(tokens.len());
        bounds.dedup();
        // Sentences by the pieces of the rules after the model, and whether a piece starts its
        // sentence
        let mut pieces: Vec<(Range<usize>, bool)> = Vec::new();
        for sentence in bounds.windows(2) {
            for (range, start) in esmorph::sentence_pieces(sentence[1] - sentence[0]) {
                pieces.push((sentence[0] + range.start..sentence[0] + range.end, start));
            }
        }
        // An object without with_words keeps its words, as does a document with heads or enhanced
        // dependencies, which refer to the numbers of words, and a token whose word has XPOS or
        // MISC that other words would lose
        let split = document.hasattr(PyString::intern(py, "with_words"))? && !fixed_ids(document)?;
        let kept = match split {
            true => kept_words(document, forms.len())?,
            false => Vec::new(),
        };
        let (columns, whole, words) =
            self.columns(py, &forms, &tokens, &pieces, context, split, &kept)?;
        drop((forms, tokens));
        // The given document gets the analysis of the whole token where its words stay, as
        // before the words of tokens, and the new document with other words goes back
        let Some(whole) = whole.filter(|_| !words.is_empty()) else {
            set_columns.call((), Some(&columns))?;
            return Ok(document.clone());
        };
        let mapping = PyDict::new(py);
        for (token, parts) in words {
            mapping.set_item(token, parts)?;
        }
        // The new document is made before the given one is filled, so it copies no columns; a
        // document with heads, enhanced dependencies or empty nodes keeps its words
        let other = match document.call_method1(PyString::intern(py, "with_words"), (mapping,)) {
            Ok(other) => Some(other),
            Err(err) if err.is_instance_of::<PyValueError>(py) => None,
            Err(err) => return Err(err),
        };
        set_columns.call((), Some(&whole))?;
        match other {
            Some(other) => {
                other.call_method(PyString::intern(py, "set_columns"), (), Some(&columns))?;
                Ok(other)
            }
            None => Ok(document.clone()),
        }
    }

    /// Whether the dictionary has the word form
    ///
    /// Description:
    ///     The analyses of the rules and the guesses do not count: a name, a number, a guessed
    ///     word, a colloquial spelling (`trabajao`) or a finite form with an enclitic without an
    ///     accent (`quedose`) has analyses but is not known
    ///
    /// Arguments:
    ///     word (str): The word form
    ///
    /// Returns:
    ///     bool: Whether the dictionary has the word form, as written or as a verb of it with
    ///     clitics
    ///
    /// Raises:
    ///     TypeError: If the word is not a string
    ///
    /// Example:
    ///     >>> from esmorph import Analyzer
    ///     >>> morph = Analyzer()
    ///     >>> morph.is_known("Camión"), morph.is_known("camion"), morph.is_known("qzxw")
    ///     (True, True, False)
    fn is_known(&self, word: &Bound<'_, PyAny>) -> PyResult<bool> {
        Ok(self.dictionary.is_known(&text(word)?))
    }

    /// The part of speech and the features of every UD tag of the dictionary and its rules: the
    /// tags the context model of `scripts/train_context.py` must know
    fn _ud_tags(&self) -> Vec<(&str, Vec<(&str, &str)>)> {
        (self.dictionary.ud_tags())
            .map(|tag| (tag.pos(), tag.feats().collect()))
            .collect()
    }

    /// How often texts have every UD tag of `_ud_tags`, plus one: the weights of the examples of
    /// `scripts/train_paradigms.py`
    fn _tag_weights(&self) -> Vec<u32> {
        self.dictionary.tag_weights().to_vec()
    }

    /// Examples of the training of the paradigm model of `scripts/train_paradigms.py`: the
    /// candidates of guessing of a lowercase word of the dictionary as if the dictionary had not
    /// the word - lemma, number of the UD tag, suffixes of the lemma and the form, length of the
    /// ending, number of word forms, share in the list of the ending and whether it is right
    #[allow(clippy::type_complexity)]
    fn _guess_examples(
        &self,
        word: &str,
    ) -> Vec<(String, u16, String, String, usize, u32, f32, bool)> {
        (self.dictionary.guess_examples(word).into_iter())
            .map(|c| {
                let fields = (c.lemma, c.ud, c.lemma_suffix, c.form_suffix, c.length);
                (
                    fields.0, fields.1, fields.2, fields.3, fields.4, c.count, c.share, c.gold,
                )
            })
            .collect()
    }

    /// Description of the dictionary
    ///
    /// Description:
    ///     The source of the dictionary and its main snapshot with its SHA-256, the snapshots of
    ///     all its sources with theirs, the license, the release of Universal Dependencies and the
    ///     treebanks of the counts of analyses with their licenses, as far as the dictionary
    ///     describes them; for a dictionary with a context model, its release and treebanks in
    ///     context; for a dictionary with a paradigm model, the snapshots and the number of the
    ///     words it learned from in paradigms; and always the number of word forms and the
    ///     checksum of the file
    ///
    /// Returns:
    ///     dict: The keys source, snapshot, sha256, snapshots, license, ud_release, treebanks,
    ///     context, paradigms, word_forms and checksum; every access returns a new dict
    ///
    /// Example:
    ///     >>> from esmorph import Analyzer
    ///     >>> info = Analyzer().dictionary_info
    ///     >>> info["source"], info["license"], sorted(info["treebanks"])
    ///     ('Wiktionary', 'CC BY-SA 4.0', ['UD_Spanish-AnCora', 'UD_Spanish-GSD'])
    #[getter]
    fn dictionary_info<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
        let info = PyDict::new(py);
        // The description is JSON of the builder; another one has none of these keys
        let meta = py
            .import(PyString::intern(py, "json"))?
            .call_method1(PyString::intern(py, "loads"), (self.dictionary.meta(),));
        // Only values of the types that the description promises are given
        let text = |value: &Bound<'_, PyAny>| value.is_instance_of::<PyString>();
        // The release and the treebanks of the training of the context model, as of the counts
        let sources = |info: &Bound<'py, PyDict>, from: &Bound<'py, PyAny>| -> PyResult<()> {
            let Ok(from) = from.cast::<PyDict>() else {
                return Ok(());
            };
            if let Some(release) = from.get_item("release")?
                && text(&release)
            {
                info.set_item("ud_release", release)?;
            }
            if let Some(treebanks) = from.get_item("treebanks")?
                && let Ok(treebanks) = treebanks.cast::<PyDict>()
                && (treebanks.iter()).all(|(name, license)| text(&name) && text(&license))
            {
                info.set_item("treebanks", treebanks)?;
            }
            Ok(())
        };
        let context = PyDict::new(py);
        if let Ok(meta) = &meta
            && let Ok(meta) = meta.cast::<PyDict>()
        {
            for key in ["source", "snapshot", "sha256", "license"] {
                if let Some(value) = meta.get_item(key)?
                    && text(&value)
                {
                    info.set_item(key, value)?;
                }
            }
            if let Some(snapshots) = meta.get_item("snapshots")?
                && let Ok(snapshots) = snapshots.cast::<PyDict>()
                && (snapshots.iter()).all(|(name, digest)| text(&name) && text(&digest))
            {
                info.set_item("snapshots", snapshots)?;
            }
            if let Some(counts) = meta.get_item("counts")? {
                sources(&info, &counts)?;
            }
            if let Some(model) = meta.get_item("context")? {
                sources(&context, &model)?;
            }
        }
        if self.dictionary.has_context() {
            info.set_item("context", context)?;
        }
        // The snapshots of the dictionary and the training parts of the treebanks the paradigm model
        // learned from, and the number of its words
        if self.dictionary.has_paradigm_model() {
            let paradigms = PyDict::new(py);
            if let Ok(meta) = &meta
                && let Ok(meta) = meta.cast::<PyDict>()
                && let Some(model) = meta.get_item("paradigms")?
                && let Ok(model) = model.cast::<PyDict>()
            {
                if let Some(snapshots) = model.get_item("snapshots")?
                    && let Ok(snapshots) = snapshots.cast::<PyDict>()
                    && (snapshots.iter()).all(|(name, digest)| text(&name) && text(&digest))
                {
                    paradigms.set_item("snapshots", snapshots)?;
                }
                if let Some(treebanks) = model.get_item("treebanks")?
                    && let Ok(treebanks) = treebanks.cast::<PyDict>()
                    && (treebanks.iter()).all(|(name, digest)| text(&name) && text(&digest))
                {
                    paradigms.set_item("treebanks", treebanks)?;
                }
                if let Some(words) = model.get_item("words")?
                    && words.is_exact_instance_of::<PyInt>()
                {
                    paradigms.set_item("words", words)?;
                }
            }
            info.set_item("paradigms", paradigms)?;
        }
        info.set_item("word_forms", self.dictionary.len())?;
        info.set_item("checksum", self.dictionary.checksum())?;
        Ok(info)
    }

    fn __repr__(&self, py: Python<'_>) -> PyResult<String> {
        Ok(format!(
            "Analyzer(path={})",
            py_repr(py, &self.path.display().to_string())?
        ))
    }
}

impl Analyzer {
    /// The columns lemma, upos and feats of the words of a document by pieces of sentences; with
    /// `split` a token of one word whose analysis has several gets their fields, unless a word
    /// of it is `kept`, and then also the columns of the words as they are, where such a token has
    /// the analysis of the whole, and the tokens with their words
    #[allow(clippy::too_many_arguments)]
    fn columns<'py, 'd>(
        &'d self,
        py: Python<'py>,
        forms: &[String],
        tokens: &[(Option<&str>, Range<usize>)],
        pieces: &[(Range<usize>, bool)],
        context: bool,
        split: bool,
        kept: &[bool],
    ) -> PyResult<(Bound<'py, PyDict>, Option<Bound<'py, PyDict>>, TokenWords)> {
        // A part of speech, features and a lemma are one string object for all their words, and
        // the columns are filled by chunks: a large document takes much less memory
        let mut strings: HashMap<&'d str, Bound<'_, PyString>> = HashMap::new();
        let mut lemma_strings: HashMap<String, Bound<'_, PyString>> = HashMap::new();
        let (lemmas, parts, feats) = (PyList::empty(py), PyList::empty(py), PyList::empty(py));
        let mut fields = Vec::with_capacity(CHUNK);
        let mut words: Vec<esmorph::Split<'d>> = Vec::new();
        let mut piece = 0;
        let mut row =
            |field: esmorph::Fields<'d>, lists: [&Bound<'py, PyList>; 3]| -> PyResult<()> {
                let mut string = |text| {
                    (strings.entry(text))
                        .or_insert_with(|| PyString::new(py, text))
                        .clone()
                };
                lists[1].append(string(field.pos))?;
                lists[2].append(field.feats.map(string))?;
                let lemma = match lemma_strings.get(&field.lemma) {
                    Some(lemma) => lemma.clone(),
                    None => {
                        let lemma = PyString::new(py, &field.lemma);
                        lemma_strings.insert(field.lemma, lemma.clone());
                        lemma
                    }
                };
                lists[0].append(lemma)
            };
        while piece < pieces.len() {
            // Pieces of about CHUNK words: Ctrl+C is checked between them
            let first = tokens[pieces[piece].0.start].1.start;
            let mut last = piece;
            while last < pieces.len() && tokens[pieces[last].0.start].1.start - first < CHUNK {
                last += 1;
            }
            // The pieces go in a row: their tokens are one range
            let base = pieces[piece].0.start;
            let end = pieces[last - 1].0.end;
            let sentences: Vec<(Range<usize>, bool)> = (pieces[piece..last].iter())
                .map(|(range, start)| (range.start - base..range.end - base, *start))
                .collect();
            piece = last;
            py.detach(|| -> Result<(), esmorph::Error> {
                let part: Vec<(&str, &[String])> = (tokens[base..end].iter())
                    .map(|(text, range)| {
                        let words = &forms[range.clone()];
                        (text.unwrap_or(words[0].as_str()), words)
                    })
                    .collect();
                let keep = |at: usize| {
                    let words = tokens[base + at].1.clone();
                    words.into_iter().any(|word| kept.get(word) == Some(&true))
                };
                let known = words.len();
                let found = split.then_some(&mut words);
                (self.dictionary).sentence_fields(
                    &part,
                    &sentences,
                    context,
                    &mut fields,
                    found,
                    &keep,
                )?;
                for word in &mut words[known..] {
                    word.token += base;
                }
                Ok(())
            })
            .map_err(|err| PyValueError::new_err(err.to_string()))?;
            for field in fields.drain(..) {
                row(field, [&lemmas, &parts, &feats])?;
            }
            py.check_signals()?;
        }
        let names = [
            &PyString::intern(py, "lemma"),
            &PyString::intern(py, "upos"),
            &PyString::intern(py, "feats"),
        ];
        let dict = |lists: [&Bound<'py, PyList>; 3]| -> PyResult<Bound<'py, PyDict>> {
            let columns = PyDict::new(py);
            for (name, list) in names.iter().zip(lists) {
                columns.set_item(name, list)?;
            }
            Ok(columns)
        };
        if words.is_empty() {
            return Ok((dict([&lemmas, &parts, &feats])?, None, Vec::new()));
        }
        // The columns of the words as they are: a token that takes other words has the analysis
        // of the whole instead of their rows; the rows between such tokens are copied by slices
        let whole = [PyList::empty(py), PyList::empty(py), PyList::empty(py)];
        let split_columns = [&lemmas, &parts, &feats];
        let extend = PyString::intern(py, "extend");
        let copy = |start: usize, end: usize| -> PyResult<()> {
            for (list, from) in whole.iter().zip(split_columns) {
                list.call_method1(&extend, (from.get_slice(start, end),))?;
            }
            Ok(())
        };
        // Only a token of one word is split: its rows start at its word moved by the words that
        // the splits before it gained
        let (mut copied, mut gained) = (0, 0);
        for word in &words {
            let at = tokens[word.token].1.start + gained;
            copy(copied, at)?;
            row(word.whole.clone(), [&whole[0], &whole[1], &whole[2]])?;
            copied = at + word.words.len();
            gained += word.words.len() - 1;
        }
        copy(copied, lemmas.len())?;
        let token_words: TokenWords = (words.into_iter())
            .map(|word| (word.token, word.words))
            .collect();
        Ok((
            dict(split_columns)?,
            Some(dict([&whole[0], &whole[1], &whole[2]])?),
            token_words,
        ))
    }

    /// An analyzer of the dictionary of the package or of the file at `path`, with own words
    /// `words` in a copy of it
    fn create(
        py: Python<'_>,
        path: Option<PathBuf>,
        verify: bool,
        words: OwnWordList,
    ) -> PyResult<Self> {
        let explicit = path.is_some();
        let path = match path {
            // An absolute path: pickle may restore the analyzer in another working directory
            Some(path) => std::path::absolute(&path).unwrap_or(path),
            None => default_path(py)?,
        };
        let file = Analyzer::file(py, &path)?;
        if verify && let Err(err) = py.detach(|| file.verify()) {
            // A rejected file does not stay open: on Windows it could be neither replaced nor deleted
            (lock(py, &LOADED).last).take_if(|last| Arc::ptr_eq(last, &file));
            return Err(load_error(&path, err));
        }
        let mut dictionary = Arc::clone(&file.dictionary);
        if !words.is_empty() {
            let samples = words.iter().map(|(word, sample, pos)| {
                let sample = match pos {
                    Some(pos) => esmorph::Sample::from((sample, pos)),
                    None => esmorph::Sample::from(sample),
                };
                (word, sample)
            });
            // Many words take a while: other threads run meanwhile
            let copy = py
                .detach(|| (*file.dictionary).clone().with_words(samples))
                .map_err(|err| PyValueError::new_err(err.to_string()))?;
            dictionary = Arc::new(copy);
        }
        Ok(Analyzer {
            dictionary,
            file,
            path,
            explicit,
            saved: PyOnceLock::new(),
            saved_for_analyses: PyOnceLock::new(),
            verified: AtomicBool::new(verify),
            words: Arc::new(words),
            words_text: PyOnceLock::new(),
        })
    }

    /// The dictionary of the file at `path`, loaded unless the process has it
    fn file(py: Python<'_>, path: &Path) -> PyResult<Arc<DictionaryFile>> {
        if path.as_os_str().as_encoded_bytes().contains(&0) {
            return Err(PyValueError::new_err(
                "The path to the dictionary has a NUL character",
            ));
        }
        // Opening a pipe or a device would wait for its writer
        if std::fs::metadata(path).is_ok_and(|meta| !meta.is_file() && !meta.is_dir()) {
            return Err(PyOSError::new_err((
                EINVAL,
                "The path to the dictionary is not a file",
                path.display().to_string(),
            )));
        }
        let key = FileKey::new(path);
        if let Some(file) = key.as_ref().and_then(|key| shared_file(py, key, None)) {
            return Ok(file);
        }
        let file = py
            .detach(|| esmorph::Dictionary::open(path).map(DictionaryFile::new))
            .map_err(|err| load_error(path, err))?;
        let file = Arc::new(file);
        // Another thread may have loaded it meanwhile
        let shared = key.and_then(|key| shared_file(py, &key, Some(Arc::clone(&file))));
        Ok(shared.unwrap_or(file))
    }

    /// The own words for pickle, made once
    fn words_text(&self, py: Python<'_>) -> PyResult<Py<PyString>> {
        let text = once(py, &self.words_text, || {
            Ok(PyString::new(py, &self.words.text()).unbind())
        })?;
        Ok(text.clone_ref(py))
    }

    /// The handle of the analyzer for the analyses of this thread: one per analyzer and thread
    /// while its analyses live
    fn handle(slf: &Bound<'_, Self>) -> Arc<Handle> {
        let address = slf.as_ptr() as usize;
        let new = || {
            Arc::new(Handle {
                analyzer: slf.clone().unbind(),
            })
        };
        // A thread that is ending has no handles: the handle is made without keeping it
        HANDLES
            .try_with(|handles| {
                let mut handles = handles.borrow_mut();
                let found = (handles.slots.iter())
                    .filter(|(known, _)| *known == address)
                    .find_map(|(_, handle)| handle.upgrade());
                if let Some(handle) = found {
                    return handle;
                }
                let slot = match (handles.slots.iter())
                    .position(|(_, handle)| handle.strong_count() == 0)
                {
                    Some(slot) => slot,
                    None => {
                        let slot = handles.next;
                        handles.next = (slot + 1) % HANDLE_SLOTS;
                        slot
                    }
                };
                let handle = new();
                handles.slots[slot] = (address, Arc::downgrade(&handle));
                handle
            })
            .unwrap_or_else(|_| new())
    }

    /// The path that pickle saves for an analyzer: `None` for the dictionary of the package. An
    /// analyzer of a file becomes the one that unpickling in this process takes for its path
    fn saved_path(analyzer: &Bound<'_, Analyzer>) -> PyResult<SavedPath> {
        let py = analyzer.py();
        let this = analyzer.get();
        let saved = once(py, &this.saved, || {
            // An analyzer with own words is found by them and its path, not as one of its file
            if !this.words.is_empty() {
                let reference = PyWeakrefReference::new(analyzer)?.unbind();
                let mut own = lock(py, &OWN);
                own.retain(|known| known.analyzer.bind(py).upgrade().is_some());
                own.push(OwnAnalyzer {
                    path: this.explicit.then(|| this.path.clone()),
                    words: Arc::clone(&this.words),
                    analyzer: reference,
                });
            }
            if !this.explicit {
                return Ok(None);
            }
            // A string, as a path of `pathlib` of one system does not unpickle on another
            let path = this.path.as_os_str().into_pyobject(py)?.into_any().unbind();
            if this.words.is_empty() {
                let reference = PyWeakrefReference::new(analyzer)?.unbind();
                let mut files = lock(py, &FILES);
                files.retain(|_, known| known.bind(py).upgrade().is_some());
                files.insert(this.path.clone(), reference);
            }
            Ok(Some(path))
        })?;
        Ok(saved.as_ref().map(|path| path.clone_ref(py)))
    }

    /// The part of speech and the features of every tag as strings of Python, made once
    fn tag_strings<'a>(
        analyzer: &'a Bound<'_, Analyzer>,
    ) -> PyResult<&'a Vec<(Py<PyString>, Py<PyString>)>> {
        let py = analyzer.py();
        let this = analyzer.get();
        once(py, &this.file.tag_strings, || {
            Ok((this.file.tags.iter())
                .map(|tag| {
                    (
                        PyString::new(py, &tag.pos).unbind(),
                        PyString::new(py, &tag.feats).unbind(),
                    )
                })
                .collect())
        })
    }

    /// The analyzer of its analyses in pickle, made once
    fn saved_for_analyses(analyzer: &Bound<'_, Analyzer>) -> PyResult<Py<SavedAnalyzer>> {
        let py = analyzer.py();
        let this = analyzer.get();
        let saved = once(py, &this.saved_for_analyses, || {
            let path = Analyzer::saved_path(analyzer)?.and(Some(this.path.clone().into()));
            let words = match this.words.is_empty() {
                true => None,
                false => Some(this.words_text(py)?),
            };
            Py::new(
                py,
                SavedAnalyzer {
                    path,
                    verify: AtomicBool::new(this.verified.load(Ordering::Relaxed)),
                    words,
                },
            )
        })?;
        // The analyzer may be verified while the description is made
        if this.verified.load(Ordering::Relaxed) {
            saved.get().verify.store(true, Ordering::Relaxed);
        }
        Ok(saved.clone_ref(py))
    }

    /// Analyses for Python; `handle` is the handle of this analyzer
    fn convert(
        &self,
        py: Python<'_>,
        handle: &Arc<Handle>,
        analyses: Vec<esmorph::Analysis>,
    ) -> PyResult<Vec<Py<Analysis>>> {
        analyses
            .into_iter()
            .filter(|analysis| usize::from(analysis.ud) < self.file.tags.len())
            .map(|analysis| Analysis {
                tag: AnalysisTag::Dictionary(analysis.ud),
                source: analysis.source.as_str(),
                prob: analysis.prob,
                word: analysis.word,
                lemma: analysis.lemma,
                words: analysis.words,
                handle: Arc::clone(handle),
                entry: OnceLock::from(analysis.entry),
            })
            .map(|analysis| untracked(py, analysis))
            .collect()
    }
}

/// An analysis as a Python object that the garbage collector does not track. An analysis refers
/// only to its analyzer, which refers to no Python object, so it can close no cycle; tracking
/// hundreds of thousands of them took half of the time of `analyze_many`
fn untracked(py: Python<'_>, analysis: Analysis) -> PyResult<Py<Analysis>> {
    let object = Py::new(py, analysis)?;
    let pointer = object.as_ptr();
    // SAFETY: the pointer is a live object; untracking an object of a type with
    // `Py_TPFLAGS_HAVE_GC` is allowed at any time, and its deallocation untracks it again safely
    unsafe {
        let flags = pyo3::ffi::PyType_GetFlags(pyo3::ffi::Py_TYPE(pointer));
        if flags & pyo3::ffi::Py_TPFLAGS_HAVE_GC != 0 {
            pyo3::ffi::PyObject_GC_UnTrack(pointer.cast());
        }
    }
    Ok(object)
}

/// A function of the module that pickle calls to restore an object, looked up once
fn restorer<'py>(
    py: Python<'py>,
    cell: &'static PyOnceLock<Py<PyAny>>,
    name: &str,
) -> PyResult<Bound<'py, PyAny>> {
    let function = once(py, cell, || {
        Ok(py.import("esmorph._esmorph")?.getattr(name)?.unbind())
    })?;
    Ok(function.bind(py).clone())
}

/// Names or values for a message: in order, separated by commas
fn listed<'a>(items: impl IntoIterator<Item = &'a String>) -> String {
    items
        .into_iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ")
}

/// Version of the crate as PEP 440 writes it: `0.1.0-dev.12` is `0.1.0.dev12`
fn package_version() -> String {
    env!("CARGO_PKG_VERSION").replace("-dev.", ".dev")
}

fn py_repr(py: Python<'_>, value: &str) -> PyResult<String> {
    Ok(PyString::new(py, value).repr()?.to_string())
}

/// An error of reading a file is an OSError with errno and the file name (Python picks the subclass
/// by errno), a wrong format is a ValueError
fn load_error(path: &Path, err: esmorph::Error) -> PyErr {
    let esmorph::Error::Io(err) = err else {
        return PyValueError::new_err(format!("{}: {err}", path.display()));
    };
    let message = match err.kind() {
        ErrorKind::NotFound => "No dictionary file".to_owned(),
        // Windows reports a directory as a lack of access
        ErrorKind::IsADirectory => "The path to the dictionary is a directory".to_owned(),
        ErrorKind::PermissionDenied if path.is_dir() => {
            "The path to the dictionary is a directory".to_owned()
        }
        ErrorKind::PermissionDenied => "No access to the dictionary file".to_owned(),
        _ => err.to_string(),
    };
    let filename = path.display().to_string();
    match err.raw_os_error() {
        #[cfg(windows)]
        Some(code) => PyOSError::new_err((0, message, filename, code)),
        #[cfg(not(windows))]
        Some(errno) => PyOSError::new_err((errno, message, filename)),
        None => PyOSError::new_err(format!("{message}: {filename}")),
    }
}

/// The command `esmorph` with `args`: its exit code. The core parses the arguments, reads the files
/// and writes the result; the default dictionary is the one of the package
#[pyfunction]
fn _main(py: Python<'_>, args: Vec<std::ffi::OsString>) -> PyResult<u8> {
    let path = default_path(py)?;
    let version = package_version();
    Ok(py.detach(|| esmorph::cli::run(args, &version, Some(&path))))
}

fn default_path(py: Python<'_>) -> PyResult<PathBuf> {
    let init: PathBuf = py.import("esmorph")?.getattr("__file__")?.extract()?;
    Ok(init.with_file_name("data").join("es.dict"))
}

/// Words of an iterable, read in chunks: the input is not copied whole
struct Words<'py> {
    /// Fused: an iterator that has ended is not asked again, as `sys.stdin` would wait for more
    iterator: std::iter::Fuse<Bound<'py, PyIterator>>,
    /// Number of the words read
    read: usize,
    /// The words of the chunk
    texts: Vec<String>,
    /// Words of the chunk with lone surrogates, by their numbers in it
    originals: Vec<(usize, Bound<'py, PyString>)>,
}

impl<'py> Words<'py> {
    fn new(words: &Bound<'py, PyAny>) -> PyResult<Self> {
        if words.is_instance_of::<PyString>() {
            return Err(PyTypeError::new_err(
                "Expected a collection of words, not a string: pass a list of words",
            ));
        }
        if words.is_instance_of::<PyBytes>() || words.is_instance_of::<PyByteArray>() {
            return Err(type_error(
                "Expected a collection of words: pass a list of strings",
                words,
            ));
        }
        let iterator = words.try_iter().map_err(|err| {
            if err.is_instance_of::<PyTypeError>(words.py()) {
                type_error("Expected a collection of words", words)
            } else {
                err
            }
        })?;
        Ok(Words {
            iterator: iterator.fuse(),
            read: 0,
            texts: Vec::with_capacity(CHUNK),
            originals: Vec::new(),
        })
    }

    /// Reads the next chunk of words; false at the end
    fn next_chunk(&mut self) -> PyResult<bool> {
        self.texts.clear();
        self.originals.clear();
        for word in self.iterator.by_ref().take(CHUNK) {
            let word = word?;
            if !word.is_instance_of::<PyString>() {
                return Err(PyTypeError::new_err(format!(
                    "Every word must be a string: item {} is {}",
                    self.read,
                    word.get_type().name()?
                )));
            }
            let word = word.cast_into::<PyString>()?;
            let (text, replaced) = lossy(&word)?;
            if replaced {
                self.originals.push((self.texts.len(), word));
            }
            self.texts.push(text);
            self.read += 1;
        }
        Ok(!self.texts.is_empty())
    }

    /// The word of the chunk with lone surrogates as Python has it
    fn original(&self, number: usize) -> Option<&Bound<'py, PyString>> {
        let at = (self.originals)
            .binary_search_by_key(&number, |&(known, _)| known)
            .ok()?;
        Some(&self.originals[at].1)
    }
}

/// The first words of the sentences of a document in order, from its `sentences`; without them
/// the document is one sentence
fn sentence_starts(document: &Bound<'_, PyAny>, count: usize) -> PyResult<Vec<usize>> {
    let py = document.py();
    let name = PyString::intern(py, "sentences");
    if !document.hasattr(&name)? {
        return Ok(vec![0]);
    }
    let sentences = document.getattr(name)?;
    let unordered = || {
        PyValueError::new_err(
            "The first words of the sentences must be words of the document in order",
        )
    };
    let mut starts = Vec::new();
    for sentence in sentences.try_iter()? {
        let words = sentence_attribute(&sentence?, &PyString::intern(py, "words"))?;
        // A sentence without words starts nothing
        let Some(word) = words.try_iter()?.next() else {
            continue;
        };
        let index = sentence_attribute(&word?, &PyString::intern(py, "index"))?;
        let index: usize = match index.extract::<isize>() {
            Err(err) if err.is_instance_of::<PyOverflowError>(py) => return Err(unordered()),
            Err(_) => return Err(type_error("The index of a word must be an integer", &index)),
            Ok(index) => index.try_into().map_err(|_| unordered())?,
        };
        if index >= count || starts.last().is_some_and(|&last| index <= last) {
            return Err(unordered());
        }
        starts.push(index);
    }
    Ok(starts)
}

/// The multiword tokens of a document: the text of every token and its words, consecutive words
/// of the `count` words of the document in order
fn multiword_tokens(
    document: &Bound<'_, PyAny>,
    count: usize,
) -> PyResult<Vec<(String, Range<usize>)>> {
    let py = document.py();
    let unordered = || {
        PyValueError::new_err(
            "The words of the multiword tokens must be consecutive words of the document in order",
        )
    };
    let (mut tokens, mut next) = (Vec::new(), 0);
    for token in
        document_attribute(document, &PyString::intern(py, "multiword_tokens"))?.try_iter()?
    {
        let token = token?;
        let text = token_attribute(&token, &PyString::intern(py, "text"))?;
        let Ok(text) = text.cast::<PyString>() else {
            return Err(type_error("The text of a token must be a string", &text));
        };
        let text = lossy(text)?.0;
        let mut range: Option<Range<usize>> = None;
        for word in token_attribute(&token, &PyString::intern(py, "words"))?.try_iter()? {
            let index = token_attribute(&word?, &PyString::intern(py, "index"))?;
            let index: usize = match index.extract::<isize>() {
                // An index past isize is out of the document
                Err(err) if err.is_instance_of::<PyOverflowError>(py) => return Err(unordered()),
                Err(_) => return Err(type_error("The index of a word must be an integer", &index)),
                Ok(index) => index.try_into().map_err(|_| unordered())?,
            };
            range = match range {
                None if index >= next => Some(index..index + 1),
                Some(range) if index == range.end => Some(range.start..index + 1),
                _ => return Err(unordered()),
            };
        }
        // A token without words gives no words
        let Some(range) = range else { continue };
        if range.end > count {
            return Err(unordered());
        }
        next = range.end;
        tokens.push((text, range));
    }
    Ok(tokens)
}

/// A Python string as a Rust string, and whether it changed: a lone surrogate (`surrogateescape`,
/// `os.fsdecode`) is U+FFFD
fn lossy(word: &Bound<'_, PyString>) -> PyResult<(String, bool)> {
    if let Ok(text) = word.to_str() {
        return Ok((text.to_owned(), false));
    }
    let encoded = word.call_method1("encode", ("utf-16-le", "surrogatepass"))?;
    let bytes = encoded.extract::<Vec<u8>>()?;
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&pair| u16::from_le_bytes(pair))
        .collect();
    Ok((String::from_utf16_lossy(&units), true))
}

/// A word as a Rust string; lone surrogates are replaced with U+FFFD
fn text(word: &Bound<'_, PyAny>) -> PyResult<String> {
    let Ok(word) = word.cast::<PyString>() else {
        return Err(type_error("A word must be a string", word));
    };
    Ok(lossy(word)?.0)
}

/// An attribute of a document: an object without it is not a document
fn document_attribute<'py>(
    document: &Bound<'py, PyAny>,
    name: &Bound<'py, PyString>,
) -> PyResult<Bound<'py, PyAny>> {
    document.getattr(name).map_err(|err| {
        attribute_error(
            err,
            "Expected an anyseg.Document or an object with column(), multiword_tokens and set_columns()",
            document,
        )
    })
}

/// An attribute of a multiword token or of its word: `text`, `words`, `index`
fn token_attribute<'py>(
    object: &Bound<'py, PyAny>,
    name: &Bound<'py, PyString>,
) -> PyResult<Bound<'py, PyAny>> {
    object.getattr(name).map_err(|err| {
        let message =
            format!("A multiword token has text and words, and a word has index: no {name}");
        attribute_error(err, &message, object)
    })
}

/// An attribute of a sentence or of its word: `words`, `index`
fn sentence_attribute<'py>(
    object: &Bound<'py, PyAny>,
    name: &Bound<'py, PyString>,
) -> PyResult<Bound<'py, PyAny>> {
    object.getattr(name).map_err(|err| {
        let message = format!("A sentence has words, and a word has index: no {name}");
        attribute_error(err, &message, object)
    })
}

/// A `TypeError` for an object without an attribute, caused by the `AttributeError`: a mistake
/// inside a property of the object raises it too
fn attribute_error(err: PyErr, message: &str, object: &Bound<'_, PyAny>) -> PyErr {
    let py = object.py();
    if !err.is_instance_of::<PyAttributeError>(py) {
        return err;
    }
    let error = type_error(message, object);
    error.set_cause(py, Some(err));
    error
}

fn type_error(message: &str, value: &Bound<'_, PyAny>) -> PyErr {
    let name = value
        .get_type()
        .name()
        .map_or_else(|_| "?".into(), |name| name.to_string());
    PyTypeError::new_err(format!("{message}, not {name}"))
}

#[pymodule]
fn _esmorph(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<Analyzer>()?;
    m.add_class::<Analysis>()?;
    m.add("FormNotFoundError", m.py().get_type::<FormNotFoundError>())?;
    m.add_function(wrap_pyfunction!(_analysis, m)?)?;
    m.add_function(wrap_pyfunction!(_analyzer, m)?)?;
    m.add_function(wrap_pyfunction!(_analyses_analyzer, m)?)?;
    m.add_function(wrap_pyfunction!(_main, m)?)?;
    m.add("__version__", package_version())?;
    m.add(
        "__all__",
        ["Analysis", "Analyzer", "FormNotFoundError", "__version__"],
    )?;
    Ok(())
}

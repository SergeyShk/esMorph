//! Constraints of Spanish on the analyses the context model chooses in a sentence

use super::{Analysis, Dictionary, Source};
use crate::{clitics, rules};

/// Clitic pronouns before a verb: a noun or an article cannot follow them
const PROCLITICS: [&str; 5] = ["me", "te", "se", "nos", "os"];
/// Forms of an article that are also the clitic pronouns of an object
const ARTICLE_CLITICS: [&str; 4] = ["la", "las", "los", "lo"];
/// Forms shared by `ser` and `ir`: the preterite and the past subjunctive
const SER_IR: [&str; 19] = [
    "fui",
    "fuiste",
    "fue",
    "fuimos",
    "fuisteis",
    "fueron",
    "fuera",
    "fueras",
    "fuéramos",
    "fuerais",
    "fueran",
    "fuese",
    "fueses",
    "fuésemos",
    "fueseis",
    "fuesen",
    "fuere",
    "fueres",
    "fueren",
];
/// Parts of speech of a word that heads the goal of `ir a`: `fue a casa`, `fue a ver`; a pronoun
/// after `fue a` is mostly a cleft (`fue a ella a quien`)
const GOAL: [&str; 5] = ["DET", "NOUN", "PROPN", "NUM", "VERB"];
/// Words of the prepositional phrases `a ... de`, which are no goal: `fue a partir de 1990`, `fue
/// a finales del siglo`
const LOCUTIONS: [&str; 18] = [
    "base",
    "cambio",
    "cargo",
    "causa",
    "consecuencia",
    "costa",
    "excepción",
    "falta",
    "favor",
    "finales",
    "fuerza",
    "mediados",
    "partir",
    "pesar",
    "petición",
    "principios",
    "raíz",
    "través",
];
/// Adverbial phrases `al ...`, which are no goal of `ir`: `fue al principio difícil`
const AL_PHRASES: [&str; 12] = [
    "cabo",
    "contrario",
    "fin",
    "final",
    "instante",
    "menos",
    "mismo",
    "parecer",
    "principio",
    "propio",
    "punto",
    "revés",
];
/// Words a verb follows, not a noun without a determiner: the negation and the subjects `tú` and
/// `yo`
const BEFORE_VERB: [&str; 3] = ["no", "tú", "yo"];
/// Lemmas of the verbs followed by a bare infinitive: `puede ser`, `suele parecer`, but `tiene
/// poder`, `perdió poder`
const BEFORE_INFINITIVE: [&str; 16] = [
    "conseguir",
    "deber",
    "decidir",
    "desear",
    "esperar",
    "intentar",
    "lograr",
    "necesitar",
    "parecer",
    "pensar",
    "poder",
    "preferir",
    "pretender",
    "querer",
    "saber",
    "soler",
];
/// Verbs that are auxiliaries before an infinitive and full verbs without one: `puede ser`, `debe
/// de haber`, but `no puedo más`, `debe dinero`
const MODALS: [&str; 2] = ["deber", "poder"];
/// Verbs the treebanks read as full verbs, but for a non-finite form before an infinitive: `quiere
/// venir`, `¿quieres un café?`, `sabe nadar`, but `de querer robarle`, `sin saber defender`
const FULL_MODALS: [&str; 2] = ["querer", "saber"];
/// Words that end the clause of a modal verb before its infinitive: `puede que sea`
const CLAUSE_END: [&str; 8] = [".", ";", ":", "?", "!", "¿", "¡", "que"];
/// How many tokens after a modal verb its infinitive may come: `¿puede un país pedir`
const INFINITIVE_REACH: usize = 10;
/// How many words before the comma of `que` the clause of `tan` reaches
const CONSEQUENCE_REACH: usize = 8;
/// The least probability the model gives a word of the dictionary in a sentence in capitals that
/// takes the place of a name by its capitals
const CAPITALS_SHARE: f64 = 0.05;
/// Clitics of the first and the second person, accusative or dative by the verb
const PERSONAL_CLITICS: [(&str, &str, &str); 4] = [
    ("me", "1", "Sing"),
    ("te", "2", "Sing"),
    ("nos", "1", "Plur"),
    ("os", "2", "Plur"),
];
/// Verbs that take the person of a clitic as a dative with no direct object: of the kind of
/// `gustar`, of saying and giving, and intransitive ones (`me parece`, `me dijo`, `me es
/// imposible`)
const DATIVE_VERBS: [&str; 37] = [
    "apetecer",
    "bastar",
    "contar",
    "costar",
    "dar",
    "deber",
    "decir",
    "doler",
    "encantar",
    "enseñar",
    "escribir",
    "explicar",
    "faltar",
    "fascinar",
    "gustar",
    "hablar",
    "importar",
    "interesar",
    "llegar",
    "mentir",
    "mostrar",
    "ocurrir",
    "ofrecer",
    "parecer",
    "pasar",
    "pedir",
    "permitir",
    "preguntar",
    "quedar",
    "recordar",
    "resultar",
    "salir",
    "ser",
    "sobrar",
    "suceder",
    "tocar",
    "venir",
];
/// Lemmas of the titles that an abbreviation before a name stands for: `Sr.`, `Dra.`, `Fr.`, `Sto.`
const TITLES: [&str; 21] = [
    "don",
    "doña",
    "doctor",
    "doctora",
    "fray",
    "general",
    "hermana",
    "hermano",
    "licenciado",
    "licenciada",
    "madre",
    "padre",
    "profesor",
    "profesora",
    "san",
    "santa",
    "santo",
    "señor",
    "señora",
    "señorita",
    "sor",
];
/// Words after a verb that open the clause of its object: `me dijo que`, `te pregunto si`
const OBJECT_CLAUSE: [&str; 9] = [
    "que", "si", "qué", "cómo", "dónde", "cuándo", "cuánto", "quién", "cuál",
];
/// Shares of the verbs of a form in the counts of the dictionary: the model, which sees no lemma,
/// does not choose a verb below RARE where another is above FREQUENT
const RARE: f64 = 0.2;
const FREQUENT: f64 = 0.6;
/// Parts of speech of the word after an imperative opening a sentence, not after a name:
/// `Indique si`, `Diga usted`, `Señale el`, but `Defensa quiere`, `Hacienda ya`
const AFTER_IMPERATIVE: [&str; 4] = ["SCONJ", "PRON", "DET", "ADP"];

impl Dictionary {
    /// Applies the constraints to the analyses of the words of a sentence, ranked by the context
    /// model; `shares` - the shares of the verbs of every word by `verb_shares`, `start` - whether
    /// the words start the sentence, `caps` - whether they are in capitals. A constraint moves the
    /// analysis it chooses to the front, and the probabilities stay those of the model
    pub(crate) fn constrain(
        &self,
        words: &[&str],
        sentence: &mut [Vec<Analysis>],
        shares: &[Vec<(String, f64)>],
        start: bool,
        caps: bool,
    ) {
        let lower: Vec<String> = words.iter().map(|word| word.to_lowercase()).collect();
        // Again when a rule chose: a rule that looks ahead (`modal`, `clitic_case`) sees the words
        // after it as the rules chose them, not as the model read them (`te habrá dicho`, `debo
        // decir`)
        if self.constrain_once(words, &lower, sentence, shares, start, caps) {
            self.constrain_once(words, &lower, sentence, shares, start, caps);
        }
    }

    /// One pass of `constrain` over the words of a sentence; whether it moved an analysis
    fn constrain_once(
        &self,
        words: &[&str],
        lower: &[String],
        sentence: &mut [Vec<Analysis>],
        shares: &[Vec<(String, f64)>],
        start: bool,
        caps: bool,
    ) -> bool {
        let mut moved = false;
        for at in 0..sentence.len() {
            let chosen = self
                .capitals_word(words[at], &sentence[at], caps)
                .or_else(|| self.title(words, sentence, at, caps))
                .or_else(|| clitic_homonym(&lower[at], &sentence[at]))
                .or_else(|| self.article_clitic(lower, sentence, at))
                .or_else(|| self.infinitive(sentence, at))
                .or_else(|| self.participle(lower, sentence, at))
                .or_else(|| self.modal(lower, sentence, at))
                .or_else(|| self.se_dative(lower, sentence, at))
                .or_else(|| self.clitic_case(lower, sentence, at))
                .or_else(|| self.locution_verb(lower, sentence, at))
                .or_else(|| self.ser_ir(lower, sentence, at))
                .or_else(|| self.consecutive_que(lower, sentence, at))
                .or_else(|| self.basta(lower, sentence, at))
                .or_else(|| self.verb_after(words, lower, sentence, at))
                .or_else(|| self.opening_word(words, sentence, at, start))
                .or_else(|| self.question_verb(words, sentence, at))
                .or_else(|| self.imperative_of_usted(lower, sentence, at))
                .or_else(|| self.opening_clitic(words, lower, sentence, at, start))
                .or_else(|| self.name_without_accent(words, sentence, at, start));
            if let Some(index) = chosen {
                promote(&mut sentence[at], index);
                moved |= index > 0;
            }
            // Also of the verb a rule chose: `no temas` is `temer`, not `temar`
            let after_clitic = at > 0
                && PROCLITICS.contains(&lower[at - 1].as_str())
                && self.top_pos(sentence, at - 1) == "PRON";
            let after_se = at > 0 && lower[at - 1] == "se";
            let before_infinitive = self.top_verb_form(sentence, at + 1, "Inf");
            if let Some(index) = self.frequent_lemma(
                &sentence[at],
                &shares[at],
                after_clitic,
                after_se,
                before_infinitive,
            ) {
                promote(&mut sentence[at], index);
                moved |= index > 0;
            }
        }
        moved
    }

    /// Part of speech of an analysis
    fn pos(&self, analysis: &Analysis) -> &str {
        self.ud_tag(analysis.ud).map_or("", |tag| tag.pos())
    }

    /// Whether an analysis has a feature with a value among its values
    fn has(&self, analysis: &Analysis, name: &str, value: &str) -> bool {
        self.ud_tag(analysis.ud).is_some_and(|tag| {
            tag.feats()
                .any(|(feat, values)| feat == name && values.split(',').any(|v| v == value))
        })
    }

    /// Part of speech of the first analysis of a word
    fn top_pos<'a>(&'a self, sentence: &'a [Vec<Analysis>], at: usize) -> &'a str {
        sentence
            .get(at)
            .and_then(|list| list.first())
            .map_or("", |analysis| self.pos(analysis))
    }

    /// Whether the first analysis of a word is a verb form with a value of `VerbForm`
    fn top_verb_form(&self, sentence: &[Vec<Analysis>], at: usize, form: &str) -> bool {
        sentence
            .get(at)
            .and_then(|list| list.first())
            .is_some_and(|analysis| {
                matches!(self.pos(analysis), "VERB" | "AUX") && self.has(analysis, "VerbForm", form)
            })
    }

    /// An article before a finite verb is the clitic pronoun: `no la descubras`, `¿dónde las has
    /// puesto?`, and so is `la` or `lo` before a plural noun that may be a finite verb (`la ves`,
    /// `lo preguntas`); after a preposition or a determiner it stays an article (`de la luthiere`),
    /// and after a preposition, which no clitic follows, it is one even if the model reads a
    /// pronoun; the neuter `lo` is a pronoun there (`de lo que`), and `hasta` and `según` may be an
    /// adverb and a conjunction before a clitic (`hasta la engordan`, `según la he oído`)
    fn article_clitic(
        &self,
        lower: &[String],
        sentence: &[Vec<Analysis>],
        at: usize,
    ) -> Option<usize> {
        let list = &sentence[at];
        let form = lower[at].as_str();
        if matches!(form, "la" | "las" | "los")
            && self.pos(list.first()?) == "PRON"
            && at > 0
            && self.top_pos(sentence, at - 1) == "ADP"
            && !matches!(lower[at - 1].as_str(), "hasta" | "según")
        {
            return list.iter().position(|analysis| self.pos(analysis) == "DET");
        }
        // No clitic goes before an imperative: `¡viva la libertá!`, where `libertá` is a word
        let imperative = sentence.get(at + 1).is_some_and(|next| {
            let finite: Vec<&Analysis> = (next.iter())
                .filter(|analysis| {
                    matches!(self.pos(analysis), "VERB" | "AUX")
                        && self.has(analysis, "VerbForm", "Fin")
                })
                .collect();
            !finite.is_empty()
                && finite
                    .iter()
                    .all(|analysis| self.has(analysis, "Mood", "Imp"))
        });
        let verb = (self.top_verb_form(sentence, at + 1, "Fin") && !imperative)
            || (matches!(form, "la" | "lo")
                && (self.plural_verb(sentence, at + 1)
                    || self.no_article_noun(form, sentence, at + 1)));
        if !ARTICLE_CLITICS.contains(&form)
            || self.pos(list.first()?) != "DET"
            || !verb
            || (at > 0 && matches!(self.top_pos(sentence, at - 1), "ADP" | "DET"))
        {
            return None;
        }
        list.iter()
            .position(|analysis| self.pos(analysis) == "PRON")
    }

    /// A word the model reads as a common noun right after a verb of BEFORE_INFINITIVE is its
    /// infinitive: `puede ser`, `suele parecer`
    fn infinitive(&self, sentence: &[Vec<Analysis>], at: usize) -> Option<usize> {
        let list = &sentence[at];
        let before = at
            .checked_sub(1)
            .and_then(|before| sentence[before].first())?;
        if self.pos(list.first()?) != "NOUN"
            || !matches!(self.pos(before), "VERB" | "AUX")
            || !BEFORE_INFINITIVE.contains(&before.lemma.as_str())
        {
            return None;
        }
        list.iter().position(|analysis| {
            matches!(self.pos(analysis), "VERB" | "AUX") && self.has(analysis, "VerbForm", "Inf")
        })
    }

    /// In a sentence in capitals a word the dictionary has is no name by its capitals: `EL
    /// MINISTRO` is `ministro`, while `MADRID` stays the name of the dictionary and an acronym
    /// stays a name when the model gives the word of the dictionary less than CAPITALS_SHARE: in
    /// `LA ONU Y LA OTAN` `OTAN` is no `otar`
    fn capitals_word(&self, word: &str, list: &[Analysis], caps: bool) -> Option<usize> {
        let top = list.first()?;
        if !caps || top.source != Source::Rule || self.pos(top) != "PROPN" {
            return None;
        }
        list.iter()
            .position(|analysis| analysis.source != Source::Rule)
            .filter(|&at| {
                // ... and so does an acronym of the dictionary: `EL IVA`, not `SR.`
                list[at].prob >= CAPITALS_SHARE
                    && (word.contains('.') || !self.has(&list[at], "Abbr", "Yes"))
            })
    }

    /// A capitalized abbreviation of the dictionary that the model reads as a name by its capital
    /// letter is the pronoun the dictionary has (`Ud.`, `Vd.`), and before a capitalized word the
    /// noun of a title of TITLES: `el Sr. García` and `el Sr. D. Adolfo` are `señor`, `la Dra.
    /// López` is `doctora`, `D.ª María` is `doña`, but `Cap. II` and `Ing. González` stay; an
    /// abbreviation of one letter is an initial (`D. García`, `P. Pérez`), and so is one after an
    /// initial (`J. D. Salinger`, but `el Excmo. Sr. Presidente`); in a sentence in capitals every
    /// word counts as capitalized (`EL SR. GARCÍA`)
    fn title(
        &self,
        words: &[&str],
        sentence: &[Vec<Analysis>],
        at: usize,
        caps: bool,
    ) -> Option<usize> {
        let capital = |word: &str| caps || word.chars().next().is_some_and(char::is_uppercase);
        let list = &sentence[at];
        let top = list.first()?;
        let word = words[at];
        if top.source != Source::Rule
            || self.pos(top) != "PROPN"
            || !(word.contains('.') && rules::abbreviated(word))
            || !capital(word)
            || word.chars().filter(|c| c.is_alphabetic()).count() < 2
        {
            return None;
        }
        let known = |analysis: &Analysis, pos: &str| {
            analysis.source == Source::Dictionary && self.pos(analysis) == pos
        };
        if let Some(pronoun) = list.iter().position(|analysis| known(analysis, "PRON")) {
            return Some(pronoun);
        }
        let before_name = (words.get(at + 1)).is_some_and(|next| {
            next.chars().next().is_some_and(char::is_alphabetic) && capital(next)
        });
        let after_initial = at > 0
            && words[at - 1].ends_with('.')
            && words[at - 1].chars().filter(|c| c.is_alphabetic()).count() == 1
            && self.top_pos(sentence, at - 1) == "PROPN";
        if !before_name || after_initial {
            return None;
        }
        (list.iter()).position(|analysis| {
            known(analysis, "NOUN") && TITLES.contains(&analysis.lemma.as_str())
        })
    }

    /// A verb of MODALS is an auxiliary when an infinitive follows it and a full verb otherwise,
    /// one of FULL_MODALS a full verb but for a non-finite form before an infinitive: `¿quieres un
    /// café?`, `debo dinero`, `puede que sea`, `no puedo más`
    fn modal(&self, lower: &[String], sentence: &[Vec<Analysis>], at: usize) -> Option<usize> {
        let list = &sentence[at];
        let top = list.first()?;
        let pos = self.pos(top);
        let lemma = top.lemma.as_str();
        let infinitive = || self.infinitive_ahead(lower, sentence, at);
        let wanted = if MODALS.contains(&lemma) {
            match (pos, infinitive()) {
                ("AUX", false) => "VERB",
                ("VERB", true) => "AUX",
                _ => return None,
            }
        } else if FULL_MODALS.contains(&lemma)
            && pos == "AUX"
            && (self.has(top, "VerbForm", "Fin") || !infinitive())
        {
            "VERB"
        } else {
            return None;
        };
        list.iter()
            .position(|analysis| analysis.lemma == lemma && self.pos(analysis) == wanted)
    }

    /// Whether an infinitive follows a word in its clause, past adverbs, clitics, a subject and
    /// `de`: `puede, además, autogenerarse`, `¿cómo podrán los ciudadanos creer`; a finite verb or
    /// the end of the clause comes first otherwise. An imperative right after the word, past
    /// clitics, is an infinitive that lost its `-r`, as no imperative follows a modal verb: `no
    /// puedo llevalos`
    fn infinitive_ahead(&self, lower: &[String], sentence: &[Vec<Analysis>], at: usize) -> bool {
        let mut right_after = true;
        for next in (at + 1..sentence.len()).take(INFINITIVE_REACH) {
            if CLAUSE_END.contains(&lower[next].as_str()) {
                return false;
            }
            if self.top_verb_form(sentence, next, "Inf") {
                return true;
            }
            if self.top_verb_form(sentence, next, "Fin") {
                return right_after
                    && (sentence[next].first()).is_some_and(|top| self.has(top, "Mood", "Imp"));
            }
            right_after &= clitics::is_clitic(&lower[next]);
        }
        false
    }

    /// A clitic of the first or the second person before a verb is a dative when the verb has
    /// another object (`me lo dio`, `me dio el libro`, `me dijo que`, `me permitió entrar`), after
    /// `se` (`se nos complicó`) and with a verb of DATIVE_VERBS, an accusative otherwise: `me
    /// miró`, `te quiero mucho`, `nos atacan`; it is no reflexive when it does not agree with a
    /// finite verb: `te quiero`
    fn clitic_case(
        &self,
        lower: &[String],
        sentence: &[Vec<Analysis>],
        at: usize,
    ) -> Option<usize> {
        let &(_, person, number) =
            (PERSONAL_CLITICS.iter()).find(|(form, _, _)| *form == lower[at])?;
        let list = &sentence[at];
        let top = list.first()?;
        if self.pos(top) != "PRON" {
            return None;
        }
        // The verb after the clitics and the auxiliaries: `me lo ha dado`
        let mut host = at + 1;
        let mut accusative = false;
        while host < sentence.len() && clitics::is_clitic(&lower[host]) {
            accusative |= ARTICLE_CLITICS.contains(&lower[host].as_str());
            host += 1;
        }
        let verb = |at: usize| matches!(self.top_pos(sentence, at), "VERB" | "AUX");
        if !verb(host) {
            return None;
        }
        let finite = sentence[host].first()?;
        let agrees = !self.has(finite, "VerbForm", "Fin")
            || (self.has(finite, "Person", person) && self.has(finite, "Number", number));
        if self.has(top, "Reflex", "Yes") && agrees {
            return None;
        }
        // ... and the verb whose infinitive the clitic climbed from: `te quiero ayudar`, `te vengo
        // a buscar`, while `te quiero decir algo` is `decir`
        let mut main = host;
        loop {
            let infinitive = |at: usize| self.top_verb_form(sentence, at, "Inf");
            let lemma = sentence[main].first()?.lemma.as_str();
            let auxiliary = self.top_pos(sentence, main) == "AUX"
                && ["Part", "Ger", "Inf"]
                    .iter()
                    .any(|form| self.top_verb_form(sentence, main + 1, form));
            let before_infinitive = BEFORE_INFINITIVE.contains(&lemma)
                && !DATIVE_VERBS.contains(&lemma)
                && infinitive(main + 1);
            if auxiliary || before_infinitive {
                main += 1;
            } else if matches!(lemma, "ir" | "venir" | "volver")
                && lower.get(main + 1).is_some_and(|word| word == "a")
                && infinitive(main + 2)
            {
                main += 2;
            } else {
                break;
            }
        }
        let lemma = sentence[main].first()?.lemma.as_str();
        let dative = accusative
            || (at > 0 && lower[at - 1] == "se")
            || DATIVE_VERBS.contains(&lemma)
            || self.object_after(lower, sentence, main);
        let case = if dative { "Dat" } else { "Acc" };
        if self.has(top, "Case", case) && !self.has(top, "Reflex", "Yes") {
            return None;
        }
        list.iter().position(|analysis| {
            self.pos(analysis) == "PRON"
                && self.has(analysis, "Case", case)
                && !self.has(analysis, "Reflex", "Yes")
        })
    }

    /// `se` before an accusative clitic of the third person stands for `le`, a dative: `se lo
    /// di`, `se la explicó`, as the enclitic of `díselo`; reflexive as in the treebanks unless the
    /// finite verb after the clitics is of the first or the second person (`se lo di`)
    fn se_dative(&self, lower: &[String], sentence: &[Vec<Analysis>], at: usize) -> Option<usize> {
        let list = &sentence[at];
        if lower[at] != "se"
            || self.pos(list.first()?) != "PRON"
            || !(lower.get(at + 1)).is_some_and(|next| ARTICLE_CLITICS.contains(&next.as_str()))
            || self.top_pos(sentence, at + 1) != "PRON"
        {
            return None;
        }
        let verb = (at + 1..sentence.len())
            .find(|&next| !ARTICLE_CLITICS.contains(&lower[next].as_str()))
            .and_then(|next| sentence[next].first());
        let reflexive = !verb.is_some_and(|verb| {
            matches!(self.pos(verb), "VERB" | "AUX")
                && self.has(verb, "VerbForm", "Fin")
                && (self.has(verb, "Person", "1") || self.has(verb, "Person", "2"))
        });
        let dative = |analysis: &Analysis| {
            self.pos(analysis) == "PRON"
                && self.has(analysis, "Case", "Dat")
                && self.has(analysis, "Reflex", "Yes") == reflexive
        };
        if dative(&list[0]) {
            return None;
        }
        list.iter().position(dative)
    }

    /// The case of a clitic of the first or the second person after a verb in one token and
    /// whether it is reflexive, by the verb alone: a reflexive accusative with a finite verb it
    /// agrees with, a dative with a verb of DATIVE_VERBS (`dime`, `decirme`), an accusative with
    /// another finite verb (`llámame`) and a reflexive accusative with an infinitive or a gerund
    /// (`dedicarme`)
    pub(crate) fn enclitic_case(
        &self,
        clitic: &str,
        host: &Analysis,
    ) -> Option<(&'static str, bool)> {
        let &(_, person, number) =
            (PERSONAL_CLITICS.iter()).find(|(form, _, _)| *form == clitic)?;
        if !matches!(self.pos(host), "VERB" | "AUX") {
            return None;
        }
        let finite = self.has(host, "VerbForm", "Fin");
        let agrees = self.has(host, "Person", person) && self.has(host, "Number", number);
        Some(
            match (finite, agrees, DATIVE_VERBS.contains(&host.lemma.as_str())) {
                (true, true, _) => ("Acc", true),
                (_, _, true) => ("Dat", false),
                (true, false, false) => ("Acc", false),
                (false, _, false) => ("Acc", true),
            },
        )
    }

    /// Whether an analysis has a case and is reflexive or not
    pub(crate) fn has_case(&self, analysis: &Analysis, case: &str, reflexive: bool) -> bool {
        self.has(analysis, "Case", case) && self.has(analysis, "Reflex", "Yes") == reflexive
    }

    /// Whether a verb has an object after it, past adverbs: a noun phrase, a clause or an
    /// infinitive (`dio el libro`, `dio buenos consejos`, `dijo que`, `preguntó cómo`, `permitió
    /// entrar`)
    fn object_after(&self, lower: &[String], sentence: &[Vec<Analysis>], verb: usize) -> bool {
        let next = (verb + 1..sentence.len())
            .find(|&next| {
                self.top_pos(sentence, next) != "ADV"
                    || OBJECT_CLAUSE.contains(&lower[next].as_str())
            })
            .unwrap_or(sentence.len());
        if next == sentence.len() {
            return false;
        }
        let pos = self.top_pos(sentence, next);
        let noun_after_adjectives = || {
            (next..sentence.len())
                .find(|&at| !matches!(self.top_pos(sentence, at), "ADJ" | "ADV"))
                .is_some_and(|at| self.top_pos(sentence, at) == "NOUN")
        };
        OBJECT_CLAUSE.contains(&lower[next].as_str())
            || matches!(pos, "DET" | "NOUN" | "PROPN" | "NUM")
            || (pos == "PRON" && !clitics::is_clitic(&lower[next]))
            || (pos == "ADJ" && noun_after_adjectives())
            || self.top_verb_form(sentence, next, "Inf")
    }

    /// A word right after a form of `haber` but `hay` that the model reads as a noun or an
    /// adjective is the participle of a compound tense, masculine and singular, when the dictionary
    /// has one, and `haber` before such a participle is the auxiliary: `habrá costado`, `hubiera
    /// estado`, `me has convencido`, not `hay partido` or `habían partidos`
    fn participle(&self, lower: &[String], sentence: &[Vec<Analysis>], at: usize) -> Option<usize> {
        let compound = |participle: usize| {
            let haber = participle
                .checked_sub(1)
                .and_then(|before| sentence[before].first());
            haber.is_some_and(|haber| haber.lemma == "haber") && lower[participle - 1] != "hay"
        };
        let masculine_singular = |analysis: &Analysis| {
            self.pos(analysis) == "VERB"
                && self.has(analysis, "VerbForm", "Part")
                && !self.has(analysis, "Gender", "Fem")
                && !self.has(analysis, "Number", "Plur")
        };
        let list = &sentence[at];
        let top = list.first()?;
        if compound(at) && matches!(self.pos(top), "NOUN" | "ADJ") {
            return list.iter().position(masculine_singular);
        }
        let next = sentence.get(at + 1)?;
        if top.lemma == "haber"
            && self.pos(top) == "VERB"
            && compound(at + 1)
            && (next.first()).is_some_and(|next| {
                masculine_singular(next) || matches!(self.pos(next), "NOUN" | "ADJ")
            })
            && next.iter().any(masculine_singular)
        {
            return list
                .iter()
                .position(|analysis| analysis.lemma == "haber" && self.pos(analysis) == "AUX");
        }
        None
    }

    /// `pesar` of `a pesar de` is the infinitive, as in the treebanks; the model, trained without
    /// these tokens, keeps the noun elsewhere (`con profundo pesar`)
    fn locution_verb(
        &self,
        lower: &[String],
        sentence: &[Vec<Analysis>],
        at: usize,
    ) -> Option<usize> {
        let word = |at: usize| lower.get(at).map_or("", String::as_str);
        if word(at) != "pesar"
            || !matches!(word(at.checked_sub(1)?), "a" | "á")
            || !matches!(word(at + 1), "de" | "del")
        {
            return None;
        }
        sentence[at].iter().position(|analysis| {
            self.pos(analysis) == "VERB" && self.has(analysis, "VerbForm", "Inf")
        })
    }

    /// `que` after a comma is the conjunction of the consequence in a clause with `tan` and an
    /// adjective or an adverb, or after `tanto` and a noun: `tan cierto es eso, que`, `con tanta
    /// premura, que`, not `tan solo cinco países, que`
    fn consecutive_que(
        &self,
        lower: &[String],
        sentence: &[Vec<Analysis>],
        at: usize,
    ) -> Option<usize> {
        if lower[at] != "que" || at < 3 || lower[at - 1] != "," {
            return None;
        }
        let tan = (at.saturating_sub(CONSEQUENCE_REACH + 1)..at - 2)
            .rev()
            .take_while(|&before| lower[before].chars().any(char::is_alphanumeric))
            .any(|before| {
                lower[before] == "tan"
                    && !matches!(lower[before + 1].as_str(), "solo" | "sólo")
                    && matches!(self.top_pos(sentence, before + 1), "ADJ" | "ADV")
            });
        let tanto = matches!(
            lower[at - 3].as_str(),
            "tanto" | "tanta" | "tantos" | "tantas"
        ) && self.top_pos(sentence, at - 2) == "NOUN";
        if !(tan || tanto) || self.top_pos(sentence, at) == "SCONJ" {
            return None;
        }
        sentence[at]
            .iter()
            .position(|analysis| self.pos(analysis) == "SCONJ")
    }

    /// `basta` alone in its sentence or with `ya` is the verb `bastar`: `¡Basta!`, `Basta ya.`
    fn basta(&self, lower: &[String], sentence: &[Vec<Analysis>], at: usize) -> Option<usize> {
        let alone = lower.iter().enumerate().all(|(other, word)| {
            other == at || word == "ya" || !word.chars().any(char::is_alphanumeric)
        });
        if lower[at] != "basta" || !alone || self.top_pos(sentence, at) == "VERB" {
            return None;
        }
        sentence[at]
            .iter()
            .position(|analysis| analysis.lemma == "bastar" && self.pos(analysis) == "VERB")
    }

    /// A form of `ser` and `ir` is `ir` after a reflexive clitic or with it as an enclitic but
    /// before a predicate (`se fue`, `me fui de casa`, `fuime`, not `me fue muy útil`), before `a`
    /// and its goal (`fue a casa`, `fueron a ver`, not `fue a partir de`, `fue al principio`, `fue
    /// a las cinco`) and before a gerund (`fue cayendo`)
    fn ser_ir(&self, lower: &[String], sentence: &[Vec<Analysis>], at: usize) -> Option<usize> {
        let list = &sentence[at];
        let top = list.first()?;
        let enclitic = matches!(top.words.as_slice(), [host, clitic]
            if SER_IR.contains(&host.as_str()) && PROCLITICS.contains(&clitic.as_str()));
        if !(SER_IR.contains(&lower[at].as_str()) || enclitic) || top.lemma == "ir" {
            return None;
        }
        let word = |at: usize| lower.get(at).map_or("", String::as_str);
        let next = word(at + 1);
        // The predicate after the adverbs before it: `me fue muy difícil`
        let predicate = (at + 1..sentence.len())
            .find(|&next| self.top_pos(sentence, next) != "ADV")
            .unwrap_or(sentence.len());
        // `de` after a reflexive clitic that agrees with the form is where it goes from: `se fue
        // de casa`, `me fui de casa`, while a dative takes `ser`: `me fue de gran ayuda`
        let clitic = match enclitic {
            true => top.words.get(1).map_or("", String::as_str),
            false => at
                .checked_sub(1)
                .map_or("", |before| lower[before].as_str()),
        };
        let person = |person: &str, number: Option<&str>| {
            self.has(top, "Person", person)
                && number.is_none_or(|number| self.has(top, "Number", number))
        };
        let reflexive = match clitic {
            "se" => person("3", None),
            "me" => person("1", Some("Sing")),
            "te" => person("2", Some("Sing")),
            "nos" => person("1", Some("Plur")),
            "os" => person("2", Some("Plur")),
            _ => false,
        };
        let after_clitic = (enclitic || at > 0 && PROCLITICS.contains(&lower[at - 1].as_str()))
            && (!matches!(next, "de" | "del") || reflexive)
            && self.top_pos(sentence, predicate) != "ADJ"
            && !self.top_verb_form(sentence, predicate, "Part");
        let locution = (LOCUTIONS.contains(&word(at + 2)) && matches!(word(at + 3), "de" | "del"))
            || (next == "al" && AL_PHRASES.contains(&word(at + 2)))
            || (matches!(next, "a" | "á") && word(at + 2) == "la" && word(at + 3) == "vez");
        let hour = matches!(word(at + 2), "la" | "las") && self.top_pos(sentence, at + 3) == "NUM";
        // `á` is the preposition in older writing: `fué á ocultarse`; `al` before an infinitive
        // is when, not where: `fue al ver a su hijo`
        let goal = matches!(next, "a" | "á" | "al")
            && !locution
            && !hour
            && !(next == "al" && self.top_verb_form(sentence, at + 2, "Inf"))
            && (next == "al" || GOAL.contains(&self.top_pos(sentence, at + 2)));
        let gerund = self.top_verb_form(sentence, at + 1, "Ger");
        // The adverb `fuera` after a verb, a preposition or an adverb has no goal: `echó fuera a`
        let adverb = self.pos(top) == "ADV"
            && at > 0
            && matches!(
                self.top_pos(sentence, at - 1),
                "VERB" | "AUX" | "ADP" | "ADV"
            );
        if !(after_clitic || ((goal || gerund) && !adverb)) {
            return None;
        }
        list.iter().position(|analysis| analysis.lemma == "ir")
    }

    /// Whether the model reads a word after `la` or `lo` as a noun that the article cannot take and
    /// that may be a finite verb: no noun follows `lo` (`lo mato`), which goes before an adjective
    /// (`lo presente`), and `la` takes no masculine noun (`yo la amo`)
    fn no_article_noun(&self, article: &str, sentence: &[Vec<Analysis>], at: usize) -> bool {
        let Some(list) = sentence.get(at) else {
            return false;
        };
        let noun = |analysis: &Analysis| self.pos(analysis) == "NOUN";
        let fits = match article {
            "lo" => !list.iter().any(|analysis| self.pos(analysis) == "ADJ"),
            "la" => !(list.iter())
                .any(|analysis| noun(analysis) && !self.has(analysis, "Gender", "Masc")),
            _ => false,
        };
        (list.first()).is_some_and(noun)
            && fits
            && list.iter().any(|analysis| {
                matches!(self.pos(analysis), "VERB" | "AUX")
                    && self.has(analysis, "VerbForm", "Fin")
            })
    }

    /// Whether the model reads a word as a plural noun that may be a finite verb and is no noun in
    /// the singular: after `la` or `lo` it is the verb (`la ves`), not a noun (`la botones`)
    fn plural_verb(&self, sentence: &[Vec<Analysis>], at: usize) -> bool {
        let Some(list) = sentence.get(at) else {
            return false;
        };
        let noun = |analysis: &Analysis| self.pos(analysis) == "NOUN";
        (list.first()).is_some_and(|top| noun(top) && self.has(top, "Number", "Plur"))
            && !(list.iter()).any(|analysis| noun(analysis) && self.has(analysis, "Number", "Sing"))
            && list.iter().any(|analysis| {
                matches!(self.pos(analysis), "VERB" | "AUX")
                    && self.has(analysis, "VerbForm", "Fin")
            })
    }

    /// A word the model reads as a noun after a reflexive or a dative clitic, the negation or
    /// `tú` is a finite verb, after `yo` a verb of the first person: `que te vayas`, `no vayas`,
    /// `adonde tú vayas`, `yo bebo`; so is one it reads as
    /// an adverb, an adjective or a participle after such a clitic, which no participle follows:
    /// `se acerca`, `te quedas`, `me visto`, and a plural noun after another clitic: `le faltas`,
    /// `lo preguntas`
    fn verb_after(
        &self,
        words: &[&str],
        lower: &[String],
        sentence: &[Vec<Analysis>],
        at: usize,
    ) -> Option<usize> {
        let list = &sentence[at];
        let before = at.checked_sub(1)?;
        let clitic = PROCLITICS.contains(&lower[before].as_str())
            && self.top_pos(sentence, before) == "PRON";
        // `no` after a preposition or a determiner makes a noun negative: `punto de no retorno`;
        // `tú` and `yo` after a verb are its subject: `¿has visto tú cosa igual?`
        let negation = BEFORE_VERB.contains(&lower[before].as_str())
            && !(before > 0 && matches!(self.top_pos(sentence, before - 1), "ADP" | "DET"))
            && !(matches!(lower[before].as_str(), "tú" | "yo")
                && before > 0
                && matches!(self.top_pos(sentence, before - 1), "VERB" | "AUX"));
        // No clitic follows a preposition (`por lo duras que eran`), while a determiner may come
        // before one: `por qué lo preguntas`
        let object = matches!(lower[before].as_str(), "la" | "lo" | "le" | "les")
            && self.top_pos(sentence, before) == "PRON"
            && !(before > 0 && self.top_pos(sentence, before - 1) == "ADP")
            && (self.plural_verb(sentence, at)
                || self.no_article_noun(&lower[before], sentence, at));
        let top = list.first()?;
        let read = self.pos(top);
        // A capitalized name inside a sentence after `no` stays: `ganó Madrid y no Lima`
        let capital = words[at].chars().next().is_some_and(char::is_uppercase);
        let noun = read == "NOUN" || (read == "PROPN" && (clitic || !capital));
        let participle = matches!(read, "VERB" | "AUX") && self.has(top, "VerbForm", "Part");
        if !(((clitic || negation) && noun)
            || object
            || (clitic && (participle || matches!(read, "ADV" | "ADJ"))))
        {
            return None;
        }
        // After `yo` the verb agrees with it: `porque yo calle`, while `yo casa` stays a noun
        let person = (negation && lower[before] == "yo").then_some("1");
        list.iter().position(|analysis| {
            matches!(self.pos(analysis), "VERB" | "AUX")
                && self.has(analysis, "VerbForm", "Fin")
                && person.is_none_or(|person| self.has(analysis, "Person", person))
        })
    }

    /// A capitalized word opening a sentence that a rule reads as a name is its imperative when the
    /// dictionary has one, the model ranks it above the other words of the dictionary and a
    /// lowercase word of AFTER_IMPERATIVE follows: `Indique si desea`, not `Tony`, `Defensa quiere`
    /// or `Sangre de Abel`
    fn opening_word(
        &self,
        words: &[&str],
        sentence: &[Vec<Analysis>],
        at: usize,
        start: bool,
    ) -> Option<usize> {
        let list = &sentence[at];
        let opening = start
            && sentence[..at].iter().all(|list| {
                list.first()
                    .is_some_and(|analysis| self.pos(analysis) == "PUNCT")
            })
            && words
                .get(at + 1)
                .and_then(|word| word.chars().next())
                .is_some_and(char::is_lowercase)
            && AFTER_IMPERATIVE.contains(&self.top_pos(sentence, at + 1));
        if !opening || list.first()?.source != Source::Rule || self.pos(&list[0]) != "PROPN" {
            return None;
        }
        // A noun the model ranks above the verb is no imperative: `Sangre de Abel`
        let known = list
            .iter()
            .find(|analysis| analysis.source == Source::Dictionary)?;
        if self.pos(known) != "VERB" {
            return None;
        }
        list.iter().position(|analysis| {
            analysis.source == Source::Dictionary
                && self.pos(analysis) == "VERB"
                && self.has(analysis, "Mood", "Imp")
        })
    }

    /// A capitalized word after an opening question or exclamation mark that a rule reads as a name
    /// is the finite verb of `tú` that the dictionary has when the model ranks a verb above its
    /// other words and a lowercase word follows: `¿Quieres algo?`, `¡Eres tonto!`, not `¿Luis?`
    fn question_verb(
        &self,
        words: &[&str],
        sentence: &[Vec<Analysis>],
        at: usize,
    ) -> Option<usize> {
        let list = &sentence[at];
        let top = list.first()?;
        let opening = at > 0
            && matches!(words[at - 1], "¿" | "¡")
            && (words.get(at + 1).and_then(|word| word.chars().next()))
                .is_some_and(char::is_lowercase);
        if !opening || top.source != Source::Rule || self.pos(top) != "PROPN" {
            return None;
        }
        let known = list
            .iter()
            .find(|analysis| analysis.source == Source::Dictionary)?;
        if !matches!(self.pos(known), "VERB" | "AUX") {
            return None;
        }
        list.iter().position(|analysis| {
            analysis.source == Source::Dictionary
                && matches!(self.pos(analysis), "VERB" | "AUX")
                && self.has(analysis, "VerbForm", "Fin")
                && self.has(analysis, "Person", "2")
                && self.has(analysis, "Number", "Sing")
                && !self.has(analysis, "Mood", "Imp")
        })
    }

    /// A verb with clitics before `usted` is its imperative, though without an accent the preterite
    /// goes first: `perdoneme usted`, `jureme usted`
    fn imperative_of_usted(
        &self,
        lower: &[String],
        sentence: &[Vec<Analysis>],
        at: usize,
    ) -> Option<usize> {
        let list = &sentence[at];
        let top = list.first()?;
        if !matches!(
            lower.get(at + 1).map(String::as_str),
            Some("usted" | "ustedes")
        ) || top.source != Source::Clitics
            || self.has(top, "Mood", "Imp")
        {
            return None;
        }
        list.iter().position(|analysis| {
            analysis.source == Source::Clitics && self.has(analysis, "Mood", "Imp")
        })
    }

    /// A capitalized verb with clitics opening a sentence that a rule reads as a name is the verb
    /// when the dictionary has no such word and no finite verb follows, past the negation and
    /// clitics: `Dime, ¿no te parece?`, `Déjame, no me atormentes`, not `Mandela dijo`, `Lucila se
    /// había puesto`
    fn opening_clitic(
        &self,
        words: &[&str],
        lower: &[String],
        sentence: &[Vec<Analysis>],
        at: usize,
        start: bool,
    ) -> Option<usize> {
        let list = &sentence[at];
        let top = list.first()?;
        let opening = start
            && sentence[..at].iter().all(|list| {
                list.first()
                    .is_some_and(|analysis| self.pos(analysis) == "PUNCT")
            });
        // A finite verb past the negation and clitics is the verb of a name: `Lucila se había`
        let verb_after = (at + 1..sentence.len())
            .find(|&next| {
                !matches!(
                    lower[next].as_str(),
                    "no" | "me"
                        | "te"
                        | "se"
                        | "nos"
                        | "os"
                        | "lo"
                        | "la"
                        | "le"
                        | "los"
                        | "las"
                        | "les"
                )
            })
            .is_some_and(|next| self.top_verb_form(sentence, next, "Fin"));
        if !opening
            || top.source != Source::Rule
            || self.pos(top) != "PROPN"
            || !words[at].chars().next().is_some_and(char::is_uppercase)
            || list
                .iter()
                .any(|analysis| analysis.source == Source::Dictionary)
            || verb_after
        {
            return None;
        }
        list.iter()
            .position(|analysis| analysis.source == Source::Clitics)
    }

    /// A capitalized word inside a sentence that the model reads as a verb with clitics is a name
    /// when the clitics would give its host an accent it has not: `Mirandola` is no `mirándola`
    fn name_without_accent(
        &self,
        words: &[&str],
        sentence: &[Vec<Analysis>],
        at: usize,
        start: bool,
    ) -> Option<usize> {
        let list = &sentence[at];
        let top = list.first()?;
        let inside = !(start
            && sentence[..at].iter().all(|list| {
                list.first()
                    .is_some_and(|analysis| self.pos(analysis) == "PUNCT")
            }));
        let word = words[at];
        if !inside
            || top.source != Source::Clitics
            || !word.chars().next().is_some_and(char::is_uppercase)
            || (word.chars())
                .flat_map(char::to_lowercase)
                .any(|c| clitics::without_acute(c) != c)
            || (top.words.first()).is_none_or(|host| clitics::stressed_last(host))
        {
            return None;
        }
        list.iter()
            .position(|analysis| analysis.source == Source::Rule && self.pos(analysis) == "PROPN")
    }

    /// Shares of the verbs of a word by how often AnCora has them as verbs in all their forms,
    /// among its verbs, if it is the form of several (`venga` of `venir` and `vengar`), empty
    /// otherwise; by the probabilities of its analyses if the treebanks have none of them
    pub(crate) fn verb_shares(&self, list: &[Analysis]) -> Vec<(String, f64)> {
        let verb = |analysis: &&Analysis| self.pos(analysis) == "VERB";
        let Some(first) = list.iter().find(verb) else {
            return Vec::new();
        };
        if !list
            .iter()
            .filter(verb)
            .any(|analysis| analysis.lemma != first.lemma)
        {
            return Vec::new();
        }
        let mut shares: Vec<(String, f64)> = Vec::new();
        for analysis in list.iter().filter(verb) {
            if shares.iter().all(|(lemma, _)| *lemma != analysis.lemma) {
                let frequency = f64::from(self.verb_frequency(&analysis.lemma));
                shares.push((analysis.lemma.clone(), frequency));
            }
        }
        // A guessed form tells its verbs apart only by its endings: `misturaban` is `misturar`
        if shares.iter().all(|&(_, frequency)| frequency == 0.0) {
            for (lemma, share) in &mut shares {
                *share = (list.iter().filter(verb))
                    .filter(|analysis| analysis.lemma == *lemma)
                    .map(|analysis| analysis.prob)
                    .sum();
            }
        } else {
            for (_, share) in &mut shares {
                *share += 1.0;
            }
        }
        let total: f64 = shares.iter().map(|(_, share)| share).sum();
        if total > 0.0 {
            for (_, share) in &mut shares {
                *share /= total;
            }
        }
        shares
    }

    /// The analysis of the frequent verb the model ranks highest when the model chose a finite form
    /// of a rare one: `aunque vengan` is `venir`, whose subjunctive is the present of `vengar`.
    /// After a clitic, which no participle follows, a form of the same kind: `me visto` is
    /// `vestir`, no participle of `ver`
    fn frequent_lemma(
        &self,
        list: &[Analysis],
        shares: &[(String, f64)],
        after_clitic: bool,
        after_se: bool,
        before_infinitive: bool,
    ) -> Option<usize> {
        let top = list.first()?;
        let share = |lemma: &str| {
            shares
                .iter()
                .find(|(name, _)| name == lemma)
                .map_or(0.0, |&(_, share)| share)
        };
        // A participle stands: the model reads it from its context (`había entrevisto`)
        if self.pos(top) != "VERB" || self.has(top, "VerbForm", "Part") || share(&top.lemma) >= RARE
        {
            return None;
        }
        let form = |analysis: &Analysis| {
            (self.ud_tag(analysis.ud))
                .and_then(|tag| tag.feats().find(|&(name, _)| name == "VerbForm"))
                .map(|(_, value)| value)
        };
        // The frequent verb before an infinitive may be an auxiliary (`pudimos hablar`), and no
        // form of `tú` follows `se`: `se viste` is `vestir`, not `ver`
        list.iter().position(|analysis| {
            analysis.lemma != top.lemma
                && (self.pos(analysis) == "VERB"
                    || (before_infinitive && self.pos(analysis) == "AUX"))
                && (!after_clitic || form(analysis) == form(top))
                && !(after_se && self.has(analysis, "Person", "2"))
                && share(&analysis.lemma) > FREQUENT
        })
    }
}

/// A word of the dictionary that is mostly a verb with clitics is one in a sentence, though the
/// model, which knows few imperatives, may read it as the word of the dictionary or a name:
/// `¡Cállate!`, `—Vete, y déjame`
fn clitic_homonym(lower: &str, list: &[Analysis]) -> Option<usize> {
    if !clitics::homonym(lower) || list.first()?.source == Source::Clitics {
        return None;
    }
    list.iter()
        .position(|analysis| analysis.source == Source::Clitics)
}

/// Moves the analysis at `index` to the front; every analysis keeps the probability of the model
fn promote(list: &mut [Analysis], index: usize) {
    list[..=index].rotate_right(1);
}

#[cfg(test)]
mod tests {
    use crate::dictionary::context::tests::{dictionary, weights};

    #[test]
    fn article_before_a_finite_verb_is_a_pronoun() {
        // The model ranks the article first, the constraint the pronoun, with the probabilities
        // of the model
        let article = "C=DET|Definite=Def|Gender=Fem|Number=Sing|PronType=Art|1";
        let dictionary = dictionary(Some(weights(&[("P=PRON", 2.0), (article, 3.0)])));
        let sentence = dictionary.analyze_sentence(&["la", "vio"]).unwrap();
        let first = &sentence[0][0];
        assert_eq!(dictionary.ud_tag(first.ud).unwrap().pos(), "PRON");
        assert!(first.prob < sentence[0][1].prob);
        // Alone the article stays: no verb follows it
        let alone = dictionary.analyze_sentence(&["la", "la"]).unwrap();
        assert_eq!(dictionary.ud_tag(alone[0][0].ud).unwrap().pos(), "DET");
    }
}

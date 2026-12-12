"""
Export of the Spanish entries of Wiktionary into the text table for the `esmorph-build` builder

Description:
    The snapshots of the entries of the English and the Spanish edition (`wiktionary_snapshot.py`)
    lie in a dataset on Hugging Face and are checked by SHA-256. Every entry and every form of its
    table become rows "lemma, part of speech, form, features, kind, place" in the terms of
    Universal Dependencies; the builder joins the rows of one lemma and part of speech into a
    lexeme. The English edition is the main source, the Spanish one (`eswiktionary.py`) adds the
    words and forms that it has not. The kind is `variant` for a variant of another form with the
    same features (an old or regional spelling, a form of `vos`), `old` for an old or nonstandard
    form of a verb (`trujo` of `traer`), `spoken:` with the standard form of a spelling as the word
    sounds (`mu` of `muy`), `extra`, `extra-variant` and `extra-old` for a main form, a variant and
    an old form of the Spanish edition and `_` for a main form; the place is the number of the row in the table of its
    lexeme, `_` for a row that only another entry gives. `diminutives.tsv` gives the lemma and the part of speech of
    a diminutive and the word it is a diminutive of (`casita` of `casa`). Only the standard library is needed.

Example:
    uv run python scripts/export_wiktionary.py target/wiktionary
"""

import argparse
import hashlib
import http.client
import json
import lzma
import re
import time
import unicodedata
import urllib.error
import urllib.request
from collections.abc import Callable, Iterable, Iterator
from itertools import product
from pathlib import Path

import conventions
import eswiktionary

SourceRow = tuple[str, str, str, dict[str, str], bool, int | None]

LICENSE = "CC BY-SA 4.0"
# The dump of en.wiktionary.org of 2026-10-01, extracted by wiktextract on 2026-10-30 (kaikki.org)
SNAPSHOT = (
    "es-wiktionary-20261001.jsonl.xz",
    "https://huggingface.co/datasets/SergeyShk/esmorph-wiktionary/resolve/b7cdad1194037090a2a3f3e75be7871776359e63/es-wiktionary-20261001.jsonl.xz",
    "fad6681fb7b60e30c601b75ee94297c6bb83d032551ff2b8d6eeb6cb14aeec4c",
)
ATTEMPTS = 4
PAUSE = 5

PARTS_OF_SPEECH = {
    "adj": "ADJ",
    "adv": "ADV",
    "article": "DET",
    "conj": "CCONJ",
    "det": "DET",
    "intj": "INTJ",
    "name": "PROPN",
    "noun": "NOUN",
    "num": "NUM",
    "particle": "PART",
    "prep": "ADP",
    "pron": "PRON",
    "verb": "VERB",
}
NOMINAL = {"ADJ", "DET", "NOUN", "NUM", "PRON", "PROPN"}
# The lemma of these is singular unless its tags say otherwise
SINGULAR_BASE = {"ADJ", "DET", "NOUN"}
PERSONS = {"first-person": "1", "second-person": "2", "third-person": "3"}
TENSES = {"present": "Pres", "preterite": "Past", "imperfect": "Imp", "future": "Fut"}
GENDERS = {"feminine", "masculine"}
NON_FINITE = {"infinitive", "gerund", "participle"}
# Tags of a form of a noun or an adjective: other rows of their tables are other words with entries
# of their own (`caserón` of `casa`, `grandísimo` of `grande`, `pié` of `pie`)
NOMINAL_FORM = {"canonical", "feminine", "masculine", "plural", "singular"}
# Rows of a conjugation table that are no forms of the standard paradigm; the negative imperative is
# the subjunctive with `no`
OTHER_VERB_FORM = {
    "abbreviation",
    "adjective",
    "alternative",
    "archaic",
    "canonical",
    "class",
    "colloquial",
    "dated",
    "dialectal",
    "misspelling",
    "negative",
    "nonstandard",
    "obsolete",
    "pronunciation-spelling",
    "proscribed",
    "rare",
    "uncommon",
}
# Verbs without a table of their own have bare senses for finite forms: only an infinitive is a lemma
INFINITIVE = re.compile(r"[aeiíoó]r(se)?$")
# The finite rows of a pronominal table are `me destoso`
TABLE_CLITIC = re.compile(r"^(me|te|se|nos|os) ")
CLITIC_ENDING = re.compile(r"(me|te|se|nos|os|lo|la|le|los|las|les)$")
REFLEXIVE_ENDING = re.compile(r"(nos|os|te|se)$")
ACUTE = set("áéíóú")
DEMONSTRATIVES = {"este", "ese", "aquel"}
# Tags of a spelling of an old language: such a verb keeps its infinitive but no table, as its
# forms are written today as those of the verb it spells (`fuir` - `huir`: `fuimos` is `ir`)
OLD_SPELLING = {"archaic", "obsolete"}
# Vowels of a syllable: two strong vowels are two syllables
SYLLABLE_VOWELS = re.compile(r"[iuü]*[aeo][iuü]*|[iuü]+")
NON_FINITE_ROWS = {"infinitive", "gerund"}
FORMS_WITH_CLITICS = NON_FINITE_ROWS | {"imperative"}
# A sense "diminutive of" names another word: the treebanks keep such a word as its own lemma
DERIVED = {"augmentative", "diminutive", "superlative"}
# Tags of a form that another form with the same features replaces in the standard language
VARIANT_TAGS = {
    "alternative",
    "archaic",
    "colloquial",
    "dated",
    "dialectal",
    "nonstandard",
    "obsolete",
    "pronunciation-spelling",
    "proscribed",
    "rare",
    "uncommon",
    "vos-form",
    "with-voseo",
}
# Parts of speech of the words of their own that the Spanish edition adds
EXTRA_LEXEMES = {"ADJ", "ADV", "INTJ", "NOUN"}
# A monosyllabic imperative and its clitics: `dales` is `da` + `les`, no noun `dal`
CLITICS_AFTER = re.compile(r"(?:me|te|se|nos|os|lo|la|le|los|las|les)+")
VOWELS = re.compile(r"[aeiouáéíóú]+")
# A Roman numeral, which the analyzer reads by a rule: `xix` is no noun
ROMAN = re.compile(r"^(?=[ivxlcdm])m{0,3}(cm|cd|d?c{0,3})(xc|xl|l?x{0,3})(ix|iv|v?i{0,3})$")
# Parts of speech of the diminutives that the dictionary gives the word of
DIMINUTIVES = {"ADJ", "ADV", "NOUN"}
# Diminutives by their first sense that live as words of their own: a light bulb, a primer, a
# goldfinch, the talk of the town, a sideburn, a window of a vehicle
LEXICALIZED = {"bombilla", "cartilla", "colorín", "comidilla", "patilla", "ventanilla"}
# Tags of a spelling that shows how a word sounds: `güeno` of `bueno`, `er` of `el`
SPOKEN_TAGS = {"eye-dialect", "pronunciation-spelling"}
# Tags of a verb form of an older or a nonstandard language: `trujo` of `traer`, `vido` of `vio`
OLD_FORM_TAGS = {"archaic", "dated", "nonstandard", "obsolete"}
# Tags of style among OTHER_VERB_FORM: a form with them alone is still a form of the paradigm
STYLE_TAGS = OTHER_VERB_FORM & VARIANT_TAGS - {"alternative"}
ACUTE_OF = str.maketrans("aeiou", "áéíóú")
MASCULINE_PARTICIPLE = "Gender=Masc|Number=Sing|Tense=Past|VerbForm=Part"
WORD_SIGNS = {".", "-", "'"}
APOCOPE = "before a noun "
MAX_WORD = 64
# Letters of modifiers that stand for ordinal indicators
INDICATORS = str.maketrans("ᵃᵒ", "ªº")
# More rows than a table of an entry has: the places of the rows of further etymologies follow
TABLE_ROWS = 10_000
# Plurals of the names of letters `ve`, `de` and `ere` that are almost always the forms of `tú` of
# `ver`, `dar` and `ser`: the treebanks have few forms of `tú`, so the context would choose the
# letters
LETTER_PLURALS = {("ve", "ves"), ("de", "des"), ("ere", "eres")}


def sha256(path: Path) -> str:
    """
    SHA-256 of a file

    Arguments:
        path (Path): The file

    Returns:
        str: The digest in hexadecimal
    """
    digest = hashlib.sha256()
    with path.open("rb") as file:
        while chunk := file.read(1 << 20):
            digest.update(chunk)
    return digest.hexdigest()


def download(url: str, path: Path, digest: str) -> Path:
    """
    Downloading a file with its checksum checked; a network failure, 429 or 5xx is retried

    Arguments:
        url (str): Address of the file
        path (Path): Where to save it
        digest (str): SHA-256 of the file

    Returns:
        Path: Path to the file

    Raises:
        ValueError: If no attempt gave a file with the expected checksum
    """
    if path.exists() and sha256(path) == digest:
        return path
    path.parent.mkdir(parents=True, exist_ok=True)
    errors = []
    for attempt in range(ATTEMPTS):
        time.sleep(PAUSE * attempt)
        try:
            with urllib.request.urlopen(url, timeout=300) as response, path.open("wb") as out:
                while chunk := response.read(1 << 20):
                    out.write(chunk)
        except urllib.error.HTTPError as err:
            errors.append(f"{err.code}")
            if err.code != 429 and err.code < 500:
                break
            continue
        except (OSError, http.client.HTTPException) as err:
            errors.append(str(err))
            continue
        if sha256(path) == digest:
            return path
        errors.append("checksum mismatch")
    path.unlink(missing_ok=True)
    raise ValueError(f"{url}: {', '.join(errors)}")


def verb_features(tags: set[str]) -> list[dict[str, str]]:
    """
    Universal Dependencies features of a verb form

    Arguments:
        tags (set[str]): Tags of the form in wiktextract

    Returns:
        list[dict[str, str]]: The features; a sense can name several persons or tenses at once
    """
    if "infinitive" in tags:
        return [{"VerbForm": "Inf"}]
    if "gerund" in tags:
        return [{"VerbForm": "Ger"}]
    if "participle" in tags:
        return [
            {
                "VerbForm": "Part",
                "Tense": "Past",
                "Gender": "Fem" if "feminine" in tags else "Masc",
                "Number": "Plur" if "plural" in tags else "Sing",
            }
        ]
    feats = {"VerbForm": "Fin"}
    if "singular" in tags:
        feats["Number"] = "Sing"
    if "plural" in tags:
        feats["Number"] = "Plur"
    tenses: list[str | None] = [None]
    if "imperative" in tags:
        feats["Mood"] = "Imp"
    elif "conditional" in tags:
        feats["Mood"] = "Cnd"
    else:
        feats["Mood"] = "Sub" if "subjunctive" in tags else "Ind"
        tenses = [tense for tag, tense in TENSES.items() if tag in tags] or [None]
    persons = [person for tag, person in PERSONS.items() if tag in tags] or [None]
    return [
        feats | ({"Person": person} if person else {}) | ({"Tense": tense} if tense else {})
        for person, tense in product(persons, tenses)
    ]


def nominal_features(tags: set[str], singular_base: bool) -> dict[str, str]:
    """
    Gender and number of a noun, an adjective, a pronoun or a determiner

    Arguments:
        tags (set[str]): Tags of the form in wiktextract
        singular_base (bool): Whether a form without a number is singular

    Returns:
        dict[str, str]: The features
    """
    feats = {}
    feminine, masculine = "feminine" in tags, "masculine" in tags
    if feminine != masculine:
        feats["Gender"] = "Fem" if feminine else "Masc"
    if "plural" in tags and "singular" not in tags:
        feats["Number"] = "Plur"
    elif singular_base or "singular" in tags:
        feats["Number"] = "Sing"
    return feats


def features(pos: str, tags: set[str]) -> list[dict[str, str]]:
    """
    Features of a form of a part of speech

    Arguments:
        pos (str): Part of speech
        tags (set[str]): Tags of the form in wiktextract

    Returns:
        list[dict[str, str]]: The features; a noun of both genders has a row for each
    """
    if pos == "VERB":
        return verb_features(tags)
    if pos == "NOUN" and tags >= GENDERS:
        return [
            nominal_features(tags - GENDERS | {gender}, singular_base=True)
            for gender in sorted(GENDERS)
        ]
    if pos in NOMINAL:
        return [nominal_features(tags, pos in SINGULAR_BASE)]
    return [{}]


def clean(word: str) -> str | None:
    """
    A word as the dictionary keeps it: NFC and lower case, with ordinal indicators as such
    (`prof.ᵃ` is `prof.ª`)

    Arguments:
        word (str): Word of the entry

    Returns:
        str | None: The word, or `None` if it is no single word: tables hold `-` for a missing form,
        entries hold phrases, signs and affixes
    """
    word = unicodedata.normalize("NFC", word.lower()).translate(INDICATORS)
    valid = (
        len(word) <= MAX_WORD
        and not word.startswith("-")
        and not word.endswith("-")
        and any(char.isalpha() for char in word)
        and all(char.isalnum() or char in WORD_SIGNS for char in word)
    )
    return word if valid else None


def is_verb_form(tags: set[str]) -> bool:
    """
    Whether tags of a row or a sense describe a form of a verb

    Arguments:
        tags (set[str]): Tags in wiktextract

    Returns:
        bool: Whether the form is non-finite or has a person, belongs to the standard paradigm and
        has no clitics: `hazlo` has the tags `object-*`, `mirándose` has the tag `reflexive`,
        `abatirme` is an infinitive with a person
    """
    return (
        bool(tags & (NON_FINITE | set(PERSONS)))
        and not tags & OTHER_VERB_FORM
        and "reflexive" not in tags
        and not any(tag.startswith("object-") for tag in tags)
        and not (tags & NON_FINITE_ROWS and tags & set(PERSONS))
    )


def is_entry(word: str, entries: set[str]) -> bool:
    """
    Whether a word a sense refers to is an entry itself

    Arguments:
        word (str): The word: comments and phrases also stand in the place of a reference
        entries (set[str]): Headwords of the snapshot

    Returns:
        bool: Whether it is a headword of one word
    """
    return " " not in word and word in entries


def verb_rows(word: str, forms: list[tuple[str, set[str]]]) -> Iterator[tuple[str, set[str]]]:
    """
    Rows of a conjugation table that are forms without clitics

    Description:
        A table with rows like `abatirme` has a second block for the reflexive verb: `abatirse`,
        `abatiéndose`, `abátete`. Only the first row of a set of tags stays there. A table of a
        `-se` lemma, or one with no infinitive of its headword (`ufanar` lists `ufanarse`), holds the
        reflexive verb alone: its imperative and its gerund lose the clitic, and its infinitive with
        the clitic is left out

    Arguments:
        word (str): Headword
        forms (list[tuple[str, set[str]]]): Rows of the table

    Returns:
        Iterator[tuple[str, set[str]]]: The form and its tags
    """
    pronominal = any(tags & NON_FINITE_ROWS and tags & set(PERSONS) for _, tags in forms)
    reflexive = word.endswith("se") or (word, {"infinitive"}) not in forms
    seen = set()
    for form, tags in forms:
        if not is_verb_form(tags):
            continue
        if tags & FORMS_WITH_CLITICS:
            if reflexive and form != word and form.endswith("rse"):
                continue
            if reflexive and "imperative" in tags:
                form = plain_imperative(form, tags)
                if not form:
                    continue
            if reflexive and "gerund" in tags:
                form = unicodedata.normalize("NFD", form.removesuffix("se")).replace("\u0301", "")
            if pronominal:
                key = frozenset(tags)
                if key in seen:
                    continue
                seen.add(key)
        yield TABLE_CLITIC.sub("", form), tags


def is_variant_row(tags: set[str]) -> bool:
    """
    Whether a row of a conjugation table is a variant of another row with the same features

    Arguments:
        tags (set[str]): Tags of the row

    Returns:
        bool: Whether it is a form of `vos` or of some countries only: `escripto` of `escrito`
        in Argentina and Uruguay
    """
    return "vos-form" in tags or any(tag[:1].isupper() for tag in tags)


def plain_imperative(form: str, tags: set[str]) -> str:
    """
    The imperative of a table of a reflexive verb without its clitic: a host of clitics

    Arguments:
        form (str): The row of the table
        tags (set[str]): Its tags

    Returns:
        str: The imperative stressed where the form is: `resiéntete` is `resiente`, `autoaíslate`
        is `autoaísla`, `detente` is `detén`, `quejémonos` is `quejemos`, `quejaos` is `quejad`;
        empty for a form of `vos`, whose accent the clitic removes (`quejate`), and for a form
        without a clitic
    """
    form = unicodedata.normalize("NFC", form)
    ending = REFLEXIVE_ENDING.search(form)
    if "vos-form" in tags or not ending:
        return ""
    stem = form[: ending.start()]
    if ending[1] == "nos":
        stem += "s"
    elif ending[1] == "os" and stem.endswith(("a", "e", "i", "í")):
        stem += "d"
    plain = unicodedata.normalize("NFC", unicodedata.normalize("NFD", stem).replace("\u0301", ""))
    accent = next((at for at, char in enumerate(form) if char in ACUTE), None)
    stress = accent if accent is not None else stressed_vowel(form)
    if stress is None or stress >= len(plain) or stressed_vowel(plain) == stress:
        return plain
    return plain[:stress] + plain[stress].translate(ACUTE_OF) + plain[stress + 1 :]


def stressed_vowel(word: str) -> int | None:
    """
    The place of the stressed vowel of a word without an acute, by the general rules

    Arguments:
        word (str): The word

    Returns:
        int | None: The place in letters: the strong vowel of the penultimate syllable of a word
        ending in a vowel, `n` or `s` and of the last syllable otherwise; `None` without vowels
    """
    nuclei = [(match.start(), match.group()) for match in SYLLABLE_VOWELS.finditer(word)]
    if not nuclei:
        return None
    paroxytone = word.endswith(("a", "e", "i", "o", "u", "n", "s")) and len(nuclei) > 1
    start, vowels = nuclei[-2] if paroxytone else nuclei[-1]
    strong = next((at for at, char in enumerate(vowels) if char in "aeo"), len(vowels) - 1)
    return start + strong


def is_other_gender(tags: set[str], gender: set[str]) -> bool:
    """
    Whether a row of a noun table names a word of another gender as a form of the headword

    Arguments:
        tags (set[str]): Tags of the row
        gender (set[str]): Genders of the headword

    Returns:
        bool: Whether it is: `madre` and `niñe` list `padre` and `niño`, while `niño` keeps `niña`,
        which the treebanks and inflection expect of it
    """
    return "canonical" not in tags and (
        ("masculine" in tags and "masculine" not in gender) or ("feminine" in tags and not gender)
    )


def form_of_rows(word: str, pos: str, tags: set[str], targets: list[str]) -> Iterator[SourceRow]:
    """
    Rows of a sense with `form_of`

    Description:
        A derived word and a word that refers to a phrase are lemmas of their own. The lemma of a
        singular feminine noun is both the word itself and its masculine form: treebanks use both

    Arguments:
        word (str): Headword
        pos (str): Part of speech
        tags (set[str]): Tags of the sense
        targets (list[str]): The words the sense refers to

    Returns:
        Iterator[SourceRow]: Lemma, part of speech, form, features, whether it is a variant, no
        place in a table
    """
    target = targets[0]
    if pos == "VERB":
        if not is_verb_form(tags) or " combined with " in target:
            return
        # The gerund and the imperative of a reflexive verb carry a clitic: `levántate`
        if (
            CLITIC_ENDING.search(target)
            and tags & {"gerund", "imperative"}
            and CLITIC_ENDING.search(word)
        ):
            return
    lemmas = target.split(" and ")
    if tags & DERIVED or (pos != "VERB" and not all(map(clean, lemmas))):
        lemmas = [word]
    elif pos == "NOUN" and "feminine" in tags and "plural" not in tags:
        lemmas.append(word)
    variant = bool(tags & VARIANT_TAGS)
    for lemma in lemmas:
        for feats in features(pos, tags):
            yield lemma, pos, word, feats, variant, None


def lemma_rows(
    word: str, pos: str, tags: set[str], targets: list[str], entries: set[str]
) -> Iterator[SourceRow]:
    """
    Rows of a sense that makes the word a lemma; a word that only spells another one is a variant
    form of both

    Arguments:
        word (str): Headword
        pos (str): Part of speech
        tags (set[str]): Tags of the sense with the genders of the headword
        targets (list[str]): The word the sense names as another spelling
        entries (set[str]): Headwords of the snapshot

    Returns:
        Iterator[SourceRow]: Lemma, part of speech, form, features, whether it is a variant, no
        place in a table
    """
    variant = bool(targets)
    for feats in features(pos, {"infinitive"} if pos == "VERB" else tags):
        yield word, pos, word, feats, variant, None
        for target in targets:
            if is_entry(target, entries):
                yield target, pos, word, feats, True, None


def nominal_rows(
    word: str, pos: str, forms: list[tuple[str, set[str]]], gender: set[str]
) -> Iterator[SourceRow]:
    """
    Rows of the table of a noun, an adjective, a pronoun or a determiner

    Arguments:
        word (str): Headword
        pos (str): Part of speech
        forms (list[tuple[str, set[str]]]): Rows of the table
        gender (set[str]): Genders of the headword

    Returns:
        Iterator[SourceRow]: Lemma, part of speech, form, features, whether it is a variant (an
        apocope before a noun is: `san` of `santo`), the place of the row in the table
    """
    feminine = any(row == {"feminine"} for _, row in forms)
    for place, (form, tags) in enumerate(forms):
        if not tags or not tags <= NOMINAL_FORM:
            continue
        if "canonical" in tags and form.lower() != word.lower():
            continue
        lemma: str | None = word
        # Some nouns of the other gender have no entry of their own: `exaltador` of `exaltadora`
        if pos == "NOUN" and is_other_gender(tags, gender):
            other = "masculine" if "masculine" in tags else "feminine"
            lemma = next((name for name, row in forms if row == {other}), None)
            if lemma is None:
                continue
        row_tags = tags if tags & GENDERS else tags | gender
        apocope = form.startswith(APOCOPE)
        # A word without a feminine shortens before nouns of both genders: `gran` as `grande`
        if apocope and not feminine:
            row_tags = row_tags - GENDERS
        for feats in features(pos, row_tags):
            yield lemma, pos, form.removeprefix(APOCOPE), feats, apocope, place


def entry_rows(entry: dict, entries: set[str], lower_entries: set[str]) -> Iterator[SourceRow]:
    """
    Rows of one entry

    Description:
        A sense with `form_of` gives the word as a form of that lemma, any other sense gives the
        word as a lemma, for a verb only if it looks like an infinitive. The forms of the table
        belong to an entry that has a sense of its own, for a verb one that is no old spelling of
        another verb (OLD_SPELLING). An adjective with a feminine form is
        masculine in its base form. An acronym with the spelling of a word in lower case is left
        out, as `SE` for `se`: the analyzer does not see case

    Arguments:
        entry (dict): Entry of the snapshot
        entries (set[str]): Headwords of the snapshot
        lower_entries (set[str]): Headwords of the snapshot in lower case

    Returns:
        Iterator[SourceRow]: Lemma, part of speech, form, features, whether it is a variant, the
        place of the row in the table of its entry
    """
    word, pos = entry["word"], PARTS_OF_SPEECH.get(entry["pos"])
    if pos is None or (word == word.upper() != word.lower() and word.lower() in lower_entries):
        return
    forms = [(form, set(tags)) for form, tags in entry["forms"]]
    own = table = False
    gender = {tag for sense in entry["senses"] if not sense["form_of"] for tag in sense["tags"]}
    gender &= GENDERS
    if pos == "ADJ" and any("feminine" in tags and "plural" not in tags for _, tags in forms):
        gender = gender or {"masculine"}
    for sense in entry["senses"]:
        tags = set(sense["tags"])
        # Misspellings and spellings of the Internet: `hay` as `ahí`
        if "misspelling" in tags or ("Internet" in tags and sense["alt_of"]):
            continue
        # Further targets are glosses as often as spellings: `jevi` refers to `heavy` and `cool`
        targets = sense["alt_of"][:1]
        if sense["form_of"]:
            yield from form_of_rows(word, pos, tags, sense["form_of"])
        elif pos != "VERB" or all(INFINITIVE.search(name) for name in [word, *targets]):
            own = True
            table = table or not (targets and tags & OLD_SPELLING)
            yield from lemma_rows(word, pos, tags | gender, targets, entries)
    if own and table and pos == "VERB":
        for place, (form, tags) in enumerate(verb_rows(word, forms)):
            for feats in verb_features(tags):
                yield word, pos, form, feats, is_variant_row(tags), place
    elif own and pos != "VERB":
        yield from nominal_rows(word, pos, forms, gender)


def spoken_targets(entry: dict) -> tuple[set[str], bool]:
    """
    The words that an entry spells as they sound

    Arguments:
        entry (dict): Entry of the snapshot

    Returns:
        tuple[set[str], bool]: The words and whether the entry has no other sense
    """
    targets, only = set(), True
    for sense in entry["senses"]:
        tags = set(sense["tags"])
        if "misspelling" in tags or ("Internet" in tags and sense["alt_of"]):
            continue
        target = clean(sense["alt_of"][0]) if sense["alt_of"] else None
        if tags & SPOKEN_TAGS and target and not sense["form_of"]:
            targets.add(target)
        else:
            only = False
    return targets, only


OldForm = tuple[str, list[tuple[str, dict[str, str]]], str | None]


def old_verb_forms(entry: dict) -> Iterator[OldForm]:
    """
    Old and nonstandard forms of verbs that the senses of an entry give and its other rows leave
    out

    Description:
        A sense with `form_of` and a tag of OLD_FORM_TAGS is a form of its lemma (`trujo` of
        `traer`, `habemos` of `haber`); a sense with `alt_of` that names a form rather than an
        infinitive spells that form (`vido` of `vio`, `quisiéredes` of `quisiereis`), whose
        analyses `rows` finds

    Arguments:
        entry (dict): Entry of the snapshot

    Returns:
        Iterator[OldForm]: The form, the lemmas and features of a sense with `form_of` and the form
        a sense with `alt_of` spells
    """
    word = clean(entry["word"])
    if entry["pos"] != "verb" or not word:
        return
    for sense in entry["senses"]:
        tags = set(sense["tags"])
        if not tags & OLD_FORM_TAGS or "misspelling" in tags or "Internet" in tags:
            continue
        if sense["form_of"]:
            found = form_of_rows(word, "VERB", tags - STYLE_TAGS, sense["form_of"])
            yield word, [(lemma, feats) for lemma, _, _, feats, *_ in found], None
        elif sense["alt_of"]:
            target = sense["alt_of"][0]
            if not (INFINITIVE.search(word) and INFINITIVE.search(target)):
                yield word, [], clean(target)


def without_acute(word: str) -> str:
    """
    A word without its acute accents, as the dictionary finds it under other accents

    Arguments:
        word (str): The word

    Returns:
        str: The word
    """
    return unicodedata.normalize("NFC", unicodedata.normalize("NFD", word).replace("\u0301", ""))


def old_form_rows(table: set[conventions.Row], old: list[OldForm]) -> set[conventions.Row]:
    """
    Rows of the old and nonstandard forms of verbs

    Arguments:
        table (set[conventions.Row]): Rows of the other senses and tables
        old (list[OldForm]): The forms of `old_verb_forms`

    Returns:
        set[conventions.Row]: The rows of the forms whose spelling no word of the table has, even
        under other accents (`fué` is found as `fue`, `hé` as `he`); a form that spells another
        one has its verb analyses
    """
    spelled = {without_acute(form) for _, _, form, _ in table}
    verb_forms: dict[str, set[tuple[str, str]]] = {}
    for lemma, pos, form, text in table:
        if pos == "VERB":
            verb_forms.setdefault(form, set()).add((lemma, text))
    rows = set()
    for form, found, target in old:
        if without_acute(form) in spelled:
            continue
        analyses = {
            (lemma, conventions.format_features(feats))
            for name, feats in found
            if (lemma := clean(name))
        }
        for lemma, text in analyses | verb_forms.get(target or "", set()):
            rows.add((lemma, "VERB", form, text))
    return rows


def snapshot_entries(path: Path) -> Iterator[dict]:
    """
    Entries of the snapshot

    Arguments:
        path (Path): File of the snapshot

    Returns:
        Iterator[dict]: The entries
    """
    with lzma.open(path, "rt", encoding="utf-8") as lines:
        for line in lines:
            yield json.loads(line)


Variant = tuple[str | None, str, str, str | None]


def is_variant(verdicts: set[tuple[bool, bool]]) -> bool:
    """
    Whether a row is a variant by what its sources say

    Arguments:
        verdicts (set[tuple[bool, bool]]): Whether a source says it is a variant and whether the
            source is the table of the lexeme

    Returns:
        bool: The table of the lexeme decides if it has the row: `apaga` is a participle of
        `apagar` in Uruguay, though its own entry names no country; otherwise all sources must say
        so
    """
    table = {variant for variant, own in verdicts if own}
    return table == {True} if table else all(variant for variant, _ in verdicts)


def normalized_lemma(lemma: str, pos: str, participles: dict[str, str]) -> str:
    """
    The lemma of a row by the conventions: a verb has no `-se`, a participle has its verb

    Arguments:
        lemma (str): The lemma of Wiktionary
        pos (str): Part of speech
        participles (dict[str, str]): Verbs of the participles that are lemmas in Wiktionary

    Returns:
        str: The lemma
    """
    if pos != "VERB":
        return lemma
    lemma = participles.get(lemma, lemma)
    return lemma.removesuffix("se") if lemma.endswith("rse") else lemma


def rows(
    source: Callable[[], Iterable[dict]],
) -> tuple[
    set[conventions.Row],
    set[Variant],
    dict[conventions.Row, int],
    set[conventions.Spoken],
    set[str],
]:
    """
    Rows of the table, the variants among them, their places in the tables of their lexemes, the
    spellings of words as they sound and the old forms of verbs

    Description:
        A row is a variant if the table of its lexeme says so, or, without such a table, if all
        the senses that give it say so: `fablar` is a variant in the lexeme of `hablar` but not in
        its own, `coche` is no variant for a sense that is a clipping of `cochino`. A form of a part
        of speech is a variant with any lemma and features if all its rows say so, as `buen` of
        `bueno` for the table of closed classes. The place of a row in the table of its lexeme
        orders its forms of the same features: `soy` before `seigo`, which only an entry of its own
        gives, `friego` before `frego`

    Arguments:
        source (Callable[[], Iterable[dict]]): The entries of a snapshot, read twice

    Returns:
        tuple[set[conventions.Row], set[Variant], dict[conventions.Row, int],
        set[conventions.Spoken], set[str]]: Lemma, part of speech, form, features in CoNLL-U
        notation; lemma, part of speech, form and features of the variants, `None` for any lemma
        and features; the places of the rows by their lemmas of the conventions; the spellings of
        words as they sound; the old and nonstandard forms of verbs of `old_form_rows`
    """
    entries = {entry["word"] for entry in source()}
    lower_entries = {word for word in entries if word == word.lower()}
    table = set()
    kinds: dict[conventions.Row, set[tuple[bool, bool]]] = {}
    places: dict[conventions.Row, int] = {}
    # A participle may refer to its masculine form, as `hablada` to `hablado`: its verb is `hablar`
    participles = {}
    # Entries of one headword go in the order of their etymologies, the main one first: `colar`
    # has `cuelo` in the first and `colo` in the second
    etymologies: dict[tuple[str, str], int] = {}
    # The words that the entries of a word and part of speech spell as they sound, and whether they
    # have no other sense
    spoken: dict[tuple[str, str], tuple[set[str], bool]] = {}
    old: list[OldForm] = []
    for entry in source():
        headword = (entry["word"], entry["pos"])
        etymology = etymologies.get(headword, 0)
        etymologies[headword] = etymology + 1
        word, pos = clean(entry["word"]), PARTS_OF_SPEECH.get(entry["pos"])
        if word and pos:
            targets, only = spoken_targets(entry)
            known, known_only = spoken.get((word, pos), (set(), True))
            spoken[(word, pos)] = (known | targets, known_only and only)
        old.extend(old_verb_forms(entry))
        for lemma, pos, form, feats, variant, place in entry_rows(entry, entries, lower_entries):
            if place is not None:
                place += etymology * TABLE_ROWS
            lemma, form = clean(lemma), clean(form)
            if lemma and form:
                text = conventions.format_features(feats)
                row = (lemma, pos, form, text)
                table.add(row)
                kinds.setdefault(row, set()).add((variant, place is not None))
                if place is not None:
                    places[row] = min(place, places.get(row, place))
                if pos == "VERB" and text == MASCULINE_PARTICIPLE and lemma != form:
                    participles.setdefault(form, lemma)
    old_rows = old_form_rows(table, old)
    table |= old_rows
    for row, gendered in noun_genders(table, places).items():
        table.remove(row)
        table.add(gendered)
        kinds[gendered] = kinds.pop(row) | kinds.get(gendered, set())
    # Variants and places by the lemmas of the conventions: a verb without `-se`
    merged: dict[Variant, set[tuple[bool, bool]]] = {}
    ranks: dict[conventions.Row, int] = {}
    for (lemma, pos, form, text), kind in kinds.items():
        lemma = normalized_lemma(lemma, pos, participles)
        for key in (lemma, pos, form, text), (None, pos, form, None):
            merged.setdefault(key, set()).update(kind)
    # The plain infinitive that the conventions give a verb known only with `-se` is of the kind
    # of the reflexive one: `absentar` of `absentarse`, a spelling of `ausentarse`
    for (lemma, pos, form, text), kind in kinds.items():
        plain = normalized_lemma(lemma, pos, participles)
        if pos == "VERB" and form == lemma != plain and text == "VerbForm=Inf":
            key = (plain, pos, plain, text)
            if key not in merged:
                merged[key] = set(kind)
    for (lemma, pos, form, text), place in places.items():
        key = (normalized_lemma(lemma, pos, participles), pos, form, text)
        ranks[key] = min(place, ranks.get(key, place))
    variants = {key for key, kind in merged.items() if is_variant(kind)}
    table = {
        (participles.get(lemma, lemma) if pos == "VERB" else lemma, pos, form, text)
        for lemma, pos, form, text in table
    }
    # An entry of a plural form may not name a gender that the table of its noun names
    gendered = {
        (lemma, form, text.partition("|")[2])
        for lemma, pos, form, text in table
        if pos == "NOUN" and text.startswith("Gender=")
    }
    table = {
        row for row in table if not (row[1] == "NOUN" and (row[0], row[2], row[3]) in gendered)
    }
    # The forms of the own lexeme of a spelling that has no other sense
    own: dict[tuple[str, str], set[tuple[str, str]]] = {}
    for lemma, pos, form, text in table:
        if spoken.get((lemma, pos), (set(), False))[1]:
            own.setdefault((lemma, pos), set()).add((form, text))
    pairs = {
        conventions.Spoken(
            word, pos, target, frozenset(own.get((word, pos), ())) if only else None
        )
        for (word, pos), (targets, only) in spoken.items()
        for target in targets
    }
    return table, variants, ranks, pairs, {form for _, _, form, _ in old_rows}


def kind(
    row: conventions.Row,
    variants: set[Variant],
    closed: set[conventions.Row],
    spoken: dict[conventions.Row, str],
    old: set[str],
) -> str:
    """
    Kind of a row of the export

    Arguments:
        row (conventions.Row): The row
        variants (set[Variant]): The variants of `rows`
        closed (set[conventions.Row]): Rows of the table of closed classes
        spoken (dict[conventions.Row, str]): Rows of the spoken spellings and the forms they stand
            for
        old (set[str]): The old and nonstandard forms of verbs

    Returns:
        str: `spoken:` and the form of a spoken spelling, `old` for an old form of a verb,
        `variant` or `_`; an auxiliary is a variant as its verb, and a demonstrative pronoun of the
        table with an accent is a variant of the one without, which the spelling of 2010 prefers:
        `éste` of `este`
    """
    if row in spoken:
        return f"spoken:{spoken[row]}"
    lemma, pos, form, feats = row
    if pos == "PRON" and lemma in DEMONSTRATIVES and row in closed:
        return "variant" if set(form) & ACUTE else "_"
    pos = "VERB" if pos == "AUX" else pos
    if pos == "VERB" and form in old:
        return "old"
    return "variant" if {(lemma, pos, form, feats), (None, pos, form, None)} & variants else "_"


def rank(row: conventions.Row, ranks: dict[conventions.Row, int]) -> str:
    """
    Place of a row of the export in the table of its lexeme

    Arguments:
        row (conventions.Row): The row
        ranks (dict[conventions.Row, int]): The places of `rows`

    Returns:
        str: The place, `_` for a row that no table of its lexeme has; an auxiliary has the place
        of its verb
    """
    lemma, pos, form, feats = row
    place = ranks.get((lemma, "VERB" if pos == "AUX" else pos, form, feats))
    return "_" if place is None else str(place)


def noun_genders(
    table: set[conventions.Row], places: dict[conventions.Row, int]
) -> dict[conventions.Row, conventions.Row]:
    """
    The genders of the forms of nouns that only entries of forms give

    Description:
        An entry "plural of X" names no gender. A lexeme whose lemma and plural rows name one
        gender gives it to such a form: `abajeñas` of `abajeña` is feminine, while the feminine
        `misionaria` of `misionario` gives no gender to `misionarios`. A row of a table keeps its
        features: `artes` of `arte`, a noun of both genders, has none, as in the treebanks

    Arguments:
        table (set[conventions.Row]): The rows
        places (dict[conventions.Row, int]): The places of the rows of tables

    Returns:
        dict[conventions.Row, conventions.Row]: The rows without a gender and the rows with it
    """
    # A singular form spelled otherwise than the lemma is the other gender: `misionaria`
    genders: dict[str, set[str]] = {}
    for lemma, pos, form, text in table:
        feats = conventions.parse_features(text)
        other = feats.get("Number") == "Sing" and form != lemma
        if pos == "NOUN" and "Gender" in feats and not other:
            genders.setdefault(lemma, set()).add(feats["Gender"])
    found = {}
    for row in table:
        lemma, pos, form, text = row
        feats = conventions.parse_features(text)
        known = genders.get(lemma, set())
        if pos == "NOUN" and row not in places and "Gender" not in feats and len(known) == 1:
            feats["Gender"] = next(iter(known))
            found[row] = (lemma, pos, form, conventions.format_features(feats))
    return found


def without_marks(word: str) -> str:
    """
    A word without its acute accents and diaeresis, as the dictionary finds it under other ones

    Arguments:
        word (str): The word

    Returns:
        str: The word
    """
    plain = unicodedata.normalize("NFD", word).replace("\u0301", "").replace("\u0308", "")
    return unicodedata.normalize("NFC", plain)


def extra_rows(
    path: Path, main: dict[conventions.Row, str], closed: set[conventions.Row]
) -> dict[conventions.Row, str]:
    """
    Rows of the Spanish edition: the words and the forms that the English one has not

    Description:
        The Spanish edition adds nouns, adjectives, adverbs and interjections of its own and new
        forms of the lexemes of the English one (`difterias` of `difteria`), but no names and no
        verbs of its own: a word of only this edition is often the spelling of a name in lower
        case (`navas` of `Navas`). A row is taken only for a spelling that no row of the English
        edition has, even under other accents: the Spanish edition gives words of their own to
        what the English one has as other words (`y` as an adverb, `años` as a lemma). A lexeme
        that the English edition has only as a spelling of another word gets no new forms: the
        forms of `cognocer` are written as those of `conocer`, and those of `gubernar` as those of
        `gobernar`. A new lexeme needs a row of its lemma (`acodamientos` alone makes no lexeme),
        a participle needs its verb (`abachado` is no adjective without `abachar`). A Roman
        numeral is left to the rule of the analyzer, and a monosyllabic imperative with clitics
        to the analyzer of clitics: `dales` is `da` + `les`

    Arguments:
        path (Path): File of the snapshot of the Spanish edition
        main (dict[conventions.Row, str]): Rows of the English edition in the conventions and
            their kinds
        closed (set[conventions.Row]): Rows of the table of closed classes

    Returns:
        dict[conventions.Row, str]: The rows in the conventions and their kinds: `extra`,
        `extra-variant` or `extra-old`
    """
    table, variants, _, _, old = rows(lambda: eswiktionary.entries(path))
    table, _ = conventions.apply(table, closed)
    spelled = {without_marks(form) for _, _, form, _ in main}
    # A noun of its own may have the spelling of a form of a verb (`cabriola` of `cabriolar`), not
    # of an infinitive, which is a noun of itself, or of a word that is no verb, and only as the
    # verb spells it: `abrio` is `abrió` without its accent
    other = {without_marks(form) for lemma, pos, form, _ in main if pos != "VERB" or form == lemma}
    verbal = {form for _, _, form, _ in main if without_marks(form) not in other}
    # A lexeme whose lemma is a spelling of another word is no lexeme of its own
    spellings = {
        (lemma, pos)
        for (lemma, pos, form, _), kind in main.items()
        if form == lemma and kind != "_"
    }
    lexemes = {
        (lemma, pos) for (lemma, pos, _, _), kind in main.items() if kind == "_"
    } - spellings
    known = {(lemma, pos) for lemma, pos, _, _ in main}
    hosts = {
        form
        for (_, pos, form, feats), kind in main.items()
        if pos in ("VERB", "AUX")
        and kind == "_"
        and {"Mood=Imp", "Number=Sing", "Person=2"} <= set(feats.split("|"))
        and len(VOWELS.findall(form)) == 1
    }
    found = {
        row
        for row in table - genderless(table)
        if not (
            ROMAN.match(row[2])
            or (
                without_marks(row[2]) in spelled
                and not (row[1] == "NOUN" and row[:2] not in known and row[2] in verbal)
            )
        )
        and not any(
            row[2].startswith(host) and CLITICS_AFTER.fullmatch(row[2][len(host) :])
            for host in hosts
        )
        and (row[:2] in lexemes or (row[:2] not in known and row[1] in EXTRA_LEXEMES))
    }
    verbs = {form for _, pos, form, _ in found if pos == "VERB"}
    found = {
        row
        for row in found
        if not (row[1] == "ADJ" and "VerbForm=Part" in row[3] and row[2] not in verbs)
    }
    lemmas = {(lemma, pos) for lemma, pos, form, _ in found if form == lemma}
    found = {
        row
        for row in found
        if row[:2] in lexemes or row[:2] in lemmas or without_marks(row[0]) in spelled
    }
    kinds = {"old": "extra-old", "variant": "extra-variant", "_": "extra"}
    return {row: kinds[kind(row, variants, closed, {}, old)] for row in found}


def diminutive_senses(
    source: Callable[[], Iterable[dict]], only: bool = False
) -> tuple[
    dict[tuple[str, str], str],
    set[tuple[str, str]],
    set[tuple[str, str]],
    dict[tuple[str, str], set[str]],
]:
    """
    Diminutives of the entries of a snapshot

    Description:
        A word is a diminutive if the first of its own senses, in the order of its etymologies, is
        a sense "diminutive of": `casita` of `casa`, while `señorita` ("young woman" first) and
        `granito` (granite first) are words of their own. Own senses are no form or spelling of
        another word. A sense of a diminutive is one with the tag `diminutive` and `form_of`, or
        with `diminutive_of` of the Spanish edition (`eswiktionary.sense`). With `only` every own
        sense must be one: the Spanish edition puts the sense of a diminutive first also for a word
        of its own (`pañuelo` of `paño`)

    Arguments:
        source (Callable[[], Iterable[dict]]): The entries of a snapshot
        only (bool): A diminutive has no other own senses

    Returns:
        tuple[dict[tuple[str, str], str], set[tuple[str, str]], set[tuple[str, str]],
        dict[tuple[str, str], set[str]]]: The words of the diminutives by their word and part of
        speech, the words and parts of speech with a sense of a diminutive at all, those with an
        own sense, and the words each is a form of (`muchachita` of `muchachito`)
    """
    first: dict[tuple[str, str], str | None] = {}
    other, diminutives = set(), set()
    forms: dict[tuple[str, str], set[str]] = {}
    for entry in source():
        word, pos = clean(entry["word"]), PARTS_OF_SPEECH.get(entry["pos"])
        if not word or pos not in DIMINUTIVES:
            continue
        for sense in entry["senses"]:
            tags = set(sense["tags"])
            forms.setdefault((word, pos), set()).update(map(clean, sense["form_of"]))
            bases = sense["form_of"] if "diminutive" in tags else sense.get("diminutive_of", [])
            if bases:
                diminutives.add((word, pos))
            elif sense["form_of"] or sense["alt_of"]:
                continue
            else:
                other.add((word, pos))
            if (word, pos) not in first:
                base = clean(bases[0]) if bases else None
                first[(word, pos)] = base if base != word else None
    found = {key: base for key, base in first.items() if base and not (only and key in other)}
    return found, diminutives, set(first), forms


def feminine_diminutives(
    bases: dict[tuple[str, str], str],
    own: set[tuple[str, str]],
    forms: dict[tuple[str, str], set[str]],
    table: Iterable[conventions.Row],
) -> dict[tuple[str, str], str]:
    """
    The words of the feminine nouns of diminutives, which are lemmas of their own (`form_of_rows`)

    Arguments:
        bases (dict[tuple[str, str], str]): The words of the diminutives
        own (set[tuple[str, str]]): Words and parts of speech with an own sense in an edition
        forms (dict[tuple[str, str], set[str]]): The words each word is a form of in an edition
        table (Iterable[conventions.Row]): Rows of the export

    Returns:
        dict[tuple[str, str], str]: The words of the feminines without an own sense or that are a
        form of their masculine (`muchachita` of `muchacha`), by their lemma and part of speech:
        the feminine of the word of the masculine if the export has one (`gatita` of `gata`), else
        that word (`pobrecita` of `pobre`)
    """
    # The first feminine in the order of letters: a word may have several (`abuela`, `agüela`)
    feminines: dict[tuple[str, str], str] = {}
    for lemma, pos, form, text in sorted(table):
        if text == "Gender=Fem|Number=Sing" and form != lemma:
            feminines.setdefault((lemma, pos), form)
    found = {}
    for (lemma, pos), form in feminines.items():
        key = (form, pos)
        free = key not in own or lemma in forms.get(key, ())
        if pos == "NOUN" and (lemma, pos) in bases and key not in bases and free:
            base = bases[(lemma, pos)]
            found[key] = feminines.get((base, pos), base)
    return found


def genderless(table: set[conventions.Row]) -> set[conventions.Row]:
    """
    Rows of nouns and adjectives without a gender that a row of the same form names

    Arguments:
        table (set[conventions.Row]): The rows

    Returns:
        set[conventions.Row]: The rows: an entry of a form may not name the gender that the table
        of its word names
    """
    found = set()
    for lemma, pos, form, text in table:
        feats = conventions.parse_features(text)
        if pos in ("ADJ", "NOUN") and feats.pop("Gender", ""):
            found.add((lemma, pos, form, conventions.format_features(feats)))
    return found


def abbreviated(form: str) -> bool:
    """Whether a form is written as an abbreviation: letters and periods, a period or an ordinal
    indicator last (`sr.`, `pág.`, `ee.uu.`, `d.ª`, `mª`)"""
    return (
        form.endswith((".", "ª", "º"))
        and any(ch.isalpha() for ch in form)
        and all(ch.isalpha() or ch in ".ªº" for ch in form)
    )


def acronyms(entries: Iterable[dict]) -> set[tuple[str, str]]:
    """Entries in capitals, acronyms and initialisms (`DNI`, `ONU`): the word in lower case, as the
    table has it, and the part of speech; one whose lower case is an entry of its own is left out,
    as the table leaves it out (`PASO` of `paso`)"""
    words, capitals = set(), set()
    for entry in entries:
        word, pos = entry["word"], PARTS_OF_SPEECH.get(entry["pos"])
        words.add(word)
        letters = sum(ch.isalpha() for ch in word)
        if pos and letters > 1 and all(ch.isalpha() and ch.isupper() for ch in word):
            capitals.add((word, pos))
    return {(word.lower(), pos) for word, pos in capitals if word.lower() not in words}


def with_abbreviation(row: conventions.Row, acronym: set[tuple[str, str]]) -> conventions.Row:
    """A row of an abbreviation with `Abbr=Yes` among its features, in the order of CoNLL-U: a form
    with a period, the form of an acronym itself and its plural with `s` (`cds` of `cd`), not the
    other spellings of its lexeme (`okey` of `ok`)"""
    lemma, pos, form, feats = row
    if not (
        abbreviated(form)
        or (form, pos) in acronym
        or ((lemma, pos) in acronym and form == f"{lemma}s")
    ):
        return row
    pairs = [] if feats == "_" else feats.split("|")
    pairs = sorted({*pairs, "Abbr=Yes"}, key=str.lower)
    return lemma, pos, form, "|".join(pairs)


def export(output: Path) -> int:
    """
    Writing the table and the description of its sources

    Arguments:
        output (Path): Directory of the export

    Returns:
        int: Number of rows
    """
    name, url, digest = SNAPSHOT
    path = download(url, output / "raw" / name, digest)
    table, variants, ranks, pairs, old = rows(lambda: snapshot_entries(path))
    closed = conventions.closed_classes()
    table, spellings = conventions.apply(table, closed)
    # Well-known abbreviations that Wiktionary has not as forms of their words are variants of them:
    # `sres.` of `señor`, `lic.` of `licenciado`
    abbreviations = conventions.closed_classes(conventions.ABBREVIATIONS)
    table |= abbreviations
    variants |= abbreviations
    # A spelling of a word of the table that the table has not is a variant: `güeno` of `bueno`
    variants |= {(None, pos, form, None) for pos, form in spellings}
    table, spoken = conventions.spoken(table, pairs, conventions.spellings())
    kinds = {row: kind(row, variants, closed, spoken, old) for row in table | spoken.keys()}
    extra_name, extra_url, extra_digest = eswiktionary.SNAPSHOT
    kinds |= extra_rows(
        download(extra_url, output / "raw" / extra_name, extra_digest), kinds, closed
    )
    # An adverb that is the gerund of a verb is the verb, as UD has gerunds: `lo hizo queriendo`
    gerunds = {row[2] for row in kinds if "VerbForm=Ger" in row[3]}
    kinds = {
        row: k
        for row, k in kinds.items()
        if ((row[0], row[2]) not in LETTER_PLURALS or row[1] != "NOUN")
        and (row[1] != "ADV" or row[2] not in gerunds)
    }
    # An abbreviation has `Abbr=Yes`, by its spelling or by the entry of its acronym
    acronym = acronyms(snapshot_entries(path))
    with (output / "lexemes.tsv").open("w", encoding="utf-8", newline="\n") as out:
        out.writelines(
            "\t".join((*with_abbreviation(row, acronym), kinds[row], rank(row, ranks))) + "\n"
            for row in sorted(kinds)
        )
    # The English edition decides for a word it knows as a diminutive
    bases, english, own, forms = diminutive_senses(lambda: snapshot_entries(path))
    spanish, _, own_spanish, _ = diminutive_senses(
        lambda: eswiktionary.entries(output / "raw" / extra_name), only=True
    )
    bases |= {key: base for key, base in spanish.items() if key not in english}
    bases |= feminine_diminutives(bases, own | own_spanish, forms, kinds)
    lexemes = {(lemma, pos) for lemma, pos, _, _ in kinds}
    # An adjective of the spelling of a diminutive is a diminutive of the adjective of its word,
    # unless it has a mark of its own: it names no thing of its own, as a noun may (`altillo`), so
    # `chiquito` is of `chico`
    adjectives = {
        (word, "ADJ"): base for (word, _), base in bases.items() if (base, "ADJ") in lexemes
    }
    bases = adjectives | bases
    with (output / "diminutives.tsv").open("w", encoding="utf-8", newline="\n") as out:
        out.writelines(
            f"{lemma}\t{pos}\t{base}\n"
            for (lemma, pos), base in sorted(bases.items())
            if (lemma, pos) in lexemes and lemma not in LEXICALIZED
        )
    meta = {
        "source": "Wiktionary",
        "snapshot": name,
        "sha256": digest,
        "snapshots": {name: digest, extra_name: extra_digest},
        "license": LICENSE,
    }
    (output / "meta.json").write_text(json.dumps(meta, sort_keys=True), encoding="utf-8")
    return len(kinds)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=(__doc__ or "").strip().splitlines()[0])
    parser.add_argument("output", type=Path, help="directory of the export")
    print(export(parser.parse_args().output))

import contextlib
import copy
import errno
import gc
import itertools
import os
import pickle
import shutil
import subprocess
import sys
import sysconfig
import threading
import time
import zlib
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import pytest

import esmorph
from esmorph import Analysis, Analyzer

ROOT = Path(__file__).parents[1]


@pytest.fixture(scope="module")
def morph():
    return Analyzer()


def lemmas(morph, word):
    return sorted({analysis.lemma for analysis in morph.analyze(word)})


def lemmas_set(morph, word):
    return set(lemmas(morph, word))


def test_analysis_fields(morph):
    analysis = morph.analyze("camión")[0]
    assert isinstance(analysis, Analysis)
    assert analysis.word == "camión"
    assert analysis.lemma == "camión"
    assert analysis.pos == "NOUN"
    assert analysis.feats == {"Gender": "Masc", "Number": "Sing"}
    assert analysis.words == ("camión",)
    assert analysis.source == "dictionary"


def test_analyses_of_inflected_forms(morph):
    assert lemmas(morph, "camiones") == ["camión"]
    assert lemmas(morph, "hablo") == ["hablar"]
    assert "casa" in lemmas(morph, "casas") and "casar" in lemmas(morph, "casas")
    verb = next(a for a in morph.analyze("hablamos") if a.feats.get("Tense") == "Pres")
    assert verb.pos == "VERB"
    assert verb.feats == {
        "Mood": "Ind",
        "Number": "Plur",
        "Person": "1",
        "Tense": "Pres",
        "VerbForm": "Fin",
    }
    participle = next(a for a in morph.analyze("habladas") if a.pos == "VERB")
    assert participle.lemma == "hablar"
    assert participle.feats["VerbForm"] == "Part"
    assert participle.feats["Gender"] == "Fem"


def test_conjugation_tables(morph):
    forms = {
        "hablé": {"Mood": "Ind", "Number": "Sing", "Person": "1", "Tense": "Past"},
        "hablaba": {"Mood": "Ind", "Tense": "Imp"},
        "hablará": {"Mood": "Ind", "Tense": "Fut"},
        "hablaría": {"Mood": "Cnd"},
        "hablen": {"Mood": "Sub", "Tense": "Pres"},
        "hablara": {"Mood": "Sub", "Tense": "Imp"},
        "hablase": {"Mood": "Sub", "Tense": "Imp"},
        "hablare": {"Mood": "Sub", "Tense": "Fut"},
        "hablad": {"Mood": "Imp", "Number": "Plur", "Person": "2"},
        "hablá": {"Mood": "Imp", "Number": "Sing", "Person": "2"},
        "hablando": {"VerbForm": "Ger"},
        "hablar": {"VerbForm": "Inf"},
    }
    for word, expected in forms.items():
        analyses = [a for a in morph.analyze(word) if a.lemma == "hablar"]
        assert any(expected.items() <= a.feats.items() for a in analyses), word


def test_irregular_verbs(morph):
    for word, lemma in [
        ("fue", "ser"),
        ("fue", "ir"),
        ("soy", "ser"),
        ("hizo", "hacer"),
        ("tengo", "tener"),
        ("vaya", "ir"),
        ("puesto", "poner"),
    ]:
        assert lemma in lemmas(morph, word), word


def test_case_does_not_matter(morph):
    for word in ["CAMIÓN", "Camión", "cAmIóN"]:
        assert morph.analyze(word)[0].lemma == "camión"
    # A word with a capital letter may also be a name, after the analyses of the dictionary
    assert [(a.lemma, a.source) for a in morph.analyze("Camión")] == [
        ("camión", "dictionary"),
        ("Camión", "rule"),
    ]
    assert morph.analyze("Camión")[0].word == "camión"


def test_exact_spelling_wins_over_other_accents(morph):
    assert {a.word for a in morph.analyze("publico")} == {"publico"}
    assert {a.word for a in morph.analyze("público")} == {"público"}
    assert {a.word for a in morph.analyze("publicó")} == {"publicó"}
    assert {a.word for a in morph.analyze("mas")} == {"mas"}
    assert {a.word for a in morph.analyze("más")} == {"más"}


def test_ligatures_of_a_pdf_are_their_letters(morph):
    # Text taken from a PDF has the ligatures of Unicode
    assert morph.analyze("\ufb01n")[0].lemma == "fin"
    assert morph.is_known("a\ufb02igido") and morph.lemmatize(["o\ufb01cina"]) == ["oficina"]


def test_word_absent_as_written_looks_through_accents(morph):
    assert morph.analyze("camion")[0].word == "camión"
    assert morph.analyze("atencion")[0].word == "atención"
    assert morph.analyze("EXAMEN")[0].word == "examen"
    # A moved accent
    assert morph.analyze("cámion")[0].word == "camión"


@pytest.mark.parametrize(
    ("token", "word", "lemma"),
    [
        ("trabajao", "trabajado", "trabajar"),
        ("venío", "venido", "venir"),
        # Not the preterite `perdió` nor the name `Mario`
        ("perdío", "perdido", "perder"),
        ("marío", "marido", "marido"),
        ("caridá", "caridad", "caridad"),
        ("juerza", "fuerza", "fuerza"),
        ("ajuera", "afuera", "afuera"),
        # An aspirated `h`, and no old form: `juy` is no `fuy` of `ser`
        ("juyendo", "huyendo", "huir"),
        ("juy", "huy", "huy"),
        # Older `es` for `ex` before a consonant
        ("estranjero", "extranjero", "extranjero"),
        ("esplicar", "explicar", "explicar"),
    ],
)
def test_colloquial_spelling_has_the_analyses_of_the_standard_word(morph, token, word, lemma):
    analysis = morph.analyze(token)[0]
    assert (analysis.word, analysis.lemma, analysis.source) == (word, lemma, "dictionary")
    assert analysis in analysis.forms()


def test_colloquial_spelling_is_only_for_unknown_lowercase_words(morph):
    # A word of the dictionary and a verb with clitics stay themselves, a capital letter is a name
    assert morph.analyze("cacao")[0].lemma == "cacao"
    assert morph.analyze("sentaos")[0].words == ("sentad", "os")
    assert morph.analyze("Julita")[0].pos == "PROPN"
    # `ex` for `es` keeps the accents of the word: `estrás` is no `extras`
    assert morph.analyze("estrás")[0].lemma == "estrás"


@pytest.mark.parametrize(
    ("token", "word", "lemma", "pos"),
    [
        ("na", "nada", "nada", "PRON"),
        ("er", "el", "el", "DET"),
        ("der", "del", "de", "ADP"),
        ("güeno", "bueno", "buen", "ADJ"),
        ("tié", "tiene", "tener", "VERB"),
        ("güevos", "huevos", "huevo", "NOUN"),
        ("pos", "pues", "pues", "SCONJ"),
        ("po", "por", "por", "ADP"),
        ("toos", "todos", "todo", "PRON"),
        ("pa", "para", "para", "ADP"),
        ("pa'", "para", "para", "ADP"),
        # A spelling of the table may stand for a verb: `pue` is `puede` and `pues`
        ("pue", "puede", "poder", "VERB"),
        ("pue", "pues", "pues", "SCONJ"),
        ("jué", "fue", "ser", "AUX"),
        ("haiga", "haya", "haber", "AUX"),
        # The form the spelling stands for, not the first one of its features
        ("mu", "muy", "mucho", "ADV"),
        ("esplicase", "explicase", "explicar", "VERB"),
        # Forms of the lexeme of the spelling with fewer features
        ("dejaos", "dejados", "dejado", "ADJ"),
        ("úrtima", "última", "último", "ADJ"),
    ],
)
def test_spoken_spelling_has_the_analyses_of_the_standard_word(morph, token, word, lemma, pos):
    analyses = morph.analyze(token)
    analysis = next(a for a in analyses if a.pos == pos and a.lemma == lemma)
    assert (analysis.word, analysis.source) == (word, "dictionary")
    # It is the analysis of the standard word, whose forms and inflection have no such spelling
    assert analysis in morph.analyze(word)
    assert token not in {form.word for form in analysis.forms()}


def test_spoken_spelling_of_a_contraction_in_a_name_is_one_word(morph):
    # `der` between `van` or `von` and a name is a word of the name
    for text, at in [
        ("Ursula von der Leyen preside la Comisión .", 2),
        ("Edwin van der Sar paró el penalti .", 2),
    ]:
        assert all(len(a.words) == 1 for a in morph.analyze_sentence(text.split())[at]), text
    # ... but not before a name alone or after the verb `van`, and `del` stays a contraction
    for text, at in [
        ("Ese es el dinero der Banco .", 4),
        ("Se van der pueblo .", 2),
        ("Se van del Real Madrid .", 2),
    ]:
        assert morph.analyze_sentence(text.split())[at][0].words == ("de", "el"), text


def test_spoken_spelling_keeps_other_words(morph):
    # A spelling with another sense keeps it; `tos` is only a cough, `todos` is `toos`
    assert {(a.word, a.lemma) for a in morph.analyze("pos")} >= {("pos", "pos"), ("pues", "pues")}
    assert {(a.word, a.lemma) for a in morph.analyze("tos")} == {("tos", "tos")}
    # A spelling of the table with a part of speech takes only its analyses: no tree `haya`
    assert {a.lemma for a in morph.analyze("haiga")} == {"haiga", "haber"}
    assert "nadar" not in {a.lemma for a in morph.analyze("na")}
    assert "PROPN" not in {a.pos for a in morph.analyze("güeno")}
    # A form of the verb of a participle is no spelling of the participle: the voseo of `dejar`
    assert {(a.word, a.lemma) for a in morph.analyze("dejá")} == {("dejá", "dejar")}
    assert morph.analyze("dejés")[0].inflect(Mood="Ind") == "dejás"
    # A spelling with a capital letter is no name restored to its accents
    assert [morph.analyze(token)[0].word for token in ("Er", "Na")] == ["el", "nada"]
    assert morph.analyze("dejao")[0].lemma in ("dejar", "dejado")


def test_own_words():
    morph = Analyzer(words={"tiktokear": "bloguear", "zajo": ("bajo", "NOUN")})
    analysis = morph.analyze("tiktokeamos")[0]
    assert (analysis.word, analysis.lemma, analysis.pos, analysis.source) == (
        "tiktokeamos",
        "tiktokear",
        "VERB",
        "dictionary",
    )
    assert analysis.inflect(Tense="Past", Person="3", Number="Sing") == "tiktokeó"
    assert "tiktokeando" in {form.word for form in analysis.forms()}
    assert morph.analyze("tiktokearlo")[0].words == ("tiktokear", "lo")
    assert morph.lemmatize(["Tiktokeó", "los", "zajos"]) == ["tiktokear", "el", "zajo"]
    assert morph.is_known("tiktokeó")
    # Another analyzer does not have them
    assert Analyzer().analyze("tiktokeó")[0].source == "guess"
    # Pickle keeps the words of the analyzer; an analysis keeps its forms
    restored = pickle.loads(pickle.dumps(morph))
    assert restored.analyze("zajos")[0].lemma == "zajo"
    analysis = pickle.loads(pickle.dumps(morph.analyze("tiktokeó")[0]))
    assert analysis.inflect(Mood="Ind", Tense="Pres", Person="1") == "tiktokeo"


def test_own_words_of_a_pair_or_several_parts_of_speech():
    # A pair as a list, as JSON gives it, and two parts of speech of the sample
    morph = Analyzer(words={"zajo": ["bajo", "NOUN"], "tiktokero": ("bloguero", "ADJ,NOUN")})
    assert morph.analyze("zajos")[0].lemma == "zajo"
    assert {a.pos for a in morph.analyze("tiktokeros")} == {"ADJ", "NOUN"}
    # The part of speech chooses among the analyses of the sample: bueno is a form of the ADJ buen
    assert Analyzer(words={"zqbueno": ("bueno", "ADJ")}).analyze("zqbuenas")[0].pos == "ADJ"
    # A sample that is a lemma of one part of speech and a form of another gives both
    morph = Analyzer(words={"zqhelado": ("helado", "NOUN,VERB")})
    assert {(a.lemma, a.pos) for a in morph.analyze("zqhelado")} >= {
        ("zqhelado", "NOUN"),
        ("zqhelar", "VERB"),
    }


def test_own_word_as_a_sample_of_another():
    # An own word given before in the same mapping is a sample, of one or of two parts of speech
    morph = Analyzer(
        words={
            "tiktokear": "bloguear",
            "feisbuquear": "tiktokear",
            "tiktokero": ("bloguero", "ADJ,NOUN"),
            "feisbuquero": ("tiktokero", "ADJ,NOUN"),
        }
    )
    assert morph.analyze("feisbuqueamos")[0].lemma == "feisbuquear"
    assert {a.pos for a in morph.analyze("feisbuqueros")} == {"ADJ", "NOUN"}


def test_chain_of_own_words_is_added_at_once():
    # Every second word takes the word before it as its sample, and the words are added at once
    words, word = {}, "bloguear"
    for number in range(2000):
        sample = word if number % 2 else "bloguear"
        word = "zq" + "".join(chr(ord("a") + int(digit)) for digit in f"{number:04d}") + "ear"
        words[word] = sample
    start = time.perf_counter()
    morph = Analyzer(words=words)
    assert time.perf_counter() - start < 3
    assert morph.analyze(word[:-2] + "o")[0].lemma == word


@pytest.mark.skipif(sys.platform == "win32", reason="Windows replaces no open file")
def test_own_words_of_a_file_built_again(tmp_path):
    path = tmp_path / "es.dict"
    data = Analyzer().path.read_bytes()
    path.write_bytes(data)
    first = Analyzer(path, words={"tiktokear": "bloguear"})
    # The file is replaced by another build: another description and checksum
    other = bytearray(data.replace(b'"source": "Wiktionary"', b'"source": "Wiktionarz"', 1))
    other[12:16] = zlib.crc32(other[16:]).to_bytes(4, "little")
    (tmp_path / "new.dict").write_bytes(bytes(other))
    (tmp_path / "new.dict").replace(path)
    second = Analyzer(path, words={"tiktokear": "bloguear"})
    assert second.dictionary_info["source"] == "Wiktionarz"
    assert first.dictionary_info["source"] == "Wiktionary"
    assert second.analyze("tiktokeó")[0].lemma == "tiktokear"


def test_own_words_like_a_variant():
    # The sample is a variant of its lexeme, or the only form of its number is one
    morph = Analyzer(words={"podcastt": "film", "zqgran": "gran", "supertiempo": "tiempo"})
    assert morph.analyze("podcastt")[0].source == "dictionary"
    assert morph.analyze("zqgran")[0].lemma == "zqgran"
    # An abbreviation of the sample is no form of the own word
    with pytest.raises(esmorph.FormNotFoundError):
        morph.analyze("supertiempo")[0].inflect(Gender="Fem")


OWN_WORDS_PICKLE = """
import pickle, sys
data = sys.stdin.buffer.read()
own, analyses = pickle.loads(data)
again, _ = pickle.loads(data)
print(own is again, [[form.word for form in analysis.forms()] for analysis in analyses])
"""


def test_pickle_keeps_own_words():
    # An unpickled analysis of an own word has its forms, not those of its sample
    morph = Analyzer(words={"zogur": "yogur", "sobretener": "tener"})
    analyses = [morph.analyze("zogures")[0], morph.analyze("sobretuvo")[0]]
    forms = [[form.word for form in analysis.forms()] for analysis in analyses]
    assert forms[0] == ["zogur", "zogures"]
    restored = pickle.loads(pickle.dumps(analyses))
    assert [[form.word for form in analysis.forms()] for analysis in restored] == forms
    single = pickle.loads(pickle.dumps(analyses[1]))
    assert [form.word for form in single.forms()] == forms[1]
    assert pickle.loads(pickle.dumps(morph)) is morph
    # Pickle keeps the words as text, and one of an earlier version as a mapping
    text = morph.__reduce__()[1][2]
    assert text == "zogur\tyogur\nsobretener\ttener\n"
    assert esmorph._esmorph._analyzer(None, False, text) is morph
    assert (
        esmorph._esmorph._analyzer(None, False, {"zogur": "yogur", "sobretener": "tener"}) is morph
    )
    # A part of speech is kept without the spaces around it
    pair = Analyzer(words={"tiktokero": ("bloguero", "ADJ, NOUN")})
    assert pair.__reduce__()[1][2] == "tiktokero\tbloguero\tADJ,NOUN\n"
    assert pickle.loads(pickle.dumps(pair)) is pair
    assert pickle.loads(pickle.dumps(pair.analyze("tiktokeros"))) == pair.analyze("tiktokeros")
    # A new process makes the analyzer once, for the analyzer and the analyses of every pickle
    result = subprocess.run(
        [sys.executable, "-X", "utf8", "-c", OWN_WORDS_PICKLE],
        input=pickle.dumps((morph, analyses)),
        capture_output=True,
        check=True,
        timeout=60,
    )
    assert result.stdout.decode().strip() == f"True {forms}"


def test_own_words_keep_the_forms_of_other_words():
    plain, own = Analyzer(), Analyzer(words={"tiktokear": "bloguear"})
    for word in ("buchás", "extremis", "yogur"):
        forms = [[form.word for form in morph.analyze(word)[0].forms()] for morph in (plain, own)]
        assert forms[0] == forms[1]


@pytest.mark.parametrize(
    ("words", "error", "message"),
    [
        ({"tiktokear": "qzxw"}, ValueError, "is not in the dictionary"),
        ({"cajo": "bajo"}, ValueError, "lexemes of several parts of speech"),
        ({"cajo": ("bajo", "INTJ")}, ValueError, "has no lexemes of INTJ"),
        ({"zajo": ("bajo", "NOUN,INTJ")}, ValueError, "has no lexemes of INTJ"),
        ({"tuitearse": "bloguearse"}, ValueError, 'without se, "bloguear"'),
        ({"zajo": ("bajo", "NOUN", "ADJ")}, TypeError, "words must map"),
        ({"tiktok ear": "bloguear"}, ValueError, "a space"),
        ({"zajo": ("bajo", "NOUN,")}, ValueError, "have an empty one"),
        ({"guau": ("ay", "INTJ")}, ValueError, "the same part of speech with the same ending"),
        ({"tiktokear": 1}, TypeError, "words must map"),
        ("tiktokear\tbloguear\n", TypeError, "words must map"),
        (["tiktokear"], TypeError, "words must map"),
    ],
)
def test_wrong_own_words(words, error, message):
    with pytest.raises(error, match=message):
        Analyzer(words=words)


def test_own_word_with_an_empty_part_of_speech():
    # An empty part of speech is none, as in a file of the command
    morph = Analyzer(words={"tiktokear": ("bloguear", "")})
    assert morph.analyze("tiktokeo")[0].lemma == "tiktokear"


def test_lost_diaeresis(morph):
    assert morph.analyze("pinguino")[0].word == "pingüino"
    assert morph.analyze("verguenza")[0].word == "vergüenza"
    assert morph.is_known("pinguino")
    assert {a.word for a in morph.analyze("pingüino")} == {"pingüino"}
    # A spelling with `gu` stays as it is
    assert morph.analyze("guerra")[0].word == "guerra"


def test_tilde_is_no_accent(morph):
    assert morph.analyze("año")[0].lemma == "año"
    assert "ano" in lemmas(morph, "ano")
    assert "año" not in lemmas(morph, "ano")


def test_normalized_queries(morph):
    assert lemmas(morph, "camión") == ["camión"]
    assert morph.analyze("CAMIÓN")[0].lemma == "camión"
    assert morph.analyze("año")[0].lemma == "año"
    assert lemmas(morph, "ca­mión") == ["camión"]
    assert lemmas(morph, "﻿camión​") == ["camión"]


@pytest.mark.parametrize(
    "word",
    [
        "hazlo",
        "mirándose",
        "dámelo",
        "hablarlo",
        "hablarme",
        "lávate",
        "levántate",
        "dígame",
        "quítatela",
        "comprársela",
        "dándoselo",
        "abatiéndome",
        "ufánate",
        "ufanándose",
        "ufanarse",
        "antojándose",
        "abóyate",
        "pícatela",
        "dénsela",
        "hételas",
    ],
)
def test_forms_with_clitics_are_not_word_forms(morph, word):
    # The dictionary has no such form: the verb comes from the rule of clitics
    assert all(a.source == "clitics" for a in morph.analyze(word) if a.pos == "VERB"), word


@pytest.mark.parametrize(
    "word, lemma, words",
    [
        ("dámelo", "dar", ("da", "me", "lo")),
        ("damelo", "dar", ("da", "me", "lo")),
        ("hacerlo", "hacer", ("hacer", "lo")),
        ("diciéndoselo", "decir", ("diciendo", "se", "lo")),
        ("oírlo", "oír", ("oír", "lo")),
        ("déme", "dar", ("dé", "me")),
        ("vámonos", "ir", ("vamos", "nos")),
        ("digámoselo", "decir", ("digamos", "se", "lo")),
        ("sentaos", "sentar", ("sentad", "os")),
        ("cuéntenos", "contar", ("cuente", "nos")),
        ("piénselo", "pensar", ("piense", "lo")),
        ("debátelo", "debatir", ("debate", "lo")),
        ("represéntelo", "representar", ("represente", "lo")),
        ("deme", "dar", ("dé", "me")),
        ("dele", "dar", ("dé", "le")),
        ("estate", "estar", ("está", "te")),
        ("sonreírle", "sonreír", ("sonreír", "le")),
        ("llámenos", "llamar", ("llame", "nos")),
        ("vérselas", "ver", ("ver", "se", "las")),
        ("quejarse", "quejar", ("quejar", "se")),
        ("resiéntete", "resentir", ("resiente", "te")),
        ("quejémonos", "quejar", ("quejemos", "nos")),
    ],
)
def test_words_with_clitics(morph, word, lemma, words):
    analysis = morph.analyze(word)[0]
    assert (analysis.lemma, analysis.pos, analysis.words) == (lemma, "VERB", words)
    assert analysis.source == "clitics"
    assert analysis.word == word.lower()
    assert sum(a.prob for a in morph.analyze(word)) == pytest.approx(1)
    assert morph.is_known(word)
    assert morph.lemmatize([word]) == [lemma]


def test_hosts_of_clitics_are_infinitives_gerunds_and_imperatives(morph):
    for word in ["dámelo", "hacerlo", "diciéndoselo", "vámonos"]:
        for analysis in morph.analyze(word):
            assert (
                analysis.feats.get("VerbForm") in ("Inf", "Ger") or analysis.feats["Mood"] == "Imp"
            )


@pytest.mark.parametrize(
    ("word", "lemma", "words"),
    [
        ("quedose", "quedar", ("quedó", "se")),
        ("vase", "ir", ("va", "se")),
        ("fuime", "ir", ("fui", "me")),
    ],
)
def test_finite_forms_with_an_enclitic_without_an_accent(morph, word, lemma, words):
    analyses = morph.analyze(word)
    first = analyses[0]
    assert (first.lemma, first.pos, first.words, first.source) == (lemma, "VERB", words, "clitics")
    assert first.prob > 0.5
    # The token stays unknown, with guesses after the verb
    assert any(analysis.source == "guess" for analysis in analyses[1:])
    assert not morph.is_known(word)


def test_guessed_verb_in_eir_is_conjugated_as_reir(morph):
    # Its `e` gives way to `í`, unlike the `o` of `oír`
    first = morph.analyze("prerreír")[0]
    assert (first.lemma, first.source) == ("prerreír", "guess")
    assert first.inflect(Tense="Pres", Person="1", Number="Sing") == "prerrío"


def test_guessed_infinitive_in_air_eir_oir_with_clitics(morph):
    # The accent of `-aír`, `-eír`, `-oír` is the infinitive's own, with any clitics; that of `-uír`
    # is a wrong spelling of `-uir`
    rairse = morph.analyze("raírse")[0]
    assert (rairse.lemma, rairse.words) == ("raír", ("raír", "se"))
    assert morph.analyze("raírselo")[0].lemma == "raír"
    assert morph.analyze("reincluírse")[0].lemma == "reincluir"


def test_what_takes_no_enclitic_without_an_accent(morph):
    # A form stressed before its last syllable takes the accent with an enclitic (`díjole`), and
    # an accented weak vowel is no diphthong
    assert morph.analyze("dijole")[0].source == "guess"
    assert morph.analyze("atenianos")[0].lemma == "ateniano"
    # `te`, `os` and `nos` after the first person end nouns more often
    for word in ("anisete", "picote", "deos", "macarenos"):
        assert morph.analyze(word)[0].source == "guess"
    # With a capital letter a form with `se`, `me` or `le` is a verb, one with another clitic a name
    assert morph.analyze("Volviose")[0].pos == "VERB"
    assert morph.analyze("Vila")[0].pos == "PROPN"
    # The guesses go after the verb, the most probable first
    probabilities = [analysis.prob for analysis in morph.analyze("fuime")]
    assert probabilities == sorted(probabilities, reverse=True)
    # A lone `se` is of the third person, and `-nos` after a verb is `nos`
    assert {a.source for a in morph.analyze("finesse")} == {"guess"}
    assert {a.source for a in morph.analyze("dise")} == {"guess"}
    assert morph.analyze("parecíanos")[0].words == ("parecía", "nos")
    # an imperative that would take an accent goes after the preterite, as in `levánteme`
    assert [a.words for a in morph.analyze("acerqueme")] == [("acerqué", "me"), ("acerque", "me")]


def test_imperative_before_usted(morph):
    # The preterite without an accent goes first, but before `usted` the imperative does
    assert (
        morph.analyze_sentence(["Señora", ",", "perdoneme", "usted", "."])[2][0].feats["Mood"]
        == "Imp"
    )
    assert (
        morph.analyze_sentence(["Levanteme", "temprano", "y", "salí", "."])[0][0].feats["Mood"]
        == "Ind"
    )


def test_words_of_the_dictionary_are_not_split(morph):
    assert {a.source for a in morph.analyze("comete")} == {"dictionary"}
    assert morph.analyze("cómetelo")[0].words == ("come", "te", "lo")
    assert not morph.is_known("kayla")


def test_words_of_contractions(morph):
    assert morph.analyze("del")[0].words == ("de", "el")
    assert morph.analyze("Al")[0].words == ("a", "el")
    assert morph.analyze("camión")[0].words == ("camión",)


@pytest.mark.parametrize(
    "word, lemma",
    [
        ("resintiendo", "resentir"),
        ("inmiscuyendo", "inmiscuir"),
        ("ufanando", "ufanar"),
        ("antojando", "antojar"),
    ],
)
def test_plain_gerunds_of_reflexive_verbs(morph, word, lemma):
    verbs = [a for a in morph.analyze(word) if a.pos == "VERB"]
    assert [(a.lemma, a.feats) for a in verbs] == [(lemma, {"VerbForm": "Ger"})]


def test_participles_have_their_verb_as_the_lemma(morph):
    for word in ["hablado", "hablada", "hablados", "habladas"]:
        verbs = [a for a in morph.analyze(word) if a.pos == "VERB"]
        assert {a.lemma for a in verbs} == {"hablar"}, word


def test_misspellings_are_not_analyses(morph):
    assert "haber" in lemmas(morph, "hay")
    assert "ahí" not in lemmas(morph, "hay")


def test_plural_is_no_lemma(morph):
    assert "casas" not in {a.lemma for a in morph.analyze("casas") if a.pos == "NOUN"}


@pytest.mark.parametrize(
    "word, lemma, other",
    [
        ("padres", "padre", "madre"),
        ("hijos", "hijo", "hija"),
        ("niños", "niño", "niña"),
        ("niños", "niño", "niñe"),
        ("caballo", "caballo", "yegua"),
    ],
)
def test_masculine_nouns_have_no_lemma_of_another_gender(morph, word, lemma, other):
    nouns = {a.lemma for a in morph.analyze(word) if a.pos == "NOUN"}
    assert lemma in nouns
    assert other not in nouns


@pytest.mark.parametrize(
    "word, lemma",
    [
        ("exaltador", "exaltador"),
        ("exaltadores", "exaltador"),
        ("psicooncólogo", "psicooncólogo"),
    ],
)
def test_masculine_nouns_known_only_from_the_feminine_table(morph, word, lemma):
    nouns = [a for a in morph.analyze(word) if a.pos == "NOUN"]
    assert [a.lemma for a in nouns] == [lemma]
    assert nouns[0].feats["Gender"] == "Masc"


def test_feminine_noun_has_both_lemmas(morph):
    nouns = {a.lemma for a in morph.analyze("niña") if a.pos == "NOUN"}
    assert {"niña", "niño"} <= nouns


def test_nouns_of_both_genders(morph):
    for word in ["presidente", "fin", "personaje", "presidentes"]:
        genders = {a.feats.get("Gender") for a in morph.analyze(word) if a.pos == "NOUN"}
        assert genders == {"Fem", "Masc"}, word


def test_acronyms_do_not_answer_for_words(morph):
    for word, acronym in [
        ("se", "sudeste"),
        ("ha", "ácido"),
        ("me", "muerte"),
        ("una", "universidad"),
    ]:
        assert acronym not in lemmas(morph, word), word
    assert morph.is_known("fbi")


def test_references_that_are_no_entries_are_no_lemmas(morph):
    for word in ["fué", "guión", "iraq", "ó", "mi", "tu", "una", "nada", "hacer", "eu", "eso"]:
        assert not {
            "deprecated",
            "my",
            "your",
            "universidad",
            "de",
            "hacerse",
            "tren",
            "estados",
        } & set(lemmas(morph, word)), word


def test_only_the_first_reference_is_a_lemma(morph):
    for word, gloss in [
        ("jevi", "cool"),
        ("zijo", "son"),
        ("dcho", "right"),
        ("pisha", "dude"),
    ]:
        assert gloss not in lemmas(morph, word), word
    assert "hijo" in lemmas(morph, "zijo")


@pytest.mark.parametrize(
    "word, pos",
    [
        ("treintaiuno", "NUM"),
        ("cuarentaicinco", "NUM"),
        ("denada", "INTJ"),
        ("noramala", "ADV"),
    ],
)
def test_word_that_refers_to_a_phrase_is_a_lemma(morph, word, pos):
    assert (word, pos) in [(a.lemma, a.pos) for a in morph.analyze(word)]


def test_pronoun_references_are_split(morph):
    assert "él" in lemmas(morph, "lo")
    assert "tú" in lemmas(morph, "te")


def test_only_infinitives_are_verb_lemmas(morph):
    assert "VERB" not in {a.pos for a in morph.analyze("persona") if a.lemma == "persona"}
    assert "había" not in lemmas(morph, "había")
    bare = [a for a in morph.analyze("accelerar") if a.pos == "VERB"]
    assert all(a.feats == {"VerbForm": "Inf"} for a in bare)
    assert {"ser", "ir"} <= lemmas_set(morph, "fué")
    for word in ["fuer", "quier"]:
        assert "VERB" not in {a.pos for a in morph.analyze(word)}, word


def test_one_sense_with_several_persons_and_tenses(morph):
    persons = {a.feats.get("Person") for a in morph.analyze("adestraba")}
    assert {"1", "3"} <= persons
    tenses = {a.feats.get("Tense") for a in morph.analyze("ababillamos")}
    assert {"Pres", "Past"} <= tenses


def test_finite_rows_of_pronominal_tables(morph):
    assert morph.is_known("destoso")
    assert "resentir" in lemmas(morph, "resiente")


@pytest.mark.parametrize(
    "word, lemma",
    [
        ("resiente", "resentir"),
        ("quejarse", "quejar"),
        ("destoso", "destoser"),
        ("destoser", "destoser"),
    ],
)
def test_verbs_have_no_clitic_in_the_lemma(morph, word, lemma):
    assert {a.lemma for a in morph.analyze(word) if a.pos == "VERB"} == {lemma}


@pytest.mark.parametrize(
    "word, lemma, pos",
    [
        ("la", "el", "DET"),
        ("los", "el", "DET"),
        ("un", "uno", "DET"),
        ("una", "uno", "DET"),
        ("se", "él", "PRON"),
        ("me", "yo", "PRON"),
        ("te", "tú", "PRON"),
        ("usted", "tú", "PRON"),
        ("esto", "este", "PRON"),
        ("éste", "este", "PRON"),
        ("del", "de", "ADP"),
        ("al", "a", "ADP"),
        ("muy", "mucho", "ADV"),
        ("tan", "tanto", "ADV"),
        ("buena", "buen", "ADJ"),
        ("malos", "mal", "ADJ"),
        ("primer", "primero", "ADJ"),
        ("peor", "peor", "ADV"),
        ("pa", "para", "ADP"),
        ("pa'", "para", "ADP"),
        ("cuando", "cuando", "SCONJ"),
    ],
)
def test_lemmas_of_the_treebanks(morph, word, lemma, pos):
    assert (lemma, pos) in {(a.lemma, a.pos) for a in morph.analyze(word)}, word
    assert morph.analyze(word)[0].lemma == lemma, word


@pytest.mark.parametrize(
    "word, pos, feats",
    [
        ("el", "DET", {"Definite": "Def", "PronType": "Art"}),
        ("mi", "DET", {"Person": "1", "Poss": "Yes"}),
        ("no", "ADV", {"Polarity": "Neg"}),
        ("más", "ADV", {"Degree": "Cmp"}),
        ("dónde", "ADV", {"PronType": "Int"}),
        ("cómo", "PRON", {"PronType": "Int"}),
        ("alguno", "DET", {"PronType": "Ind"}),
        ("ninguno", "DET", {"PronType": "Neg"}),
        ("antepenúltimo", "ADJ", {"NumType": "Ord"}),
        ("decimotercer", "ADJ", {"NumType": "Ord"}),
        ("mejores", "ADJ", {"Degree": "Cmp", "Number": "Plur"}),
        ("primera", "ADJ", {"NumType": "Ord", "Gender": "Fem"}),
        ("máximo", "ADJ", {"Degree": "Sup"}),
        ("dos", "NUM", {"NumType": "Card", "Number": "Plur"}),
        ("treintaiuno", "NUM", {"NumType": "Card", "Number": "Plur"}),
        ("doscientas", "NUM", {"NumType": "Card", "Gender": "Fem"}),
    ],
)
def test_lexical_features(morph, word, pos, feats):
    assert any(a.pos == pos and feats.items() <= a.feats.items() for a in morph.analyze(word)), (
        word
    )


def test_clitics_have_their_case_apart(morph):
    cases = {a.feats.get("Case") for a in morph.analyze("se")}
    assert cases == {"Acc", "Dat", None}
    assert morph.analyze("le")[0].feats["Case"] == "Dat"


def test_auxiliaries_are_also_verbs(morph):
    for word, lemma in [("ha", "haber"), ("fue", "ser"), ("puede", "poder")]:
        pairs = {(a.lemma, a.pos) for a in morph.analyze(word)}
        assert {(lemma, "AUX"), (lemma, "VERB")} <= pairs, word
    assert "AUX" not in {a.pos for a in morph.analyze("come")}


def test_participles_are_also_adjectives(morph):
    analyses = {a.pos: a for a in morph.analyze("compradas") if a.pos in ("VERB", "ADJ")}
    assert analyses["VERB"].lemma == "comprar"
    assert analyses["VERB"].feats["Tense"] == "Past"
    assert analyses["ADJ"].lemma == "comprado"
    assert analyses["ADJ"].feats == {"Gender": "Fem", "Number": "Plur", "VerbForm": "Part"}
    adjectives = [a for a in morph.analyze("cansado") if a.pos == "ADJ"]
    assert [a.feats.get("VerbForm") for a in adjectives] == ["Part"]


@pytest.mark.parametrize(
    "word, gender, number",
    [
        ("grandísimo", "Masc", "Sing"),
        ("grandísima", "Fem", "Sing"),
        ("grandísimos", "Masc", "Plur"),
        ("grandísimas", "Fem", "Plur"),
    ],
)
def test_absolute_superlatives(morph, word, gender, number):
    adjective = next(a for a in morph.analyze(word) if a.pos == "ADJ")
    assert adjective.lemma == "grandísimo"
    assert adjective.feats == {"Degree": "Abs", "Gender": gender, "Number": number}


@pytest.mark.parametrize(
    "query, word",
    [
        ("fotografia", "fotografía"),
        ("autonoma", "autónoma"),
        ("catolicos", "católicos"),
        ("raices", "raíces"),
    ],
)
def test_a_lost_accent_finds_the_common_spelling(morph, query, word):
    analyses = morph.analyze(query)
    assert analyses[0].word == word, query
    assert {a.word for a in analyses} != {word}, query
    probs = [a.prob for a in analyses]
    assert probs == sorted(probs, reverse=True), query
    assert sum(probs) == pytest.approx(1, abs=1e-3), query


@pytest.mark.parametrize(
    "query, word",
    [
        ("pokemon", "pokémon"),
        ("habitues", "habitúes"),
    ],
)
def test_spellings_without_counts_keep_their_order(morph, query, word):
    analyses = morph.analyze(query)
    assert analyses[0].word == word, query
    assert len({a.prob for a in analyses}) == 1, query


def test_no_analysis_is_impossible(morph):
    assert all(a.prob > 0 for word in ["la", "sabe", "de", "que"] for a in morph.analyze(word))


def test_numerals_keep_their_gender(morph):
    assert any(a.feats.get("Gender") == "Fem" for a in morph.analyze("cincuentaiuna"))


def test_abbreviations_of_usted(morph):
    for word in ["ud", "uds", "vd", "vds"]:
        assert "tú" in lemmas(morph, word), word


def test_abbreviations(morph):
    # A word with a period, an acronym of the dictionary and one in capitals have `Abbr=Yes`
    for word in ["Sr.", "etc.", "EE.UU.", "ONU", "pág.", "fig.", "DNI"]:
        assert morph.analyze(word)[0].feats.get("Abbr") == "Yes", word
    assert all(a.feats.get("Abbr") == "Yes" for a in morph.analyze("Sr."))
    # Other words and guessed ones have none, though the guess follows an acronym, and an acronym
    # of the dictionary is one in capitals only
    for word in ["casa", "Madrid", "XXI", "zumbeábamos", "cognac", "Sao", "onu", "okey"]:
        assert all("Abbr" not in a.feats for a in morph.analyze(word)), word
    # In a sentence in capitals the capitals of a name are no sign of an acronym
    don = morph.analyze_sentence(["DON", "ARÍSTIDES", "BALAGUER", "."])[0][0]
    assert don.pos == "PROPN" and "Abbr" not in don.feats
    # An abbreviation whose last period went to the end of the sentence
    assert summary(morph, "etc")[0][:4] == ("etc.", "etc.", "ADV", {"Abbr": "Yes"})
    for token in ["EE.UU", "a.C"]:
        assert summary(morph, token) == [(token, token, "PROPN", {"Abbr": "Yes"}, "rule")], token


def test_abbreviations_of_the_table_of_well_known_ones(morph):
    for word, lemma in [
        ("Sres.", "señor"),
        ("Lcdo.", "licenciado"),
        ("Dña.", "doña"),
        ("Hna.", "hermana"),
        ("Prof.ª", "profesora"),
        ("aprox.", "aproximadamente"),
        ("excmo.", "excelentísimo"),
    ]:
        assert lemma in lemmas(morph, word), word


def test_abbreviations_with_an_ordinal_indicator_without_the_period(morph):
    # ... or with a degree sign for it
    for word, lemma in [("nº", "número"), ("n°", "número"), ("Mª", "María")]:
        analyses = morph.analyze(word)
        assert lemma in {a.lemma for a in analyses}, word
        assert all(a.feats.get("Abbr") == "Yes" for a in analyses), word


def test_acronyms_in_roman_letters_and_in_the_plural(morph):
    # An acronym in Roman letters is one if the dictionary has it as one (`CD`, but `MI`), the `s`
    # of a plural keeps it one; a title in capitals is none (`DON` of the stage directions), but
    # with a period it is one
    for word in ["CD", "ONGs", "CDs", "SR.", "DRA.", "LIC."]:
        assert all(a.feats.get("Abbr") == "Yes" for a in morph.analyze(word)), word
    for word in ["MI", "DON", "DOÑA"]:
        assert all("Abbr" not in a.feats for a in morph.analyze(word)), word
    # A symbol with a period is an abbreviation like a noun
    assert {a.pos for a in morph.analyze("kg.") if a.feats.get("Abbr") == "Yes"} >= {"SYM"}


def test_capitalized_abbreviation_of_a_word_without_the_period(morph):
    # A capitalized abbreviation is the noun of its word as a lowercase one, but not in capitals
    # and not of a word of the dictionary that is no noun
    assert "página" in lemmas(morph, "Pág.")
    assert "bro" not in lemmas(morph, "BROS.")
    words = ["Biblioteca", "Nacional", "Rusa", "(", "Gr.", "537", ")"]
    assert morph.analyze_sentence(words)[4][0].lemma == "Gr."


def test_abbreviations_that_gave_their_period_to_the_sentence(morph):
    def analysis(words, at):
        return morph.analyze_sentence(words.split())[at][0]

    # Only before punctuation, as the dictionary spells it and of two letters or more: `etc ,`,
    # but `de gro negro`, `clas` is no `clás.`, `con s ,` no `s.`
    hab = analysis("Tiene 300 hab .", 2)
    assert (hab.lemma, hab.feats.get("Abbr")) == ("habitante", "Yes")
    assert analysis("Libros , cuadernos , etc , todo .", 4).lemma == "etc."
    assert "Abbr" not in analysis("Se puso su vestido de gro negro .", 5).feats
    assert all(a.feats.get("Abbr") is None for a in morph.analyze("clas"))
    assert "Abbr" not in analysis("Yo tenía un facón con s , que era de plata .", 5).feats
    # ... and when its first analysis is one of the abbreviation (`Uds .`), not of another word:
    # `al mar .` is no `mar.` of `marzo`
    assert "Abbr" not in analysis("Se fue al mar .", 3).feats
    # A letter after an initial, with the analyses of its own if it has none with a period; a sign
    # is no letter
    assert analysis("Nació en el 44 a. C .", 5).feats == {"Abbr": "Yes"}
    assert analysis("Son las 5 p. m .", 4).feats.get("Abbr") == "Yes"
    assert analysis("— Váyase V. á ...", 3).lemma == "a"
    assert analysis("¿ No baila V. ?", 4).lemma == "?"
    # One that the dictionary has not, with periods inside, is a noun of the rules
    pm = analysis("Son las 8 p.m .", 3)
    assert (pm.pos, pm.feats) == ("NOUN", {"Abbr": "Yes"})


def test_names_have_no_features(morph):
    names = [a for a in morph.analyze("madrid") if a.pos == "PROPN"]
    assert names and all(a.feats == {} for a in names)


def test_closed_class_out_of_the_table_only_without_other_analyses(morph):
    assert "ADP" not in {a.pos for a in morph.analyze("hace")}
    assert "ADP" not in {a.pos for a in morph.analyze("debajo")}
    assert "ADP" in {a.pos for a in morph.analyze("apud")}


@pytest.mark.parametrize(
    "word, lemma, pos",
    [
        ("casa", "casa", "NOUN"),
        ("la", "el", "DET"),
        ("ha", "haber", "AUX"),
        ("sobre", "sobre", "ADP"),
        ("sólo", "sólo", "ADV"),
    ],
)
def test_the_most_probable_analysis_is_first(morph, word, lemma, pos):
    first = morph.analyze(word)[0]
    assert (first.lemma, first.pos) == (lemma, pos)


def test_most_common_features_are_first(morph):
    assert morph.analyze("come")[0].feats["Mood"] == "Ind"


def test_probabilities(morph):
    for word in ["casa", "la", "que", "como", "fue", "publico", "se", "sí", "madrina", "Doble"]:
        probs = [a.prob for a in morph.analyze(word)]
        assert probs == sorted(probs, reverse=True), word
        # The shares are stored in millionths, but the sum is 1
        assert sum(probs) == pytest.approx(1, abs=1e-12), word
    assert morph.analyze("camión")[0].prob == 1
    # No treebank has this word: its analyses are equal and still ordered
    probs = {round(a.prob, 6) for a in morph.analyze("ababillamos")}
    assert len(probs) == 1


def test_table_of_closed_classes():
    rows = (ROOT / "data" / "closed-classes.tsv").read_text(encoding="utf-8").splitlines()
    assert rows == sorted(set(rows))
    for row in rows:
        lemma, pos, form, feats = row.split("\t")
        assert lemma == lemma.lower(), row
        assert form == form.lower(), row
        assert pos in {"ADJ", "ADP", "ADV", "CCONJ", "DET", "NUM", "PRON", "SCONJ"}, row
        names = [] if feats == "_" else [feat.split("=")[0] for feat in feats.split("|")]
        assert names == sorted(names, key=str.lower), row


def test_canonical_rows_are_the_word_itself(morph):
    # An address of an entry is no word of the dictionary: a rule gives it
    assert [a.source for a in morph.analyze("www.rae.es")] == ["rule"]
    assert not morph.is_known("www.rae.es")
    assert not morph.is_known("tdhle")


@pytest.mark.parametrize("word", ["", " ", "qzxw", "­", "a b", "\x00", "\ud83d", "1 00"])
def test_every_token_has_an_analysis(morph, word):
    (analysis,) = morph.analyze(word)
    seen = {"\ud83d": "\ufffd"}.get(word, word)
    assert (analysis.word, analysis.lemma, analysis.pos, analysis.source) == (
        seen,
        seen,
        "X",
        "rule",
    )
    assert (dict(analysis.feats), analysis.prob, analysis.words) == ({}, 1.0, (seen,))
    assert (analysis.forms(), analysis.inflect()) == ([analysis], seen)
    assert pickle.loads(pickle.dumps(analysis)) == analysis
    assert morph.lemmatize([word]) == [seen]
    assert not morph.is_known(word)


def test_an_analysis_of_a_token_that_nothing_analyzes(morph):
    # The lemma is in lower case, the word is without invisible characters and has its marks joined
    analysis = morph.analyze("A\u0301B\u200b C")[0]
    assert (analysis.word, analysis.lemma, analysis.pos) == ("ÁB C", "áb c", "X")
    sentence = morph.analyze_sentence(["", "la", "qzxw", "casa"])
    assert [(a.pos, a.prob) for analyses in sentence[::2] for a in analyses] == [("X", 1.0)] * 2


@pytest.mark.parametrize("word", ["dr", "mts"])
def test_an_abbreviation_without_its_period_inside_a_sentence(morph, word):
    sentence = morph.analyze_sentence(["Vino", "el", word, "García", "ayer"])
    assert sentence[2] == morph.analyze(word)
    assert (sentence[2][0].word, sentence[2][0].pos) == (f"{word}.", "NOUN")


def test_is_known(morph):
    assert morph.is_known("Camión")
    assert morph.is_known("camion")
    assert not morph.is_known("qzxw")


def test_analyze_many(morph):
    result = morph.analyze_many(["camiones", "qzxw", "hablo"])
    assert [analysis.lemma for analysis in result[0]] == ["camión"]
    assert [analysis.pos for analysis in result[1]] == ["X"]
    assert result[2] == morph.analyze("hablo")
    assert morph.analyze_many([]) == []
    assert [len(analyses) for analyses in morph.analyze_many(iter(["hablo"]))] == [
        len(morph.analyze("hablo"))
    ]
    assert len(morph.analyze_many(["hablo"] * 20_000)) == 20_000


def test_analyze_sentence(morph):
    sentence = morph.analyze_sentence(["Ella", "la", "vio", "ayer", "."])
    assert len(sentence) == 5
    # The same analyses as analyze, in the order of the model, with its probabilities
    for word, analyses in zip(["Ella", "la", "vio", "ayer", "."], sentence, strict=True):
        assert {(a.lemma, a.pos, tuple(a.feats.items())) for a in analyses} == {
            (a.lemma, a.pos, tuple(a.feats.items())) for a in morph.analyze(word)
        }
        assert abs(sum(analysis.prob for analysis in analyses) - 1) < 1e-6
        assert [analysis.prob for analysis in analyses] == sorted(
            (analysis.prob for analysis in analyses), reverse=True
        )
    # The article and the pronoun by the context
    assert sentence[1][0].pos == "PRON"
    assert morph.analyze_sentence(["la", "casa"])[0][0].pos == "DET"
    # Without neighbors a token is analyzed as analyze; a sentence of none is empty
    assert morph.analyze_sentence(["la"]) == [morph.analyze("la")]
    assert morph.analyze_sentence([]) == []
    assert morph.analyze_sentence(iter(["la", "casa"])) == morph.analyze_sentence(["la", "casa"])
    # Multiword tokens are analyzed by the token
    first = morph.analyze_sentence(["Dámelo", "ya"])[0][0]
    assert (first.pos, first.words) == ("VERB", ("da", "me", "lo"))
    # A long sentence goes by parts of 256 tokens, and only its first part starts it: the part
    # after a piece read without the GIL is analyzed as the same part inside the first piece
    long = morph.analyze_sentence(["la", "casa", "es", "grande"] * 3000)
    assert len(long) == 12_000

    def probabilities(part):
        return [[(analysis.pos, analysis.prob) for analysis in analyses] for analyses in part]

    assert probabilities(long[8192:8448]) == probabilities(long[4096:4352])
    assert probabilities(long[:256]) != probabilities(long[4096:4352])


@pytest.mark.parametrize(
    ("words", "at", "expected"),
    [
        # An article before a finite verb is the clitic, after a preposition it stays an article
        ("No la descubras .", 1, ("él", "PRON")),
        ("Viene de la luthiere .", 2, ("el", "DET")),
        # A noun after a verb of a bare infinitive is the infinitive, after another verb a noun
        ("Parecía pesar sobre él .", 1, ("pesar", "VERB")),
        ("Perdió poder en el partido .", 1, ("poder", "NOUN")),
        # `pesar` of "a pesar de" is the infinitive, the noun stays elsewhere
        ("A pesar de todo , vino .", 1, ("pesar", "VERB")),
        ("Lo hizo á pesar del frío .", 3, ("pesar", "VERB")),
        ("Con gran pesar lo digo .", 2, ("pesar", "NOUN")),
        # ... and so is `decir` of "es decir"
        ("Es decir , no lo sé .", 1, ("decir", "VERB")),
        # A form of ser and ir is ir after a reflexive clitic or with it, before the goal of a and
        # before a gerund, and ser before a predicate, a prepositional phrase or an hour
        ("Los pájaros se fueron .", 3, ("ir", "VERB")),
        ("Se fue muy lejos .", 1, ("ir", "VERB")),
        ("Fuime a casa .", 0, ("ir", "VERB")),
        ("Fueme imposible venir .", 0, ("ser", "AUX")),
        ("Fue a casa .", 0, ("ir", "VERB")),
        ("Fueron al cine .", 0, ("ir", "VERB")),
        ("El conflicto fue escalando .", 2, ("ir", "VERB")),
        ("Me fue muy difícil .", 1, ("ser", "AUX")),
        ("Me fue concedido .", 1, ("ser", "AUX")),
        ("Fue a partir de 1990 .", 0, ("ser", "AUX")),
        ("Fue a finales del siglo XIX .", 0, ("ser", "AUX")),
        ("Fue a las cinco .", 0, ("ser", "AUX")),
        ("Fue a ella a quien vi .", 0, ("ser", "AUX")),
        ("Aquello fue al principio difícil .", 1, ("ser", "AUX")),
        ("Fue a la vez maestro y amigo .", 0, ("ser", "AUX")),
        # An older spelling is read as the word it stands for, and á as the preposition
        ("Ese fué el hombre .", 1, ("ser", "AUX")),
        ("Fué el duque .", 0, ("ser", "AUX")),
        ("No podia venir .", 1, ("poder", "AUX")),
        ("Así fueron á visitar al santo .", 1, ("ir", "VERB")),
        ("Angel , ven .", 0, ("Angel", "PROPN")),
        # A finite form with an enclitic opens a sentence, a name stays elsewhere
        ("Volviose la señora .", 0, ("volver", "VERB")),
        ("La casa de Vila .", 3, ("Vila", "PROPN")),
        # A verb with clitics opening a sentence is no name, unless a finite verb follows, also past
        # `no` and clitics; inside a sentence a word without the accent its clitics need is a name,
        # and an accent on a capital letter is one
        ("Dime , ¿ no te parece ?", 0, ("decir", "VERB")),
        ("Mandela dijo algo .", 0, ("Mandela", "PROPN")),
        ("Lucila se había puesto el vestido de seda .", 0, ("Lucila", "PROPN")),
        ("Ponte no quiso ser menos .", 0, ("Ponte", "PROPN")),
        ("Trabajó en Mirandola , Módena .", 2, ("Mirandola", "PROPN")),
        ("Le dijo : Échale la culpa a él .", 3, ("echar", "VERB")),
        # A reflexive clitic that agrees with the form takes ir before `de`, a dative does not;
        # `al` before an infinitive and the adverb `fuera` have no goal
        ("Se fue de casa .", 1, ("ir", "VERB")),
        ("Me fue de gran ayuda .", 1, ("ser", "AUX")),
        ("Su satisfacción fue al ver a su hijo .", 2, ("ser", "AUX")),
        ("Echó fuera a los intrusos .", 1, ("fuera", "ADV")),
        # A noun after the subject `yo` is the verb of the first person, a noun without one stays
        ("Yo bebo agua .", 1, ("beber", "VERB")),
        ("Yo canto bien .", 1, ("cantar", "VERB")),
        ("Yo casa no tengo .", 1, ("casa", "NOUN")),
        # A name after `no` and a noun after `tú` or `yo` that follows a verb stay
        ("Ganó Madrid y no Lima .", 4, ("Lima", "PROPN")),
        ("¿ Has visto tú cosa igual ?", 4, ("cosa", "NOUN")),
        ("Era yo canto y risa .", 2, ("canto", "NOUN")),
        # The frequent verb before an infinitive may be an auxiliary, and no form of `tú` follows
        # `se`
        ("No pudimos hablar más .", 1, ("poder", "AUX")),
        ("Quise olvidarla y no pude .", 4, ("poder", "VERB")),
        ("Ella se viste de negro .", 2, ("vestir", "VERB")),
        # No clitic goes before a word whose finite forms are imperatives
        ("¡ Viva la libertá !", 2, ("el", "DET")),
        # The adverb `solo` of the spelling of 2010, and `ex` before a noun
        ("No solo eso , sino más .", 1, ("solo", "ADV")),
        ("El ex presidente habló ayer .", 1, ("ex", "ADJ")),
        # A word after a clitic, the negation or tú is a verb, of the frequent one of its form;
        # after a preposition no makes a noun negative
        ("¿ Te figuras lo que dijo ?", 2, ("figurar", "VERB")),
        ("No comas , que es tarde .", 1, ("comer", "VERB")),
        ("No temas , descuida .", 1, ("temer", "VERB")),
        ("Adonde tú vayas , voy .", 2, ("ir", "VERB")),
        ("Se acerca a él .", 1, ("acercar", "VERB")),
        ("Es el punto de no retorno .", 5, ("retorno", "NOUN")),
        # A plural noun after a clitic `la`, `lo`, `le` or `les` is a verb of `tú`, also after a
        # determiner
        ("No me la quites .", 2, ("él", "PRON")),
        ("No me la quites .", 3, ("quitar", "VERB")),
        ("¿ Me lo preguntas ?", 3, ("preguntar", "VERB")),
        ("Le faltas tú .", 1, ("faltar", "VERB")),
        ("¿ Por qué lo preguntas ?", 4, ("preguntar", "VERB")),
        ("Ya ves que no .", 1, ("ver", "VERB")),
        # An imperative opening a sentence is no name; a name and a noun stay
        ("Indique si desea factura .", 0, ("indicar", "VERB")),
        ("Defensa quiere tropas .", 0, ("Defensa", "PROPN")),
        # A verb of `tú` after an opening question or exclamation mark is no name
        ("¿ Quieres más ?", 1, ("querer", "VERB")),
        ("¡ Eres un ingrato !", 1, ("ser", "AUX")),
        ("¿ Crees que vendrá ?", 1, ("creer", "VERB")),
        ("¿ Luis , vienes ?", 1, ("Luis", "PROPN")),
        ("Sangre de Abel .", 0, ("sangre", "NOUN")),
        # A word of the dictionary that is mostly a verb with clitics is one, not the interjection
        # or a name
        ("¡ Cállate !", 1, ("callar", "VERB")),
        ("— Vete , y déjame .", 1, ("ir", "VERB")),
        # A rare verb does not take the place of a frequent one with the same form, a frequent
        # one stays
        ("Aunque vengan tarde .", 1, ("venir", "VERB")),
        ("Se misturaban trementina y diaquilón .", 1, ("misturar", "VERB")),
        ("Ojalá venga pronto .", 1, ("venir", "VERB")),
        ("La fuerza crea leyes nuevas .", 2, ("crear", "VERB")),
        # After a clitic the frequent verb in a form of the same kind: no participle of `ver`;
        # elsewhere a participle of the frequent one
        ("Yo me visto rápido .", 2, ("vestir", "VERB")),
        ("Te vistas como quieras .", 1, ("vestir", "VERB")),
        ("Y desde que rota cayó la venda , lo supo .", 3, ("romper", "VERB")),
        # `poder` and `deber` are auxiliaries before an infinitive, `querer` and `saber` full verbs
        # but for a non-finite form before one
        ("¿ Quieres un café ?", 1, ("querer", "VERB")),
        ("Debo dinero a mi hermano .", 0, ("deber", "VERB")),
        ("Puede que llueva .", 0, ("poder", "VERB")),
        ("¿ Cómo podrán los ciudadanos creer eso ?", 2, ("poder", "AUX")),
        ("Pero no puedo llevalos .", 2, ("poder", "AUX")),
        # A rule that looks ahead sees the words after it as the rules chose them
        ("Una cosa debo decir , y es que no .", 2, ("deber", "AUX")),
        # In a sentence in capitals a word of the dictionary is no name by its capitals
        ("EL MINISTRO HABLÓ CON EL PRESIDENTE .", 1, ("ministro", "NOUN")),
        ("LA ONU HABLÓ .", 1, ("ONU", "PROPN")),
        ("LA ONU Y LA OTAN .", 4, ("OTAN", "PROPN")),
        ("JUPPÉ SUBIÓ EL IVA EN UN PUNTO .", 3, ("IVA", "PROPN")),
        ("EL PIB CRECIÓ .", 1, ("PIB", "PROPN")),
        ("LA 2ª GUERRA MUNDIAL TERMINA .", 4, ("terminar", "VERB")),
        # A title before a name is its noun with the full lemma, an initial stays a name
        ("El Sr. García habló .", 1, ("señor", "NOUN")),
        ("La Dra. López habló .", 1, ("doctora", "NOUN")),
        ("¿ Cómo está Ud. ?", 3, ("tú", "PRON")),
        ("Habló con P. Pérez .", 2, ("P.", "PROPN")),
        ("Llegó D.ª María .", 1, ("doña", "NOUN")),
        ("El Sr. D. Adolfo llegó .", 1, ("señor", "NOUN")),
        ("Fr. Luis de León escribió .", 0, ("fray", "NOUN")),
        ("El Excmo. Sr. Presidente llegó .", 2, ("señor", "NOUN")),
        ("EL SR. GARCÍA LLEGÓ AYER .", 1, ("señor", "NOUN")),
        # ... and so is a title without a name, in the plural, out of Wiktionary, with an ordinal
        # indicator without the period and lowercase
        ("El Sr. de Santorcaz llegó .", 1, ("señor", "NOUN")),
        ("Los Sres. Pérez llegaron .", 1, ("señor", "NOUN")),
        ("Habló el Lic. Pérez .", 2, ("licenciado", "NOUN")),
        ("Llegó Dª María .", 1, ("doña", "NOUN")),
        ("Vino el sr. de la casa .", 2, ("señor", "NOUN")),
        # `V.` is `usted`, but an initial after an initial; `Uds` before the period of the sentence
        # is `Uds.`
        ("Bese V. Md. la mano .", 1, ("tú", "PRON")),
        ("estas letras : E. T. E. L. S. N. V. D. D. R. Por las cuales letras", 9, ("V.", "PROPN")),
        ("Lo dijeron Uds .", 2, ("tú", "PRON")),
        # ... but no abbreviation of a word that is no title
        ("Sugiere el Ing. Germán González .", 2, ("Ing.", "PROPN")),
        ("Ver Cap. II .", 1, ("Cap.", "PROPN")),
        ("J. D. Salinger escribió .", 1, ("D.", "PROPN")),
        # A participle after `haber` but `hay`, a verb after `lo` and after `la` before a masculine
        # noun
        ("Nadie sabe cuánto habrá costado .", 4, ("costar", "VERB")),
        ("Nadie sabe cuánto habrá costado .", 3, ("haber", "AUX")),
        ("Hay partido hoy .", 1, ("partido", "NOUN")),
        ("Yo la amo .", 2, ("amar", "VERB")),
        ("Te lo juro y lo mato .", 5, ("matar", "VERB")),
        # `que` of the consequence after `tan` and `tanto`, not after `tan solo`; `basta` alone
        ("Tan cierto es eso , que ahí tienes la prueba .", 5, ("que", "SCONJ")),
        ("Llegó con tanta premura , que nadie lo vio .", 5, ("que", "SCONJ")),
        ("Marcha con tan sólo cinco países , que formarían una unión .", 7, ("que", "PRON")),
        ("¡ Basta !", 1, ("bastar", "VERB")),
        ("¡ Basta ya !", 1, ("bastar", "VERB")),
        # A word the counts read as a finite verb is the verb out of a noun phrase, and so is the
        # verb `qué` asks the object of
        ("Pero escucha lo que te digo .", 1, ("escuchar", "VERB")),
        ("Cierro los ojos .", 0, ("cerrar", "VERB")),
        ("La cosa anda mal .", 2, ("andar", "VERB")),
        ("Lo peor de todo era que nadie sabía .", 4, ("ser", "AUX")),
        ("¿ Qué buscas aquí ?", 1, ("qué", "PRON")),
        ("¿ Qué buscas aquí ?", 2, ("buscar", "VERB")),
        ("La escucha duró horas .", 1, ("escucha", "NOUN")),
        ("Tenían más gana de pacer .", 2, ("gana", "NOUN")),
        ("Como muestra de buena voluntad , firmó .", 1, ("muestra", "NOUN")),
        ("¡ Ay , qué apunte eres !", 4, ("apunte", "NOUN")),
        ("Vinos , pasas , caldos y frutos .", 2, ("pasa", "NOUN")),
        # A noun after a noun of the other gender is the verb of that subject
        ("Mi vecino ladra .", 1, ("vecino", "NOUN")),
        ("Mi vecino ladra .", 2, ("ladrar", "VERB")),
        ("El perro de mi vecino ladra toda la noche .", 5, ("ladrar", "VERB")),
        ("Corre en la categoría reina de los 500cc .", 4, ("reina", "NOUN")),
        # A verb after a verb and `y`, after `mientras` and `quien`, after two clitics and after an
        # article it cannot follow
        ("El fantasma atormenta y angustia .", 4, ("angustiar", "VERB")),
        ("Mientras paseo al perro , pienso .", 1, ("pasear", "VERB")),
        ("Según se la mira , es bonita .", 2, ("él", "PRON")),
        ("Según se la mira , es bonita .", 3, ("mirar", "VERB")),
        ("Yo las pienso .", 2, ("pensar", "VERB")),
        ("Personalmente recomiendo los reservas de 2002 .", 3, ("reserva", "NOUN")),
        # The guards of these rules on sentences of prose that each of them alone holds
        ("La mayor parte .", 2, ("parte", "NOUN")),
        ("De buena gana lo habría declinado .", 2, ("gana", "NOUN")),
        ("Antes de salir le dió pienso .", 5, ("pienso", "NOUN")),
        ("¿ Tienes tú dinamita ?", 3, ("dinamita", "NOUN")),
        ("El alcalde , al oir la palabra regalo , abrió unos ojos .", 7, ("regalo", "NOUN")),
        ("Ahora echo de ver que cada dia se ven en el mundo cosas nuevas .", 1, ("echar", "VERB")),
        (
            "Que sombra y duelo encuentres bajo la viña en donde nace el vino del Diablo .",
            3,
            ("duelo", "NOUN"),
        ),
        (
            "Con cinco valientes pongo fuego a todos los abarrotes de gachupines .",
            3,
            ("poner", "VERB"),
        ),
        (
            "Sea como quiera , el caso es que la influencia barbacanesca anda maltrecha y mermada .",
            11,
            ("andar", "VERB"),
        ),
        (
            "No habiendo usted de reunir , pues , honra y provecho , querrá uno u otro .",
            8,
            ("honra", "NOUN"),
        ),
        ("Y basta y sobra .", 3, ("sobrar", "VERB")),
        ("Quita , quita , tú no sabes .", 2, ("quitar", "VERB")),
        ("¡ Qué susto !", 1, ("qué", "DET")),
        ("¡ Qué susto !", 2, ("susto", "NOUN")),
        ("Pues no me la quito .", 3, ("él", "PRON")),
        ("Pues no me la quito .", 4, ("quitar", "VERB")),
        ("Te los entrego a ti .", 2, ("entregar", "VERB")),
        ("Los miro como un medio de insinuación .", 1, ("mirar", "VERB")),
        ("Y así las uso contigo .", 3, ("usar", "VERB")),
        ("Vas á perder las colores .", 4, ("color", "NOUN")),
        ("Crecía el estrépito , engrosaban las haces .", 6, ("haz", "NOUN")),
        # A word opening a sentence that the counts read as a verb or a diminutive is no name, unless
        # a capitalized word, a finite verb or a name of the dictionary says it is one
        ("( Aplauden . )", 1, ("aplaudir", "VERB")),
        ("Escucha , idiota ...", 0, ("escuchar", "VERB")),
        ("Di , ¿ qué quieres ?", 0, ("decir", "VERB")),
        ("Mire V. que es un secreto .", 0, ("mirar", "VERB")),
        ("-- Papaíto , te desconozco : estás hecho un calaverón .", 1, ("papaíto", "NOUN")),
        ("Pere Esteve ocupa la secretaria general de CDC .", 0, ("Pere", "PROPN")),
        ("Minia reflexionó antes de contestar :", 0, ("Minia", "PROPN")),
        (
            "Clarita oculta la cara entre las manos y llora , llora de vergüenza ; no sabe bien por qué llora .",
            0,
            ("Clarita", "PROPN"),
        ),
        ("El Haya .", 1, ("Haya", "PROPN")),
        ("Presto : ocultaos .", 0, ("presto", "ADV")),
        (
            "— Apuesto — manifestó Gloria con pena , — á que D. Silvestre no da ninguna pieza á Caifás .",
            1,
            ("apostar", "VERB"),
        ),
        ("PRINCIPE .", 0, ("PRINCIPE", "PROPN")),
        ("Conchita .", 0, ("Conchita", "PROPN")),
        # A heading with a Roman numeral of one letter is in capitals, and a word the treebanks have
        # only as a name stays one there
        ("CAPÍTULO I", 0, ("capítulo", "NOUN")),
        ("LA PÉRGOLA .", 1, ("PÉRGOLA", "PROPN")),
        ("LA OTAN .", 1, ("OTAN", "PROPN")),
        ("LLEGADA DE DESAIX Á MARENGO .", 3, ("a", "ADP")),
        (
            "Anoche compartía yo su pena , mientras papá , que en las situaciones más graves , callaba .",
            7,
            ("papá", "NOUN"),
        ),
        ("Su broche , llamado rastra , estaba formado por un disco .", 4, ("rastra", "NOUN")),
        ("« Esta noche baile » , repetían las personas de grave aspecto .", 3, ("baile", "NOUN")),
        (
            "Tengo la cabeza como si me hubieran sacado los sesos , poniéndome en su lugar miga de pan .",
            15,
            ("miga", "NOUN"),
        ),
        (
            'Y a Dios rogando y con el mazo dando , y que más valía un " toma " que dos " te daré " .',
            16,
            ("toma", "NOUN"),
        ),
        (
            "¡ Anarquismo , no ! , sino panarquismo ; no aquello de ni Dios ni amo , sino todos dioses .",
            15,
            ("amo", "NOUN"),
        ),
        (
            "-- Tendríais sarbitos -- interrumpió el viejo , siempre tan guapo -- ; en la limonada hasen falta sarbitos ...",
            17,
            ("falta", "NOUN"),
        ),
        (
            "El partido aplazado de la Liga de División de Honor de fútbol sala Playas Castellón-Caja San Fernando se disputará el martes .",
            12,
            ("sala", "NOUN"),
        ),
        (
            "Todas las ratonas australianas son denominadas en inglés fairy - wrens ( chochines hada ) aunque no están relacionadas con el verdadero chochín .",
            13,
            ("hada", "NOUN"),
        ),
    ],
)
def test_constraints_of_the_context(morph, words, at, expected):
    analysis = morph.analyze_sentence(words.split())[at][0]
    assert (analysis.lemma, analysis.pos) == expected


def test_verb_after_a_clitic_is_no_imperative_and_a_participle_no_finite_verb(morph):
    # `se las mira` is the indicative, `cabeza rota` no verb at all
    mira = morph.analyze_sentence(
        ["Si", "bien", "se", "las", "mira", ",", "son", "niñerías", "."]
    )[4][0]
    assert (mira.lemma, mira.feats["Mood"]) == ("mirar", "Ind")
    assert (
        morph.analyze_sentence(["Ahora", "arreglaremos", "esa", "cabeza", "rota", "."])[4][0].pos
        != "VERB"
    )


@pytest.mark.parametrize(
    ("words", "at", "case"),
    [
        # An accusative without another object, a dative with one, after `se` and with a verb of
        # the kind of `gustar`; `te` before a verb of another person is no reflexive
        ("Me miró .", 0, "Acc"),
        ("Te quiero mucho .", 0, "Acc"),
        ("Me dio el libro .", 0, "Dat"),
        ("Me lo dijo .", 0, "Dat"),
        ("Se nos complicó todo .", 1, "Dat"),
        ("Me parece bien .", 0, "Dat"),
        # A pronoun of the nominative after the verb is its subject, `lo que` an object
        ("¿ Me entiende usted ?", 1, "Acc"),
        ("Yo te agradezco mucho lo que haces .", 1, "Dat"),
        # The clitic of an infinitive climbs to the verb before it
        ("Te quiero ayudar .", 0, "Acc"),
        ("Te vengo a buscar .", 0, "Acc"),
        ("Te quiero decir algo .", 0, "Dat"),
        ("Te habrá dicho el coronel mi respuesta .", 0, "Dat"),
        # ... past a subject after the auxiliary; a pronoun of a preposition is no object
        ("Te estaba yo preparando la ropa .", 0, "Dat"),
        ("¿ Me quieres tú engañar ?", 1, "Acc"),
        ("¿ Qué nos va usted a dar ?", 2, "Dat"),
        ("¿ Me vas tú a engañar ?", 1, "Acc"),
        ("Te llevo conmigo .", 0, "Acc"),
        # An infinitive after a verb of perception is no object: the clitic is its subject
        ("Te vi salir .", 0, "Acc"),
    ],
)
def test_case_of_clitics_by_the_verb(morph, words, at, case):
    analysis = morph.analyze_sentence(words.split())[at][0]
    assert analysis.feats.get("Case") == case
    assert "Reflex" not in analysis.feats


def test_an_opening_imperative_replaces_an_indicative_of_its_form(morph):
    # ... before a comma or `!`, while a subjunctive stays
    for words, mood in [
        ("Escucha , Inés .", "Imp"),
        ("Canta !", "Imp"),
        ("Mire , no sé nada .", "Sub"),
    ]:
        assert morph.analyze_sentence(words.split())[0][0].feats["Mood"] == mood, words


def test_a_clitic_that_agrees_with_its_finite_verb_is_reflexive(morph):
    for words, at, case in [
        ("Nos lo merecemos .", 0, "Dat"),
        ("Te vas a Auvernia .", 0, "Acc"),
        ("Te digo que te sientes .", 3, "Acc"),
        # A form of `ser` is one of `irse`
        ("Te fuiste ayer .", 0, "Acc"),
        ("Os fuisteis sin decir nada .", 0, "Acc"),
    ]:
        feats = morph.analyze_sentence(words.split())[at][0].feats
        assert (feats.get("Case"), feats.get("Reflex")) == (case, "Yes"), words
    assert (
        morph.analyze_sentence(["Me", "fue", "muy", "difícil", "."])[0][0].feats["Case"] == "Dat"
    )


def test_se_before_a_clitic_of_the_third_person_is_the_dative(morph):
    # ... reflexive as in the treebanks, but not before a verb of the first or the second person
    for words, reflex in [
        ("Se lo di .", None),
        ("Se lo expliqué ayer .", None),
        ("Se lo dio su madre .", "Yes"),
    ]:
        feats = morph.analyze_sentence(words.split())[0][0].feats
        assert (feats.get("Case"), feats.get("Reflex")) == ("Dat", reflex), words


def test_acronym_of_the_dictionary_in_capitals_keeps_abbr(morph):
    iva = morph.analyze_sentence(["JUPPÉ", "SUBIÓ", "EL", "IVA", "EN", "UN", "PUNTO", "."])[3][0]
    assert (iva.pos, iva.feats) == ("PROPN", {"Abbr": "Yes"})


def test_no_verb_after_la_of_a_noun_in_the_singular_or_lo_after_a_preposition(morph):
    # `la botones` is a bellhop, `lo` after a preposition is the article
    for words, at in [
        ("La botones llegó tarde .", 1),
        ("Habló de lo cortas que eran las noches .", 3),
    ]:
        assert morph.analyze_sentence(words.split())[at][0].pos != "VERB"


def test_constraint_keeps_the_probabilities_of_the_model(morph):
    # The chosen analysis goes first, the probabilities stay those of the model
    words = ["No", "la", "descubras", "."]
    found = morph.analyze_sentence(words)[1]
    assert found[0].pos == "PRON"
    assert found[0].prob < max(analysis.prob for analysis in found)
    assert abs(sum(analysis.prob for analysis in found) - 1) < 1e-6


def test_old_spellings_and_imperatives_with_se(morph):
    # An old spelling of a verb keeps no table of its own: fuimos is no form of fuir
    assert {analysis.lemma for analysis in morph.analyze("fuimos")} == {"ir", "ser"}
    # The imperative of dar with se written without an accent
    dese, dense = morph.analyze("dese")[0], morph.analyze("dense")[0]
    assert (dese.lemma, dese.words) == ("dar", ("dé", "se"))
    assert (dense.lemma, dense.words) == ("dar", ("den", "se"))


@pytest.mark.parametrize(
    ("token", "lemma", "feats"),
    [
        ("trujo", "traer", {"Person": "3", "Tense": "Past"}),
        ("vido", "ver", {"Person": "3", "Tense": "Past"}),
        ("habemos", "haber", {"Number": "Plur", "Person": "1", "Tense": "Pres"}),
        ("quisiéredes", "querer", {"Number": "Plur", "Person": "2", "Tense": "Fut"}),
    ],
)
def test_old_forms_of_verbs(morph, token, lemma, feats):
    analysis = morph.analyze(token)[0]
    assert (analysis.lemma, analysis.word, analysis.source) == (lemma, token, "dictionary")
    assert feats.items() <= analysis.feats.items()


@pytest.mark.parametrize(
    ("token", "lemma", "pos"),
    [
        # A word and a form that only the Spanish edition of Wiktionary has
        ("erisipela", "erisipela", "NOUN"),
        ("difterias", "difteria", "NOUN"),
        ("bacía", "bacía", "NOUN"),
        # A plural is no verb with clitics if its lemma is none: not fresa + les
        ("fresales", "fresal", "NOUN"),
        # A noun with the spelling of a form of a verb that the treebanks have not
        ("cabriolas", "cabriola", "NOUN"),
        # A plural of an infinitive as a noun, which is no form of its verb
        ("valeres", "valer", "NOUN"),
        # A form of a verb of the treebanks that only the Spanish edition has
        ("andaste", "andar", "VERB"),
    ],
)
def test_words_of_the_extra_source(morph, token, lemma, pos):
    analysis = morph.analyze(token)[0]
    assert (analysis.lemma, analysis.pos, analysis.source) == (lemma, pos, "dictionary")
    assert morph.is_known(token)


def test_extra_source_takes_the_grammar_of_its_entries(morph):
    # The gender of an entry of a form, the person of the imperative of usted
    assert morph.analyze("acidimetrías")[0].feats == {"Gender": "Fem", "Number": "Plur"}
    imperatives = [a for a in morph.analyze("abniegue") if a.feats.get("Mood") == "Imp"]
    assert imperatives and all(a.feats["Person"] == "3" for a in imperatives)
    # A definition is no spelling of a word: "Variante de la papa, de menor tamaño"
    assert {a.lemma for a in morph.analyze("papín")} == {"papín"}
    # An old form gives old forms
    assert verb(morph, "haigamos").inflect(Person="3") == "haigan"
    # A participle needs its verb, a new lexeme its lemma
    assert not morph.is_known("abachado")
    assert not morph.is_known("acodamientos")
    # A noun of both genders with a feminine form of its own is masculine; the genders of a sense
    # of an adjective tell its use as a noun
    assert {a.feats["Gender"] for a in morph.analyze("limosnadores")} == {"Masc"}
    assert morph.analyze("aceráceo")[0].feats == {"Gender": "Masc", "Number": "Sing"}
    # A verb that the English edition has as a spelling of another one gets no forms of its own
    assert not morph.is_known("gubernaba")
    assert not morph.is_known("absentaba")
    # A noun with the spelling of a form of a verb is none beside a verb that the treebanks have,
    # and an interjection or a new form of a word of the English edition with it is none at all
    assert all(a.lemma != "cree" for a in morph.analyze("crees"))
    assert all(a.pos != "INTJ" for a in morph.analyze("pido"))
    assert all(a.lemma != "adivino" for a in morph.analyze("devino"))
    # Nor is a noun with the spelling of a word that is no verb or of a verb without its accent
    assert {a.lemma for a in morph.analyze("efectos")} == {"efecto"}
    assert morph.analyze_sentence(["Juan", "abrio", "la", "puerta", "."])[1][0].lemma == "abrir"


def test_own_word_is_no_word_of_the_extra_source():
    # The plural of the sample comes from the extra source, the own word is still no name
    own = Analyzer(words={"tripela": "difteria"})
    assert own.analyze("Tripelas")[0].pos == "NOUN"


@pytest.mark.parametrize(
    ("token", "lemma", "pos", "source"),
    [
        # A colloquial spelling of a word of the main source and a verb with clitics go first
        ("juera", "fuera", "ADV", "dictionary"),
        ("abrázala", "abrazar", "VERB", "clitics"),
        ("ABRÁZALA", "abrazar", "VERB", "clitics"),
        # With a capital letter a word of only the extra source is mostly a name
        ("Navas", "Navas", "PROPN", "rule"),
        ("NAVAS", "NAVAS", "PROPN", "rule"),
        # A word that the treebanks have only as a name is no word of the extra source
        ("ciu", "ciu", "NOUN", "guess"),
        # A monosyllabic imperative with clitics is that verb: `da` + `les`, no noun `dal`
        ("dales", "dar", "VERB", "clitics"),
        ("dame", "dar", "VERB", "clitics"),
        # A Roman numeral stays a numeral
        ("XIX", "XIX", "NUM", "rule"),
    ],
)
def test_extra_source_gives_way(morph, token, lemma, pos, source):
    analysis = morph.analyze(token)[0]
    assert (analysis.lemma, analysis.pos, analysis.source) == (lemma, pos, source)


def test_old_forms_of_verbs_are_variants(morph):
    # An old form follows the standard paradigm and gives old forms; a main form and a form of vos
    # never give them
    words = [form.word for form in verb(morph, "traer").forms()]
    assert words.index("trujo") > words.index("traigan")
    assert verb(morph, "trajeron").inflect(Number="Sing") == "trajo"
    assert verb(morph, "trujo").inflect(Number="Plur") == "trujeron"
    assert verb(morph, "podés").inflect(Number="Plur") == "podéis"
    assert verb(morph, "sabés").inflect(Person="1") == "sé"
    # A form that only differs in accents is found under them: fué is fue
    assert morph.analyze("fué")[0].word == "fue"


def test_own_verb_takes_no_old_forms_of_its_sample():
    own = Analyzer(words={"chuntraer": "traer"})
    assert own.analyze("chuntrajo")[0].lemma == "chuntraer"
    assert own.analyze("chuntraés")[0].lemma == "chuntraer"
    assert own.analyze("chuntrujo")[0].source == "guess"


def test_frequent_verb_of_a_form_goes_first(morph):
    # vengo is a form of venir and of the rare vengar
    assert morph.analyze("vengo")[0].lemma == "venir"


def test_model_as_trained(morph):
    # Sentences of AnCora dev with the probabilities of the quantized model of the training: the
    # analyzer computes the input of the model and its layers as the training does. The model does
    # not see lemmas, so another lemma in the dictionary needs no new model
    sentences: dict[int, dict[int, tuple[str, list]]] = {}
    for line in (ROOT / "data" / "es-context-check.tsv").read_text(encoding="utf-8").splitlines():
        sentence, token, form, *fields = line.split("\t")
        found = sentences.setdefault(int(sentence), {}).setdefault(int(token), (form, []))[1]
        if fields:
            pos, _, feats, words, source, prob = fields
            found.append(((pos, feats, int(words), source), float(prob)))
    assert len(sentences) >= 20
    for tokens in sentences.values():
        forms = [form for form, _ in tokens.values()]
        analyses = morph.analyze_sentence(forms)
        for (form, expected), found in zip(tokens.values(), analyses, strict=True):
            if not expected:
                # The model does not see the analysis of a token that nothing analyzes
                assert [(a.pos, a.source) for a in found] == [("X", "rule")], form
                continue
            # The model does not read `Abbr`
            tags = [
                "|".join(f"{k}={v}" for k, v in sorted(a.feats.items()) if k != "Abbr") or "_"
                for a in found
            ]
            given = sorted(
                ((a.pos, tag, len(a.words), a.source), a.prob)
                for a, tag in zip(found, tags, strict=True)
            )
            assert [key for key, _ in given] == [key for key, _ in sorted(expected)], form
            for (_, prob), (_, wanted) in zip(given, sorted(expected), strict=True):
                assert abs(prob - wanted) < 1e-4, form


def test_lemmatize(morph):
    assert morph.lemmatize(["CAMIONES", "Qzxw", "qzxw", "10.000"]) == [
        "camión",
        "Qzxw",
        "qzxw",
        "10000",
    ]
    assert morph.lemmatize(iter(["hablo"])) == ["hablar"]
    assert morph.lemmatize([]) == []
    words = morph.lemmatize(["hablo"] * 20_000)
    assert len(words) == 20_000
    # Equal lemmas are one object
    assert words[0] is words[-1]


@pytest.mark.parametrize("words", ["casa", b"casa", bytearray(b"casa"), 7, None])
@pytest.mark.parametrize("method", ["analyze_many", "lemmatize", "analyze_sentence"])
def test_collections_of_words(morph, method, words):
    with pytest.raises(TypeError, match="collection of words"):
        getattr(morph, method)(words)


@pytest.mark.parametrize("method", ["analyze_many", "lemmatize", "analyze_sentence"])
def test_words_must_be_strings(morph, method):
    with pytest.raises(TypeError, match="item 1 is int"):
        getattr(morph, method)(["casa", 7])

    # Words are read in chunks: the number counts from the start of the input
    def words():
        yield from ["casa"] * 10_000
        yield 7

    with pytest.raises(TypeError, match="item 10000 is int"):
        getattr(morph, method)(words())


@pytest.mark.parametrize("method", ["analyze_many", "lemmatize", "analyze_sentence"])
def test_an_ended_input_is_not_asked_again(morph, method):
    class Words:
        calls = 0

        def __iter__(self):
            return self

        def __next__(self):
            self.calls += 1
            if self.calls > 3:
                raise StopIteration
            return "casa"

    words = Words()
    assert len(getattr(morph, method)(words)) == 3
    assert words.calls == 4


def test_pickled_analyses_keep_their_tables(morph):
    analysis = morph.analyze("zumbeábamos")[0]
    forms = analysis.forms()
    assert all(pickle.loads(pickle.dumps(form)).forms() == forms for form in forms)
    # A pickle without the table, or with the table of another dictionary, finds it on first use
    state = analysis.__reduce__()[1]
    other = state[8] ^ (1 << 32)
    for restored in [state[:8], (*state[:8], other)]:
        assert esmorph._esmorph._analysis(*restored).forms() == forms


def test_analyses_are_not_tracked_by_the_garbage_collector(morph):
    analyses = [
        *morph.analyze("casa"),
        *morph.analyze_many(["gatos"])[0],
        *morph.analyze("gatos")[0].forms(),
        pickle.loads(pickle.dumps(morph.analyze("casa")[0])),
    ]
    assert not any(gc.is_tracked(analysis) for analysis in analyses)
    # Nor are the lists of analyze_many, which hold only analyses
    result = morph.analyze_many(["gatos", "qzxw"])
    assert gc.is_tracked(result) and not any(gc.is_tracked(analyses) for analyses in result)


@pytest.mark.parametrize("word", [7, None, b"casa", ["casa"]])
@pytest.mark.parametrize("method", ["analyze", "is_known"])
def test_a_word_must_be_a_string(morph, method, word):
    with pytest.raises(TypeError, match="A word must be a string"):
        getattr(morph, method)(word)


def test_surrogates(morph):
    # A lone surrogate is U+FFFD
    assert morph.analyze("casa\udc80") == morph.analyze("casa\ufffd")
    assert morph.lemmatize(["casa\udc80", "CA\udcffSA"]) == ["casa\ufffd", "ca\ufffdsa"]


def test_analysis_is_immutable(morph):
    analysis = morph.analyze("camión")[0]
    with pytest.raises(AttributeError):
        analysis.lemma = "x"
    # The features of an analysis are a copy
    analysis.feats["Gender"] = "Fem"
    assert analysis.feats["Gender"] == "Masc"


def test_analysis_equality_and_hash(morph):
    first, second = morph.analyze("camión")[0], morph.analyze("camión")[0]
    assert first == second
    assert hash(first) == hash(second)
    assert first != morph.analyze("camiones")[0]
    assert first != "camión"
    assert len({first, second}) == 1


def test_analysis_repr(morph):
    assert repr(morph.analyze("camión")[0]) == (
        "Analysis(word='camión', lemma='camión', pos='NOUN', "
        "feats={'Gender': 'Masc', 'Number': 'Sing'}, prob=1.0, words=('camión',), "
        "source='dictionary')"
    )
    # Six significant digits, so a tiny probability is not zero
    tiny = esmorph._esmorph._analysis("a", "a", "NOUN", "", 1.234567e-7, [], "rule")
    assert "prob=1.23457e-07," in repr(tiny)


def test_analysis_pickle_and_copy(morph):
    analysis = morph.analyze("hablamos")[0]
    for clone in [
        pickle.loads(pickle.dumps(analysis)),
        copy.copy(analysis),
        copy.deepcopy(analysis),
    ]:
        assert clone == analysis
        assert clone.feats == analysis.feats
        assert clone.pos == analysis.pos


def test_analysis_cannot_be_made_with_an_unknown_source():
    with pytest.raises(ValueError, match="Unknown source"):
        esmorph._esmorph._analysis("a", "a", "NOUN", "", 1.0, [], "other")


def test_analyzer_pickle(morph, tmp_path):
    clone = pickle.loads(pickle.dumps(morph))
    assert clone.path == morph.path
    assert clone.analyze("camión") == morph.analyze("camión")
    path = tmp_path / "es.dict"
    path.write_bytes(morph.path.read_bytes())
    explicit = pickle.loads(pickle.dumps(Analyzer(path)))
    assert explicit.path == path


def test_analyzer_repr_and_path(morph, tmp_path):
    assert morph.path.name == "es.dict"
    assert repr(morph) == f"Analyzer(path={str(morph.path)!r})"
    path = tmp_path / "es.dict"
    path.write_bytes(morph.path.read_bytes())
    assert Analyzer(str(path)).path == path
    assert Analyzer(path).is_known("camión")


def test_dictionary_description(morph):
    info = morph.dictionary_info
    assert set(info) == {
        "source",
        "snapshot",
        "sha256",
        "snapshots",
        "license",
        "ud_release",
        "treebanks",
        "context",
        "paradigms",
        "word_forms",
        "checksum",
    }
    assert info["source"] == "Wiktionary"
    assert info["ud_release"] == "r2.19"
    assert info["treebanks"] == {
        "UD_Spanish-AnCora": "CC BY 4.0",
        "UD_Spanish-GSD": "CC BY-SA 4.0",
    }
    assert info["context"] == {"ud_release": "r2.19", "treebanks": info["treebanks"]}
    # The paradigm model learned from the words of the dictionary of these snapshots
    assert info["paradigms"]["snapshots"] == info["snapshots"]
    assert info["paradigms"]["words"] > 300_000
    # ... and the tags of the unknown words of the training parts of the treebanks
    assert set(info["paradigms"]["treebanks"]) == {
        "es_ancora-ud-train.conllu",
        "es_gsd-ud-train.conllu",
    }
    assert all(len(digest) == 64 for digest in info["paradigms"]["treebanks"].values())
    assert info["license"] == "CC BY-SA 4.0"
    assert info["snapshot"].endswith(".jsonl.xz") and len(info["sha256"]) == 64
    # The English edition and the Spanish one
    assert len(info["snapshots"]) == 2 and info["snapshots"][info["snapshot"]] == info["sha256"]
    assert info["word_forms"] > 600_000 and 0 <= info["checksum"] < 2**32
    # A new dictionary every time
    info["source"] = "x"
    assert morph.dictionary_info["source"] == "Wiktionary"


def test_dictionary_description_of_another_builder(morph, tmp_path):
    # The description is the first section of the file, after the header with the checksum
    data = morph.path.read_bytes()
    size = int.from_bytes(data[16:24], "little")
    rest = data[24 + (size + 7) // 8 * 8 :]

    def described(meta: bytes) -> Analyzer:
        body = len(meta).to_bytes(8, "little") + meta + b"\0" * (-len(meta) % 8) + rest
        path = tmp_path / f"{zlib.crc32(meta)}.dict"
        path.write_bytes(data[:12] + zlib.crc32(body).to_bytes(4, "little") + body)
        return Analyzer(path)

    meta = b'{"source": 1, "license": ["a"], "sha256": "x", "snapshots": {"a": 1}, "counts": {"release": 2, "treebanks": {"a": 1}}, "context": [], "paradigms": {"words": true, "snapshots": {"a": 1}, "treebanks": {"a": 1}}}'
    info = described(meta).dictionary_info
    assert set(info) == {"sha256", "context", "paradigms", "word_forms", "checksum"}
    assert info["context"] == {} and info["paradigms"] == {}
    keys = {"context", "paradigms", "word_forms", "checksum"}
    assert set(described(b"not json").dictionary_info) == keys


def without_model(data: bytes, section: int = 15) -> bytes:
    """A dictionary file with an empty section of a model: the context model is the 16th, the
    paradigm model the 15th"""
    at = 16
    for _ in range(section):
        at += 8 + (int.from_bytes(data[at : at + 8], "little") + 7) // 8 * 8
    after = at + 8 + (int.from_bytes(data[at : at + 8], "little") + 7) // 8 * 8
    body = data[16:at] + bytes(8) + data[after:]
    return data[:12] + zlib.crc32(body).to_bytes(4, "little") + body


def test_dictionary_without_model(morph, tmp_path):
    path = tmp_path / "es.dict"
    path.write_bytes(without_model(morph.path.read_bytes()))
    plain = Analyzer(path, verify=True)
    assert "context" not in plain.dictionary_info
    assert plain.analyze("la") == morph.analyze("la")
    for words in (["la", "casa"], []):
        with pytest.raises(ValueError, match="no context model"):
            plain.analyze_sentence(words)


def test_dictionary_without_paradigm_model(morph, tmp_path):
    path = tmp_path / "es.dict"
    path.write_bytes(without_model(morph.path.read_bytes(), 14))
    plain = Analyzer(path, verify=True)
    assert "paradigms" not in plain.dictionary_info
    # Unknown words are guessed by the forms of the longest ending
    assert plain.analyze("zumbeábamos")[0].lemma == "zumbear"
    assert plain.analyze("casa") == morph.analyze("casa")


def test_dictionary_paths(morph, tmp_path, monkeypatch):
    path = tmp_path / "es.dict"
    path.write_bytes(morph.path.read_bytes())
    monkeypatch.chdir(tmp_path)
    # A relative path is kept absolute, so pickle restores the analyzer from any directory
    relative = Analyzer("es.dict")
    assert relative.path == Path.cwd() / "es.dict"
    analysis = relative.analyze("gatos")[0]
    monkeypatch.chdir(ROOT)
    assert pickle.loads(pickle.dumps(relative)).path == relative.path
    assert pickle.loads(pickle.dumps(analysis)).inflect(Number="Sing") == "gato"
    with pytest.raises(ValueError, match="NUL"):
        Analyzer("es\0.dict")
    if hasattr(os, "mkfifo"):
        os.mkfifo(tmp_path / "pipe")
        with pytest.raises(OSError, match="not a file") as error:
            Analyzer(tmp_path / "pipe")
        assert (error.value.errno, error.value.filename) == (errno.EINVAL, str(tmp_path / "pipe"))


def test_load_errors(morph, tmp_path):
    with pytest.raises(FileNotFoundError) as error:
        Analyzer(tmp_path / "none.dict")
    assert error.value.errno == errno.ENOENT
    assert error.value.filename == str(tmp_path / "none.dict")
    # Opening a directory is `IsADirectoryError` on POSIX and `PermissionError` on Windows
    with pytest.raises((IsADirectoryError, PermissionError), match="is a directory"):
        Analyzer(tmp_path)
    not_dictionary = tmp_path / "text.dict"
    not_dictionary.write_text("not a dictionary, long enough to have a header")
    with pytest.raises(ValueError, match="signature"):
        Analyzer(not_dictionary)
    damaged = tmp_path / "damaged.dict"
    data = bytearray(morph.path.read_bytes())
    data[len(data) // 2] ^= 0x10
    damaged.write_bytes(data)
    with pytest.raises(ValueError, match="checksum"):
        Analyzer(damaged)
    empty = tmp_path / "empty.dict"
    empty.write_bytes(b"")
    with pytest.raises(ValueError, match="signature"):
        Analyzer(empty)


def crafted(data: bytes, at: int, flip: int) -> bytes:
    """The dictionary with a byte of its automaton of word forms changed and the checksum anew"""
    # Sections after the header of 16 bytes: a length of 8 bytes, the data, alignment to 8
    start = 16
    for _ in range(8):
        length = int.from_bytes(data[start : start + 8], "little")
        start = (start + 8 + length + 7) // 8 * 8
    length = int.from_bytes(data[start : start + 8], "little")
    damaged = bytearray(data)
    damaged[start + 8 + length - at] ^= flip
    damaged[12:16] = zlib.crc32(bytes(damaged[16:])).to_bytes(4, "little")
    return bytes(damaged)


def test_verify(morph, tmp_path):
    assert Analyzer(verify=True).analyze("gatos")[0].lemma == "gato"
    # A crafted automaton with a right checksum loads; verify rejects it
    data = morph.path.read_bytes()
    for at, flip in itertools.product(range(22, 80), (0x08, 0x10, 0x40)):
        path = tmp_path / f"crafted-{at}-{flip}.dict"
        path.write_bytes(crafted(data, at, flip))
        try:
            Analyzer(path)
        except ValueError:
            continue
        with contextlib.suppress(ValueError):
            Analyzer(path, verify=True)
            continue
        break
    else:
        pytest.fail("no crafted dictionary that loads and fails verify")
    with pytest.raises(ValueError, match="the automaton of word forms is damaged"):
        Analyzer(path, verify=True)
    with pytest.raises(TypeError):
        Analyzer(morph.path, True)
    # Pickle keeps the check: an analyzer or an analysis of a verified dictionary is restored with
    # it, so a file replaced by a crafted one is rejected, even if the process has it unverified
    good = tmp_path / "good.dict"
    good.write_bytes(data)
    verified = Analyzer(good, verify=True)
    assert verified.__reduce__()[1] == (str(good), True)
    assert pickle.loads(pickle.dumps(verified)) is verified
    analysis = verified.analyze("gatos")[0]
    state = analysis.__reduce__()[1]
    assert state[-1] is True
    with pytest.raises(ValueError, match="the automaton of word forms is damaged"):
        esmorph._esmorph._analyzer(path, True)
    assert esmorph._esmorph._analyzer(path).path == path
    # An analyzer verified after its analyses were pickled pickles them verified
    later = tmp_path / "later.dict"
    later.write_bytes(data)
    unverified = esmorph._esmorph._analyzer(later)
    unverified.analyze("gatos")[0].__reduce__()
    assert esmorph._esmorph._analyzer(later, True) is unverified
    saved = unverified.analyze("gatos")[0].__reduce__()[1][7]
    assert saved.__reduce__()[1] == (str(later), True)
    for restore in (
        lambda: esmorph._esmorph._analyzer(path, True),
        lambda: esmorph._esmorph._analysis(*state[:7], path, None, True),
    ):
        with pytest.raises(ValueError, match="the automaton of word forms is damaged"):
            restore()
    # The rejected file is closed: Windows deletes no open file
    path.unlink()


def test_threads(morph):
    expected = morph.analyze_many(["hablamos", "camiones", "qzxw"] * 1000)
    results = []

    def work():
        results.append(morph.analyze_many(["hablamos", "camiones", "qzxw"] * 1000))

    threads = [threading.Thread(target=work) for _ in range(8)]
    for thread in threads:
        thread.start()
    for thread in threads:
        thread.join()
    assert len(results) == 8
    assert all(result == expected for result in results)


def test_first_calls_from_threads(morph, tmp_path):
    # Threads that need the models at once share one build of each
    analyzer = Analyzer(shutil.copy(morph.path, tmp_path))
    results = []
    barrier = threading.Barrier(8)

    def work():
        barrier.wait()
        results.append(
            (
                [a[0].pos for a in analyzer.analyze_sentence(["Yo", "canto", "."])],
                analyzer.analyze("zumbeábamos")[0].lemma,
            )
        )

    threads = [threading.Thread(target=work) for _ in range(8)]
    for thread in threads:
        thread.start()
    for thread in threads:
        thread.join()
    assert results == [(["PRON", "VERB", "PUNCT"], "zumbear")] * 8


def tag_strings(analysis):
    return analysis.__reduce__()[1][2:4]


def share_tags(first, second):
    """Whether two analyzers have one dictionary: its analyses are pickled with the same strings"""
    pos, feats = tag_strings(first.analyze("gatos")[0])
    other_pos, other_feats = tag_strings(second.analyze("gatos")[0])
    return pos is other_pos and feats is other_feats


def test_analyzers_share_the_dictionary_of_a_file(morph, tmp_path):
    assert share_tags(morph, Analyzer())
    assert share_tags(morph, Analyzer(words={"tiktokear": "bloguear"}))
    assert share_tags(morph, Analyzer(morph.path.parent / ".." / "data" / morph.path.name))
    path = Path(shutil.copy(morph.path, tmp_path))
    own = Analyzer(path)
    assert not share_tags(morph, own)
    # The last dictionary stays without analyzers
    analysis = own.analyze("gatos")[0]
    pos, feats = tag_strings(analysis)
    del own, analysis
    again = tag_strings(Analyzer(path).analyze("gatos")[0])
    assert again[0] is pos and again[1] is feats
    # Threads that make analyzers at once get one dictionary
    path = Path(shutil.copy(morph.path, tmp_path / "threads.dict"))
    barrier = threading.Barrier(8)

    def make(_):
        barrier.wait()
        return Analyzer(path)

    with ThreadPoolExecutor(8) as pool:
        first, *rest = pool.map(make, range(8))
    assert all(share_tags(first, analyzer) for analyzer in rest)


@pytest.mark.skipif(sys.platform == "win32", reason="Windows replaces no open file")
def test_a_replaced_file_is_loaded_anew(morph, tmp_path):
    path = Path(shutil.copy(morph.path, tmp_path))
    old = Analyzer(path)
    stat = path.stat()
    new = tmp_path / "new.dict"
    new.write_bytes(bytes(stat.st_size))
    os.utime(new, ns=(stat.st_atime_ns, stat.st_mtime_ns))
    new.replace(path)
    with pytest.raises(ValueError, match="signature"):
        Analyzer(path)
    assert old.lemmatize(["gatos"]) == ["gato"]


@pytest.mark.skipif(os.name == "nt", reason="Windows writes no open file")
def test_a_file_written_again_is_loaded_anew(morph, tmp_path):
    # The last dictionary stays loaded without analyzers, but the file is not that one any more
    path = Path(shutil.copy(morph.path, tmp_path))
    assert Analyzer(path).is_known("gatos")
    path.write_bytes(bytes(path.stat().st_size))
    os.utime(path, (0, 0))
    with pytest.raises(ValueError, match="signature"):
        Analyzer(path)


def test_a_copy_of_an_analyzer_is_the_analyzer(morph):
    assert copy.copy(morph) is morph
    assert copy.deepcopy([morph])[0] is morph


def rounds(least):
    """Numbers of the rounds of a test with forks: `least` of them or, without the GIL, two seconds,
    as only a few forks of a hundred then meet a busy lock"""
    free_threaded = bool(sysconfig.get_config_var("Py_GIL_DISABLED"))
    end = time.monotonic() + (2 if free_threaded else 0)
    for number in itertools.count():
        if number >= least and time.monotonic() > end:
            break
        yield number


@pytest.fixture
def short_turns():
    """Threads take turns often, so a fork falls on any place where a thread lets others run"""
    interval = sys.getswitchinterval()
    sys.setswitchinterval(1e-4)
    yield
    sys.setswitchinterval(interval)


def fork(check):
    """The process of a fork that exits with 0 if `check` returns a true value"""
    if (pid := os.fork()) == 0:
        try:
            os._exit(0 if check() else 1)
        finally:
            os._exit(2)
    return pid


def exit_codes(pids):
    """The exit codes of forked processes, None for a process that hangs"""
    deadline = time.monotonic() + 30
    codes = []
    for pid in pids:
        while (status := os.waitpid(pid, os.WNOHANG))[0] == 0 and time.monotonic() < deadline:
            time.sleep(0.001)
        if status[0] == 0:
            os.kill(pid, 9)
            os.waitpid(pid, 0)
        codes.append(os.waitstatus_to_exitcode(status[1]) if status[0] else None)
    return codes


@pytest.mark.skipif(not hasattr(os, "fork"), reason="no fork")
@pytest.mark.filterwarnings("ignore::DeprecationWarning")
def test_fork_while_building_the_models(morph, tmp_path):
    # A process forked while another thread builds the models of an analyzer builds them itself
    # with that analyzer: a busy cell would leave it waiting for a thread it has not
    path = shutil.copy(morph.path, tmp_path)
    stop = threading.Event()
    ready = threading.Event()
    shared = []

    def build():
        for number in itertools.count():
            if stop.is_set():
                break
            # A file of another time is another file: its models are built anew
            os.utime(path, (number, number))
            analyzer = Analyzer(path)
            shared[:] = [analyzer]
            ready.set()
            analyzer.analyze_sentence(["Yo", "canto"])
            analyzer.analyze("zumbeábamos")

    def check():
        analyzer = shared[0]
        return (
            len(analyzer.analyze_sentence(["Yo", "canto"])) == 2
            and analyzer.analyze("zumbeábamos")[0].lemma == "zumbear"
        )

    thread = threading.Thread(target=build)
    thread.start()
    ready.wait()
    try:
        for _ in range(20):
            time.sleep(0.013)
            assert exit_codes([fork(check)]) == [0]
    finally:
        stop.set()
        thread.join()


@pytest.mark.skipif(not hasattr(os, "fork"), reason="no fork")
@pytest.mark.filterwarnings("ignore::DeprecationWarning")
@pytest.mark.parametrize("words", [None, {"tiktokear": "bloguear"}])
@pytest.mark.parametrize("pickled", [False, True])
def test_fork_while_threads_take_an_analyzer(morph, tmp_path, words, pickled):
    # A process forked while other threads take an analyzer does not wait for their locks
    path = shutil.copy(morph.path, tmp_path)
    analyzer = Analyzer(path, words=words)
    data = pickle.dumps(analyzer)
    stop = threading.Event()

    def take():
        return pickle.loads(data) if pickled else Analyzer(path, words=words)

    def work():
        while not stop.is_set():
            take()

    threads = [threading.Thread(target=work) for _ in range(8)]
    for thread in threads:
        thread.start()
    try:
        for _ in rounds(10):
            assert exit_codes([fork(lambda: take().path == analyzer.path)]) == [0]
    finally:
        stop.set()
        for thread in threads:
            thread.join()


@pytest.mark.skipif(not hasattr(os, "fork"), reason="no fork")
@pytest.mark.filterwarnings("ignore::DeprecationWarning")
@pytest.mark.parametrize("words", [None, {"tiktokear": "bloguear"}])
@pytest.mark.usefixtures("short_turns")
def test_fork_while_a_thread_pickles_for_the_first_time(morph, tmp_path, words):
    # What pickle keeps in an analyzer and in its dictionary is made once
    path = shutil.copy(morph.path, tmp_path)
    shared = []

    def save(analyzer):
        return pickle.dumps(analyzer.analyze("gatos")[0]) + pickle.dumps(analyzer)

    def work():
        analyzer = Analyzer(path, words=words)
        shared[:] = [analyzer]
        return save(analyzer)

    for number in rounds(20):
        # A file of another time is another dictionary
        os.utime(path, (number, number))
        shared.clear()
        thread = threading.Thread(target=work)
        thread.start()
        children = []
        while thread.is_alive():
            children.append(fork(lambda: all(map(save, shared)) and work()))
        assert set(exit_codes(children)) <= {0}


FORK_AT_FIRST_USE = """
import os, pathlib, pickle, sys, threading, time  # pathlib: a first import itself locks
import anyseg, esmorph

data = sys.stdin.buffer.read()
path = os.path.join(os.path.dirname(esmorph.__file__), "data", "es.dict")
# Unpickling makes the first analyzer of the process
analyzer = None if sys.argv[1] == "unpickle" else esmorph.Analyzer(path)
documents = [anyseg.Segmenter("es").segment("Juan come pan.") for _ in range(51)]

def unpickle():
    assert pickle.loads(data).lemma == "gato"

def annotate():
    analyzer.annotate(documents.pop())

def save():
    assert str(pickle.loads(pickle.dumps(analyzer)).path) == path

work = globals()[sys.argv[1]]
sys.setswitchinterval(1e-6)
thread = threading.Thread(target=work)
thread.start()
children = []
while thread.is_alive() and len(children) < 50:
    pid = os.fork()
    if pid == 0:
        work()
        os._exit(0)
    children.append(pid)
failed = 0
deadline = time.monotonic() + 10
while children and time.monotonic() < deadline:
    for child in children[:]:
        pid, status = os.waitpid(child, os.WNOHANG)
        if pid:
            children.remove(child)
            failed += status != 0
    time.sleep(0.001)
for pid in children:
    os.kill(pid, 9)
sys.exit(f"{len(children)} hang, {failed} fail" if children or failed else 0)
"""


@pytest.mark.skipif(not hasattr(os, "fork"), reason="no fork")
@pytest.mark.parametrize("work", ["unpickle", "annotate", "save"])
def test_fork_while_a_thread_works_for_the_first_time(morph, work):
    # What is made once in a process is made in a new process each time
    data = pickle.dumps(morph.analyze("gatos")[0])
    command = [sys.executable, "-W", "ignore", "-c", FORK_AT_FIRST_USE, work]
    for _ in range(5):
        subprocess.run(command, input=data, check=True)


def test_dictionary_covers_common_words(morph):
    words = [
        "el",
        "gobierno",
        "ha",
        "dicho",
        "que",
        "los",
        "ciudadanos",
        "pueden",
        "votar",
        "en",
        "las",
        "elecciones",
        "de",
        "este",
        "año",
        "porque",
        "la",
        "ley",
        "no",
        "lo",
        "prohíbe",
        "y",
        "nadie",
        "sabe",
        "cuándo",
        "terminará",
        "todo",
        "esto",
    ]
    assert [word for word in words if not morph.is_known(word)] == []


def verb(morph, word):
    return next(analysis for analysis in morph.analyze(word) if analysis.pos == "VERB")


def test_forms_of_a_lexeme(morph):
    gato = morph.analyze("gatos")[0]
    forms = gato.forms()
    assert [form.word for form in forms] == ["gato", "gata", "gatos", "gatas"]
    assert all(form.lemma == "gato" and form.pos == "NOUN" for form in forms)
    assert all(form.prob == 1.0 and form.source == "dictionary" for form in forms)
    assert forms[3].feats == {"Gender": "Fem", "Number": "Plur"}
    # An analysis equals its form: the probability takes no part in the comparison
    assert gato in forms
    assert [form.word for form in morph.analyze("bonitas")[0].forms()] == [
        "bonito",
        "bonita",
        "bonitos",
        "bonitas",
    ]


def test_forms_of_a_verb_go_in_the_order_of_the_paradigm(morph):
    forms = verb(morph, "hablamos").forms()
    words = [form.word for form in forms]
    assert words[:8] == [
        "hablar",
        "hablando",
        "hablado",
        "hablada",
        "hablados",
        "habladas",
        "hablo",
        "hablas",
    ]
    # The variants follow the main paradigm: the forms of vos and old spellings
    main = forms[: words.index("fablar")]
    order = {"Inf": 0, "Ger": 1, "Part": 2, "Fin": 3}
    places = [order[form.feats["VerbForm"]] for form in main]
    assert places == sorted(places)
    moods = [form.feats["Mood"] for form in main if "Mood" in form.feats]
    assert moods.index("Sub") > moods.index("Cnd") > moods.index("Ind")
    assert moods[-1] == "Imp"
    present = [
        form.word
        for form in main
        if form.feats.get("Tense") == "Pres" and form.feats.get("Mood") == "Ind"
    ]
    assert present == ["hablo", "hablas", "habla", "hablamos", "habláis", "hablan"]
    assert {"fablar", "hablás", "hablá"} <= set(words[len(main) :])


def test_inflect_keeps_the_other_features(morph):
    assert morph.analyze("gata")[0].inflect(Number="Plur") == "gatas"
    assert morph.analyze("bonita")[0].inflect(Gender="Masc") == "bonito"
    assert morph.analyze("el")[0].inflect(Gender="Fem", Number="Plur") == "las"
    hablamos = next(a for a in morph.analyze("hablamos") if a.feats.get("Tense") == "Pres")
    assert hablamos.inflect(Number="Sing") == "hablo"
    assert hablamos.inflect(Mood="Sub") == "hablemos"
    assert hablamos.inflect() == "hablamos"
    # An adjective of both genders agrees with a noun of either
    assert morph.analyze("grande")[0].inflect(Gender="Fem", Number="Plur") == "grandes"
    assert morph.analyze("nacional")[0].inflect(Gender="Masc") == "nacional"


def test_inflect_from_the_infinitive(morph):
    hablar = verb(morph, "hablar")
    assert hablar.inflect(Tense="Past", Person="3", Number="Plur") == "hablaron"
    assert hablar.inflect(Tense="Past") == "hablé"
    assert hablar.inflect(Mood="Sub", Tense="Pres", Person="1", Number="Plur") == "hablemos"
    assert hablar.inflect(Mood="Imp") == "habla"
    assert hablar.inflect(VerbForm="Ger") == "hablando"
    assert hablar.inflect(VerbForm="Part", Gender="Fem", Number="Plur") == "habladas"


@pytest.mark.parametrize(
    ("word", "lemma", "feats", "form"),
    [
        ("es", "ser", {"Tense": "Past"}, "fue"),
        ("fue", "ir", {"Tense": "Imp"}, "iba"),
        ("puse", "poner", {"Tense": "Fut"}, "pondré"),
        ("tengo", "tener", {"Mood": "Sub"}, "tenga"),
        ("dijo", "decir", {"VerbForm": "Part"}, "dicho"),
        ("pienso", "pensar", {"Number": "Plur"}, "pensamos"),
        ("juego", "jugar", {"Mood": "Sub", "Person": "3"}, "juegue"),
        ("yo", "yo", {"Number": "Plur"}, "nosotros"),
        ("él", "él", {"Gender": "Fem"}, "ella"),
    ],
)
def test_inflect_irregular_words(morph, word, lemma, feats, form):
    analysis = next(a for a in morph.analyze(word) if a.lemma == lemma and a.pos != "AUX")
    assert analysis.inflect(**feats) == form


def test_inflect_gives_a_variant_only_for_a_variant(morph):
    assert verb(morph, "hablas").inflect(Mood="Imp") == "habla"
    assert verb(morph, "hablás").inflect(Mood="Imp") == "hablá"
    # Also for a verb whose variant changes the stem, as the vos forms of `seguir`
    sigas = verb(morph, "sigás")
    assert (sigas.inflect(Mood="Imp"), sigas.inflect(Mood="Ind")) == ("seguí", "seguís")
    assert morph.analyze("grandes")[0].inflect(Number="Sing") == "grande"
    # Of the two forms of the imperfect subjunctive the analysis keeps its own
    hablase = verb(morph, "hablase")
    assert hablase.inflect(Person="1", Number="Plur") == "hablásemos"
    assert verb(morph, "hablara").inflect(Person="1", Number="Plur") == "habláramos"


def test_a_verb_with_clitics_inflects_as_its_verb(morph):
    token = morph.analyze("dámelo")[0]
    assert token.forms()[0].word == "dar"
    assert all(form.words == (form.word,) for form in token.forms())
    assert token.inflect(Number="Plur") == "dad"


def test_forms_of_an_abbreviation_read_by_its_word_have_the_period(morph):
    page, of_word = morph.analyze("pág.")[:2]
    assert [(form.word, form.feats.get("Abbr")) for form in page.forms()] == [
        ("pág.", "Yes"),
        ("págs.", "Yes"),
    ]
    assert page.inflect(Number="Plur") == "págs."
    assert page.inflect(Abbr="Yes", Number="Plur") == "págs."
    # ... and so do the forms of such a form; a form with a period keeps it
    assert [form.word for form in page.forms()[1].forms()] == ["pág.", "págs."]
    month = morph.analyze("abril.")[0]
    assert [form.word for form in month.forms()] == ["abril.", "abriles.", "ab.", "abr."]
    # As a variant of a full word only the abbreviation has the period
    assert of_word.lemma == "página"
    assert [form.word for form in of_word.forms()] == ["página", "páginas", "p.", "pág."]
    assert of_word.inflect(Number="Plur") == "páginas"
    assert of_word.inflect() == "pág."


def test_inflect_errors(morph):
    gato = morph.analyze("gato")[0]
    with pytest.raises(esmorph.FormNotFoundError, match="'gato' has no form Tense=Past"):
        gato.inflect(Tense="Past")
    assert issubclass(esmorph.FormNotFoundError, LookupError)
    with pytest.raises(
        ValueError, match=r"Unknown value of the feature Number: Dual; .*Plur, Sing"
    ):
        gato.inflect(Number="Dual")
    with pytest.raises(ValueError, match=r"Unknown UD feature Animacy; .*Gender"):
        gato.inflect(Animacy="Anim")
    with pytest.raises(TypeError, match="Number must be a string, not int"):
        gato.inflect(Number=1)


def test_pickle_keeps_the_analyzer(morph):
    analyses = morph.analyze("gatos") + morph.analyze("hablamos")
    restored = pickle.loads(pickle.dumps(analyses))
    assert restored == analyses
    assert [form.word for form in restored[0].forms()][:2] == ["gato", "gata"]
    assert restored[-1].inflect(Number="Sing") == analyses[-1].inflect(Number="Sing")
    # Analyses unpickled one by one share the analyzer of the package
    singles = [pickle.loads(pickle.dumps(analysis)) for analysis in analyses]
    assert singles == analyses
    assert pickle.loads(pickle.dumps(morph)) is pickle.loads(pickle.dumps(Analyzer()))


def test_pickle_takes_the_analyzer_of_a_file(morph, tmp_path):
    path = tmp_path / "es.dict"
    path.write_bytes(morph.path.read_bytes())
    own = Analyzer(path)
    assert pickle.loads(pickle.dumps(own)) is own
    analysis = pickle.loads(pickle.dumps(own.analyze("gatos")[0]))
    assert analysis.inflect(Gender="Fem") == "gatas"
    # The path is a string: a path of pathlib of one system does not unpickle on another
    assert b"pathlib" not in pickle.dumps(own) + pickle.dumps(own.analyze("gatos"))
    # The analyses of a file that is gone come with the dictionary of the package
    gone = esmorph._esmorph._analysis(
        "gatos", "gato", "NOUN", "Gender=Masc|Number=Plur", 1.0, [], "dictionary", tmp_path / "x"
    )
    assert gone.inflect(Number="Sing") == "gato"
    with pytest.raises(FileNotFoundError):
        esmorph._esmorph._analyzer(tmp_path / "x")
    # A list keeps the analyzer once; a pickle with the path of the file, of an earlier version,
    # takes the analyzer of the file too
    analyses = own.analyze_many(["gatos", "hablamos", "casa"] * 100)
    data = pickle.dumps(analyses)
    assert data.count(path.parent.name.encode()) == 1
    # The analyses of a tag share its strings
    assert data.count(b"Gender=Masc|Number=Plur") == 1
    assert pickle.loads(data) == analyses
    older = esmorph._esmorph._analysis(
        "gatos", "gato", "NOUN", "Gender=Masc|Number=Plur", 1.0, [], "dictionary", str(path)
    )
    assert older.__reduce__()[1][7].__reduce__()[1] == (str(path), False)
    assert pickle.loads(pickle.dumps(older)) == older
    # Features of an earlier version in another order: the analysis has the tag of the dictionary
    ordinal = esmorph._esmorph._analysis(
        "2.ª", "2.º", "ADJ", "Gender=Fem|NumForm=Digit|NumType=Ord|Number=Sing", 1.0, [], "rule"
    )
    assert ordinal == morph.analyze("2.ª")[0]
    # Analyses of a file that is gone come with the dictionary of the package
    gone_path = tmp_path / "gone.dict"
    gone_path.write_bytes(morph.path.read_bytes())
    data = pickle.dumps(Analyzer(gone_path).analyze_many(["gatos", "hablamos"]))
    gc.collect()
    # The last dictionary keeps its file open, and Windows deletes no open file
    Analyzer()
    gone_path.unlink()
    restored = pickle.loads(data)
    assert restored[0][0].inflect(Number="Sing") == "gato"
    # And of a file of another version of the format, which no analyzer reads
    older_path = tmp_path / "older.dict"
    older_path.write_bytes(morph.path.read_bytes())
    data = pickle.dumps(Analyzer(older_path).analyze_many(["gatos"]))
    gc.collect()
    Analyzer()
    replaced = tmp_path / "replaced.dict"
    content = bytearray(morph.path.read_bytes())
    content[8:12] = (4).to_bytes(4, "little")
    replaced.write_bytes(content)
    replaced.replace(older_path)
    with pytest.raises(ValueError, match="format version 4"):
        Analyzer(older_path)
    restored = pickle.loads(data)[0][0]
    assert restored.__reduce__()[1][7].__reduce__()[1] == (None, False)
    assert restored.inflect(Number="Sing") == "gato"


THREADS = """
import pickle, sys, threading
from esmorph import Analyzer

def work(path):
    for _ in range(30):
        pickle.loads(pickle.dumps(Analyzer(path).analyze("gatos")))

threads = [threading.Thread(target=work, args=(path,)) for path in sys.argv[1:]]
for thread in threads:
    thread.start()
for thread in threads:
    thread.join()
"""


def test_pickle_from_threads(morph, tmp_path):
    # Analyzers of files pickled from several threads at once in a new interpreter, where the first
    # pickle of a path imports pathlib: no thread waits for another forever
    paths = []
    for number in range(4):
        paths.append(tmp_path / f"{number}.dict")
        paths[-1].write_bytes(morph.path.read_bytes())
    subprocess.run([sys.executable, "-c", THREADS, *map(str, paths)], check=True, timeout=60)


def test_an_analysis_of_another_dictionary_has_no_forms(morph):
    lost = esmorph._esmorph._analysis("gatox", "gato", "NOUN", "", 1.0, [], "dictionary")
    assert lost.forms() == []
    with pytest.raises(esmorph.FormNotFoundError):
        lost.inflect(Number="Plur")
    # Without an analyzer the dictionary of the package is taken
    found = esmorph._esmorph._analysis(
        "gatos", "gato", "NOUN", "Gender=Masc|Number=Plur", 1.0, [], "dictionary"
    )
    assert found.inflect(Number="Sing") == "gato"


def summary(morph, token):
    return [(a.word, a.lemma, a.pos, a.feats, a.source) for a in morph.analyze(token)]


@pytest.mark.parametrize(
    ("token", "feats"),
    [
        (",", {"PunctType": "Comm"}),
        (".", {"PunctType": "Peri"}),
        ("...", {"PunctType": "Elip"}),
        ("«", {"PunctType": "Quot"}),
        ("—", {"PunctType": "Dash"}),
        ("(", {"PunctSide": "Ini", "PunctType": "Brck"}),
        ("?", {"PunctSide": "Fin", "PunctType": "Qest"}),
        ("¡", {"PunctSide": "Ini", "PunctType": "Excl"}),
        ("?!", {}),
    ],
)
def test_punctuation(morph, token, feats):
    assert summary(morph, token) == [(token, token, "PUNCT", feats, "rule")]


def test_symbols_and_numbers(morph):
    assert summary(morph, "%") == [("%", "%", "SYM", {}, "rule")]
    assert summary(morph, "€") == [("€", "€", "SYM", {}, "rule")]
    card = {"NumForm": "Digit", "NumType": "Card"}
    for token, lemma in [
        ("1999", "1999"),
        ("10.000", "10000"),
        ("1.234,5", "1234,5"),
        ("3,14", "3,14"),
        ("15:00", "15:00"),
        ("2-1", "2-1"),
    ]:
        assert summary(morph, token) == [(token, lemma, "NUM", card, "rule")], token


def test_roman_numerals(morph):
    analyses = morph.analyze("XXI")
    assert [(a.pos, a.feats) for a in analyses] == [
        ("NUM", {"NumForm": "Roman", "NumType": "Card"}),
        ("PROPN", {}),
    ]
    assert analyses[0].prob > 0.9
    assert sum(a.prob for a in analyses) == pytest.approx(1.0)


@pytest.mark.parametrize(
    ("token", "lemma", "words"),
    [
        ("60%", "60", ("60", "%")),
        ("-3,5‰", "-3,5", ("-3,5", "‰")),
        ("5kg", "5", ("5", "kg")),
        ("2,5kg", "2,5", ("2,5", "kg")),
        ("8GB", "8", ("8", "GB")),
        ("-5ºC", "-5", ("-5", "ºC")),
        ("40°", "40", ("40", "°")),
    ],
)
def test_number_with_a_sign_or_a_unit_is_two_words(morph, token, lemma, words):
    first = morph.analyze(token)[0]
    assert (first.word, first.lemma, first.pos, first.words) == (token, lemma, "NUM", words)
    assert morph.analyze("%")[0].pos == "SYM"


def test_unit_with_a_number_is_two_words(morph):
    first = morph.analyze("km.24")[0]
    assert (first.lemma, first.pos, first.words) == ("km", "NOUN", ("km.", "24"))
    # The minute of a match is no adjective `masculino`, and 3G is no gram
    assert {analysis.pos for analysis in morph.analyze("m.36")} <= {"NOUN", "SYM"}
    assert morph.analyze("3G")[0].pos == "PROPN"


def test_a_clitic_inflects_to_a_clitic(morph):
    le = next(a for a in morph.analyze("le") if a.pos == "PRON")
    les = next(a for a in morph.analyze("les") if a.pos == "PRON")
    assert (le.inflect(Case="Acc"), les.inflect(Case="Acc")) == ("lo", "los")
    lo = next(a for a in morph.analyze("lo") if a.pos == "PRON")
    assert lo.inflect(Case="Dat") == "le"


def test_forms_of_entries_have_the_gender_of_their_noun(morph):
    # "plural of abajeña" names no gender, the noun has one; a noun of both genders keeps none
    def noun(word, lemma):
        return next(a for a in morph.analyze(word) if (a.pos, a.lemma) == ("NOUN", lemma))

    assert noun("abajeñas", "abajeña").feats == {"Gender": "Fem", "Number": "Plur"}
    assert noun("artes", "arte").feats == {"Number": "Plur"}
    # The feminine of misionario gives no gender to its plural
    assert "Gender" not in noun("misionarios", "misionario").feats


def test_names(morph):
    for token in ["Josep", "EUiA", "TV-3", "Macapagal-Arroyo"]:
        assert summary(morph, token) == [(token, token, "PROPN", {}, "rule")], token
    # An initial and an acronym are abbreviations, an initial is no letter of the dictionary (`r`)
    for token in ["W.", "R.", "XYZ"]:
        assert summary(morph, token) == [(token, token, "PROPN", {"Abbr": "Yes"}, "rule")], token
    assert morph.lemmatize(["Clinton", "clinton"]) == ["Clinton", "clinton"]
    # The rules give analyses, not words of the dictionary
    assert not morph.is_known("Josep")
    assert not morph.is_known("1999")


def test_words_in_capitals_may_be_names(morph):
    # A short word in capitals is mostly an acronym
    eta = morph.analyze("ETA")
    assert (eta[0].lemma, eta[0].pos, eta[0].source) == ("ETA", "PROPN", "rule")
    assert eta[1].lemma == "eta"
    assert sum(a.prob for a in eta) == pytest.approx(1.0)
    # A longer word and a word of a closed class are mostly words of a headline
    camiones = morph.analyze("CAMIONES")
    assert (camiones[0].lemma, camiones[-1].pos) == ("camión", "PROPN")
    article = morph.analyze("EL")
    assert article[0].pos == "DET"
    assert any(a.pos == "PROPN" for a in article)
    # A name of the dictionary needs no other
    assert [a.source for a in morph.analyze("PSOE")] == ["dictionary"] * len(morph.analyze("PSOE"))


def test_an_analysis_of_a_rule_is_its_only_form(morph):
    number = morph.analyze("10.000")[0]
    assert number.forms() == [number]
    assert number.forms()[0].prob == 1.0
    assert number.inflect(NumType="Card") == "10.000"
    # A gender or a number it has not is any; another feature is not
    assert number.inflect(Number="Plur") == "10.000"
    with pytest.raises(esmorph.FormNotFoundError):
        number.inflect(NumType="Ord")
    name = morph.analyze("Josep")[0]
    assert pickle.loads(pickle.dumps(name)) == name
    assert pickle.loads(pickle.dumps(name)).forms() == [name]


def test_rules_for_signs_of_the_treebanks(morph):
    assert summary(morph, "/") == [("/", "/", "PUNCT", {"PunctType": "Colo"}, "rule")]
    for sign in ["²", "º", "ª"]:
        assert summary(morph, sign) == [(sign, sign, "SYM", {}, "rule")], sign
    # A long token of Roman letters is no numeral
    assert [a.pos for a in morph.analyze("M" * 100)] == ["PROPN"]


def test_known_roman_numerals_and_names_with_clitics(morph):
    six = morph.analyze("VI")
    assert (six[0].pos, six[0].feats["NumForm"]) == ("NUM", "Roman")
    assert any(a.lemma == "ver" for a in six)
    assert sum(a.prob for a in six) == pytest.approx(1.0)
    # An acronym that looks like a numeral stays a name
    assert morph.analyze("CD")[0].pos == "PROPN"
    mandela = morph.analyze("Mandela")
    assert (mandela[0].lemma, mandela[0].pos, mandela[0].source) == ("Mandela", "PROPN", "rule")
    assert {(a.lemma, a.pos, a.source) for a in mandela[1:]} == {("mandar", "VERB", "clitics")}
    assert morph.analyze("mandela")[0].source == "clitics"
    # An imperative with an accent is mostly a verb, and case does not matter for its words
    verb = morph.analyze("Dámelo")[0]
    assert (verb.lemma, verb.word, verb.words) == ("dar", "dámelo", ("da", "me", "lo"))
    assert morph.analyze("Hacerlo")[0].lemma == "hacer"


def test_names_of_the_dictionary(morph):
    # A name keeps its case, and its forms keep the lemma
    assert morph.lemmatize(["Madrid", "madrid", "PSOE", "EE.UU."]) == [
        "Madrid",
        "Madrid",
        "PSOE",
        "EE.UU.",
    ]
    madrid = morph.analyze("Madrid")[0]
    assert {form.lemma for form in madrid.forms()} == {"Madrid"}
    assert pickle.loads(pickle.dumps(madrid)).forms() == madrid.forms()
    # A word without accents that the dictionary has only with them is mostly a name
    assert [(a.lemma, a.pos) for a in morph.analyze("Angel")][:1] == [("Angel", "PROPN")]
    # A word of the dictionary with a capital letter may be a name, after the dictionary
    estados = morph.analyze("Estados")
    assert estados[0].lemma == "estado"
    assert ("Estados", "PROPN") in [(a.lemma, a.pos) for a in estados]
    # A lowercase word is a name rarely
    assert morph.analyze("miró")[0].lemma == "mirar"
    assert morph.analyze("Miró")[0].pos == "PROPN"
    # A Roman numeral of one letter that the dictionary knows is a number first
    assert [(a.pos, a.feats.get("NumForm")) for a in morph.analyze("X")][:1] == [("NUM", "Roman")]


def test_plurals_of_letters_that_are_verbs_of_tu(morph):
    # `ves`, `des` and `eres` are `ver`, `dar` and `ser`, while other plurals of letters stay
    assert {(a.lemma, a.pos) for a in morph.analyze("ves")} == {("ver", "VERB")}
    assert {(a.lemma, a.pos) for a in morph.analyze("des")} == {("dar", "VERB")}
    assert {a.lemma for a in morph.analyze("eres")} == {"ser"}
    assert ("erre", "NOUN") in {(a.lemma, a.pos) for a in morph.analyze("erres")}
    letter = next(a for a in morph.analyze("ve") if a.pos == "NOUN")
    assert [form.word for form in letter.forms()] == ["ve"]


def test_gerund_used_as_an_adverb(morph):
    # A gerund is the verb, as UD has it, though a dictionary gives it as an adverb too
    assert {a.pos for a in morph.analyze("queriendo")} == {"VERB", "AUX"}
    words = ["Y", ",", "queriendo", "leer", ",", "abrió", "el", "libro", "."]
    assert morph.analyze_sentence(words)[2][0].lemma == "querer"


def test_conventions_of_the_dictionary(morph):
    def verb(lemma):
        return next(a for a in morph.analyze(lemma) if a.lemma == lemma and a.pos == "VERB")

    # Equal forms go by the table of the word, and a form of some countries is a variant
    assert verb("ser").inflect(Mood="Ind", Tense="Pres", Person="1", Number="Sing") == "soy"
    assert verb("apagar").inflect(VerbForm="Part", Gender="Fem", Number="Sing") == "apagada"
    assert verb("colar").inflect(Mood="Ind", Tense="Pres", Person="1", Number="Sing") == "cuelo"
    # A spelling of a word of the table has its lemma, and a word goes before its old spelling
    assert morph.lemmatize(["usté", "güeno", "á", "tambien"]) == ["tú", "buen", "a", "también"]
    # Such a spelling has the features of the table and is a variant
    assert len(morph.analyze("uds.")) == 1
    assert morph.analyze("usté")[0].inflect(Number="Plur") == "ustés"
    # A spelling as a word sounds is that word
    ozte = morph.analyze("ozté")[0]
    assert (ozte.word, ozte.lemma, ozte.inflect(Number="Plur")) == ("usted", "tú", "ustedes")
    buen = morph.analyze("buen")[0]
    forms = [form.word for form in buen.forms()]
    assert forms[:5] == ["buen", "bueno", "buena", "buenos", "buenas"]
    # A variant takes a main form closer in spelling than its variants
    assert (buen.inflect(Number="Plur"), buen.inflect(Gender="Fem")) == ("buenos", "buena")
    assert morph.analyze("güena")[0].inflect(Number="Plur") == "güenas"
    assert morph.analyze("weno")[0].inflect(Gender="Fem") == "buena"
    # A verb has its infinitive among its forms
    assert morph.analyze("acepillo")[0].inflect(VerbForm="Inf") == "acepillar"
    # Older contractions, initials and symbols of units
    assert morph.analyze("desta")[0].words == ("de", "esta")
    initial = [(a.lemma, a.pos) for a in morph.analyze("V.")]
    assert initial[0] == ("V.", "PROPN") and ("tú", "PRON") in initial
    assert [(a.lemma, a.pos) for a in morph.analyze("km")][:1] == [("km", "NOUN")]
    # A demonstrative with an accent is a variant: it inflects to variants
    este = next(a for a in morph.analyze("éste") if a.pos == "PRON")
    assert este.inflect(Gender="Fem", Number="Plur") == "éstas"
    assert morph.analyze("este")[0].inflect(Gender="Fem", Number="Plur") == "estas"


def test_more_tokens_out_of_the_dictionary(morph):
    def first(word):
        analysis = morph.analyze(word)[0]
        return analysis.lemma, analysis.pos

    assert first("kg.") == ("kg", "NOUN")
    assert first("fig.") == ("fig.", "NOUN")
    assert first("b") == ("b", "NOUN")
    # A word of the dictionary with a sentence period, a letter without case and many signs
    assert [first(word)[1] for word in ["come.", "él.", "円", "-" * 50_000 + "5"]] == ["X"] * 4
    assert [first(word) for word in ["5kg", "100ml"]] == [("5", "NUM"), ("100", "NUM")]
    ordinal = morph.analyze("2.ª")[0]
    assert (ordinal.lemma, ordinal.pos, ordinal.feats["NumType"]) == ("2.º", "ADJ", "Ord")
    assert first("500cc") == ("500", "NUM")
    assert first("-5") == ("-5", "NUM")
    assert first("10 000") == ("10 000", "NUM")
    assert first("www.aeat.es") == ("www.aeat.es", "SYM")
    assert first("xii") == ("xii", "NUM")
    # Unicode hyphens and marks of direction do not stop the analysis
    assert first("franco\u2010alemán") == ("franco-alemán", "ADJ")
    assert first("casa\u200f") == ("casa", "NOUN")
    # An adjective in -ísimo is one, and a short rest after a prefix is no word
    esbelta = morph.analyze("esbeltísima")[0]
    assert (esbelta.lemma, esbelta.pos, esbelta.feats["Degree"]) == ("esbeltísimo", "ADJ", "Abs")
    assert first("procul")[0] != "procool"


def test_inflection_keeps_the_features_of_the_analysis(morph):
    def pronoun(word):
        return next(a for a in morph.analyze(word) if a.pos == "PRON")

    assert pronoun("lo").inflect(Case="Dat") == "le"
    # A pronoun without a gender or a number keeps its other features
    assert pronoun("ustedes").inflect(Gender="Fem") == "ustedes"
    assert pronoun("se").inflect(Number="Plur") == "se"
    assert pronoun("os").inflect(Gender="Fem") == "os"
    # A value that shares a part is no other value
    assert pronoun("él").inflect(PrepCase="Npr") == "lo"
    assert pronoun("nosotros").inflect(Number="Sing") == "yo"
    assert morph.analyze("chulitos")[0].inflect(Number="Sing") == "chulito"
    # A value of several parts in any order, a rule analysis without number
    el = morph.analyze("él")[0]
    assert el.inflect(Case="Nom,Acc") == el.inflect(Case="Acc,Nom") == "él"
    assert morph.analyze("ETA")[0].inflect(Number="Plur") == "ETA"
    assert morph.analyze("123")[0].inflect(Number="Plur") == "123"
    # An analysis whose lexeme the dictionary has not, and a guessed form after pickle
    lost = esmorph._esmorph._analysis(
        "gatos", "perro", "NOUN", "Gender=Masc|Number=Plur", 1.0, [], "dictionary"
    )
    with pytest.raises(esmorph.FormNotFoundError, match="no lexeme of 'gatos'"):
        lost.inflect(Number="Sing")
    forms = morph.analyze("blorpear")[0].forms()
    assert all(pickle.loads(pickle.dumps(form)).forms() == forms for form in forms)


def test_clitics_in_literary_writing(morph):
    # A finite form takes enclitics with the accent of the token
    dijole = morph.analyze("díjole")[0]
    assert (dijole.lemma, dijole.words, dijole.source) == ("decir", ("dijo", "le"), "clitics")
    # The accent of a preterite in `-é` marks it, not the imperative `quédeme`
    assert [a.words for a in morph.analyze("quedéme")] == [("quedé", "me")]
    assert morph.analyze("acérqueme")[0].words == ("acerque", "me")
    assert morph.is_known("levantóse")
    # `te` follows only the imperative of `tú`
    assert {a.lemma for a in morph.analyze("siéntate")} == {"sentar"}
    # A verb with clitics goes before a word with other accents, and a host as written first
    assert morph.analyze("verte")[0].words == ("ver", "te")
    assert morph.analyze("verse")[0].words == ("ver", "se")
    assert morph.analyze("alientelo")[0].lemma == "alentar"
    # A word of the dictionary that is mostly a verb with clitics keeps its own analysis after it
    for word, words in [
        ("dale", ("da", "le")),
        ("cállate", ("calla", "te")),
        ("dinos", ("di", "nos")),
        ("buscarla", ("buscar", "la")),
    ]:
        analyses = morph.analyze(word)
        assert analyses[0].words == words
        assert any(analysis.words == (word,) for analysis in analyses[1:])


def test_guessed_words(morph):
    analyses = morph.analyze("zumbeábamos")
    first = analyses[0]
    assert (first.lemma, first.pos, first.source) == ("zumbear", "VERB", "guess")
    assert first.feats == {
        "Mood": "Ind",
        "Number": "Plur",
        "Person": "1",
        "Tense": "Imp",
        "VerbForm": "Fin",
    }
    assert sum(a.prob for a in analyses) == pytest.approx(1.0)
    assert not morph.is_known("zumbeábamos")
    # A guessed word has the forms of its sample
    assert first.inflect(Tense="Pres", Person="1", Number="Sing") == "zumbeo"
    assert [form.word for form in first.forms()][:3] == ["zumbear", "zumbeando", "zumbeado"]
    assert pickle.loads(pickle.dumps(first)) == first
    assert morph.lemmatize(["zumbeábamos"]) == ["zumbear"]


@pytest.mark.parametrize(
    ("word", "lemma", "pos"),
    [
        ("supergallos", "supergallo", "NOUN"),
        ("sobreandan", "sobreandar", "VERB"),
        ("antimundialización", "antimundialización", "NOUN"),
        ("palestino-israelíes", "palestino-israelí", "NOUN"),
        ("ciencia-ficción", "ciencia-ficción", "NOUN"),
        ("eurofuncionarios", "eurofuncionario", "NOUN"),
    ],
)
def test_guessed_by_parts_and_endings(morph, word, lemma, pos):
    first = morph.analyze(word)[0]
    assert (first.word, first.lemma, first.pos, first.source) == (word, lemma, pos, "guess")


def test_what_is_not_guessed(morph):
    # No sample has the ending, a word in capitals is a name, a mixed token is not a word
    first = {"qzxw": "X", "Zumbeábamos": "PROPN", "zumbe4": "X", "z" * 100: "X"}
    assert {word: morph.analyze(word)[0].pos for word in first} == first


def test_forms_of_guessed_words_are_guessed(morph):
    forms = morph.analyze("zumbeábamos")[0].forms()
    assert all(form.source == "guess" for form in forms)
    # Every form keeps the lexeme: its forms and its inflection
    present = next(form for form in forms if form.word == "zumbeo")
    assert present.forms() == forms
    assert present.inflect(Number="Plur") == "zumbeamos"
    prefixed = morph.analyze("supergallos")[0]
    assert prefixed.forms()[0].forms() == prefixed.forms()


@pytest.mark.parametrize(
    ("word", "lemma", "words"),
    [
        ("autogenerarse", "autogenerar", ("autogenerar", "se")),
        ("zumbeándose", "zumbear", ("zumbeando", "se")),
        ("zumbearlo", "zumbear", ("zumbear", "lo")),
    ],
)
def test_guessed_verbs_with_clitics(morph, word, lemma, words):
    first = morph.analyze(word)[0]
    assert (first.lemma, first.pos, first.words, first.source) == (lemma, "VERB", words, "guess")
    assert first.forms()[0].word == lemma


def test_the_last_part_after_a_hyphen_is_of_an_open_class(morph):
    assert morph.analyze("sur-este")[0].pos == "NOUN"
    assert morph.analyze("post-nosotros")[0].pos == "X"


def test_diminutives(morph):
    words = ("casitas", "gatito", "poquita", "ahorita")
    assert [morph.analyze(word)[0].diminutive_of for word in words] == [
        "casa",
        "gato",
        "poco",
        "ahora",
    ]
    # A feminine noun of a diminutive is of the feminine of the word, if it has one
    words = ("pobrecita", "gatita")
    assert [morph.analyze(word)[0].diminutive_of for word in words] == ["pobre", "gata"]
    # A word that is mostly a word of its own, also a diminutive by its first sense that lives as a
    # word of its own, and another word have none
    words = ("señorita", "granito", "ventanilla", "patillas", "casa")
    assert [morph.analyze(word)[0].diminutive_of for word in words] == [None] * 5
    # The feminine that Wiktionary gives as that of a diminutive is one, though it has senses of
    # its own; an adjective with the spelling of a diminutive noun is one of the adjective of its
    # word, but not of a noun, and keeps a mark of its own
    assert {a.diminutive_of for a in morph.analyze("muchachita")} == {"muchacha", "muchacho"}
    words = ("La", "muchachita", "vivía", "en", "una", "casa", "chiquita", ".")
    analyses = morph.analyze_sentence(words)
    assert [analyses[at][0].diminutive_of for at in (1, 6)] == ["muchacha", "chico"]
    words = ("¡", "Las", "letras", "son", "colorín", ",", "pingajo", "y", "hambre", "!")
    analysis = morph.analyze_sentence(words)[4][0]
    assert (analysis.pos, analysis.diminutive_of) == ("ADJ", None)
    assert morph.analyze("mismitica")[0].diminutive_of == "mismito"
    # The forms of the lexeme and a pickled analysis keep it
    analysis = morph.analyze("casita")[0]
    assert {form.diminutive_of for form in analysis.forms()} == {"casa"}
    assert pickle.loads(pickle.dumps(analysis)).diminutive_of == "casa"


def test_verbs_of_a_form(morph):
    # Without context the counts of the form lead, the frequency of the verb where they are few
    assert [morph.analyze(word)[0].lemma for word in ("sientan", "dí", "vengo")] == [
        "sentar",
        "dar",
        "venir",
    ]
    # A form of a rare verb beside a frequent one is the frequent one, though a few mistakes of
    # the treebanks have it as the rare one
    assert morph.lemmatize(["vengan"]) == ["venir"]
    # In a sentence a rare verb gives way to a frequent one by the frequency of the verbs
    assert morph.analyze_sentence(["Aunque", "vengan", "tarde", "."])[1][0].lemma == "venir"

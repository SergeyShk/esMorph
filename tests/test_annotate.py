from dataclasses import dataclass, field

import anyseg
import pytest
from anyseg import Segmenter

from esmorph import Analyzer


@pytest.fixture(scope="module")
def morph():
    return Analyzer()


@pytest.fixture(scope="module")
def segmenter():
    return Segmenter("es")


def columns(document):
    return [(word.form, word.lemma, word.upos) for word in document.words]


def test_annotate(morph, segmenter):
    document = segmenter.segment("Devuélvenos, dime la verdad del caso.\n\nDámelo.")
    annotated = morph.annotate(document, context=False)
    # The segmenter leaves the token one word: a new document has the words of the verb with
    # clitics, and the given one gets the analysis of the whole token
    assert annotated is not document
    assert columns(document)[0] == ("Devuélvenos", "devolver", "VERB")
    assert columns(document)[1:] == columns(annotated)[2:]
    assert columns(annotated) == [
        ("Devuelve", "devolver", "VERB"),
        ("nos", "yo", "PRON"),
        (",", ",", "PUNCT"),
        # `di` alone is mostly the past of `dar`, `la` alone is mostly an article
        ("di", "decir", "VERB"),
        ("me", "yo", "PRON"),
        ("la", "el", "DET"),
        ("verdad", "verdad", "NOUN"),
        ("de", "de", "ADP"),
        ("el", "el", "DET"),
        ("caso", "caso", "NOUN"),
        (".", ".", "PUNCT"),
        ("Da", "dar", "VERB"),
        ("me", "yo", "PRON"),
        ("lo", "él", "PRON"),
        (".", ".", "PUNCT"),
    ]
    feats = annotated.column("feats")
    assert feats[3] == "Mood=Imp|Number=Sing|Person=2|VerbForm=Fin"
    # A word without features has none
    assert feats[7] is None
    conllu = annotated.to_conllu()
    assert "1-2\tDevuélvenos\t_" in conllu and "4-5\tdime\t_" in conllu
    # A document whose tokens keep their words is annotated itself
    plain = segmenter.segment("Dime la verdad.")
    assert morph.annotate(plain) is plain
    assert plain.column("lemma") == ["decir", "yo", "el", "verdad", "."]


def test_words_that_cannot_change(morph):
    # Heads refer to the IDs of words: the token keeps one word with the analysis of the whole
    parsed = anyseg.read_conllu(
        "1\tDevuélvenos\t_\t_\t_\t_\t0\troot\t_\tSpaceAfter=No\n2\t.\t_\t_\t_\t_\t1\tpunct\t_\t_\n\n"
    )[0]
    assert morph.annotate(parsed) is parsed
    assert columns(parsed) == [("Devuélvenos", "devolver", "VERB"), (".", ".", "PUNCT")]
    # So does a token whose word has XPOS or MISC beyond the spaces, which other words lose
    for xpos, misc in [("VMM02S0", "_"), ("_", "SpaceAfter=No|start_char=0")]:
        read = anyseg.read_conllu(
            f"1\tDevuélvenos\t_\t_\t{xpos}\t_\t_\t_\t_\t{misc}\n2\t.\t_\t_\t_\t_\t_\t_\t_\t_\n\n"
        )[0]
        assert morph.annotate(read) is read
        assert read.column("lemma") == ["devolver", "."]
    # while the other tokens take the words of their analysis
    mixed = anyseg.read_conllu(
        "1\tDevuélvenos\t_\t_\tVMM02S0\t_\t_\t_\t_\t_\n2\t,\t_\t_\t_\t_\t_\t_\t_\t_\n"
        "3\tdímelo\t_\t_\t_\t_\t_\t_\t_\t_\n\n"
    )[0]
    annotated = morph.annotate(mixed)
    assert [word.form for word in annotated.words] == ["Devuélvenos", ",", "di", "me", "lo"]
    assert mixed.column("lemma") == ["devolver", ",", "decir"]
    # So does a document with an empty node, which with_words refuses: its multiword token keeps
    # the words, and the token of one word gets the analysis of the whole
    empty = anyseg.read_conllu(
        "1\tVoy\t_\t_\t_\t_\t_\t_\t_\t_\n1.1\tvoy\t_\t_\t_\t_\t_\t_\t_\t_\n"
        "2\tdevuélvenos\t_\t_\t_\t_\t_\t_\t_\t_\n3-4\tdel\t_\t_\t_\t_\t_\t_\t_\t_\n"
        "3\tde\t_\t_\t_\t_\t_\t_\t_\t_\n4\tel\t_\t_\t_\t_\t_\t_\t_\t_\n\n"
    )[0]
    assert morph.annotate(empty) is empty
    assert empty.column("lemma") == ["ir", "devolver", "de", "el"]
    # A document without with_words keeps its words too
    document = Document(["Devuélvenos", "."])
    assert morph.annotate(document) is document
    assert document.columns["lemma"] == ["devolver", "."]


def test_number_with_a_unit_stays_one_word(morph, segmenter):
    # As in the treebanks, though the analysis has the words `48` and `km`
    document = segmenter.segment("Llegó a 48km.")
    assert morph.annotate(document) is document
    assert columns(document)[2] == ("48km", "48", "NUM")


def test_clitics_after_verb(morph, segmenter):
    document = segmenter.segment("Quiero verlas y dárselas.")
    morph.annotate(document)
    assert [(word.form, word.upos) for word in document.words if word.lemma == "él"] == [
        ("las", "PRON"),
        ("se", "PRON"),
        ("las", "PRON"),
    ]
    # A clitic of the first person before an object is a dative, but an infinitive after a verb of
    # perception is no object
    document = morph.annotate(segmenter.segment("Devuélvenos el dinero."))
    assert next(word.feats for word in document.words if word.form == "nos").startswith("Case=Dat")
    document = morph.annotate(segmenter.segment("No puedo verte llorar."))
    assert next(word.feats for word in document.words if word.form == "te").startswith("Case=Acc")


def test_unknown_words(morph, segmenter):
    document = segmenter.segment("qzxw")
    morph.annotate(document)
    assert columns(document) == [("qzxw", "qzxw", "X")]
    assert document.column("feats") == [None]


def test_colloquial_spelling_has_the_standard_lemma(morph, segmenter):
    document = segmenter.segment("Hemos trabajao toa la mañana.")
    morph.annotate(document)
    assert columns(document)[1] == ("trabajao", "trabajar", "VERB")


def test_tabs_and_line_breaks_in_tokens(morph):
    document = anyseg.Document.from_tokens("a\tb x\r\ny", [0, 4], [3, 8])
    morph.annotate(document)
    assert document.column("lemma") == ["a b", "x y"]
    assert document.column("upos") == ["X", "X"]
    # The lemma is the form that anySeg writes in CoNLL-U
    assert "\tx y\tx y\t" in document.to_conllu()


def test_replaces_columns(morph, segmenter):
    document = segmenter.segment("Hablo.")
    document.set_columns(lemma=["x", "y"], upos=["X", "X"], feats=["A=B", "A=B"])
    morph.annotate(document)
    assert columns(document) == [("Hablo", "hablar", "VERB"), (".", ".", "PUNCT")]
    assert document.column("feats")[1] == "PunctType=Peri"


def test_empty_and_long_documents(morph, segmenter):
    document = segmenter.segment("")
    morph.annotate(document)
    assert document.column("lemma") == []
    # More words than a chunk without the GIL, with multiword tokens across the chunks
    document = segmenter.segment(" ".join(["Voy al mercado a verlas."] * 3000))
    morph.annotate(document)
    lemmas = document.column("lemma")
    assert len(lemmas) == 24_000
    assert lemmas[:8] == ["ir", "a", "el", "mercado", "a", "ver", "él", "."]
    assert lemmas[-8:] == lemmas[:8]


def test_context(morph, segmenter):
    document = segmenter.segment("Ella la vio. La casa es grande.")
    morph.annotate(document)
    # The pronoun after a subject, the article before a noun
    assert [word.upos for word in document.words][1] == "PRON"
    assert [word.upos for word in document.words][4] == "DET"
    # Without context the dictionary orders the analyses: `la` is mostly an article
    morph.annotate(document, context=False)
    assert [word.upos for word in document.words][1] == "DET"
    # The sentences of a document are analyzed apart
    whole = columns(document)
    parts = []
    for text in ["Ella la vio.", "La casa es grande."]:
        part = segmenter.segment(text)
        morph.annotate(part, context=False)
        parts += columns(part)
    assert whole == parts
    morph.annotate(document)
    whole = columns(document)
    parts = []
    for text in ["Ella la vio.", "La casa es grande."]:
        part = segmenter.segment(text)
        morph.annotate(part)
        parts += columns(part)
    assert whole == parts


@dataclass
class Word:
    index: object


@dataclass
class Token:
    text: object
    words: list


@dataclass
class Document:
    """A document with the interface of anyseg.Document that annotate uses"""

    forms: list
    multiword_tokens: list = field(default_factory=list)
    columns: dict = field(default_factory=dict)

    def column(self, name, /):
        assert name == "form"
        return self.forms

    def set_columns(self, **columns):
        self.columns = columns


@dataclass
class Sentence:
    words: list


@dataclass
class SentencesDocument(Document):
    """A document with sentences"""

    sentences: list = field(default_factory=list)


def test_long_sentence(morph):
    # A sentence longer than a piece analyzed without the GIL: the pieces give the whole. The
    # first token of the second piece is a name or a pronoun depending on whether it starts the
    # sentence
    forms = ["la", "casa", "es", "grande"] * 3000
    forms[8192] = "Nada"
    document = Document(forms)
    morph.annotate(document)
    first = [analyses[0] for analyses in morph.analyze_sentence(forms)]
    assert document.columns["upos"] == [analysis.pos for analysis in first]
    assert document.columns["lemma"] == [analysis.lemma for analysis in first]


def test_document_sentences(morph):
    forms = ["Ella", "la", "vio", "La", "casa"]
    document = SentencesDocument(
        forms, sentences=[Sentence([Word(i) for i in range(3)]), Sentence([Word(3), Word(4)])]
    )
    morph.annotate(document)
    first, second = Document(forms[:3]), Document(forms[3:])
    morph.annotate(first)
    morph.annotate(second)
    assert document.columns == {
        name: first.columns[name] + second.columns[name] for name in first.columns
    }
    # Without sentences the document is one sentence; a sentence without words starts none
    document = SentencesDocument(forms[:3], sentences=[Sentence([Word(0)]), Sentence([])])
    morph.annotate(document)
    morph.annotate(first)
    assert document.columns == first.columns
    for sentences in [
        [Sentence([Word(1)]), Sentence([Word(0)])],
        [Sentence([Word(0)]), Sentence([Word(0)])],
        [Sentence([Word(5)])],
        [Sentence([Word(-1)])],
    ]:
        with pytest.raises(ValueError, match="first words of the sentences"):
            morph.annotate(SentencesDocument(forms, sentences=sentences))
    with pytest.raises(TypeError, match="sentence has words, and a word has index: no words"):
        morph.annotate(SentencesDocument(forms, sentences=[Word(0)]))
    # Without context the sentences are not read
    plain = Document(forms)
    morph.annotate(plain, context=False)
    for sentences in [None, 5, [Sentence([Word(1)]), Sentence([Word(0)])]]:
        document = SentencesDocument(forms, sentences=sentences)  # type: ignore[arg-type]
        morph.annotate(document, context=False)
        assert document.columns == plain.columns


def test_document_protocol(morph):
    document = Document(["Di", "me", "la", "verdad"], [Token("Dime", [Word(0), Word(1)])])
    morph.annotate(document)
    assert document.columns == {
        "lemma": ["decir", "yo", "el", "verdad"],
        "upos": ["VERB", "PRON", "DET", "NOUN"],
        "feats": [
            "Mood=Imp|Number=Sing|Person=2|VerbForm=Fin",
            "Case=Dat|Number=Sing|Person=1|PrepCase=Npr|PronType=Prs",
            "Definite=Def|Gender=Fem|Number=Sing|PronType=Art",
            "Gender=Fem|Number=Sing",
        ],
    }
    # A token without words gives none
    document = Document(["hablo"], [Token("x", [])])
    morph.annotate(document)
    assert document.columns["lemma"] == ["hablar"]


@pytest.mark.parametrize(
    "tokens",
    [
        [Token("verla", [Word(0), Word(2)])],
        [Token("verla", [Word(1), Word(0)])],
        [Token("verla", [Word(2), Word(3)])],
        [Token("verla", [Word(-1), Word(0)])],
        [Token("verla", [Word(0), Word(1)]), Token("verla", [Word(1), Word(2)])],
        [Token("verla", [Word(1), Word(2)]), Token("verla", [Word(0)])],
        [Token("verla", [Word(2**70), Word(2**70 + 1)])],
        [Token("verla", [Word(-(2**70)), Word(0)])],
    ],
)
def test_multiword_tokens_in_order(morph, tokens):
    document = Document(["ver", "la", "casa"], tokens)
    with pytest.raises(ValueError, match="consecutive words of the document in order"):
        morph.annotate(document)
    assert document.columns == {}


def test_document_types(morph):
    with pytest.raises(TypeError, match="item 1 is int"):
        morph.annotate(Document(["ver", 1]))
    with pytest.raises(TypeError, match="text of a token must be a string, not int"):
        morph.annotate(Document(["ver", "la"], [Token(1, [Word(0), Word(1)])]))
    with pytest.raises(TypeError, match="index of a word must be an integer, not str"):
        morph.annotate(Document(["ver", "la"], [Token("verla", [Word("0"), Word(1)])]))
    with pytest.raises(TypeError, match="collection of words"):
        morph.annotate(Document("ver"))
    # Not a document, a token or a word
    for document in ["Dime la verdad.", None]:
        with pytest.raises(TypeError, match=r"Expected an anyseg.Document .*, not (str|NoneType)"):
            morph.annotate(document)
    with pytest.raises(TypeError, match="a word has index: no index, not int"):
        morph.annotate(Document(["ver", "la"], [Token("verla", [0, 1])]))
    with pytest.raises(TypeError, match="a word has index: no text, not str"):
        morph.annotate(Document(["ver", "la"], ["verla"]))

    # A mistake inside a property of the document is the cause
    class Broken:
        def column(self, name, /):
            return ["ver"]

        @property
        def multiword_tokens(self):
            return self.tokens

        def set_columns(self, **columns):
            pass

    with pytest.raises(TypeError, match=r"Expected an anyseg\.Document") as error:
        morph.annotate(Broken())
    assert isinstance(error.value.__cause__, AttributeError)
    assert "tokens" in str(error.value.__cause__)

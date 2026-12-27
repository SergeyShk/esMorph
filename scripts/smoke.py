"""
Check of the installed package before publishing: analysis, lemmas, inflection, unknown and own
words, the analysis in context and of a document, pickle, the check of the dictionary and the
esmorph command

Run as `python scripts/smoke.py [version]`; from the `scripts` directory the package is the installed
one, not the sources of the repository.
"""

import pickle
import shutil
import subprocess
import sys
import sysconfig
import tempfile
import zlib
from pathlib import Path
from types import SimpleNamespace

import esmorph
from esmorph import Analyzer

morph = Analyzer()
analysis = morph.analyze("camiones")[0]
assert (analysis.lemma, analysis.pos) == ("camión", "NOUN"), analysis
assert analysis.feats == {"Gender": "Masc", "Number": "Plur"}, analysis
assert morph.analyze("camion")[0].word == "camión"
assert morph.is_known("hablamos")
assert morph.lemmatize(["Hablo", "qzxw"]) == ["hablar", "qzxw"]
assert pickle.loads(pickle.dumps(analysis)) == analysis
assert pickle.loads(pickle.dumps(analysis)).inflect(Number="Sing") == "camión"
assert pickle.loads(pickle.dumps(morph)).analyze("camiones") == morph.analyze("camiones")
# The dictionary has both models: an unknown lowercase word is guessed by the paradigm model
assert {"context", "paradigms"} <= morph.dictionary_info.keys(), morph.dictionary_info
guess = morph.analyze("zumbeábamos")[0]
assert (guess.lemma, guess.source, guess.inflect(Number="Sing")) == (
    "zumbear",
    "guess",
    "zumbeaba",
)
own = Analyzer(words={"tiktokear": "bloguear"}).analyze("tiktokeamos")[0]
assert pickle.loads(pickle.dumps(own)).inflect(VerbForm="Ger") == "tiktokeando"
for words, pos in [(["Juan", "vino", "ayer"], "VERB"), (["El", "vino", "es", "tinto"], "NOUN")]:
    assert morph.analyze_sentence(words)[1][0].pos == pos, words


class Document:
    """The interface of anyseg.Document that annotate uses: anySeg is not a dependency"""

    sentences = (SimpleNamespace(words=[SimpleNamespace(index=index) for index in range(4)]),)
    multiword_tokens = ()

    def column(self, name):
        return ["El", "vino", "es", "tinto"]

    def set_columns(self, **columns):
        self.columns = columns


document = Document()
assert morph.annotate(document) is document
assert document.columns["lemma"] == ["el", "vino", "ser", "tinto"], document.columns
assert Analyzer(verify=True).analyze("camiones") == morph.analyze("camiones")
# A damaged root of the automaton of the forms (section 9) panics in the walk: verify gives a
# ValueError only if the wheel is built with panic = "unwind"
data = morph.path.read_bytes()
at, sections = 16, []
while at < len(data):
    size = int.from_bytes(data[at : at + 8], "little")
    sections.append((at + 8, size))
    at = (at + 8 + size + 7) // 8 * 8
start, size = sections[8]
root = start + int.from_bytes(data[start + size - 12 : start + size - 4], "little")
with tempfile.TemporaryDirectory() as directory:
    for flip in (1, 2, 4, 8, 16, 32, 64, 128):
        damaged = bytearray(data)
        damaged[root] ^= flip
        damaged[12:16] = zlib.crc32(damaged[16:]).to_bytes(4, "little")
        path = Path(directory) / f"root-{flip}.dict"
        path.write_bytes(damaged)
        try:
            Analyzer(path, verify=True)
        except ValueError:
            continue
        raise AssertionError(f"a damaged dictionary is accepted: bit {flip} of the root")
assert "site-packages" in esmorph.__file__, esmorph.__file__
# In Python without the GIL importing the module must not enable the GIL again
if sysconfig.get_config_var("Py_GIL_DISABLED"):
    assert not sys._is_gil_enabled()
# The command: as a module and as the console script next to the interpreter
result = subprocess.run(
    [sys.executable, "-m", "esmorph", "-f", "conllu"],
    input="Dime la verdad\n",
    capture_output=True,
    encoding="utf-8",
    check=True,
)
assert "1\tDi\tdecir\tVERB" in result.stdout, result
script = shutil.which("esmorph", path=str(Path(sys.executable).parent))
assert script is not None, Path(sys.executable).parent
result = subprocess.run([script, "-V"], capture_output=True, encoding="utf-8", check=True)
assert result.stdout == f"esmorph {esmorph.__version__}\n", result
if len(sys.argv) > 1:
    assert esmorph.__version__ == sys.argv[1], (esmorph.__version__, sys.argv[1])
print(f"esmorph {esmorph.__version__}: {morph.path}")

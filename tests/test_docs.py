"""Every English documentation page has a Spanish twin with the same headings, anchors, links and
signatures; the signatures, properties and options are those of the code, and the examples of every
page, of the READMEs and of the properties give the shown results"""

import ast
import contextlib
import doctest
import inspect
import io
import json
import math
import re
import shlex
import subprocess
import sys
import textwrap
from pathlib import Path

import pytest

import esmorph

ROOT = Path(__file__).parents[1]
DOCS = ROOT / "docs"
PAGES = sorted(path for path in DOCS.rglob("*.md") if not path.name.endswith(".es.md"))
ALL_PAGES = [ROOT / "README.md", ROOT / "README.es.md", *sorted(DOCS.rglob("*.md"))]
# A signature block: ``` {.python .signature} with one call in one line
SIGNATURE = re.compile(r"^``` \{\.python \.signature\}\n(\w+)\((.*)\)\n```$", re.MULTILINE)
# The tabs of code and result; the start of a tab finds an example that does not fit the pattern
CODE_TAB = re.compile(r'=== "(?:Code|Código)"')
EXAMPLES = re.compile(
    CODE_TAB.pattern + r"\n\n    ``` python\n(.*?)    ```\n\n"
    r'=== "(?:Result|Resultado)"\n\n    ```\n(.*?)    ```',
    re.DOTALL,
)
# A command with a text from echo or printf and the block of its output
COMMAND = re.compile(r"^((?:echo|printf) [^\n]*\| esmorph[^\n]*)$", re.MULTILINE)
COMMANDS = re.compile(COMMAND.pattern + r"\n```\n\n``` ?(\w*)\n(.*?)```", re.MULTILINE | re.DOTALL)
# An example with the prompt `>>>`
PROMPTS = re.compile(r"^ *``` ?\w+\n([^`]*?>>> .*?)^ *```", re.MULTILINE | re.DOTALL)
CLASSES = [
    value
    for name in esmorph.__all__
    if isinstance(value := getattr(esmorph, name), type)
    and value.__module__ == "esmorph"
    and not issubclass(value, BaseException)
]


def anchors(text: str) -> set[str]:
    return set(re.findall(r"\{ #([\w-]+) \}", text))


def links(text: str) -> set[str]:
    return set(re.findall(r"\]\(([^)#\s]+\.md)", text))


@pytest.mark.parametrize("page", PAGES, ids=[str(page.relative_to(DOCS)) for page in PAGES])
def test_spanish_page(page):
    spanish = page.with_name(page.name[:-3] + ".es.md")
    assert spanish.is_file(), f"missing Spanish version {spanish.relative_to(DOCS)}"
    english_text = page.read_text(encoding="utf-8")
    spanish_text = spanish.read_text(encoding="utf-8")
    assert anchors(spanish_text) == anchors(english_text)
    assert links(spanish_text) == links(english_text)
    assert english_text.count("\n## ") == spanish_text.count("\n## ")
    assert SIGNATURE.findall(spanish_text) == SIGNATURE.findall(english_text)


def test_no_orphan_spanish_pages():
    spanish = {path.relative_to(DOCS) for path in DOCS.rglob("*.es.md")}
    assert spanish == {page.relative_to(DOCS).with_suffix(".es.md") for page in PAGES}


def written_signature(target: object) -> str:
    """The parameters as a signature block writes them: without self and the mark of positional ones"""
    signature = inspect.signature(target)
    params = [
        param.replace(kind=param.POSITIONAL_OR_KEYWORD)
        if param.kind is param.POSITIONAL_ONLY
        else param
        for param in signature.parameters.values()
        if param.name != "self"
    ]
    return str(signature.replace(parameters=params))[1:-1]


def test_signatures_match_the_code():
    methods = {
        name: value
        for cls in CLASSES
        for name, value in vars(cls).items()
        if callable(value) and not name.startswith("_")
    }
    targets = methods | {cls.__name__: cls for cls in CLASSES if "__new__" in vars(cls)}
    written = {
        name: params
        for page in PAGES
        for name, params in SIGNATURE.findall(page.read_text(encoding="utf-8"))
    }
    assert written == {name: written_signature(target) for name, target in targets.items()}


def rows(pattern: str, page: str) -> set[str]:
    return set(re.findall(pattern, (DOCS / page).read_text(encoding="utf-8"), re.MULTILINE))


@pytest.mark.parametrize("suffix", [".md", ".es.md"])
def test_tables_match_the_code(suffix):
    properties = {
        name for name, value in vars(esmorph.Analysis).items() if inspect.isdatadescriptor(value)
    }
    assert rows(r"^\| `(\w+)` \|", "analysis" + suffix) == properties
    command = [sys.executable, "-m", "esmorph", "--help"]
    usage = subprocess.run(command, capture_output=True, encoding="utf-8", check=True).stdout
    options = set(re.findall(r"^  (?:-\w, |    )(--[\w-]+)", usage, re.MULTILINE))
    assert rows(r"^\| (?:`-\w`, )?`(--[\w-]+)` \|", "cli" + suffix) == options


def pages_with(pattern: re.Pattern[str]):
    pages = [page for page in ALL_PAGES if pattern.search(page.read_text(encoding="utf-8"))]
    assert pages, pattern.pattern
    ids = [str(page.relative_to(ROOT)) for page in pages]
    return pytest.mark.parametrize("page", pages, ids=ids)


def run(code: str, namespace: dict) -> str:
    """What an example prints: the value of an expression as the interactive interpreter shows it"""
    output = io.StringIO()
    with contextlib.redirect_stdout(output):
        for node in ast.parse(code).body:
            exec(compile(ast.Interactive([node]), "<example>", "single"), namespace)
    return output.getvalue()


@pages_with(CODE_TAB)
def test_examples(page):
    text = page.read_text(encoding="utf-8")
    examples = EXAMPLES.findall(text)
    assert len(examples) == len(CODE_TAB.findall(text))
    namespace: dict = {}
    for code, result in examples:
        code = textwrap.dedent(code)
        # Long results are wrapped on the page
        assert "".join(run(code, namespace).split()) == "".join(result.split()), code


def same(found: object, shown: object) -> bool:
    """Equal values, numbers up to the last digits, which differ between processors"""
    if isinstance(found, float | int) and isinstance(shown, float | int):
        return math.isclose(found, shown, rel_tol=0, abs_tol=1e-5)
    if isinstance(found, dict) and isinstance(shown, dict):
        return found.keys() == shown.keys() and all(same(found[k], shown[k]) for k in found)
    if isinstance(found, list) and isinstance(shown, list):
        return len(found) == len(shown) and all(map(same, found, shown))
    return found == shown


def number(field: str) -> float | str:
    try:
        return float(field)
    except ValueError:
        return field


@pages_with(COMMAND)
def test_commands(page):
    text = page.read_text(encoding="utf-8")
    commands = COMMANDS.findall(text)
    assert len(commands) == len(COMMAND.findall(text))
    for command, kind, shown in commands:
        source, sentence, pipe, program, *args = shlex.split(command)
        assert (pipe, program) == ("|", "esmorph"), command
        if source == "printf":
            sentence = sentence.replace("\\t", "\t").replace("\\n", "\n")
        found = subprocess.run(
            [sys.executable, "-X", "utf8", "-m", "esmorph", *args],
            input=sentence.encode(),
            capture_output=True,
            check=True,
        ).stdout.decode()
        if kind == "json":
            assert same(json.loads(found), json.loads(shown)), (command, found)
            continue
        # A page leaves out the blank line after the last sentence
        rows, expected = (
            [[number(field) for field in line.split("\t")] for line in text.rstrip().splitlines()]
            for text in (found, shown)
        )
        assert same(rows, expected), (command, found)


def check_doctest(name: str, text: str) -> int:
    test = doctest.DocTestParser().get_doctest(text, {}, name, None, 0)
    output = io.StringIO()
    runner = doctest.DocTestRunner(optionflags=doctest.NORMALIZE_WHITESPACE)
    failed, attempted = runner.run(test, out=output.write)
    assert failed == 0, output.getvalue()
    return attempted


def test_property_docstring_examples():
    # pytest collects the examples of classes and methods, but not of the properties of Rust
    texts = [
        value.__doc__
        for cls in CLASSES
        for name, value in vars(cls).items()
        if not name.startswith("_") and not callable(value) and value.__doc__
    ]
    assert sum(check_doctest("property", text) for text in texts) > 0


@pages_with(PROMPTS)
def test_prompts(page):
    blocks = PROMPTS.findall(page.read_text(encoding="utf-8"))
    assert check_doctest(page.name, "\n".join(map(textwrap.dedent, blocks))) > 0

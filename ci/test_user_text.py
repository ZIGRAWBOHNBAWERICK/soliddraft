"""Rendered user copy carries no proof, check or certification wording.

The owner's rule (27 Nov 2026): a user never sees "checked", "not checked", "proven",
"proved", "certified" or any other proof wording or mark. This test reads every string
literal in the crates that produce on-screen text, native and browser alike, and fails on
one that uses that wording.

Text that never reaches the screen is left out by where it sits: comments, test modules,
identifiers and codes (a literal with no spaces that holds one of _ - . : / {), JSON keys
read by index, and the arguments of calls whose text is for agents, logs, files or
matching (see SKIPPED_CALLS). What remains and still reads as an identifier is listed in
user-text-allowlist.json with the reason it is not user copy.

Two more rules are the owner's of 26 Dec 2026. Nothing on screen says "Coming soon" unless
coming-soon.json ties that text to an open step of ROADMAP.md: a shape, size or choice that
cannot be done says so and what to do instead (soliddraft_kernel_api::cannot). And no message
shows an internal word: a refusal code, an entity id such as face#12, or a revision hash.
"""

import collections
import functools
import json
import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
ALLOWLIST = ROOT / "ci" / "user-text-allowlist.json"
COMING_SOON = ROOT / "ci" / "coming-soon.json"
ROADMAP = ROOT / "ROADMAP.md"

# Crates whose strings can reach the screen: the app itself, and the model, assembly,
# drawing, exchange and kernel crates whose messages the app shows as they are.
CRATES = [
    "soliddraft-app",
    "soliddraft-assembly",
    "soliddraft-assistant",
    "soliddraft-drawing",
    "soliddraft-exchange",
    "soliddraft-form",
    "soliddraft-kernel-api",
    "soliddraft-kernel-catallax",
    "soliddraft-model",
    "soliddraft-web",
]

WORDED = [crate for crate in CRATES if not crate.startswith("soliddraft-kernel-")]

BANNED = re.compile(
    r"certif|\bunprov|\bprov(?:e|ed|en|es|ing)\b|\bproofs?\b|\b(?:un)?verif|\b(?:un)?checked\b",
    re.IGNORECASE,
)

SOON = re.compile(r"\bcoming[ -]soon\b|\(soon\)|^soon$", re.IGNORECASE)
INTERNAL = re.compile(
    r"^[a-z]+(?:_[a-z]+)+: "  # a refusal code in front of its message
    r"|\b(?:face|edge|vertex|body)#[0-9{]"  # an entity id
    r"|\brev(?:ision)? (?:\{|[0-9a-f]{8}\b)|\bpinned (?:rev|part|version)|\bpins its\b"  # a hash
    r"|\bdigest\b",
)
# The geometry engine. The kernel crates name it in reasons that the app words before they
# reach the screen (geometry_message::for_user), so the rule reads the other crates.
ENGINE = re.compile(r"\b[Kk]ernels?\b|\bCatallax\b")
# A refusal says what to do instead, and "yet" is no answer to that.
YET = re.compile(r"\bnot (?:be )?supported\b.*\byet\b|\bcannot\b.*\byet\b", re.IGNORECASE)

INTERNAL_FILES = re.compile(r'"[a-z_]+: |(?:face|edge|vertex|body)#|\brev(?:ision)? |\bpin(?:s|ned) |digest')

# Calls and macros whose string arguments are never drawn: agent and MCP descriptions and
# schemas, MCP and probe JSON, panics and assertions, logs, file writers, thread names,
# and matchers over text another layer wrote.
SKIPPED_CALLS = {
    "agents", "json",
    "number", "string", "boolean", "integer", "optional", "one_of", "array", "object",
    "non_empty_array", "any_of", "constant",
    "expect", "unreachable", "panic", "todo", "unimplemented",
    "assert", "assert_eq", "assert_ne", "debug_assert", "debug_assert_eq", "debug_assert_ne",
    "debug", "trace", "info", "warn", "eprintln", "println", "write", "writeln",
    "name",
    "contains", "starts_with", "ends_with", "says",
}
# Log macros share names with ordinary functions, so they count only as macros.
MACRO_ONLY = {"debug", "info", "warn", "error", "trace"}

# A cheap first look before BANNED, which is slow over whole files.
WORDS = re.compile(r"cert|prov|proof|verif|checked")
IDENTIFIER = re.compile(r"^\S*[_\-.:/{]\S*$")
WORD = re.compile(r"\w+")


def unescape(body):
    return re.sub(r"\\\n\s*", "", body)


TOKEN = re.compile(
    r"(?P<line>//[^\n]*)"
    r"|(?P<block>/\*)"
    r'|(?P<string>"(?:[^"\\]|\\.)*")'
    r"|(?P<char>'(?:\\.|\\u\{[0-9a-fA-F]+\}|[^\\'])')"
    # Code that holds no literal, comment or bracket: words, spaces and other punctuation.
    r'|(?P<plain>[^"\'/()\[\]{}!;#]+)'
    r"|(?P<other>.)",
    re.DOTALL,
)
TAIL = re.compile(r"\w+$")
# Words after which a [ opens an array, not an index.
KEYWORDS = {"in", "return", "break", "else", "match", "if", "while", "let", "mut", "move", "yield", "as"}
RAW = re.compile(r'(#*)"')


def raw_start(source, i):
    """Whether the r just before `i` opens a raw string: r"..." or br#"..."#."""
    if i < 1 or source[i - 1] != "r":
        return False
    before = source[i - 2] if i >= 2 else " "
    if before == "b":
        before = source[i - 3] if i >= 3 else " "
    return not (before.isalnum() or before == "_")


def literals(source):
    """Yields (offset, text, frames) for every string literal outside comments."""
    frames = []  # (kind, name, is_macro); kind "test" is a #[cfg(test)] item's body
    prev, last = "", ""  # the last two significant tokens, to name calls and spot indexing
    recent = collections.deque(maxlen=6)  # to spot #[cfg(test)]
    test_item = False
    i, n = 0, len(source)
    while i < n:
        if source[i] in '"#' and raw_start(source, i) and (r := RAW.match(source, i)):
            close = '"' + r.group(1)
            end = source.find(close, r.end())
            if not any(frame[0] == "test" for frame in frames):
                yield i, source[r.end():end], list(frames)
            i = end + len(close)
            prev, last = last, '"'
            recent.append('"')
            continue
        m = TOKEN.match(source, i)
        kind, token, i = m.lastgroup, m.group(0), m.end()
        if kind == "line":
            continue
        if kind == "plain":
            token = token.rstrip()
            if not token:
                continue
            word = TAIL.search(token)
            token = word.group(0) if word else token[-1]
        elif kind == "block":
            depth = 1
            while i < n and depth:
                if source.startswith("/*", i):
                    depth, i = depth + 1, i + 2
                elif source.startswith("*/", i):
                    depth, i = depth - 1, i + 2
                else:
                    i += 1
            continue
        elif kind == "string":
            text = unescape(token[1:-1])
            if not any(frame[0] == "test" for frame in frames):
                yield m.start(), text, list(frames)
            token = '"'
        elif token == "(":
            macro = last == "!"
            name = prev if macro else last
            frames.append(("call", name if WORD.fullmatch(name) else "", macro))
        elif token == "[":
            indexed = (WORD.fullmatch(last) and last not in KEYWORDS) or last in (")", "]")
            frames.append(("index" if indexed else "array", "", False))
        elif token == "{":
            frames.append(("test" if test_item else "block", "", False))
            test_item = False
        elif token in ")]}" and frames:
            frames.pop()
        elif token == ";":
            test_item = False
        recent.append(token)
        if tuple(recent) == ("#", "[", "cfg", "(", "test", ")"):
            test_item = True
        prev, last = last, token


def skipped(frames):
    for kind, name, macro in reversed(frames):
        if kind == "index":
            return True
        if kind == "call" and name in SKIPPED_CALLS and (macro or name not in MACRO_ONLY):
            return True
        if kind == "call" and macro and name in MACRO_ONLY:
            return True
    return False


def sources(crates):
    """Yields (path, source) for every file of `crates` that is not a test module."""
    for crate in crates:
        base = ROOT / "crates" / crate / "src"
        for path in sorted(base.rglob("*.rs")):
            if path.name != "tests.rs" and "tests" not in path.relative_to(base).parts:
                yield path, path.read_text(encoding="utf-8")


def matching(crates, pattern, cheap, everywhere=False):
    """(file, line, text) of every literal that `pattern` finds. `cheap` says which files are
    worth reading; `everywhere` reads the text for agents, logs and files too."""
    found = []
    for path, source in sources(crates):
        if not cheap.search(source):
            continue
        for offset, text, frames in literals(source):
            if pattern.search(text) and (everywhere or not (IDENTIFIER.match(text) or skipped(frames))):
                line = source.count("\n", 0, offset) + 1
                found.append((str(path.relative_to(ROOT)), line, " ".join(text.split())))
    return found


def open_steps(roadmap):
    """The roadmap's numbered steps outside the phases it records as closed. A heading below a
    closed one is closed too."""
    steps, closed = set(), None
    for line in roadmap.splitlines():
        if heading := re.match(r"(#+) ", line):
            level = len(heading.group(1))
            if closed is None or level <= closed:
                shut = "closed" in line.lower() or re.match(r"## Phase [56]\b", line)
                closed = level if shut else None
        elif closed is None and (row := re.match(r"\| (\d+\.\d+)\b", line)):
            steps.add(row.group(1))
    return steps


@functools.cache
def findings():
    found = []
    for crate in CRATES:
        for path in sorted((ROOT / "crates" / crate / "src").rglob("*.rs")):
            if path.name == "tests.rs" or "tests" in path.relative_to(ROOT / "crates" / crate / "src").parts:
                continue
            source = path.read_text(encoding="utf-8")
            if not WORDS.search(source.lower()):
                continue
            for offset, text, frames in literals(source):
                if not WORDS.search(text.lower()) or not BANNED.search(text) or IDENTIFIER.match(text) or skipped(frames):
                    continue
                line = source.count("\n", 0, offset) + 1
                found.append((str(path.relative_to(ROOT)), line, " ".join(text.split())))
    return tuple(found)


class UserTextTest(unittest.TestCase):
    def test_no_proof_wording_in_user_copy(self):
        allowed = {(entry["file"], entry["text"]) for entry in json.loads(ALLOWLIST.read_text())}
        stray = [f"{file}:{line}: {text}" for file, line, text in findings() if (file, text) not in allowed]
        self.assertEqual(stray, [], "user copy says checked, proven or certified; reword it plainly")

    def test_allowlist_entries_are_still_needed(self):
        present = {(file, text) for file, _, text in findings()}
        internal = matching(CRATES, INTERNAL, INTERNAL_FILES) + matching(WORDED, ENGINE, ENGINE)
        present |= {(file, text) for file, _, text in internal}
        entries = json.loads(ALLOWLIST.read_text())
        for entry in entries:
            self.assertTrue(entry.get("why"), f"{entry} gives no reason")
        stale = [entry for entry in entries if (entry["file"], entry["text"]) not in present]
        self.assertEqual(stale, [], "these allowlist entries match nothing; remove them")

    def test_coming_soon_is_said_only_of_open_roadmap_steps(self):
        crates = sorted(path.name for path in (ROOT / "crates").iterdir() if (path / "src").is_dir())
        entries = json.loads(COMING_SOON.read_text())
        steps = open_steps(ROADMAP.read_text(encoding="utf-8"))
        for entry in entries:
            self.assertIn(entry.get("step"), steps, f"{entry} names no open step of ROADMAP.md")
        said = {(file, text) for file, _, text in matching(crates, SOON, re.compile("soon", re.IGNORECASE), True)}
        listed = {(entry["file"], entry["text"]) for entry in entries}
        self.assertEqual(sorted(said - listed), [], "say what cannot be done and what to do instead: use cannot()")
        self.assertEqual(sorted(listed - said), [], "these coming-soon.json entries match nothing; remove them")

    def test_no_internal_words_in_user_copy(self):
        allowed = {(entry["file"], entry["text"]) for entry in json.loads(ALLOWLIST.read_text())}
        found = matching(CRATES, INTERNAL, INTERNAL_FILES) + matching(WORDED, ENGINE, ENGINE)
        stray = [f"{file}:{line}: {text}" for file, line, text in found if (file, text) not in allowed]
        self.assertEqual(stray, [], "user copy shows a code, an id, a hash or the kernel; say it in plain words")

    def test_a_refusal_never_answers_with_yet(self):
        found = [f"{file}:{line}: {text}" for file, line, text in matching(CRATES, YET, re.compile(r"\byet\b"))]
        self.assertEqual(found, [], "say what to do instead: use cannot()")

    def test_the_rules_catch_what_they_are_for(self):
        for text in ["Coming soon", "Wireframe · Coming soon", "Loft is coming soon.", "Pipe\n(soon)", "Soon"]:
            self.assertRegex(text, SOON)
        for text in ["unsupported_reference: Concentric1", "face#1674 is lost", "at rev {}", "by recipe digest"]:
            self.assertRegex(text, INTERNAL)
        for text in ["Try again soon after the edit", "Reverse the direction", "No pinned commands", "Revision {}"]:
            self.assertNotRegex(text, SOON)
            self.assertNotRegex(text, INTERNAL)
        for text in ["Fillets here are not supported yet.", "This cannot be previewed yet"]:
            self.assertRegex(text, YET)
        self.assertNotRegex("This part is not saved yet", YET)
        self.assertRegex("The kernel could not cut this plane.", ENGINE)
        roadmap = "## Phase 6: a\n| 6.1 x |\n### Later\n| 6.2 x |\n## Phase 7: b\n### Old, closed\n| 7.1 y |\n### New\n| 7.2 y |\n"
        self.assertEqual(open_steps(roadmap), {"7.2"})

    def test_the_scan_reads_literals_where_they_are(self):
        source = 'fn f() {\n    ui.label("Not checked here");\n    x.expect("checked above");\n' \
                 '    log::debug!("proof pending");\n    m["proof"];\n    // a proven comment\n}\n'
        found = [(source.count("\n", 0, at) + 1, text) for at, text, frames in literals(source) if not skipped(frames)]
        self.assertEqual(found, [(2, "Not checked here")])


if __name__ == "__main__":
    unittest.main()


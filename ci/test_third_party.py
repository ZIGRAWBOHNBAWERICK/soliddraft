"""Every library the packages ship whose licence asks for more than a name is in THIRD-PARTY.md.

A licence that can be taken as MIT or another one of that kind is covered by Cargo.lock naming
the library. The others, such as Apache-2.0 alone, BSD, ISC, Unicode or MPL, ask for their
notice to travel with the program.
"""
import json
import pathlib
import re
import subprocess
import unittest

ROOT = pathlib.Path(__file__).resolve().parent.parent
NAME_ONLY = {"MIT", "MIT-0", "0BSD", "Unlicense", "CC0-1.0", "Zlib", "BSL-1.0"}
# What each package is built from, for each system it is built for.
BUILDS = [("soliddraft-app", "x86_64-unknown-linux-gnu"), ("soliddraft-app", "x86_64-pc-windows-msvc"),
          ("soliddraft-app", "aarch64-apple-darwin"), ("soliddraft-web", "wasm32-unknown-unknown")]
OWN = ("soliddraft", "catallax")


def name_is_enough(expression):
    """Whether one way of taking `expression` asks for nothing beyond the name."""
    words = re.findall(r"\(|\)|[^\s()/]+|/", expression)

    def either():
        value = both()
        while words and words[0] in ("OR", "/"):
            words.pop(0)
            value = both() or value
        return value

    def both():
        value = one()
        while words and words[0] == "AND":
            words.pop(0)
            value = one() and value
        return value

    def one():
        word = words.pop(0)
        if word == "(":
            value = either()
            words.pop(0)
            return value
        if words and words[0] == "WITH":
            del words[:2]
        return word in NAME_ONLY

    return either()


def cargo(*args):
    return subprocess.check_output(["cargo", *args, "--locked"], cwd=ROOT, text=True)


class ThirdPartyTests(unittest.TestCase):
    def test_a_licence_is_read_as_its_expression_says(self):
        for expression in ("MIT", "MIT OR Apache-2.0", "Apache-2.0/MIT", "Zlib OR Apache-2.0 OR MIT"):
            self.assertTrue(name_is_enough(expression), expression)
        for expression in ("Apache-2.0", "BSD-3-Clause", "MIT AND BSD-3-Clause",
                           "(MIT OR Apache-2.0) AND Unicode-3.0", "Apache-2.0 WITH LLVM-exception"):
            self.assertFalse(name_is_enough(expression), expression)

    def test_every_shipped_library_that_asks_for_a_notice_is_listed(self):
        shipped = set()
        for package, target in BUILDS:
            for line in cargo("tree", "-p", package, "--target", target, "-e", "normal", "--prefix", "none",
                              "-f", "{p}").splitlines():
                if found := re.match(r"(\S+) v(\S+)", line):
                    shipped.add(found.groups())
        listed = (ROOT / "THIRD-PARTY.md").read_text()
        missing = sorted(
            f"{p['name']} {p['version']} ({p['license']})"
            for p in json.loads(cargo("metadata", "--format-version", "1"))["packages"]
            if (p["name"], p["version"]) in shipped and not p["name"].startswith(OWN)
            and not name_is_enough(p["license"] or "unknown")
            and not re.search(rf"(?<![\w-]){re.escape(p['name'])}(?![\w-])", listed))
        self.assertEqual(missing, [], "add these to THIRD-PARTY.md with their notices")


if __name__ == "__main__":
    unittest.main()

//! Refuses a program that nests too deeply, before anything parses it.
//!
//! The parser, the passes after it and the engine's compiler all call themselves once for
//! each level of a program and have no limit of their own, so 4 KB of brackets can use up
//! the stack. This reads the program's marks and words once, keeps no tree, and adds up
//! every way one part can sit in another: brackets, template pieces, signs in front,
//! operators in a row, chained calls, `else if`, statements without braces, types.
//! Where it cannot tell, it counts too much rather than too little.

/// How much nesting a program may have, in the units below.
const LIMIT: u32 = 1024;
/// A level that costs the parser many calls, such as a bracket: 256 fit.
const DEEP: u32 = 4;
/// A level that costs it few, such as one more `+ x`: 1024 fit.
const FLAT: u32 = 1;

/// Words that join what is before them to what follows.
const JOINS: [&str; 8] = ["in", "of", "instanceof", "as", "satisfies", "is", "extends", "implements"];

/// Words that something follows: statements, declarations and signs spelled as words.
const OPENS: [&str; 44] = [
    "if",
    "for",
    "while",
    "with",
    "do",
    "try",
    "switch",
    "catch",
    "finally",
    "return",
    "throw",
    "typeof",
    "void",
    "delete",
    "new",
    "await",
    "async",
    "yield",
    "keyof",
    "infer",
    "readonly",
    "unique",
    "asserts",
    "function",
    "class",
    "const",
    "let",
    "var",
    "static",
    "get",
    "set",
    "public",
    "private",
    "protected",
    "interface",
    "type",
    "enum",
    "namespace",
    "module",
    "abstract",
    "declare",
    "import",
    "export",
    "break",
];

/// What the last mark or word leaves open.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Before {
    /// Something must follow it, such as an operator or `if (x)`.
    Open,
    /// It can end a statement, so a word after it can begin the next.
    Ended,
}

/// One bracket that is open, or the whole program.
struct Level {
    closes: u8,
    /// The nesting outside it, its own bracket included.
    outside: u32,
    /// The nesting of the statement or list item it is at.
    here: u32,
    /// Angle brackets open in that statement. They may be comparisons.
    angles: u32,
    /// A `;` came last. Only `else` goes on from there.
    stopped: bool,
    /// `if (`, `for (` and the like: a statement follows the bracket that closes it.
    heads: bool,
}

struct Reader<'s> {
    source: &'s [u8],
    at: usize,
    levels: Vec<Level>,
    before: Before,
    /// The last word, while nothing has come after it.
    word: &'s str,
    /// The last mark was a dot, so a word is a name.
    named: bool,
}

/// The place of the first part that is nested too deeply, in bytes, if there is one.
pub(crate) fn too_deep(source: &str) -> Option<usize> {
    let mut reader = Reader {
        source: source.as_bytes(),
        at: 0,
        levels: vec![Level { closes: 0, outside: 0, here: 0, angles: 0, stopped: false, heads: false }],
        before: Before::Open,
        word: "",
        named: false,
    };
    while reader.at < reader.source.len() {
        let start = reader.at;
        reader.step(source);
        let level = reader.level();
        if level.outside + level.here > LIMIT {
            return Some(start);
        }
    }
    None
}

fn in_word(letter: char) -> bool {
    letter.is_ascii_alphanumeric()
        || matches!(letter, '_' | '$' | '#' | '\\')
        || !letter.is_ascii() && !letter.is_whitespace() && letter != '\u{feff}'
}

impl<'s> Reader<'s> {
    fn level(&mut self) -> &mut Level {
        self.levels.last_mut().expect("the program itself is never closed")
    }

    fn peek(&self, ahead: usize) -> u8 {
        self.source.get(self.at + ahead).copied().unwrap_or(0)
    }

    fn deeper(&mut self, by: u32) {
        self.level().here += by;
    }

    fn fresh(&mut self) {
        let level = self.level();
        (level.here, level.angles, level.stopped) = (0, 0, false);
    }

    /// A value or a word begins here. After something that can end a statement, or after
    /// a `;`, it is the next statement.
    fn begins(&mut self) {
        if self.before == Before::Ended || self.level().stopped {
            self.fresh();
        }
    }

    /// A sign or an operator: something follows it.
    fn joins(&mut self, by: u32, length: usize) {
        if self.level().stopped {
            self.fresh();
        }
        self.deeper(by);
        self.at += length;
        self.before = Before::Open;
    }

    fn open(&mut self, closes: u8, length: usize) {
        let heads = closes == b')' && matches!(self.word, "if" | "for" | "while" | "with" | "switch" | "catch");
        let level = self.level();
        let outside = level.outside + level.here + DEEP;
        self.levels.push(Level { closes, outside, here: 0, angles: 0, stopped: false, heads });
        self.at += length;
        self.before = Before::Open;
    }

    fn close(&mut self) {
        let heads = self.level().heads;
        if self.levels.len() > 1 {
            self.levels.pop();
        }
        self.deeper(FLAT);
        self.at += 1;
        self.before = if heads { Before::Open } else { Before::Ended };
    }

    /// The text of a template, up to its end or its next `${`.
    fn template(&mut self) {
        while self.at < self.source.len() {
            match self.peek(0) {
                b'\\' => self.at += 2,
                b'`' => {
                    self.at += 1;
                    break;
                }
                b'$' if self.peek(1) == b'{' => return self.open(b'`', 2),
                _ => self.at += 1,
            }
        }
        self.before = Before::Ended;
    }

    /// Text up to `end` on the same line, past any `[...]` when it is a pattern.
    fn quoted(&mut self, end: u8) {
        self.at += 1;
        let mut in_set = false;
        while self.at < self.source.len() {
            let byte = self.peek(0);
            self.at += 1;
            match byte {
                b'\\' => self.at += 1,
                b'\n' => break,
                b'[' if end == b'/' => in_set = true,
                b']' if end == b'/' => in_set = false,
                _ if byte == end && !in_set => break,
                _ => {}
            }
        }
        self.before = Before::Ended;
    }

    fn read_word(&mut self, source: &'s str) {
        let rest = &source[self.at..];
        let word = &rest[..rest.find(|letter| !in_word(letter)).unwrap_or(rest.len())];
        self.at += word.len();
        let after = std::mem::replace(&mut self.word, word);
        if std::mem::take(&mut self.named) {
            self.before = Before::Ended;
        } else if word == "else" {
            self.level().stopped = false;
            self.deeper(DEEP);
            self.before = Before::Open;
        } else if matches!(word, "case" | "default") {
            self.fresh();
            self.before = Before::Open;
        } else if JOINS.contains(&word) && (self.before == Before::Ended || word == "extends") {
            self.deeper(DEEP);
            self.before = Before::Open;
        } else if OPENS.contains(&word) && !(word == "const" && after == "as") {
            self.begins();
            self.deeper(DEEP);
            self.before = Before::Open;
            if word == "await" && after == "for" {
                self.word = after;
            }
        } else {
            self.begins();
            self.before = Before::Ended;
        }
    }

    /// Reads one mark, word, text, number or comment.
    fn step(&mut self, source: &'s str) {
        let byte = self.peek(0);
        let next = self.peek(1);
        let letter = source[self.at..].chars().next().unwrap_or(' ');
        if letter.is_whitespace() || letter == '\u{feff}' {
            self.at += letter.len_utf8();
            return;
        }
        if byte == b'/' && next == b'/' {
            while self.at < self.source.len() && self.peek(0) != b'\n' {
                self.at += 1;
            }
            return;
        }
        if byte == b'/' && next == b'*' {
            self.at = source.as_bytes()[self.at + 2..]
                .windows(2)
                .position(|two| two == b"*/")
                .map_or(self.source.len(), |end| self.at + end + 4);
            return;
        }
        if in_word(letter) {
            return self.read_word(source);
        }
        let ended = self.before == Before::Ended;
        self.named = false;
        match byte {
            b'"' | b'\'' => {
                self.begins();
                self.quoted(byte);
            }
            b'`' => {
                if self.level().stopped {
                    self.fresh();
                }
                self.deeper(FLAT);
                self.at += 1;
                self.template();
            }
            b'}' if self.level().closes == b'`' => {
                self.levels.pop();
                self.at += 1;
                self.template();
            }
            b'(' | b'[' | b'{' => {
                // A block after a block is the next statement.
                let block = byte == b'{' && ended && self.source[..self.at].trim_ascii_end().ends_with(b"}");
                if self.level().stopped || block {
                    self.fresh();
                }
                self.open(if byte == b'(' { b')' } else { byte + 2 }, 1);
            }
            b')' | b']' | b'}' => self.close(),
            b';' => {
                self.level().stopped = true;
                self.at += 1;
                self.before = Before::Open;
            }
            b',' => {
                let level = self.level();
                (level.here, level.stopped) = (level.angles * DEEP, false);
                self.at += 1;
                self.before = Before::Open;
            }
            b'.' if next == b'.' => self.joins(DEEP, 2),
            b'.' if next.is_ascii_digit() && !ended => self.at += 1,
            b'.' => {
                self.joins(FLAT, 1);
                self.named = true;
            }
            b'?' if next == b'.' => {
                self.joins(FLAT, 2);
                self.named = true;
            }
            b'?' if next == b'?' => self.joins(FLAT, 2),
            b'/' if !ended => {
                self.begins();
                self.quoted(b'/');
            }
            b'+' | b'-' if next == byte => {
                self.joins(DEEP, 2);
                self.before = if ended { Before::Ended } else { Before::Open };
            }
            // A value that is said not to be null.
            b'!' if ended && next != b'=' => {
                self.joins(DEEP, 1);
                self.before = Before::Ended;
            }
            b'<' if !matches!(next, b'=' | b'<') => {
                self.joins(DEEP, 1);
                self.level().angles += 1;
            }
            b'>' if self.level().angles > 0 => {
                self.level().angles -= 1;
                self.at += 1;
                self.before = Before::Ended;
            }
            b'*' if next == b'*' => self.joins(DEEP, 2),
            // Comparisons and arithmetic in a row.
            b'=' | b'!' if next == b'=' => self.joins(FLAT, if self.peek(2) == b'=' { 3 } else { 2 }),
            b'&' | b'|' if next == byte => self.joins(FLAT, 2),
            b'+' | b'-' | b'*' | b'/' | b'%' | b'&' | b'|' | b'^' | b'<' | b'>' if ended && next != b'=' => {
                self.joins(FLAT, 1);
            }
            // Signs in front, `=`, `=>`, `? :`, labels and whatever else there is.
            b'=' if next == b'>' => self.joins(DEEP, 2),
            _ => self.joins(DEEP, 1),
        }
        self.word = "";
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_form_of_nesting_counts() {
        for (open, middle, close) in [
            ("(", "1", ")"),
            ("[", "1", "]"),
            ("{", "", "}"),
            ("{ a: ", "1", " }"),
            ("`${", "1", "}`"),
            ("f(", "1", ")"),
            ("- ", "1", ""),
            ("!", "1", ""),
            ("typeof ", "1", ""),
            ("await ", "1", ""),
            ("new ", "A", ""),
            ("1+", "1", ""),
            ("a = ", "1", ""),
            ("a ** ", "1", ""),
            ("a ? b : ", "1", ""),
            ("a => ", "1", ""),
            ("() => { return ", "1", "}"),
            ("function f() { ", "", "}"),
            ("class extends ", "A", " {}"),
            ("if (x) {} else ", "x", ""),
            ("if (x) y; else ", "x", ""),
            ("if (x) y\nelse ", "x", ""),
            ("if (x) ", "x", ""),
            ("for (;;) ", "x", ""),
            ("while (x) ", "x", ""),
            ("do ", "x", "; while (x)"),
            ("a: ", "x", ""),
            ("", "a", ".b"),
            ("", "a", "?.b"),
            ("", "a", "()"),
            ("", "a", "[0]"),
            ("", "a", "``"),
            ("", "a", "!"),
            ("", "a", " as any"),
            ("let a: A<", "B", ">;"),
            ("A<b, ", "B", ">"),
            ("keyof ", "B", ""),
            ("typeof\u{2003}", "1", ""),
            ("A extends B ? C : ", "B", ""),
            ("a, (", "1", ")"),
            ("/* ( */ (", "1", ")"),
        ] {
            let nested = |levels: usize| format!("{}{middle}{}", open.repeat(levels), close.repeat(levels));
            assert_eq!(too_deep(&nested(20)), None, "{open} {close}");
            assert!(too_deep(&nested(2000)).is_some(), "{open} {close}");
        }
    }

    #[test]
    fn a_long_program_is_not_a_deep_one() {
        for line in [
            "const a = f(1)\n",
            "part.hole({ face: top, points: [[1, 2], [3, 4]], diameter: 9 });\n",
            "if (a) { b() } else if (c) { d() } else { e() }\n",
            "if (a) b(); else c();\n",
            "for (const x of xs) { if (x < 3) f(x) }\n",
            "interface A { x: number\n y?: Array<string> }\n",
            "let n: Array<number> = [1, 2]\n",
            "function f(a: number): number { return a / 2 + b[0] / 3 }\n",
            "x = /[(/]((/.test(y)\n",
            "s = `a ${b} ( ${c}`\n",
            "s = \"((((\" + '[[' // ((((\n",
            "/* (((( */ type T = 'a' | 'b'\n",
            "switch (a) { case 1: f(); break; case 2: case 3: g() }\n",
            "x++\n",
            "v = a!.b as const\n",
            "class A { b = 1; c() {} get d() { return 1 } }\n",
            "{ a() }\n",
            "f(...xs, ..é)\n",
        ] {
            assert_eq!(too_deep(&line.repeat(3000)), None, "{line}");
        }
        assert_eq!(too_deep(&format!("const a = [{}];", "[1, -2, { b: 3 }], ".repeat(20_000))), None);
        assert_eq!(too_deep(&format!("const a = 0{};", " + 1".repeat(900))), None);
        assert_eq!(too_deep("\"unfinished"), None);
        assert_eq!(too_deep("`unfinished ${"), None);
        assert_eq!(too_deep(")))}}}]]]"), None);
        assert_eq!(too_deep("é = 'é' /*"), None);
    }
}

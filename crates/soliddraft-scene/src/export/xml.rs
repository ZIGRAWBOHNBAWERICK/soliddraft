//! A small XML tree: enough to take a robot file apart, add to it and write it again,
//! keeping names with prefixes as they are.

use std::fmt::Write as _;

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

/// How deep what a file adds to a robot may nest. An export nests as deep as its robot's
/// longest chain, so a file read back may nest this much deeper than that.
pub(super) const DEEPEST: usize = 256;

/// One element.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct El {
    pub(super) tag: String,
    pub(super) attrs: Vec<(String, String)>,
    pub(super) kids: Vec<Node>,
}

/// What an element holds.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Node {
    El(El),
    Text(String),
    Comment(String),
}

impl El {
    pub(super) fn new(tag: &str) -> El {
        El { tag: tag.to_owned(), ..El::default() }
    }

    pub(super) fn attr(&self, key: &str) -> Option<&str> {
        self.attrs.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }

    pub(super) fn set(&mut self, key: &str, value: impl Into<String>) {
        let value = value.into();
        match self.attrs.iter_mut().find(|(k, _)| k == key) {
            Some(a) => a.1 = value,
            None => self.attrs.push((key.to_owned(), value)),
        }
    }

    /// Removes an attribute and returns it.
    pub(super) fn take(&mut self, key: &str) -> Option<String> {
        let at = self.attrs.iter().position(|(k, _)| k == key)?;
        Some(self.attrs.remove(at).1)
    }

    pub(super) fn elements(&self) -> impl Iterator<Item = &El> {
        self.kids.iter().filter_map(|n| match n {
            Node::El(e) => Some(e),
            _ => None,
        })
    }

    pub(super) fn elements_mut(&mut self) -> impl Iterator<Item = &mut El> {
        self.kids.iter_mut().filter_map(|n| match n {
            Node::El(e) => Some(e),
            _ => None,
        })
    }

    pub(super) fn child(&self, tag: &str) -> Option<&El> {
        self.elements().find(|e| e.tag == tag)
    }

    /// The first child called `tag`, made if there is none.
    pub(super) fn child_mut(&mut self, tag: &str) -> &mut El {
        let at = match self.kids.iter().position(|n| matches!(n, Node::El(e) if e.tag == tag)) {
            Some(at) => at,
            None => {
                self.kids.push(Node::El(El::new(tag)));
                self.kids.len() - 1
            }
        };
        match &mut self.kids[at] {
            Node::El(e) => e,
            _ => unreachable!("an element was found or made there"),
        }
    }

    pub(super) fn push(&mut self, child: El) {
        self.kids.push(Node::El(child));
    }

    /// Its text, trimmed, when it holds only text.
    pub(super) fn text(&self) -> Option<&str> {
        match self.kids.as_slice() {
            [Node::Text(t)] => Some(t.trim()),
            _ => None,
        }
    }

    pub(super) fn set_text(&mut self, text: impl Into<String>) {
        self.kids = vec![Node::Text(text.into())];
    }

    /// How many elements deep it nests, itself counted.
    pub(super) fn depth(&self) -> usize {
        1 + self.elements().map(El::depth).max().unwrap_or(0)
    }

    /// Whether it has no attribute and no content.
    pub(super) fn is_bare(&self) -> bool {
        self.attrs.is_empty() && self.kids.is_empty()
    }

    fn write(&self, out: &mut String, depth: usize) {
        let pad = "  ".repeat(depth);
        let _ = write!(out, "{pad}<{}", self.tag);
        for (k, v) in &self.attrs {
            let _ = write!(out, " {k}=\"{}\"", super::escape(v));
        }
        if self.kids.is_empty() {
            out.push_str("/>\n");
        } else if self.kids.iter().all(|n| matches!(n, Node::Text(_))) {
            out.push('>');
            for n in &self.kids {
                if let Node::Text(t) = n {
                    out.push_str(&text_escape(t));
                }
            }
            let _ = writeln!(out, "</{}>", self.tag);
        } else {
            out.push_str(">\n");
            for n in &self.kids {
                match n {
                    Node::El(e) => e.write(out, depth + 1),
                    Node::Text(t) => {
                        let _ = writeln!(out, "{pad}  {}", text_escape(t.trim()));
                    }
                    Node::Comment(c) => {
                        let _ = writeln!(out, "{pad}  <!--{c}-->");
                    }
                }
            }
            let _ = writeln!(out, "{pad}</{}>", self.tag);
        }
    }

    /// The element as text.
    pub(super) fn to_xml(&self) -> String {
        let mut out = String::new();
        self.write(&mut out, 0);
        out
    }
}

fn text_escape(s: &str) -> String {
    s.chars().map(super::xml_char).collect::<String>().replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// A file: what comes before its root element, and the root.
pub(super) struct Doc {
    pub(super) before: Vec<String>,
    pub(super) root: El,
}

impl Doc {
    pub(super) fn to_xml(&self) -> String {
        let mut out = String::new();
        for line in &self.before {
            out.push_str(line);
            out.push('\n');
        }
        self.root.write(&mut out, 0);
        out
    }
}

fn start(e: &BytesStart<'_>) -> Result<El, String> {
    let utf8 = |b: &[u8]| String::from_utf8(b.to_vec()).map_err(|e| e.to_string());
    let mut el = El::new(&utf8(e.name().as_ref())?);
    for a in e.attributes() {
        let a = a.map_err(|e| e.to_string())?;
        let value = a.normalized_value(quick_xml::XmlVersion::Implicit1_0).map_err(|e| e.to_string())?;
        el.attrs.push((utf8(a.key.as_ref())?, value.into_owned()));
    }
    Ok(el)
}

fn add_text(el: &mut El, text: &str) {
    match el.kids.last_mut() {
        Some(Node::Text(t)) => t.push_str(text),
        _ => el.kids.push(Node::Text(text.to_owned())),
    }
}

/// Drops the layout between elements.
fn tidy(el: &mut El) {
    if el.kids.iter().any(|n| !matches!(n, Node::Text(_))) {
        el.kids.retain(|n| !matches!(n, Node::Text(t) if t.trim().is_empty()));
    }
}

/// The tag of a file's root element.
pub(super) fn root_tag(text: &str) -> Result<String, String> {
    let mut reader = Reader::from_str(text);
    loop {
        match reader.read_event().map_err(|e| e.to_string())? {
            Event::Start(e) | Event::Empty(e) => return Ok(start(&e)?.tag),
            Event::Eof => return Err("the file has no element".into()),
            _ => {}
        }
    }
}

/// Reads `text`, refusing one that nests deeper than `deepest`.
pub(super) fn parse(text: &str, deepest: usize) -> Result<Doc, String> {
    let mut reader = Reader::from_str(text);
    // The element being filled is on top; the first stands for the file itself.
    let mut open = vec![El::default()];
    let mut before = Vec::new();
    loop {
        match reader.read_event().map_err(|e| e.to_string())? {
            Event::Start(e) => {
                if open.len() > deepest {
                    return Err("the file nests too deeply".into());
                }
                open.push(start(&e)?);
            }
            Event::Empty(e) => {
                let el = start(&e)?;
                open.last_mut().expect("the file").push(el);
            }
            Event::End(_) => {
                let mut el = open.pop().ok_or("an element closes that never opened")?;
                tidy(&mut el);
                open.last_mut().ok_or("an element closes that never opened")?.push(el);
            }
            Event::Text(t) => {
                let t = t.xml10_content().map_err(|e| e.to_string())?;
                add_text(open.last_mut().expect("the file"), &t);
            }
            Event::CData(t) => {
                let t = t.decode().map_err(|e| e.to_string())?;
                add_text(open.last_mut().expect("the file"), &t);
            }
            Event::GeneralRef(e) => {
                let c = match e.resolve_char_ref().map_err(|e| e.to_string())? {
                    Some(c) => c,
                    None => match e.decode().map_err(|e| e.to_string())?.as_ref() {
                        "amp" => '&',
                        "lt" => '<',
                        "gt" => '>',
                        "quot" => '"',
                        "apos" => '\'',
                        other => return Err(format!("the file uses an entity this cannot read: {other}")),
                    },
                };
                add_text(open.last_mut().expect("the file"), c.encode_utf8(&mut [0; 4]));
            }
            Event::Comment(c) => {
                let c = c.decode().map_err(|e| e.to_string())?.into_owned();
                if open.len() == 1 {
                    before.push(format!("<!--{c}-->"));
                } else {
                    open.last_mut().expect("the file").kids.push(Node::Comment(c));
                }
            }
            Event::Decl(d) => before.push(format!("<?{}?>", String::from_utf8_lossy(&d))),
            Event::PI(_) | Event::DocType(_) => {}
            Event::Eof => break,
        }
    }
    let unclosed = "the file ends inside an element";
    if open.len() != 1 {
        return Err(unclosed.into());
    }
    let root = open.pop().and_then(|file| {
        file.kids.into_iter().find_map(|n| match n {
            Node::El(e) => Some(e),
            _ => None,
        })
    });
    Ok(Doc { before, root: root.ok_or("the file has no element")? })
}

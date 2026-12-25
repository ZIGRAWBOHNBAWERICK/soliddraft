//! The sheet fonts, embedded so text is measured and written the same way by every
//! renderer: Inter, the font the interface already uses, and for the drafting signs it
//! lacks a small subset of Noto's symbol fonts.

use std::sync::OnceLock;

use ttf_parser::{Face, GlyphId};

/// Inter Regular (SIL Open Font License 1.1, `fonts/LICENSE-Inter.txt`).
pub static FONT: &[u8] = include_bytes!("../fonts/Inter-Regular.ttf");

/// The drafting signs Inter lacks, from Noto's symbol fonts (SIL Open Font License 1.1,
/// `fonts/LICENSE-Noto.txt`; built by `fonts/make_drafting_signs.py`).
pub static SIGNS: &[u8] = include_bytes!("../fonts/DraftingSigns.ttf");

/// The font family name renderers ask for.
pub const FONT_FAMILY: &str = "Inter";

/// The family name of the drafting signs, asked for where Inter has no glyph.
pub const SIGNS_FAMILY: &str = "SolidDraft Signs";

/// One of the fonts of a sheet.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SheetFont {
    /// Inter, which text is set in.
    Text,
    /// The drafting signs.
    Signs,
}

impl SheetFont {
    /// Every font, in the order a character is looked for in them.
    pub const ALL: [SheetFont; 2] = [SheetFont::Text, SheetFont::Signs];

    /// The font file.
    pub fn data(self) -> &'static [u8] {
        match self {
            SheetFont::Text => FONT,
            SheetFont::Signs => SIGNS,
        }
    }

    fn face(self) -> &'static Face<'static> {
        static FACES: [OnceLock<Face<'static>>; 2] = [OnceLock::new(), OnceLock::new()];
        FACES[self as usize].get_or_init(|| Face::parse(self.data(), 0).expect("a bundled font parses"))
    }

    /// Font units per em.
    pub fn units_per_em(self) -> u16 {
        self.face().units_per_em()
    }

    /// The advance width of a glyph in font units.
    pub fn advance(self, g: GlyphId) -> u16 {
        self.face().glyph_hor_advance(g).unwrap_or(0)
    }

    /// The font's PostScript name.
    pub fn postscript_name(self) -> String {
        // A font names itself once per platform; only the Unicode records decode.
        self.face()
            .names()
            .into_iter()
            .filter(|n| n.name_id == ttf_parser::name_id::POST_SCRIPT_NAME)
            .find_map(|n| n.to_string())
            .expect("a bundled font is named")
    }

    /// Font-wide metrics in font units: ascender, descender, cap height and bounding box.
    pub fn metrics(self) -> (i16, i16, i16, [i16; 4]) {
        let f = self.face();
        let b = f.global_bounding_box();
        let cap = f.capital_height().unwrap_or(f.ascender());
        (f.ascender(), f.descender(), cap, [b.x_min, b.y_min, b.x_max, b.y_max])
    }
}

/// Characters no font has, drawn with a look-alike one has.
fn substitute(c: char) -> char {
    match c {
        '−' => '-',
        _ => c,
    }
}

/// The font and glyph a character is drawn with, with look-alikes for characters the
/// fonts lack and the missing-glyph box for anything else.
pub fn glyph(c: char) -> (SheetFont, GlyphId) {
    let find = |c: char| SheetFont::ALL.into_iter().find_map(|font| Some((font, font.face().glyph_index(c)?)));
    find(c).or_else(|| find(substitute(c))).unwrap_or((SheetFont::Text, GlyphId(0)))
}

/// The width of one line of text at a given height (the font size, in millimetres).
pub fn text_width(text: &str, size: f64) -> f64 {
    let em = |c: char| {
        let (font, g) = glyph(c);
        f64::from(font.advance(g)) / f64::from(font.units_per_em())
    };
    text.chars().map(em).sum::<f64>() * size
}

/// The cap height of the text font as a fraction of its size, for placing text above
/// lines.
pub fn cap_height() -> f64 {
    let (_, _, cap, _) = SheetFont::Text.metrics();
    f64::from(cap) / f64::from(SheetFont::Text.units_per_em())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fonts_have_the_drawing_characters() {
        for c in "Bracket 0123456789 ±°·/X Ø".chars() {
            assert_eq!(glyph(c).0, SheetFont::Text, "{c:?}");
            assert_ne!(glyph(c).1, GlyphId(0), "{c:?}");
        }
        // Drafting and geometric tolerance signs, from whichever font has them.
        for c in "⌀□⌴⌵↧⊥∥∠⌒⌓⌖◎⌭⌯⌰⏥⏤○↗ⓂⓁⒻⓅⓉⓊⒺⒾⓈ⌔⌱⌲⌳∩└✕∨".chars()
        {
            assert_ne!(glyph(c).1, GlyphId(0), "{c:?}");
        }
        assert_eq!(glyph('⌴').0, SheetFont::Signs);
        assert_eq!(SheetFont::Signs.postscript_name(), "SolidDraftSigns-Regular");
        let w = text_width("Bracket", 5.0);
        assert!(w > 15.0 && w < 25.0, "{w}");
        // A sign takes its own width: two are twice one.
        assert!((text_width("⌴⌴", 3.5) - 2.0 * text_width("⌴", 3.5)).abs() < 1e-12);
        assert!(cap_height() > 0.6 && cap_height() < 0.8);
    }
}

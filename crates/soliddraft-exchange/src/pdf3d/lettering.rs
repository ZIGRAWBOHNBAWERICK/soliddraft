//! Callouts beside a 3D model: single-stroke lettering, a frame and a leader, laid out
//! for one saved view.
//!
//! The lettering is the technical kind of ISO 3098 on a grid 4 wide and 6 high, with the
//! x-height at 4 and descenders to -2. The grid and the letter forms are those Catallax
//! draws a STEP file's callouts with, so a callout reads the same in both files.
//!
//! A view's callouts lie on one sheet: a plane square to the line of sight, in front of
//! the whole model as the view sees it, so no lettering is inside or behind the part.
//! Each callout is a framed text with a leader that runs from the frame back to a point
//! of the model. Nothing here chooses that point or the text.

use super::{View, cross, normalized};

/// The strokes of one character on the grid, polylines separated by `;`.
fn glyph(c: char) -> Option<&'static str> {
    Some(match c {
        'A' => "0,0 2,6 4,0;1,3 3,3",
        'B' => "0,0 0,6 3,6 4,5 4,4 3,3 0,3;3,3 4,2 4,1 3,0 0,0",
        'C' => "4,1 3,0 1,0 0,1 0,5 1,6 3,6 4,5",
        'D' => "0,0 0,6 3,6 4,5 4,1 3,0 0,0",
        'E' => "4,0 0,0 0,6 4,6;0,3 3,3",
        'F' => "0,0 0,6 4,6;0,3 3,3",
        'G' => "4,5 3,6 1,6 0,5 0,1 1,0 3,0 4,1 4,3 2,3",
        'H' => "0,0 0,6;4,0 4,6;0,3 4,3",
        'I' => "1,0 3,0;2,0 2,6;1,6 3,6",
        'J' => "0,1 1,0 2,0 3,1 3,6;2,6 4,6",
        'K' => "0,0 0,6;4,6 0,2;1,3 4,0",
        'L' => "0,6 0,0 4,0",
        'M' => "0,0 0,6 2,3 4,6 4,0",
        'N' => "0,0 0,6 4,0 4,6",
        'O' => "1,0 0,1 0,5 1,6 3,6 4,5 4,1 3,0 1,0",
        'P' => "0,0 0,6 3,6 4,5 4,4 3,3 0,3",
        'Q' => "1,0 0,1 0,5 1,6 3,6 4,5 4,1 3,0 1,0;2,2 4,0",
        'R' => "0,0 0,6 3,6 4,5 4,4 3,3 0,3;2,3 4,0",
        'S' => "4,5 3,6 1,6 0,5 0,4 1,3 3,3 4,2 4,1 3,0 1,0 0,1",
        'T' => "0,6 4,6;2,6 2,0",
        'U' => "0,6 0,1 1,0 3,0 4,1 4,6",
        'V' => "0,6 2,0 4,6",
        'W' => "0,6 1,0 2,3 3,0 4,6",
        'X' => "0,0 4,6;0,6 4,0",
        'Y' => "0,6 2,3 4,6;2,3 2,0",
        'Z' => "0,6 4,6 0,0 4,0",
        'a' => "4,4 4,0;4,3 3,4 1,4 0,3 0,1 1,0 3,0 4,1",
        'b' => "0,6 0,0;0,1 1,0 3,0 4,1 4,3 3,4 1,4 0,3",
        'c' => "4,3 3,4 1,4 0,3 0,1 1,0 3,0 4,1",
        'd' => "4,6 4,0;4,3 3,4 1,4 0,3 0,1 1,0 3,0 4,1",
        'e' => "0,2 4,2 4,3 3,4 1,4 0,3 0,1 1,0 3,0 4,1",
        'f' => "1,0 1,5 2,6 3,6;0,4 3,4",
        'g' => "4,4 4,-1 3,-2 1,-2 0,-1;4,3 3,4 1,4 0,3 0,1 1,0 3,0 4,1",
        'h' => "0,6 0,0;0,3 1,4 3,4 4,3 4,0",
        'i' => "2,0 2,4;2,5 2,6",
        'j' => "3,4 3,-1 2,-2 1,-2;3,5 3,6",
        'k' => "0,6 0,0;3,4 0,1;1,2 3,0",
        'l' => "1,6 2,6 2,1 3,0",
        'm' => "0,0 0,4;0,3 1,4 2,3 2,0;2,3 3,4 4,3 4,0",
        'n' => "0,0 0,4;0,3 1,4 3,4 4,3 4,0",
        'o' => "1,0 0,1 0,3 1,4 3,4 4,3 4,1 3,0 1,0",
        'p' => "0,4 0,-2;0,3 1,4 3,4 4,3 4,1 3,0 1,0 0,1",
        'q' => "4,4 4,-2;4,3 3,4 1,4 0,3 0,1 1,0 3,0 4,1",
        'r' => "0,0 0,4;0,3 1,4 3,4",
        's' => "4,3 3,4 1,4 0,3 1,2 3,2 4,1 3,0 1,0 0,1",
        't' => "1,6 1,1 2,0 3,0;0,4 3,4",
        'u' => "0,4 0,1 1,0 3,0 4,1;4,4 4,0",
        'v' => "0,4 2,0 4,4",
        'w' => "0,4 1,0 2,2 3,0 4,4",
        'x' => "0,0 4,4;0,4 4,0",
        'y' => "0,4 2,0;4,4 1,-2",
        'z' => "0,4 4,4 0,0 4,0",
        // A slashed zero, so it differs from O.
        '0' => "1,0 0,1 0,5 1,6 3,6 4,5 4,1 3,0 1,0;1,1 3,5",
        '1' => "1,5 2,6 2,0;1,0 3,0",
        '2' => "0,5 1,6 3,6 4,5 4,4 0,0 4,0",
        '3' => "0,5 1,6 3,6 4,5 4,4 3,3 4,2 4,1 3,0 1,0 0,1;1,3 3,3",
        '4' => "3,0 3,6 0,2 4,2",
        '5' => "4,6 0,6 0,3 3,3 4,2 4,1 3,0 1,0 0,1",
        '6' => "4,5 3,6 1,6 0,5 0,1 1,0 3,0 4,1 4,2 3,3 0,3",
        '7' => "0,6 4,6 1,0",
        '8' => "1,3 0,4 0,5 1,6 3,6 4,5 4,4 3,3 1,3 0,2 0,1 1,0 3,0 4,1 4,2 3,3",
        '9' => "0,1 1,0 3,0 4,1 4,5 3,6 1,6 0,5 0,4 1,3 4,3",
        // The diameter sign, as either character a callout writes it with.
        '\u{d8}' | '\u{2300}' => "1,1 0,2 0,4 1,5 3,5 4,4 4,2 3,1 1,1;0,0 4,6",
        '\u{f8}' => "1,0 0,1 0,3 1,4 3,4 4,3 4,1 3,0 1,0;0,0 4,4",
        '\u{b1}' => "0,4 4,4;2,2 2,6;0,0 4,0",
        '\u{d7}' => "0,1 4,5;0,5 4,1",
        '\u{b0}' => "1,4 0,5 1,6 2,5 1,4",
        '\u{b5}' | '\u{3bc}' => "0,-2 0,4;0,1 1,0 3,0 4,1;4,4 4,0",
        '.' => "1,0 1,1",
        ',' => "1,1 1,0 0,-1",
        ':' => "1,0 1,1;1,3 1,4",
        ';' => "1,3 1,4;1,1 1,0 0,-1",
        '!' => "1,6 1,2;1,0 1,1",
        '?' => "0,5 1,6 3,6 4,5 4,4 2,3 2,2;2,0 2,1",
        '\'' => "1,6 1,4",
        '"' => "1,6 1,4;3,6 3,4",
        '(' => "2,-1 1,1 1,4 2,6",
        ')' => "2,-1 3,1 3,4 2,6",
        '[' => "3,-1 1,-1 1,6 3,6",
        ']' => "1,-1 3,-1 3,6 1,6",
        '|' => "1,-1 1,6",
        '/' => "0,0 4,6",
        '\\' => "0,6 4,0",
        '+' => "0,3 4,3;2,1 2,5",
        // The en dash of a range, such as an edge break's.
        '-' | '\u{2212}' | '\u{2013}' => "0,3 4,3",
        // The circled letters of a material condition or a projected zone.
        '\u{24c1}' => "1,0 0,1 0,5 1,6 3,6 4,5 4,1 3,0 1,0;1,4 1,2 3,2",
        '\u{24c2}' => "1,0 0,1 0,5 1,6 3,6 4,5 4,1 3,0 1,0;1,2 1,4 2,3 3,4 3,2",
        '\u{24c5}' => "1,0 0,1 0,5 1,6 3,6 4,5 4,1 3,0 1,0;1,1 1,5 2,5 3,4 2,3 1,3",
        '=' => "0,2 4,2;0,4 4,4",
        '_' => "0,-1 4,-1",
        '<' => "4,5 0,3 4,1",
        '>' => "0,5 4,3 0,1",
        '*' => "2,1 2,5;0,2 4,4;0,4 4,2",
        '#' => "1,0 1,6;3,0 3,6;0,2 4,2;0,4 4,4",
        '%' => "0,0 4,6;0,5 1,6 2,5 1,4 0,5;2,1 3,2 4,1 3,0 2,1",
        '&' => "4,0 1,4 1,5 2,6 3,5 3,4 0,2 0,1 1,0 2,0 4,2",
        '^' => "0,4 2,6 4,4",
        '~' => "0,3 1,4 3,2 4,3",
        ' ' => "",
        _ => return None,
    })
}

/// How far the pen moves after a character, in grid steps.
fn advance(c: char) -> f32 {
    match c {
        '.' | ',' | ':' | ';' | '!' | '\'' | '|' | ' ' | '\u{b0}' => 4.0,
        _ => 6.0,
    }
}

/// A character the lettering does not draw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NoGlyph {
    /// The character.
    pub character: char,
}

/// Polylines in a plane, in millimetres.
pub type Strokes = Vec<Vec<[f32; 2]>>;

/// The strokes of one line of text with capitals `height` tall, its baseline starting
/// at the origin, and the line's width.
pub fn line(text: &str, height: f32) -> Result<(Strokes, f32), NoGlyph> {
    let unit = height / 6.0;
    let mut strokes = Vec::new();
    let mut pen = 0.0_f32;
    for c in text.chars() {
        let drawn = glyph(c).ok_or(NoGlyph { character: c })?;
        for stroke in drawn.split(';').filter(|stroke| !stroke.is_empty()) {
            let points = stroke
                .split(' ')
                .map(|point| {
                    let (x, y) = point.split_once(',').expect("a glyph point is x,y");
                    let at = |text: &str| text.parse::<f32>().expect("a glyph coordinate") * unit;
                    [pen + at(x), at(y)]
                })
                .collect();
            strokes.push(points);
        }
        pen += advance(c) * unit;
    }
    // The last character's trailing space is not part of the line.
    Ok((strokes, (pen - 2.0 * unit).max(0.0)))
}

/// The sheet a view's callouts lie on, with coordinates in millimetres from where the
/// line of sight meets it.
#[derive(Clone, Copy, Debug)]
pub struct Sheet {
    eye: [f64; 3],
    forward: [f64; 3],
    right: [f64; 3],
    up: [f64; 3],
    depth: f64,
    parallel: bool,
    /// Half the side of the square of the sheet the view shows.
    pub half: f64,
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

impl Sheet {
    /// The sheet for `view` in front of a model inside `bounds`. `None` for a camera
    /// that sees nothing: no direction, an up direction along it, or no extent.
    pub fn in_front(view: &View<'_>, bounds: ([f32; 3], [f32; 3])) -> Option<Sheet> {
        let eye = view.eye_mm.map(f64::from);
        let sight: [f64; 3] = std::array::from_fn(|i| f64::from(view.target_mm[i]) - eye[i]);
        let (forward, distance) = normalized(sight)?;
        let (right, _) = normalized(cross(sight, view.up.map(f64::from)))?;
        let up = cross(right, forward);
        let (low, high) = (bounds.0.map(f64::from), bounds.1.map(f64::from));
        let corners = (0..8).map(|n| std::array::from_fn(|i| if n >> i & 1 == 0 { low[i] } else { high[i] }));
        let nearest = corners
            .map(|corner: [f64; 3]| dot(std::array::from_fn(|i| corner[i] - eye[i]), forward))
            .fold(f64::INFINITY, f64::min);
        let diagonal = dot(std::array::from_fn(|i| high[i] - low[i]), std::array::from_fn(|i| high[i] - low[i])).sqrt();
        let parallel = view.parallel_height_mm.is_some();
        // In front of the nearest corner. A perspective eye inside the bounds keeps the
        // sheet a tenth of the way to what it looks at.
        let mut depth = nearest - 0.02 * diagonal.max(1.0);
        if !parallel && depth < 0.1 * distance {
            depth = 0.1 * distance;
        }
        let half = match view.parallel_height_mm {
            Some(height) => f64::from(height) / 2.0,
            None => depth * (f64::from(view.fov_degrees).to_radians() / 2.0).tan(),
        };
        (half.is_finite() && half > 0.0 && depth.is_finite()).then_some(Sheet {
            eye,
            forward,
            right,
            up,
            depth,
            parallel,
            half,
        })
    }

    /// Where the view sees a point of the model on the sheet.
    pub fn sees(&self, point: [f32; 3]) -> [f64; 2] {
        let from_eye: [f64; 3] = std::array::from_fn(|i| f64::from(point[i]) - self.eye[i]);
        let scale = if self.parallel { 1.0 } else { self.depth / dot(from_eye, self.forward).max(1e-9) };
        [dot(from_eye, self.right) * scale, dot(from_eye, self.up) * scale]
    }

    /// The point of the sheet at its coordinates.
    pub fn point(&self, [x, y]: [f64; 2]) -> [f32; 3] {
        std::array::from_fn(|i| {
            (self.eye[i] + self.forward[i] * self.depth + self.right[i] * x + self.up[i] * y) as f32
        })
    }

    /// The unit normal of the sheet, towards the eye.
    pub fn facing(&self) -> [f32; 3] {
        self.forward.map(|along| -along as f32)
    }
}

/// One callout to draw: its text and the point of the model its leader ends on.
#[derive(Clone, Copy, Debug)]
pub struct Label<'a> {
    /// The text, one or more lines.
    pub text: &'a str,
    /// The point of the model the leader ends on, in millimetres.
    pub anchor: [f32; 3],
}

/// A callout drawn for one view.
#[derive(Clone, Debug, PartialEq)]
pub struct Drawn {
    /// The leader, the frame and the lettering, in millimetres. The first point of the
    /// first polyline is the point of the model the leader ends on.
    pub strokes: Vec<Vec<[f32; 3]>>,
    /// The frame on the sheet, as its low and high corners in the sheet's coordinates.
    pub frame: ([f64; 2], [f64; 2]),
}

/// What the layout decided for a view: the sheet, the height of a capital and each
/// callout, in the order of the labels.
#[derive(Clone, Debug)]
pub struct Layout {
    /// The sheet the callouts lie on.
    pub sheet: Sheet,
    /// The height of a capital letter in millimetres.
    pub capital_mm: f32,
    /// One drawing per label.
    pub drawn: Vec<Drawn>,
}

/// A label's lines as strokes, and the size of the frame around them.
type Lettered = (Vec<Strokes>, [f64; 2]);

fn lettered(label: &Label<'_>, capital: f32) -> Result<Lettered, NoGlyph> {
    let (pad, pitch) = (f64::from(capital) * 0.7, f64::from(capital) * 1.7);
    let mut lines = Vec::new();
    let mut width = 0.0_f32;
    for text in label.text.lines() {
        let (strokes, line_width) = line(text, capital)?;
        width = width.max(line_width);
        lines.push(strokes);
    }
    let size = [f64::from(width) + 2.0 * pad, lines.len().max(1) as f64 * pitch + pad];
    Ok((lines, size))
}

/// Lays out and draws the callouts of one view. The callouts stand in two columns, at
/// the left and the right of what the view shows, each beside the half of the part its
/// point is seen in and in the order the points are seen from top to bottom, so no two
/// frames lie over each other and few leaders cross. A view with more callouts than its
/// height takes draws them all smaller. The error is a label's index and the first
/// character of it the lettering does not draw.
pub fn callouts(
    view: &View<'_>,
    bounds: ([f32; 3], [f32; 3]),
    labels: &[Label<'_>],
) -> Result<Layout, (usize, NoGlyph)> {
    let sheet = Sheet::in_front(view, bounds).ok_or((0, NoGlyph { character: ' ' }))?;
    let centre = sheet.sees(std::array::from_fn(|i| (bounds.0[i] + bounds.1[i]) / 2.0));
    let seen: Vec<[f64; 2]> = labels.iter().map(|label| sheet.sees(label.anchor)).collect();
    // Left of the middle of the part goes left. The fuller column then gives the points
    // nearest the middle to the other until the two differ by one at most.
    let mut left: Vec<usize> = (0..labels.len()).filter(|index| seen[*index][0] < centre[0]).collect();
    let mut right: Vec<usize> = (0..labels.len()).filter(|index| seen[*index][0] >= centre[0]).collect();
    loop {
        let (more, fewer) = if left.len() > right.len() { (&mut left, &mut right) } else { (&mut right, &mut left) };
        if more.len() - fewer.len() <= 1 {
            break;
        }
        let nearest = (0..more.len())
            .min_by(|a, b| (seen[more[*a]][0] - centre[0]).abs().total_cmp(&(seen[more[*b]][0] - centre[0]).abs()))
            .expect("the fuller column has a label");
        fewer.push(more.remove(nearest));
    }
    for column in [&mut left, &mut right] {
        column.sort_by(|a, b| seen[*b][1].total_cmp(&seen[*a][1]).then(a.cmp(b)));
    }

    // A capital is a thirty-second of half the view. If a column is then taller than the
    // view, everything is drawn smaller by as much as makes it fit.
    let mut capital = (sheet.half / 32.0) as f32;
    let mut lettering = Vec::with_capacity(labels.len());
    for _ in 0..2 {
        lettering.clear();
        for (index, label) in labels.iter().enumerate() {
            lettering.push(lettered(label, capital).map_err(|missing| (index, missing))?);
        }
        let gap = f64::from(capital) * 0.6;
        let tallest = [&left, &right]
            .map(|column| column.iter().map(|index| lettering[*index].1[1] + gap).sum::<f64>())
            .into_iter()
            .fold(0.0, f64::max);
        let room = 2.0 * sheet.half - 2.0 * gap;
        if tallest <= room {
            break;
        }
        capital *= (room / tallest) as f32 * 0.98;
    }
    let pad = f64::from(capital) * 0.7;
    let pitch = f64::from(capital) * 1.7;
    let gap = f64::from(capital) * 0.6;
    let inside = sheet.half - gap;

    let mut frames = vec![([0.0; 2], [0.0; 2]); labels.len()];
    for (column, at_left) in [(&left, true), (&right, false)] {
        let height: f64 = column.iter().map(|index| lettering[*index].1[1] + gap).sum::<f64>() - gap;
        // The column stands level with its points, as far as the view has room.
        let level = column.iter().map(|index| seen[*index][1]).sum::<f64>() / column.len().max(1) as f64;
        let mut top = (level + height / 2.0).clamp((-inside + height).min(inside), inside);
        for index in column {
            let size = lettering[*index].1;
            let low_x = if at_left { -inside } else { (inside - size[0]).max(-inside) };
            frames[*index] = ([low_x, top - size[1]], [low_x + size[0], top]);
            top -= size[1] + gap;
        }
    }

    let mut drawn = Vec::with_capacity(labels.len());
    for (index, label) in labels.iter().enumerate() {
        let (low, high) = frames[index];
        let at = seen[index];
        let join = [at[0].clamp(low[0], high[0]), at[1].clamp(low[1], high[1])];
        let mut strokes = vec![
            vec![label.anchor, sheet.point(join)],
            [[low[0], low[1]], [high[0], low[1]], [high[0], high[1]], [low[0], high[1]], [low[0], low[1]]]
                .map(|corner| sheet.point(corner))
                .to_vec(),
        ];
        for (row, line_strokes) in lettering[index].0.iter().enumerate() {
            // Lines read downward from the top of the frame.
            let baseline = high[1] - pad * 0.6 - (row as f64 + 1.0) * pitch + (pitch - f64::from(capital));
            for stroke in line_strokes {
                strokes.push(
                    stroke
                        .iter()
                        .map(|[x, y]| sheet.point([low[0] + pad + f64::from(*x), baseline + f64::from(*y)]))
                        .collect(),
                );
            }
        }
        drawn.push(Drawn { strokes, frame: frames[index] });
    }
    Ok(Layout { sheet, capital_mm: capital, drawn })
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOP: View<'static> = View {
        name: "Top",
        eye_mm: [30.0, 20.0, 200.0],
        target_mm: [30.0, 20.0, 0.0],
        up: [0.0, 1.0, 0.0],
        fov_degrees: 38.0,
        parallel_height_mm: None,
    };
    const BOUNDS: ([f32; 3], [f32; 3]) = ([0.0, 0.0, 0.0], [60.0, 40.0, 30.0]);

    fn overlaps(a: ([f64; 2], [f64; 2]), b: ([f64; 2], [f64; 2]), gap: f64) -> bool {
        a.0[0] < b.1[0] + gap && b.0[0] < a.1[0] + gap && a.0[1] < b.1[1] + gap && b.0[1] < a.1[1] + gap
    }

    #[test]
    fn every_character_a_callout_writes_has_strokes_on_the_grid() {
        let text = "ABCDEFGHIJKLMNOPQRSTUVWXYZ abcdefghijklmnopqrstuvwxyz 0123456789 \u{d8}\u{2300}\u{b1}\u{d7}\u{b0}\u{2013}\u{24c1}\u{24c2}\u{24c5} .,:;!?'\"()[]|/+-=_<>*#%&";
        let (strokes, width) = line(text, 6.0).unwrap();
        assert!(width > 400.0);
        for stroke in &strokes {
            assert!(stroke.len() >= 2, "a stroke is a line: {stroke:?}");
            for [x, y] in stroke {
                assert!((-2.0..=6.0).contains(y) && *x >= 0.0 && x.fract() == 0.0 && y.fract() == 0.0, "{x},{y}");
            }
        }
        // A capital of 3 mm puts the grid at half a millimetre.
        assert_eq!(line("L", 3.0).unwrap(), (vec![vec![[0.0, 3.0], [0.0, 0.0], [2.0, 0.0]]], 2.0));
        assert_eq!(line("Ra 1.6 \u{2713}", 3.0), Err(NoGlyph { character: '\u{2713}' }));
    }

    #[test]
    fn callouts_stand_clear_of_each_other_in_front_of_the_model() {
        let labels = [
            Label { text: "\u{d8}8 H7", anchor: [30.0, 21.0, 15.0] },
            Label { text: "Ra 1.6", anchor: [30.0, 21.0, 15.0] },
            Label { text: "Position \u{d8}0.05 A|B|C", anchor: [30.0, 21.0, 15.0] },
            Label { text: "\u{d8}4 THRU\nC'SINK \u{d8}8 \u{d7} 90\u{b0}", anchor: [10.0, 12.0, 5.0] },
            Label { text: "Datum A", anchor: [30.0, 20.0, 0.0] },
        ];
        // Fourteen callouts, several on one point, as the bracket's top view has them.
        let labels: Vec<Label<'_>> = labels.iter().cycle().take(14).copied().collect();
        let layout = callouts(&TOP, BOUNDS, &labels).unwrap();
        assert_eq!(layout.drawn.len(), labels.len());
        // The sheet is above the top of the part, towards the eye, square to the sight.
        assert_eq!(layout.sheet.facing(), [0.0, 0.0, 1.0]);
        for (drawn, label) in layout.drawn.iter().zip(labels.iter()) {
            assert_eq!(drawn.strokes[0][0], label.anchor, "the leader ends on the model");
            for point in drawn.strokes.iter().skip(1).flatten() {
                assert!(point[2] > 30.0, "the lettering is in front of the part: {point:?}");
            }
            let (low, high) = drawn.frame;
            assert!(low[0] >= -layout.sheet.half && high[0] <= layout.sheet.half, "{:?}", drawn.frame);
            assert!(low[1] >= -layout.sheet.half && high[1] <= layout.sheet.half, "{:?}", drawn.frame);
        }
        for (index, one) in layout.drawn.iter().enumerate() {
            for other in &layout.drawn[index + 1..] {
                assert!(!overlaps(one.frame, other.frame, 0.0), "{:?} lies over {:?}", one.frame, other.frame);
            }
        }
        // More callouts than the view's height takes at full size are all drawn, smaller.
        let many: Vec<Label<'_>> = labels.iter().cycle().take(60).copied().collect();
        let crowded = callouts(&TOP, BOUNDS, &many).unwrap();
        assert!(crowded.capital_mm < layout.capital_mm);
        for (index, one) in crowded.drawn.iter().enumerate() {
            assert!(one.frame.0[1] >= -crowded.sheet.half && one.frame.1[1] <= crowded.sheet.half);
            for other in &crowded.drawn[index + 1..] {
                assert!(!overlaps(one.frame, other.frame, 0.0));
            }
        }
        // The same point is seen at the same place whatever its depth in a parallel view.
        let parallel = View { parallel_height_mm: Some(80.0), ..TOP };
        let sheet = Sheet::in_front(&parallel, BOUNDS).unwrap();
        assert_eq!(sheet.sees([40.0, 25.0, 0.0]), sheet.sees([40.0, 25.0, 30.0]));
        assert_eq!(sheet.half, 40.0);
        // A character without strokes is named with the label it is in.
        let odd = [Label { text: "Ra 1.6", anchor: [0.0; 3] }, Label { text: "\u{2713}", anchor: [0.0; 3] }];
        assert_eq!(callouts(&TOP, BOUNDS, &odd).unwrap_err(), (1, NoGlyph { character: '\u{2713}' }));
    }
}

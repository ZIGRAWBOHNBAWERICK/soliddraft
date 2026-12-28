//! Whole journeys through a drawing: a small block away from the origin is drawn from each side,
//! folded, cut, magnified, cropped and broken; dimensions, notes, callouts, balloons, the parts
//! list and the title block are put on the sheet; and the SVG, DXF and PDF files are read back to
//! see that every line, text and size is where the paper should have it.

#[path = "support/mod.rs"]
mod support;

use kurbo::{BezPath, Shape};
use soliddraft_drawing::assembly::BomRow;
use soliddraft_drawing::display::{layout_sheet, scale_text};
use soliddraft_drawing::export::{self, Format, PdfInfo};
use soliddraft_drawing::measure::{self, Pick};
use soliddraft_drawing::{
    Accuracy, AlignAxis, Anchor, Annotation, AnnotationId, AnnotationKind, AnnotationState, Attach, Boundary, Break,
    Command, ContentHash, Curve2, CurveKind, DimValue, Dimension, DimensionKind, DimensionSet, DocKind, DocRef,
    DocumentId, Drawing, DrawingMeta, EntityKind, EntityRef, FoldDirection, HiddenLines, LinearOrientation, NewDrawing,
    Orientation, Part, PartIndex, RevisionRow, Scale, SetKind, StyleOverrides, Table, TableKind, TangentEdges,
    Template, TemplateId, Tolerance, UndoStack, View, ViewDisplay, ViewGeometry, ViewId, ViewKind, ViewScale, apply,
    derived,
};
use soliddraft_kernel_api::drawing::StandardView;
use soliddraft_kernel_api::pmi::FitClass;
use soliddraft_kernel_api::{Point2, Vec3};
use support::BoxKernel;

type Xy = (f64, f64);
/// The ends of a stroke, its layer, its width and its dashes.
type Stroke = ((Xy, Xy), &'static str, f64, &'static [f64]);

const FIRST: ViewId = ViewId(1);
/// The block every kernel journey draws: 10 by 6 by 4, away from the origin.
const LOW: Vec3 = Vec3::new(20.0, 30.0, 50.0);
const HIGH: Vec3 = Vec3::new(30.0, 36.0, 54.0);
/// A place with room all round on an A3 and an ANSI B sheet.
const MIDDLE: Point2 = Point2 { u: 200.0, v: 160.0 };
const SOLID: &[f64] = &[];
const HIDDEN: &[f64] = &[3.0, 1.5];
const CENTRE: &[f64] = &[8.0, 1.5, 1.5, 1.5];
const PHANTOM: &[f64] = &[8.0, 1.5, 1.5, 1.5, 1.5, 1.5];

fn near(a: f64, b: f64, within: f64) -> bool {
    (a - b).abs() <= within
}

fn at(a: Xy, b: Xy, within: f64) -> bool {
    near(a.0, b.0, within) && near(a.1, b.1, within)
}

fn block(k: &BoxKernel) -> Part<'_> {
    Part {
        geometry: Box::new(k.geometry(k.add("block", LOW, HIGH))),
        digest: ContentHash::of_bytes(b"block 10 6 4"),
        dimensions: Vec::new(),
        namer: None,
        preview: false,
        source: Default::default(),
        requirements: Default::default(),
    }
}

fn model() -> DocRef {
    DocRef::new(DocumentId::new(), DocKind::Part, "block.json", ContentHash::of_bytes(b""))
}

/// A drawing of the block with one view, at a sheet scale.
fn drawn(part: &Part, template: &str, view: StandardView, scale: Scale) -> Drawing {
    let new = NewDrawing {
        template: Template::by_id(template).unwrap(),
        views: vec![view],
        model: model(),
        meta: DrawingMeta::default(),
        hidden: HiddenLines::Removed,
        model_items: false,
        centre_marks: false,
        requirements: false,
        scale: Some(scale),
    };
    soliddraft_drawing::make_drawing(part, &new).unwrap().drawing
}

fn run(d: &mut Drawing, part: &Part, c: Command) {
    UndoStack::new().run(d, &c, Some(part)).unwrap_or_else(|e| panic!("{}: {e}", c.name()));
}

/// The box around the visible lines of a view, in view millimetres.
fn extent(view: &View) -> [f64; 4] {
    view.geometry
        .curves
        .iter()
        .filter(|c| c.visible)
        .map(|c| c.path.bounding_box())
        .fold([f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY], |b, r| {
            [b[0].min(r.x0), b[1].min(r.y0), b[2].max(r.x1), b[3].max(r.y1)]
        })
}

#[track_caller]
fn assert_box(found: [f64; 4], expected: [f64; 4], what: &str) {
    assert!(found.iter().zip(expected).all(|(a, b)| near(*a, b, 0.05)), "{what}: {found:?}, not {expected:?}");
}

// Small readers of the three files.

/// One straight stroke on the paper, in millimetres with Y up.
#[derive(Debug)]
struct Seg {
    layer: String,
    a: Xy,
    b: Xy,
    width: f64,
    dash: Vec<f64>,
}

/// One text with where its baseline starts.
#[derive(Debug)]
struct Word {
    text: String,
    at: Xy,
    size: f64,
}

#[derive(Default, Debug)]
struct Page {
    segs: Vec<Seg>,
    words: Vec<Word>,
    paper: Xy,
}

impl Page {
    /// Whether the page has this stroke, drawn either way round. PDF strokes have no layer.
    fn has(&self, (a, b): (Xy, Xy), layer: &str, width: f64, dash: &[f64]) -> bool {
        self.segs.iter().any(|s| {
            (at(s.a, a, 0.005) && at(s.b, b, 0.005) || at(s.a, b, 0.005) && at(s.b, a, 0.005))
                && (s.layer.is_empty() || s.layer == layer)
                && near(s.width, width, 0.001)
                && s.dash.len() == dash.len()
                && s.dash.iter().zip(dash).all(|(x, y)| near(*x, *y, 0.001))
        })
    }

    fn words(&self, text: &str) -> Vec<Xy> {
        self.words.iter().filter(|w| w.text == text).map(|w| w.at).collect()
    }

    /// Where the only copy of a text is.
    #[track_caller]
    fn word(&self, text: &str) -> Xy {
        let found = self.words(text);
        assert_eq!(found.len(), 1, "{text:?} is written once: {:?}", self.words);
        found[0]
    }

    /// Texts to be read inside [x0, y0, x1, y1]. A blank one shows nothing.
    fn inside(&self, [x0, y0, x1, y1]: [f64; 4]) -> Vec<&str> {
        self.words
            .iter()
            .filter(|w| !w.text.trim().is_empty() && (x0..=x1).contains(&w.at.0) && (y0..=y1).contains(&w.at.1))
            .map(|w| w.text.as_str())
            .collect()
    }
}

fn attribute<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    let key = format!(" {name}=\"");
    let from = line.find(&key)? + key.len();
    line[from..].split('"').next()
}

fn number(line: &str, name: &str) -> f64 {
    attribute(line, name).unwrap().trim_end_matches("mm").parse().unwrap()
}

fn read_svg(d: &Drawing, sheet: usize) -> Page {
    let bytes = export::bytes(&layout_sheet(d, sheet), Format::Svg, "").unwrap();
    let text = String::from_utf8(bytes).unwrap();
    let mut page = Page::default();
    let mut layer = String::new();
    for line in text.lines() {
        if line.starts_with("<svg") {
            page.paper = (number(line, "width"), number(line, "height"));
        } else if line.starts_with("<g") {
            layer = attribute(line, "id").unwrap().to_owned();
        } else if line.starts_with("<text") {
            let shown = line.split_once('>').unwrap().1.strip_suffix("</text>").unwrap();
            let shown = shown.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&amp;", "&");
            let at = (number(line, "x"), page.paper.1 - number(line, "y"));
            page.words.push(Word { text: shown, at, size: number(line, "font-size") });
        } else if line.starts_with("<path") && attribute(line, "stroke") != Some("none") {
            let width = number(line, "stroke-width");
            let dash: Vec<f64> = attribute(line, "stroke-dasharray")
                .map(|d| d.split(' ').map(|v| v.parse().unwrap()).collect())
                .unwrap_or_default();
            let (mut command, mut numbers) = ('M', Vec::new());
            let (mut start, mut last) = ((0.0, 0.0), (0.0, 0.0));
            for token in attribute(line, "d").unwrap().split(' ') {
                let value = token.trim_start_matches(|c: char| c.is_ascii_alphabetic());
                if value.len() < token.len() {
                    command = token.chars().next().unwrap();
                    numbers.clear();
                }
                let mut stroke = |a, b| page.segs.push(Seg { layer: layer.clone(), a, b, width, dash: dash.clone() });
                if command == 'Z' {
                    stroke(last, start);
                    continue;
                }
                numbers.push(value.parse::<f64>().unwrap());
                let need = match command {
                    'M' | 'L' => 2,
                    'Q' => 4,
                    _ => 6,
                };
                if numbers.len() == need {
                    let p = (numbers[need - 2], page.paper.1 - numbers[need - 1]);
                    match command {
                        'M' => start = p,
                        'L' => stroke(last, p),
                        _ => {}
                    }
                    last = p;
                    numbers.clear();
                }
            }
        }
    }
    page
}

/// One DXF record: its type, the section it is in and its group codes.
struct Record {
    kind: String,
    section: String,
    pairs: Vec<(i32, String)>,
}

impl Record {
    fn text(&self, code: i32) -> &str {
        self.pairs.iter().find(|p| p.0 == code).map_or("", |p| p.1.trim())
    }

    fn all(&self, code: i32) -> Vec<f64> {
        self.pairs.iter().filter(|p| p.0 == code).map(|p| p.1.trim().parse().unwrap()).collect()
    }

    fn value(&self, code: i32) -> f64 {
        *self.all(code).first().unwrap_or_else(|| panic!("{} has no group {code}", self.kind))
    }

    fn point(&self, code: i32) -> Xy {
        (self.value(code), self.value(code + 10))
    }
}

fn read_dxf(d: &Drawing, sheet: usize) -> Vec<Record> {
    let bytes = export::bytes(&layout_sheet(d, sheet), Format::Dxf, "").unwrap();
    let text = String::from_utf8(bytes).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    let mut out: Vec<Record> = Vec::new();
    let mut section = String::new();
    for pair in lines.chunks(2) {
        let (code, value): (i32, &str) = (pair[0].trim().parse().unwrap(), pair[1]);
        if code == 0 {
            out.push(Record { kind: value.trim().to_owned(), section: section.clone(), pairs: Vec::new() });
        } else if let Some(last) = out.last_mut() {
            if last.kind == "SECTION" && code == 2 {
                section = value.trim().to_owned();
            }
            last.pairs.push((code, value.to_owned()));
        }
    }
    out
}

fn entities<'a>(records: &'a [Record], kind: &str) -> Vec<&'a Record> {
    records.iter().filter(|r| r.section == "ENTITIES" && r.kind == kind).collect()
}

/// The strokes and texts of a DXF, each stroke with the dashes of its layer's line type.
fn dxf_page(records: &[Record]) -> Page {
    let named = |kind: &str, name: &str| records.iter().find(|r| r.kind == kind && r.text(2) == name);
    let mut page = Page::default();
    for e in entities(records, "LINE") {
        let layer = named("LAYER", e.text(8)).unwrap();
        let dash = named("LTYPE", layer.text(6)).map(|l| l.all(49).iter().map(|v| v.abs()).collect());
        page.segs.push(Seg {
            layer: e.text(8).to_owned(),
            a: e.point(10),
            b: e.point(11),
            width: e.value(370) / 100.0,
            dash: dash.unwrap_or_default(),
        });
    }
    for e in entities(records, "TEXT") {
        page.words.push(Word { text: e.text(1).to_owned(), at: e.point(10), size: e.value(40) });
    }
    page
}

fn read_pdf(bytes: &[u8]) -> Vec<Page> {
    let pdf = lopdf::Document::load_mem(bytes).unwrap();
    let mut pages = Vec::new();
    for id in pdf.get_pages().into_values() {
        let mut page = Page::default();
        let media = pdf.get_dictionary(id).unwrap().get(b"MediaBox").unwrap().as_array().unwrap();
        let mm = |i: usize| f64::from(media[i].as_float().unwrap()) * 25.4 / 72.0;
        page.paper = (mm(2), mm(3));
        let fonts = pdf.get_page_fonts(id).unwrap();
        let mut encoding = None;
        let (mut width, mut dash) = (0.0, Vec::new());
        let (mut start, mut last, mut pending) = ((0.0, 0.0), (0.0, 0.0), Vec::new());
        for op in lopdf::content::Content::decode(&pdf.get_page_content(id)).unwrap().operations {
            let v = |i: usize| f64::from(op.operands[i].as_float().unwrap());
            match op.operator.as_str() {
                // The content is written in millimetres: 72 points to the inch of 25.4 mm.
                "cm" => assert!(near(v(0), 72.0 / 25.4, 1e-4) && near(v(3), 72.0 / 25.4, 1e-4)),
                "w" => width = v(0),
                "d" => {
                    let list = op.operands[0].as_array().unwrap();
                    dash = list.iter().map(|o| f64::from(o.as_float().unwrap())).collect();
                }
                "m" => {
                    start = (v(0), v(1));
                    last = start;
                }
                "l" => {
                    pending.push((last, (v(0), v(1))));
                    last = (v(0), v(1));
                }
                "c" => last = (v(4), v(5)),
                "h" => {
                    pending.push((last, start));
                    last = start;
                }
                "S" => page.segs.extend(pending.drain(..).map(|(a, b)| Seg {
                    layer: String::new(),
                    a,
                    b,
                    width,
                    dash: dash.clone(),
                })),
                "f" => pending.clear(),
                "Tm" => page.words.push(Word { text: String::new(), at: (v(4), v(5)), size: 0.0 }),
                "Tf" => {
                    encoding = Some(fonts[op.operands[0].as_name().unwrap()].get_font_encoding(&pdf).unwrap());
                    page.words.last_mut().unwrap().size = v(1);
                }
                "Tj" => {
                    let run = op.operands[0].as_str().unwrap();
                    let run = lopdf::Document::decode_text(encoding.as_ref().unwrap(), run).unwrap();
                    page.words.last_mut().unwrap().text.push_str(&run);
                }
                _ => {}
            }
        }
        pages.push(page);
    }
    pages
}

// A view made by hand, for what a kernel of boxes has none of: a hole, a fillet, a tangent edge.

fn entity(feature: &str, ordinal: u32) -> EntityRef {
    EntityRef::new(EntityKind::Edge, feature, feature, ordinal, Vec3::ZERO, 1.0)
}

fn curve(path: BezPath, source: EntityRef) -> Curve2 {
    Curve2 {
        path,
        ends: None,
        source,
        visible: true,
        uncertain: false,
        kind: CurveKind::Edge,
        tangent: false,
        accuracy: Accuracy::Exact,
    }
}

fn straight(a: Xy, b: Xy) -> BezPath {
    let mut p = BezPath::new();
    p.move_to(a);
    p.line_to(b);
    p
}

fn circle(centre: Xy, radius: f64) -> BezPath {
    kurbo::Circle::new(centre, radius).to_path(1e-3)
}

fn arc(centre: Xy, radius: f64, from_deg: f64, sweep_deg: f64) -> BezPath {
    kurbo::Arc::new(centre, (radius, radius), from_deg.to_radians(), sweep_deg.to_radians(), 0.0).to_path(1e-3)
}

fn hand_view(d: &Drawing, id: ViewId, position: Point2, scale: ViewScale, curves: Vec<Curve2>) -> View {
    let mut view = View {
        id,
        kind: ViewKind::Base { orientation: Orientation::Standard { view: StandardView::Front } },
        position,
        alignment: None,
        scale,
        display: ViewDisplay { hidden: HiddenLines::Visible, tangent: TangentEdges::Phantom, ..Default::default() },
        excluded_from_update: false,
        geometry: ViewGeometry {
            source_digest: d.model.pinned.as_str().to_owned(),
            curves,
            catallax: true,
            ..Default::default()
        },
        label: None,
        crop: None,
        broken_out: Vec::new(),
        exploded: false,
        breaks: Vec::new(),
        half: None,
        placed: Default::default(),
    };
    view.geometry.bbox = extent(&view);
    view
}

/// A 10 by 4 plate at 2:1 with its middle at (100, 120) on an A3 sheet: a hole of radius 1.5 at
/// (3, 0.5) from the middle, a fillet of radius 1 at the top left, a hidden line and a tangent one.
fn plate() -> Drawing {
    let mut d = Drawing::new(model(), &Template::by_id("iso-a3").unwrap());
    let mut curves: Vec<Curve2> = [
        ((-10.0, -4.0), (10.0, -4.0)),
        ((10.0, -4.0), (10.0, 4.0)),
        ((10.0, 4.0), (-8.0, 4.0)),
        ((-10.0, 2.0), (-10.0, -4.0)),
        ((-5.0, -4.0), (-5.0, 4.0)),
        ((-10.0, -2.0), (10.0, -2.0)),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (a, b))| curve(straight(a, b), entity("plate", i as u32)))
    .collect();
    curves[4].visible = false;
    curves[5].tangent = true;
    curves.push(curve(circle((6.0, 1.0), 3.0), entity("hole", 0)));
    curves.push(curve(arc((-8.0, 2.0), 2.0, 90.0, 90.0), entity("fillet", 0)));
    let view = hand_view(&d, FIRST, Point2::new(100.0, 120.0), ViewScale::Custom { factor: 2.0 }, curves);
    d.sheets[0].views.push(view);
    d
}

/// Puts an annotation on the first view, its anchors and text in view millimetres.
fn annotate(d: &mut Drawing, body: AnnotationKind, anchors: &[(EntityRef, Attach, Xy)], placement: Xy) -> AnnotationId {
    let id = d.next_annotation_id();
    d.sheets[0].annotations.push(Annotation {
        id,
        view: FIRST,
        body,
        anchors: anchors
            .iter()
            .map(|(entity, attach, p)| Anchor {
                entity: entity.clone(),
                attach: *attach,
                cached: Point2::new(p.0, p.1),
            })
            .collect(),
        placement: Point2::new(placement.0, placement.1),
        style: StyleOverrides::default(),
        state: AnnotationState::Ok,
        source: None,
    });
    id
}

fn linear(orientation: LinearOrientation) -> DimensionKind {
    DimensionKind::Linear { orientation }
}

#[test]
fn each_standard_view_shows_its_own_side_the_right_way_round() {
    let k = BoxKernel::new();
    let part = block(&k);
    let index = PartIndex::build(&part).unwrap();
    // At 2:1: the width and height drawn, and where the corner at the high end of X, Y and Z is.
    for (view, size, corner) in [
        (StandardView::Front, (20.0, 8.0), (10.0, 4.0)),
        (StandardView::Back, (20.0, 8.0), (-10.0, 4.0)),
        (StandardView::Top, (20.0, 12.0), (10.0, 6.0)),
        (StandardView::Bottom, (20.0, 12.0), (10.0, -6.0)),
        (StandardView::Right, (12.0, 8.0), (6.0, 4.0)),
        (StandardView::Left, (12.0, 8.0), (-6.0, 4.0)),
    ] {
        let d = drawn(&part, "iso-a3", view, Scale::new(2, 1));
        let (w, h) = (size.0 / 2.0, size.1 / 2.0);
        assert_box(extent(&d.sheets[0].views[0]), [-w, -h, w, h], view.name());
        let ctx = derived::context(&d, &part, &index, FIRST).unwrap();
        let p = ctx.xf.point(HIGH);
        assert!(at((p.u, p.v), corner, 1e-6), "{}: the high corner is at {p:?}", view.name());
    }
    // The isometric eye is at (1, -1, 1): sheet X is (1, 1, 0) / √2 and sheet Y (-1, 1, 2) / √6.
    let d = drawn(&part, "iso-a3", StandardView::Isometric, Scale::new(2, 1));
    let (w, h) = ((10.0 + 6.0) / 2f64.sqrt(), (10.0 + 6.0 + 2.0 * 4.0) / 6f64.sqrt());
    assert_box(extent(&d.sheets[0].views[0]), [-w, -h, w, h], "isometric");
}

#[test]
fn folded_views_sit_on_the_asked_side_and_show_the_face_the_projection_angle_says() {
    let k = BoxKernel::new();
    let part = block(&k);
    let index = PartIndex::build(&part).unwrap();
    use FoldDirection as Fold;
    // Third angle: the view on a side is seen from that side. First angle: from the other one.
    // Each case: the eye and sheet X in third angle, in first angle, and the size at 2:1.
    let (x, y, z) = (Vec3::X, Vec3::Y, Vec3::Z);
    let mut wrong = Vec::new();
    for (fold, side, third, first, size) in [
        (Fold::Right, (1.0, 0.0), (x, y), (-x, -y), (12.0, 8.0)),
        (Fold::Left, (-1.0, 0.0), (-x, -y), (x, y), (12.0, 8.0)),
        (Fold::Up, (0.0, 1.0), (z, x), (-z, x), (20.0, 12.0)),
        (Fold::Down, (0.0, -1.0), (-z, x), (z, x), (20.0, 12.0)),
    ] {
        // The front view is where a new drawing puts it, 25 mm from the frame, and then in the open.
        for (template, (eye, right), open) in
            [("ansi-b", third, false), ("iso-a3", first, false), ("ansi-b", third, true), ("iso-a3", first, true)]
        {
            let mut d = drawn(&part, template, StandardView::Front, Scale::new(2, 1));
            if open {
                run(&mut d, &part, Command::MoveView { view: FIRST, to: MIDDLE });
            }
            let parent = d.sheets[0].views[0].position;
            let (view, ctx) = derived::new_projected(&d, &part, &index, 0, FIRST, fold).unwrap();
            let id = view.id;
            run(&mut d, &part, Command::PlaceView { sheet: 0, view });
            let what = format!("{fold:?} on {template}, in the open: {open}");
            let view = d.view(id).unwrap();
            let (du, dv) = (view.position.u - parent.u, view.position.v - parent.v);
            // Clear of the parent on the asked side and in line with it across that.
            if du * side.0 + dv * side.1 <= 8.0 {
                wrong.push(format!("{what}: moved by {du}, {dv}"));
            }
            assert!(near(du * side.1 + dv * side.0, 0.0, 1e-6), "{what}: moved by {du}, {dv}");
            assert!(ctx.xf.frame.direction.distance(eye) < 1e-9, "{what}: {:?}", ctx.xf.frame);
            assert!(ctx.xf.frame.right.distance(right) < 1e-9, "{what}: {:?}", ctx.xf.frame);
            let (w, h) = (size.0 / 2.0, size.1 / 2.0);
            assert_box(extent(view), [-w, -h, w, h], &what);
            // It keeps to its line when it is moved, until the alignment is taken off.
            let to = Point2::new(view.position.u + 7.0, view.position.v + 5.0);
            let kept = if side.0 == 0.0 { (parent.u, to.v) } else { (to.u, parent.v) };
            run(&mut d, &part, Command::MoveView { view: id, to });
            let p = d.view(id).unwrap().position;
            assert!(at((p.u, p.v), kept, 1e-6), "{what}: slid to {p:?}");
            run(&mut d, &part, Command::BreakAlignment { view: id });
            run(&mut d, &part, Command::MoveView { view: id, to });
            let p = d.view(id).unwrap().position;
            assert!(at((p.u, p.v), (to.u, to.v), 1e-6), "{what}: free at {p:?}");
        }
    }
    assert!(wrong.is_empty(), "on the wrong side of the parent: {wrong:#?}");
    // A pictorial view goes to a free place near the asked corner, so its parent has room all round.
    for (fold, sides) in [
        (Fold::UpLeft, (-1.0, 1.0)),
        (Fold::UpRight, (1.0, 1.0)),
        (Fold::DownLeft, (-1.0, -1.0)),
        (Fold::DownRight, (1.0, -1.0)),
    ] {
        let mut d = drawn(&part, "iso-a3", StandardView::Front, Scale::new(2, 1));
        run(&mut d, &part, Command::MoveView { view: FIRST, to: MIDDLE });
        let parent = d.sheets[0].views[0].position;
        let (view, _) = derived::new_projected(&d, &part, &index, 0, FIRST, fold).unwrap();
        let (du, dv) = (view.position.u - parent.u, view.position.v - parent.v);
        assert!(du * sides.0 > 0.0 && dv * sides.1 > 0.0, "{fold:?}: moved by {du}, {dv}");
    }
}

#[test]
fn a_view_is_drawn_at_the_sheets_scale_or_its_own_and_says_so_when_they_differ() {
    let k = BoxKernel::new();
    let part = block(&k);
    let own = |factor| ViewScale::Custom { factor };
    for (sheet, view, factor, caption) in [
        (Scale::FULL, ViewScale::Sheet, 1.0, None),
        (Scale::new(1, 2), ViewScale::Sheet, 0.5, None),
        (Scale::new(5, 1), ViewScale::Sheet, 5.0, None),
        (Scale::new(1, 2), own(2.0), 2.0, Some("SCALE 2:1")),
        (Scale::new(1, 2), own(0.5), 0.5, None),
        (Scale::new(2, 1), own(0.2), 0.2, Some("SCALE 1:5")),
        (Scale::new(2, 1), own(1.0), 1.0, Some("SCALE 1:1")),
    ] {
        let mut d = drawn(&part, "iso-a3", StandardView::Front, Scale::FULL);
        run(&mut d, &part, Command::SetSheetScale { sheet: 0, scale: sheet });
        run(&mut d, &part, Command::SetViewScale { view: FIRST, scale: view });
        let what = format!("sheet {sheet}, view {view:?}");
        let (w, h) = (5.0 * factor, 2.0 * factor);
        let p = d.sheets[0].views[0].position;
        assert_box(extent(&d.sheets[0].views[0]), [-w, -h, w, h], &what);
        // On paper the visible lines are the four sides around the view's place.
        let page = read_svg(&d, 0);
        let corner = |x: f64, y: f64| (p.u + x * w, p.v + y * h);
        for (a, b) in [
            (corner(-1.0, -1.0), corner(1.0, -1.0)),
            (corner(1.0, -1.0), corner(1.0, 1.0)),
            (corner(1.0, 1.0), corner(-1.0, 1.0)),
            (corner(-1.0, 1.0), corner(-1.0, -1.0)),
        ] {
            assert!(page.has((a, b), "VISIBLE", 0.5, SOLID), "{what}: no side from {a:?} to {b:?}: {:?}", page.segs);
        }
        let said: Vec<&str> = page.words.iter().map(|w| w.text.as_str()).filter(|t| t.starts_with("SCALE ")).collect();
        assert_eq!(said, caption.into_iter().collect::<Vec<_>>(), "{what}");
        // The title block names the sheet's scale, whatever the view's is.
        assert_eq!(page.words(&sheet.to_string()).len(), 1, "{what}");
        // Back to the sheet's scale.
        run(&mut d, &part, Command::SetViewScale { view: FIRST, scale: ViewScale::Sheet });
        let (w, h) = (5.0 * sheet.factor(), 2.0 * sheet.factor());
        assert_box(extent(&d.sheets[0].views[0]), [-w, -h, w, h], &format!("{what}, then the sheet's"));
    }
    for (factor, text, ratio) in [
        (1.0, "1:1", Scale::FULL),
        (4.0, "4:1", Scale::new(4, 1)),
        (0.1, "1:10", Scale::new(1, 10)),
        (2.5, "2.50:1", Scale::new(5, 2)),
        (0.4, "1:2.50", Scale::new(2, 5)),
    ] {
        assert_eq!(scale_text(factor), text);
        assert_eq!(Scale::from_factor(factor), ratio);
    }
}

#[test]
fn a_section_looks_along_its_arrows_and_hatches_the_cut_face() {
    let mut k = BoxKernel::new();
    k.sections = true;
    let part = block(&k);
    let index = PartIndex::build(&part).unwrap();
    // A cut standing up through x = 26, one millimetre right of the middle. Its arrows point
    // left unless flipped, so the eye is on the right; third angle puts the view at the eye.
    let mut wrong = Vec::new();
    let cases = [
        ("ansi-b", false, None, 3.0, -1.0, 1.0),
        ("ansi-b", true, None, 3.0, 1.0, -1.0),
        ("iso-a3", false, Some("ansi31"), 2.5, -1.0, -1.0),
        ("iso-a3", true, None, 3.0, 1.0, 1.0),
    ];
    // The front view is where a new drawing puts it, 25 mm from the frame, and then in the open.
    for ((template, flip, hatch, spacing, arrows, side), open) in
        cases.into_iter().map(|c| (c, false)).chain(cases.into_iter().map(|c| (c, true)))
    {
        let what = format!("{template}, flip {flip}, in the open: {open}");
        let mut d = drawn(&part, template, StandardView::Front, Scale::new(2, 1));
        if open {
            run(&mut d, &part, Command::MoveView { view: FIRST, to: MIDDLE });
        }
        let parent = d.sheets[0].views[0].position;
        let through = Vec3::new(26.0, 30.0, 51.0);
        let line = derived::cutting_line(&d, &part, &index, FIRST, through, false).unwrap();
        // From 6 mm below the view, which is 8 mm tall, to 6 mm above it.
        assert!(at((line[0].u, line[0].v), (2.0, -10.0), 0.01), "{what}: {line:?}");
        assert!(at((line[1].u, line[1].v), (2.0, 10.0), 0.01), "{what}: {line:?}");
        let (mut view, ctx) = derived::new_section(&d, &part, &index, 0, FIRST, line, flip, None).unwrap();
        if let ViewKind::Section { hatch: pattern, .. } = &mut view.kind {
            *pattern = hatch.map(str::to_owned);
        }
        assert!(ctx.xf.frame.direction.distance(Vec3::X * -arrows) < 1e-9, "{what}: {:?}", ctx.xf.frame);
        let id = view.id;
        run(&mut d, &part, Command::PlaceView { sheet: 0, view });
        assert_eq!(d.next_view_label, "B", "{what}");
        let place = d.view(id).unwrap().position;
        if (place.u - parent.u) * side <= 16.0 {
            wrong.push(format!("{what}: at {place:?} beside {parent:?}"));
        }
        assert!(near(place.v, parent.v, 1e-6), "{what}: at {place:?} beside {parent:?}");

        let page = read_svg(&d, 0);
        page.word("SECTION A-A");
        // A letter at each end of the line, on the side the arrows point to. The border's zone
        // letters are smaller.
        let letters: Vec<Xy> = page.words.iter().filter(|w| w.text == "A" && w.size > 5.0).map(|w| w.at).collect();
        assert_eq!(letters.len(), 2, "{what}: {letters:?}");
        for (x, y) in &letters {
            assert!((x - (parent.u + 2.0)) * arrows > 8.0, "{what}: a letter at {x}, {y}");
        }
        assert!((letters[0].1 - parent.v) * (letters[1].1 - parent.v) < 0.0, "{what}: {letters:?}");

        // The cut face is 6 wide and 4 high, hatched once at 45 degrees.
        let records = read_dxf(&d, 0);
        let hatches = entities(&records, "HATCH");
        assert_eq!(hatches.len(), 1, "{what}");
        let (xs, ys) = (hatches[0].all(10), hatches[0].all(20));
        assert!(xs.len() >= 5, "{what}: the elevation point and four corners");
        let span =
            |v: &[f64]| v[1..].iter().fold((f64::INFINITY, f64::NEG_INFINITY), |s, x| (s.0.min(*x), s.1.max(*x)));
        assert!(at(span(&xs), (place.u - 6.0, place.u + 6.0), 0.01), "{what}: {xs:?}");
        assert!(at(span(&ys), (place.v - 4.0, place.v + 4.0), 0.01), "{what}: {ys:?}");
        assert!(near(hatches[0].value(53), 45.0, 1e-6), "{what}");
        assert!(near(hatches[0].value(45).hypot(hatches[0].value(46)), spacing, 1e-5), "{what}");
    }
    assert!(wrong.is_empty(), "on the wrong side of the parent: {wrong:#?}");
}

#[test]
fn details_crops_and_breaks_show_the_asked_piece_and_can_be_taken_back() {
    let k = BoxKernel::new();
    let part = block(&k);
    let index = PartIndex::build(&part).unwrap();
    // At 5:1 the front view reaches 25 mm and 10 mm from its middle.
    let whole = [-25.0, -10.0, 25.0, 10.0];
    let made = || drawn(&part, "iso-a3", StandardView::Front, Scale::new(5, 1));

    // Crops, in the view's own millimetres.
    let mut d = made();
    for (crop, expected) in [
        (Boundary::rectangle(Point2::new(60.0, 30.0), Point2::new(5.0, -30.0)), [5.0, -10.0, 25.0, 10.0]),
        (Boundary::rectangle(Point2::new(-60.0, -30.0), Point2::new(60.0, -3.0)), [-25.0, -10.0, 25.0, -3.0]),
        (Boundary::Circle { center: Point2::new(25.0, 10.0), radius: 4.0 }, [21.0, 6.0, 25.0, 10.0]),
    ] {
        run(&mut d, &part, Command::SetViewCrop { view: FIRST, crop: Some(crop.clone()) });
        assert_box(extent(&d.sheets[0].views[0]), expected, &format!("{crop:?}"));
        run(&mut d, &part, Command::SetViewCrop { view: FIRST, crop: None });
        assert_box(extent(&d.sheets[0].views[0]), whole, "the crop taken off");
    }

    // Breaks: 5 mm of the length is 25 mm on paper, 2 mm of the height 10 mm; 6 mm of each
    // stays as the gap.
    for (axis, from, to, size) in [
        (AlignAxis::Horizontal, Vec3::new(23.0, 30.0, 50.0), Vec3::new(28.0, 30.0, 50.0), (50.0 - 25.0 + 6.0, 20.0)),
        (AlignAxis::Vertical, Vec3::new(20.0, 30.0, 51.0), Vec3::new(20.0, 30.0, 53.0), (50.0, 20.0 - 10.0 + 6.0)),
    ] {
        run(&mut d, &part, Command::SetViewBreaks { view: FIRST, breaks: vec![Break { from, to, axis }] });
        let [x0, y0, x1, y1] = extent(&d.sheets[0].views[0]);
        assert!(at((x1 - x0, y1 - y0), size, 0.05), "{axis:?}: {} by {}", x1 - x0, y1 - y0);
        run(&mut d, &part, Command::SetViewBreaks { view: FIRST, breaks: Vec::new() });
        assert_box(extent(&d.sheets[0].views[0]), whole, "the break taken out");
    }

    // Details about places near the top right corner, which is at (25, 10).
    let square = vec![Point2::new(20.0, 5.0), Point2::new(30.0, 5.0), Point2::new(30.0, 15.0), Point2::new(20.0, 15.0)];
    // The corner is (2, 2) from the circle's middle; the edges leave the circle √(4² - 2²) away.
    let leaves = -(12f64.sqrt());
    for (centre, radius, profile, factor, expected, scale) in [
        ((23.0, 8.0), 4.0, Vec::new(), 2.0, [leaves * 2.0, leaves * 2.0, 4.0, 4.0], "SCALE 10:1"),
        ((23.0, 8.0), 4.0, Vec::new(), 0.4, [leaves * 0.4, leaves * 0.4, 0.8, 0.8], "SCALE 2:1"),
        ((25.0, 10.0), 5.0, square, 3.0, [-15.0, -15.0, 0.0, 0.0], "SCALE 15:1"),
    ] {
        let mut d = made();
        let centre = Point2::new(centre.0, centre.1);
        let (view, _) =
            derived::new_detail(&d, &part, &index, 0, FIRST, centre, radius, profile, factor, None).unwrap();
        let id = view.id;
        run(&mut d, &part, Command::PlaceView { sheet: 0, view });
        assert_box(extent(d.view(id).unwrap()), expected, scale);
        assert_box(extent(d.view(FIRST).unwrap()), whole, "the parent stays whole");
        let page = read_svg(&d, 0);
        page.word("DETAIL A");
        page.word(scale);
        let letters = page.words.iter().filter(|w| w.text == "A" && w.size > 5.0).count();
        assert_eq!(letters, 1, "one letter at the boundary on the parent");
        assert_eq!(d.next_view_label, "B");
    }
}

#[test]
fn picked_lines_and_circles_measure_in_model_millimetres_and_degrees() {
    let d = Drawing::new(model(), &Template::by_id("iso-a3").unwrap());
    let root3 = 3f64.sqrt();
    let curves: Vec<Curve2> = [
        straight((1.0, 2.0), (7.0, 10.0)),
        straight((-10.0, -4.0), (10.0, -4.0)),
        straight((10.0, 8.0), (-10.0, 8.0)),
        straight((0.0, 0.0), (6.0, 6.0 * root3)),
        straight((0.0, 0.0), (-6.0, 6.0 * root3)),
        circle((6.0, 1.0), 3.0),
        circle((-6.0, -4.0), 2.0),
        arc((-8.0, 2.0), 2.5, 90.0, 90.0),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, path)| curve(path, entity("sketch", i as u32)))
    .collect();
    let view = hand_view(&d, FIRST, Point2::new(100.0, 120.0), ViewScale::Custom { factor: 2.0 }, curves);
    let propose = |picks: &[(usize, Option<Attach>)]| {
        let picks: Vec<Pick> =
            picks.iter().map(|(curve, end)| Pick { view: FIRST, curve: *curve, end: *end, at: None }).collect();
        measure::propose(&view, &picks, &[]).unwrap()
    };
    // The view is at 2:1, so each length is half what the paper shows.
    use LinearOrientation::{Aligned, Horizontal, Vertical};
    for (picks, orientation, expected) in [
        (vec![(0, None)], Horizontal, 3.0),
        (vec![(0, None)], Vertical, 4.0),
        (vec![(0, None)], Aligned, 5.0),
        // Two level lines 12 mm apart.
        (vec![(1, None), (2, None)], Vertical, 6.0),
        // The near and far end of the slanted line against the left end of the level one.
        (vec![(0, Some(Attach::Start)), (1, Some(Attach::Start))], Horizontal, 5.5),
        (vec![(0, Some(Attach::End)), (1, Some(Attach::Start))], Horizontal, 8.5),
        (vec![(0, Some(Attach::End)), (1, Some(Attach::Start))], Vertical, 7.0),
        // Centre to centre: 12 across and 5 up, so 13 along.
        (vec![(5, None), (6, None)], Horizontal, 6.0),
        (vec![(5, None), (6, None)], Vertical, 2.5),
        (vec![(5, None), (6, None)], Aligned, 6.5),
    ] {
        let p = propose(&picks);
        assert!(matches!(p.kind, DimensionKind::Linear { .. }) && p.complete, "{picks:?}: {:?}", p.kind);
        assert_eq!(p.anchors.len(), 2, "{picks:?}");
        let found = p.distance(orientation, 2.0);
        assert!(near(found, expected, 1e-3), "{picks:?} {orientation:?}: {found}, not {expected}");
    }
    assert!(!propose(&[(0, Some(Attach::End))]).complete, "one end alone waits for the other");
    let hole = propose(&[(5, None)]);
    assert_eq!(hole.kind, DimensionKind::Diameter);
    assert!(near(hole.radius, 3.0, 0.01) && at((hole.centre.u, hole.centre.v), (6.0, 1.0), 0.01));
    let fillet = propose(&[(7, None)]);
    assert_eq!(fillet.kind, DimensionKind::Radius);
    assert!(near(fillet.radius, 2.5, 0.01) && at((fillet.centre.u, fillet.centre.v), (-8.0, 2.0), 0.01));
    // One line at 60 degrees and one at 120 to the level line; both make 60 with it and each other.
    for picks in [[(1, None), (3, None)], [(1, None), (4, None)], [(3, None), (4, None)]] {
        let p = propose(&picks);
        assert_eq!(p.kind, DimensionKind::Angular, "{picks:?}");
        assert!(near(p.angle, 60.0, 1e-6), "{picks:?}: {}", p.angle);
    }
}

#[test]
fn a_dimension_writes_its_sign_value_tolerance_and_words() {
    let level = linear(LinearOrientation::Horizontal);
    let fit = |s: &str| Tolerance::Fit { class: FitClass::parse(s).unwrap() };
    let value = Dimension::VALUE_TEXT;
    let part_of = |kind, size, precision, tolerance, text: &str| Dimension {
        tolerance,
        text: text.to_owned(),
        ..Dimension::measured(kind, size, precision)
    };
    for (kind, size, precision, tolerance, text, expected) in [
        (level, 25.0, 0, Tolerance::None, value, "25"),
        (linear(LinearOrientation::Vertical), 12.346, 2, Tolerance::None, value, "12.35"),
        (linear(LinearOrientation::Aligned), 12.5, 1, Tolerance::None, value, "12.5"),
        (level, -0.04, 1, Tolerance::None, value, "0.0"),
        (level, 7.0, 0, Tolerance::None, "", "7"),
        (DimensionKind::Ordinate, 8.0, 0, Tolerance::None, value, "8"),
        (DimensionKind::Diameter, 18.0, 0, Tolerance::None, value, "Ø18"),
        (DimensionKind::Radius, 4.5, 1, Tolerance::None, value, "R4.5"),
        (DimensionKind::Angular, 60.0, 0, Tolerance::None, value, "60°"),
        (DimensionKind::Diameter, 9.0, 0, Tolerance::None, "4× <DIM> THRU", "4× Ø9 THRU"),
        (level, 25.0, 0, Tolerance::Basic, value, "25"),
        // A tolerance needs at least one decimal, or as many as the value has.
        (level, 25.0, 0, Tolerance::Symmetric { value: 0.1 }, value, "25 ±0.1"),
        (level, 25.0, 2, Tolerance::Symmetric { value: 0.1 }, value, "25.00 ±0.10"),
        (DimensionKind::Angular, 30.0, 0, Tolerance::Symmetric { value: 0.5 }, value, "30° ±0.5"),
        (level, 25.0, 0, Tolerance::Deviation { upper: 0.2, lower: -0.1 }, value, "25 +0.2/-0.1"),
        (level, 25.0, 0, Tolerance::Deviation { upper: 0.2, lower: 0.0 }, value, "25 +0.2/0"),
        (level, 25.0, 0, Tolerance::Limits { upper: 0.2, lower: -0.1 }, value, "25.2 / 24.9"),
        (DimensionKind::Diameter, 18.0, 0, fit("H7"), value, "Ø18 H7"),
        (DimensionKind::Diameter, 18.0, 0, fit("js6"), value, "Ø18 js6"),
    ] {
        let d = part_of(kind, size, precision, tolerance, text);
        assert_eq!(measure::dimension_text(&d), expected, "{kind:?} {tolerance:?}");
    }
    let chamfer = Dimension { chamfer_angle: Some(45.0), ..Dimension::measured(DimensionKind::Chamfer, 2.0, 0) };
    assert_eq!(measure::dimension_text(&chamfer), "2 × 45°");

    // ASME puts a reference dimension in parentheses, and not one the part requires.
    let asme = &soliddraft_drawing::library::style("asme").symbols;
    let mut d = part_of(DimensionKind::Diameter, 9.0, 0, Tolerance::None, "2X <DIM>");
    assert_eq!(measure::display_text(&d, asme), "(2X Ø9)");
    d.requirement = true;
    assert_eq!(measure::display_text(&d, asme), "2X Ø9");
}

/// ISO 129-1 writes each deviation with its own sign, and one of nothing as a bare 0.
#[test]
fn deviations_on_one_side_of_the_size_keep_their_own_signs() {
    for (upper, lower, expected) in [(0.3, 0.1, "25 +0.3/+0.1"), (-0.1, -0.3, "25 -0.1/-0.3"), (0.0, -0.2, "25 0/-0.2")]
    {
        let d = Dimension {
            tolerance: Tolerance::Deviation { upper, lower },
            ..Dimension::measured(linear(LinearOrientation::Horizontal), 25.0, 0)
        };
        assert_eq!(measure::dimension_text(&d), expected);
    }
}

#[test]
fn every_file_has_the_same_lines_and_notes_at_the_same_place_on_paper() {
    let mut d = plate();
    let corner = (entity("plate", 0), Attach::Start, (-10.0, -4.0));
    let hole = (entity("hole", 0), Attach::Centre, (6.0, 1.0));
    let note = AnnotationKind::Note { text: "first line\nsecond line".into(), leader: vec![Point2::new(-14.0, -9.0)] };
    annotate(&mut d, note, std::slice::from_ref(&corner), (-30.0, -12.0));
    annotate(&mut d, AnnotationKind::Note { text: "no leader".into(), leader: Vec::new() }, &[], (-50.0, 30.0));
    annotate(&mut d, AnnotationKind::CentreMark, std::slice::from_ref(&hole), (6.0, 1.0));
    let ends = [(-3.0, -6.0), (-3.0, 6.0)].map(|p| (entity("plate", 4), Attach::Mid, p));
    annotate(&mut d, AnnotationKind::Centreline, &ends, (0.0, 0.0));
    annotate(&mut d, AnnotationKind::HoleCallout { text: "Ø3 THRU".into() }, std::slice::from_ref(&hole), (18.0, 17.0));
    let balloon = |number: &str| AnnotationKind::Balloon { item: 7, number: number.into(), occurrence: "4".into() };
    let end = (entity("plate", 0), Attach::End, (10.0, -4.0));
    annotate(&mut d, balloon("2.1"), std::slice::from_ref(&end), (40.0, -44.0));
    annotate(&mut d, balloon(""), std::slice::from_ref(&end), (60.0, -4.0));

    let records = read_dxf(&d, 0);
    let pdf = export::bytes(&layout_sheet(&d, 0), Format::Pdf, "").unwrap();
    let files = [("svg", read_svg(&d, 0)), ("dxf", dxf_page(&records)), ("pdf", read_pdf(&pdf).remove(0))];
    // The view's middle is at (100, 120). The hole callout's leader leaves the rim, 3 mm from
    // the hole's middle at (106, 121), towards (118, 137), 20 mm off: a 12, 16, 20 triangle.
    // The first balloon is 30 across and 40 down from its corner, so 50 off; its rim is 4.5 out.
    let strokes: [Stroke; 12] = [
        (((90.0, 116.0), (110.0, 116.0)), "VISIBLE", 0.5, SOLID),
        (((110.0, 116.0), (110.0, 124.0)), "VISIBLE", 0.5, SOLID),
        (((110.0, 124.0), (92.0, 124.0)), "VISIBLE", 0.5, SOLID),
        (((90.0, 122.0), (90.0, 116.0)), "VISIBLE", 0.5, SOLID),
        (((95.0, 116.0), (95.0, 124.0)), "HIDDEN", 0.25, HIDDEN),
        (((90.0, 118.0), (110.0, 118.0)), "PHANTOM", 0.18, PHANTOM),
        (((97.0, 114.0), (97.0, 126.0)), "CENTER", 0.25, CENTRE),
        (((90.0, 116.0), (86.0, 111.0)), "DIMENSION", 0.25, SOLID),
        (((106.0 + 3.0 * 0.6, 121.0 + 3.0 * 0.8), (118.0, 137.0)), "DIMENSION", 0.25, SOLID),
        (((118.0, 137.0), (121.0, 137.0)), "DIMENSION", 0.25, SOLID),
        (((140.0 - 4.5 * 0.6, 76.0 + 4.5 * 0.8), (110.0, 116.0)), "DIMENSION", 0.25, SOLID),
        (((160.0 - 4.5, 116.0), (110.0, 116.0)), "DIMENSION", 0.25, SOLID),
    ];
    for (name, page) in &files {
        for (ends, layer, width, dash) in strokes {
            // A DXF line takes its dashes from its layer, and the centre mark shares CENTER.
            assert!(page.has(ends, layer, width, dash), "{name}: no {layer} line {ends:?}: {:?}", page.segs);
        }
        // Centre mark: a cross 2.5 each way and arms that end 2.5 past the rim, 5.5 out.
        let cross = |a: Xy, b: Xy| page.has((a, b), "CENTER", 0.25, SOLID) || page.has((a, b), "CENTER", 0.25, CENTRE);
        assert!(cross((103.5, 121.0), (108.5, 121.0)) && cross((106.0, 118.5), (106.0, 123.5)), "{name}");
        for (dx, dy) in [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
            let out = |r: f64| (106.0 + dx * r, 121.0 + dy * r);
            assert!(cross(out(4.0), out(5.5)), "{name}: no arm towards {dx}, {dy}");
        }
        // A note's text hangs from its place: letters are 3.5 high and lines 1.7 times that apart.
        assert!(at(page.word("first line"), (70.0, 108.0 - 3.5), 0.005), "{name}");
        assert!(at(page.word("second line"), (70.0, 108.0 - 3.5 - 5.95), 0.005), "{name}");
        assert!(at(page.word("no leader"), (50.0, 150.0 - 3.5), 0.005), "{name}");
        // Item numbers are inside their balloons: the row's own number, or the item's.
        assert_eq!(page.inside([135.5, 71.5, 144.5, 80.5]), ["2.1"], "{name}");
        assert_eq!(page.inside([155.5, 111.5, 164.5, 120.5]), ["7"], "{name}");
        if *name != "dxf" {
            // 1 mm past the 3 mm shoulder, with the middle of the letters at the leader's height.
            assert!(at(page.word("Ø3 THRU"), (122.0, 137.0 - 1.75), 0.005), "{name}");
        }
    }
    // The round lines are true circles and arcs in the DXF.
    let round = |kind: &str| -> Vec<&Record> {
        entities(&records, kind).into_iter().filter(|e| e.text(8) == "VISIBLE").collect()
    };
    let (circles, arcs) = (round("CIRCLE"), round("ARC"));
    assert_eq!((circles.len(), arcs.len()), (1, 1));
    assert!(at(circles[0].point(10), (106.0, 121.0), 0.01) && near(circles[0].value(40), 3.0, 0.01));
    assert!(at(arcs[0].point(10), (92.0, 122.0), 0.01) && near(arcs[0].value(40), 2.0, 0.01));
    assert!(near(arcs[0].value(50), 90.0, 0.1) && near(arcs[0].value(51), 180.0, 0.1));

    // How the hidden and the tangent line are drawn for each choice.
    let (hidden, tangent) = (strokes[4].0, strokes[5].0);
    for (choice, layer) in [
        (HiddenLines::Visible, Some(("HIDDEN", 0.25, HIDDEN))),
        (HiddenLines::Removed, None),
        (HiddenLines::Wireframe, Some(("VISIBLE", 0.5, SOLID))),
    ] {
        for (edges, (tangent_layer, width, dash)) in
            [(TangentEdges::Phantom, ("PHANTOM", 0.18, PHANTOM)), (TangentEdges::Visible, ("VISIBLE", 0.5, SOLID))]
        {
            let display = ViewDisplay { hidden: choice, tangent: edges, ..Default::default() };
            apply(&mut d, &Command::SetViewDisplay { view: FIRST, display }).unwrap();
            let page = read_svg(&d, 0);
            let there = page.segs.iter().any(|s| at(s.a, hidden.0, 0.005) && at(s.b, hidden.1, 0.005));
            assert_eq!(there, layer.is_some(), "{choice:?}");
            assert!(layer.is_none_or(|(l, w, d)| page.has(hidden, l, w, d)), "{choice:?}");
            assert!(page.has(tangent, tangent_layer, width, dash), "{choice:?} {edges:?}");
        }
    }
}

#[test]
fn dxf_dimensions_measure_the_model_from_points_on_the_paper() {
    let mut d = plate();
    let (left, right, top) = ((-10.0, -4.0), (10.0, -4.0), (10.0, 4.0));
    let centre = (6.0, 1.0);
    let edge = |i: u32, attach, p: Xy| (entity("plate", i), attach, p);
    let sized = |kind, value, tolerance| {
        AnnotationKind::Dimension(Dimension { tolerance, ..Dimension::measured(kind, value, 1) })
    };
    // (plus, minus, shown as a tolerance, shown as limits), as DXF dimension styles hold them.
    let diagonal = (8.0f64.powi(2) + 2.5f64.powi(2)).sqrt();
    let cases = [
        (
            sized(linear(LinearOrientation::Horizontal), 10.0, Tolerance::Symmetric { value: 0.3 }),
            vec![edge(0, Attach::Start, left), edge(0, Attach::End, right)],
            (0.0, -20.0),
            (10.0, 0, 0.3, 0.3, 1, 0),
        ),
        (
            sized(linear(LinearOrientation::Vertical), 4.0, Tolerance::Deviation { upper: 0.2, lower: -0.1 }),
            vec![edge(1, Attach::Start, right), edge(1, Attach::End, top)],
            (30.0, 0.0),
            (4.0, 0, 0.2, 0.1, 1, 0),
        ),
        (
            sized(linear(LinearOrientation::Aligned), diagonal, Tolerance::Limits { upper: 0.5, lower: -0.4 }),
            vec![edge(0, Attach::Start, left), (entity("hole", 0), Attach::Centre, centre)],
            (-10.0, 20.0),
            (diagonal, 0, 0.5, 0.4, 0, 1),
        ),
        (
            sized(DimensionKind::Diameter, 3.0, Tolerance::None),
            vec![(entity("hole", 0), Attach::Centre, centre)],
            (20.0, 12.0),
            (3.0, 3, 0.0, 0.0, 0, 0),
        ),
        (
            sized(DimensionKind::Radius, 1.0, Tolerance::None),
            vec![(entity("fillet", 0), Attach::Centre, (-8.0, 2.0))],
            (-20.0, 14.0),
            (1.0, 4, 0.0, 0.0, 0, 0),
        ),
    ];
    for (body, anchors, placement, (value, kind, plus, minus, tolerance, limits)) in cases {
        let what = format!("{body:?}");
        let id = annotate(&mut d, body, &anchors, placement);
        let records = read_dxf(&d, 0);
        let dims = entities(&records, "DIMENSION");
        assert_eq!(dims.len(), 1, "{what}");
        let (dim, on_paper) = (dims[0], |p: Xy| (100.0 + p.0, 120.0 + p.1));
        assert_eq!(dim.text(8), "DIMENSION");
        assert_eq!(dim.value(70) as i32 % 8, kind, "{what}");
        let style = records.iter().find(|r| r.kind == "DIMSTYLE" && r.text(2) == dim.text(3)).unwrap();
        // The paper shows twice the size, and the style's factor halves it again.
        assert!(near(dim.value(42), value * 2.0, 1e-6), "{what}: {}", dim.value(42));
        assert!(near(style.value(144), 0.5, 1e-9), "{what}: {}", style.value(144));
        let points = match kind {
            0 => (dim.point(13), dim.point(14)),
            _ => (dim.point(10), dim.point(15)),
        };
        if kind == 0 {
            assert!(at(points.0, on_paper(anchors[0].2), 1e-3), "{what}: {points:?}");
            assert!(at(points.1, on_paper(anchors[1].2), 1e-3), "{what}: {points:?}");
        } else if kind == 3 {
            // Both ends are on the rim, on either side of the middle.
            let middle = ((points.0.0 + points.1.0) / 2.0, (points.0.1 + points.1.1) / 2.0);
            assert!(at(middle, on_paper(centre), 1e-3), "{what}: {points:?}");
        } else {
            assert!(at(points.0, on_paper((-8.0, 2.0)), 1e-3), "{what}: {points:?}");
            assert!(points.1.0 < points.0.0 && points.1.1 > points.0.1, "{what}: the arrow is towards the text");
        }
        assert!(near(style.value(47), plus, 1e-9) && near(style.value(48), minus, 1e-9), "{what}");
        assert_eq!((style.value(71) as i32, style.value(72) as i32), (tolerance, limits), "{what}");
        apply(&mut d, &Command::DeleteAnnotation { annotation: id }).unwrap();
        assert!(entities(&read_dxf(&d, 0), "DIMENSION").is_empty(), "{what} is deleted");
    }

    // Sets of three points: 0, 8 and 20 mm along the paper, or 0, 5 and 8 mm up it.
    let across = [(-10.0, -4.0), (-2.0, -4.0), (10.0, -4.0)];
    let up = [(-10.0, -4.0), (-10.0, 1.0), (-10.0, 4.0)];
    use LinearOrientation::{Horizontal, Vertical};
    for (kind, orientation, points, values, words) in [
        (SetKind::Ordinate, Horizontal, across, [4.0, 10.0], vec!["0", "4", "10"]),
        (SetKind::Baseline, Horizontal, across, [4.0, 10.0], vec!["4", "10"]),
        (SetKind::Chain, Horizontal, across, [4.0, 6.0], vec!["4", "6"]),
        (SetKind::Ordinate, Vertical, up, [2.5, 4.0], vec!["2.5", "4.0"]),
        (SetKind::Baseline, Vertical, up, [2.5, 4.0], vec!["2.5", "4.0"]),
        (SetKind::Chain, Vertical, up, [2.5, 1.5], vec!["2.5", "1.5"]),
    ] {
        let set = DimensionSet {
            kind,
            orientation,
            values: values.to_vec(),
            precision: u8::from(orientation == Vertical),
            dim_type: Default::default(),
        };
        let anchors = points.map(|p| edge(0, Attach::Start, p));
        let place = if orientation == Horizontal { (-10.0, 16.0) } else { (22.0, -4.0) };
        let id = annotate(&mut d, AnnotationKind::DimensionSet(set), &anchors, place);
        let records = read_dxf(&d, 0);
        let mut found: Vec<f64> = entities(&records, "DIMENSION").iter().map(|e| e.value(42) / 2.0).collect();
        found.sort_by(f64::total_cmp);
        let mut expected = values;
        expected.sort_by(f64::total_cmp);
        assert_eq!(found.len(), 2, "{kind:?} {orientation:?}");
        assert!(found.iter().zip(expected).all(|(a, b)| near(*a, b, 1e-6)), "{kind:?} {orientation:?}: {found:?}");
        // The numbers stand near the view, clear of the zone numbers on the border.
        let page = read_svg(&d, 0);
        for word in words {
            let near_view = page.inside([60.0, 90.0, 150.0, 160.0]).iter().filter(|w| **w == word).count();
            assert_eq!(near_view, 1, "{kind:?} {orientation:?}: {word} once");
        }
        apply(&mut d, &Command::DeleteAnnotation { annotation: id }).unwrap();
    }
}

#[test]
fn the_parts_list_has_each_row_once_with_every_cell_in_its_column() {
    let row = |item, number: &str, part_number: &str, name: &str, file: &str, quantity| BomRow {
        item,
        number: number.into(),
        part_number: part_number.into(),
        name: name.into(),
        file: file.into(),
        quantity,
    };
    let plain = vec![
        row(1, "", "", "Base", "parts/base.sdp", 11),
        row(2, "", "", "Left post", "parts/left.sdp", 12),
        row(3, "3.1", "", "Bolt", "bolt.sdp", 13),
    ];
    let mut numbered = plain.clone();
    numbered[1].part_number = "PN-77".into();
    // Column widths in millimetres; the part number has a column when any row has one.
    let narrow = [14.0, 56.0, 56.0, 12.0];
    let wide = [14.0, 38.0, 50.0, 50.0, 12.0];
    let one = [
        vec!["1", "Base", "base.sdp", "11"],
        vec!["2", "Left post", "left.sdp", "12"],
        vec!["3.1", "Bolt", "bolt.sdp", "13"],
    ];
    let two = [
        vec!["1", "", "Base", "base.sdp", "11"],
        vec!["2", "PN-77", "Left post", "left.sdp", "12"],
        vec!["3.1", "", "Bolt", "bolt.sdp", "13"],
    ];
    for (rows, widths, cells) in [
        (Vec::new(), &narrow[..], &one[..0]),
        (plain[..1].to_vec(), &narrow[..], &one[..1]),
        (plain, &narrow[..], &one[..]),
        (numbered, &wide[..], &two[..]),
    ] {
        let mut d = Drawing::new(model(), &Template::by_id("iso-a3").unwrap());
        let table = Table { kind: TableKind::Bom, bom: rows, ..Table::revision(Point2::new(40.0, 250.0)) };
        apply(&mut d, &Command::AddTable { sheet: 0, table }).unwrap();
        for (x0, top) in [(40.0, 250.0), (55.0, 200.0)] {
            apply(&mut d, &Command::MoveTable { sheet: 0, table: 0, to: Point2::new(x0, top) }).unwrap();
            let page = read_svg(&d, 0);
            page.word("BILL OF MATERIALS");
            // Rows are 7 mm high, below the title row and the heading row.
            for (r, row) in cells.iter().enumerate() {
                let (above, mut x) = (top - 7.0 * (r as f64 + 2.0), x0);
                for (cell, width) in row.iter().zip(widths) {
                    let found = page.inside([x, above - 7.0, x + width, above]);
                    let expected: Vec<&str> = Some(*cell).filter(|c| !c.is_empty()).into_iter().collect();
                    assert_eq!(found, expected, "row {r} of {}, from x = {x}", cells.len());
                    x += width;
                }
            }
            let end = top - 7.0 * (cells.len() as f64 + 2.0);
            let width: f64 = widths.iter().sum();
            assert!(page.inside([x0, end - 7.0, x0 + width, end - 0.1]).is_empty(), "nothing under the last row");
            assert!(page.has(((x0, end), (x0 + width, end)), "FORMAT", 0.7, SOLID), "the frame ends there");
        }
        apply(&mut d, &Command::DeleteTable { sheet: 0, table: 0 }).unwrap();
        assert!(read_svg(&d, 0).words("BILL OF MATERIALS").is_empty());
    }
}

#[test]
fn the_title_block_of_each_sheet_says_what_that_sheet_is() {
    let mut d = Drawing::new(model(), &Template::by_id("iso-a3").unwrap());
    let meta = DrawingMeta {
        title: "Arm & <lever>".into(),
        number: "D-041".into(),
        revision: "P1".into(),
        designer: "Noor".into(),
        date: "2026-03-09".into(),
        ..Default::default()
    };
    apply(&mut d, &Command::SetMeta { meta }).unwrap();
    d.part_notes.material = Some("Steel S235".into());
    d.part_notes.general_tolerance = Some("ISO 2768-mK".into());
    for (name, template) in [("Second", "iso-a4"), ("Third", "iso-a3")] {
        apply(&mut d, &Command::AddSheet { name: name.into(), template: TemplateId(template.into()) }).unwrap();
    }
    apply(&mut d, &Command::SetSheetScale { sheet: 1, scale: Scale::new(1, 5) }).unwrap();
    apply(&mut d, &Command::SetSheetScale { sheet: 2, scale: Scale::new(2, 1) }).unwrap();
    // A3's title block is 180 by 36 with its corner at (420 - 10 - 180, 10); cells from the template.
    let shown = |page: &Page, [x, y, w, h]: [f64; 4]| -> Vec<String> {
        // The caption is in the top of a cell; the value stands 1.5 above its bottom.
        page.inside([230.0 + x, 10.0 + y, 230.0 + x + w, 10.0 + y + h / 2.0]).into_iter().map(str::to_owned).collect()
    };
    const TITLE: [f64; 4] = [60.0, 9.0, 120.0, 9.0];
    const SCALE: [f64; 4] = [24.0, 0.0, 36.0, 9.0];
    const REVISION: [f64; 4] = [120.0, 0.0, 20.0, 9.0];
    const SHEET_NUMBER: [f64; 4] = [140.0, 0.0, 40.0, 9.0];
    let page = read_svg(&d, 0);
    for (cell, value) in [
        ([0.0, 27.0, 40.0, 9.0], "Noor"),
        ([80.0, 18.0, 40.0, 9.0], "2026-03-09"),
        ([0.0, 18.0, 40.0, 9.0], "Part drawing"),
        ([120.0, 27.0, 60.0, 9.0], "Steel S235"),
        ([120.0, 18.0, 60.0, 9.0], "ISO 2768-mK"),
        (TITLE, "Arm & <lever>"),
        (SCALE, "1:1"),
        ([60.0, 0.0, 60.0, 9.0], "D-041"),
        (REVISION, "P1"),
        (SHEET_NUMBER, "1 / 3"),
    ] {
        assert_eq!(shown(&page, cell), [value]);
    }

    // One PDF holds every sheet, each page at its own paper size.
    let lists: Vec<_> = (0..3).map(|i| layout_sheet(&d, i)).collect();
    let info = PdfInfo { title: "Arm".into(), author: "Noor".into() };
    let pages = read_pdf(&export::pdf(&lists, &info).unwrap());
    let sizes = [(420.0, 297.0), (297.0, 210.0), (420.0, 297.0)];
    assert_eq!(pages.len(), 3);
    for (i, (page, size)) in pages.iter().zip(sizes).enumerate() {
        assert!(at(page.paper, size, 0.01), "page {}: {:?}", i + 1, page.paper);
        assert!(at(read_svg(&d, i).paper, size, 1e-9), "sheet {}", i + 1);
        page.word(&format!("{} / 3", i + 1));
        page.word(["1:1", "1:5", "2:1"][i]);
    }

    // A sheet's own value covers the shared one on that sheet only, until it is emptied.
    let field = |key: &str, value: &str| Command::SetTitleField { sheet: 2, key: key.into(), value: value.into() };
    apply(&mut d, &field("title", "Lever only")).unwrap();
    assert_eq!(shown(&read_svg(&d, 2), TITLE), ["Lever only"]);
    assert_eq!(shown(&read_svg(&d, 0), TITLE), ["Arm & <lever>"]);
    apply(&mut d, &field("title", "")).unwrap();
    assert_eq!(shown(&read_svg(&d, 2), TITLE), ["Arm & <lever>"]);
    assert!(apply(&mut d, &field("no such field", "x")).is_err());

    // The newest row of the revision table is the revision shown.
    for revision in ["A", "B"] {
        let row =
            RevisionRow { revision: revision.into(), description: format!("Change {revision}"), ..Default::default() };
        apply(&mut d, &Command::AddRevision { sheet: 0, row }).unwrap();
        let page = read_svg(&d, 0);
        assert_eq!(shown(&page, REVISION), [revision]);
        page.word(&format!("Change {revision}"));
    }
    assert_eq!(read_svg(&d, 0).words("Change A").len(), 1, "the older row stays");

    // The third sheet goes first, then the one at 1:5 goes.
    apply(&mut d, &Command::MoveSheet { sheet: 2, to: 0 }).unwrap();
    assert_eq!(d.sheets.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["Third", "Sheet1", "Second"]);
    assert_eq!(shown(&read_svg(&d, 0), SCALE), ["2:1"]);
    assert_eq!(shown(&read_svg(&d, 1), SHEET_NUMBER), ["2 / 3"]);
    apply(&mut d, &Command::DeleteSheet { sheet: 2 }).unwrap();
    assert_eq!(shown(&read_svg(&d, 1), SHEET_NUMBER), ["2 / 2"]);
    assert!(apply(&mut d, &Command::DeleteSheet { sheet: 2 }).is_err());
    apply(&mut d, &Command::DeleteSheet { sheet: 1 }).unwrap();
    assert!(apply(&mut d, &Command::DeleteSheet { sheet: 0 }).is_err(), "the last sheet stays");
    assert_eq!(d.sheets.len(), 1);
}

#[test]
fn what_cannot_be_drawn_or_written_is_refused_and_leaves_the_drawing_alone() {
    // A view that is only a screen preview, not yet redrawn, or of another revision of the part.
    let spoil: [fn(&mut View); 3] = [
        |v| v.geometry.unproved = true,
        |v| v.geometry.catallax = false,
        |v| v.geometry.source_digest = "another revision".into(),
    ];
    for (i, spoil) in spoil.iter().enumerate() {
        let mut d = plate();
        spoil(d.view_mut(FIRST).unwrap());
        for format in Format::ALL {
            let written = export::bytes(&layout_sheet(&d, 0), format, "");
            assert!(written.is_err(), "case {i} is written as {}", format.label());
            assert!(export::bytes(&layout_sheet(&plate(), 0), format, "").is_ok(), "{}", format.label());
        }
    }
    for (name, format) in
        [("pdf", Some(Format::Pdf)), ("DXF", Some(Format::Dxf)), ("Svg", Some(Format::Svg)), ("png", None)]
    {
        assert_eq!(Format::from_extension(name), format);
    }

    let k = BoxKernel::new();
    let part = block(&k);
    let index = PartIndex::build(&part).unwrap();
    let mut d = drawn(&part, "iso-a3", StandardView::Front, Scale::new(2, 1));
    let (child, _) = derived::new_projected(&d, &part, &index, 0, FIRST, FoldDirection::Right).unwrap();
    let id = child.id;
    let place = Command::PlaceView { sheet: 0, view: child };
    run(&mut d, &part, place.clone());
    let detail = |radius, factor| {
        derived::new_detail(&d, &part, &index, 0, FIRST, Point2::new(9.0, 3.0), radius, Vec::new(), factor, None)
    };
    assert!(detail(3.0, 2.0).is_ok());
    for (radius, factor) in [(0.0, 2.0), (-1.0, 2.0), (3.0, 0.0), (3.0, -2.0)] {
        assert!(detail(radius, factor).is_err(), "radius {radius}, factor {factor}");
    }
    let ctx = derived::context(&d, &part, &index, FIRST).unwrap();
    let ends = [Vec3::new(20.0, 30.0, 52.0), Vec3::new(30.0, 30.0, 52.0)];
    let set = |orientation, points: &[Vec3]| {
        soliddraft_drawing::annotate::dimension_set(&d, &index, &ctx, SetKind::Chain, orientation, points, 12.0)
    };
    let made = set(LinearOrientation::Horizontal, &ends).unwrap();
    assert!(
        matches!(&made.body, AnnotationKind::DimensionSet(s) if s.values.len() == 1 && near(s.values[0], 10.0, 1e-6))
    );
    assert!(set(LinearOrientation::Horizontal, &ends[..1]).is_err(), "one point has no distance");
    assert!(set(LinearOrientation::Aligned, &ends).is_err(), "a set runs across or up");

    let mut note = made;
    note.anchors.clear();
    note.body = AnnotationKind::Note { text: "once".into(), leader: Vec::new() };
    apply(&mut d, &Command::AddNote { annotation: note.clone() }).unwrap();
    let mut astray = note.clone();
    (astray.id, astray.view) = (AnnotationId(90), ViewId(99));
    let before = d.clone();
    for refused in [
        place,
        Command::DeleteView { view: FIRST },
        Command::MoveView { view: ViewId(99), to: Point2::new(1.0, 1.0) },
        Command::AddNote { annotation: note.clone() },
        Command::AddNote { annotation: astray },
        Command::AddDimension { annotation: note.clone() },
        Command::EditDimension {
            annotation: note.id,
            dimension: Dimension {
                value: DimValue::Measured { value: 3.0 },
                ..Dimension::measured(DimensionKind::Radius, 3.0, 0)
            },
        },
        Command::DeleteAnnotation { annotation: AnnotationId(90) },
        Command::SetSheetScale { sheet: 1, scale: Scale::FULL },
        Command::DeleteTable { sheet: 0, table: 0 },
    ] {
        assert!(apply(&mut d, &refused).is_err(), "{refused:?}");
        assert!(d == before, "{} was refused and still changed the drawing", refused.name());
    }
    // The parent can go once nothing is folded from it.
    apply(&mut d, &Command::DeleteView { view: id }).unwrap();
    apply(&mut d, &Command::DeleteView { view: FIRST }).unwrap();
    assert!(d.sheets[0].views.is_empty() && read_svg(&d, 0).words("once").is_empty(), "its note goes with it");
}

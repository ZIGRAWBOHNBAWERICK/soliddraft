//! The icon set, none of it third-party artwork. Operations use the catalogue under
//! `assets/icons`, which `scripts/generate_cad_icons.py` writes: CAD drawings in their own
//! colours, and line glyphs that follow the text colour. They are rasterized at the
//! physical size they are shown at. Everything else is drawn with the egui painter on a
//! 16 by 16 grid.

use egui::{Color32, ColorImage, Painter, Pos2, Rect, Stroke, TextureHandle, TextureOptions, Vec2, pos2, vec2};
use resvg::{tiny_skia, usvg};
use std::collections::HashMap;
use std::f32::consts::TAU;
use std::sync::LazyLock;

mod catalogue {
    include!("../assets/icons/catalogue.rs");
}

pub use catalogue::{CAD, GLYPHS};

/// How far a disabled drawing fades towards grey, and how much of it stays.
const DISABLED_GREY: f32 = 0.85;
const DISABLED_ALPHA: f32 = 0.55;

/// The colours that sit on the bare background, such as arrows, axes, lattice struts and
/// point clouds, and what each becomes on a dark panel. Ink on a fill stays as drawn.
const DARK: [(&str, &str); 8] = [
    ("#3A4658", "#C3CCD9"),
    ("#17408E", "#8FB4FF"),
    ("#0E6F67", "#5FD3C6"),
    ("#0E7C72", "#4FD1C2"),
    ("#1D9A8D", "#7BE8DB"),
    ("#0B5F58", "#39BFAF"),
    ("#C9EEE7", "#1F6B63"),
    ("#2F67DD", "#7FA8FF"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Icon {
    Sketch,
    SmartDim,
    /// A feature control frame: manufacturing information.
    Tolerance,
    OnPlane,
    Extrude,
    Revolve,
    Sweep,
    Loft,
    Cut,
    Hole,
    Slot,
    Fillet,
    Chamfer,
    Shell,
    /// A flat sheet, for the sheet metal Base flange.
    BaseFlange,
    /// A sheet bent up at one end, for the Edge flange.
    EdgeFlange,
    /// A flat sheet with its two bend lines, for Flatten.
    Flatten,
    Draft,
    Import,
    LinearPattern,
    CircularPattern,
    Mirror,
    Plane,
    Axis,
    Point,
    /// Sketch text outlines.
    Text,
    Spark,
    Check,
    Chat,
    Search,
    Orbit,
    Pan,
    Tree,
    Props,
    Config,
    Formula,
    Display,
    Origin,
    Material,
    Views,
    Fit,
    Section,
    Eye,
    Measure,
    Close,
    Send,
    ChevronRight,
    ChevronDown,
    ChevronLeft,
    ChevronUp,
    Warning,
    Mass,
    Home,
    Wireframe,
    Undo,
    Redo,
    Line,
    Circle,
    Arc,
    Rectangle,
    Construction,
    Save,
    Open,
    Repair,
    Rollback,
    Relation,
    Suppress,
    /// The sketch Modify tools: a regular polygon, a cut-out interval, a lengthened end and
    /// a parallel copy.
    Polygon,
    Trim,
    Extend,
    Offset,
    /// A threaded shaft, for Thread.
    Thread,
    /// A box in two halves with the plane between them, for Parting plane.
    PartingPlane,
    /// A tapered wall on a floor, for Rib.
    Rib,
    /// A tapered post with its hole on a floor, for Boss.
    Boss,
    /// A raised edge inside a wider one, for Lip.
    Lip,
    /// A beam with a catch at its end, for Snap hook.
    SnapHook,
    /// A hexagon with its bore, for Standard part.
    StandardPart,
    /// A screw above the hole it goes in, for Screws.
    Screws,
    /// A smooth body in the box it is pulled by, for Freeform.
    Freeform,
    /// A label laid round a rod, for Wrap.
    Wrap,
    /// A closed boundary with a patch spanning it, for Fill.
    Fill,
    /// One part in front of another, for the Assembly workspace.
    Assembly,
    /// A drawing sheet with its title block, for the drawing's Sheet workspace.
    Sheet,
    /// Clock face for the History side pane.
    History,
    /// Preferences gear.
    Gear,
    /// Heart for the Donate pill.
    Heart,
    /// Bug for Report a bug.
    Bug,
    /// Plus for adding a document tab.
    Plus,
    /// Funnel for the bottom bar selection filter.
    Filter,
    /// Edit, delete, hide and duplicate, in the right-click menus.
    Pencil,
    Trash,
    EyeOff,
    Copy,
    /// A plane and its parallel copy.
    OffsetPlane,
    /// The Motion panel: keys on two lines of time.
    Motion,
    Play,
    Pause,
    /// Back to the start.
    ToStart,
    /// Round again at the end.
    Repeat,
    /// A key on a timeline, to add one.
    AddKey,
    /// A CAD drawing of the catalogue, by its key, in its own colours.
    Cad(&'static str),
    /// A line glyph of the catalogue, by its key, in the colour it is painted with.
    Glyph(&'static str),
}

/// How a catalogue drawing is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Treatment {
    Normal,
    /// Grey and faded, for a command that cannot run now.
    Disabled,
}

/// One rasterized drawing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Raster {
    key: &'static str,
    glyph: bool,
    px: u32,
    treatment: Treatment,
    dark: bool,
}

static SVG_OPTIONS: LazyLock<usvg::Options<'static>> = LazyLock::new(|| {
    let mut options = usvg::Options { font_family: "Inter".to_owned(), ..Default::default() };
    options.fontdb_mut().load_font_data(include_bytes!("../assets/fonts/Inter-SemiBold.ttf").to_vec());
    options
});

impl Raster {
    fn source(&self) -> Option<&'static str> {
        let table: &[(&str, &str)] = if self.glyph { &GLYPHS } else { &CAD };
        table.iter().find(|(key, _)| *key == self.key).map(|(_, svg)| *svg)
    }

    /// The drawing at its size. A glyph comes out white, and the painter tints it.
    fn image(&self, source: &str) -> ColorImage {
        let svg = if self.glyph {
            source.replace("currentColor", "#ffffff")
        } else if self.dark {
            DARK.iter().fold(source.to_owned(), |svg, (light, dark)| svg.replace(light, dark))
        } else {
            source.to_owned()
        };
        let tree = usvg::Tree::from_str(&svg, &SVG_OPTIONS).expect("a catalogue icon parses");
        let mut pixmap = tiny_skia::Pixmap::new(self.px, self.px).expect("an icon has a size");
        let scale = self.px as f32 / tree.size().width();
        resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
        let mut pixels = pixmap.take();
        if self.treatment == Treatment::Disabled {
            for px in pixels.as_chunks_mut::<4>().0 {
                let grey = 0.3 * f32::from(px[0]) + 0.59 * f32::from(px[1]) + 0.11 * f32::from(px[2]);
                for channel in &mut px[..3] {
                    let c = f32::from(*channel);
                    *channel = ((c + (grey - c) * DISABLED_GREY) * DISABLED_ALPHA) as u8;
                }
                px[3] = (f32::from(px[3]) * DISABLED_ALPHA) as u8;
            }
        }
        ColorImage::from_rgba_premultiplied([self.px as usize, self.px as usize], &pixels)
    }

    /// The texture, made on first use so that no frame shows a blank.
    fn texture(&self, ctx: &egui::Context, source: &str) -> TextureHandle {
        let id = egui::Id::new("icon_rasters");
        if let Some(found) =
            ctx.data_mut(|d| d.get_temp_mut_or_default::<HashMap<Raster, TextureHandle>>(id).get(self).cloned())
        {
            return found;
        }
        let texture = ctx.load_texture(format!("icon-{self:?}"), self.image(source), TextureOptions::LINEAR);
        ctx.data_mut(|d| {
            d.get_temp_mut_or_default::<HashMap<Raster, TextureHandle>>(id).insert(*self, texture.clone())
        });
        texture
    }
}

/// Paints a catalogue drawing on the pixel grid, so it stays sharp at any scale. Nothing is
/// painted for a key the catalogue does not have.
fn paint_raster(painter: &Painter, key: &'static str, glyph: bool, rect: Rect, tint: Color32, treatment: Treatment) {
    let ppp = painter.pixels_per_point();
    let px = (rect.width().min(rect.height()) * ppp).round().max(1.0);
    let raster = Raster { key, glyph, px: px as u32, treatment, dark: crate::theme::is_dark() };
    let Some(source) = raster.source() else {
        debug_assert!(false, "no icon {key}");
        return;
    };
    let side = Vec2::splat(px / ppp);
    let min = ((rect.center() - side / 2.0).to_vec2() * ppp).round() / ppp;
    let uv = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
    let texture = raster.texture(painter.ctx(), source);
    painter.image(texture.id(), Rect::from_min_size(min.to_pos2(), side), uv, tint);
}

struct Grid {
    rect: Rect,
    stroke: Stroke,
}

impl Grid {
    fn p(&self, x: f32, y: f32) -> Pos2 {
        let s = self.rect.width() / 16.0;
        pos2(self.rect.left() + x * s, self.rect.top() + y * s)
    }

    fn len(&self, v: f32) -> f32 {
        v * self.rect.width() / 16.0
    }

    fn line(&self, painter: &Painter, pts: &[(f32, f32)]) {
        painter.add(egui::Shape::line(pts.iter().map(|(x, y)| self.p(*x, *y)).collect(), self.stroke));
    }

    fn closed(&self, painter: &Painter, pts: &[(f32, f32)]) {
        painter.add(egui::Shape::closed_line(pts.iter().map(|(x, y)| self.p(*x, *y)).collect(), self.stroke));
    }

    fn filled(&self, painter: &Painter, pts: &[(f32, f32)]) {
        let points = pts.iter().map(|(x, y)| self.p(*x, *y)).collect();
        painter.add(egui::Shape::convex_polygon(points, self.stroke.color, Stroke::NONE));
    }

    fn circle(&self, painter: &Painter, cx: f32, cy: f32, r: f32) {
        painter.circle_stroke(self.p(cx, cy), self.len(r), self.stroke);
    }

    fn dot(&self, painter: &Painter, cx: f32, cy: f32, r: f32) {
        painter.circle_filled(self.p(cx, cy), self.len(r), self.stroke.color);
    }

    fn arc(&self, painter: &Painter, cx: f32, cy: f32, r: f32, from_deg: f32, to_deg: f32) {
        let n = 18;
        let pts: Vec<Pos2> = (0..=n)
            .map(|i| {
                let a = (from_deg + (to_deg - from_deg) * i as f32 / n as f32).to_radians();
                self.p(cx + r * a.cos(), cy + r * a.sin())
            })
            .collect();
        painter.add(egui::Shape::line(pts, self.stroke));
    }

    fn arrow_head(&self, painter: &Painter, tip: (f32, f32), dir: Vec2, size: f32) {
        let d = dir.normalized();
        let side = vec2(-d.y, d.x);
        let t = self.p(tip.0, tip.1);
        let s = self.len(size);
        painter.add(egui::Shape::line(vec![t - d * s + side * s * 0.7, t, t - d * s - side * s * 0.7], self.stroke));
    }

    fn rect(&self, painter: &Painter, x0: f32, y0: f32, x1: f32, y1: f32) {
        self.closed(painter, &[(x0, y0), (x1, y0), (x1, y1), (x0, y1)]);
    }
}

/// Paints `icon` inside `rect` (use a square) in `color`. A CAD drawing keeps its own
/// colours.
pub fn paint(painter: &Painter, icon: Icon, rect: Rect, color: Color32) {
    paint_as(painter, icon, rect, color, Treatment::Normal);
}

/// Paints `icon` as [`paint`] does, with a treatment for a CAD drawing.
pub fn paint_as(painter: &Painter, icon: Icon, rect: Rect, color: Color32, treatment: Treatment) {
    match icon {
        Icon::Cad(key) => paint_raster(painter, key, false, rect, Color32::WHITE, treatment),
        Icon::Glyph(key) => paint_raster(painter, key, true, rect, color, Treatment::Normal),
        _ => paint_drawn(painter, icon, rect, color),
    }
}

fn paint_drawn(painter: &Painter, icon: Icon, rect: Rect, color: Color32) {
    let side = rect.width().min(rect.height());
    let rect = Rect::from_center_size(rect.center(), Vec2::splat(side));
    let width = (side / 16.0 * 1.35).max(1.0);
    let g = Grid { rect, stroke: Stroke::new(width, color) };
    let p = painter;
    match icon {
        Icon::Cad(_) | Icon::Glyph(_) => {}
        Icon::Sketch => {
            g.line(p, &[(3.0, 13.0), (11.0, 5.0), (13.0, 7.0), (5.0, 15.0), (2.5, 15.5)]);
            g.line(p, &[(2.5, 15.5), (3.0, 13.0)]);
            g.line(p, &[(9.5, 6.5), (11.5, 8.5)]);
            g.line(p, &[(3.0, 2.5), (13.0, 2.5)]);
        }
        Icon::SmartDim => {
            g.line(p, &[(2.0, 11.0), (14.0, 11.0)]);
            g.arrow_head(p, (2.0, 11.0), vec2(-1.0, 0.0), 2.4);
            g.arrow_head(p, (14.0, 11.0), vec2(1.0, 0.0), 2.4);
            g.line(p, &[(2.0, 4.0), (2.0, 13.0)]);
            g.line(p, &[(14.0, 4.0), (14.0, 13.0)]);
        }
        Icon::Motion => {
            for (y, x) in [(5.0, 5.5), (11.0, 10.5)] {
                g.line(p, &[(1.5, y), (x - 2.5, y)]);
                g.line(p, &[(x + 2.5, y), (14.5, y)]);
                g.closed(p, &[(x - 2.5, y), (x, y - 2.5), (x + 2.5, y), (x, y + 2.5)]);
            }
        }
        Icon::Play => g.filled(p, &[(4.5, 2.5), (13.0, 8.0), (4.5, 13.5)]),
        Icon::Pause => {
            g.filled(p, &[(4.0, 3.0), (6.8, 3.0), (6.8, 13.0), (4.0, 13.0)]);
            g.filled(p, &[(9.2, 3.0), (12.0, 3.0), (12.0, 13.0), (9.2, 13.0)]);
        }
        Icon::ToStart => {
            g.filled(p, &[(12.5, 3.0), (12.5, 13.0), (5.5, 8.0)]);
            g.line(p, &[(4.0, 3.0), (4.0, 13.0)]);
        }
        Icon::Repeat => {
            g.arc(p, 8.0, 8.0, 5.2, -60.0, 210.0);
            g.arrow_head(p, (10.6, 3.5), vec2(-1.0, -0.4), 3.0);
        }
        Icon::AddKey => {
            g.closed(p, &[(1.5, 9.5), (6.0, 5.0), (10.5, 9.5), (6.0, 14.0)]);
            g.line(p, &[(12.5, 1.5), (12.5, 6.5)]);
            g.line(p, &[(10.0, 4.0), (15.0, 4.0)]);
        }
        Icon::Tolerance => {
            g.closed(p, &[(2.0, 5.0), (14.0, 5.0), (14.0, 11.0), (2.0, 11.0)]);
            g.line(p, &[(6.0, 5.0), (6.0, 11.0)]);
            g.line(p, &[(10.0, 5.0), (10.0, 11.0)]);
        }
        Icon::OnPlane => {
            g.closed(p, &[(2.0, 12.0), (6.0, 5.0), (14.0, 5.0), (10.0, 12.0)]);
            g.line(p, &[(6.0, 10.0), (10.0, 7.0)]);
        }
        Icon::Extrude => {
            g.closed(p, &[(2.5, 11.0), (6.5, 8.5), (13.5, 8.5), (9.5, 11.0)]);
            g.line(p, &[(2.5, 11.0), (2.5, 13.5), (9.5, 13.5), (9.5, 11.0)]);
            g.line(p, &[(13.5, 8.5), (13.5, 11.0), (9.5, 13.5)]);
            g.line(p, &[(8.0, 7.0), (8.0, 1.5)]);
            g.arrow_head(p, (8.0, 1.5), vec2(0.0, -1.0), 2.6);
        }
        Icon::Revolve => {
            g.line(p, &[(8.0, 1.5), (8.0, 14.5)]);
            g.line(p, &[(10.0, 4.0), (13.0, 4.0), (13.0, 12.0), (10.0, 12.0)]);
            g.arc(p, 8.0, 12.5, 5.0, 20.0, 160.0);
            g.arrow_head(p, (3.3, 14.2), vec2(-0.8, -0.6), 2.2);
        }
        Icon::Sweep => {
            let pts: Vec<(f32, f32)> = (0..=20)
                .map(|i| {
                    let t = i as f32 / 20.0;
                    (2.5 + 11.0 * t, 8.0 + 4.5 * (t * TAU).sin())
                })
                .collect();
            g.line(p, &pts);
            g.closed(p, &[(1.5, 6.0), (3.5, 6.0), (3.5, 10.0), (1.5, 10.0)]);
        }
        Icon::Loft => {
            g.closed(p, &[(5.0, 3.0), (11.0, 3.0), (14.0, 13.0), (2.0, 13.0)]);
            g.line(p, &[(6.5, 3.0), (5.0, 13.0)]);
            g.line(p, &[(9.5, 3.0), (11.0, 13.0)]);
        }
        Icon::Cut => {
            g.closed(
                p,
                &[(2.5, 13.5), (2.5, 4.5), (6.0, 4.5), (6.0, 8.5), (10.0, 8.5), (10.0, 4.5), (13.5, 4.5), (13.5, 13.5)],
            );
        }
        Icon::Hole => {
            g.rect(p, 2.5, 2.5, 13.5, 13.5);
            g.circle(p, 8.0, 8.0, 3.2);
        }
        Icon::Slot => {
            g.arc(p, 5.0, 8.0, 3.0, 90.0, 270.0);
            g.arc(p, 11.0, 8.0, 3.0, -90.0, 90.0);
            g.line(p, &[(5.0, 5.0), (11.0, 5.0)]);
            g.line(p, &[(5.0, 11.0), (11.0, 11.0)]);
        }
        Icon::Fillet => {
            g.line(p, &[(3.0, 2.5), (3.0, 13.0), (13.5, 13.0)]);
            g.line(p, &[(6.5, 2.5), (6.5, 6.0)]);
            g.arc(p, 13.5, 6.0, 7.0, 90.0, 180.0);
            g.line(p, &[(13.5, 13.0), (13.5, 9.5)]);
        }
        Icon::Chamfer => {
            g.line(p, &[(3.0, 2.5), (3.0, 13.0), (13.5, 13.0)]);
            g.line(p, &[(6.5, 2.5), (6.5, 6.0), (13.5, 9.5), (13.5, 13.0)]);
        }
        Icon::Shell => {
            g.line(p, &[(2.5, 3.0), (2.5, 13.5), (13.5, 13.5), (13.5, 3.0)]);
            g.line(p, &[(5.5, 3.0), (5.5, 10.5), (10.5, 10.5), (10.5, 3.0)]);
        }
        Icon::BaseFlange => {
            g.closed(p, &[(5.0, 4.0), (13.5, 4.0), (11.0, 10.0), (2.5, 10.0)]);
            g.line(p, &[(2.5, 10.0), (2.5, 12.0), (11.0, 12.0), (13.5, 6.0), (13.5, 4.0)]);
            g.line(p, &[(11.0, 10.0), (11.0, 12.0)]);
        }
        Icon::EdgeFlange => {
            g.closed(
                p,
                &[
                    (2.5, 2.5),
                    (5.5, 2.5),
                    (5.5, 9.0),
                    (7.0, 10.5),
                    (13.5, 10.5),
                    (13.5, 13.5),
                    (6.0, 13.5),
                    (2.5, 10.0),
                ],
            );
        }
        Icon::Flatten => {
            g.closed(p, &[(1.5, 3.5), (14.5, 3.5), (14.5, 12.5), (1.5, 12.5)]);
            for x in [5.5, 10.5] {
                for y in [4.5, 7.25, 10.0] {
                    g.line(p, &[(x, y), (x, y + 1.5)]);
                }
            }
        }
        Icon::Draft => {
            g.closed(p, &[(5.0, 3.0), (11.0, 3.0), (13.5, 13.0), (2.5, 13.0)]);
            g.line(p, &[(8.0, 1.5), (8.0, 14.5)]);
        }
        Icon::Import => {
            g.line(p, &[(2.5, 9.0), (2.5, 13.5), (13.5, 13.5), (13.5, 9.0)]);
            g.line(p, &[(8.0, 2.0), (8.0, 10.0)]);
            g.line(p, &[(5.0, 7.0), (8.0, 10.0), (11.0, 7.0)]);
        }
        Icon::LinearPattern => {
            for (x, y) in [(2.5, 2.5), (9.0, 2.5), (2.5, 9.0), (9.0, 9.0)] {
                g.rect(p, x, y, x + 4.5, y + 4.5);
            }
        }
        Icon::CircularPattern => {
            for i in 0..6 {
                let a = i as f32 / 6.0 * TAU;
                g.dot(p, 8.0 + 5.2 * a.cos(), 8.0 + 5.2 * a.sin(), 1.3);
            }
            g.dot(p, 8.0, 8.0, 0.9);
        }
        Icon::Mirror => {
            g.closed(p, &[(2.0, 4.0), (6.5, 8.0), (2.0, 12.0)]);
            g.closed(p, &[(14.0, 4.0), (9.5, 8.0), (14.0, 12.0)]);
            for i in 0..4 {
                let y = 2.0 + i as f32 * 3.5;
                g.line(p, &[(8.0, y), (8.0, y + 1.8)]);
            }
        }
        Icon::Plane => {
            g.closed(p, &[(1.5, 12.0), (5.5, 4.0), (14.5, 4.0), (10.5, 12.0)]);
        }
        Icon::Axis => {
            g.line(p, &[(8.0, 1.5), (8.0, 14.5)]);
            g.arrow_head(p, (8.0, 1.5), vec2(0.0, -1.0), 2.4);
            g.arrow_head(p, (8.0, 14.5), vec2(0.0, 1.0), 2.4);
        }
        Icon::Text => {
            g.line(p, &[(3.0, 3.0), (13.0, 3.0)]);
            g.line(p, &[(8.0, 3.0), (8.0, 13.0)]);
            g.line(p, &[(5.5, 13.0), (10.5, 13.0)]);
        }
        Icon::Point => {
            g.dot(p, 8.0, 8.0, 1.8);
            g.line(p, &[(8.0, 2.0), (8.0, 5.0)]);
            g.line(p, &[(8.0, 11.0), (8.0, 14.0)]);
            g.line(p, &[(2.0, 8.0), (5.0, 8.0)]);
            g.line(p, &[(11.0, 8.0), (14.0, 8.0)]);
        }
        Icon::Spark => {
            let pts: Vec<(f32, f32)> = (0..8)
                .map(|i| {
                    let a = i as f32 / 8.0 * TAU - TAU / 4.0;
                    let r = if i % 2 == 0 { 6.5 } else { 2.2 };
                    (8.0 + r * a.cos(), 8.0 + r * a.sin())
                })
                .collect();
            g.closed(p, &pts);
            g.dot(p, 13.0, 3.0, 1.0);
        }
        Icon::Check => g.line(p, &[(3.0, 8.5), (6.5, 12.0), (13.0, 4.5)]),
        Icon::Chat => {
            g.line(p, &[(3.0, 12.0), (3.0, 3.0), (13.5, 3.0), (13.5, 10.5), (7.0, 10.5), (3.0, 13.5)]);
            g.line(p, &[(3.0, 13.5), (3.0, 12.0)]);
        }
        Icon::Orbit => {
            g.line(
                p,
                &[(2.0, 9.0), (3.0, 5.0), (7.0, 3.0), (11.0, 4.0), (14.0, 8.0), (12.0, 12.0), (7.0, 13.0), (3.0, 11.0)],
            );
            g.line(p, &[(2.0, 5.0), (2.0, 9.0), (6.0, 8.0)]);
            g.line(p, &[(6.0, 5.0), (10.0, 11.0)]);
        }
        Icon::Pan => {
            g.line(p, &[(8.0, 2.0), (8.0, 14.0)]);
            g.line(p, &[(2.0, 8.0), (14.0, 8.0)]);
            g.line(p, &[(5.0, 5.0), (8.0, 2.0), (11.0, 5.0)]);
            g.line(p, &[(5.0, 11.0), (8.0, 14.0), (11.0, 11.0)]);
            g.line(p, &[(5.0, 5.0), (2.0, 8.0), (5.0, 11.0)]);
            g.line(p, &[(11.0, 5.0), (14.0, 8.0), (11.0, 11.0)]);
        }
        Icon::Search => {
            g.circle(p, 7.0, 7.0, 4.2);
            g.line(p, &[(10.2, 10.2), (14.0, 14.0)]);
        }
        Icon::Tree => {
            g.line(p, &[(2.5, 3.5), (6.5, 3.5)]);
            g.line(p, &[(5.5, 8.0), (13.5, 8.0)]);
            g.line(p, &[(5.5, 12.5), (13.5, 12.5)]);
            g.line(p, &[(3.5, 5.0), (3.5, 12.5), (5.5, 12.5)]);
            g.line(p, &[(3.5, 8.0), (5.5, 8.0)]);
        }
        Icon::Props => {
            for (i, knob) in [(3.5, 10.5), (8.0, 5.5), (12.5, 9.0)] {
                g.line(p, &[(2.0, i), (14.0, i)]);
                g.dot(p, knob, i, 1.6);
            }
        }
        Icon::Config => {
            g.circle(p, 4.0, 4.0, 1.8);
            g.circle(p, 4.0, 12.0, 1.8);
            g.circle(p, 12.0, 8.0, 1.8);
            g.line(p, &[(5.6, 4.8), (10.4, 7.4)]);
            g.line(p, &[(5.6, 11.2), (10.4, 8.6)]);
        }
        Icon::Formula => {
            g.line(p, &[(9.0, 2.0), (7.0, 2.0), (5.8, 3.4), (4.2, 12.7), (3.1, 14.0), (1.5, 14.0)]);
            g.line(p, &[(2.7, 6.0), (8.5, 6.0)]);
            g.line(p, &[(9.0, 8.0), (14.0, 13.0)]);
            g.line(p, &[(14.0, 8.0), (9.0, 13.0)]);
        }
        Icon::Display => {
            g.circle(p, 8.0, 8.0, 5.5);
            let pts: Vec<Pos2> = (0..=16)
                .map(|i| {
                    let a = (-90.0 + 180.0 * i as f32 / 16.0_f32).to_radians();
                    g.p(8.0 + 5.5 * a.cos(), 8.0 + 5.5 * a.sin())
                })
                .collect();
            p.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
        }
        Icon::Origin => {
            g.line(p, &[(3.0, 13.0), (13.0, 13.0)]);
            g.line(p, &[(3.0, 13.0), (3.0, 3.0)]);
            g.line(p, &[(3.0, 13.0), (9.5, 6.5)]);
            g.arrow_head(p, (13.0, 13.0), vec2(1.0, 0.0), 2.2);
            g.arrow_head(p, (3.0, 3.0), vec2(0.0, -1.0), 2.2);
            g.arrow_head(p, (9.5, 6.5), vec2(1.0, -1.0), 2.2);
        }
        Icon::Material => {
            let pts: Vec<(f32, f32)> = (0..6)
                .map(|i| {
                    let a = i as f32 / 6.0 * TAU;
                    (8.0 + 6.0 * a.cos(), 8.0 + 6.0 * a.sin())
                })
                .collect();
            g.closed(p, &pts);
            g.line(p, &[(8.0, 8.0), (8.0, 2.0)]);
            g.line(p, &[(8.0, 8.0), (13.2, 11.0)]);
            g.line(p, &[(8.0, 8.0), (2.8, 11.0)]);
        }
        Icon::Views | Icon::Home => {
            g.closed(p, &[(8.0, 2.0), (14.0, 5.0), (14.0, 11.0), (8.0, 14.0), (2.0, 11.0), (2.0, 5.0)]);
            g.line(p, &[(2.0, 5.0), (8.0, 8.0), (14.0, 5.0)]);
            g.line(p, &[(8.0, 8.0), (8.0, 14.0)]);
        }
        Icon::Fit => {
            g.line(p, &[(2.0, 6.0), (2.0, 2.0), (6.0, 2.0)]);
            g.line(p, &[(10.0, 2.0), (14.0, 2.0), (14.0, 6.0)]);
            g.line(p, &[(14.0, 10.0), (14.0, 14.0), (10.0, 14.0)]);
            g.line(p, &[(6.0, 14.0), (2.0, 14.0), (2.0, 10.0)]);
        }
        Icon::Section => {
            g.rect(p, 2.5, 2.5, 13.5, 13.5);
            g.line(p, &[(2.5, 13.5), (13.5, 2.5)]);
            g.line(p, &[(6.0, 13.5), (13.5, 6.0)]);
            g.line(p, &[(9.5, 13.5), (13.5, 9.5)]);
        }
        Icon::Eye | Icon::EyeOff => {
            g.arc(p, 8.0, 12.5, 8.0, 215.0, 325.0);
            g.arc(p, 8.0, 3.5, 8.0, 35.0, 145.0);
            g.circle(p, 8.0, 8.0, 2.2);
            if icon == Icon::EyeOff {
                g.line(p, &[(3.0, 13.0), (13.0, 3.0)]);
            }
        }
        Icon::Pencil => {
            g.closed(p, &[(3.0, 13.0), (3.6, 10.0), (10.6, 3.0), (13.0, 5.4), (6.0, 12.4)]);
            g.line(p, &[(8.9, 4.7), (11.3, 7.1)]);
        }
        Icon::Trash => {
            g.line(p, &[(3.0, 4.5), (13.0, 4.5)]);
            g.line(p, &[(6.0, 4.5), (6.0, 2.6), (10.0, 2.6), (10.0, 4.5)]);
            g.line(p, &[(4.2, 4.5), (4.9, 13.4), (11.1, 13.4), (11.8, 4.5)]);
            g.line(p, &[(6.8, 7.2), (6.8, 10.8)]);
            g.line(p, &[(9.2, 7.2), (9.2, 10.8)]);
        }
        Icon::OffsetPlane => {
            g.closed(p, &[(1.5, 13.5), (4.5, 9.0), (14.5, 9.0), (11.5, 13.5)]);
            g.line(p, &[(1.5, 7.0), (4.5, 2.5), (14.5, 2.5), (11.5, 7.0), (1.5, 7.0)]);
        }
        Icon::Copy => {
            g.rect(p, 5.5, 5.5, 13.5, 13.5);
            g.line(p, &[(10.5, 5.5), (10.5, 2.5), (2.5, 2.5), (2.5, 10.5), (5.5, 10.5)]);
        }
        Icon::Measure => {
            g.closed(p, &[(2.0, 11.0), (11.0, 2.0), (14.0, 5.0), (5.0, 14.0)]);
            for i in 0..3 {
                let t = 4.5 + i as f32 * 2.5;
                g.line(p, &[(t, 13.0 - t + 2.0 - 2.0), (t + 1.6, 13.0 - t + 2.0 - 0.4)]);
            }
        }
        Icon::Close => {
            g.line(p, &[(4.0, 4.0), (12.0, 12.0)]);
            g.line(p, &[(12.0, 4.0), (4.0, 12.0)]);
        }
        Icon::Send => {
            g.line(p, &[(2.5, 8.0), (13.0, 8.0)]);
            g.arrow_head(p, (13.5, 8.0), vec2(1.0, 0.0), 3.2);
        }
        Icon::ChevronRight => g.line(p, &[(6.0, 3.5), (10.5, 8.0), (6.0, 12.5)]),
        Icon::ChevronDown => g.line(p, &[(3.5, 6.0), (8.0, 10.5), (12.5, 6.0)]),
        Icon::ChevronLeft => g.line(p, &[(10.0, 3.5), (5.5, 8.0), (10.0, 12.5)]),
        Icon::ChevronUp => g.line(p, &[(3.5, 10.5), (8.0, 6.0), (12.5, 10.5)]),
        Icon::Undo => {
            g.arc(p, 8.5, 8.5, 5.0, -150.0, 60.0);
            g.arrow_head(p, (3.8, 6.3), vec2(-0.6, 1.0), 2.4);
        }
        Icon::Redo => {
            g.arc(p, 7.5, 8.5, 5.0, 120.0, 330.0);
            g.arrow_head(p, (12.2, 6.3), vec2(0.6, 1.0), 2.4);
        }
        Icon::Line => {
            g.line(p, &[(3.0, 13.0), (13.0, 3.0)]);
            g.dot(p, 3.0, 13.0, 1.4);
            g.dot(p, 13.0, 3.0, 1.4);
        }
        Icon::Circle => {
            g.circle(p, 8.0, 8.0, 5.5);
            g.dot(p, 8.0, 8.0, 1.0);
        }
        Icon::Arc => {
            g.arc(p, 8.0, 10.0, 6.0, 200.0, 340.0);
            g.dot(p, 2.4, 8.0, 1.3);
            g.dot(p, 13.6, 8.0, 1.3);
            g.dot(p, 8.0, 10.0, 1.0);
        }
        Icon::Assembly => {
            g.rect(p, 6.5, 2.5, 13.5, 9.5);
            g.line(p, &[(6.5, 6.5), (2.5, 6.5), (2.5, 13.5), (9.5, 13.5), (9.5, 9.5)]);
        }
        Icon::Sheet => {
            g.rect(p, 2.0, 3.5, 14.0, 12.5);
            g.line(p, &[(8.5, 12.5), (8.5, 9.5), (14.0, 9.5)]);
        }
        Icon::Rectangle => {
            g.rect(p, 2.5, 4.0, 13.5, 12.0);
            g.dot(p, 2.5, 4.0, 1.3);
            g.dot(p, 13.5, 12.0, 1.3);
        }
        Icon::Construction => {
            for i in 0..4 {
                let t = i as f32 * 3.0;
                g.line(p, &[(2.5 + t, 13.5 - t), (4.0 + t, 12.0 - t)]);
            }
        }
        Icon::Save => {
            g.closed(p, &[(2.5, 2.5), (11.5, 2.5), (13.5, 4.5), (13.5, 13.5), (2.5, 13.5)]);
            g.rect(p, 5.0, 2.5, 10.5, 6.0);
            g.rect(p, 4.5, 9.0, 11.5, 13.5);
        }
        Icon::Open => {
            g.line(p, &[(2.0, 13.0), (2.0, 3.5), (6.5, 3.5), (8.0, 5.0), (13.0, 5.0), (13.0, 7.0)]);
            g.closed(p, &[(2.0, 13.0), (4.0, 7.5), (14.5, 7.5), (12.5, 13.0)]);
        }
        Icon::Repair => {
            g.line(p, &[(3.0, 13.0), (9.0, 7.0)]);
            g.arc(p, 11.0, 5.0, 3.2, 20.0, 300.0);
            g.line(p, &[(13.5, 3.5), (12.0, 5.0), (13.0, 6.5)]);
        }
        Icon::Rollback => {
            g.line(p, &[(2.5, 8.0), (13.5, 8.0)]);
            g.line(p, &[(2.5, 5.0), (2.5, 11.0)]);
            g.line(p, &[(13.5, 5.0), (13.5, 11.0)]);
            g.line(p, &[(8.0, 3.0), (8.0, 13.0)]);
        }
        Icon::Relation => {
            g.line(p, &[(3.0, 12.0), (3.0, 4.0)]);
            g.line(p, &[(3.0, 12.0), (12.0, 12.0)]);
            g.arc(p, 3.0, 12.0, 5.0, 270.0, 360.0);
        }
        Icon::Suppress => {
            g.line(p, &[(2.0, 8.0), (14.0, 8.0)]);
            g.arc(p, 8.0, 8.0, 5.5, 200.0, 340.0);
            g.line(p, &[(3.5, 13.0), (12.5, 3.0)]);
        }
        Icon::Warning => {
            g.closed(p, &[(8.0, 2.0), (14.5, 14.0), (1.5, 14.0)]);
            g.line(p, &[(8.0, 6.0), (8.0, 9.8)]);
            g.dot(p, 8.0, 12.0, 0.9);
        }
        Icon::Mass => {
            g.line(p, &[(8.0, 2.0), (8.0, 4.5)]);
            g.line(p, &[(2.0, 5.0), (14.0, 5.0)]);
            g.line(p, &[(2.0, 5.0), (3.5, 10.0)]);
            g.line(p, &[(14.0, 5.0), (12.5, 10.0)]);
            g.arc(p, 4.0, 10.0, 2.2, 0.0, 180.0);
            g.arc(p, 12.0, 10.0, 2.2, 0.0, 180.0);
            g.line(p, &[(8.0, 5.0), (8.0, 14.0)]);
            g.line(p, &[(5.0, 14.0), (11.0, 14.0)]);
        }
        Icon::Wireframe => {
            g.closed(p, &[(8.0, 2.0), (14.0, 5.0), (14.0, 11.0), (8.0, 14.0), (2.0, 11.0), (2.0, 5.0)]);
            g.line(p, &[(2.0, 5.0), (8.0, 8.0), (14.0, 5.0)]);
            g.line(p, &[(8.0, 8.0), (8.0, 14.0)]);
            g.line(p, &[(2.0, 11.0), (8.0, 8.0)]);
            g.line(p, &[(8.0, 2.0), (8.0, 8.0)]);
            g.line(p, &[(14.0, 11.0), (8.0, 8.0)]);
        }
        // The Modify drawings keep their ink symmetric about the grid's centre, so the art
        // sits centred on its ribbon tile as the layout rule asks.
        Icon::Polygon => {
            let pts: Vec<(f32, f32)> = (0..6)
                .map(|i| {
                    let a = i as f32 / 6.0 * TAU;
                    (8.0 + 6.0 * a.cos(), 8.0 + 6.0 * a.sin())
                })
                .collect();
            g.closed(p, &pts);
            g.dot(p, 8.0, 8.0, 1.0);
        }
        Icon::Trim => {
            // A line crossed twice, with the piece between the crossings gone.
            g.line(p, &[(2.0, 8.0), (5.0, 8.0)]);
            g.line(p, &[(11.0, 8.0), (14.0, 8.0)]);
            g.line(p, &[(5.0, 3.0), (5.0, 13.0)]);
            g.line(p, &[(11.0, 3.0), (11.0, 13.0)]);
            g.line(p, &[(6.8, 6.8), (9.2, 9.2)]);
            g.line(p, &[(9.2, 6.8), (6.8, 9.2)]);
        }
        Icon::Extend => {
            // A line reaching on to a boundary.
            g.dot(p, 3.0, 9.0, 1.3);
            g.line(p, &[(3.0, 9.0), (7.0, 9.0)]);
            p.add(egui::Shape::dashed_line(&[g.p(7.0, 9.0), g.p(11.5, 9.0)], g.stroke, g.len(1.6), g.len(1.2)));
            g.arrow_head(p, (11.5, 9.0), vec2(1.0, 0.0), 2.2);
            g.line(p, &[(13.5, 3.0), (13.5, 14.0)]);
        }
        Icon::Offset => {
            // A corner and its parallel copy.
            g.line(p, &[(4.0, 13.5), (4.0, 5.5), (12.0, 5.5)]);
            g.line(p, &[(7.5, 13.5), (7.5, 9.0), (12.0, 9.0)]);
            g.arrow_head(p, (12.0, 5.5), vec2(1.0, 0.0), 1.8);
            g.arrow_head(p, (12.0, 9.0), vec2(1.0, 0.0), 1.8);
        }
        Icon::StandardPart => {
            // A hexagon nut face on.
            g.closed(p, &[(5.0, 2.8), (11.0, 2.8), (14.0, 8.0), (11.0, 13.2), (5.0, 13.2), (2.0, 8.0)]);
            g.circle(p, 8.0, 8.0, 2.8);
        }
        Icon::Screws => {
            g.closed(p, &[(4.5, 1.5), (11.5, 1.5), (11.5, 4.5), (4.5, 4.5)]);
            g.line(p, &[(6.5, 4.5), (6.5, 10.5), (9.5, 10.5), (9.5, 4.5)]);
            g.line(p, &[(1.5, 8.0), (4.5, 8.0), (4.5, 14.0), (1.5, 14.0)]);
            g.line(p, &[(14.5, 8.0), (11.5, 8.0), (11.5, 14.0), (14.5, 14.0)]);
        }
        Icon::Freeform => {
            // A round body inside its square cage, with a dot at each corner to pull.
            g.closed(p, &[(2.8, 2.8), (13.2, 2.8), (13.2, 13.2), (2.8, 13.2)]);
            g.circle(p, 8.0, 8.0, 3.9);
            for (x, y) in [(2.8, 2.8), (13.2, 2.8), (13.2, 13.2), (2.8, 13.2)] {
                g.dot(p, x, y, 1.5);
            }
        }
        Icon::Thread => {
            // A shaft on end, with the turns of its thread across it.
            g.closed(p, &[(5.0, 2.5), (11.0, 2.5), (11.0, 13.5), (5.0, 13.5)]);
            for y in [5.0, 7.0, 9.0, 11.0] {
                g.line(p, &[(3.5, y), (12.5, y)]);
            }
        }
        Icon::PartingPlane => {
            g.line(p, &[(1.5, 8.0), (14.5, 8.0)]);
            g.line(p, &[(4.0, 6.0), (5.0, 2.5), (11.0, 2.5), (12.0, 6.0), (4.0, 6.0)]);
            g.line(p, &[(4.0, 10.0), (5.0, 13.5), (11.0, 13.5), (12.0, 10.0), (4.0, 10.0)]);
        }
        Icon::Rib => {
            g.line(p, &[(2.0, 13.5), (14.0, 13.5)]);
            g.closed(p, &[(5.5, 13.5), (7.0, 3.0), (9.0, 3.0), (10.5, 13.5)]);
        }
        Icon::Boss => {
            g.line(p, &[(2.0, 13.5), (14.0, 13.5)]);
            g.closed(p, &[(3.5, 13.5), (4.75, 3.0), (11.25, 3.0), (12.5, 13.5)]);
            g.line(p, &[(6.5, 3.0), (7.0, 9.5), (9.0, 9.5), (9.5, 3.0)]);
        }
        Icon::Lip => {
            g.closed(p, &[(2.0, 13.5), (2.0, 8.0), (14.0, 8.0), (14.0, 13.5)]);
            g.line(p, &[(4.5, 8.0), (4.75, 4.0), (6.25, 4.0), (6.5, 8.0)]);
            g.line(p, &[(9.5, 8.0), (9.75, 4.0), (11.25, 4.0), (11.5, 8.0)]);
        }
        Icon::SnapHook => {
            g.line(p, &[(2.0, 13.5), (14.0, 13.5)]);
            g.closed(p, &[(6.0, 13.5), (6.5, 2.5), (8.5, 2.5), (11.5, 6.5), (8.75, 6.5), (9.0, 13.5)]);
        }
        Icon::Wrap => {
            // A rod with a label wrapped round it.
            g.line(p, &[(4.0, 3.5), (4.0, 12.5)]);
            g.line(p, &[(12.0, 3.5), (12.0, 12.5)]);
            g.line(p, &[(4.0, 3.5), (6.0, 2.5), (10.0, 2.5), (12.0, 3.5)]);
            g.line(p, &[(4.0, 12.5), (6.0, 13.5), (10.0, 13.5), (12.0, 12.5)]);
            g.closed(p, &[(6.0, 6.0), (10.0, 6.0), (10.0, 10.0), (6.0, 10.0)]);
        }
        Icon::Fill => {
            // A closed boundary, and the patch across it.
            g.closed(p, &[(2.5, 5.0), (8.0, 2.5), (13.5, 5.0), (13.5, 11.0), (8.0, 13.5), (2.5, 11.0)]);
            for y in [6.0, 8.0, 10.0] {
                g.line(p, &[(5.0, y), (11.0, y)]);
            }
        }
        Icon::History => {
            g.circle(p, 8.0, 8.0, 5.8);
            g.line(p, &[(8.0, 4.6), (8.0, 8.2), (10.8, 9.8)]);
        }
        Icon::Gear => {
            g.circle(p, 8.0, 8.0, 2.4);
            g.circle(p, 8.0, 8.0, 5.0);
            for i in 0..8 {
                let a = (i as f32) * TAU / 8.0;
                g.line(p, &[(8.0 + 4.8 * a.cos(), 8.0 + 4.8 * a.sin()), (8.0 + 6.6 * a.cos(), 8.0 + 6.6 * a.sin())]);
            }
        }
        Icon::Heart => {
            g.closed(
                p,
                &[
                    (8.0, 13.5),
                    (2.8, 8.5),
                    (2.2, 5.6),
                    (4.4, 3.4),
                    (6.8, 3.8),
                    (8.0, 5.4),
                    (9.2, 3.8),
                    (11.6, 3.4),
                    (13.8, 5.6),
                    (13.2, 8.5),
                ],
            );
        }
        Icon::Bug => {
            g.circle(p, 8.0, 9.2, 3.8);
            g.arc(p, 8.0, 5.0, 2.2, 180.0, 360.0);
            g.line(p, &[(6.5, 3.2), (5.2, 2.0)]);
            g.line(p, &[(9.5, 3.2), (10.8, 2.0)]);
            g.line(p, &[(4.2, 8.2), (1.8, 7.6)]);
            g.line(p, &[(4.2, 10.6), (1.8, 11.4)]);
            g.line(p, &[(11.8, 8.2), (14.2, 7.6)]);
            g.line(p, &[(11.8, 10.6), (14.2, 11.4)]);
        }
        Icon::Plus => {
            g.line(p, &[(3.2, 8.0), (12.8, 8.0)]);
            g.line(p, &[(8.0, 3.2), (8.0, 12.8)]);
        }
        Icon::Filter => {
            g.closed(p, &[(2.5, 3.2), (13.5, 3.2), (9.3, 8.2), (9.3, 13.2), (6.7, 11.8), (6.7, 8.2)]);
        }
    }
}

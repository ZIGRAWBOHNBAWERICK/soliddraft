//! What the Motion panel draws: a bar with the playing, the time and what is selected; a ruler of
//! seconds over a row for each driven mate, one for the explode steps and one for the view; and
//! the clashes beside them. It asks for changes ([`TimelineAction`]) and makes none itself.

use super::{Draft, Item, TimelineAction as Ask, motion_end, untimed};
use crate::assembly::{AssemblySession, AssemblyState};
use crate::geometry_message::for_user;
use crate::icons::{self, Icon};
use crate::menu::{self, Row};
use crate::number_field::NumberField;
use crate::state::AppState;
use crate::theme;
use egui::text::{LayoutJob, TextWrapping};
use egui::{
    Align2, Color32, CornerRadius, CursorIcon, FontId, PopupCloseBehavior, Pos2, Rect, Response, Sense, Shape, Stroke,
    StrokeKind, Ui, UiBuilder, WidgetInfo, WidgetType, pos2, vec2,
};
use soliddraft_assembly::timeline::LONGEST;
use soliddraft_assembly::{AssemblyDocument, DrivableMate, MateId, MotionSolved};

/// The heights of the bar, the ruler, a row, and one line of explode steps in theirs.
const BAR: f32 = 34.0;
const RULER: f32 = 24.0;
const ROW: f32 = 28.0;
const LANE: f32 = 22.0;
/// The widths of the names beside the tracks and of the clash list.
const NAMES: f32 = 236.0;
const LIST: f32 = 248.0;
/// The room left of 0 s and right of the end, so a key there is all seen.
const MARGIN: f32 = 14.0;
/// Half a key's width, and how far from its middle it is taken hold of.
const KEY: f32 = 5.5;
const HOLD: f32 = 8.0;
/// How much of a step's bar at either end changes its length.
const END: f32 = 6.0;
/// The least seconds the ruler shows when it shows all.
const LEAST: f64 = 5.0;
/// The steps a ruler may take, in seconds: from one number to the next and from line to line.
const TICKS: [(f64, f64); 13] = [
    (0.1, 0.02),
    (0.2, 0.05),
    (0.5, 0.1),
    (1.0, 0.1),
    (2.0, 0.5),
    (5.0, 1.0),
    (10.0, 2.0),
    (30.0, 5.0),
    (60.0, 10.0),
    (120.0, 30.0),
    (300.0, 60.0),
    (600.0, 120.0),
    (1800.0, 300.0),
];
const SPEEDS: [f64; 5] = [0.25, 0.5, 1.0, 2.0, 4.0];

/// What the drawing keeps from one frame to the next.
#[derive(Default)]
pub struct Sheet {
    /// The seconds the ruler shows, from and how many; all of them when unset.
    window: Option<(f64, f64)>,
    /// Those it showed when the pointer took hold of it. It shows them until that lets go, or the
    /// time would run from the pointer.
    gripped: Option<(f64, f64)>,
    /// How many it showed last to show all.
    all: f64,
    held: Option<Held>,
}

impl Sheet {
    /// Where seconds are on `ruler`, for a timeline `length` long at `time`. To show all it is no
    /// longer than that needs, and with the time beyond the end it changes only when the time is
    /// off it, so a click on it leaves it as it is.
    fn scale(&mut self, ruler: Rect, length: f64, time: f64) -> Scale {
        let (left, width) = (ruler.left() + MARGIN, (ruler.width() - 2.0 * MARGIN).max(1.0));
        let shown = |(from, span)| Scale { left, width, from, span };
        if let Some(window) = self.gripped.or(self.window) {
            return shown(window);
        }
        let holds = |span: f64| shown((0.0, span)).x(time) <= ruler.right();
        let least = (1.08 * length).max(LEAST);
        if holds(least) {
            self.all = least;
        } else if !holds(self.all) || time < self.all / 2.0 {
            self.all = 1.08 * time;
        }
        shown((0.0, self.all))
    }

    pub(super) fn grabbed(&self) -> Option<Item> {
        self.held.map(|held| held.item)
    }

    /// Lets go of what `there` has no more, or has at another time than when it was taken.
    pub(super) fn settle(&mut self, there: impl Fn(Item) -> Option<[f64; 2]>) {
        self.held = self.held.filter(|held| there(held.item) == Some(held.was));
    }
}

/// Something of the timeline the pointer has hold of.
#[derive(Clone, Copy)]
struct Held {
    item: Item,
    part: Part,
    /// When it starts and how long it takes: as it was, and as it is held now.
    was: [f64; 2],
    now: [f64; 2],
}

/// Which part of it.
#[derive(Clone, Copy, PartialEq)]
enum Part {
    Whole,
    Start,
    End,
}

/// Where seconds are on the screen.
#[derive(Clone, Copy)]
struct Scale {
    left: f32,
    width: f32,
    from: f64,
    span: f64,
}

impl Scale {
    fn x(&self, time: f64) -> f32 {
        self.left + ((time - self.from) / self.span) as f32 * self.width
    }

    fn time(&self, x: f32) -> f64 {
        self.from + f64::from((x - self.left) / self.width) * self.span
    }

    /// From one number of the ruler to the next, and from line to line.
    fn ticks(&self) -> (f64, f64) {
        let wide = |every: f64| (every / self.span) as f32 * self.width >= 56.0;
        TICKS.into_iter().find(|(every, _)| wide(*every)).unwrap_or(TICKS[TICKS.len() - 1])
    }

    /// `time` on the nearest line of the ruler, on the timeline.
    fn snapped(&self, time: f64) -> f64 {
        let (_, line) = self.ticks();
        // Whole lines a second, or whole seconds a line, so 0.1 s lines give 0.3 and not 0.30000000000000004.
        let near = if line < 1.0 {
            (time * (1.0 / line).round()).round() / (1.0 / line).round()
        } else {
            (time / line).round() * line
        };
        near.clamp(0.0, LONGEST)
    }
}

/// A time for people: 1.676 s, or 2 min 5 s.
pub(crate) fn seconds(time: f64) -> String {
    let tidy = |v: f64| {
        let text = format!("{v:.3}");
        text.trim_end_matches('0').trim_end_matches('.').to_owned()
    };
    if time < 60.0 {
        return format!("{} s", tidy(time));
    }
    let minutes = (time / 60.0).floor();
    match tidy(time - 60.0 * minutes).as_str() {
        "0" => format!("{minutes} min"),
        rest => format!("{minutes} min {rest} s"),
    }
}

/// Explode step `id` as the Configurations panel names it, and whether the configuration shown
/// has it.
fn step_name(doc: &AssemblyDocument, id: u32) -> (String, bool) {
    let explode = &doc.assembly().explode;
    let Some(i) = explode.iter().position(|s| s.id == id) else {
        return ("A step of another configuration".into(), false);
    };
    let what = doc.listed_names(&explode[i].occurrences);
    (format!("{}. {}", i + 1, what.join(", ")), true)
}

/// The panel's own name, for what keeps clear of it.
pub(crate) const ID: &str = "motion_panel";

/// The panel, while it is open and an assembly is the document worked on.
pub fn panel(root: &mut Ui, state: &mut AppState) {
    if !state.assembly.timeline.open || !state.assembly.is_active() {
        return;
    }
    egui::Panel::bottom(ID)
        .resizable(true)
        .default_size(214.0)
        .size_range(140.0..=520.0)
        .frame(egui::Frame::new().fill(theme::panel()).inner_margin(egui::Margin::ZERO))
        .show_separator_line(false)
        .show(root, |ui| show(ui, state));
}

fn show(ui: &mut Ui, state: &mut AppState) {
    let mut asks = Vec::new();
    let looking = state.assembly.session.as_ref().and_then(|s| s.doc.clashes_reached());
    let behind = crate::behind::notice(state, crate::behind::Shown::Motion);
    let AssemblyState { session, timeline: d, .. } = &mut state.assembly;
    let Some(s) = session.as_ref() else { return };
    let full = ui.available_rect_before_wrap();
    ui.allocate_rect(full, Sense::hover());
    let bar_rect = Rect::from_min_size(full.min, vec2(full.width(), BAR));
    let body = Rect::from_min_max(pos2(full.left(), bar_rect.bottom()), full.max);
    let (tracks_rect, list_rect) = body.split_left_right_at_x(body.right() - LIST);

    let solved = s.doc.motion_solved();
    bar(ui, bar_rect, s, d, &solved, &mut asks);
    tracks(ui, tracks_rect, s, d, &solved, &mut asks);
    let update = clashes(ui, list_rect, s, d, looking, behind.as_ref(), &mut asks);
    let line = Stroke::new(1.0, theme::line());
    ui.painter().hline(full.x_range(), full.top() + 0.5, Stroke::new(1.0, theme::line_strong()));
    ui.painter().hline(full.x_range(), bar_rect.bottom() - 0.5, line);
    ui.painter().vline(list_rect.left() + 0.5, body.y_range(), line);
    for ask in asks {
        super::apply(state, ask);
    }
    if let Some(update) = update {
        state.push(update);
    }
}

/// A part of the panel to put controls in.
fn area(ui: &mut Ui, salt: &str, rect: Rect, layout: egui::Layout) -> Ui {
    let mut child = ui.new_child(UiBuilder::new().id_salt(salt).max_rect(rect).layout(layout));
    child.set_clip_rect(rect.intersect(ui.clip_rect()));
    child.spacing_mut().item_spacing = vec2(6.0, 4.0);
    child
}

fn named(response: &Response, kind: WidgetType, name: &str) {
    response.widget_info(|| WidgetInfo::labeled(kind, true, name));
    #[cfg(target_arch = "wasm32")]
    crate::web::show_control(format!("Motion: {name}"), response.rect);
}

/// A button that is an icon, with what it does as its name.
fn tool(ui: &mut Ui, icon: Icon, name: &str, on: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
    named(&response, WidgetType::Button, name);
    let fill = match (on, response.hovered()) {
        (true, _) => theme::selection_bg(),
        (false, true) => theme::hover(),
        (false, false) => Color32::TRANSPARENT,
    };
    ui.painter().rect_filled(rect, CornerRadius::same(theme::radii().tool), fill);
    if response.has_focus() {
        let ring = Stroke::new(1.0, theme::accent());
        ui.painter().rect_stroke(rect, CornerRadius::same(theme::radii().tool), ring, StrokeKind::Inside);
    }
    let ink = if on { theme::selection_ink() } else { theme::ink() };
    icons::paint(ui.painter(), icon, rect.shrink(5.0), ink);
    response.on_hover_text(name)
}

/// One line of text no wider than `width`, cut short with an ellipsis.
fn line(ui: &Ui, text: &str, font: FontId, ink: Color32, width: f32) -> std::sync::Arc<egui::Galley> {
    let mut job = LayoutJob::simple_singleline(text.to_owned(), font, ink);
    job.wrap = TextWrapping::truncate_at_width(width.max(1.0));
    ui.painter().layout_job(job)
}

/// How many decimals `value` has, up to three.
fn decimals(value: f64) -> usize {
    (0..3).find(|n| ((value * 10f64.powi(*n)).round() / 10f64.powi(*n) - value).abs() < 5e-4).map_or(3, |n| n as usize)
}

/// A number typed, not dragged: each change is an undo step. The new one, when there is one.
fn number(ui: &mut Ui, name: &str, value: f64, unit: &str) -> Option<f64> {
    let mut typed = value;
    let field =
        NumberField::new(&mut typed).speed(0.0).max_decimals(decimals(value)).suffix(unit).update_while_editing(false);
    let response = ui.add_sized(vec2(72.0, 22.0), field);
    named(&response, WidgetType::DragValue, name);
    (response.changed() && typed != value).then_some(typed)
}

fn bar(ui: &mut Ui, rect: Rect, s: &AssemblySession, d: &mut Draft, solved: &MotionSolved, asks: &mut Vec<Ask>) {
    ui.painter().rect_filled(rect, CornerRadius::ZERO, theme::panel_header());
    let timeline = s.doc.timeline();
    let inner = rect.shrink2(vec2(10.0, 0.0));
    let mut right = area(ui, "motion_bar_end", inner, egui::Layout::right_to_left(egui::Align::Center));
    if tool(&mut right, Icon::Close, "Close Motion", false).clicked() {
        asks.push(Ask::Toggle);
    }
    // Only a timeline with something on it has a motion to make a clip of.
    if timeline.length() > 0.0 && tool(&mut right, Icon::Save, "Export a motion clip", false).clicked() {
        asks.push(Ask::ExportClip);
    }
    progress(&mut right, d, timeline, solved, asks);
    let room = right.min_rect().left() - 8.0;

    let left = Rect::from_min_max(inner.min, pos2(room, inner.bottom()));
    let mut ui = area(ui, "motion_bar", left, egui::Layout::left_to_right(egui::Align::Center));
    let ui = &mut ui;
    let (mark, _) = ui.allocate_exact_size(vec2(15.0, 15.0), Sense::hover());
    icons::paint(ui.painter(), Icon::Motion, mark, theme::muted());
    ui.label(egui::RichText::new("Motion").family(theme::semibold()).size(theme::text::LABEL));
    ui.add_space(8.0);
    if tool(ui, Icon::ToStart, "Go to the start", false).clicked() {
        asks.push(Ask::Seek(0.0));
    }
    let (icon, name) = if d.is_playing() { (Icon::Pause, "Pause") } else { (Icon::Play, "Play") };
    if tool(ui, icon, name, d.is_playing()).clicked() {
        asks.push(Ask::Play);
    }
    if tool(ui, Icon::Repeat, "Repeat", d.repeat).clicked() {
        asks.push(Ask::Repeat);
    }
    let speed = |v: f64| format!("{v}×");
    let choice =
        egui::ComboBox::from_id_salt("motion_speed").width(58.0).selected_text(speed(d.speed)).show_ui(ui, |ui| {
            for v in SPEEDS {
                if ui.selectable_label(d.speed == v, speed(v)).clicked() {
                    asks.push(Ask::Speed(v));
                }
            }
        });
    choice.response.on_hover_text("How fast it plays");
    let mut time = d.time;
    let field = NumberField::new(&mut time).range(0.0..=LONGEST).speed(0.02).max_decimals(3).suffix(" s");
    let field = ui.add_sized(vec2(72.0, 22.0), field);
    named(&field, WidgetType::DragValue, "Time");
    if field.changed() {
        asks.push(Ask::Seek(time));
    }
    ui.label(egui::RichText::new(format!("of {}", seconds(timeline.length()))).color(theme::muted()));
    if d.sheet.window.is_some() && tool(ui, Icon::Fit, "Show all of the timeline", false).clicked() {
        d.sheet.window = None;
    }
    if let Some(item) = d.selected {
        ui.separator();
        selected(ui, s, item, asks);
    }
}

/// How the solving stands, or what went wrong, at the right end of the bar.
fn progress(
    ui: &mut Ui,
    d: &Draft,
    timeline: &soliddraft_assembly::Timeline,
    solved: &MotionSolved,
    asks: &mut Vec<Ask>,
) {
    let text = |ui: &mut Ui, text: &str, ink: Color32| {
        let galley = line(ui, text, theme::font(theme::text::LABEL), ink, (ui.available_width() * 0.5).max(120.0));
        let (rect, response) = ui.allocate_exact_size(galley.size(), Sense::hover());
        response.widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, text));
        ui.painter().galley(rect.min, galley, ink);
        response.on_hover_text(text);
    };
    let share = solved.until.unwrap_or(0.0) / motion_end(timeline).max(1e-9);
    if solved.working {
        let cancel = ui.small_button("Cancel");
        named(&cancel, WidgetType::Button, "Stop working out the motion");
        if cancel.clicked() {
            asks.push(Ask::StopSolving);
        }
        text(ui, &format!("Working out the motion, {:.0}%", 100.0 * share.min(1.0)), theme::muted());
    } else if let Some(why) = &d.error {
        text(ui, why, theme::error());
    } else if let Some(why) = &solved.stops {
        let why = for_user(why);
        let mut letters = why.chars();
        let first: String = letters.next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
        text(ui, &format!("{first}{}", letters.as_str()), theme::warn());
    } else if !solved.whole && d.held.is_some() {
        let go_on = ui.small_button("Go on");
        named(&go_on, WidgetType::Button, "Go on working out the motion");
        if go_on.clicked() {
            asks.push(Ask::Solve);
        }
        text(ui, &format!("The motion is worked out to {}", seconds(solved.until.unwrap_or(0.0))), theme::muted());
    }
}

/// What is selected, its numbers and what can be done with it.
fn selected(ui: &mut Ui, s: &AssemblySession, item: Item, asks: &mut Vec<Ask>) {
    let title = |ui: &mut Ui, text: &str| {
        let galley = line(ui, text, theme::font_medium(theme::text::LABEL), theme::ink(), 150.0);
        let (rect, response) = ui.allocate_exact_size(galley.size(), Sense::hover());
        ui.painter().galley(rect.min, galley, theme::ink());
        response.on_hover_text(text);
    };
    let caption = |ui: &mut Ui, text: &str| ui.label(egui::RichText::new(text).color(theme::muted()));
    let timeline = s.doc.timeline();
    let moved = |ui: &mut Ui, time: f64, asks: &mut Vec<Ask>| {
        ui.label(egui::RichText::new("at").color(theme::muted()));
        if let Some(to) = number(ui, "Key time", time, " s") {
            asks.push(Ask::Move(item, to));
        }
    };
    match item {
        Item::Key(id, time) => {
            let Some(mate) = s.doc.drivable_mates().into_iter().find(|m| m.id == id) else { return };
            title(ui, &mate.name);
            moved(ui, time, asks);
            if let Some(value) = timeline.value_at(id, time) {
                caption(ui, "is");
                if let Some(value) = number(ui, "Key value", value, mate.unit) {
                    asks.push(Ask::SetKey(id, time, value));
                }
            }
        }
        Item::Step(id) => {
            let Some(span) = timeline.explode.iter().find(|span| span.step == id) else { return };
            title(ui, &step_name(&s.doc, id).0);
            caption(ui, "from");
            if let Some(start) = number(ui, "Step start", span.start, " s") {
                asks.push(Ask::Span(id, start, span.length));
            }
            caption(ui, "takes");
            if let Some(length) = number(ui, "Step length", span.length, " s") {
                asks.push(Ask::Span(id, span.start, length));
            }
        }
        Item::View(time) => {
            title(ui, "View");
            moved(ui, time, asks);
            if ui.button("Use the view now").clicked() {
                asks.push(Ask::SetView(time));
            }
        }
    }
    if tool(ui, Icon::Trash, "Take it off the timeline", false).clicked() {
        asks.push(Ask::Delete(Some(item)));
    }
}

/// The ruler and the rows under it.
fn tracks(ui: &mut Ui, rect: Rect, s: &AssemblySession, d: &mut Draft, solved: &MotionSolved, asks: &mut Vec<Ask>) {
    let timeline = s.doc.timeline();
    let ruler = Rect::from_min_max(pos2(rect.left() + NAMES, rect.top()), pos2(rect.right(), rect.top() + RULER));
    let scale = d.sheet.scale(ruler, timeline.length(), d.time);
    zoom(ui, Rect::from_min_max(ruler.min, rect.max), &scale, d);
    let corner = Rect::from_min_max(rect.min, ruler.left_bottom());
    let mut names =
        area(ui, "motion_drive", corner.shrink2(vec2(8.0, 1.0)), egui::Layout::left_to_right(egui::Align::Center));
    drive_a_mate(&mut names, &s.doc, asks);

    let rows = Rect::from_min_max(pos2(rect.left(), ruler.bottom()), rect.max);
    let mut body = area(ui, "motion_rows", rows, egui::Layout::top_down(egui::Align::Min));
    egui::ScrollArea::vertical().id_salt("motion_rows_scroll").auto_shrink([false, false]).show(&mut body, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let mates = s.doc.drivable_mates();
        for keys in timeline.motion_keys().chunk_by(|a, b| a.mate == b.mate) {
            if let Some(mate) = mates.iter().find(|m| m.id == keys[0].mate) {
                mate_row(ui, s, d, &scale, mate, asks);
            }
        }
        steps_row(ui, s, d, &scale, asks);
        view_row(ui, s, d, &scale, asks);
    });
    // The clip keeps what a zoomed ruler has to its left off the names.
    let painter = ui.painter().with_clip_rect(Rect::from_min_max(pos2(ruler.left(), rect.top()), rect.max));
    let gripped = draw_ruler(ui, &painter, ruler, &scale, d, (solved, motion_end(timeline)), asks);
    d.sheet.gripped = gripped.then_some((scale.from, scale.span));
    // What was taken hold of may be gone, and with it what says that the pointer let go.
    if !ui.input(|i| i.pointer.any_down()) {
        d.sheet.held = None;
    }
    ui.painter().vline(ruler.left() + 0.5, rect.y_range(), Stroke::new(1.0, theme::line()));
    let x = scale.x(d.time).round() + 0.5;
    painter.vline(x, ruler.bottom()..=rect.bottom(), Stroke::new(1.5, theme::accent()));
}

/// Ctrl and the wheel, or a pinch, go in and out about the pointer; a sideways scroll goes along.
fn zoom(ui: &Ui, rect: Rect, scale: &Scale, d: &mut Draft) {
    let Some(at) = ui.input(|i| i.pointer.hover_pos()).filter(|at| rect.contains(*at)) else { return };
    if !ui.rect_contains_pointer(rect) {
        return;
    }
    let (factor, along) = ui.input(|i| (f64::from(i.zoom_delta()), i.smooth_scroll_delta().x));
    if factor == 1.0 && along == 0.0 {
        return;
    }
    let span = (scale.span / factor).clamp(0.2, LONGEST);
    let held = scale.time(at.x);
    let from = held - (held - scale.from) * span / scale.span - f64::from(along / scale.width) * span;
    d.sheet.window = Some((from.clamp(0.0, LONGEST - 0.2), span));
}

/// Draws the ruler, and whether the pointer has hold of it.
fn draw_ruler(
    ui: &Ui,
    painter: &egui::Painter,
    rect: Rect,
    scale: &Scale,
    d: &Draft,
    (solved, motion): (&MotionSolved, f64),
    asks: &mut Vec<Ask>,
) -> bool {
    painter.rect_filled(rect, CornerRadius::ZERO, theme::panel_header());
    // How far the motion is solved, while that is not all.
    if !solved.whole
        && let Some(until) = solved.until
    {
        let bar =
            Rect::from_x_y_ranges(scale.x(0.0)..=scale.x(until.min(motion)), rect.bottom() - 4.0..=rect.bottom() - 1.0);
        painter.rect_filled(bar, CornerRadius::ZERO, theme::accent_alpha(110));
    }
    let (every, line) = scale.ticks();
    let ratio = (every / line).round() as i64;
    let first = (scale.from / line).floor().max(0.0) as i64;
    let last = ((scale.from + scale.span * 1.05).min(LONGEST) / line).ceil() as i64;
    for i in first..=last {
        let time = i as f64 * line;
        let x = scale.x(time).round() + 0.5;
        let named = i % ratio == 0;
        let ink = if named { theme::line_strong() } else { theme::line() };
        painter.vline(x, rect.bottom() - if named { 8.0 } else { 4.0 }..=rect.bottom(), Stroke::new(1.0, ink));
        if named {
            painter.text(
                pos2(x, rect.top() + 2.0),
                Align2::CENTER_TOP,
                seconds(time),
                theme::font(theme::text::SMALL),
                theme::muted(),
            );
        }
    }
    painter.hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0, theme::line()));
    for clash in d.clashes.iter().flat_map(|found| &found.clashes.clashes) {
        let (from, to) = (scale.x(clash.first), scale.x(clash.last));
        let mark = Rect::from_x_y_ranges(from..=to.max(from + 3.0), rect.bottom() - 6.0..=rect.bottom() - 1.0);
        painter.rect_filled(mark, CornerRadius::same(1), theme::danger());
    }
    let ruler = ui.interact(rect, ui.id().with("motion_ruler"), Sense::click_and_drag());
    named(&ruler, WidgetType::Slider, "Timeline");
    // From the press on: a drag is only told from a click after a while.
    let gripped = ruler.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_down());
    if (gripped || ruler.clicked())
        && let Some(at) = ruler.interact_pointer_pos()
    {
        // The room right of the last second is still that second; beyond the ruler it goes on.
        let x = if at.x <= rect.right() { at.x.min(scale.left + scale.width) } else { at.x };
        asks.push(Ask::Seek(scale.snapped(scale.time(x))));
    }
    let x = scale.x(d.time);
    let head = [(-5.5, -13.0), (5.5, -13.0), (5.5, -6.0), (0.0, 0.0), (-5.5, -6.0)];
    let head = head.map(|(dx, dy)| pos2(x + dx, rect.bottom() + dy)).to_vec();
    painter.add(Shape::convex_polygon(head, theme::accent(), Stroke::NONE));
    if ruler.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
    }
    gripped
}

fn popup(response: &Response, add: impl FnOnce(&mut Ui)) {
    egui::Popup::menu(response)
        .align(egui::RectAlign::TOP_START)
        .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
        .style(menu::style)
        .frame(menu::frame())
        .show(add);
}

fn drive_a_mate(ui: &mut Ui, doc: &AssemblyDocument, asks: &mut Vec<Ask>) {
    let button = ui.small_button("Drive a mate");
    named(&button, WidgetType::Button, "Drive a mate");
    popup(&button, |ui| {
        let keyed = |id: MateId| doc.timeline().motion_keys().iter().any(|k| k.mate == id);
        let free: Vec<DrivableMate> = doc.drivable_mates().into_iter().filter(|m| !keyed(m.id)).collect();
        menu::title(ui, "Drive a mate over time");
        if free.is_empty() {
            let why = "Add a mate with a distance, an angle or a percentage first";
            let _ = Row::new(Icon::AddKey, "No other mate to drive").enabled(false, why).show(ui);
        }
        egui::ScrollArea::vertical().max_height((ui.ctx().content_rect().height() - 160.0).max(78.0)).show(ui, |ui| {
            for mate in free {
                let now = format!("{}{}", (mate.value * 1e3).round() / 1e3, mate.unit);
                #[cfg(target_arch = "wasm32")]
                let top = ui.cursor();
                if Row::new(Icon::AddKey, &mate.name).shortcut(now).show(ui) {
                    asks.push(Ask::AddKey(mate.id));
                }
                #[cfg(target_arch = "wasm32")]
                crate::web::show_control(
                    format!("Motion: Drive {}", mate.name),
                    Rect::from_min_max(top.min, pos2(top.min.x + 120.0, ui.cursor().min.y)),
                );
            }
        });
    });
}

/// A row's two parts: where its name goes, and its track.
fn row(ui: &mut Ui, height: f32) -> (Rect, Rect) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0, theme::line_faint()));
    let (names, track) = rect.split_left_right_at_x(rect.left() + NAMES);
    (names.shrink2(vec2(8.0, 0.0)), track)
}

fn row_name(ui: &mut Ui, rect: Rect, name: &str, room: f32) {
    let galley = line(ui, name, theme::font_medium(theme::text::LABEL), theme::ink(), room);
    let at = pos2(rect.left() + 2.0, rect.center().y - galley.size().y / 2.0);
    ui.painter().galley(at, galley, theme::ink());
}

/// The names' controls, from the right.
fn row_tools(ui: &mut Ui, salt: impl std::fmt::Display, rect: Rect) -> Ui {
    area(ui, &format!("motion_tools_{salt}"), rect, egui::Layout::right_to_left(egui::Align::Center))
}

/// Takes hold of `item` at `rect`: a click selects it and a drag moves it. Its span as held now.
fn hold(
    ui: &Ui,
    rect: Rect,
    d: &mut Draft,
    scale: &Scale,
    (item, part, was): (Item, Part, [f64; 2]),
    name: &str,
    asks: &mut Vec<Ask>,
) -> Response {
    let which = match item {
        Item::Key(mate, time) => (0, mate.0, time.to_bits()),
        Item::Step(step) => (1, step, part as u64),
        Item::View(time) => (2, 0, time.to_bits()),
    };
    let response = ui.interact(rect, ui.id().with(("motion_item", which)), Sense::click_and_drag());
    named(&response, WidgetType::Button, name);
    if response.clicked() || response.drag_started() {
        asks.push(Ask::Select(Some(item)));
    }
    if response.drag_started() {
        d.sheet.held = Some(Held { item, part, was, now: was });
    }
    if response.dragged()
        && let Some(held) = d.sheet.held.as_mut().filter(|held| held.item == item)
        && let (Some(at), Some(pressed)) = (response.interact_pointer_pos(), ui.input(|i| i.pointer.press_origin()))
    {
        let by = scale.time(at.x) - scale.time(pressed.x);
        let [start, length] = held.was;
        held.now = match held.part {
            Part::Whole => [scale.snapped(start + by), length],
            Part::Start => {
                let from = scale.snapped(start + by).min(start + length - scale.ticks().1);
                [from, start + length - from]
            }
            Part::End => [start, (scale.snapped(start + length + by) - start).max(scale.ticks().1)],
        };
    }
    if response.drag_stopped()
        && let Some(held) = d.sheet.held.take_if(|held| held.item == item)
        && held.now != held.was
    {
        asks.push(match held.item {
            Item::Step(step) => Ask::Span(step, held.now[0], held.now[1]),
            item => Ask::Move(item, held.now[0]),
        });
    }
    response
}

/// When `item` is, as it is held now.
fn held_at(d: &Draft, item: Item, was: [f64; 2]) -> [f64; 2] {
    d.sheet.held.filter(|held| held.item == item).map_or(was, |held| held.now)
}

/// A key at `time`: its diamond, and what can be done with it.
fn key(
    ui: &Ui,
    track: Rect,
    d: &mut Draft,
    scale: &Scale,
    (item, time): (Item, f64),
    (name, menu_name): (&str, &str),
    asks: &mut Vec<Ask>,
) {
    let place = |time: f64| Rect::from_center_size(pos2(scale.x(time), track.center().y), vec2(2.0 * HOLD, 20.0));
    if place(time).right() < track.left() || place(time).left() > track.right() {
        return;
    }
    let grip = place(time).intersect(track);
    let response = hold(ui, grip, d, scale, (item, Part::Whole, [time, 0.0]), name, asks);
    let at = place(held_at(d, item, [time, 0.0])[0]).center();
    let chosen = d.selected == Some(item);
    let hot = response.hovered() || response.dragged() || response.has_focus();
    let fill = if chosen || hot { theme::accent() } else { theme::panel() };
    let side = if hot { KEY + 1.0 } else { KEY };
    let points = [vec2(-side, 0.0), vec2(0.0, -side), vec2(side, 0.0), vec2(0.0, side)].map(|by| at + by).to_vec();
    let painter = ui.painter().with_clip_rect(track.intersect(ui.clip_rect()));
    painter.add(Shape::convex_polygon(points, fill, Stroke::new(1.5, theme::accent())));
    if response.dragged() {
        painter.text(
            at - vec2(0.0, 9.0),
            Align2::CENTER_BOTTOM,
            seconds(scale.time(at.x)),
            theme::font(theme::text::SMALL),
            theme::ink(),
        );
    }
    let view = matches!(item, Item::View(_));
    menu::context(&response, menu_name, |ui| {
        if Row::new(Icon::Play, "Go to this time").lead().show(ui) {
            asks.push(Ask::Seek(time));
        }
        if view && Row::new(Icon::Eye, "Use the view now").show(ui) {
            asks.push(Ask::SetView(time));
        }
        menu::line(ui);
        if Row::new(Icon::Trash, "Delete key").danger(true).show(ui) {
            asks.push(Ask::Delete(Some(item)));
        }
    });
    if !response.dragged() {
        response.on_hover_text(name);
    }
}

/// The line from key to key, plain where nothing changes between two.
fn joined(ui: &Ui, track: Rect, scale: &Scale, times: &[f64], changes: impl Fn(usize) -> bool) {
    let painter = ui.painter().with_clip_rect(track.intersect(ui.clip_rect()));
    for (i, pair) in times.windows(2).enumerate() {
        let stroke = if changes(i) {
            Stroke::new(3.0, theme::accent_alpha(120))
        } else {
            Stroke::new(1.0, theme::line_strong())
        };
        painter.hline(scale.x(pair[0])..=scale.x(pair[1]), track.center().y, stroke);
    }
}

fn mate_row(ui: &mut Ui, s: &AssemblySession, d: &mut Draft, scale: &Scale, mate: &DrivableMate, asks: &mut Vec<Ask>) {
    let timeline = s.doc.timeline();
    let (names, track) = row(ui, ROW);
    row_name(ui, names, &mate.name, names.width() - 114.0);
    let mut tools = row_tools(ui, mate.id, names);
    if tool(&mut tools, Icon::AddKey, &format!("Add a key for {}", mate.name), false).clicked() {
        asks.push(Ask::AddKey(mate.id));
    }
    let now = timeline.value_at(mate.id, d.time).unwrap_or(mate.value);
    if let Some(value) = number(&mut tools, &format!("{} now", mate.name), (now * 1e6).round() / 1e6, mate.unit) {
        asks.push(Ask::SetKey(mate.id, d.time, value));
    }
    let keys: Vec<(f64, f64)> =
        timeline.motion_keys().iter().filter(|k| k.mate == mate.id).map(|k| (k.time, k.value)).collect();
    let times: Vec<f64> = keys.iter().map(|(t, _)| held_at(d, Item::Key(mate.id, *t), [*t, 0.0])[0]).collect();
    joined(ui, track, scale, &times, |i| keys[i].1 != keys[i + 1].1);
    for (time, value) in keys {
        let name = format!("{} at {}: {}{}", mate.name, seconds(time), (value * 1e3).round() / 1e3, mate.unit);
        key(ui, track, d, scale, (Item::Key(mate.id, time), time), (&name, &mate.name), asks);
    }
}

fn view_row(ui: &mut Ui, s: &AssemblySession, d: &mut Draft, scale: &Scale, asks: &mut Vec<Ask>) {
    let (names, track) = row(ui, ROW);
    row_name(ui, names, "View", names.width() - 70.0);
    let mut tools = row_tools(ui, "view", names);
    if tool(&mut tools, Icon::AddKey, "Add the view now", false).clicked() {
        asks.push(Ask::AddView);
    }
    let keys = &s.doc.timeline().camera;
    if !keys.is_empty() {
        let (icon, name) = if d.moves_view {
            (Icon::Eye, "Stop moving the view")
        } else {
            (Icon::EyeOff, "Move the view with the time")
        };
        if tool(&mut tools, icon, name, false).clicked() {
            asks.push(Ask::MoveView);
        }
    }
    let times: Vec<f64> = keys.iter().map(|k| held_at(d, Item::View(k.time), [k.time, 0.0])[0]).collect();
    joined(ui, track, scale, &times, |i| {
        let at = |k: &soliddraft_assembly::CameraKey| (k.target, k.distance, k.yaw, k.pitch);
        at(&keys[i]) != at(&keys[i + 1])
    });
    for view in keys {
        let name = format!("View at {}", seconds(view.time));
        key(ui, track, d, scale, (Item::View(view.time), view.time), (&name, "View"), asks);
    }
}

/// The explode steps, those that overlap one under the other.
fn steps_row(ui: &mut Ui, s: &AssemblySession, d: &mut Draft, scale: &Scale, asks: &mut Vec<Ask>) {
    let spans = &s.doc.timeline().explode;
    let mut ends: Vec<f64> = Vec::new();
    let lanes: Vec<usize> = spans
        .iter()
        .map(|span| {
            let free = ends.iter().position(|end| *end <= span.start + 1e-9).unwrap_or(ends.len());
            if free == ends.len() {
                ends.push(0.0);
            }
            ends[free] = span.start + span.length;
            free
        })
        .collect();
    let height = (LANE * ends.len() as f32 + 6.0).max(ROW);
    let (names, track) = row(ui, height);
    row_name(ui, names, "Explode steps", names.width() - 40.0);
    let mut tools = row_tools(ui, "steps", names);
    let add = tool(&mut tools, Icon::AddKey, "Add an explode step", false);
    popup(&add, |ui| {
        menu::title(ui, "Explode steps to add");
        let free = untimed(&s.doc);
        if free.is_empty() {
            let why = "Make explode steps in the Configurations panel";
            let _ = Row::new(Icon::Cad("explode"), "No other step to add").enabled(false, why).show(ui);
        } else if free.len() > 1 && Row::new(Icon::Cad("explode"), "All, one after the other").lead().show(ui) {
            asks.push(Ask::AddSteps);
        }
        for id in free {
            if Row::new(Icon::Cad("explode"), step_name(&s.doc, id).0).show(ui) {
                asks.push(Ask::AddStep(id));
            }
        }
    });
    for (span, lane) in spans.iter().zip(lanes) {
        let item = Item::Step(span.step);
        let was = [span.start, span.length];
        let (name, here) = step_name(&s.doc, span.step);
        let top = track.top() + 3.0 + LANE * lane as f32;
        let block = |[start, length]: [f64; 2]| {
            Rect::from_x_y_ranges(
                scale.x(start)..=scale.x(start + length).max(scale.x(start) + 4.0),
                top + 1.0..=top + LANE - 1.0,
            )
        };
        let whole = block(was);
        let said = format!("Step {name}, {} for {}", seconds(span.start), seconds(span.length));
        let body = hold(ui, whole.intersect(track), d, scale, (item, Part::Whole, was), &said, asks);
        let mut hot = body.hovered() || body.dragged();
        let ends = [
            (Part::Start, whole.with_max_x(whole.left() + END), "Start of step"),
            (Part::End, whole.with_min_x(whole.right() - END), "End of step"),
        ];
        for (part, grip, what) in ends {
            // A short bar is only moved; its length is typed.
            if whole.width() > 4.0 * END && track.contains(grip.center()) {
                let end = hold(ui, grip, d, scale, (item, part, was), &format!("{what} {name}"), asks);
                hot |= end.hovered() || end.dragged();
                end.on_hover_cursor(CursorIcon::ResizeHorizontal);
            }
        }
        let block = block(held_at(d, item, was));
        let chosen = d.selected == Some(item);
        let painter = ui.painter().with_clip_rect(track.intersect(ui.clip_rect()));
        let (fill, edge) = match (chosen, hot) {
            (true, _) => (theme::selection_bg(), theme::accent()),
            (false, true) => (theme::hover(), theme::accent()),
            (false, false) => (theme::accent_soft(), theme::line_strong()),
        };
        let corners = CornerRadius::same(4);
        painter.rect(block, corners, fill, Stroke::new(1.0, edge), StrokeKind::Inside);
        let ink = if here { theme::ink() } else { theme::muted() };
        let galley = line(ui, &name, theme::font(theme::text::SMALL), ink, block.width() - 12.0);
        if block.width() > 26.0 {
            painter.galley(pos2(block.left() + 7.0, block.center().y - galley.size().y / 2.0), galley, ink);
        }
        menu::context(&body, &name, |ui| {
            if Row::new(Icon::Play, "Go to its start").lead().show(ui) {
                asks.push(Ask::Seek(span.start));
            }
            menu::line(ui);
            if Row::new(Icon::Trash, "Take it off the timeline").danger(true).show(ui) {
                asks.push(Ask::Delete(Some(item)));
            }
        });
        if !body.dragged() {
            body.on_hover_text(said);
        }
    }
}

/// The clashes, each by when it is and its two parts. `behind` says when they are of an older
/// motion; what its button asks for is returned.
fn clashes(
    ui: &mut Ui,
    rect: Rect,
    s: &AssemblySession,
    d: &Draft,
    looking: Option<f64>,
    behind: Option<&crate::behind::banner::Notice>,
    asks: &mut Vec<Ask>,
) -> Option<crate::state::AppAction> {
    let mut update = None;
    let timeline = s.doc.timeline();
    let head = Rect::from_min_size(rect.min, vec2(rect.width(), RULER + 2.0)).shrink2(vec2(10.0, 0.0));
    ui.painter().text(
        head.left_center(),
        Align2::LEFT_CENTER,
        "Clashes",
        theme::font_semibold(theme::text::LABEL),
        theme::ink(),
    );
    let mut tools = area(ui, "motion_clash_tools", head, egui::Layout::right_to_left(egui::Align::Center));
    let share = looking.map(|time| 100.0 * (time / motion_end(timeline).max(1e-9)).min(1.0));
    if let Some(share) = share {
        let cancel = tools.small_button("Cancel");
        named(&cancel, WidgetType::Button, "Stop looking for clashes");
        if cancel.clicked() {
            asks.push(Ask::StopClashes);
        }
        tools
            .label(egui::RichText::new(format!("Looking, {share:.0}%")).size(theme::text::LABEL).color(theme::muted()));
    } else if !timeline.motion_keys().is_empty() {
        let find = tools.small_button("Find clashes");
        named(&find, WidgetType::Button, "Find clashes");
        if find.clicked() {
            asks.push(Ask::FindClashes);
        }
    }
    let body = Rect::from_min_max(pos2(rect.left() + 1.0, head.bottom()), rect.max);
    let mut body = area(ui, "motion_clashes", body, egui::Layout::top_down(egui::Align::Min));
    egui::ScrollArea::vertical().id_salt("motion_clash_scroll").auto_shrink([false, false]).show(&mut body, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let say = |ui: &mut Ui, text: String, ink: Color32| {
            egui::Frame::new().inner_margin(egui::Margin::symmetric(10, 3)).show(ui, |ui| {
                ui.label(egui::RichText::new(text).size(theme::text::LABEL).color(ink));
            });
        };
        let Some(found) = &d.clashes else {
            if share.is_none() {
                let text = if timeline.motion_keys().is_empty() {
                    "Drive a mate, then find where its parts clash."
                } else {
                    "Lists the parts that go into each other, and when."
                };
                say(ui, text.into(), theme::muted());
            }
            return;
        };
        egui::Frame::new().inner_margin(egui::Margin { left: 6, right: 6, top: 2, bottom: 0 }).show(ui, |ui| {
            update = crate::behind::banner::inline(ui, behind);
        });
        let all = &found.clashes;
        let said = crate::interference::verdict::of_motion(all);
        if all.clashes.is_empty() || !all.skipped.is_empty() {
            say(ui, format!("{}.", said.text), said.colour());
        }
        for (i, clash) in all.clashes.iter().enumerate() {
            let when = format!("{} to {}", seconds(clash.first).trim_end_matches(" s"), seconds(clash.last));
            let who = format!("{} and {}", clash.a_label, clash.b_label);
            if clash_row(ui, &when, &who, d.lit.contains_key(&i)).clicked() {
                asks.push(Ask::ShowClash(i));
            }
        }
        if all.stops.is_some() {
            say(ui, format!("Looked up to {}, where the motion stops.", seconds(all.until)), theme::muted());
        }
        if !all.skipped.is_empty() {
            let names: Vec<&str> = all.skipped.iter().map(|part| part.label.as_str()).collect();
            say(ui, format!("Left out, as they have no solid shape: {}", names.join(", ")), theme::warn());
        }
        say(ui, crate::interference::motion::limit(), theme::muted());
    });
    update
}

fn clash_row(ui: &mut Ui, when: &str, who: &str, lit: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::click());
    named(&response, WidgetType::Button, &format!("Clash {when}: {who}"));
    let fill = match (lit, response.hovered() || response.has_focus()) {
        (true, _) => theme::error_soft(),
        (false, true) => theme::hover(),
        (false, false) => Color32::TRANSPARENT,
    };
    ui.painter().rect_filled(rect, CornerRadius::ZERO, fill);
    ui.painter().circle_filled(Pos2::new(rect.left() + 14.0, rect.top() + 11.0), 3.5, theme::danger());
    let room = rect.width() - 34.0;
    for (text, y, font, ink) in [
        (when, 4.0, theme::font_semibold(theme::text::LABEL), theme::ink()),
        (who, 19.0, theme::font(theme::text::SMALL), theme::muted()),
    ] {
        let galley = line(ui, text, font, ink, room);
        ui.painter().galley(pos2(rect.left() + 24.0, rect.top() + y), galley, ink);
    }
    response.on_hover_text(who)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_read_and_snap_as_people_write_them() {
        let said = [1.676, 0.1 + 0.2, 7.0, 60.0, 125.5].map(seconds);
        assert_eq!(said, ["1.676 s", "0.3 s", "7 s", "1 min", "2 min 5.5 s"]);
        let scale = Scale { left: 100.0, width: 700.0, from: 0.0, span: 7.0 };
        assert_eq!(scale.ticks(), (1.0, 0.1));
        assert_eq!([scale.snapped(0.3049), scale.snapped(-1.0), scale.snapped(1e9)], [0.3, 0.0, LONGEST]);
        assert!((scale.time(scale.x(4.2)) - 4.2).abs() < 1e-5);
        assert_eq!([12.0, 1.5, 84.8528, -0.25].map(decimals), [0, 1, 3, 2]);
    }
}

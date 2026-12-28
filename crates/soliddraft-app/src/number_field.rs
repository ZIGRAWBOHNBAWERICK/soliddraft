//! The app's one number field and number slider. A form, panel or table takes a number
//! through these, never through egui's own widgets (`ci/test_number_fields.py`).
//!
//! egui shows a number rounded to the field's decimals, and on leaving the field reads that
//! text back into the value, so tabbing through 38.659808254 leaves 38.66. It also clamps
//! a value it is only shown to the field's range. Here the text a field shows is never read
//! back as input: the held value changes only when the user types, drags, steps it with the
//! arrow keys or sets it through the accessibility tree. The range bounds those edits only.
//!
//! It is also the app's one box for a typed value. A field draws its own box: the value in
//! the middle, its unit at the right and, where it has no caption beside it, its name at the
//! left. Drawn inside [`in_bar`] the same field is the number box of the tool's bar: larger,
//! with its caption inside. A value typed as text, such as a mate's "1.2 cm", takes the same
//! box through [`typed`].
//!
//! What is typed is read by the app's one reader, [`soliddraft_model::typed_number`]: numbers,
//! units and sums. Text it cannot read, or a number out of the field's range, counts for
//! nothing: the field holds the value it had, and says under the box what to type.

use std::cell::{Cell, RefCell};
use std::ops::RangeInclusive;
use std::rc::Rc;

use egui::emath::Numeric;
use egui::{
    Align2, Color32, CornerRadius, DragValue, Event, FontId, Key, Rect, Response, Sense, Slider, SliderClamping,
    Stroke, TextStyle, Ui, Widget, pos2, vec2,
};

use crate::theme::{self, text};
use soliddraft_model::params::Unit;
use soliddraft_model::typed_number;

/// The height of a field in a form, panel or table.
pub(crate) const HEIGHT: f32 = 24.0;
/// The least room for the digits of a field that is given no width of its own.
const DIGITS: f32 = 40.0;
/// The size of the number box in a tool's bar.
pub(crate) const BAR_BOX: egui::Vec2 = vec2(208.0, 30.0);

/// What is typed in a field just now.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Typing {
    Number(f64),
    /// Text that is no number the field takes, and why.
    Unread(String),
    /// Escape gave it up.
    GivenUp,
}

/// Where a field says what is typed in it. Empty after a frame that typed nothing.
pub(crate) type Heard = Rc<RefCell<Option<Typing>>>;

/// A number the user drags or types. See the module's text for when it changes.
#[must_use = "add it with `ui.add`"]
pub struct NumberField<'a> {
    value: DragValue<'a>,
    caption: String,
    unit: String,
    /// A unit that is shown and not part of the value a screen reader hears.
    shown_unit: String,
    /// What the field holds, which the number box and the panel's field for it agree on.
    same: egui::Id,
    whole: bool,
    range: (f64, f64),
    held: Held<'a>,
    heard: Option<Heard>,
}

/// Reads and sets a field's value. Text that is no number puts back the value from before it.
#[derive(Clone)]
struct Held<'a> {
    get_set: Rc<RefCell<dyn FnMut(Option<f64>) -> f64 + 'a>>,
    back: Rc<Cell<Option<f64>>>,
    /// The values the user can give the field.
    bounds: Rc<Cell<(f64, f64)>>,
}

impl Held<'_> {
    fn call(&self, new: Option<f64>) -> f64 {
        let back = self.back.take();
        let mut get_set = self.get_set.borrow_mut();
        let Some(new) = new else { return get_set(back) };
        // The widget's own arrow keys step past the ends of the range.
        let (lowest, highest) = self.bounds.get();
        let old = get_set(None);
        get_set(Some(if (lowest..=highest).contains(&old) { new.clamp(lowest, highest) } else { new }))
    }
}

/// What a value is called that stays in one place: where it is held.
pub(crate) fn same<T>(value: &T) -> egui::Id {
    egui::Id::new(("held", std::ptr::from_ref(value).addr()))
}

impl<'a> NumberField<'a> {
    /// A field for `value`.
    pub fn new<Num: Numeric>(value: &'a mut Num) -> Self {
        let same = same(value);
        let field = Self::over(same, move |new: Option<f64>| {
            if let Some(new) = new {
                *value = Num::from_f64(new);
            }
            value.to_f64()
        });
        if Num::INTEGRAL {
            NumberField { whole: true, ..field }.max_decimals(0).range(Num::MIN..=Num::MAX).speed(0.25)
        } else {
            field
        }
    }

    /// A field for a value that `get_set` works out: it sets the value it is given and answers
    /// the value there is.
    pub(crate) fn over(same: egui::Id, get_set: impl FnMut(Option<f64>) -> f64 + 'a) -> Self {
        let held = Held {
            get_set: Rc::new(RefCell::new(get_set)),
            back: Rc::default(),
            bounds: Rc::new(Cell::new((f64::NEG_INFINITY, f64::INFINITY))),
        };
        let inner = held.clone();
        NumberField {
            value: DragValue::from_get_set(move |new| inner.call(new)),
            caption: String::new(),
            unit: String::new(),
            shown_unit: String::new(),
            same,
            whole: false,
            range: (f64::NEG_INFINITY, f64::INFINITY),
            held,
            heard: None,
        }
    }

    /// Names what the field holds, where the value itself does not stay in one place.
    pub(crate) fn holds(self, what: &str) -> Self {
        NumberField { same: egui::Id::new(("held", what)), ..self }
    }

    fn with(self, change: impl FnOnce(DragValue<'a>) -> DragValue<'a>) -> Self {
        NumberField { value: change(self.value), ..self }
    }

    /// How much a drag of one point changes the value.
    pub fn speed(self, speed: f64) -> Self {
        self.with(|value| value.speed(speed))
    }

    /// The values the user can give the field. A held value outside it stays as it is.
    pub fn range<Num: Numeric>(self, range: RangeInclusive<Num>) -> Self {
        let bounds = (range.start().to_f64(), range.end().to_f64());
        self.held.bounds.set(bounds);
        NumberField { range: bounds, ..self.with(|value| value.range(range)) }
    }

    /// The value's name, inside the box before the number.
    pub fn prefix(self, prefix: impl Into<String>) -> Self {
        NumberField { caption: prefix.into(), ..self }
    }

    /// The value's unit, inside the box after the number.
    pub fn suffix(self, suffix: impl Into<String>) -> Self {
        NumberField { unit: suffix.into(), ..self }
    }

    /// The unit of a form's field, whose accessible value stays the bare number.
    pub(crate) fn unit(self, unit: &str) -> Self {
        NumberField { shown_unit: unit.to_owned(), ..self }
    }

    /// The most decimals shown.
    pub fn max_decimals(self, decimals: usize) -> Self {
        self.with(|value| value.max_decimals(decimals))
    }

    /// Exactly this many decimals shown.
    pub fn fixed_decimals(self, decimals: usize) -> Self {
        self.with(|value| value.fixed_decimals(decimals))
    }

    /// Whether a typed value counts at each key, or only when the typing ends.
    pub fn update_while_editing(self, update: bool) -> Self {
        self.with(|value| value.update_while_editing(update))
    }

    /// Tells `heard` at each key what is typed, for a form that has to take the number before the
    /// field lets go of it.
    pub(crate) fn hears(self, heard: &Heard) -> Self {
        NumberField { heard: Some(Rc::clone(heard)), ..self.update_while_editing(true) }
    }
}

impl Widget for NumberField<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        let Self { value, caption, unit, shown_unit, same, whole, range, held, heard } = self;
        // An arrow key steps a whole number by one. A drag goes slower, or it would race.
        let value = if whole && !ui.input(|i| i.pointer.any_down()) { value.speed(1.0) } else { value };
        let shown_as = if unit.is_empty() { shown_unit.trim() } else { unit.trim() };
        let kind = match shown_as {
            "mm" => Unit::Length,
            "°" | "deg" | "degrees" => Unit::Angle,
            _ if whole => Unit::Count,
            _ => Unit::Number,
        };
        // A field with no width of its own is as wide as the number it showed last, and keeps
        // that width while it is typed in.
        let key = ui.next_auto_id().with("digits");
        let digits = ui.data(|d| d.get_temp(key)).unwrap_or(DIGITS);
        let mut wide = digits;
        let response = boxed(ui, caption.trim(), shown_as, digits, false, |ui| {
            keeping(ui, same, Reader { kind, range }, &held, |ui, typed| {
                let response = ui.add(
                    value
                        .clamp_existing_to_range(false)
                        .custom_formatter(typed.formatter())
                        .custom_parser(typed.parser(heard.clone())),
                );
                if let Some(heard) = &heard
                    && (response.has_focus() || response.lost_focus())
                    && escaped(ui.ctx())
                {
                    heard.replace(Some(Typing::GivenUp));
                }
                // A screen reader hears the name and the unit that the box shows.
                if !response.has_focus() {
                    ui.ctx().accesskit_node_builder(response.id, |node| {
                        node.set_value(format!("{caption}{}{unit}", typed.shown.borrow()));
                    });
                    let font = theme::font_medium(text::BODY);
                    let shown = ui.painter().layout_no_wrap(typed.shown.borrow().clone(), font, Color32::PLACEHOLDER);
                    wide = ((shown.size().x + 6.0) / 8.0).ceil() * 8.0;
                }
                response
            })
        });
        ui.data_mut(|d| d.insert_temp(key, wide.max(DIGITS)));
        response
    }
}

/// A box for a value typed as text, such as one with its own unit. The first frame of `focus`
/// gives it the keyboard. Taking the keyboard selects the old value, so typing replaces it.
/// `same` is what the box holds, as [`same`] has it. `read` answers why a text is not taken.
pub(crate) fn typed(
    ui: &mut Ui,
    id: Option<egui::Id>,
    same: egui::Id,
    unit: &str,
    value: &mut String,
    focus: bool,
    read: impl FnOnce(&str) -> Option<String>,
) -> Response {
    boxed(ui, "", unit, DIGITS, false, |ui| {
        let mut field = egui::TextEdit::singleline(value)
            .font(TextStyle::Button)
            .frame(egui::Frame::NONE)
            .desired_width(ui.available_width())
            .horizontal_align(egui::Align::Center)
            .vertical_align(egui::Align::Center);
        if let Some(id) = id {
            field = field.id(id);
        }
        let shown = field.show(ui);
        let response = shown.response.response;
        crate::form_keys::value(&response, bar(ui).is_some(), same);
        if focus {
            response.request_focus();
        }
        let at = response.has_focus() || response.lost_focus();
        judge(ui, &response, at.then(|| read(value)), at && typing(ui.ctx()));
        select_when_reached(ui, &response, value.chars().count(), typing(ui.ctx()));
        response
    })
}

/// What the field for `label` is called for automation and a screen reader: the number box
/// apart from the panel's field for the same value.
pub(crate) fn name(ui: &Ui, label: &str) -> String {
    bar(ui).map_or_else(|| format!("{label} value"), |bar| format!("{} number box", bar.caption))
}

/// The cell of a form's field: what is left of its row, as high as its box is here.
pub(crate) fn cell(ui: &mut Ui) -> Rect {
    let height = if bar(ui).is_some() { BAR_BOX.y } else { HEIGHT };
    ui.allocate_exact_size(vec2(ui.available_width().max(36.0), height), Sense::hover()).0
}

/// What a field drawn as the bar's number box is told by its surroundings.
#[derive(Clone)]
struct Bar {
    caption: String,
    focus: bool,
}

const IN_BAR: &str = "number box";

/// The number box that a field drawn in `ui` is, if it is one.
fn bar(ui: &Ui) -> Option<Bar> {
    ui.stack().iter().find_map(|stack| stack.tags().get_downcast(IN_BAR).cloned())
}

/// Draws the value of `add` as the bar's number box, in `rect`, named `caption`. The one box
/// a tool's main value is typed in: it stands right after the tool's name in every bar. With
/// `focus` the value takes the keyboard.
pub(crate) fn in_bar<R>(ui: &mut Ui, rect: Rect, caption: &str, focus: bool, add: impl FnOnce(&mut Ui) -> R) -> R {
    let told = Bar { caption: caption.to_owned(), focus };
    let builder = egui::UiBuilder::new()
        .id_salt("number box")
        .max_rect(rect)
        .layout(egui::Layout::left_to_right(egui::Align::Center))
        .ui_stack_info(egui::UiStackInfo::default().with_tag_value(IN_BAR, told));
    ui.scope_builder(builder, |ui| {
        // The focus ring's glow reaches a little past the box.
        ui.set_clip_rect(rect.expand(5.0));
        add(ui)
    })
    .inner
}

/// The app's one box round a typed value: `add` puts the value's widget in it. The outline is
/// 3 to 1 on its ground, darker under the pointer, and a ring in the accent while the value
/// has the keyboard. A value that was `refused` keeps the error's colour round it. `digits` is
/// the room for the value where the field takes no more than it needs.
pub(crate) fn boxed(
    ui: &mut Ui,
    caption: &str,
    unit: &str,
    digits: f32,
    refused: bool,
    add: impl FnOnce(&mut Ui) -> Response,
) -> Response {
    let bar = bar(ui);
    let caption = bar.as_ref().map_or(caption, |bar| bar.caption.as_str());
    let (radius, value_font, unit_font, edge) = match &bar {
        Some(_) => (theme::radii().tool, theme::font_semibold(text::HEADING), theme::font(text::LABEL), 10.0),
        None => (theme::radii().field, theme::font_medium(text::BODY), theme::font(text::SMALL), 7.0),
    };
    let caption_font = theme::font(text::SMALL);
    let width = |words: &str, font: &FontId| {
        if words.is_empty() {
            return 0.0;
        }
        ui.painter().layout_no_wrap(words.to_owned(), font.clone(), Color32::PLACEHOLDER).size().x.ceil() + 4.0
    };
    let (before, after) = (width(caption, &caption_font), width(unit, &unit_font));
    let layout = ui.layout();
    let filled = layout.main_justify || layout.cross_justify || bar.is_some();
    let room = ui.available_size();
    let size = if filled {
        vec2(room.x, room.y.clamp(20.0, if bar.is_some() { BAR_BOX.y } else { HEIGHT + 2.0 }))
    } else {
        // A tight row takes room from wide digits, never the number itself.
        let around = before + after + 2.0 * edge;
        vec2((around + digits).min(room.x.max(around + digits.min(DIGITS))), HEIGHT)
    };
    let (cell, _) = ui.allocate_exact_size(size, Sense::hover());
    // The number stands in the middle of the box when its name and unit leave the room.
    let (left, right) = (edge + before, edge + after);
    let even = left.max(right);
    let (left, right) = if cell.width() - 2.0 * even >= digits.max(56.0) { (even, even) } else { (left, right) };
    let inner = Rect::from_min_max(cell.min + vec2(left - 4.0, 1.0), cell.max - vec2(right - 4.0, 1.0));
    let glow = ui.painter().add(egui::Shape::Noop);
    let frame = ui.painter().add(egui::Shape::Noop);
    let builder =
        egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::centered_and_justified(egui::Direction::TopDown));
    // A child of its own: the row goes on after the cell, not after the value in it.
    let mut inside = ui.new_child(builder);
    let style = inside.style_mut();
    for look in
        [&mut style.visuals.widgets.inactive, &mut style.visuals.widgets.hovered, &mut style.visuals.widgets.active]
    {
        look.bg_fill = Color32::TRANSPARENT;
        look.weak_bg_fill = Color32::TRANSPARENT;
        look.bg_stroke = Stroke::NONE;
        look.expansion = 0.0;
        look.fg_stroke.color = theme::ink();
    }
    style.visuals.text_edit_bg_color = Some(Color32::TRANSPARENT);
    // The box draws the ring. This stroke's colour is also the selected digits', so it
    // keeps one: without it they vanish while they are selected.
    style.visuals.selection.stroke = Stroke::new(0.0, theme::selection_ink());
    style.text_styles.insert(TextStyle::Button, value_font);
    style.drag_value_text_style = TextStyle::Button;
    style.spacing.interact_size = inner.size();
    style.spacing.button_padding = vec2(4.0, 1.0);
    let response = add(&mut inside);
    if bar.as_ref().is_some_and(|bar| bar.focus) && ui.is_enabled() {
        response.request_focus();
    }
    let painter = ui.painter();
    let outline = if response.has_focus() {
        painter.set(glow, theme::focus_glow(cell, radius));
        Stroke::new(theme::FOCUS_RING, theme::accent())
    } else if refused {
        Stroke::new(1.0, theme::error())
    } else if response.hovered() {
        Stroke::new(1.0, theme::muted())
    } else {
        Stroke::new(1.0, theme::field_line())
    };
    painter.set(
        frame,
        egui::epaint::RectShape::new(
            cell,
            CornerRadius::same(radius),
            theme::field_bg(),
            outline,
            egui::StrokeKind::Inside,
        ),
    );
    let label = |at, align, words: &str, font| {
        if !words.is_empty() {
            painter.text(at, align, words, font, theme::muted());
        }
    };
    label(pos2(cell.left() + edge, cell.center().y), Align2::LEFT_CENTER, caption, caption_font);
    label(pos2(cell.right() - edge, cell.center().y), Align2::RIGHT_CENTER, unit, unit_font);
    response
}

/// A slider with its number. The number is kept as a [`NumberField`] keeps it.
#[must_use = "add it with `ui.add`"]
pub struct NumberSlider<'a>(Slider<'a>);

impl<'a> NumberSlider<'a> {
    /// A slider for `value` over `range`.
    pub fn new<Num: Numeric>(value: &'a mut Num, range: RangeInclusive<Num>) -> Self {
        NumberSlider(Slider::new(value, range))
    }

    /// A caption after the number.
    pub fn text(self, text: &str) -> Self {
        NumberSlider(self.0.text(text))
    }

    /// Text after the number.
    pub fn suffix(self, suffix: impl ToString) -> Self {
        NumberSlider(self.0.suffix(suffix))
    }

    /// Exactly this many decimals shown.
    pub fn fixed_decimals(self, decimals: usize) -> Self {
        NumberSlider(self.0.fixed_decimals(decimals))
    }

    /// The step a drag or an arrow key moves by.
    pub fn step_by(self, step: f64) -> Self {
        NumberSlider(self.0.step_by(step))
    }

    /// Whether the number is shown beside the slider.
    pub fn show_value(self, show: bool) -> Self {
        NumberSlider(self.0.show_value(show))
    }
}

impl Widget for NumberSlider<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        // The number beside the slider looks as every number field does.
        let kept = ui.style().clone();
        let style = ui.style_mut();
        for (look, outline) in [
            (&mut style.visuals.widgets.inactive, theme::field_line()),
            (&mut style.visuals.widgets.hovered, theme::muted()),
        ] {
            look.weak_bg_fill = theme::field_bg();
            look.bg_stroke = Stroke::new(1.0, outline);
            look.corner_radius = CornerRadius::same(theme::radii().field);
        }
        style.text_styles.insert(TextStyle::Button, theme::font_medium(text::BODY));
        let read = Reader { kind: Unit::Number, range: (f64::NEG_INFINITY, f64::INFINITY) };
        let bounds = Rc::new(Cell::new((f64::NEG_INFINITY, f64::INFINITY)));
        let held = Held { get_set: Rc::new(RefCell::new(|_: Option<f64>| 0.0)), back: Rc::default(), bounds };
        let id = ui.next_auto_id();
        let response = keeping(ui, id, read, &held, |ui, typed| {
            ui.add(
                self.0
                    .clamping(SliderClamping::Edits)
                    .custom_formatter(typed.formatter())
                    .custom_parser(typed.parser(None)),
            )
        });
        ui.set_style(kept);
        response
    }
}

/// The least a field takes for a size that has to be more than nothing.
pub(crate) const ABOVE_ZERO: f64 = 1e-6;

/// What a field takes.
#[derive(Clone, Copy)]
struct Reader {
    kind: Unit,
    range: (f64, f64),
}

impl Reader {
    fn read(self, text: &str) -> Result<f64, String> {
        let value = typed_number(text, self.kind)?;
        let (least, most) = self.range;
        if (least..=most).contains(&value) {
            return Ok(value);
        }
        let unit = match self.kind {
            Unit::Length => " mm",
            Unit::Angle => "°",
            Unit::Count | Unit::Number => "",
        };
        if least == ABOVE_ZERO && value < least {
            return Err(format!("Enter a value above 0{unit}"));
        }
        let said = |bound: f64| format!("{}{unit}", crate::values_tab::general(bound, 6));
        Err(match (least > -1e9, most < 1e9) {
            (true, true) => format!("Enter a value from {} to {}", said(least), said(most)),
            (true, false) => format!("Enter a value of {} or more", said(least)),
            _ => format!("Enter a value of {} or less", said(most)),
        })
    }
}

/// Tells typed text from the text a field wrote itself.
#[derive(Clone)]
struct Typed {
    ctx: egui::Context,
    id: egui::Id,
    format: egui::style::NumberFormatter,
    /// The held value as the field shows it.
    shown: Rc<RefCell<String>>,
    /// Keys that change text have reached the field since it took the keyboard.
    before: bool,
    read: Reader,
    /// The value from before the typing, and where to put it back.
    began: f64,
    back: Rc<Cell<Option<f64>>>,
    /// What reading the text came to this frame: none when it was not read, and else why it is
    /// no number, if it is none.
    said: Rc<RefCell<Option<Option<String>>>>,
}

impl Typed {
    fn formatter(&self) -> impl Fn(f64, RangeInclusive<usize>) -> String + 'static {
        let (format, shown) = (self.format.clone(), Rc::clone(&self.shown));
        move |value, decimals| {
            let text = format.format(value, decimals);
            shown.borrow_mut().clone_from(&text);
            text
        }
    }

    /// Reads `text` as a number only when the user typed it: keys reached the field, or it
    /// differs from what the field showed. `heard` is told what it came to.
    fn parser(&self, heard: Option<Heard>) -> impl Fn(&str) -> Option<f64> + 'static {
        let typed = self.clone();
        move |text| {
            if escaped(&typed.ctx) {
                return None;
            }
            let user = typed.before
                || (typed.ctx.memory(|m| m.has_focus(typed.id)) && typing(&typed.ctx))
                || text != typed.shown.borrow().as_str();
            if !user {
                return None;
            }
            let read = typed.read.read(text);
            *typed.said.borrow_mut() = Some(read.as_ref().err().cloned());
            if read.is_err() {
                typed.back.set(Some(typed.began));
            }
            if let Some(heard) = &heard {
                heard.replace(Some(read.clone().map_or_else(Typing::Unread, Typing::Number)));
            }
            read.ok()
        }
    }
}

/// What a field remembers of the typing in it.
#[derive(Clone, Copy, Default)]
struct Kept {
    /// Keys have changed its text since it took the keyboard.
    begun: bool,
    began: f64,
}

/// Adds a number widget that reads only typed text back into its value.
fn keeping(
    ui: &mut Ui,
    same: egui::Id,
    read: Reader,
    held: &Held<'_>,
    add: impl FnOnce(&mut Ui, &Typed) -> Response,
) -> Response {
    // The widget takes the same id from `ui`.
    let id = ui.next_auto_id();
    let key = id.with("typed");
    let mut kept: Kept = ui.data(|d| d.get_temp(key)).unwrap_or_default();
    if !ui.memory(|m| m.has_focus(id)) && !kept.begun {
        kept.began = held.call(None);
    }
    let typed = Typed {
        ctx: ui.ctx().clone(),
        id,
        format: ui.style().number_formatter.clone(),
        shown: Rc::default(),
        before: kept.begun,
        read,
        began: kept.began,
        back: Rc::clone(&held.back),
        said: Rc::default(),
    };
    let response = add(ui, &typed);
    let in_bar = bar(ui).is_some();
    crate::form_keys::value(&response, in_bar, same);
    if in_bar {
        crate::form_keys::digits(ui.ctx(), response.id);
    }
    let now = (response.has_focus() || response.lost_focus()) && typing(ui.ctx());
    let said = typed.said.borrow_mut().take();
    judge(ui, &response, said, now);
    kept.begun = (now && !response.lost_focus()) || (kept.begun && !response.gained_focus() && !response.lost_focus());
    ui.data_mut(|d| d.insert_temp(key, kept));
    select_when_reached(ui, &response, typed.shown.borrow().chars().count(), now);
    response
}

/// Whether Escape went down this frame. It ends the typing without a number. The Escape command
/// takes the key from the frame's events before a field shows, so the raw ones are read.
fn escaped(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.raw.events.iter().any(|e| matches!(e, Event::Key { key: Key::Escape, pressed: true, .. })))
}

/// Why a field's text is not taken, and whether it is said: the user tried to go on from it.
#[derive(Clone, Default)]
struct Unread {
    why: Option<String>,
    told: bool,
}

/// Holds the keyboard in a field whose text is not taken, and says why once the user tries to
/// go on. `read` is what reading the text came to, on a frame that read it.
fn judge(ui: &Ui, response: &Response, read: Option<Option<String>>, typed_now: bool) {
    let key = response.id.with("unread");
    let mut unread: Unread = ui.data(|d| d.get_temp(key)).unwrap_or_default();
    if response.gained_focus() {
        unread = Unread::default();
    }
    if typed_now {
        unread.told = false;
    }
    if let Some(why) = read {
        unread.why = why;
    }
    if unread.why.is_some() {
        // Enter or Tab leaves the text where it is; leaving it any other way drops it.
        let (escaped, pressed) = ui.input(|i| (i.key_pressed(Key::Escape), i.pointer.any_pressed()));
        let refused = crate::form_keys::refused(ui.ctx(), response.id);
        unread.told |= refused || (response.lost_focus() && !escaped);
        // Said once the field is left, it goes with the next click.
        unread.told &= response.has_focus() || response.lost_focus() || !pressed;
        if response.has_focus() {
            crate::form_keys::unread(ui.ctx(), response.id);
        }
    }
    if let Some(why) = unread.why.as_deref().filter(|_| unread.told) {
        refusal(ui, response, why);
    }
    ui.data_mut(|d| d.insert_temp(key, unread));
}

/// Says under a value's box why what was typed in it is not taken.
pub(crate) fn refusal(ui: &Ui, field: &Response, why: &str) {
    if !ui.clip_rect().intersects(field.rect) {
        return;
    }
    let at = field.rect.left_bottom() + vec2(0.0, 6.0);
    egui::Area::new(field.id.with("refusal")).order(egui::Order::Foreground).fixed_pos(at).show(ui.ctx(), |ui| {
        let ground = crate::look::message_ground(crate::look::Tone::Error).shadow(ui.visuals().popup_shadow);
        ground.show(ui, |ui| {
            ui.set_max_width(320.0);
            crate::look::message_words(ui, crate::look::Tone::Error, why)
        });
    });
}

/// Selects a field's whole value when the keyboard reaches it, so typing replaces it. egui does
/// this for a number reached by a click or the Tab key, not for a field the app gives the
/// keyboard to. A field that is `typed` in at once keeps what was typed.
fn select_when_reached(ui: &Ui, response: &Response, length: usize, typed: bool) {
    if !response.has_focus() {
        return;
    }
    let (key, pass) = (response.id.with("focused"), ui.ctx().cumulative_pass_nr());
    let last: Option<u64> = ui.data(|d| d.get_temp(key));
    // A pick, a drag or Tab gives a field the keyboard anew, also when it never lost it.
    let given = bar(ui).is_some_and(|bar| bar.focus) || crate::form_keys::reached(ui.ctx(), response.id);
    if !typed
        && (given || last.is_none_or(|last| last + 1 < pass))
        && let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), response.id)
    {
        let all = egui::text::CCursor::new(length);
        state.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::default(), all)));
        state.store(ui.ctx(), response.id);
    }
    ui.data_mut(|d| d.insert_temp(key, pass));
}

/// Whether this frame's input changes the text of a focused field.
fn typing(ctx: &egui::Context) -> bool {
    ctx.input(|i| {
        i.events.iter().any(|event| match event {
            Event::Text(text) | Event::Paste(text) => !text.is_empty(),
            Event::Ime(egui::ImeEvent::Commit(text)) => !text.is_empty(),
            Event::Cut => true,
            Event::Key { key: Key::Backspace | Key::Delete, pressed: true, .. } => true,
            _ => false,
        })
    })
}

//! The app's one number field and number slider. A form, panel or table takes a number
//! through these, never through egui's own widgets (`ci/test_number_fields.py`).
//!
//! egui shows a number rounded to the field's decimals, and on leaving the field reads that
//! text back into the value, so tabbing through 38.659808254 leaves 38.66. It also clamps
//! a value it is only shown to the field's range. Here the text a field shows is never read
//! back as input: the held value changes only when the user types, drags, steps it with the
//! arrow keys or sets it through the accessibility tree. The range bounds those edits only.

use std::cell::RefCell;
use std::ops::RangeInclusive;
use std::rc::Rc;

use egui::emath::Numeric;
use egui::{DragValue, Event, IntoAtoms, Key, Response, Slider, SliderClamping, Ui, Widget};

/// A number the user drags or types. See the module's text for when it changes.
#[must_use = "add it with `ui.add`"]
pub struct NumberField<'a>(DragValue<'a>);

impl<'a> NumberField<'a> {
    /// A field for `value`.
    pub fn new<Num: Numeric>(value: &'a mut Num) -> Self {
        NumberField(DragValue::new(value))
    }

    /// How much a drag of one point changes the value.
    pub fn speed(self, speed: f64) -> Self {
        NumberField(self.0.speed(speed))
    }

    /// The values the user can give the field. A held value outside it stays as it is.
    pub fn range<Num: Numeric>(self, range: RangeInclusive<Num>) -> Self {
        NumberField(self.0.range(range))
    }

    /// Text before the number.
    pub fn prefix(self, prefix: impl IntoAtoms<'a>) -> Self {
        NumberField(self.0.prefix(prefix))
    }

    /// Text after the number.
    pub fn suffix(self, suffix: impl IntoAtoms<'a>) -> Self {
        NumberField(self.0.suffix(suffix))
    }

    /// The most decimals shown.
    pub fn max_decimals(self, decimals: usize) -> Self {
        NumberField(self.0.max_decimals(decimals))
    }

    /// Exactly this many decimals shown.
    pub fn fixed_decimals(self, decimals: usize) -> Self {
        NumberField(self.0.fixed_decimals(decimals))
    }

    /// Whether a typed value counts at each key, or only when the typing ends.
    pub fn update_while_editing(self, update: bool) -> Self {
        NumberField(self.0.update_while_editing(update))
    }
}

impl Widget for NumberField<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        keeping(ui, |ui, typed| {
            ui.add(
                self.0.clamp_existing_to_range(false).custom_formatter(typed.formatter()).custom_parser(typed.parser()),
            )
        })
    }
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
        keeping(ui, |ui, typed| {
            ui.add(
                self.0
                    .clamping(SliderClamping::Edits)
                    .custom_formatter(typed.formatter())
                    .custom_parser(typed.parser()),
            )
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
    /// differs from what the field showed.
    fn parser(&self) -> impl Fn(&str) -> Option<f64> + 'static {
        let typed = self.clone();
        move |text| {
            if escaped(&typed.ctx) {
                return None;
            }
            let user = typed.before
                || (typed.ctx.memory(|m| m.has_focus(typed.id)) && typing(&typed.ctx))
                || text != typed.shown.borrow().as_str();
            user.then(|| number(text)).flatten()
        }
    }
}

/// Adds a number widget that reads only typed text back into its value.
fn keeping(ui: &mut Ui, add: impl FnOnce(&mut Ui, &Typed) -> Response) -> Response {
    // The widget takes the same id from `ui`.
    let id = ui.next_auto_id();
    let key = id.with("typed");
    let typed = Typed {
        ctx: ui.ctx().clone(),
        id,
        format: ui.style().number_formatter.clone(),
        shown: Rc::default(),
        before: ui.data(|d| d.get_temp(key)).unwrap_or(false),
    };
    let response = add(ui, &typed);
    crate::form_keys::value(&response);
    let now = (response.has_focus() || response.lost_focus()) && typing(ui.ctx());
    let kept = now || (typed.before && !response.gained_focus());
    ui.data_mut(|d| d.insert_temp(key, kept));
    if response.has_focus() {
        let (key, pass) = (id.with("focused"), ui.ctx().cumulative_pass_nr());
        let last: Option<u64> = ui.data(|d| d.get_temp(key));
        // Typing replaces the number, however the field came by the keyboard. egui does this for a
        // click and the Tab key, not for a field the app gives it to.
        if !now
            && last.is_none_or(|last| last + 1 < pass)
            && let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), id)
        {
            let all = egui::text::CCursor::new(typed.shown.borrow().chars().count());
            state.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::default(), all)));
            state.store(ui.ctx(), id);
        }
        ui.data_mut(|d| d.insert_temp(key, pass));
    }
    response
}

/// Whether Escape went down this frame. It ends the typing without a number. The Escape command
/// takes the key from the frame's events before a field shows, so the raw ones are read.
fn escaped(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.raw.events.iter().any(|e| matches!(e, Event::Key { key: Key::Escape, pressed: true, .. })))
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

/// A typed number, read as egui reads one: spaces do not count and a minus sign may be the
/// typographic one.
fn number(text: &str) -> Option<f64> {
    let text: String =
        text.chars().filter(|c| !c.is_whitespace()).map(|c| if c == '\u{2212}' { '-' } else { c }).collect();
    text.parse().ok()
}

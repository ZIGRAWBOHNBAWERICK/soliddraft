//! The looks every form, panel and window shares, beside the number box
//! ([`crate::number_field`]): the tick box, the choice button, the text box, what a form says
//! and what a check found, and the dimmed page behind a window that must be answered.
//!
//! `ci/test_look.py` keeps the app on these: a tick box, a coloured sentence or a text size
//! written anywhere else fails it.

use egui::{Color32, Rect, Response, RichText, Sense, Stroke, Ui, Widget, vec2};

use crate::icons::{self, Icon};
use crate::theme;

/// Draws `widget`, a box that is typed in, ticked or chosen, with an outline that is 3 to 1
/// on its ground. A button keeps the quiet outline of the frame.
pub(crate) fn outlined(widget: impl Widget) -> impl Widget {
    move |ui: &mut Ui| {
        let kept = ui.visuals().widgets.clone();
        let looks = &mut ui.visuals_mut().widgets;
        looks.inactive.bg_stroke = Stroke::new(1.0, theme::field_line());
        looks.inactive.bg_fill = theme::field_bg();
        looks.hovered.bg_stroke = Stroke::new(1.0, theme::muted());
        let response = ui.add(widget);
        ui.visuals_mut().widgets = kept;
        response
    }
}

/// How far something is: a bar on a track that shows how long the whole of it is. The ground of a
/// box that is typed in, which is what the widget has for a track, does not show on a panel.
pub(crate) fn progress(ui: &mut Ui, bar: egui::ProgressBar) -> Response {
    let kept = std::mem::replace(&mut ui.visuals_mut().extreme_bg_color, theme::line());
    let response = ui.add(bar.fill(theme::accent()));
    ui.visuals_mut().extreme_bg_color = kept;
    response
}

/// The app's one tick box. Space ticks the box that has the keyboard.
pub(crate) fn tick<'a>(ui: &mut Ui, on: &'a mut bool, words: impl egui::IntoAtoms<'a>) -> Response {
    ui.add(tick_box(on, words))
}

/// [`tick`] as a widget, to add disabled or in a place of its own.
pub(crate) fn tick_box<'a>(on: &'a mut bool, words: impl egui::IntoAtoms<'a>) -> impl Widget {
    outlined(egui::Checkbox::new(on, words))
}

/// One of a few choices, as a round button with its words.
pub(crate) fn choice<'a, T: PartialEq>(
    ui: &mut Ui,
    held: &mut T,
    value: T,
    words: impl egui::IntoAtoms<'a>,
) -> Response {
    let mut response = one_of(ui, *held == value, words);
    if response.clicked() && *held != value {
        *held = value;
        response.mark_changed();
    }
    response
}

/// The round button of a choice that is held elsewhere.
pub(crate) fn one_of<'a>(ui: &mut Ui, chosen: bool, words: impl egui::IntoAtoms<'a>) -> Response {
    ui.add(choice_box(chosen, words))
}

/// [`one_of`] as a widget, to add disabled.
pub(crate) fn choice_box<'a>(chosen: bool, words: impl egui::IntoAtoms<'a>) -> impl Widget {
    outlined(egui::RadioButton::new(chosen, words))
}

/// What a message is about, which its mark and its ground show. The words stay in ink.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tone {
    /// Done, with nothing else on the screen to show it.
    Done,
    Warning,
    Error,
}

impl Tone {
    fn mark(self) -> Color32 {
        match self {
            Tone::Done => theme::ok(),
            Tone::Warning => theme::warn(),
            Tone::Error => theme::error(),
        }
    }

    fn ground(self) -> Color32 {
        match self {
            Tone::Done => theme::ok_soft(),
            Tone::Warning => theme::warn_soft(),
            Tone::Error => theme::error_soft(),
        }
    }
}

/// The ground a message stands on.
pub(crate) fn message_ground(tone: Tone) -> egui::Frame {
    egui::Frame::new().fill(tone.ground()).corner_radius(theme::RADIUS).inner_margin(8)
}

fn said_id() -> egui::Id {
    egui::Id::new("messages said")
}

/// Whether a message box drawn in this frame or the last one says `words`.
pub(crate) fn was_said(ctx: &egui::Context, words: &str) -> bool {
    let pass = ctx.cumulative_pass_nr();
    let said = ctx.data(|data| data.get_temp::<Vec<(u64, String)>>(said_id()));
    said.is_some_and(|said| said.iter().any(|(at, said)| at + 1 >= pass && said == words))
}

/// A message's mark and words, on a ground that is already drawn.
pub(crate) fn message_words(ui: &mut Ui, tone: Tone, words: impl Into<String>) -> Response {
    let words: String = words.into();
    let pass = ui.ctx().cumulative_pass_nr();
    ui.ctx().data_mut(|data| {
        let said = data.get_temp_mut_or_default::<Vec<(u64, String)>>(said_id());
        said.retain(|(at, _)| at + 1 >= pass);
        said.push((pass, words.clone()));
    });
    let words = RichText::new(words).color(theme::ink());
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let (mark, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
        let icon = if tone == Tone::Done { Icon::Check } else { Icon::Warning };
        icons::paint(ui.painter(), icon, mark, tone.mark());
        ui.add(egui::Label::new(words).wrap())
    })
    .inner
}

/// The app's one message: a soft ground, a mark, and the words in ink.
pub(crate) fn message(ui: &mut Ui, tone: Tone, words: impl Into<String>) -> Response {
    message_ground(tone).show(ui, |ui| message_words(ui, tone, words)).inner
}

/// [`message`] for something that went wrong.
pub(crate) fn error(ui: &mut Ui, words: impl Into<String>) -> Response {
    message(ui, Tone::Error, words)
}

/// [`message`] for something to know before going on.
pub(crate) fn warning(ui: &mut Ui, words: impl Into<String>) -> Response {
    message(ui, Tone::Warning, words)
}

/// One thing a check found, or a named colour: a dot in `tint`, then the words in ink, so a
/// list of them reads as a list.
pub(crate) fn result(ui: &mut Ui, tint: Color32, words: impl Into<String>, sense: Sense) -> Response {
    let words = RichText::new(words).color(theme::ink());
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 7.0;
        let line = ui.text_style_height(&egui::TextStyle::Body);
        let (dot, _) = ui.allocate_exact_size(vec2(7.0, line), Sense::hover());
        ui.painter().circle_filled(dot.center(), 3.5, tint);
        ui.add(egui::Label::new(words).wrap().sense(sense))
    })
    .inner
}

/// A heading that folds what is under it, with the chevron and the weight of the tree's.
pub(crate) fn fold(title: impl Into<String>) -> egui::CollapsingHeader {
    let title = title.into();
    // egui names a heading by its text; the widget's id stays that of the words.
    let words = RichText::new(&title).font(theme::font_medium(theme::text::LABEL)).color(theme::ink());
    egui::CollapsingHeader::new(words).id_salt(title).icon(|ui, openness, response| {
        let chevron = if openness > 0.5 { Icon::ChevronDown } else { Icon::ChevronRight };
        let at = Rect::from_center_size(response.rect.center(), vec2(12.0, 12.0));
        icons::paint(ui.painter(), chevron, at, theme::muted());
    })
}

/// Dims the page behind a window that asks for an answer before the work goes on. A window
/// used beside the model leaves the page as it is.
pub(crate) fn dim_page(ctx: &egui::Context) {
    // Two such windows dim the page once.
    let (key, pass) = (egui::Id::new("dimmed page"), ctx.cumulative_pass_nr());
    if ctx.data(|d| d.get_temp::<u64>(key)) == Some(pass) {
        return;
    }
    ctx.data_mut(|d| d.insert_temp(key, pass));
    // Windows are shown after the panels, so this lies over all of the page and under them.
    let page: Rect = ctx.content_rect();
    ctx.layer_painter(egui::LayerId::background()).rect_filled(page, 0, Color32::from_black_alpha(96));
}

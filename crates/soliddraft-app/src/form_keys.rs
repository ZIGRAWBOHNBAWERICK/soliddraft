//! The keys of an open form or dialog: Enter accepts it from anywhere in it, Space ticks and
//! presses, and Tab goes round the form and never out of it: from the number box to the other
//! values, then to the form's other controls, and back to the number box.
//! A form is whatever its [`form`] call draws, in view or scrolled out of it. The parts of the
//! open tool, its bar, its panel and its More sheet, are one form ([`tool`]).

use egui::output::OutputEvent;
use egui::{Context, FocusDirection, Id, IdMap, IdSet, Key, Modifiers, Response, Ui, WidgetType};

/// A value box.
#[derive(Clone, Copy)]
struct Value {
    id: Id,
    /// What it holds. The number box and the panel's field for the same value agree on it.
    same: Id,
    in_bar: bool,
}

/// What a frame drew that the keys of the next one act on.
#[derive(Clone, Default)]
struct Drawn {
    /// The form each widget of a form was drawn in, the innermost where forms nest.
    form_of: IdMap<Id>,
    /// The outermost form each form is in.
    root_of: IdMap<Id>,
    /// What the keyboard can reach in the forms, as drawn.
    controls: Vec<Id>,
    values: Vec<Value>,
    /// Text boxes whose Enter is their own.
    own_enter: IdSet,
    /// The number box, when it takes a plain number and no words.
    digits: Option<Id>,
    /// The field with the keyboard, while its text is no number.
    unread: Option<Id>,
}

impl Drawn {
    fn root(&self, id: Id) -> Option<Id> {
        let form = self.form_of.get(&id)?;
        Some(*self.root_of.get(form).unwrap_or(form))
    }

    /// Where Tab goes from `focused`, or back from it. None outside a form.
    fn next(&self, focused: Id, back: bool) -> Option<Id> {
        let root = self.root(focused)?;
        let ours = |id: Id| self.root(id) == Some(root);
        let (bar, panel): (Vec<Value>, Vec<Value>) =
            self.values.iter().copied().filter(|value| ours(value.id)).partition(|value| value.in_bar);
        let twin = |value: &Value| bar.iter().find(|in_bar| in_bar.same == value.same);
        let mut order: Vec<Id> = bar.iter().map(|value| value.id).collect();
        order.extend(panel.iter().filter(|value| twin(value).is_none()).map(|value| value.id));
        let value = |id: Id| self.values.iter().find(|value| value.id == id);
        // The controls go on from where the first value stands in the panel, and round.
        let start = panel.first().or(bar.first()).map(|value| value.id);
        let at = start.and_then(|id| self.controls.iter().position(|control| *control == id)).unwrap_or(0);
        let controls = self.controls[at..].iter().chain(&self.controls[..at]).copied();
        order.extend(controls.filter(|id| ours(*id) && value(*id).is_none()));
        // From the panel's field for the number box's value it goes on as from the box.
        let from = value(focused).and_then(twin).map_or(focused, |twin| twin.id);
        let at = order.iter().position(|id| *id == from)?;
        let count = order.len();
        Some(order[if back { at + count - 1 } else { at + 1 } % count])
    }
}

#[derive(Clone, Default)]
struct Keys {
    /// What this frame has drawn so far, and what the last one drew.
    now: Drawn,
    last: Drawn,
    /// The forms being drawn, the outermost first.
    open: Vec<Id>,
    /// Whether the widget with the keyboard is a button that cancels.
    cancels: Option<Id>,
    /// The form Enter accepts this frame.
    accepted: Option<Id>,
    /// Where Tab went this frame, which is the same box again in a form with one.
    reached: Option<Id>,
    /// The field whose text Enter or Tab found to be no number.
    refused: Option<Id>,
    /// The last frame in which the field with the keyboard held such text.
    unread_at: Option<u64>,
}

fn keys<R>(ctx: &Context, f: impl FnOnce(&mut Keys) -> R) -> R {
    ctx.data_mut(|data| f(data.get_temp_mut_or_default(Id::new("form_keys"))))
}

/// Takes this frame's Tab and Enter for the open forms. Call before any form is drawn.
pub(crate) fn begin_frame(ctx: &Context) {
    let Some(focused) = ctx.memory(|m| m.focused()) else { return };
    let plain = |i: &egui::InputState| !i.modifiers.command && !i.modifiers.alt;
    let tab = ctx.input(|i| (plain(i) && i.key_pressed(Key::Tab)).then_some(i.modifiers.shift));
    let enter = ctx.input(|i| i.key_pressed(Key::Enter) && i.modifiers.is_none());
    if (tab.is_none() && !enter) || egui::Popup::is_any_open(ctx) {
        return;
    }
    // Text that is no number stays where it is, and says so, rather than count for part of it.
    if keys(ctx, |k| k.last.unread == Some(focused)) {
        ctx.input_mut(|i| {
            i.consume_key(Modifiers::NONE, Key::Enter);
            i.consume_key(if tab == Some(true) { Modifiers::SHIFT } else { Modifiers::NONE }, Key::Tab)
        });
        ctx.memory_mut(|m| m.move_focus(FocusDirection::None));
        keys(ctx, |k| k.refused = Some(focused));
        return;
    }
    if let Some(back) = tab {
        // Out of a form egui decides where Tab goes.
        let Some(next) = keys(ctx, |k| {
            k.reached = k.last.next(focused, back);
            k.reached
        }) else {
            return;
        };
        ctx.input_mut(|i| i.consume_key(if back { Modifiers::SHIFT } else { Modifiers::NONE }, Key::Tab));
        ctx.memory_mut(|m| {
            // egui has already set off toward the next widget; this goes to the form's.
            m.move_focus(FocusDirection::None);
            m.request_focus(next);
        });
        return;
    }
    let (form, own, value) = keys(ctx, |k| {
        let own = k.last.own_enter.contains(&focused) || k.cancels == Some(focused);
        (k.last.form_of.get(&focused).copied(), own, k.last.values.iter().any(|value| value.id == focused))
    });
    let Some(form) = form.filter(|_| !own) else { return };
    // A box still gets the key, to take its text. On anything else Space is the key that ticks
    // and presses.
    if !value && egui::text_edit::TextEditState::load(ctx, focused).is_none() {
        ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
    }
    keys(ctx, |k| k.accepted = Some(form));
}

/// Draws a form. `add` is told whether Enter accepts the form this frame, and then does what
/// the form's OK button does.
#[track_caller]
pub(crate) fn form<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui, bool) -> R) -> R {
    let id = ui.id().with(std::panic::Location::caller());
    draw(ui, id, add)
}

/// Draws a part of the open tool: its bar, its panel or a sheet of either. All of them are one
/// form, so Tab goes from the number box to the panel's values and back. Enter is told to the
/// first part that is drawn.
pub(crate) fn tool<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui, bool) -> R) -> R {
    draw(ui, tool_id(), add)
}

fn tool_id() -> Id {
    Id::new("the open tool")
}

fn draw<R>(ui: &mut Ui, id: Id, add: impl FnOnce(&mut Ui, bool) -> R) -> R {
    let layer = ui.layer_id();
    let count = |ctx: &Context| ctx.viewport(|viewport| viewport.this_pass.widgets.get_layer(layer).count());
    let before = count(ui.ctx());
    let accepted = keys(ui.ctx(), |k| {
        let root = *k.open.first().unwrap_or(&id);
        k.now.root_of.insert(id, root);
        k.open.push(id);
        k.accepted.take_if(|form| *form == id).is_some()
    });
    let out = add(ui, accepted);
    let drawn: Vec<(Id, bool)> = ui.ctx().viewport(|viewport| {
        let drawn = viewport.this_pass.widgets.get_layer(layer).skip(before);
        drawn.map(|widget| (widget.id, widget.enabled && widget.sense.is_focusable())).collect()
    });
    keys(ui.ctx(), |k| {
        k.open.pop();
        for (widget, reachable) in drawn {
            if let std::collections::hash_map::Entry::Vacant(entry) = k.now.form_of.entry(widget) {
                entry.insert(id);
                if reachable {
                    k.now.controls.push(widget);
                }
            }
        }
    });
    out
}

/// Notes a value box that holds `same`, and brings it into view when the keyboard reaches it.
pub(crate) fn value(response: &Response, in_bar: bool, same: Id) {
    if response.gained_focus() && !in_bar {
        response.scroll_to_me(None);
    }
    if response.enabled() {
        keys(&response.ctx, |k| k.now.values.push(Value { id: response.id, same, in_bar }));
    }
}

/// Notes the number box of a plain number.
pub(crate) fn digits(ctx: &Context, id: Id) {
    keys(ctx, |k| k.now.digits = Some(id));
}

/// Whether Tab came to the field this frame.
pub(crate) fn reached(ctx: &Context, id: Id) -> bool {
    keys(ctx, |k| k.reached == Some(id))
}

/// Notes that the text of the field with the keyboard is no number.
pub(crate) fn unread(ctx: &Context, id: Id) {
    let frame = ctx.cumulative_frame_nr();
    keys(ctx, |k| (k.now.unread, k.unread_at) = (Some(id), Some(frame)));
}

/// Whether the open tool has a field with the keyboard whose text is no number.
pub(crate) fn tool_unread(ctx: &Context) -> bool {
    keys(ctx, |k| {
        [&k.last, &k.now].into_iter().any(|drawn| drawn.unread.and_then(|id| drawn.root(id)) == Some(tool_id()))
    })
}

/// Whether the click being answered took the keyboard from text that is no number. A button
/// that accepts the form waits then: the value it would accept is not the one that was typed.
pub(crate) fn dropped(ctx: &Context) -> bool {
    let frame = ctx.cumulative_frame_nr();
    keys(ctx, |k| k.unread_at.is_some_and(|at| frame <= at + 2))
}

/// Whether Enter or Tab was pressed on the field while its text was no number.
pub(crate) fn refused(ctx: &Context, id: Id) -> bool {
    keys(ctx, |k| k.refused.take_if(|field| *field == id).is_some())
}

/// Whether the keyboard is in a number box that nothing was typed in yet: its whole number is
/// selected. A letter is no part of a number, so it still does what it does without the box.
pub(crate) fn untyped(ctx: &Context) -> bool {
    let Some(focused) = ctx.memory(|m| m.focused()) else { return false };
    keys(ctx, |k| k.last.digits == Some(focused))
        && egui::text_edit::TextEditState::load(ctx, focused)
            .and_then(|state| state.cursor.char_range())
            .is_some_and(|range| !range.is_empty() && range.as_sorted_char_range().start.0 == 0)
}

/// Notes a text box whose Enter is its own, such as a search box or one that takes new lines.
pub(crate) fn own_enter(response: &Response) {
    keys(&response.ctx, |k| {
        k.now.own_enter.insert(response.id);
    });
}

/// Ends a frame.
pub(crate) fn end_frame(ctx: &Context) {
    let focused = ctx.memory(|m| m.focused());
    // A widget says what it is when the keyboard reaches it.
    let reached = ctx.output(|o| {
        o.events.iter().rev().find_map(|event| match event {
            OutputEvent::FocusGained(info) => {
                Some(info.typ == WidgetType::Button && info.label.as_deref().is_some_and(|l| l.starts_with("Cancel")))
            }
            _ => None,
        })
    });
    keys(ctx, |k| {
        match reached {
            Some(cancels) => k.cancels = focused.filter(|_| cancels),
            None if k.cancels != focused => k.cancels = None,
            None => {}
        }
        (k.accepted, k.reached) = (None, None);
        k.open.clear();
        k.last = std::mem::take(&mut k.now);
    });
}

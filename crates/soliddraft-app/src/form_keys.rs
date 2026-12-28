//! The keys of an open form or dialog: Enter accepts it from any value box, text box or tick
//! box, Space ticks, and Tab goes from one value box to the next in the order they are drawn.
//! A form is whatever its [`form`] call draws, in view or scrolled out of it.

use egui::output::OutputEvent;
use egui::{Context, FocusDirection, Id, IdMap, IdSet, Key, Modifiers, Response, Ui, WidgetType};

/// What a frame drew that the keys of the next one act on.
#[derive(Clone, Default)]
struct Drawn {
    /// The form each widget of a form was drawn in, the innermost where forms nest.
    form_of: IdMap<Id>,
    values: Vec<Id>,
    /// Text boxes whose Enter is their own.
    own_enter: IdSet,
    /// The bar's number box and its place among the values, and the panel's field for the same
    /// value.
    number_box: Option<(Id, usize)>,
    twin: Option<Id>,
    /// The number box, when it takes a plain number and no words.
    digits: Option<Id>,
}

#[derive(Clone, Default)]
struct Keys {
    /// What this frame has drawn so far, and what the last one drew.
    now: Drawn,
    last: Drawn,
    /// The widget with keyboard focus, when it is a tick box.
    tick: Option<Id>,
    /// The form Enter accepts this frame.
    accepted: Option<Id>,
    /// Tab went to the panel's twin of the number box, and goes on from there.
    onward: bool,
}

fn keys<R>(ctx: &Context, f: impl FnOnce(&mut Keys) -> R) -> R {
    ctx.data_mut(|data| f(data.get_temp_mut_or_default(Id::new("form_keys"))))
}

/// Takes this frame's Tab and Enter for the open forms. Call before any form is drawn.
pub(crate) fn begin_frame(ctx: &Context) {
    tab(ctx);
    let Some(focused) = ctx.memory(|m| m.focused()) else { return };
    if !ctx.input(|i| i.key_pressed(Key::Enter) && i.modifiers.is_none()) {
        return;
    }
    let (form, value, tick) = keys(ctx, |k| {
        let form = k.last.form_of.get(&focused).filter(|_| !k.last.own_enter.contains(&focused));
        (form.copied(), k.last.values.contains(&focused), k.tick == Some(focused))
    });
    // Out of a form there is nothing to accept, and the key does what egui has it do.
    let Some(form) = form else { return };
    // Enter on a form's tick box accepts the form and leaves the box: Space ticks.
    if tick {
        ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
    }
    // A value box still gets the key, to take its value.
    if tick || value || egui::text_edit::TextEditState::load(ctx, focused).is_some() {
        keys(ctx, |k| k.accepted = Some(form));
    }
}

/// Draws a form. `add` is told whether Enter accepts the form this frame, and then does what
/// the form's OK button does.
#[track_caller]
pub(crate) fn form<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui, bool) -> R) -> R {
    let id = ui.id().with(std::panic::Location::caller());
    let layer = ui.layer_id();
    let drawn = |ctx: &Context| -> IdSet {
        ctx.viewport(|viewport| viewport.this_pass.widgets.get_layer(layer).map(|widget| widget.id).collect())
    };
    let before = drawn(ui.ctx());
    let accepted = keys(ui.ctx(), |k| k.accepted == Some(id));
    let out = add(ui, accepted);
    let after = drawn(ui.ctx());
    keys(ui.ctx(), |k| {
        for widget in after.iter().filter(|widget| !before.contains(widget)) {
            k.now.form_of.entry(*widget).or_insert(id);
        }
    });
    out
}

/// Notes a value box, and brings it into view when the keyboard reaches it. A form's number box
/// takes the place of the panel's field for the same value, so Tab goes from it to the value
/// after.
pub(crate) fn value(response: &Response, in_bar: bool) {
    if response.gained_focus() && !in_bar {
        response.scroll_to_me(None);
    }
    keys(&response.ctx, |k| {
        if in_bar {
            k.now.number_box = Some((response.id, k.now.values.len()));
        } else {
            k.now.values.push(response.id);
        }
    });
}

/// Notes the number box of a plain number.
pub(crate) fn digits(ctx: &Context, id: Id) {
    keys(ctx, |k| k.now.digits = Some(id));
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

/// Draws the panel's field for the value that the bar's number box also types.
pub(crate) fn twin<R>(ctx: &Context, add: impl FnOnce() -> R) -> R {
    let before = keys(ctx, |k| k.now.values.len());
    let drawn = add();
    keys(ctx, |k| k.now.twin = k.now.values.get(before).copied());
    drawn
}

/// Notes a text box whose Enter is its own, such as a search box or one that takes new lines.
pub(crate) fn own_enter(response: &Response) {
    keys(&response.ctx, |k| {
        k.now.own_enter.insert(response.id);
    });
}

/// Tab and Shift+Tab on a value box of a form go to the next and the last value box. Past
/// the last one, Tab goes on as egui has it, to the other controls.
fn tab(ctx: &Context) {
    if keys(ctx, |k| std::mem::take(&mut k.onward)) {
        ctx.memory_mut(|m| m.move_focus(FocusDirection::Next));
    }
    let Some(focused) = ctx.memory(|m| m.focused()) else { return };
    let Some(back) = ctx.input(|i| {
        let plain = !i.modifiers.command && !i.modifiers.alt;
        (plain && i.key_pressed(Key::Tab)).then_some(i.modifiers.shift)
    }) else {
        return;
    };
    let (next, twin) = keys(ctx, |k| {
        let Drawn { form_of, values, number_box, twin, .. } = &k.last;
        let twin = twin.filter(|_| number_box.is_some_and(|(id, _)| id == focused));
        let at = values.iter().position(|id| *id == twin.unwrap_or(focused));
        let Some(at) = at.filter(|_| form_of.contains_key(&focused)) else { return (None, None) };
        let ours = |id: &&Id| form_of.contains_key(*id);
        let next = match back {
            true => values[..at].iter().rev().find(ours),
            false => values[at + 1..].iter().find(ours),
        };
        (next.copied(), twin.filter(|_| !back))
    });
    if let Some(next) = next {
        ctx.input_mut(|i| i.consume_key(if back { Modifiers::SHIFT } else { Modifiers::NONE }, Key::Tab));
        ctx.memory_mut(|m| {
            // egui has already set off toward the next widget; this goes to the value.
            m.move_focus(FocusDirection::None);
            m.request_focus(next);
        });
    } else if let Some(twin) = twin {
        // On from the panel's field for the same value, to the control beside it. egui leaves a
        // widget only when it had the keyboard in the frame before, so that takes one more.
        ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Tab));
        ctx.memory_mut(|m| {
            m.move_focus(FocusDirection::None);
            m.request_focus(twin);
        });
        keys(ctx, |k| k.onward = true);
        ctx.request_repaint();
    }
}

/// Ends a frame.
pub(crate) fn end_frame(ctx: &Context) {
    let focused = ctx.memory(|m| m.focused());
    // A tick box says what it is when the keyboard reaches it.
    let reached_tick = ctx.output(|o| {
        o.events.iter().any(|event| {
            matches!(event, OutputEvent::FocusGained(info)
                if matches!(info.typ, WidgetType::Checkbox | WidgetType::RadioButton))
        })
    });
    keys(ctx, |k| {
        if reached_tick {
            k.tick = focused;
        } else if k.tick != focused {
            k.tick = None;
        }
        k.accepted = None;
        k.last = std::mem::take(&mut k.now);
        // The number box of a form without a panel is a value like the others.
        if k.last.twin.is_none()
            && let Some((id, at)) = k.last.number_box.take()
        {
            k.last.values.insert(at.min(k.last.values.len()), id);
        }
    });
}

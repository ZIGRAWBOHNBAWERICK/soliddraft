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

/// Notes a value box, and brings it into view when the keyboard reaches it.
pub(crate) fn value(response: &Response) {
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
    keys(&response.ctx, |k| k.now.values.push(response.id));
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
    let Some(focused) = ctx.memory(|m| m.focused()) else { return };
    let Some(back) = ctx.input(|i| {
        let plain = !i.modifiers.command && !i.modifiers.alt;
        (plain && i.key_pressed(Key::Tab)).then_some(i.modifiers.shift)
    }) else {
        return;
    };
    let next = keys(ctx, |k| {
        let at = k.last.values.iter().position(|id| *id == focused)?;
        k.last.form_of.get(&focused)?;
        let ours = |id: &&Id| k.last.form_of.contains_key(*id);
        match back {
            true => k.last.values[..at].iter().rev().find(ours).copied(),
            false => k.last.values[at + 1..].iter().find(ours).copied(),
        }
    });
    if let Some(next) = next {
        ctx.input_mut(|i| i.consume_key(if back { Modifiers::SHIFT } else { Modifiers::NONE }, Key::Tab));
        ctx.memory_mut(|m| {
            // egui has already set off toward the next widget; this goes to the value.
            m.move_focus(FocusDirection::None);
            m.request_focus(next);
        });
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
    });
}

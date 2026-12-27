//! The keys of an open form (a feature, a mate, a new drawing): Enter accepts it from any
//! value box or tick box, Space ticks, and Tab goes from one value box to the next in the
//! order they are drawn.

use egui::output::OutputEvent;
use egui::{Context, FocusDirection, Id, Key, LayerId, Modifiers, Rect, Ui, WidgetType};

/// What a frame drew that the keys of the next one act on.
#[derive(Clone, Default)]
struct Drawn {
    forms: Vec<(LayerId, Rect)>,
    values: Vec<Id>,
}

#[derive(Clone, Default)]
struct Keys {
    /// What this frame has drawn so far, and what the last one drew.
    now: Drawn,
    last: Drawn,
    /// The widget with keyboard focus, when it is a tick box.
    tick: Option<Id>,
}

fn keys<R>(ctx: &Context, f: impl FnOnce(&mut Keys) -> R) -> R {
    ctx.data_mut(|data| f(data.get_temp_mut_or_default(Id::new("form_keys"))))
}

/// Notes that `ui` draws a form.
pub(crate) fn form(ui: &Ui) {
    let drawn = (ui.layer_id(), ui.max_rect());
    keys(ui.ctx(), |k| k.now.forms.push(drawn));
}

/// Notes a value box.
pub(crate) fn value(ctx: &Context, id: Id) {
    keys(ctx, |k| k.now.values.push(id));
}

fn in_form(ctx: &Context, id: Id, forms: &[(LayerId, Rect)]) -> bool {
    ctx.read_response(id).is_some_and(|response| {
        forms.iter().any(|(layer, rect)| *layer == response.layer_id && rect.contains(response.rect.center()))
    })
}

/// Whether Enter, pressed on a value box or tick box of a form, accepts the form. Call
/// before the form is drawn: a tick box's Enter is taken here, so that it does not also
/// tick it. A value box still gets the key, to take its value.
pub(crate) fn accepts(ctx: &Context) -> bool {
    let Some(focused) = ctx.memory(|m| m.focused()) else { return false };
    if !ctx.input(|i| i.key_pressed(Key::Enter) && i.modifiers.is_none()) {
        return false;
    }
    let (forms, values, tick) = keys(ctx, |k| (k.last.forms.clone(), k.last.values.clone(), k.tick == Some(focused)));
    if !in_form(ctx, focused, &forms) {
        return false;
    }
    if tick {
        ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
        return true;
    }
    values.contains(&focused) || egui::text_edit::TextEditState::load(ctx, focused).is_some()
}

/// Tab and Shift+Tab on a value box of a form go to the next and the last value box. Past
/// the last one, Tab goes on as egui has it, to the other controls. Call before the form
/// is drawn.
pub(crate) fn tab(ctx: &Context) {
    let Some(focused) = ctx.memory(|m| m.focused()) else { return };
    let Some(back) = ctx.input(|i| {
        let plain = !i.modifiers.command && !i.modifiers.alt;
        (plain && i.key_pressed(Key::Tab)).then_some(i.modifiers.shift)
    }) else {
        return;
    };
    let (forms, values) = keys(ctx, |k| (k.last.forms.clone(), k.last.values.clone()));
    let Some(at) = values.iter().position(|id| *id == focused) else { return };
    if !in_form(ctx, focused, &forms) {
        return;
    }
    let ours = |id: &&Id| in_form(ctx, **id, &forms);
    let next = if back { values[..at].iter().rev().find(ours) } else { values[at + 1..].iter().find(ours) };
    if let Some(&next) = next {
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
        k.last = std::mem::take(&mut k.now);
    });
}

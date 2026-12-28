//! The AI in use, at the top of the assistant panel, and the menu that changes it.

use super::page::{choose_model, down};
use super::{Act, Standing};
use crate::chat::Link;
use crate::state::AppState;
use crate::theme;
use egui::{Button, RichText, Ui, vec2};
use soliddraft_assistant::ProviderKind;

/// Draws the button in the panel's header. With nothing connected it opens Preferences, AI.
pub fn show(ui: &mut Ui, state: &mut AppState) {
    state.ai_ready();
    let in_use = state.ai.in_use();
    let (text, ink) = match &state.chat.link {
        Link::Connected(c) => (format!("{} · {}", c.provider_name(), c.model()), theme::terminal_ink()),
        Link::Offline(_) => ("Connect an AI".to_owned(), theme::terminal_accent()),
    };
    let more = if in_use.is_some() { "    " } else { "" };
    let button = Button::new(RichText::new(format!("{text}{more}")).font(theme::mono(theme::text::SMALL)).color(ink))
        .fill(theme::terminal_bg())
        .stroke(egui::Stroke::new(1.0, theme::terminal_line()))
        .truncate();
    let button = ui.add(button);
    button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("AI in use: {text}")));
    if in_use.is_some() {
        down(ui, &button, ink);
    }
    #[cfg(target_arch = "wasm32")]
    crate::web::show_control("AI in use", button.rect);
    let Some(in_use) = in_use else {
        if button.clicked() {
            state.ai(Act::Open);
        }
        return;
    };
    let busy = state.chat.busy();
    let filter_id = button.id.with("filter");
    let mut acts = Vec::new();
    let button = button.on_hover_text("The AI that answers, and its model");
    egui::Popup::menu(&button).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
        ui.set_width(300.0);
        if busy {
            ui.label(RichText::new("Wait for the answer, or stop it, to change the AI.").color(theme::muted()));
            return;
        }
        if let Some(said) = state.ai.fixed.says() {
            ui.add(egui::Label::new(RichText::new(said).size(theme::text::LABEL).color(theme::muted())).wrap());
            ui.separator();
        }
        let mut kinds = state.ai.connected();
        kinds.extend(state.ai.site.as_ref().map(|_| ProviderKind::Site));
        for kind in kinds {
            let row = Button::selectable(kind == in_use, kind.label()).min_size(vec2(ui.available_width(), 24.0));
            let row = ui.add_enabled(kind == in_use || !state.ai.fixed.service, row);
            #[cfg(target_arch = "wasm32")]
            crate::web::show_control(format!("Switch to {kind}"), row.rect);
            if row.clicked() && kind != in_use {
                acts.push(Act::Use(kind));
                ui.close();
            }
        }
        if let Some(card) = state.ai.cards.get(&in_use).filter(|_| state.ai.fixed.model.is_none()) {
            ui.separator();
            ui.label(RichText::new(format!("{in_use} model")).size(theme::text::SMALL).color(theme::muted()));
            // Asked once: a service that lists nothing has answered too.
            if card.models.is_none() && card.standing == Standing::Quiet {
                acts.push(Act::Look(in_use));
            }
            let mut filter: String = ui.data(|d| d.get_temp(filter_id)).unwrap_or_default();
            let chosen = state.ai.settings.model(in_use).id;
            if let Some(chosen) = choose_model(ui, in_use, card, &chosen, &mut filter) {
                acts.extend(chosen);
                filter.clear();
                ui.close();
            }
            ui.data_mut(|d| d.insert_temp(filter_id, filter));
        }
        ui.separator();
        let settings = ui.add(Button::new("AI settings…").min_size(vec2(ui.available_width(), 24.0)));
        #[cfg(target_arch = "wasm32")]
        crate::web::show_control("AI settings", settings.rect);
        if settings.clicked() {
            acts.push(Act::Open);
            ui.close();
        }
    });
    for act in acts {
        // The next thing typed is for the assistant.
        state.command_line.focus_requested |= matches!(act, Act::Use(_) | Act::Model(..));
        state.ai(act);
    }
}

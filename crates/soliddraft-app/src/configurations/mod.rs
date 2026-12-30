//! Configurations and the exploded view of the open assembly, in the window and over MCP.
//! What a configuration holds and how an exploded view moves parts are
//! `soliddraft-assembly`'s (see `docs/assemblies.md`); this module holds the
//! Configurations panel, the ribbon commands and the tools.

pub(crate) mod registry;
pub(crate) mod tools;

pub(crate) mod handles;

use crate::assembly::AssemblyAction;
use crate::state::{AppState, NoteKind};
use crate::theme;
use glam::DVec3;
use soliddraft_assembly::OccurrencePath;

/// The Configurations panel's fields.
pub struct Draft {
    pub open: bool,
    /// The name a new configuration gets.
    pub name: String,
    /// How far a new explode step or Auto explode moves, in millimetres.
    pub distance: f64,
    /// The last refusal, shown until something succeeds.
    pub error: Option<String>,
}

impl Default for Draft {
    fn default() -> Draft {
        Draft { open: false, name: String::new(), distance: 50.0, error: None }
    }
}

/// What the panel and the ribbon ask for.
#[derive(Clone, Debug, PartialEq)]
pub enum ConfigureAction {
    Toggle,
    /// Adds a configuration with the panel's name.
    Add,
    Activate(u32),
    Delete(u32),
    /// Shows the exploded view, or the assembled positions.
    Explode(bool),
    /// Replaces the exploded view with one step per shown component.
    AutoExplode,
    /// Moves the chosen occurrences along a direction by the panel's distance.
    Step(DVec3),
    /// Moves the chosen occurrences along an axis by this far, as pulling their arrow did.
    Pull(DVec3, f64),
    EditStep(u32, f64),
    DeleteStep(u32),
}

/// The six directions a step can take from the panel.
pub const DIRECTIONS: [(&str, DVec3); 6] = [
    ("+X", DVec3::X),
    ("-X", DVec3::NEG_X),
    ("+Y", DVec3::Y),
    ("-Y", DVec3::NEG_Y),
    ("+Z", DVec3::Z),
    ("-Z", DVec3::NEG_Z),
];

pub fn apply(state: &mut AppState, action: ConfigureAction) {
    if action == ConfigureAction::Toggle {
        let open = !(state.assembly.configure.open && state.properties_shown());
        state.assembly.close_panels();
        state.assembly.configure.open = open;
        if open {
            state.show_properties();
        } else {
            state.options_details = false;
        }
        return;
    }
    let distance = state.assembly.configure.distance;
    let name = state.assembly.configure.name.trim().to_owned();
    let Some(s) = state.assembly.session.as_mut() else { return };
    let chosen: Vec<OccurrencePath> = match (s.chosen.is_empty(), &s.selected) {
        (false, _) => s.chosen.clone(),
        (true, Some(p)) => vec![p.clone()],
        (true, None) => Vec::new(),
    };
    let mut told = false;
    let result: Result<String, String> = match action {
        ConfigureAction::Toggle => unreachable!("handled above"),
        ConfigureAction::Add => s.doc.add_configuration(&name).map(|_| format!("Added configuration {name}")),
        ConfigureAction::Activate(id) => s.doc.activate_configuration(id).map(|done| {
            let now = s.doc.assembly().active_configuration().map(|c| c.name.clone()).unwrap_or_default();
            let messages = done.messages();
            told = !messages.is_empty();
            [format!("Activated {now}")].into_iter().chain(messages).collect::<Vec<_>>().join("; ")
        }),
        ConfigureAction::Delete(id) => s.doc.delete_configuration(id).map(|()| "Deleted the configuration".into()),
        ConfigureAction::Explode(on) => {
            s.doc.set_exploded(on).map(|()| if on { "Exploded".into() } else { "Collapsed".into() })
        }
        ConfigureAction::AutoExplode => s.doc.auto_explode(distance).and_then(|ids| {
            s.doc.set_exploded(true)?;
            Ok(format!("Exploded {} components", ids.len()))
        }),
        ConfigureAction::Step(direction) => {
            if chosen.is_empty() {
                Err(soliddraft_assembly::EditError::Invalid("choose the components to move first".into()))
            } else {
                s.doc.add_explode_step(chosen, direction, distance).and_then(|_| {
                    s.doc.set_exploded(true)?;
                    Ok("Added an explode step".into())
                })
            }
        }
        ConfigureAction::Pull(axis, mm) => {
            let step = handles::lengthened(&s.doc.assembly().explode, &chosen, axis, mm);
            match step {
                Some((id, _, 0.0)) => s.doc.delete_explode_step(id),
                Some((id, direction, total)) => s.doc.edit_explode_step(id, Some(direction), Some(total)),
                None => s.doc.add_explode_step(chosen, axis * mm.signum(), mm.abs()).map(drop),
            }
            .and_then(|()| if s.doc.assembly().explode.is_empty() { Ok(()) } else { s.doc.set_exploded(true) })
            .map(|()| "Moved in the exploded view".into())
        }
        ConfigureAction::EditStep(id, mm) => s.doc.edit_explode_step(id, None, Some(mm)).map(|()| String::new()),
        ConfigureAction::DeleteStep(id) => s.doc.delete_explode_step(id).map(|()| "Deleted the step".into()),
    }
    .map_err(|e| e.to_string());
    match result {
        Ok(said) => {
            state.assembly.configure.error = None;
            if action == ConfigureAction::Add {
                state.assembly.configure.name.clear();
            }
            if !said.is_empty() {
                state.note(said, if told { NoteKind::Info } else { NoteKind::Ok });
            }
        }
        Err(e) => {
            state.assembly.configure.error = Some(e.clone());
            state.note(e, NoteKind::Error);
        }
    }
}

/// The panel: the configurations with the active one marked, then the exploded view's
/// steps. Nothing shows while it is closed.
pub fn show(ui: &mut egui::Ui, state: &mut AppState) {
    if !state.assembly.configure.open {
        return;
    }
    let mut actions = Vec::new();
    let mut suppressing = Vec::new();
    let to_suppress = crate::assembly::not_suppressible(state).is_none() && !crate::assembly::all_suppressed(state);
    let Some(s) = state.assembly.session.as_ref() else { return };
    let truth = s.doc.assembly();
    let chosen = if s.chosen.is_empty() { usize::from(s.selected.is_some()) } else { s.chosen.len() };
    let exploded = s.doc.is_exploded();
    let d = &mut state.assembly.configure;
    ui.add_space(8.0);
    theme::section_label(ui, "Configurations");
    if !truth.configurations.reserved().is_empty() {
        let kept = "This file holds configurations from another SolidDraft version. They are kept as saved.";
        ui.label(egui::RichText::new(kept).color(theme::muted()));
    } else if truth.configurations.is_empty() {
        ui.label(egui::RichText::new("Only the default state. Add one to keep another.").color(theme::muted()));
    }
    for c in &truth.configurations {
        ui.horizontal(|ui| {
            if c.is_active() {
                ui.label(egui::RichText::new(format!("● {}", c.name)).strong());
                ui.label(egui::RichText::new("active").color(theme::muted()));
            } else {
                ui.label(format!("○ {}", c.name));
                let activate = ui.small_button("Activate").on_hover_text(format!("Show {}", c.name));
                #[cfg(target_arch = "wasm32")]
                crate::web::show_control(format!("Activate {}", c.name), activate.rect);
                if activate.clicked() {
                    actions.push(ConfigureAction::Activate(c.id));
                }
                if ui.small_button("Delete").clicked() {
                    actions.push(ConfigureAction::Delete(c.id));
                }
            }
        });
    }
    crate::form_keys::form(ui, |ui, accept| {
        ui.horizontal(|ui| {
            let field = ui.add(crate::look::outlined(
                egui::TextEdit::singleline(&mut d.name).hint_text("New configuration").desired_width(130.0),
            ));
            field.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, "Configuration name"));
            let add = ui.add_enabled(!d.name.trim().is_empty(), egui::Button::new("Add"));
            #[cfg(target_arch = "wasm32")]
            {
                crate::web::show_control("Configuration name", field.rect);
                crate::web::show_control("Add configuration", add.rect);
            }
            if add.clicked() || (accept && !d.name.trim().is_empty()) {
                actions.push(ConfigureAction::Add);
            }
        });
    });
    let left_out = s.doc.suppressed();
    if !left_out.is_empty() {
        ui.label("Left out of this one:");
        for (path, name) in left_out.iter().zip(s.doc.listed_names(&left_out)) {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(&name).color(theme::muted()));
                let back = ui.small_button("Unsuppress").on_hover_text(format!("Take {name} back"));
                if back.clicked() {
                    suppressing.push(AssemblyAction::SetSuppressed(Some(path.clone()), false));
                }
            });
        }
    }
    if to_suppress {
        let words =
            if chosen == 1 { "Suppress the chosen part".into() } else { format!("Suppress the {chosen} chosen") };
        if ui.button(words).on_hover_text("Leave out of the active configuration").clicked() {
            suppressing.push(AssemblyAction::SetSuppressed(None, true));
        }
    }
    ui.label(
        egui::RichText::new(
            "Each keeps its own suppression, part configurations, placements, mate values, values and exploded \
             view. Edits change the active one.",
        )
        .size(theme::text::SMALL)
        .color(theme::muted()),
    );

    ui.add_space(8.0);
    theme::section_label(ui, "Exploded view");
    ui.horizontal(|ui| {
        let label = if exploded { "Collapse" } else { "Explode" };
        let toggle = ui.add_enabled(!truth.explode.is_empty(), egui::Button::new(label));
        let auto = ui.button("Auto explode");
        #[cfg(target_arch = "wasm32")]
        {
            crate::web::show_control("Explode or collapse", toggle.rect);
            crate::web::show_control("Auto explode", auto.rect);
        }
        if toggle.clicked() {
            actions.push(ConfigureAction::Explode(!exploded));
        }
        if auto.clicked() {
            actions.push(ConfigureAction::AutoExplode);
        }
    });
    ui.horizontal(|ui| {
        ui.label("Distance");
        ui.add(
            crate::number_field::NumberField::new(&mut d.distance)
                .range(-1e6..=1e6)
                .speed(1.0)
                .max_decimals(3)
                .suffix(" mm"),
        )
        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::DragValue, true, "Explode distance"));
    });
    ui.label(match chosen {
        0 => "Choose the parts to move, in the tree or the view.".to_owned(),
        1 => "Pull an arrow on the chosen part, or move it along:".to_owned(),
        n => format!("Pull an arrow on the {n} chosen parts, or move them along:"),
    });
    ui.horizontal_wrapped(|ui| {
        for (label, direction) in DIRECTIONS {
            if ui.add_enabled(chosen > 0, egui::Button::new(label)).clicked() {
                actions.push(ConfigureAction::Step(direction));
            }
        }
    });
    for (i, step) in truth.explode.iter().enumerate() {
        let what = s.doc.listed_names(&step.occurrences);
        ui.horizontal(|ui| {
            ui.label(format!("{}. {}", i + 1, what.join(", ")));
            let mut mm = step.distance;
            // Typed, not dragged: each change is an undo step.
            let r = ui.add(crate::number_field::NumberField::new(&mut mm).speed(0.0).max_decimals(3).suffix(" mm"));
            if r.changed() {
                actions.push(ConfigureAction::EditStep(step.id, mm));
            }
            if ui.small_button("Delete").on_hover_text("Delete the step").clicked() {
                actions.push(ConfigureAction::DeleteStep(step.id));
            }
        });
    }
    ui.label(
        egui::RichText::new("Display only: placements do not move, and any edit collapses the view.")
            .size(theme::text::SMALL)
            .color(theme::muted()),
    );
    if let Some(e) = &d.error {
        crate::look::error(ui, e);
    }
    for a in actions.into_iter().map(AssemblyAction::Configure).chain(suppressing) {
        state.push(crate::state::AppAction::Assembly(a));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assembly_cuts::panel::tests::{stack, tool};
    use egui_kittest::{Harness, kittest::Queryable};
    use serde_json::{Value, json};

    fn said(state: &AppState) -> String {
        state.note.as_ref().map(|note| note.text.clone()).unwrap_or_default()
    }

    /// What the window does with a command: the actions it asks for, carried out.
    fn act(state: &mut AppState) {
        let mut dock = egui_dock::DockState::new(vec![crate::app::Tab::Assembly]);
        for action in state.take_actions() {
            let crate::state::AppAction::Assembly(action) = action else { panic!("{action:?}") };
            crate::assembly::apply(state, &mut dock, action);
        }
    }

    /// The parts counted and weighed in the configuration shown.
    fn counted(state: &mut AppState) -> (Value, f64) {
        let count = tool(state, "assembly_bom", json!({}))["lines"][0]["quantity"].clone();
        let volume =
            tool(state, "assembly_mass_properties", json!({}))["mass_properties"]["volume_mm3"].as_f64().unwrap();
        (count, volume)
    }

    /// Three plates of 40 x 40 x 10, the lowest held 0 mm under the middle one. One
    /// configuration leaves the lowest out, from the command and from the panel, and the other
    /// keeps it. Its mate holds nothing while it is out, and holds again once it is back.
    #[test]
    fn a_configuration_leaves_a_part_out_from_the_window() {
        let (mut state, [_, middle, lower], _) = stack("suppress");
        let state = &mut state;
        let cap = |path: &OccurrencePath, side: &str| json!({ "component": path.steps()[0].component, "feature": "Boss-Extrude1", "generator": side });
        let on = json!({
            "name": "Seat", "a": cap(&middle, "start_cap"), "b": cap(&lower, "end_cap"), "distance": "0 mm",
            "alignment": "opposed",
        });
        tool(state, "assembly_mate_distance", on);
        tool(state, "assembly_add_configuration", json!({ "name": "Short" }));
        tool(state, "assembly_activate_configuration", json!({ "name": "Short" }));
        assert_eq!(counted(state), (json!(3), 48_000.0));

        let command = crate::commands::get("assembly_set_suppressed").expect("the palette has it");
        state.assembly.session.as_mut().unwrap().select(None);
        assert!(!command.is_enabled(state), "nothing is chosen");
        state.assembly.session.as_mut().unwrap().select(Some(lower.clone()));
        assert!(command.is_enabled(state));
        assert_eq!(command.label_in(state), "Suppress");
        let action = command.action.unwrap()(state);
        state.push(action);
        act(state);
        assert_eq!(said(state), "Suppressed plate<3> in Short. Not held until it is back: Seat");
        assert_eq!(counted(state), (json!(2), 32_000.0));
        assert_eq!(command.label_in(state), "Unsuppress");
        // It moves nothing and stops no edit while it is out.
        tool(state, "assembly_activate_configuration", json!({ "name": "Default" }));
        assert_eq!(counted(state), (json!(3), 48_000.0));
        tool(state, "assembly_activate_configuration", json!({ "name": "Short" }));
        assert_eq!(counted(state), (json!(2), 32_000.0));

        // The panel lists what is left out and takes it back.
        state.assembly.configure.open = true;
        let mut ready = false;
        let draw = move |ui: &mut egui::Ui, state: &mut AppState| {
            if ready {
                show(ui, state);
            } else {
                theme::install(ui.ctx(), theme::Mode::Light);
                ready = true;
            }
            act(state);
        };
        let mut h = Harness::builder()
            .with_size([360.0, 900.0])
            .build_ui_state(draw, std::mem::replace(state, AppState::new(crate::startup::new_document())));
        h.run_steps(4);
        assert!(h.query_by_label("plate<3>").is_some());
        h.get_by_label("Unsuppress").click();
        h.run_steps(4);
        assert_eq!(said(h.state()), "Unsuppressed plate<3> in Short. Held again: Seat");
        assert_eq!(counted(h.state_mut()), (json!(3), 48_000.0));
        h.get_by_label("Suppress the chosen part").click();
        h.run_steps(4);
        assert_eq!(counted(h.state_mut()), (json!(2), 32_000.0));
        // One Undo takes it back.
        crate::assembly::step(h.state_mut(), true).unwrap();
        assert_eq!(counted(h.state_mut()), (json!(3), 48_000.0));
    }
}

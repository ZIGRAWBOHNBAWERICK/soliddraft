//! Temporary: renders the import report with a long file name in a small window, light and dark.

use egui::vec2;
use soliddraft_app::document::{Document, Selection};
use soliddraft_app::import::{Preview, commit};
use soliddraft_app::theme::{self, Mode};
use soliddraft_kernel_api::ImportFormat;

#[path = "support/ui.rs"]
mod ribbon;

fn long_named_tolerant() -> Document {
    let mut doc = Document::new("Long name report", soliddraft_app::startup::kernel());
    let source = include_str!("data/native-tolerant-vertex.step").replace("'part','part'", "'',''");
    let name = "a-very-long-imported-file-name-for-the-report-layout-check-2026-12-31.step";
    let preview = Preview::from_source(&doc, name, source.into_bytes(), ImportFormat::Step).unwrap();
    commit(&mut doc, &preview).unwrap();
    doc
}

#[test]
fn capture_report_long_name_small_window() {
    let case = ribbon::case("one-solid-report-layout");
    for mode in [Mode::Light, Mode::Dark] {
        let tag = match mode {
            Mode::Light => "light",
            Mode::Dark => "dark",
        };
        let mut doc = long_named_tolerant();
        doc.selection = Some(Selection::Body);
        let mut app = ribbon::app_at(doc, vec2(960.0, 600.0), 1.0);
        theme::set_mode(&app.ctx, mode);
        app.state_mut().state.options_details = true;
        app.state_mut().state.import_report = true;
        app.run_steps(20);
        ribbon::render_steps::settle_display(&mut app);
        case.frame(&mut app, &format!("report-long-small-{tag}"));
    }
}

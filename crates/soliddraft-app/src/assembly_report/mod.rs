//! The open assembly's reports, in the window and over MCP: the mass properties of the
//! whole assembly and the bill of materials with its CSV export. What they hold is
//! `soliddraft-assembly`'s (see `docs/assemblies.md`); this module holds the commands,
//! the panel and the tools.

pub(crate) mod panel;
pub(crate) mod registry;
pub(crate) mod tools;

use crate::behind::{self, Again, Over, Shown};
use crate::measure::MASS_WORK_LIMIT;
use crate::state::{AppState, NoteKind};
use soliddraft_assembly::{Bom, BomView, KernelSource, MassReport};
use soliddraft_document::ContentHash;
use soliddraft_kernel_api::{BodyId, Kernel, MassProperties};
use std::path::Path;

/// Said with every mass report.
pub const OVERLAPS: &str = "Overlapping parts are counted as they are: shared volume counts once for each part.";

/// The CSV and the panel's column headings.
pub const COLUMNS: [&str; 5] = ["Item", "Part number", "Part", "File", "Qty"];

/// Which report the panel shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Report {
    Mass,
    Bom,
}

/// What the panel and the ribbon ask for.
#[derive(Clone, Debug, PartialEq)]
pub enum ReportAction {
    /// Opens a report, or closes it when it is showing.
    Toggle(Report),
    /// Measures the assembly again.
    Measure,
    View(BomView),
    /// Asks for a file and writes the shown bill to it.
    ExportCsv,
}

/// The panel's choices and what it last read, each with the revision it was read at.
#[derive(Default)]
pub struct Draft {
    pub open: Option<Report>,
    pub view: BomView,
    mass: Option<(MassReport, ContentHash)>,
    bill: Option<(Bom, ContentHash)>,
}

pub fn apply(state: &mut AppState, action: ReportAction) {
    match action {
        ReportAction::Toggle(report) => toggle(state, report),
        ReportAction::Measure => measure_and_say(state),
        ReportAction::View(view) => state.assembly.report.view = view,
        ReportAction::ExportCsv => {
            let Some(s) = state.assembly.session.as_ref() else { return };
            let name = format!("{}-bom.csv", s.doc.assembly().name);
            let Some(path) = crate::platform::save_path("Export bill of materials", "CSV table", "csv", &name) else {
                return;
            };
            export_to(state, &path, state.assembly.report.view, &Over::named());
        }
    }
}

/// Writes the bill in `view` to `path` and says so.
pub(crate) fn export_to(state: &mut AppState, path: &Path, view: BomView, over: &Over) {
    match export_csv(state, path, view, over) {
        Ok(bom) => {
            let rows = bom.lines.len();
            let what = if rows == 1 { "row" } else { "rows" };
            state.note(format!("Exported {rows} {what} to {}", path.display()), NoteKind::Ok);
        }
        Err(e) => state.note(e, NoteKind::Error),
    }
}

fn measure_and_say(state: &mut AppState) {
    if let Err(why) = measure(state) {
        state.note(why, NoteKind::Error);
    }
}

impl Draft {
    /// The assembly's revision the mass properties shown were measured at.
    pub(crate) fn measured_at(&self) -> Option<&ContentHash> {
        self.mass.as_ref().map(|(_, at)| at)
    }
}

fn toggle(state: &mut AppState, report: Report) {
    let covered = state.assembly.mate.open
        || state.assembly.interference.open
        || state.assembly.configure.open
        || state.assembly.form.open;
    let showing = state.assembly.report.open == Some(report) && !covered;
    state.assembly.report.open = (!showing).then_some(report);
    if !showing {
        state.assembly.mate.open = false;
        state.assembly.interference.open = false;
        state.assembly.configure.open = false;
        state.assembly.form.open = false;
    }
    // Where the property area is a sheet, as in the browser, the panel opens it.
    state.options_details = !showing;
    if !showing && report == Report::Mass {
        measure_and_say(state);
    }
}

/// Measures the assembly and keeps the answer for the panel.
pub(crate) fn measure(state: &mut AppState) -> Result<(), String> {
    let report = mass_report(state)?;
    let revision = state.assembly.session.as_ref().map(|s| s.doc.revision());
    state.assembly.report.mass = revision.map(|r| (report, r));
    Ok(())
}

/// The mass properties of the open assembly, each part measured exactly.
pub fn mass_report(state: &mut AppState) -> Result<MassReport, String> {
    let s = state.assembly.session.as_mut().ok_or("no assembly is open")?;
    let source = KernelSource::new(crate::startup::kernel());
    let mut report = s.doc.mass_report(&source, &measure_body);
    for named in report.left_out.iter_mut().chain(&mut report.unknown_mass) {
        // A refusal's class is not part of what the user reads.
        let why = named.why.strip_prefix("unsupported: ").or_else(|| named.why.strip_prefix("invalid input: "));
        named.why = crate::geometry_message::for_user(why.unwrap_or(&named.why));
    }
    Ok(report)
}

/// One body's mass properties, under the allowance a part's own measurement gets.
pub(crate) fn measure_body(kernel: &dyn Kernel, body: BodyId) -> Result<MassProperties, String> {
    let (result, work) =
        soliddraft_kernel_catallax::with_request_allowance(MASS_WORK_LIMIT, || kernel.mass_properties(body));
    if work.exhausted {
        return Err("Mass properties exceeded their work limit.".into());
    }
    result.map_err(|e| e.to_string())
}

/// The open assembly's bill of materials in `view`: the rows the panel, the CSV and the
/// drawing table show.
pub fn bill(state: &mut AppState, view: BomView) -> Result<Bom, String> {
    let s = state.assembly.session.as_mut().ok_or("no assembly is open")?;
    let mut bom = s.doc.bom(view);
    for note in &mut bom.notes {
        *note = crate::geometry_message::for_user(note);
    }
    Ok(bom)
}

/// The bill as CSV.
pub fn csv(bom: &Bom) -> Vec<u8> {
    let mut table = vec![COLUMNS.map(String::from).to_vec()];
    table.extend(
        bom.lines.iter().map(|l| {
            vec![l.item.clone(), l.part_number.clone(), l.name.clone(), l.file.clone(), l.quantity.to_string()]
        }),
    );
    crate::grid::exchange::write_csv(&table)
}

/// Writes the bill in `view` to `path` as CSV; the browser downloads it.
pub(crate) fn export_csv(state: &mut AppState, path: &Path, view: BomView, over: &Over) -> Result<Bom, String> {
    behind::recorded(state, (Shown::Assembly, path, Again::Bill(view)), over, |state| {
        let bom = bill(state, view)?;
        over.allows([path])?;
        crate::platform::write_export(path, vec![(path.to_path_buf(), csv(&bom))])?;
        Ok((bom, vec![path.to_owned()]))
    })
}

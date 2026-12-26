//! Writing a part's changed tolerance values back into the STEP file it was imported from.
//!
//! An import feature keeps its file's bytes, so the file's own records are always to
//! hand, through save and reopen. What the file states is read from those bytes each
//! time, and each item of the part is traced to the record that states it by the name
//! the file gives it. Nothing about the file is stored a second time.
//!
//! The update changes the value of a geometric tolerance in the file's own record and
//! leaves every other record as it was written. It is refused, with the reason, whenever
//! the file could not then state what the part states: the part's shape is no longer the
//! file's, the part holds two imported files, an item was added, removed or changed in
//! more than its tolerance value, or a record of the file would still state the old
//! value. An ordinary STEP export writes all of those; this never guesses at them.

use std::collections::BTreeMap;

use serde::Serialize;
use soliddraft_kernel_api::pmi::{Decimal, PmiItem, PmiKind, StepPmiEdit};
use soliddraft_kernel_api::{FaceId, ImportFormat, ImportOptions, ImportStepRequest, KernelError, OpTag};

use super::PartPmi;
use crate::FeatureStatus;
use crate::document::Document;
use crate::feature::{FeatureKind, ImportStepFeature};

/// What to do instead when the imported file cannot take a change.
const INSTEAD: &str = "Export a new STEP file instead.";

/// One tolerance value the part states and its imported file does not yet.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct StepChange {
    /// The item's name.
    pub item: String,
    /// The record of the file that states the item, such as `#412`.
    pub record: String,
    /// The value the file states, in millimetres.
    pub from: Decimal,
    /// The value the part states, in millimetres.
    pub to: Decimal,
}

/// A part's imported STEP file with the part's changed tolerance values written into it.
#[derive(Clone, Debug, PartialEq)]
pub struct StepUpdate {
    /// The imported file's name.
    pub file: String,
    /// The records of the file that state each item of the part, by item name, in the
    /// part's order. A slot is its length, its width and its end radius: three records.
    pub records: Vec<(String, Vec<String>)>,
    /// The values written, in the part's order. With none, `bytes` are the file's own.
    pub changes: Vec<StepChange>,
    /// The file: every record as the imported file has it, but for the changes.
    pub bytes: Vec<u8>,
}

/// The text of record `id` of a STEP file, from its type name on, when the record is on
/// one line as writers put them.
fn record<'a>(source: &'a str, id: &str) -> Option<&'a str> {
    let start = format!("{id}=");
    source.lines().find_map(|line| line.trim_start().strip_prefix(start.as_str()))
}

/// The name of the drawing a record of the file is or leads to: a callout's own name,
/// or the name of the callout a link between an item and its drawing ends on.
fn drawing_named(source: &str, id: &str) -> Option<String> {
    let text = record(source, id)?;
    if let Some(named) = text.strip_prefix("DRAUGHTING_CALLOUT('") {
        return named.split_once('\'').map(|(name, _)| name.to_owned()).filter(|name| !name.is_empty());
    }
    let linked = text.strip_prefix("DRAUGHTING_MODEL_ITEM_ASSOCIATION(")?;
    let last = linked.trim_end_matches([')', ';', ' ']).rsplit(',').next()?.trim();
    record(source, last)?.strip_prefix("DRAUGHTING_CALLOUT('")?.split_once('\'').map(|(name, _)| name.to_owned())
}

/// A refusal of the file's reader about one item, in words about the file. The reader
/// names the records that may still depend on the old value. A drawing among them is
/// named as the file names it.
fn plain(detail: &str, in_file: &str, source: &[u8]) -> String {
    let reason = detail.strip_prefix(&format!("{in_file}: ")).unwrap_or(detail);
    let Some((records, _)) = reason.split_once(" may still depend on the old value") else {
        return reason.to_owned();
    };
    let via = reason.split_once(" through ").map_or(String::new(), |(_, via)| format!(" through {via}"));
    // A record is of a drawing by its kind's first word: a representation item is not.
    let drawn = reason
        .split(|c: char| !(c.is_ascii_uppercase() || c == '_'))
        .any(|kind| ["DRAUGHTING", "ANNOTATION", "PRESENTATION"].iter().any(|drawing| kind.starts_with(drawing)));
    if !drawn {
        return format!("record {records}{via} of the file may still state the old value");
    }
    let source = String::from_utf8_lossy(source);
    let ids =
        reason.split(|c: char| !(c == '#' || c.is_ascii_digit())).filter(|id| id.len() > 1 && id.starts_with('#'));
    let drawing = ids.filter_map(|id| drawing_named(&source, id)).next();
    match drawing {
        Some(name) => format!(
            "the file's drawing of {name} is tied to this tolerance or to its face and may still show the old value \
             (record {records}{via})"
        ),
        None => format!(
            "a drawing in the file is tied to this tolerance or to its face and may still show the old value \
             (record {records}{via})"
        ),
    }
}

impl Document {
    /// Whether the import makes a body of `entity` of the file `import` holds, as it
    /// would for a new import of that entity alone.
    fn imports_as_a_body(&self, import: &ImportStepFeature, entity: &str) -> bool {
        let request = ImportStepRequest {
            source_solid: Some(entity),
            name: &import.source_name,
            source: &import.source,
            sha256: &import.sha256,
            options: &ImportOptions::default(),
            decisions: &[],
            route: None,
            was_exact: false,
            numbering: None,
            pose: None,
        };
        let Ok(result) = self.kernel().import_source(import.format, &OpTag::new("step-update.body"), &request) else {
            return false;
        };
        for body in &result.bodies {
            let _ = self.kernel().release(body.result.body);
        }
        result.left_open.is_empty() && result.bodies.len() == 1
    }

    /// The part's imported STEP file with every tolerance value the part has changed
    /// written into the file's own records, or why the file cannot take the part's
    /// changes. With nothing changed the bytes are the imported file's own.
    pub fn step_update(&self) -> Result<StepUpdate, String> {
        let imports: Vec<_> = self
            .features()
            .iter()
            .filter_map(|feature| match &feature.kind {
                FeatureKind::ImportStep(import) if import.format == ImportFormat::Step => Some((feature, import)),
                _ => None,
            })
            .collect();
        let Some(&(feature, import)) = imports.first() else {
            return Err(format!(
                "This part was not imported from a STEP file, so there is no file to update. {INSTEAD}"
            ));
        };
        if imports.iter().any(|(_, other)| other.sha256 != import.sha256) {
            return Err(format!(
                "The part holds more than one imported STEP file, so there is no one file to update. {INSTEAD}"
            ));
        }
        if import.pose.is_some() {
            return Err(format!(
                "The import turned the body, so the part does not have it where the imported file does. {INSTEAD}"
            ));
        }
        // Only a sketch or a plane leaves the body as the file has it.
        if let Some(feature) = self.features().iter().find(|feature| {
            !feature.suppressed
                && !matches!(
                    feature.kind,
                    FeatureKind::ImportStep(_) | FeatureKind::Sketch(_) | FeatureKind::ReferencePlane(_)
                )
        }) {
            return Err(format!(
                "{} changed the part's shape after the import, so the imported file's geometry is no longer the \
                 part's. {INSTEAD}",
                feature.name
            ));
        }
        if self.is_dirty() {
            return Err("The part has not been rebuilt. Wait for its rebuild, then update the file.".to_owned());
        }
        if let Some((missing, _)) =
            imports.iter().find(|(feature, _)| self.status(feature.id) != Some(&FeatureStatus::Ok))
        {
            let name = &missing.name;
            let reason = if missing.suppressed { "is suppressed" } else { "is missing from the rebuilt part" };
            return Err(format!("{name} {reason}. {INSTEAD}"));
        }
        let body =
            self.body().ok_or_else(|| format!("The part has no one body to compare with the file. {INSTEAD}"))?;
        let solids = self
            .kernel()
            .source_solids(ImportFormat::Step, &import.source)
            .map_err(|_| format!("The bodies in the imported file could not be read. {INSTEAD}"))?;
        // An entity of the file that the part's import does not hold is no loss when the
        // import makes no body of it, as with the curves of a drawn callout. One the
        // import does make a body of is a body the part no longer has.
        let lost = import.source_solid.as_ref().is_some_and(|held| {
            !solids.contains(held)
                || solids.iter().any(|entity| entity != held && self.imports_as_a_body(import, entity))
        });
        if imports.len() != 1 || lost || self.body_after(feature.id) != Some(body) {
            return Err(format!("The part no longer has the same bodies as the imported file. {INSTEAD}"));
        }
        let read = self
            .kernel()
            .read_step_pmi(&import.source)
            .map_err(|_| format!("The imported file's manufacturing information could not be read. {INSTEAD}"))?;
        let features = [feature.id];
        // What the import makes of the file on a part with no information of its own.
        let (in_file, _, names) = self.pmi_from_step_beside(&features, &read, PartPmi::default(), |_| false);
        let only_values =
            format!("Only the value of a geometric tolerance can be written into the imported file. {INSTEAD}");
        let file_notes = &read.pmi.part;
        let notes = &self.pmi().part;
        if (notes.standard, &notes.general_tolerance, &notes.material, &notes.notes)
            != (file_notes.standard, &file_notes.general_tolerance, &file_notes.material, &file_notes.notes)
        {
            return Err(format!("The part's notes are not the imported file's. {only_values}"));
        }
        if let Some(gone) = in_file.iter().find(|item| self.pmi().item(&item.id).is_none()) {
            return Err(format!(
                "{} is in the imported file and not in the part. An item cannot be taken out of the imported file. \
                 {INSTEAD}",
                gone.id
            ));
        }
        if let Some(added) = self.pmi().items.iter().find(|item| !in_file.iter().any(|other| other.id == item.id)) {
            return Err(format!(
                "{} is not in the imported file. An item cannot be added to the imported file. {INSTEAD}",
                added.id
            ));
        }
        // Both are compared on the body's faces, where two names of one face agree.
        let topology = self.view_of(body).map_err(|error| error.to_string())?;
        let name_map = self.name_map();
        let on_body = |item: &PmiItem<crate::reference::FaceRef>| -> Result<PmiItem<FaceId>, String> {
            self.item_on(item, &topology, &name_map)
                .map_err(|problem| format!("{} is not on the part's faces: {problem} {INSTEAD}", item.id))
        };
        // The name the file gives each item, by the name it has in the part.
        let named: BTreeMap<&str, &str> = names.iter().map(|(file, part)| (part.as_str(), file.as_str())).collect();
        let mut update = StepUpdate {
            file: import.source_name.clone(),
            records: Vec::new(),
            changes: Vec::new(),
            bytes: import.source.clone(),
        };
        let mut edits: Vec<(String, StepPmiEdit)> = Vec::new();
        for item in &self.pmi().items {
            let stated = in_file.iter().find(|other| other.id == item.id).expect("every item is in the file");
            let name_in_file = named.get(item.id.as_str()).copied().unwrap_or(item.id.as_str());
            // An item the file states in several records names each as `name/part`. A
            // record of that form that is an item of its own, such as a distance that
            // locates a position tolerance, is not this item's.
            let records: Vec<String> = read
                .sources
                .iter()
                .filter(|(name, _)| match name.strip_prefix(name_in_file) {
                    Some("") => true,
                    Some(rest) => rest.starts_with('/') && read.pmi.item(name).is_none(),
                    None => false,
                })
                .map(|(_, record)| record.clone())
                .collect();
            let record = read.sources.get(name_in_file);
            update.records.push((item.id.clone(), records));
            let (now, then) = (on_body(item)?, on_body(stated)?);
            if now == then {
                continue;
            }
            let (PmiKind::Gdt { tolerance: to, .. }, PmiKind::Gdt { tolerance: from, .. }) = (&now.kind, &then.kind)
            else {
                return Err(format!("{} is not as the imported file states it. {only_values}", item.id));
            };
            let mut with_value = then.clone();
            if let PmiKind::Gdt { tolerance, .. } = &mut with_value.kind {
                *tolerance = *to;
            }
            if with_value != now {
                return Err(format!(
                    "{} differs from the imported file in more than its tolerance value. {only_values}",
                    item.id
                ));
            }
            let record = record.ok_or_else(|| {
                format!("{}: the imported file does not name the record that states it. {INSTEAD}", item.id)
            })?;
            let decimal = |value: f64| {
                Decimal::from_f64(value)
                    .ok_or_else(|| format!("{}: {value} mm cannot be written as a decimal. {INSTEAD}", item.id))
            };
            let change =
                StepChange { item: item.id.clone(), record: record.clone(), from: decimal(*from)?, to: decimal(*to)? };
            edits.push((
                name_in_file.to_owned(),
                StepPmiEdit::ToleranceValue { source: record.clone(), value: change.to.clone() },
            ));
            update.changes.push(change);
        }
        // One value at a time, so a refusal names its item. With none, the file's
        // reader still gives the bytes back: they must be the file's own.
        let refused = |item: &str, in_file: &str, error: KernelError| match error {
            KernelError::InvalidInput(detail) => format!(
                "{item} was not written into the imported file: {}. {INSTEAD}",
                plain(&detail, in_file, &import.source)
            ),
            KernelError::Unsupported(_) => format!("This imported STEP file cannot be changed in place. {INSTEAD}"),
            other => format!("{item} was not written into the imported file: {other}. {INSTEAD}"),
        };
        update.bytes = self
            .kernel()
            .patch_step_pmi(&update.bytes, &[])
            .map_err(|error| refused("The part's information", "", error))?;
        for ((in_file, edit), change) in edits.iter().zip(&update.changes) {
            update.bytes = self
                .kernel()
                .patch_step_pmi(&update.bytes, std::slice::from_ref(edit))
                .map_err(|error| refused(&change.item, in_file, error))?;
        }
        // The file now states what the part states, read back through the import.
        if !update.changes.is_empty() {
            let reread = self
                .kernel()
                .read_step_pmi(&update.bytes)
                .map_err(|_| format!("The updated file could not be read back, so it was not kept. {INSTEAD}"))?;
            let (written, _, _) = self.pmi_from_step_beside(&features, &reread, PartPmi::default(), |_| false);
            for item in &self.pmi().items {
                let back = written.iter().find(|other| other.id == item.id).map(on_body).transpose()?;
                if back != Some(on_body(item)?) {
                    return Err(format!(
                        "{} did not read back from the updated file as the part states it, so the file was not kept. \
                         {INSTEAD}",
                        item.id
                    ));
                }
            }
        }
        Ok(update)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "#780=DATUM_FEATURE('Datum A','',#12,.T.);\n\
        #824=POSITION_TOLERANCE('Bore position','',#825,#817);\n\
        #1193=DRAUGHTING_CALLOUT('Bore position',(#1194));\n\
        #1336=DRAUGHTING_CALLOUT('Datum A',(#1337));\n\
        #1826=DRAUGHTING_MODEL_ITEM_ASSOCIATION('PMI representation to presentation link','',#824,#1055,#1193);\n\
        #1855=DRAUGHTING_MODEL_ITEM_ASSOCIATION('PMI representation to presentation link','',#780,#1055,#1336);\n";

    #[test]
    fn a_refusal_names_the_drawing_the_file_ties_to_the_tolerance() {
        // The tolerance's own drawing.
        let own = "Bore position: #1826 (DRAUGHTING_MODEL_ITEM_ASSOCIATION) may still depend on the old value";
        assert_eq!(
            plain(own, "Bore position", FILE.as_bytes()),
            "the file's drawing of Bore position is tied to this tolerance or to its face and may still show the old \
             value (record #1826 (DRAUGHTING_MODEL_ITEM_ASSOCIATION))"
        );
        // Another item's drawing on the tolerance's face.
        let face = "Flatness of A: #1855 (DRAUGHTING_MODEL_ITEM_ASSOCIATION) may still depend on the old value \
                    through #1336 (DRAUGHTING_CALLOUT)";
        assert_eq!(
            plain(face, "Flatness of A", FILE.as_bytes()),
            "the file's drawing of Datum A is tied to this tolerance or to its face and may still show the old value \
             (record #1855 (DRAUGHTING_MODEL_ITEM_ASSOCIATION) through #1336 (DRAUGHTING_CALLOUT))"
        );
        // A record that is no drawing, and a reason of another kind.
        let text = "Flatness of A: #787 (DESCRIPTIVE_REPRESENTATION_ITEM) may still depend on the old value";
        assert_eq!(
            plain(text, "Flatness of A", FILE.as_bytes()),
            "record #787 (DESCRIPTIVE_REPRESENTATION_ITEM) of the file may still state the old value"
        );
        assert_eq!(plain("Flatness of A: 1/3 is not a decimal", "Flatness of A", b""), "1/3 is not a decimal");
    }
}

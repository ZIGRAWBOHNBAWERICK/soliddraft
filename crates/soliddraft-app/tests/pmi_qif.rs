//! The P1 bracket's inspection requirements as a QIF 3.0 file, through the application's
//! tools.
//!
//! The export writes every datum, size, distance, geometric tolerance and finish of the
//! bracket's fourteen items and leaves out only its note. Set `SOLIDDRAFT_PMI_PROOF_DIR`
//! to keep `p1.qif` and the inspection CSV beside it as `p1.csv`. Set
//! `SOLIDDRAFT_QIF_SCHEMA` to the QIF 3.0 `QIFDocument.xsd` and the test also runs
//! `crates/soliddraft-exchange/tests/check-qif.py`, which validates the file against that
//! schema and reads each requirement back against the CSV. The pinned schema is in
//! `crates/soliddraft-exchange/tests/qif-3.0`.

#[path = "support/bracket_pmi.rs"]
mod bracket;

use bracket::{annotate, build, call, state};
use serde_json::json;
use soliddraft_assistant::{Caller, tools::call_checked};
use soliddraft_model::pmi::inspection::{InspectionKind, InspectionPlan};

#[test]
fn the_bracket_goes_into_qif_with_its_inspection_requirements() {
    let kept = std::env::var_os("SOLIDDRAFT_PMI_PROOF_DIR").map(std::path::PathBuf::from);
    let scratch = std::env::temp_dir().join(format!("soliddraft-pmi-qif-{}", std::process::id()));
    let dir = kept.as_deref().unwrap_or(&scratch);
    std::fs::create_dir_all(dir).unwrap();

    let mut s = state("P1 bracket");
    // With no item there is nothing to write, and no file is made.
    let empty = dir.join("p1-empty.qif");
    let refused = call_checked(
        &mut soliddraft_app::app_tools::AppTools { state: &mut s },
        "export_qif",
        json!({ "path": empty }),
        &Caller::Mcp { client: "pmi-qif".into() },
    );
    assert!(refused.is_error && refused.content.contains("nothing was written"), "{}", refused.content);
    assert!(!empty.exists());

    build(&mut s);
    annotate(&mut s);
    let path = dir.join("p1.qif");
    let report = call(&mut s, "export_qif", json!({ "path": path, "revision": "B" }));
    assert_eq!(report["units"], "mm");
    assert_eq!(report["standard"], "ISO 1101:2017", "the bracket names no standard");
    assert_eq!(report["revision"], "B");

    // The inspection plan the file is written from, as CSV, for the reader.
    let plan = InspectionPlan::from_document(s.doc.model(), Some("B"));
    let mut csv = Vec::new();
    plan.write_csv(&mut csv).unwrap();
    std::fs::write(dir.join("p1.csv"), csv).unwrap();
    // Only the note is left out; everything else is a requirement in the file.
    let rows: Vec<_> = plan.groups.iter().flat_map(|group| &group.rows).collect();
    let notes: Vec<_> = rows.iter().filter(|row| row.kind == InspectionKind::Note).map(|row| row.id.as_str()).collect();
    assert_eq!(notes.len(), 1);
    assert_eq!(
        report["left_out"],
        json!([{ "id": notes[0], "reason": "note is not an inspection requirement" }]),
        "{report}"
    );
    assert_eq!(report["requirements"], rows.len() - 1, "{report}");

    let qif = std::fs::read_to_string(&path).unwrap();
    assert!(qif.starts_with(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<QIFDocument xmlns=\"http://qifstandards.org/xsd/qif3\""
    ));
    assert!(qif.contains("<ModelNumber>P1 bracket</ModelNumber><Version>B</Version>"), "{qif}");
    assert!(qif.contains("<StandardsOrganizationEnum>ISO</StandardsOrganizationEnum>"));
    assert!(!qif.contains("<Results>") && !qif.contains("<Plan>"), "requirements only");

    // Each export is a document of its own, with its own id.
    let again = dir.join("p1-again.qif");
    call(&mut s, "export_qif", json!({ "path": again }));
    let id = |text: &str| text.split("<QPId>").nth(1).and_then(|rest| rest.split("</QPId>").next()).unwrap().to_owned();
    assert_ne!(id(&qif), id(&std::fs::read_to_string(&again).unwrap()));

    // The standard the part names goes into the file.
    call(&mut s, "pmi_notes", json!({ "standard": "ASME Y14.5-2018" }));
    let asme = dir.join("p1-asme.qif");
    assert_eq!(call(&mut s, "export_qif", json!({ "path": asme }))["standard"], "ASME Y14.5-2018");
    let asme = std::fs::read_to_string(&asme).unwrap();
    let standard = "<StandardsOrganizationEnum>ASME</StandardsOrganizationEnum></Organization>\
                    <Designator>Y14.5</Designator><Year>2018</Year>";
    assert!(asme.contains(standard), "{asme}");

    if let Some(schema) = std::env::var_os("SOLIDDRAFT_QIF_SCHEMA") {
        let checker = concat!(env!("CARGO_MANIFEST_DIR"), "/../soliddraft-exchange/tests/check-qif.py");
        let out = std::process::Command::new("python3").arg(checker).arg(dir).arg(schema).output().unwrap();
        let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(out.status.success(), "check-qif.py: {said}");
        assert!(said.contains("validates"), "xmllint names the file as valid: {said}");
    }
    let _ = std::fs::remove_dir_all(&scratch);
}

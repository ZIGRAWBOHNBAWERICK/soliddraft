//! The P1 bracket as an interactive 3D PDF, through the application's tools.
//!
//! The bracket has fourteen items and two saved views: the bore's three items from close
//! by, and everything from above. The export writes the part's mesh, both views as
//! cameras, and each view's callouts as named nodes that only that view shows.
//!
//! Set `SOLIDDRAFT_PMI_PROOF_DIR` to keep the file, for `ci/check-pdf3d.py`, which reads
//! the PDF and its U3D stream from their bytes and checks where each leader ends.

#[path = "support/bracket_pmi.rs"]
mod bracket;

use bracket::{annotate, build, call, state};
use serde_json::json;

const BORE_ITEMS: [&str; 3] = ["Bore diameter", "Bore finish", "Bore position"];

#[test]
fn the_bracket_goes_into_a_3d_pdf_with_its_views_and_their_callouts() {
    let kept = std::env::var_os("SOLIDDRAFT_PMI_PROOF_DIR").map(std::path::PathBuf::from);
    let scratch = std::env::temp_dir().join(format!("soliddraft-pmi-3d-pdf-{}", std::process::id()));
    let dir = kept.as_deref().unwrap_or(&scratch);
    std::fs::create_dir_all(dir).unwrap();

    let mut s = state("P1 bracket");
    build(&mut s);
    annotate(&mut s);
    let bore = json!({"target": [30, 25, 7.5], "distance": 95, "yaw": -0.9, "pitch": 0.62, "fov_y": 0.6632251,
                      "orthographic": false});
    let above = json!({"target": [30, 20, 12.5], "distance": 160, "yaw": -std::f64::consts::FRAC_PI_2,
                       "pitch": std::f64::consts::FRAC_PI_2, "fov_y": 0.6632251, "orthographic": false});
    let every: Vec<String> = call(&mut s, "pmi_list", json!({}))["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["name"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(every.len(), 14);
    call(&mut s, "pmi_views", json!({"action": "save", "name": "Bore", "items": BORE_ITEMS, "camera": bore}));
    call(
        &mut s,
        "pmi_views",
        json!({"action": "save", "name": "Everything from above", "items": every, "camera": above}),
    );

    let path = dir.join("p1-bracket-3d.pdf");
    let report = call(&mut s, "export_3d_pdf", json!({ "path": path }));
    assert_eq!(report["units"], "mm");
    assert_eq!(report["chord_height_mm"], 0.01);
    assert_eq!(report["bounds_mm"], json!({"low": [0.0, 0.0, 0.0], "high": [60.0, 40.0, 30.0]}), "{report}");
    assert_eq!(
        report["views"],
        json!([{"name": "Bore", "callouts": BORE_ITEMS}, {"name": "Everything from above", "callouts": every}]),
        "{report}"
    );
    let triangles = report["triangles"].as_u64().unwrap();
    assert!(triangles > 500, "the bracket's cylinders alone take hundreds of triangles: {triangles}");

    // The file: a PDF 1.7 with one 3D annotation on a U3D stream, two views, and for
    // each view every one of the seventeen callouts named as shown or hidden.
    let pdf = std::fs::read(&path).unwrap();
    let text = String::from_utf8_lossy(&pdf);
    assert!(pdf.starts_with(b"%PDF-1.7\n") && pdf.ends_with(b"%%EOF\n"));
    assert_eq!(text.matches("/Subtype /3D ").count(), 1);
    assert_eq!(text.matches("/Type /3D /Subtype /U3D").count(), 1);
    let views: Vec<&str> = text.split("<< /Type /3DView").skip(1).collect();
    assert_eq!(views.len(), 2);
    for (view, shown) in views.iter().zip([3, 14]) {
        assert_eq!(view.matches("/Type /3DNode").count(), 17);
        assert_eq!(view.matches("/V true").count(), shown);
        assert!(view.contains("/Subtype /P /N 0.01 /FOV 38 /PS /Min"), "a perspective view of 38 degrees");
    }

    // An item a view names that the part no longer has is named as not drawn, and the
    // view's other callouts are drawn as before.
    call(&mut s, "pmi_remove", json!({"name": "Bore finish"}));
    let report = call(&mut s, "export_3d_pdf", json!({ "path": dir.join("p1-bracket-3d-without-finish.pdf") }));
    assert_eq!(
        report["views"][0],
        json!({"name": "Bore", "callouts": ["Bore diameter", "Bore position"],
               "not_drawn": [["Bore finish", "It is not in the part."]]}),
        "{report}"
    );
    call(&mut s, "undo", json!({}));

    // The bore edited to 10 mm: the callout reads the part's own measure.
    call(&mut s, "drive", json!({"sketch": "Sketch4", "dimension": 1, "expression": "10"}));
    let edited = dir.join("p1-bracket-3d-bore-10.pdf");
    let report = call(&mut s, "export_3d_pdf", json!({ "path": edited }));
    assert_eq!(report["views"][0]["callouts"], json!(BORE_ITEMS));
    assert_ne!(std::fs::read(&edited).unwrap(), pdf, "the file follows the part");
    let _ = std::fs::remove_dir_all(&scratch);
}

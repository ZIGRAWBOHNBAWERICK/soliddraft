//! IGES 5.3 export through Catallax's strict exact-surface writer.

use std::{collections::BTreeMap, sync::Arc};

use crate::{CatallaxKernel, Outcome, build, numerical, query_error};
use catallax_iges::{IgesAppearance, IgesError};
use catallax_numbers::{Answer, Rational, Refusal};
use serde_json::json;
use soliddraft_kernel_api::{BodyId, IgesExport, IgesOptions, IgesReport, KernelError, KernelResult, OpKind};

pub(super) fn export(kernel: &CatallaxKernel, bodies: &[BodyId], options: &IgesOptions) -> KernelResult<IgesExport> {
    if !options.tolerance.is_finite() || options.tolerance < 0.0 {
        return Err(KernelError::InvalidInput("the IGES tolerance must be finite and nonnegative".into()));
    }
    let tolerance =
        Rational::parse(&options.tolerance.to_string()).map_err(|e| KernelError::InvalidInput(e.to_string()))?;
    let settings = catallax_iges::IgesOptions { tolerance: tolerance.clone(), ..Default::default() };
    let (native_bodies, built, sources);
    let state = kernel.state()?;
    let needs_step = || KernelError::cannot("An approximate body cannot be written as IGES", "export it as STEP");
    for body in bodies {
        if state.get(*body)?.approximate.is_some() {
            return Err(needs_step());
        }
    }
    let solid;
    let app;
    if let [body] = bodies {
        solid = state.solid(*body)?;
        sources = state.sources(&state.get(*body)?.steps)?;
        drop(state);
        built = solid.app.checkpoint.built();
        native_bodies = vec![built.result];
    } else {
        let mut steps = BTreeMap::new();
        let mut results = Vec::new();
        let mut prefix: Option<_> = None;
        for body in bodies {
            let stored = state.get(*body)?;
            prefix = prefix.or(Some(state.solid(*body)?));
            steps.extend(stored.steps.clone());
            results.push(stored.result.clone());
        }
        let last = results.last().ok_or_else(|| KernelError::InvalidInput("No bodies to export.".into()))?;
        sources = state.sources(&steps)?;
        drop(state);
        let files = sources.iter().map(|(sha, bytes)| (sha.clone(), &bytes[..])).collect();
        let input = json!({"format":"soliddraft-recipe/1", "name":"IGES export",
            "steps":steps.values().collect::<Vec<_>>(), "result":last});
        let (outcome, names, ..) = build(
            &input,
            OpKind::ImportIges,
            &[],
            prefix.as_ref().map(|body| &body.app),
            None,
            &files,
            &Default::default(),
            None,
            &Default::default(),
            &[],
        )?;
        let Outcome::Exact(combined) = outcome else {
            return Err(needs_step());
        };
        app = combined;
        built = app.checkpoint.built();
        native_bodies = results.iter().map(|name| built.bodies[&names[name]]).collect();
    }
    let appearance = appearance(built, &native_bodies, &sources);
    let mut bytes = Vec::new();
    let report = numerical("export_iges", |dec| {
        catallax_iges::write_iges_styled(&built.model, &native_bodies, &settings, &appearance, dec, &mut bytes)
            .map(Answer::exact)
            .map_err(|e| writer_refusal(&e))
    })
    .map_err(|e| query_error("export_iges", e))?
    .value;
    let text = String::from_utf8(bytes).map_err(|e| KernelError::QueryFailed {
        query: "export_iges".into(),
        code: 0,
        message: e.to_string(),
    })?;
    Ok(IgesExport {
        text,
        report: IgesReport {
            max_deviation: report.max_deviation.to_decimal_bounds(40).1,
            max_deviation_mm: crate::step::f64_up(&report.max_deviation),
            boundary_bound_mm: report.max_deviation.to_string(),
            trim_deviation_mm: report.trim_deviation.to_string(),
            scale: report.scale.to_string(),
            coordinate_bound_mm: report.coordinate_bound.to_string(),
            tolerance_mm: tolerance.to_string(),
            units: "mm".into(),
            within_tolerance: report.max_deviation <= tolerance,
            solids: report.solids,
            faces: report.faces,
            edges: report.edges,
            vertices: report.vertices,
            added_edges: report.added_edges,
            added_vertices: report.added_vertices,
        },
    })
}

/// Match imported appearance by source face identity, not face order after a rebuild.
fn appearance(
    built: &catallax_features::Built,
    bodies: &[catallax_topology::BodyId],
    sources: &BTreeMap<String, Arc<[u8]>>,
) -> IgesAppearance {
    use catallax_recipe::{Operation, Role};

    let mut appearance = IgesAppearance::default();
    let mut styles_by_file = BTreeMap::new();
    let mut styles_by_step = BTreeMap::new();
    for step in &built.recipe().steps {
        let Operation::ImportIges { file, source_solid, .. } = &step.op else { continue };
        let Some(bytes) = sources.get(&file.sha256) else { continue };
        styles_by_file
            .entry(&file.sha256)
            .or_insert_with(|| catallax_import::read_iges_styles(bytes).unwrap_or_default());
        styles_by_step.insert(&step.id, &file.sha256);

        if let Some(&body) = built.bodies.get(&step.id)
            && bodies.contains(&body)
            && let Ok(mut names) = catallax_import::read_iges_names(bytes)
        {
            let name = match source_solid {
                Some(key) => names.remove(key),
                None if names.len() == 1 => names.into_values().next(),
                None => None,
            };
            if let Some(name) = name {
                appearance.bodies.insert(body, name);
            }
        }
    }
    for face in bodies.iter().flat_map(|&body| built.model.faces_of_body(body)) {
        let mut styles = built.model.face_origins(face).iter().filter_map(|origin| {
            let Role::Imported { key } = &origin.role else { return None };
            let file = styles_by_step.get(&origin.step)?;
            styles_by_file.get(file)?.get(key)
        });
        if let Some(style) = styles.next()
            && styles.all(|other| other == style)
        {
            appearance.faces.insert(face, style.clone());
        }
    }
    appearance
}

fn writer_refusal(error: &IgesError) -> Refusal {
    match error {
        IgesError::InvalidOptions => {
            Refusal::new("iges.invalid-options", "tolerance must not be negative and scale_digits must be 1 to 100")
        }
        IgesError::InvalidTopology(detail) => Refusal::new("iges.invalid-topology", detail.clone()),
        IgesError::UncertifiedModel => Refusal::new(
            "iges.uncertified-model",
            "the model lacks the exact-definition correspondence the writer needs",
        ),
        IgesError::UnsupportedSurface(kind) => {
            Refusal::new("iges.unsupported-surface", format!("surface kind {kind:?} is not written"))
        }
        IgesError::UnsupportedCurve(kind) => {
            Refusal::new("iges.unsupported-curve", format!("curve kind {kind:?} is not written"))
        }
        IgesError::UnrepresentableDefinition(detail) => Refusal::new("iges.unrepresentable-definition", *detail),
        IgesError::ToleranceExceeded { proven: bound, requested } => Refusal::new(
            "iges.tolerance-exceeded",
            format!("the deviation bound {bound} mm exceeds the requested {requested} mm"),
        ),
        IgesError::Decision(refusal) => refusal.clone(),
        IgesError::Io(error) => Refusal::new("iges.io", error.to_string()),
    }
}

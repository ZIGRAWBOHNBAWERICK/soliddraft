//! IGES 5.3 export through Catallax's strict exact-surface writer.

use std::{collections::BTreeMap, sync::Arc};

use crate::approximate::on_request_allowance;
use crate::{CatallaxKernel, Outcome, RequestPolicy, build, numerical, query_error, step_assembly};
use catallax_iges::{IgesAppearance, IgesError};
use catallax_import::tolerant::Error as ImportError;
use catallax_import::tolerant::edit::write_iges;
use catallax_import::tolerant::opened::{OpenedStep, open_step};
use catallax_numbers::{Answer, Rational, Refusal};
use catallax_recipe::StepId;
use serde_json::json;
use soliddraft_kernel_api::{
    BodyId, BodyKind, IgesExport, IgesOptions, IgesReport, Kernel, KernelError, KernelResult, NOT_ESTABLISHED, OpKind,
    StepComponent, StepContent, StepDefinition, StepOptions, StepStructure,
};

pub(super) fn export(kernel: &CatallaxKernel, bodies: &[BodyId], options: &IgesOptions) -> KernelResult<IgesExport> {
    if !options.tolerance.is_finite() || options.tolerance < 0.0 {
        return Err(KernelError::InvalidInput("the IGES tolerance must be finite and nonnegative".into()));
    }
    let tolerance =
        Rational::parse(&options.tolerance.to_string()).map_err(|e| KernelError::InvalidInput(e.to_string()))?;
    let settings = catallax_iges::IgesOptions { tolerance: tolerance.clone(), ..Default::default() };
    let (native_bodies, built, sources);
    let state = kernel.state()?;
    for body in bodies {
        if state.get(*body)?.approximate.is_some() {
            drop(state);
            return as_it_stands(kernel, bodies, &tolerance);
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
            return Err(KernelError::cannot(
                "These bodies cannot be written as IGES together",
                "export the part as STEP",
            ));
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
    let (max_deviation, max_deviation_mm, boundary_bound_mm, trim_deviation_mm, within_tolerance) =
        match (&report.max_deviation, &report.trim_deviation) {
            (Some(deviation), Some(trim)) => (
                deviation.to_decimal_bounds(40).1,
                crate::step::f64_up(deviation),
                deviation.to_string(),
                trim.to_string(),
                *deviation <= tolerance,
            ),
            _ => (NOT_ESTABLISHED.into(), 0.0, NOT_ESTABLISHED.into(), NOT_ESTABLISHED.into(), false),
        };
    Ok(IgesExport {
        text,
        report: IgesReport {
            max_deviation,
            max_deviation_mm,
            boundary_bound_mm,
            trim_deviation_mm,
            scale: report.scale.to_string(),
            coordinate_bound_mm: report.coordinate_bound.to_string(),
            tolerance_mm: tolerance.to_string(),
            units: "mm".into(),
            within_tolerance,
            solids: report.solids,
            faces: report.faces,
            edges: report.edges,
            vertices: report.vertices,
            added_edges: report.added_edges,
            added_vertices: report.added_vertices,
            approximate: false,
        },
    })
}

/// IGES of a part that is not exact: its faces and edges as they stand, in binary64. The
/// file states the tolerance stored on them as its resolution and says that no deviation is
/// proven.
fn as_it_stands(kernel: &CatallaxKernel, bodies: &[BodyId], requested: &Rational) -> KernelResult<IgesExport> {
    for &body in bodies {
        if kernel.body_kind(body)? != BodyKind::Solid {
            return Err(KernelError::cannot(
                "A surface body that closes nothing cannot be written as IGES",
                "export the part as STEP",
            ));
        }
    }
    // The bodies may pass through STEP on the way, and a refusal there is one of IGES.
    let file = one_file(kernel, bodies).map_err(as_iges)?;
    let mut bytes = Vec::new();
    let report = on_request_allowance(RequestPolicy::Export, "export_iges", |dec| {
        write_iges(&file, &Default::default(), dec, &mut bytes).map_err(|e| writer_refusal(&e))
    })
    .map_err(|refusal| query_error("export_iges", refusal))?;
    let text = String::from_utf8(bytes).map_err(|e| KernelError::QueryFailed {
        query: "export_iges".into(),
        code: 0,
        message: e.to_string(),
    })?;
    Ok(IgesExport {
        text,
        report: IgesReport {
            max_deviation: NOT_ESTABLISHED.into(),
            max_deviation_mm: 0.0,
            boundary_bound_mm: NOT_ESTABLISHED.into(),
            trim_deviation_mm: NOT_ESTABLISHED.into(),
            scale: "1".into(),
            coordinate_bound_mm: NOT_ESTABLISHED.into(),
            tolerance_mm: requested.to_string(),
            units: "mm".into(),
            within_tolerance: false,
            solids: report.solids,
            faces: report.faces,
            edges: report.edges,
            vertices: report.vertices,
            added_edges: 0,
            added_vertices: 0,
            approximate: true,
        },
    })
}

/// A refusal from writing or reading the file between, as one of the IGES file asked for.
fn as_iges(error: KernelError) -> KernelError {
    let stopped = soliddraft_kernel_api::Interrupt::current().is_some_and(|interrupt| interrupt.stopped());
    if stopped {
        return error;
    }
    KernelError::cannot("This part could not be written as IGES", "export it as STEP")
}

/// One opened file that holds exactly these bodies. Where they are all of one file already,
/// that file is taken as it is. Otherwise each is written as STEP, which every kind of body
/// has, and the files are put together and opened once.
fn one_file(kernel: &CatallaxKernel, bodies: &[BodyId]) -> KernelResult<Arc<OpenedStep>> {
    let held: Vec<_> = {
        let state = kernel.state()?;
        bodies.iter().map(|&body| Ok(state.get(body)?.approximate.clone())).collect::<KernelResult<_>>()?
    };
    let files: Option<Vec<_>> = held.iter().map(|body| body.as_ref()?.opened_file()).collect();
    if let Some(files) = files
        && let Some(&(first, _)) = files.first()
        && files.iter().all(|(file, _)| Arc::ptr_eq(file, first))
    {
        let mut places: Vec<usize> = files.iter().flat_map(|(_, places)| places.iter().copied()).collect();
        places.sort_unstable();
        // A healed body is its checked model, which the file it came from does not hold.
        if places.iter().copied().eq(0..first.bodies().len())
            && !places.iter().any(|&place| first.exact(place).is_some())
        {
            return Ok(first.clone());
        }
    }
    let written = |body: BodyId| -> KernelResult<Vec<u8>> {
        Ok(kernel.export_step(body, &StepOptions::default())?.text.into_bytes())
    };
    let bytes: Vec<u8> = match bodies {
        [body] => written(*body)?,
        _ => {
            let mut definitions = Vec::new();
            let mut components = Vec::new();
            for (place, &body) in bodies.iter().enumerate() {
                let name = format!("body {}", place + 1);
                components.push(StepComponent {
                    name: name.clone(),
                    definition: place,
                    translation_mm: [0.0; 3],
                    rotation: [0.0, 0.0, 0.0, 1.0],
                });
                let content = StepContent::Part { step: written(body)?, colour: None };
                definitions.push(StepDefinition { name: name.clone(), part_number: name, content });
            }
            let content = StepContent::Assembly(components);
            definitions.push(StepDefinition { name: "part".into(), part_number: "part".into(), content });
            step_assembly::write(&StepStructure {
                root: bodies.len(),
                definitions,
                problems: Vec::new(),
                ..Default::default()
            })?
        }
    };
    let step = StepId::new("part").expect("a step name");
    on_request_allowance(RequestPolicy::Export, "export_iges", |dec| {
        open_step(&bytes, &catallax_import::sha256_hex(&bytes), &step, Default::default(), dec).map(Arc::new).map_err(
            |error| match error {
                ImportError::Numerical(refusal) => refusal,
                source => Refusal::new("iges.unwritten-body", format!("{source:?}")),
            },
        )
    })
    .map_err(|refusal| query_error("export_iges", refusal))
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

//! STEP assemblies: Catallax splits a file into one single-part file for each distinct
//! part and places them, and writes the same structure back. Neither reads geometry.

use catallax_import::ImportRefusal;
use catallax_import::assembly::{self as catallax, StepAssembly};
use catallax_numbers::Decider;
use soliddraft_kernel_api::{
    KernelError, KernelResult, StepComponent, StepContent, StepDefinition, StepProblem, StepStructure,
};

pub(super) fn read(source: &[u8]) -> KernelResult<StepStructure> {
    let split = catallax::split_step_assembly(source, &mut Decider::default()).map_err(refusal)?;
    let products = split.definitions.iter().enumerate().filter_map(|(index, d)| Some((index, d.product?))).collect();
    Ok(StepStructure {
        products,
        notes: Default::default(),
        root: split.root,
        definitions: split
            .definitions
            .into_iter()
            .map(|d| StepDefinition {
                name: d.name,
                part_number: d.part_number,
                content: match d.content {
                    catallax::StepContent::Part { step, colour } => StepContent::Part { step, colour },
                    catallax::StepContent::Assembly(components) => StepContent::Assembly(
                        components
                            .into_iter()
                            .map(|c| StepComponent {
                                name: c.name,
                                definition: c.definition,
                                translation_mm: c.translation_mm,
                                rotation: c.rotation,
                            })
                            .collect(),
                    ),
                },
            })
            .collect(),
        problems: split.problems.into_iter().map(|p| StepProblem { name: p.name, reason: p.reason }).collect(),
    })
}

/// The structure reader's refusals are sentences for people, such as parts kept in other
/// files. Anything else is said plainly.
fn refusal(error: ImportRefusal) -> KernelError {
    let said = match error {
        ImportRefusal::Malformed { detail } => {
            let mut chars = detail.chars();
            chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
        }
        _ => "This STEP file's assembly could not be read.".to_owned(),
    };
    KernelError::InvalidInput(said)
}

pub(super) fn write(structure: &StepStructure) -> KernelResult<Vec<u8>> {
    let assembly = StepAssembly {
        root: structure.root,
        definitions: structure
            .definitions
            .iter()
            .map(|d| catallax::StepDefinition {
                product: None,
                name: d.name.clone(),
                part_number: d.part_number.clone(),
                content: match &d.content {
                    StepContent::Part { step, colour } => {
                        catallax::StepContent::Part { step: step.clone(), colour: *colour }
                    }
                    StepContent::Assembly(components) => catallax::StepContent::Assembly(
                        components
                            .iter()
                            .map(|c| catallax::StepComponent {
                                name: c.name.clone(),
                                definition: c.definition,
                                translation_mm: c.translation_mm,
                                rotation: c.rotation,
                            })
                            .collect(),
                    ),
                },
            })
            .collect(),
        problems: Vec::new(),
    };
    let notes = structure
        .notes
        .iter()
        .map(|(&definition, notes)| Ok((definition, crate::pmi::product_pmi(notes)?)))
        .collect::<KernelResult<_>>()?;
    catallax::compose_step_assembly_with_notes(&assembly, &notes, &mut Decider::default())
        .map_err(|e| KernelError::InvalidInput(e.detail.to_string()))
}

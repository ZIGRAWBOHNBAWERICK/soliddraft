//! The product structure of a STEP file: parts and assemblies, each once, and the
//! components that place them. A backend reads one with
//! [`crate::Kernel::read_step_structure`] and writes one with
//! [`crate::Kernel::write_step_structure`].

/// A file's definitions and placements.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StepStructure {
    /// Index of the top definition. A file of one part has that part here.
    pub root: usize,
    /// Every part and assembly, each once however often it is placed.
    pub definitions: Vec<StepDefinition>,
    /// What the structure could not keep, such as a mirrored copy.
    pub problems: Vec<StepProblem>,
    /// The product definition each definition of a file that was read came from, by
    /// index, as [`crate::Kernel::read_step_product_pmi`] takes it. Not written.
    pub products: std::collections::BTreeMap<usize, u64>,
    /// The manufacturing information of the assemblies among the definitions, by index.
    pub notes: std::collections::BTreeMap<usize, crate::pmi::StepProductNotes>,
}

/// One part or assembly.
#[derive(Clone, Debug, PartialEq)]
pub struct StepDefinition {
    /// The product name.
    pub name: String,
    /// The product id, which CAD systems use for the part number.
    pub part_number: String,
    /// A part's geometry or an assembly's components.
    pub content: StepContent,
}

/// What a definition holds.
#[derive(Clone, Debug, PartialEq)]
pub enum StepContent {
    /// A part.
    Part {
        /// A STEP file holding this part alone, in its own coordinates.
        step: Vec<u8>,
        /// The part's one surface colour, as sRGB channels from 0 to 1.
        colour: Option<[f64; 3]>,
    },
    /// An assembly.
    Assembly(Vec<StepComponent>),
}

/// One placed instance of a definition.
#[derive(Clone, Debug, PartialEq)]
pub struct StepComponent {
    /// The instance name.
    pub name: String,
    /// Index of the placed definition.
    pub definition: usize,
    /// Position in the parent assembly, in millimetres.
    pub translation_mm: [f64; 3],
    /// Unit quaternion `[x, y, z, w]`, applied before the translation.
    pub rotation: [f64; 4],
}

/// Something the structure could not keep, in words for people.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StepProblem {
    /// The instance or part concerned.
    pub name: String,
    /// What happened to it.
    pub reason: String,
}

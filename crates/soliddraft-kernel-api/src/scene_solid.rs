//! Solids from the geometry of a scene file: a closed triangle mesh, and the arrays of a USD
//! `BrepArray` prim. The answers hold files an import feature reads, so a part made from them
//! is an imported part like any other.

use serde::{Deserialize, Serialize};

use crate::{ImportFormat, ImportPose};

/// A triangle mesh in millimetres, in its part's own frame.
#[derive(Clone, Copy, Debug)]
pub struct SceneMesh<'a> {
    /// Vertex positions. Vertices at one position count as one.
    pub points: &'a [[f64; 3]],
    /// Triangles, counter-clockwise seen from outside.
    pub triangles: &'a [[u32; 3]],
    /// The farthest a face may lie from the triangles it replaces, in millimetres.
    pub tolerance_mm: f64,
}

/// How many faces of each kind were fitted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FittedFaces {
    /// Flat faces.
    pub planes: usize,
    /// Cylinders.
    pub cylinders: usize,
    /// Cones.
    pub cones: usize,
    /// Spheres.
    pub spheres: usize,
    /// Tori.
    pub tori: usize,
}

/// An area of a mesh that kept its flat facets.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StayedFlat {
    /// Why, as a phrase for the user.
    pub reason: String,
    /// How many of the mesh's triangles are in it.
    pub triangles: usize,
}

/// One file of a scene solid, for an import feature.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SolidSource {
    /// How the import reads it.
    pub format: ImportFormat,
    /// Its bytes.
    pub bytes: Vec<u8>,
    /// The mesh triangles each of its faces replaced. Empty for a file whose faces have no
    /// names.
    pub faces: Vec<ReplacedTriangles>,
}

/// The triangles one face of a solid replaced.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplacedTriangles {
    /// The face's name in the file, which its import gives as [`FaceRole::Imported`].
    ///
    /// [`FaceRole::Imported`]: crate::FaceRole::Imported
    pub key: String,
    /// Indices into the triangles of the mesh.
    pub triangles: Vec<u32>,
}

/// What a mesh became.
#[derive(Clone, Debug, PartialEq)]
pub struct MeshSolid {
    /// The solid's files. A mesh of separate pieces that stays flat has one each; every other
    /// solid is one file.
    pub files: Vec<SolidSource>,
    /// What the import of each file applies to put the solid where the mesh is. A part turned
    /// in its file is fitted square to its own faces. `None` when it is in place already.
    pub pose: Option<ImportPose>,
    /// The same place in numbers, for a solid whose import cannot be turned.
    pub translation_mm: [f64; 3],
    /// Its turn there, as a unit quaternion `[x, y, z, w]`.
    pub rotation: [f64; 4],
    /// The fitted faces.
    pub fitted: FittedFaces,
    /// The areas that stayed flat.
    pub flat: Vec<StayedFlat>,
    /// The largest distance found between the mesh and the solid, in millimetres.
    pub deviation_mm: f64,
}

/// The arrays of a USD `BrepArray` prim, in the file's units and the prim's own frame, each
/// under its attribute's name.
#[derive(Clone, Copy, Debug)]
pub struct SceneBrep<'a> {
    /// The arrays.
    pub arrays: &'a std::collections::BTreeMap<String, BrepValues>,
    /// Millimetres per unit of the arrays.
    pub millimetres_per_unit: f64,
}

/// The values of one B-rep attribute.
#[derive(Clone, Debug, PartialEq)]
pub enum BrepValues {
    /// Counts and indices.
    Integers(Vec<i64>),
    /// Scalars.
    Reals(Vec<f64>),
    /// Parameter pairs.
    Pairs(Vec<[f64; 2]>),
    /// Points and vectors.
    Triples(Vec<[f64; 3]>),
    /// Vertex pairs.
    IntegerPairs(Vec<[i64; 2]>),
    /// Type names.
    Tokens(Vec<String>),
}

/// One solid of a `BrepArray` prim.
#[derive(Clone, Debug, PartialEq)]
pub struct BrepSolid {
    /// Its STEP file.
    pub step: Vec<u8>,
    /// Each face's name in the file with its index in the prim.
    pub faces: Vec<(String, u32)>,
    /// What it leaves out, in plain words.
    pub skipped: Vec<String>,
}

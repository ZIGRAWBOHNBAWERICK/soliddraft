//! Solids from scene geometry, through Catallax's scene entry.

use std::collections::BTreeMap;
use std::convert::Infallible;

use catallax_app::scene::{
    self, BrepArray, CurveKind, FitOptions, FittedFace, FittedSurface, Frames, SolidFile, SplineCurves, SplineSurfaces,
    SurfaceKind as BrepSurface, Unfitted,
};
use catallax_import::mesh::{ClosedMesh, PlanarFace};
use catallax_numbers::{Decider, Rational, Refusal, current_operation_work, shared_attempt};
use catallax_recipe::{Number, Pose};
use soliddraft_kernel_api::*;

use crate::request::RequestPolicy;

/// Why a mesh bounds no solid, in the user's words.
fn mesh_refusal(refusal: &Refusal) -> KernelError {
    let message = match refusal.code {
        "import.mesh-open" => "Its surface has open edges, so it encloses no volume.",
        "import.mesh-orientation" | "import.mesh-winding" => "Some of its triangles face the wrong way.",
        "import.mesh-degenerate" => "Some of its triangles have no area.",
        "import.mesh-crossing" => "Its surface crosses or touches itself.",
        "import.mesh-too-large" => "It has more than 200,000 triangles.",
        "import.mesh-nonmanifold-edge" | "import.mesh-pinched-vertex" => {
            "Separate surfaces share some of its edges or corners."
        }
        "mesh-fit.tolerance" => "The distance to fit within must be more than zero.",
        "scene.mesh" => "Its points and triangles do not fit together.",
        code if code.starts_with("numbers.") => "It is too complex to read.",
        _ => "It could not be read as a solid.",
    };
    KernelError::InvalidInput(message.into())
}

fn stopped() -> bool {
    Interrupt::current().is_some_and(|interrupt| interrupt.stopped())
}

/// A closed mesh as a solid. The flat solid comes first: it proves the mesh sound and is the
/// answer whenever fitting gives up. The fit reads the mesh once more, so it is given what
/// that took on top of Catallax's own allowance for fitting.
pub(super) fn from_mesh(mesh: &SceneMesh<'_>) -> KernelResult<MeshSolid> {
    let input = scene::SceneMesh { points: mesh.points, triangles: mesh.triangles, millimetres_per_unit: 1.0 };
    let options = FitOptions { tolerance_mm: mesh.tolerance_mm, ..FitOptions::default() };
    if !(options.tolerance_mm.is_finite() && options.tolerance_mm > 0.0) {
        return Err(mesh_refusal(&Refusal::new("mesh-fit.tolerance", "not a positive length")));
    }
    let (solid, _) = RequestPolicy::Edit.run(|| {
        let mut dec = Decider::default();
        let before = current_operation_work().used;
        let flat = scene::solid_from_mesh(&input, None, &mut dec).map_err(|refusal| mesh_refusal(&refusal))?;
        let reading = current_operation_work().used.saturating_sub(before);
        let (fitted, _) = shared_attempt(reading.saturating_add(catallax_app::TARGET_BUILD_WORK), || {
            Ok::<_, Infallible>(scene::solid_from_mesh(&input, Some(&options), &mut dec))
        });
        let solid = match fitted {
            Ok(Ok(solid)) => solid,
            Ok(Err(refusal)) if !refusal.code.starts_with("numbers.") => return Err(mesh_refusal(&refusal)),
            _ => {
                let triangles = (0..mesh.triangles.len() as u32).collect();
                let unfitted = vec![Unfitted { reason: "fitting its faces took too long".into(), triangles }];
                scene::MeshSolid { unfitted, ..flat }
            }
        };
        answer(solid, &mut dec)
    });
    if stopped() {
        return Err(KernelError::InvalidInput("The conversion was cancelled".into()));
    }
    solid
}

fn answer(solid: scene::MeshSolid, dec: &mut Decider) -> KernelResult<MeshSolid> {
    let mut fitted = FittedFaces::default();
    for face in solid.faces.iter().filter(|face| solid.kind == SolidFile::Step && !face.facet) {
        let count = match face.surface {
            FittedSurface::Plane { .. } => &mut fitted.planes,
            FittedSurface::Cylinder { .. } => &mut fitted.cylinders,
            FittedSurface::Cone { .. } => &mut fitted.cones,
            FittedSurface::Sphere { .. } => &mut fitted.spheres,
            FittedSurface::Torus { .. } => &mut fitted.tori,
        };
        *count += 1;
    }
    let flat = solid.unfitted.iter().map(|area| StayedFlat {
        reason: area.reason.replace("did not pass the solid checks", "do not close into a solid"),
        triangles: area.triangles.len(),
    });
    let files = match solid.kind {
        SolidFile::Step => {
            let named = |face: FittedFace| ReplacedTriangles { key: face.key, triangles: face.triangles };
            let faces = solid.faces.into_iter().map(named).collect();
            vec![SolidSource { format: ImportFormat::Step, bytes: solid.file, faces }]
        }
        SolidFile::Mesh => {
            let pieces = pieces(solid.file, dec).map_err(|refusal| mesh_refusal(&refusal))?;
            // Each file counts its triangles from 0, and a face has the name of its first one.
            let mut places = vec![(0, 0); pieces.iter().map(|piece| piece.triangles.len()).sum()];
            for (index, piece) in pieces.iter().enumerate() {
                for (number, t) in (0..).zip(&piece.triangles) {
                    places[*t as usize] = (index, number);
                }
            }
            let source =
                |piece: Piece| SolidSource { format: ImportFormat::Mesh, bytes: piece.file, faces: Vec::new() };
            let mut files: Vec<SolidSource> = pieces.into_iter().map(source).collect();
            for face in solid.faces {
                let first = face.triangles[0];
                // Triangles without an area are not in the file.
                let left_out = solid.empty_triangles.partition_point(|empty| *empty < first);
                let (piece, number) = places[first as usize - left_out];
                let key = PlanarFace { triangles: vec![number], loops: Vec::new() }.key();
                files[piece].faces.push(ReplacedTriangles { key, triangles: face.triangles });
            }
            files
        }
    };
    let pose = ImportPose {
        rotation: solid.pose.rotation.each_ref().map(Number::canonical),
        translation: solid.pose.translation.0.each_ref().map(Number::canonical),
    };
    Ok(MeshSolid {
        files,
        pose: (solid.pose != Pose::identity()).then_some(pose),
        fitted,
        flat: flat.collect(),
        deviation_mm: solid.deviation_mm,
    })
}

/// A separate solid of a mesh.
struct Piece {
    /// Its own OBJ file.
    file: Vec<u8>,
    /// The numbers its triangles have in the file of the whole mesh, in order.
    triangles: Vec<u32>,
}

/// Each separate solid in `file`, an OBJ Catallax wrote of a sound mesh: a body is one solid,
/// and a mesh can hold several side by side. A cavity stays with the solid round it.
fn pieces(file: Vec<u8>, dec: &mut Decider) -> Result<Vec<Piece>, Refusal> {
    let text = String::from_utf8_lossy(&file).into_owned();
    let corners: Vec<[usize; 3]> = text
        .lines()
        .filter_map(|line| {
            let mut numbers = line.strip_prefix("f ")?.split(' ').map(|n| n.parse::<usize>().ok()?.checked_sub(1));
            Some([numbers.next()??, numbers.next()??, numbers.next()??])
        })
        .collect();
    let points: Vec<&str> = text.lines().filter(|line| line.starts_with("v ")).collect();
    // Most meshes are one connected surface, which needs no second read.
    let mut root: Vec<usize> = (0..points.len()).collect();
    fn find(root: &mut [usize], mut at: usize) -> usize {
        while root[at] != at {
            root[at] = root[root[at]];
            at = root[at];
        }
        at
    }
    for [a, b, c] in &corners {
        for other in [b, c] {
            let (a, b) = (find(&mut root, *a), find(&mut root, *other));
            root[a.max(b)] = a.min(b);
        }
    }
    let all = 0..corners.len() as u32;
    if (0..points.len()).all(|v| find(&mut root, v) == 0) {
        return Ok(vec![Piece { file, triangles: all.collect() }]);
    }
    let mesh = ClosedMesh::read(&file, &Rational::one(), dec)?;
    let lumps = mesh.lumps();
    if lumps.len() == 1 {
        return Ok(vec![Piece { file, triangles: all.collect() }]);
    }
    let piece = |(outer, cavities): (usize, Vec<usize>)| {
        let mut triangles: Vec<u32> = std::iter::once(outer)
            .chain(cavities)
            .flat_map(|shell| mesh.shells()[shell].triangles.iter().copied())
            .collect();
        triangles.sort_unstable();
        let (mut out, mut faces) = (String::new(), String::new());
        let mut numbers: BTreeMap<usize, usize> = BTreeMap::new();
        for t in &triangles {
            let named = corners[*t as usize].map(|v| {
                let next = numbers.len() + 1;
                *numbers.entry(v).or_insert_with(|| {
                    out.push_str(points[v]);
                    out.push('\n');
                    next
                })
            });
            faces.push_str(&format!("f {} {} {}\n", named[0], named[1], named[2]));
        }
        out.push_str(&faces);
        Piece { file: out.into_bytes(), triangles }
    };
    Ok(lumps.into_iter().map(piece).collect())
}

/// The solids of a USD `BrepArray` prim, one answer for each boundary representation in it.
pub(super) fn from_brep(brep: &SceneBrep<'_>) -> KernelResult<Vec<Result<BrepSolid, String>>> {
    let array = brep_array(brep.arrays).map_err(KernelError::InvalidInput)?;
    let (solids, _) = RequestPolicy::Edit
        .run(|| scene::solids_from_brep_array(&array, brep.millimetres_per_unit, &mut Decider::default()));
    if stopped() {
        return Err(KernelError::InvalidInput("The import was cancelled".into()));
    }
    let said = |refusal: Refusal| {
        if refusal.code.starts_with("numbers.") {
            "it is too complex to read".to_owned()
        } else {
            refusal.detail.to_string()
        }
    };
    let solids = solids.map_err(|refusal| KernelError::InvalidInput(said(refusal)))?;
    let solid = |s: scene::BrepSolid| BrepSolid { step: s.step, faces: s.faces, skipped: s.skipped };
    Ok(solids.into_iter().map(|answer| answer.map(solid).map_err(said)).collect())
}

/// Reads the arrays by the names NVIDIA's public schema gives them.
struct Arrays<'a>(&'a BTreeMap<String, BrepValues>);

impl Arrays<'_> {
    fn wrong<T>(name: &str) -> Result<T, String> {
        Err(format!("its {name} array does not hold what it should"))
    }

    fn counts(&self, name: &str) -> Result<Vec<u32>, String> {
        match self.0.get(name) {
            None => Ok(Vec::new()),
            Some(BrepValues::Integers(v)) => {
                v.iter().map(|n| u32::try_from(*n)).collect::<Result<_, _>>().or_else(|_| Self::wrong(name))
            }
            Some(_) => Self::wrong(name),
        }
    }

    fn reals(&self, name: &str) -> Result<Vec<f64>, String> {
        match self.0.get(name) {
            None => Ok(Vec::new()),
            Some(BrepValues::Reals(v)) => Ok(v.clone()),
            Some(BrepValues::Integers(v)) => Ok(v.iter().map(|n| *n as f64).collect()),
            Some(BrepValues::Pairs(v)) => Ok(v.as_flattened().to_vec()),
            Some(_) => Self::wrong(name),
        }
    }

    fn points(&self, name: &str) -> Result<Vec<[f64; 3]>, String> {
        match self.0.get(name) {
            None => Ok(Vec::new()),
            Some(BrepValues::Triples(v)) => Ok(v.clone()),
            Some(_) => Self::wrong(name),
        }
    }

    fn pairs(&self, name: &str) -> Result<Vec<[u32; 2]>, String> {
        let flat: Vec<i64> = match self.0.get(name) {
            None => Vec::new(),
            Some(BrepValues::IntegerPairs(v)) => v.as_flattened().to_vec(),
            Some(BrepValues::Integers(v)) => v.clone(),
            Some(_) => return Self::wrong(name),
        };
        let flat: Vec<u32> =
            flat.iter().map(|n| u32::try_from(*n)).collect::<Result<_, _>>().or_else(|_| Self::wrong(name))?;
        let (pairs, []) = flat.as_chunks::<2>() else { return Self::wrong(name) };
        Ok(pairs.to_vec())
    }

    fn tokens<T>(&self, name: &str, read: impl Fn(&str) -> Option<T>) -> Result<Vec<T>, String> {
        match self.0.get(name) {
            None => Ok(Vec::new()),
            Some(BrepValues::Tokens(v)) => v
                .iter()
                .map(|t| read(t).ok_or_else(|| format!("its {name} array names a kind that is not read: {t}")))
                .collect(),
            Some(_) => Self::wrong(name),
        }
    }

    fn frames(&self, of: &str) -> Result<Frames, String> {
        let mut origin = self.points(&format!("{of}:origin"))?;
        if origin.is_empty() {
            origin = self.points(&format!("{of}:center"))?;
        }
        Ok(Frames {
            origin,
            axis: self.points(&format!("{of}:axis"))?,
            ref_direction: self.points(&format!("{of}:refDirection"))?,
        })
    }
}

fn brep_array(arrays: &BTreeMap<String, BrepValues>) -> Result<BrepArray, String> {
    let a = Arrays(arrays);
    let same = |t: &str| Some(t == "same");
    let (surface, curve) = ("brep:surface", "brep:edge3d");
    let nurb = "brep:surface:nurb";
    let spline = "brep:edge3dNurb:curve3d:nurb";
    Ok(BrepArray {
        region_count: a.counts("brep:regionCount")?,
        region_shell_count: a.counts("region:shellCount")?,
        region_solid: a.tokens("region:type", |t| Some(t == "solidRegion"))?,
        shell_faceuse_count: a.counts("shell:faceuseCount")?,
        shell_wire_edge_count: a.counts("shell:wireEdgeCount")?,
        faceuse_face: a.counts("faceuse:faceIndex")?,
        faceuse_same: a.tokens("faceuse:orientationType", same)?,
        face_loop_count: a.counts("face:loopCount")?,
        face_surface: a.tokens("face:surfaceType", |t| {
            Some(match t {
                "BrepSurfacePlaneAPI" => BrepSurface::Plane,
                "BrepSurfaceCylinderAPI" => BrepSurface::Cylinder,
                "BrepSurfaceConeAPI" => BrepSurface::Cone,
                "BrepSurfaceSphereAPI" => BrepSurface::Sphere,
                "BrepSurfaceTorusAPI" => BrepSurface::Torus,
                "BrepSurfaceNurbAPI" => BrepSurface::Spline,
                _ => return None,
            })
        })?,
        loop_edgeuse_count: a.counts("loop:edgeuseCount")?,
        loop_vertex: a.counts("loop:vertexIndex")?,
        edgeuse_edge: a.counts("edgeuse:edgeIndex")?,
        edgeuse_same: a.tokens("edgeuse:orientationType", same)?,
        edge_curve: a.tokens("edge:curveType", |t| {
            Some(match t {
                "BrepCurve3dLineAPI" => CurveKind::Line,
                "BrepCurve3dCircleAPI" => CurveKind::Circle,
                "BrepCurve3dEllipseAPI" => CurveKind::Ellipse,
                "BrepCurve3dNurbAPI" => CurveKind::Spline,
                _ => return None,
            })
        })?,
        edge_range: a.reals("edge:range")?,
        edge_vertices: a.pairs("edge:vertexIndices")?,
        vertices: a.points("brep:vertexPoint:point:position")?,
        planes: a.frames(&format!("{surface}:plane"))?,
        cylinders: a.frames(&format!("{surface}:cylinder"))?,
        cylinder_radius: a.reals(&format!("{surface}:cylinder:radius"))?,
        cones: a.frames(&format!("{surface}:cone"))?,
        cone_radius: a.reals(&format!("{surface}:cone:radius"))?,
        cone_semi_angle: a.reals(&format!("{surface}:cone:semiAngle"))?,
        spheres: a.frames(&format!("{surface}:sphere"))?,
        sphere_radius: a.reals(&format!("{surface}:sphere:radius"))?,
        tori: a.frames(&format!("{surface}:torus"))?,
        torus_major: a.reals(&format!("{surface}:torus:majorRadius"))?,
        torus_minor: a.reals(&format!("{surface}:torus:minorRadius"))?,
        spline_surfaces: SplineSurfaces {
            control_vertices: a.points(&format!("{nurb}:controlVertices"))?,
            u_vertex_count: a.counts(&format!("{nurb}:uVertexCount"))?,
            v_vertex_count: a.counts(&format!("{nurb}:vVertexCount"))?,
            u_order: a.counts(&format!("{nurb}:uOrder"))?,
            v_order: a.counts(&format!("{nurb}:vOrder"))?,
            u_knots: a.reals(&format!("{nurb}:uKnots"))?,
            v_knots: a.reals(&format!("{nurb}:vKnots"))?,
            weights: a.reals(&format!("{nurb}:weights"))?,
        },
        line_origin: a.points(&format!("{curve}Line:curve3d:line:origin"))?,
        line_direction: a.points(&format!("{curve}Line:curve3d:line:direction"))?,
        circles: a.frames(&format!("{curve}Circle:curve3d:circle"))?,
        circle_radius: a.reals(&format!("{curve}Circle:curve3d:circle:radius"))?,
        ellipses: a.frames(&format!("{curve}Ellipse:curve3d:ellipse"))?,
        ellipse_x_radius: a.reals(&format!("{curve}Ellipse:curve3d:ellipse:xRadius"))?,
        ellipse_y_radius: a.reals(&format!("{curve}Ellipse:curve3d:ellipse:yRadius"))?,
        spline_curves: SplineCurves {
            control_vertices: a.points(&format!("{spline}:controlVertices"))?,
            vertex_count: a.counts(&format!("{spline}:vertexCount"))?,
            order: a.counts(&format!("{spline}:order"))?,
            knots: a.reals(&format!("{spline}:knots"))?,
            weights: a.reals(&format!("{spline}:weights"))?,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The twelve triangles of a box from `low` to `high`, facing out.
    fn cuboid(low: [f64; 3], high: [f64; 3], points: &mut Vec<[f64; 3]>, triangles: &mut Vec<[u32; 3]>) {
        let first = points.len() as u32;
        for i in 0..8usize {
            points.push([0, 1, 2].map(|k| if i >> k & 1 == 1 { high[k] } else { low[k] }));
        }
        let quads = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
        for [a, b, c, d] in quads {
            triangles.push([a, b, c].map(|v| first + v));
            triangles.push([a, c, d].map(|v| first + v));
        }
    }

    /// Separate flat solids in one mesh become one file each, whose faces have the names its
    /// import gives them and say which triangles of the mesh they were. A mesh with an open edge
    /// says so.
    #[test]
    fn a_flat_mesh_gives_a_file_for_each_separate_solid() {
        let (mut points, mut triangles) = (Vec::new(), Vec::new());
        cuboid([0.0; 3], [10.0, 20.0, 5.0], &mut points, &mut triangles);
        cuboid([30.0, 0.0, 0.0], [35.0, 5.0, 5.0], &mut points, &mut triangles);
        // The triangles of the two take turns, after one without an area.
        triangles = (0..12).flat_map(|t| [triangles[t], triangles[12 + t]]).collect();
        triangles.insert(0, [0, 0, 1]);
        let mesh = SceneMesh { points: &points, triangles: &triangles, tolerance_mm: 0.05 };
        let solid = from_mesh(&mesh).unwrap();
        assert_eq!(solid.files.len(), 2);
        assert!(solid.files.iter().all(|f| f.format == ImportFormat::Mesh));
        assert_eq!((solid.deviation_mm, &solid.pose, solid.fitted), (0.0, &None, FittedFaces::default()));
        for (piece, file) in (0..).zip(&solid.files) {
            let dec = &mut Decider::default();
            let read = ClosedMesh::read(&file.bytes, &Rational::one(), dec).unwrap();
            assert_eq!((read.triangles().len(), read.lumps().len()), (12, 1));
            let in_mesh = |t: &u32| 1 + 2 * t + piece;
            let faces = read.planar_faces(&[], dec).unwrap().into_iter().map(|face| ReplacedTriangles {
                key: face.key(),
                triangles: face.triangles.iter().map(in_mesh).collect(),
            });
            assert_eq!(file.faces, faces.collect::<Vec<_>>());
            assert_eq!(file.faces.len(), 6);
        }
        let open = SceneMesh { triangles: &triangles[2..], ..mesh };
        assert!(from_mesh(&open).unwrap_err().to_string().contains("open edges"));
    }
}

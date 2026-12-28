//! Mesh Booleans on general input (ROADMAP 6.13): the cases M1 to M10 the owner agreed on
//! 18 December 2026, through the app. Two imported meshes are combined by the Combine
//! command, which joins and cuts them as meshes. Every result that builds keeps the two
//! exact volume identities V(A u B) + V(A n B) = V(A) + V(B) and V(A - B) + V(A n B) =
//! V(A); a result with no material, or one that touches itself along an edge or at a
//! point, is refused in plain words and leaves the part as it was.
//!
//! The shapes and the seeded set are Catallax's (crates/catallax-features/tests/
//! mesh_boolean_general.rs at the pinned revision). The tool's placement is written into
//! its file, as a user's exported mesh carries it.

use soliddraft_app::document::Document;
use soliddraft_app::import::{Preview, Review, commit};
use soliddraft_kernel_api::{BodyKind, BooleanOp, ImportFormat, ImportOptions, ImportStepRequest, Kernel, OpTag};

/// What a user reads when the result has no material.
const NOTHING: &str = "This combine would leave no solid body.";
/// What a user reads when the result touches itself along an edge or at a point.
const TOUCHING: &str = "These meshes would meet only along an edge or at a point";

const OPERATIONS: [BooleanOp; 3] = [BooleanOp::Union, BooleanOp::Subtract, BooleanOp::Intersect];

/// Corners and outward triangles.
#[derive(Clone)]
struct Mesh {
    points: Vec<[f64; 3]>,
    triangles: Vec<[usize; 3]>,
}

impl Mesh {
    /// ASCII STL with six decimals, as Catallax's cases write it.
    fn stl(&self) -> Vec<u8> {
        let mut s = String::from("solid part\n");
        for t in &self.triangles {
            s.push_str("facet normal 0 0 0\nouter loop\n");
            for &v in t {
                let [x, y, z] = self.points[v];
                s.push_str(&format!("vertex {x:.6} {y:.6} {z:.6}\n"));
            }
            s.push_str("endloop\nendfacet\n");
        }
        s.push_str("endsolid part\n");
        s.into_bytes()
    }

    /// The mesh turned by quarter turn `turn` of [`turned`], then moved by `shift`. The
    /// corners are rounded to the six decimals the file holds first, so the moved file
    /// holds exactly the corners a placed import of the unmoved one has.
    fn placed(&self, turn: usize, shift: [f64; 3]) -> Mesh {
        let round = |x: f64| format!("{x:.6}").parse::<f64>().unwrap();
        let points = self
            .points
            .iter()
            .map(|p| {
                let p = turned(turn, p.map(round));
                std::array::from_fn(|i| p[i] + shift[i])
            })
            .collect();
        Mesh { points, triangles: self.triangles.clone() }
    }
}

/// The quarter turns Catallax's generated tools take: none, a quarter and a half turn
/// about z, and a quarter turn about x.
fn turned<T: Copy + std::ops::Neg<Output = T>>(turn: usize, [x, y, z]: [T; 3]) -> [T; 3] {
    match turn {
        0 => [x, y, z],
        1 => [-y, x, z],
        2 => [-x, -y, z],
        _ => [x, -z, y],
    }
}

/// An axis box as twelve outward triangles.
fn cuboid(lo: [f64; 3], hi: [f64; 3]) -> Mesh {
    let points = (0..8).map(|i| std::array::from_fn(|a| if i >> a & 1 == 0 { lo[a] } else { hi[a] })).collect();
    let faces: [[usize; 4]; 6] = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
    let triangles = faces.iter().flat_map(|f| [[f[0], f[1], f[2]], [f[0], f[2], f[3]]]).collect();
    Mesh { points, triangles }
}

/// The corners of a regular `n`-gon of radius `r` about the z axis, as the file writes them.
fn polygon(n: usize, r: f64) -> Vec<[f64; 2]> {
    (0..n)
        .map(|i| {
            let t = std::f64::consts::TAU * i as f64 / n as f64;
            let round = |x: f64| format!("{x:.6}").parse::<f64>().unwrap();
            [round(r * t.cos()), round(r * t.sin())]
        })
        .collect()
}

/// A prism over the `n`-gon from `z0` to `z1`, its caps fans from corner 0.
fn prism(n: usize, r: f64, z0: f64, z1: f64) -> Mesh {
    let corners = polygon(n, r);
    let points = [z0, z1].iter().flat_map(|&z| corners.iter().map(move |c| [c[0], c[1], z])).collect();
    let mut triangles = Vec::new();
    for i in 1..n - 1 {
        triangles.push([0, i + 1, i]);
        triangles.push([n, n + i, n + i + 1]);
    }
    for i in 0..n {
        let j = (i + 1) % n;
        triangles.push([i, j, n + j]);
        triangles.push([i, n + j, n + i]);
    }
    Mesh { points, triangles }
}

/// The prism's volume from its written corners: the shoelace area times the height.
fn prism_volume(n: usize, r: f64, height: f64) -> f64 {
    let c = polygon(n, r);
    let twice: f64 = (0..n).map(|i| c[i][0] * c[(i + 1) % n][1] - c[i][1] * c[(i + 1) % n][0]).sum();
    twice / 2.0 * height
}

/// A closed UV sphere.
fn sphere(centre: [f64; 3], radius: f64, rings: usize, sectors: usize) -> Mesh {
    let mut points = vec![[centre[0], centre[1], centre[2] + radius]];
    for i in 1..rings {
        let phi = std::f64::consts::PI * i as f64 / rings as f64;
        for j in 0..sectors {
            let theta = std::f64::consts::TAU * j as f64 / sectors as f64;
            points.push([
                centre[0] + radius * phi.sin() * theta.cos(),
                centre[1] + radius * phi.sin() * theta.sin(),
                centre[2] + radius * phi.cos(),
            ]);
        }
    }
    points.push([centre[0], centre[1], centre[2] - radius]);
    let south = points.len() - 1;
    let ring = |i: usize, j: usize| 1 + (i - 1) * sectors + j % sectors;
    let mut triangles = Vec::new();
    for j in 0..sectors {
        triangles.push([0, ring(1, j), ring(1, j + 1)]);
        triangles.push([south, ring(rings - 1, j + 1), ring(rings - 1, j)]);
    }
    for i in 1..rings - 1 {
        for j in 0..sectors {
            triangles.push([ring(i, j), ring(i + 1, j), ring(i + 1, j + 1)]);
            triangles.push([ring(i, j), ring(i + 1, j + 1), ring(i, j + 1)]);
        }
    }
    Mesh { points, triangles }
}

/// A torus about the z axis.
fn torus(big: f64, small: f64, n: usize, m: usize) -> Mesh {
    let mut points = Vec::new();
    for i in 0..n {
        let u = std::f64::consts::TAU * i as f64 / n as f64;
        for j in 0..m {
            let v = std::f64::consts::TAU * j as f64 / m as f64;
            let r = big + small * v.cos();
            points.push([r * u.cos(), r * u.sin(), small * v.sin()]);
        }
    }
    let at = |i: usize, j: usize| (i % n) * m + j % m;
    let mut triangles = Vec::new();
    for i in 0..n {
        for j in 0..m {
            triangles.push([at(i, j), at(i + 1, j), at(i + 1, j + 1)]);
            triangles.push([at(i, j), at(i + 1, j + 1), at(i, j + 1)]);
        }
    }
    Mesh { points, triangles }
}

/// What a Boolean gave: its volume and lumps, or the words a user reads. A result with no
/// material reads as volume 0 in no lumps.
type Answer = Result<(f64, usize), String>;

/// The number of lumps: sets of faces joined through shared edges.
fn lumps(topology: &soliddraft_kernel_api::Topology) -> usize {
    let at: std::collections::BTreeMap<_, _> = topology.faces.iter().enumerate().map(|(i, f)| (f.id, i)).collect();
    let index = |id| at[&id];
    let mut parent: Vec<usize> = (0..topology.faces.len()).collect();
    fn root(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    for edge in &topology.edges {
        let faces: Vec<usize> = edge.faces.iter().map(|&f| index(f)).collect();
        for pair in faces.windows(2) {
            let (a, b) = (root(&mut parent, pair[0]), root(&mut parent, pair[1]));
            parent[a] = b;
        }
    }
    (0..parent.len()).filter(|&i| root(&mut parent, i) == i).count()
}

/// A closed, valid solid's volume and lumps.
fn measured(kernel: &dyn Kernel, body: soliddraft_kernel_api::BodyId) -> (f64, usize) {
    let check = kernel.validate(body).unwrap();
    assert!(check.valid, "{:?}", check.issues);
    assert_eq!(check.kind, BodyKind::Solid);
    (kernel.mass_properties(body).unwrap().volume.without_mark(), lumps(&kernel.topology(body).unwrap()))
}

fn import(doc: &mut Document, name: &str, mesh: &Mesh) {
    let preview = Preview::from_source(doc, name, mesh.stl(), ImportFormat::Mesh).unwrap();
    commit(doc, &preview, &Review::default()).unwrap();
}

/// A part holding mesh `a` as body 0 and mesh `b` as body 1, and their volumes.
fn part(a: &Mesh, b: &Mesh) -> (Document, f64, f64) {
    let mut doc = Document::new("Mesh Booleans", soliddraft_app::startup::kernel());
    import(&mut doc, "a.stl", a);
    doc.new_body();
    import(&mut doc, "b.stl", b);
    let volume = |doc: &Document, key: u32| {
        let body = doc.model().live_bodies().into_iter().find(|(k, _)| *k == key).unwrap().1;
        measured(doc.kernel().as_ref(), body).0
    };
    let (va, vb) = (volume(&doc, 0), volume(&doc, 1));
    (doc, va, vb)
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-9 * a.abs().max(b.abs()).max(1.0)
}

/// The volume identities on whatever built.
fn identities(va: f64, vb: f64, answers: &[Answer; 3]) {
    if let [Ok((union, _)), Ok((subtract, _)), Ok((intersect, _))] = answers {
        assert!(near(union + intersect, va + vb), "{union} + {intersect} against {va} + {vb}");
        assert!(near(subtract + intersect, va), "{subtract} + {intersect} against {va}");
    }
}

/// Union, subtract and intersect of `a` and `b` through the Combine command, each undone
/// before the next and each within the application's request allowance. A refusal leaves
/// the part as it was.
fn combined(a: &Mesh, b: &Mesh) -> [Answer; 3] {
    let (mut doc, va, vb) = part(a, b);
    let answers = OPERATIONS.map(|operation| {
        let before = doc.model().part_json();
        let allowance = soliddraft_kernel_catallax::APP_REQUEST_WORK;
        let (combined, work) =
            soliddraft_kernel_catallax::with_request_allowance(allowance, || doc.combine(0, 1, operation));
        assert!(!work.exhausted && work.used <= allowance, "{operation:?}: {work:?}");
        match combined {
            Ok(_) => {
                assert_eq!(doc.model().live_bodies().len(), 1, "{operation:?} consumes the tool");
                let body = doc.display_body().expect("the result reaches the viewport");
                assert!(doc.triangle_count() > 0);
                let answer = measured(doc.kernel().as_ref(), body);
                doc.undo().unwrap();
                Ok(answer)
            }
            Err(message) if message == NOTHING => {
                assert_eq!(doc.model().part_json(), before);
                Ok((0.0, 0))
            }
            Err(message) => {
                assert!(message.contains(TOUCHING), "{operation:?}: {message}");
                assert_eq!(doc.model().part_json(), before);
                Err(message)
            }
        }
    });
    identities(va, vb, &answers);
    answers
}

fn built(answer: &Answer) -> (f64, usize) {
    answer.clone().unwrap_or_else(|message| panic!("refused: {message}"))
}

fn exactly(answer: &Answer, volume: f64, pieces: usize) {
    let (v, l) = built(answer);
    assert!(near(v, volume) && l == pieces, "{v} in {l} lumps against {volume} in {pieces}");
}

/// M1: two sphere meshes in general position.
#[test]
fn m1_spheres_in_general_position() {
    let [u, s, i] = combined(&sphere([0.0; 3], 10.0, 8, 16), &sphere([6.3, 1.7, 0.9], 8.0, 8, 16));
    for answer in [&u, &s, &i] {
        assert_eq!(built(answer).1, 1);
    }
}

/// M2: box 0..2 and box 1..3 along x share four face planes.
#[test]
fn m2_boxes_sharing_face_planes() {
    let [u, s, i] = combined(&cuboid([0.0; 3], [2.0; 3]), &cuboid([1.0, 0.0, 0.0], [3.0, 2.0, 2.0]));
    exactly(&u, 12.0, 1);
    exactly(&s, 4.0, 1);
    exactly(&i, 4.0, 1);
}

/// M3 and M6: two 2 mm boxes face to face, whole and moved half a width.
#[test]
fn m3_m6_boxes_face_to_face() {
    let a = cuboid([0.0; 3], [2.0; 3]);
    for b in [cuboid([2.0, 0.0, 0.0], [4.0, 2.0, 2.0]), cuboid([1.0, 0.0, 2.0], [3.0, 2.0, 4.0])] {
        let [u, s, i] = combined(&a, &b);
        exactly(&u, 16.0, 1);
        exactly(&s, 8.0, 1);
        exactly(&i, 0.0, 0);
    }
}

/// M4: a 4 mm box with a pocket flush with its top, and a slot flush with its top and
/// two sides.
#[test]
fn m4_flush_pockets_and_slots() {
    let a = cuboid([0.0; 3], [4.0; 3]);
    for (tool, subtract, intersect) in
        [(cuboid([1.0, 1.0, 2.0], [3.0, 3.0, 4.0]), 56.0, 8.0), (cuboid([1.0, 0.0, 2.0], [3.0, 4.0, 4.0]), 48.0, 16.0)]
    {
        let [u, s, i] = combined(&a, &tool);
        exactly(&u, 64.0, 1);
        exactly(&s, subtract, 1);
        exactly(&i, intersect, 1);
    }
}

/// M5: a mesh with itself gives itself back, or nothing.
#[test]
fn m5_a_mesh_with_itself() {
    let cube = cuboid([0.0; 3], [4.0; 3]);
    let [u, s, i] = combined(&cube, &cube);
    exactly(&u, 64.0, 1);
    exactly(&s, 0.0, 0);
    exactly(&i, 64.0, 1);
    let ball = sphere([0.0; 3], 10.0, 8, 16);
    let (_, whole, _) = part(&ball, &ball);
    let [u, s, i] = combined(&ball, &ball);
    exactly(&u, whole, 1);
    exactly(&s, 0.0, 0);
    exactly(&i, whole, 1);
}

/// M7: a 32-sided prism through an 8 x 8 x 4 box, both caps flush with the box's faces.
#[test]
fn m7_a_prism_through_a_box_with_flush_caps() {
    let rod = prism_volume(32, 2.0, 4.0);
    let [u, s, i] = combined(&cuboid([-4.0, -4.0, 0.0], [4.0, 4.0, 4.0]), &prism(32, 2.0, 0.0, 4.0));
    exactly(&u, 256.0, 1);
    exactly(&s, 256.0 - rod, 1);
    exactly(&i, rod, 1);
}

/// M9: two sphere meshes of 19,800 triangles each, through the kernel calls an import and
/// Combine make. Each import, each Boolean and each result's display stays within the
/// application's request allowance of 100M work, and each result is a valid solid in one
/// lump. It reads no volumes: Catallax's exact mass properties of a Boolean's result take
/// about a minute even for M1's 224-triangle spheres in a debug build.
///
/// Left out of the default suite: even in a release build it takes about 25 minutes. Each
/// import takes about 130 s and the union about 530 s, though each uses under half the
/// allowance. Run it with
/// `cargo test --release -p soliddraft-app --test suite mesh_booleans:: -- --ignored m9`.
#[test]
#[ignore = "about 25 minutes even in a release build; run it with --release and --ignored"]
fn m9_large_sphere_meshes() {
    use soliddraft_kernel_catallax::{APP_REQUEST_WORK, with_request_allowance};
    let a = sphere([0.0; 3], 10.0, 100, 100);
    let b = sphere([7.0, 1.0, 0.5], 9.0, 100, 100).placed(0, [0.5, 0.0, 0.0]);
    assert_eq!(a.triangles.len(), 19_800);
    let kernel = soliddraft_app::startup::kernel();
    let within = |what: &str, used: u64, exhausted: bool| {
        assert!(!exhausted && used <= APP_REQUEST_WORK, "{what} used {used} work");
        eprintln!("{what}: {used} work");
    };
    let import = |mesh: &Mesh, name: &str| {
        let (body, work) = with_request_allowance(APP_REQUEST_WORK, || imported(kernel.as_ref(), mesh, name));
        within(name, work.used, work.exhausted);
        body
    };
    let (target, tool) = (import(&a, "a"), import(&b, "b"));
    for operation in OPERATIONS {
        let (result, work) = with_request_allowance(APP_REQUEST_WORK, || {
            kernel.boolean(&OpTag::new("combine"), operation, target, tool)
        });
        let body = result.unwrap_or_else(|error| panic!("{operation:?}: {error}")).body;
        within(&format!("{operation:?}"), work.used, work.exhausted);
        let (shown, work) = with_request_allowance(APP_REQUEST_WORK, || kernel.rendering(body, &Default::default()));
        assert!(!shown.unwrap().indices.is_empty(), "{operation:?} shows");
        within(&format!("{operation:?} display"), work.used, work.exhausted);
        let check = kernel.validate(body).unwrap();
        assert!(check.valid && check.kind == BodyKind::Solid, "{operation:?}: {:?}", check.issues);
        assert_eq!(lumps(&kernel.topology(body).unwrap()), 1, "{operation:?}");
        kernel.release(body).unwrap();
    }
}

/// M10: boxes that share only an edge. Their union touches itself along it, which no
/// solid can hold; the difference is the target, and they have nothing in common.
#[test]
fn m10_boxes_sharing_only_an_edge() {
    let [u, s, i] = combined(&cuboid([0.0; 3], [2.0; 3]), &cuboid([2.0, 2.0, 0.0], [4.0, 4.0, 2.0]));
    assert!(u.is_err());
    exactly(&s, 8.0, 1);
    exactly(&i, 0.0, 0);
}

/// A small seeded generator (xorshift64*), Catallax's, so the set is the same everywhere.
struct Seeded(u64);

impl Seeded {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: u64) -> i64 {
        (self.next() % n) as i64
    }
}

/// `mesh` read as the import command reads it, through the kernel call it makes.
fn imported(kernel: &dyn Kernel, mesh: &Mesh, name: &str) -> soliddraft_kernel_api::BodyId {
    let source = mesh.stl();
    let sha256 = soliddraft_model::sha256_hex(&source);
    let request = ImportStepRequest {
        source_solid: None,
        name,
        source: &source,
        sha256: &sha256,
        options: &ImportOptions::default(),
        decisions: &[],
        route: None,
        was_exact: false,
        numbering: None,
        pose: None,
    };
    kernel.import_source(ImportFormat::Mesh, &OpTag::new(format!("{name}.import")), &request).unwrap().bodies[0]
        .result
        .body
}

/// The three Booleans of `a` and `b` through the kernel call the Combine command makes,
/// with the same refusals. The set is too large to build a part for each pair.
fn through_the_kernel(kernel: &dyn Kernel, a: &Mesh, b: &Mesh) -> [Answer; 3] {
    let (target, tool) = (imported(kernel, a, "a"), imported(kernel, b, "b"));
    let (va, vb) = (measured(kernel, target).0, measured(kernel, tool).0);
    let answers = OPERATIONS.map(|operation| match kernel.boolean(&OpTag::new("combine"), operation, target, tool) {
        Ok(result) => {
            let answer = measured(kernel, result.body);
            kernel.release(result.body).unwrap();
            Ok(answer)
        }
        Err(soliddraft_kernel_api::KernelError::Unsupported(message)) if message.contains("nothing") => Ok((0.0, 0)),
        Err(error) => {
            let message = error.to_string();
            assert!(message.contains(TOUCHING), "{operation:?}: {message}");
            Err(message)
        }
    });
    for body in [target, tool] {
        kernel.release(body).unwrap();
    }
    identities(va, vb, &answers);
    answers
}

type Cells = std::collections::BTreeSet<[i64; 3]>;

/// Half-unit cells of an axis box given in half units.
fn cells(lo: [i64; 3], hi: [i64; 3]) -> Cells {
    let mut out = Cells::new();
    for x in lo[0]..hi[0] {
        for y in lo[1]..hi[1] {
            for z in lo[2]..hi[2] {
                out.insert([x, y, z]);
            }
        }
    }
    out
}

/// Whether the boundary of a union of cells is a manifold surface: round every vertex the
/// filled and the empty cells each stay joined through faces.
fn manifold(set: &Cells) -> bool {
    let mut vertices = std::collections::BTreeSet::new();
    for c in set {
        for i in 0..8 {
            vertices.insert(std::array::from_fn(|a| c[a] + (i >> a & 1)));
        }
    }
    vertices.iter().all(|v: &[i64; 3]| {
        let filled: Vec<bool> =
            (0..8).map(|i| set.contains(&std::array::from_fn(|a| v[a] - 1 + (i >> a & 1)))).collect();
        let joined = |want: bool| {
            let members: Vec<usize> = (0..8).filter(|&i| filled[i] == want).collect();
            let Some(&first) = members.first() else { return true };
            let (mut seen, mut stack) = (vec![first], vec![first]);
            while let Some(i) = stack.pop() {
                for a in 0..3 {
                    let j = i ^ (1 << a);
                    if filled[j] == want && !seen.contains(&j) {
                        seen.push(j);
                        stack.push(j);
                    }
                }
            }
            seen.len() == members.len()
        };
        joined(true) && joined(false)
    })
}

/// M8, boxes: 200 seeded pairs on a half-unit grid, the tool turned a quarter turn and
/// moved by half units, so faces often coincide. Each result is counted in half-unit
/// cells: its volume must match, and a refusal must be a result that touches itself.
#[test]
fn m8_generated_box_pairs_match_a_count_of_cells() {
    let kernel = soliddraft_app::startup::kernel();
    let mut rng = Seeded(0x6d65_7368_2d62_6f6f);
    let (mut built_count, mut refused) = (0, 0);
    for case in 0..200 {
        let lo = [0, 0, 0].map(|_: i64| rng.below(3));
        let a_hi = lo.map(|l| l + 1 + rng.below(5));
        let b_lo = [0, 0, 0].map(|_: i64| rng.below(3) - 1);
        let b_hi = b_lo.map(|l| l + 1 + rng.below(5));
        let turn = rng.below(4) as usize;
        let shift = [0, 0, 0].map(|_: i64| rng.below(7) - 1);
        let half = |v: [i64; 3]| v.map(|x| x as f64 / 2.0);
        let a = cuboid(half(lo), half(a_hi));
        let b = cuboid(half(b_lo), half(b_hi)).placed(turn, half(shift));
        let (p, q) = (turned(turn, b_lo), turned(turn, b_hi));
        let world_lo: [i64; 3] = std::array::from_fn(|i| p[i].min(q[i]) + shift[i]);
        let world_hi: [i64; 3] = std::array::from_fn(|i| p[i].max(q[i]) + shift[i]);
        let (ca, cb) = (cells(lo, a_hi), cells(world_lo, world_hi));
        let expected: [Cells; 3] = [
            ca.union(&cb).copied().collect(),
            ca.difference(&cb).copied().collect(),
            ca.intersection(&cb).copied().collect(),
        ];
        let answers = through_the_kernel(kernel.as_ref(), &a, &b);
        for (k, (answer, expected)) in answers.iter().zip(&expected).enumerate() {
            match answer {
                Ok((volume, _)) => {
                    assert!(manifold(expected), "case {case}, Boolean {k}: built a result that touches itself");
                    assert!(near(*volume, expected.len() as f64 / 8.0), "case {case}, Boolean {k}: {volume}");
                    built_count += 1;
                }
                Err(_) => {
                    assert!(!manifold(expected), "case {case}, Boolean {k}: refused a manifold result");
                    refused += 1;
                }
            }
        }
    }
    assert_eq!((built_count, refused), (589, 11));
}

/// The 100 seeded pairs of M8's mixed shapes, in order: boxes, octagonal prisms, sphere
/// meshes and torus meshes on the half-unit grid, the second placed by a quarter turn and
/// a move.
fn mixed_pairs() -> Vec<(Mesh, Mesh)> {
    let mut rng = Seeded(0x6d69_7865_642d_7365);
    let shape = |rng: &mut Seeded| -> Mesh {
        match rng.below(4) {
            0 => cuboid([0.0; 3], [0, 0, 0].map(|_: i64| (1 + rng.below(6)) as f64 / 2.0)),
            1 => {
                let r = (2 + rng.below(4)) as f64 / 2.0;
                let h = (1 + rng.below(6)) as f64 / 2.0;
                prism(8, r, 0.0, h)
            }
            2 => sphere([0.0; 3], (2 + rng.below(4)) as f64 / 2.0, 6, 12),
            _ => torus(2.0, 0.5 + rng.below(2) as f64 / 2.0, 12, 6),
        }
    };
    (0..100)
        .map(|_| {
            let a = shape(&mut rng);
            let b = shape(&mut rng);
            let turn = rng.below(4) as usize;
            let shift = [0, 0, 0].map(|_: i64| (rng.below(7) - 3) as f64 / 2.0);
            (a, b.placed(turn, shift))
        })
        .collect()
}

/// Catallax's seven refusals among the mixed pairs: the pair's number and the Boolean,
/// 0 union, 1 subtract, 2 intersect. Each is a result that touches itself.
const MIXED_REFUSED: [(usize, usize); 7] = [(13, 0), (21, 0), (27, 0), (35, 0), (35, 2), (59, 0), (98, 0)];

/// Runs the mixed pairs in `cases`: every built triple meets both volume identities, and
/// only the pairs and Booleans of [`MIXED_REFUSED`] are refused.
fn mixed(cases: std::ops::Range<usize>) {
    let kernel = soliddraft_app::startup::kernel();
    let pairs = mixed_pairs();
    let mut refused = Vec::new();
    for case in cases.clone() {
        let (a, b) = &pairs[case];
        let answers = through_the_kernel(kernel.as_ref(), a, b);
        refused.extend(answers.iter().enumerate().filter(|(_, answer)| answer.is_err()).map(|(k, _)| (case, k)));
    }
    let expected: Vec<_> = MIXED_REFUSED.iter().filter(|(case, _)| cases.contains(case)).copied().collect();
    assert_eq!(refused, expected);
}

/// M8, mixed shapes, in four tests of 25 pairs to keep each short in a debug build.
#[test]
fn m8_generated_mixed_pairs_0_to_24() {
    mixed(0..25);
}

#[test]
fn m8_generated_mixed_pairs_25_to_49() {
    mixed(25..50);
}

#[test]
fn m8_generated_mixed_pairs_50_to_74() {
    mixed(50..75);
}

#[test]
fn m8_generated_mixed_pairs_75_to_99() {
    mixed(75..100);
}

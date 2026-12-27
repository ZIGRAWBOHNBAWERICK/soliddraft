//! Random runs of tools: every step leaves a legal cage, keeps the ids, and can be undone
//! and done again to the same cage.

use proptest::prelude::*;
use soliddraft_form::{Axis, Cage, Edit, Num, Pull, Refusal, Selection};

/// An edit before it is known what cage it meets: picks are taken round the cage's size.
#[derive(Clone, Debug)]
struct Step {
    tool: u8,
    picks: [usize; 3],
    values: [i32; 3],
}

fn step() -> impl Strategy<Value = Step> {
    (0u8..10, prop::array::uniform3(0usize..1000), prop::array::uniform3(-40i32..40))
        .prop_map(|(tool, picks, values)| Step { tool, picks, values })
}

fn axis(pick: usize) -> Axis {
    [Axis::X, Axis::Y, Axis::Z][pick % 3]
}

fn edit(cage: &Cage, step: &Step) -> Edit {
    let [first, second, third] = step.picks;
    let value = step.values.map(|v| Num::round(f64::from(v) / 8.0).unwrap());
    let face = cage.faces()[first % cage.faces().len()];
    let corner = |k: usize| cage.point_ids()[face[k % 4] as usize];
    let select = Selection {
        points: vec![cage.point_ids()[second % cage.points().len()]],
        edges: if third % 2 == 0 { vec![[corner(third / 2), corner(third / 2 + 1)]] } else { Vec::new() },
        faces: if third % 3 == 0 { vec![cage.face_ids()[first % cage.faces().len()]] } else { Vec::new() },
    };
    match step.tool {
        0 => Edit::Move { select, by: value },
        1 => Edit::Turn {
            select,
            axis: std::array::from_fn(|i| if i == third % 3 { Num::ONE } else { Num::ZERO }),
            degrees: Num::from(step.values[0] * 3),
            about: None,
        },
        2 => Edit::Scale {
            select,
            factors: step.values.map(|v| Num::round(f64::from(v.unsigned_abs()) / 20.0).unwrap()),
            about: None,
        },
        3 => Edit::Place { point: cage.point_ids()[second % cage.points().len()], at: value },
        4 | 5 => Edit::PullOut {
            faces: [first, second].map(|pick| cage.face_ids()[pick % cage.faces().len()])[..1 + third % 2].to_vec(),
            by: if step.tool == 4 { Pull::Along(value[0]) } else { Pull::By(value) },
        },
        6 | 7 => Edit::AddLoop {
            edge: [corner(second), corner(second + 1)],
            at: Num::round(f64::from(step.values[0].unsigned_abs() % 39 + 1) / 40.0).unwrap(),
        },
        8 => Edit::Mirror { axis: axis(third), on: second % 4 != 0 },
        _ => Edit::Resize {
            body: [[-7.0, 9.0], [-8.0, 8.0], [0.5, 12.0]],
            to: std::array::from_fn(|i| (i == third % 3).then(|| Num::from(step.values[i].abs() + 1))),
        },
    }
}

fn start() -> impl Strategy<Value = Cage> {
    let sizes = prop::array::uniform3((1i32..60).prop_map(Num::from));
    prop_oneof![
        (sizes, prop::array::uniform3(1u32..4)).prop_map(|(size, divisions)| Cage::box_cage(size, divisions).unwrap()),
        (3u32..9, 1u32..3, 1u32..3).prop_map(|(around, wide, high)| {
            let (diameter, width, height) = (Num::from(60), Num::from(14), Num::from(10));
            Cage::ring(diameter, width, height, around, [wide, high]).unwrap()
        }),
    ]
}

fn text(cage: &Cage) -> String {
    serde_json::to_string(cage).unwrap()
}

/// A divided box sheared so that its faces stay flat and its corners are not square.
fn leaning(divisions: [u32; 3], lean: [i32; 2]) -> Cage {
    let size = [Num::from(40), Num::from(30), Num::from(20)];
    let mut cage = Cage::box_cage(size, divisions).unwrap();
    for (index, &id) in cage.point_ids().to_vec().iter().enumerate() {
        let [x, y, z] = cage.points()[index].map(Num::to_f64);
        let at =
            [x + z * f64::from(lean[0]) / 4.0, y + z * f64::from(lean[1]) / 4.0, z].map(|v| Num::round(v).unwrap());
        cage = cage.apply(&Edit::Place { point: id, at }).unwrap();
    }
    cage
}

fn unit_normal(cage: &Cage, face: usize) -> [f64; 3] {
    let [a, b, c, d] = cage.faces()[face].map(|p| cage.points()[p as usize].map(Num::to_f64));
    let (u, v): ([f64; 3], [f64; 3]) = (std::array::from_fn(|i| c[i] - a[i]), std::array::from_fn(|i| d[i] - b[i]));
    let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
    let length = n.iter().map(|v| v * v).sum::<f64>().sqrt();
    n.map(|v| v / length)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn no_pulled_face_moves_less_than_the_distance(
        divisions in prop::array::uniform3(1u32..3),
        lean in prop::array::uniform2(-4i32..5),
        chosen in prop::collection::vec(any::<bool>(), 24),
        distance in 1i32..15,
    ) {
        let cage = leaning(divisions, lean);
        let picked: Vec<usize> = (0..cage.faces().len()).filter(|&f| chosen[f % chosen.len()]).collect();
        prop_assume!(!picked.is_empty() && picked.len() < cage.faces().len());
        let faces = picked.iter().map(|&f| cage.face_ids()[f]).collect();
        let by = Pull::Along(Num::from(distance));
        let after = cage.apply(&Edit::PullOut { faces, by }).unwrap();
        for &face in &picked {
            let normal = unit_normal(&cage, face);
            for k in 0..4 {
                let from = cage.points()[cage.faces()[face][k] as usize].map(Num::to_f64);
                let to = after.points()[after.faces()[face][k] as usize].map(Num::to_f64);
                let gone: f64 = (0..3).map(|i| (to[i] - from[i]) * normal[i]).sum();
                prop_assert!(gone > f64::from(distance) - 0.002, "face {face}: {gone}");
                // Square corners, and boxes leaning one way, meet their planes exactly.
                if lean[0] == 0 || lean[1] == 0 {
                    prop_assert!(gone < f64::from(distance) + 0.002, "face {face}: {gone}");
                }
            }
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(384))]

    #[test]
    fn tools_keep_the_cage_legal_and_undo_exactly(
        cage in start(),
        mirrors in prop::array::uniform3(any::<bool>()),
        steps in prop::collection::vec(step(), 1..14),
    ) {
        let mut cage = cage;
        for (pick, on) in mirrors.into_iter().enumerate() {
            // A ring with an odd number of steps has no mirror in x.
            if on && let Ok(kept) = cage.apply(&Edit::Mirror { axis: axis(pick), on }) {
                cage = kept;
            }
        }
        let mut history = Vec::new();
        for step in &steps {
            let edit = edit(&cage, step);
            let before = text(&cage);
            let after = match cage.apply(&edit) {
                Ok(after) => after,
                Err(refusal) => {
                    // An edit is refused for what it asks, never because a tool built a
                    // broken cage. A pull can ask for too many faces at a point, and a
                    // mirror can be asked of two sides that differ.
                    let asked = match &refusal {
                        Refusal::Edit(_) => true,
                        Refusal::PointFaces { .. } => matches!(edit, Edit::PullOut { .. }),
                        Refusal::Mirror { .. } => matches!(edit, Edit::Mirror { on: true, .. }),
                        _ => false,
                    };
                    prop_assert!(asked, "{:?}: {}", &edit, refusal);
                    continue;
                }
            };
            // Reading the file checks every rule again, mirrors included.
            let read: Cage = serde_json::from_str(&text(&after)).unwrap();
            prop_assert_eq!(&read, &after, "{:?}", &edit);
            let mirrored = cage.mirrors().len();
            if !matches!(edit, Edit::Mirror { .. }) {
                prop_assert_eq!(after.mirrors().len(), mirrored);
            }
            for (old, new) in [
                (cage.point_ids(), after.point_ids()),
                (cage.face_ids(), after.face_ids()),
            ] {
                prop_assert_eq!(&new[..old.len()], old);
                prop_assert!(new[old.len()..].iter().all(|&id| id >= cage.next_id()));
            }
            prop_assert_eq!(&text(&cage), &before);
            history.push((before, edit, text(&after)));
            cage = after;
        }
        // Undo to each earlier cage, and do the edit again.
        for (before, edit, after) in history.iter().rev() {
            let undone: Cage = serde_json::from_str(before).unwrap();
            prop_assert_eq!(&text(&undone.apply(edit).unwrap()), after);
        }
    }
}

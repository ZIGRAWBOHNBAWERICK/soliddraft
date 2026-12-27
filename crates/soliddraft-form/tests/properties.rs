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

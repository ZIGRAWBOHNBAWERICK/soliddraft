//! The tools on real shapes, and what the cage refuses.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};
use soliddraft_form::{Axis, Cage, Edit, Num, Point, Pull, Refusal, Selection};

fn num(text: &str) -> Num {
    Num::parse(text).unwrap()
}

fn point(x: &str, y: &str, z: &str) -> Point {
    [num(x), num(y), num(z)]
}

fn cube(side: &str) -> Cage {
    Cage::box_cage(point(side, side, side), [1, 1, 1]).unwrap()
}

/// A cage given as points and faces, without ids.
#[derive(serde::Deserialize)]
struct Plain {
    points: Vec<[f64; 3]>,
    faces: Vec<[usize; 4]>,
}

impl Plain {
    fn at(&self, index: usize) -> Point {
        self.points[index].map(|v| Num::round(v).unwrap())
    }
}

fn wanted(name: &str) -> Plain {
    let mut all: BTreeMap<String, Plain> = serde_json::from_str(include_str!("data/cages.json")).unwrap();
    all.remove(name).unwrap()
}

/// The faces as corner positions, each read from its least corner.
fn shape(faces: impl Iterator<Item = [Point; 4]>) -> BTreeSet<[Point; 4]> {
    faces
        .map(|mut face| {
            let first = (0..4).min_by_key(|&k| face[k]).unwrap();
            face.rotate_left(first);
            face
        })
        .collect()
}

fn same_shape(cage: &Cage, wanted: &Plain) {
    assert_eq!(cage.faces().len(), wanted.faces.len());
    assert_eq!(cage.points().len(), wanted.points.len());
    let made = cage.faces().iter().map(|f| f.map(|p| cage.points()[p as usize]));
    assert_eq!(shape(made), shape(wanted.faces.iter().map(|f| f.map(|p| wanted.at(p)))));
}

/// Which point of `wanted` each point of `cage` is, joined the same way round. The two
/// are matched face by face from a first pair, over every choice of that pair.
fn matching(cage: &Cage, wanted: &Plain) -> Vec<usize> {
    let mut beside = BTreeMap::new();
    for face in &wanted.faces {
        for k in 0..4 {
            beside.insert((face[k], face[(k + 1) % 4]), *face);
        }
    }
    for seed in &wanted.faces {
        'turns: for turn in 0..4 {
            let mut image = vec![None; cage.points().len()];
            let mut taken = BTreeSet::new();
            let mut todo = vec![(cage.faces()[0], {
                let mut face = *seed;
                face.rotate_left(turn);
                face
            })];
            let mut done = BTreeSet::new();
            while let Some((mine, theirs)) = todo.pop() {
                if !done.insert(mine) {
                    continue;
                }
                for (&mine, &theirs) in mine.iter().zip(&theirs) {
                    let p = mine as usize;
                    match image[p] {
                        Some(q) if q != theirs => continue 'turns,
                        Some(_) => {}
                        None if !taken.insert(theirs) => continue 'turns,
                        None => image[p] = Some(theirs),
                    }
                }
                for k in 0..4 {
                    let (a, b) = (mine[k], mine[(k + 1) % 4]);
                    let other = cage
                        .faces()
                        .iter()
                        .find_map(|f| (0..4).find(|&i| f[i] == b && f[(i + 1) % 4] == a).map(|i| (*f, i)));
                    let Some((mine_other, i)) = other else {
                        continue 'turns;
                    };
                    let Some(&their_other) = beside.get(&(theirs[(k + 1) % 4], theirs[k])) else {
                        continue 'turns;
                    };
                    let j = their_other.iter().position(|&q| q == theirs[(k + 1) % 4]).unwrap();
                    let mut aligned = their_other;
                    aligned.rotate_left((j + 4 - i) % 4);
                    todo.push((mine_other, aligned));
                }
            }
            return image.into_iter().map(Option::unwrap).collect();
        }
    }
    panic!("the cages are not joined the same way");
}

/// Types every point of the cage to where the wanted cage has it.
fn placed(mut cage: Cage, wanted: &Plain) -> Cage {
    assert_eq!(cage.points().len(), wanted.points.len());
    let image = matching(&cage, wanted);
    for (index, &id) in cage.point_ids().to_vec().iter().enumerate() {
        let at = wanted.at(image[index]);
        cage = cage.apply(&Edit::Place { point: id, at }).unwrap();
    }
    cage
}

/// The palm stone is a box whose smooth body is 110 by 66 by 56. A cube cage's body
/// reaches 68/81 of the way to its faces: the limit of the middle of a face under
/// Catmull-Clark.
#[test]
fn palm_stone_by_its_overall_size() {
    let cage = cube("100");
    let reach = 50.0 * 68.0 / 81.0;
    let cage = cage
        .apply(&Edit::Resize { body: [[-reach, reach]; 3], to: [Some(num("110")), Some(num("66")), Some(num("56"))] })
        .unwrap();
    same_shape(&cage, &wanted("palm stone"));
}

#[test]
fn three_way_joint_by_pulling_out_of_a_cube() {
    let mut cage = cube("40");
    cage = cage
        .apply(&Edit::Move {
            select: Selection { points: cage.point_ids().to_vec(), ..Selection::default() },
            by: point("20", "20", "20"),
        })
        .unwrap();
    for axis in 0..3 {
        // The face of the first cube that looks along this axis.
        let face = (0..cage.faces().len())
            .find(|&f| {
                cage.faces()[f].iter().all(|&p| cage.points()[p as usize][axis] == num("40"))
                    && cage.faces()[f].iter().all(|&p| {
                        let at = cage.points()[p as usize];
                        at.iter().all(|&v| v <= num("40"))
                    })
            })
            .unwrap();
        let id = cage.face_ids()[face];
        cage = cage.apply(&Edit::PullOut { faces: vec![id], by: Pull::Along(num("40")) }).unwrap();
    }
    same_shape(&cage, &wanted("joint"));
}

#[test]
fn grip_and_pod_from_divided_boxes() {
    for (name, divisions) in [("grip", [2, 2, 6]), ("pod", [4, 2, 2])] {
        let wanted = wanted(name);
        let cage = Cage::box_cage(point("100", "50", "50"), divisions).unwrap();
        let cage = placed(cage, &wanted);
        same_shape(&cage, &wanted);
        // Both are the same on the two sides of y = 0, so the mirror can be kept from here.
        cage.apply(&Edit::Mirror { axis: Axis::Y, on: true }).unwrap();
    }
}

#[test]
fn ring_has_four_faces_at_every_point_and_all_three_mirrors() {
    let mut cage = Cage::ring(num("80"), num("20"), num("12"), 8, [2, 1]).unwrap();
    assert_eq!((cage.points().len(), cage.faces().len()), (48, 48));
    for axis in [Axis::X, Axis::Y, Axis::Z] {
        cage = cage.apply(&Edit::Mirror { axis, on: true }).unwrap();
    }
    let edge = [cage.point_ids()[0], cage.point_ids()[1]];
    // Across the bottom of the section: the loop goes all round the ring, and so does its
    // image in z across the top.
    let cage = cage.apply(&Edit::AddLoop { edge, at: num("0.25") }).unwrap();
    assert_eq!(cage.points().len(), 48 + 2 * 8);
    // The loop across the loops now goes round a section with one more step on each.
    assert_eq!(cage.edge_loop([edge[0], 49]).len(), 2 * (3 + 1));
}

#[test]
fn a_loop_splits_its_strip_and_the_first_corner_keeps_the_face() {
    let cage = cube("40");
    let face = cage.faces()[0];
    let [a, b] = [face[0], face[1]].map(|p| cage.point_ids()[p as usize]);
    let cut = cage.apply(&Edit::AddLoop { edge: [a, b], at: num("0.25") }).unwrap();
    assert_eq!((cut.points().len(), cut.faces().len()), (12, 10));
    let kept = cut.faces()[cut.face_index(cage.face_ids()[0]).unwrap()];
    assert_eq!(kept[0], face[0]);
    assert_eq!(cut.edge_loop([9, 10]).len(), 4);
}

#[test]
fn a_mirror_moves_both_sides() {
    let cage = Cage::box_cage(point("40", "40", "40"), [2, 1, 1])
        .unwrap()
        .apply(&Edit::Mirror { axis: Axis::X, on: true })
        .unwrap();
    let at = |cage: &Cage, p: Point| cage.points().iter().position(|&q| q == p);
    let move_at = |cage: &Cage, points: &[Point], by: Point| {
        let points = points.iter().map(|&p| cage.point_ids()[at(cage, p).unwrap()]).collect();
        let select = Selection { points, ..Selection::default() };
        cage.apply(&Edit::Move { select, by }).unwrap()
    };
    // One side's corner: its image does the mirrored thing.
    let moved = move_at(&cage, &[point("20", "20", "20")], point("5", "1", "0"));
    assert!(at(&moved, point("25", "21", "20")).is_some());
    assert!(at(&moved, point("-25", "21", "20")).is_some());
    // Both sides together, or a point on the plane: nothing crosses it.
    let pair = [point("20", "20", "20"), point("-20", "20", "20")];
    let moved = move_at(&cage, &pair, point("5", "1", "0"));
    assert!(at(&moved, point("20", "21", "20")).is_some());
    assert!(at(&moved, point("-20", "21", "20")).is_some());
    let moved = move_at(&cage, &[point("0", "20", "20")], point("5", "1", "0"));
    assert!(at(&moved, point("0", "21", "20")).is_some());
}

fn written(cage: &Cage) -> Value {
    serde_json::to_value(cage).unwrap()
}

#[test]
fn the_file_form_is_the_shared_one_and_each_rule_refuses() {
    let cage = cube("2").apply(&Edit::Mirror { axis: Axis::X, on: true }).unwrap();
    let file = written(&cage);
    assert_eq!(file["form"], 1);
    assert_eq!(file["points"][0], json!(["-1", "-1", "1"]));
    assert_eq!(file["next_id"], 9);
    assert_eq!(file["mirror"][0]["axis"], "x");
    assert_eq!(serde_json::from_value::<Cage>(file.clone()).unwrap(), cage);

    let refused = |change: &dyn Fn(&mut Value)| {
        let mut file = file.clone();
        change(&mut file);
        serde_json::from_value::<Cage>(file).unwrap_err().to_string()
    };
    let open = refused(&|file| {
        file["faces"].as_array_mut().unwrap().pop();
        file["face_ids"].as_array_mut().unwrap().pop();
        file.as_object_mut().unwrap().remove("mirror");
    });
    assert!(open.starts_with("The cage is not one closed body"), "{open}");
    let triangle = refused(&|file| {
        file["faces"][2].as_array_mut().unwrap().pop();
    });
    assert!(triangle.starts_with("A face takes four different points: see face 3."));
    let pillow = refused(&|file| {
        *file = json!({
            "form": 1,
            "points": [["0","0","0"], ["1","0","0"], ["1","1","0"], ["0","1","0"]],
            "point_ids": [1, 2, 3, 4],
            "faces": [[0, 1, 2, 3], [0, 3, 2, 1]],
            "face_ids": [1, 2],
            "next_id": 5
        });
    });
    assert!(pillow.starts_with("Three to eight faces meet at a point"), "{pillow}");
    let lopsided = refused(&|file| file["points"][0][0] = json!("-1.5"));
    assert!(lopsided.starts_with("The two sides of the mirror do not match"));
    assert!(refused(&|file| file["creases"] = json!([])).contains("unknown field"));
}

fn has(cage: &Cage, x: &str, y: &str, z: &str) -> bool {
    cage.points().contains(&point(x, y, z))
}

fn id_at(cage: &Cage, x: &str, y: &str, z: &str) -> u32 {
    let position = cage.points().iter().position(|&p| p == point(x, y, z)).unwrap();
    cage.point_ids()[position]
}

fn points(ids: Vec<u32>) -> Selection {
    Selection { points: ids, ..Selection::default() }
}

/// The ids of the faces that lie flat where the coordinate on `axis` has this value.
fn faces_at(cage: &Cage, axis: usize, value: &str) -> Vec<u32> {
    (0..cage.faces().len())
        .filter(|&f| cage.faces()[f].iter().all(|&p| cage.points()[p as usize][axis] == num(value)))
        .map(|f| cage.face_ids()[f])
        .collect()
}

fn pulled(cage: &Cage, faces: Vec<u32>, by: Pull) -> Cage {
    cage.apply(&Edit::PullOut { faces, by }).unwrap()
}

#[test]
fn faces_that_point_opposite_ways_are_pushed_apart() {
    let cage = Cage::box_cage(point("40", "40", "40"), [2, 2, 2]).unwrap();
    let on = |cage: &Cage, side: &str| {
        let corner = |p: &u32| cage.points()[*p as usize][0] == num(side);
        let faces = cage.faces().iter().zip(cage.face_ids());
        faces.filter(|(face, _)| face.iter().all(corner)).map(|(_, id)| *id).collect::<Vec<u32>>()
    };
    let both = [on(&cage, "-20"), on(&cage, "20")].concat();
    let wide = cage.apply(&Edit::PushOut { faces: both, by: num("5") }).unwrap();
    assert_eq!((wide.faces().len(), wide.points().len()), (cage.faces().len(), cage.points().len()));
    assert_eq!((on(&wide, "-25").len(), on(&wide, "25").len()), (4, 4));
    // All of them at once: every side goes out by as much, which pulling out cannot do.
    let all = cage.face_ids().to_vec();
    let grown = cage.apply(&Edit::PushOut { faces: all.clone(), by: num("5") }).unwrap();
    assert!(has(&grown, "25", "25", "25") && has(&grown, "-25", "0", "0"));
    assert!(cage.apply(&Edit::PullOut { faces: all, by: Pull::Along(num("5")) }).is_err());
    // A kept mirror stays exact, and one side brings the other.
    let kept = cage.apply(&Edit::Mirror { axis: Axis::X, on: true }).unwrap();
    let one = kept.apply(&Edit::PushOut { faces: on(&kept, "20"), by: num("5") }).unwrap();
    assert_eq!((on(&one, "-25").len(), on(&one, "25").len()), (4, 4));
}

#[test]
fn a_loop_lands_where_it_is_asked() {
    let cage = cube("40");
    let ends = [id_at(&cage, "-20", "-20", "-20"), id_at(&cage, "20", "-20", "-20")];
    let cut = cage.apply(&Edit::AddLoop { edge: ends, at: num("0.25") }).unwrap();
    for (y, z) in [("-20", "-20"), ("20", "-20"), ("-20", "20"), ("20", "20")] {
        assert!(has(&cut, "-10", y, z));
    }
    // With the mirror the loop comes on both sides.
    let both = cage
        .apply(&Edit::Mirror { axis: Axis::X, on: true })
        .unwrap()
        .apply(&Edit::AddLoop { edge: ends, at: num("0.25") })
        .unwrap();
    assert_eq!(both.points().len(), 16);
    assert!(has(&both, "-10", "20", "20") && has(&both, "10", "20", "20"));
}

#[test]
fn turn_and_scale_land_where_they_are_asked() {
    let cage = cube("40");
    let corner = id_at(&cage, "20", "20", "20");
    // Counter-clockwise seen from above: cos 30 and sin 30 of (20, 20).
    let turned = cage
        .apply(&Edit::Turn {
            select: points(vec![corner]),
            axis: point("0", "0", "1"),
            degrees: num("30"),
            about: Some(point("0", "0", "0")),
        })
        .unwrap();
    assert!(has(&turned, "7.321", "27.321", "20"));
    let top = Selection { faces: faces_at(&cage, 2, "20"), ..Selection::default() };
    let scaled = cage.apply(&Edit::Scale { select: top, factors: point("0.5", "0.25", "1"), about: None }).unwrap();
    assert!(has(&scaled, "10", "5", "20") && has(&scaled, "-10", "-5", "20"));
    assert!(has(&scaled, "20", "20", "-20"));
}

/// Two mirrors together keep the turn about the third axis, which a move would not.
#[test]
fn a_turn_under_two_mirrors_keeps_what_both_sides_can_make() {
    let mut cage = Cage::box_cage(point("40", "40", "40"), [2, 2, 1]).unwrap();
    for axis in [Axis::X, Axis::Y] {
        cage = cage.apply(&Edit::Mirror { axis, on: true }).unwrap();
    }
    let opposite = vec![id_at(&cage, "20", "20", "20"), id_at(&cage, "-20", "-20", "20")];
    let turned = cage
        .apply(&Edit::Turn { select: points(opposite), axis: point("0", "0", "1"), degrees: num("10"), about: None })
        .unwrap();
    for (x, y) in [("16.223", "23.169"), ("-16.223", "23.169"), ("16.223", "-23.169"), ("-16.223", "-23.169")] {
        assert!(has(&turned, x, y, "20"), "{x} {y}");
    }
}

#[test]
fn a_pull_by_a_distance_takes_every_face_that_far_along_its_own_normal() {
    let cube = cube("40");
    // Two sides facing each other and the one between them.
    let three = [faces_at(&cube, 0, "20"), faces_at(&cube, 1, "20"), faces_at(&cube, 0, "-20")].concat();
    let out = pulled(&cube, three, Pull::Along(num("10")));
    assert!(has(&out, "30", "30", "20") && has(&out, "-30", "30", "-20"));
    assert!(has(&out, "30", "-20", "20") && has(&out, "-30", "-20", "-20"));
    // Everything but the top: the body grows on five sides.
    let five = [
        faces_at(&cube, 0, "20"),
        faces_at(&cube, 0, "-20"),
        faces_at(&cube, 1, "20"),
        faces_at(&cube, 1, "-20"),
        faces_at(&cube, 2, "-20"),
    ]
    .concat();
    let out = pulled(&cube, five, Pull::Along(num("10")));
    assert!(has(&out, "30", "30", "-30") && has(&out, "-30", "-30", "-30") && has(&out, "30", "30", "20"));
    // A band all round, which points no one way.
    let band =
        [faces_at(&cube, 0, "20"), faces_at(&cube, 0, "-20"), faces_at(&cube, 1, "20"), faces_at(&cube, 1, "-20")]
            .concat();
    let out = pulled(&cube, band, Pull::Along(num("10")));
    assert!(has(&out, "30", "30", "-20") && has(&out, "-30", "-30", "20"));
    // By a vector everything moves together.
    let out = pulled(&cube, faces_at(&cube, 2, "20"), Pull::By(point("1", "2", "3")));
    assert!(has(&out, "21", "22", "23") && has(&out, "-19", "-18", "23"));
}

#[test]
fn a_mirror_does_not_change_where_a_pulled_face_goes() {
    let cage = Cage::box_cage(point("40", "40", "40"), [2, 1, 1]).unwrap();
    let end = faces_at(&cage, 0, "20");
    let top_on_that_side = faces_at(&cage, 2, "20")
        .into_iter()
        .filter(|&id| {
            let face = cage.faces()[cage.face_index(id).unwrap()];
            face.iter().any(|&p| cage.points()[p as usize][0] == num("20"))
        })
        .collect::<Vec<_>>();
    let pick = [end, top_on_that_side].concat();
    let plain = pulled(&cage, pick.clone(), Pull::Along(num("10")));
    assert!(has(&plain, "30", "20", "30") && has(&plain, "30", "20", "-20") && has(&plain, "0", "20", "30"));
    let mirrored = cage.apply(&Edit::Mirror { axis: Axis::X, on: true }).unwrap();
    let both = pulled(&mirrored, pick, Pull::Along(num("10")));
    for x in ["30", "-30"] {
        assert!(has(&both, x, "20", "30") && has(&both, x, "20", "-20"));
    }
    assert!(has(&both, "0", "20", "30"));
}

#[test]
fn a_size_that_rounds_to_nothing_is_refused() {
    let tiny = point("0.0004", "0.0004", "0.0004");
    assert!(matches!(Cage::box_cage(tiny, [1, 1, 1]), Err(Refusal::Edit(_))));
    assert!(matches!(Cage::ring(num("10.0001"), num("10"), num("5"), 8, [1, 1]), Err(Refusal::Edit(_))));
    let cage = cube("40");
    let resize = Edit::Resize { body: [[-20.0, 20.0]; 3], to: [Some(num("0.0001")), None, None] };
    assert!(matches!(cage.apply(&resize), Err(Refusal::Edit(_))));
    let edge = [id_at(&cage, "-20", "-20", "-20"), id_at(&cage, "20", "-20", "-20")];
    let at_the_end = Edit::AddLoop { edge, at: num("0.000000001") };
    assert!(matches!(cage.apply(&at_the_end), Err(Refusal::Edit(_))));
}

/// Bounds read off a surface carry noise, and the cage must stay the same on both sides.
#[test]
fn a_resize_from_noisy_bounds_keeps_a_symmetric_cage_symmetric() {
    for steps in 1..200 {
        let size = Num::round(f64::from(steps) / 1000.0 + 0.067).unwrap();
        let resize = Edit::Resize {
            body: [[-4.197_530_864_2 - 1e-13, 4.197_530_864_2], [-4.0, 4.0], [-4.0, 4.0]],
            to: [Some(size), None, None],
        };
        let resized = cube("10").apply(&resize).unwrap();
        let mirror = Edit::Mirror { axis: Axis::X, on: true };
        assert!(resized.apply(&mirror).is_ok(), "{size}");
    }
}

#[test]
fn reading_a_file_gives_the_refusal_with_its_code_and_ids() {
    let cage = cube("2").apply(&Edit::Mirror { axis: Axis::X, on: true }).unwrap();
    assert_eq!(Cage::from_json(&cage.to_json()), Ok(cage.clone()));
    let file = written(&cage);
    let read = |change: &dyn Fn(&mut Value)| {
        let mut file = file.clone();
        change(&mut file);
        Cage::from_json(&file.to_string())
    };
    let triangle = read(&|file| {
        file["faces"][2].as_array_mut().unwrap().pop();
    })
    .unwrap_err();
    assert_eq!((triangle.code(), &triangle), (Some("form.face-sides"), &Refusal::FaceSides { faces: vec![3] }));
    let open = read(&|file| {
        file["faces"].as_array_mut().unwrap().pop();
        file["face_ids"].as_array_mut().unwrap().pop();
        file.as_object_mut().unwrap().remove("mirror");
    })
    .unwrap_err();
    assert_eq!(open.code(), Some("form.not-closed"));
    // Pairs that disagree, and points left out of every pair.
    let twice = read(&|file| file["mirror"][0]["points"] = json!([[0, 1], [0, 2]])).unwrap_err();
    assert_eq!(twice.code(), Some("form.mirror"));
    assert_eq!(twice, Refusal::Mirror { points: (1..=8).collect() });
    let some = read(&|file| {
        file["mirror"][0]["points"].as_array_mut().unwrap().truncate(2);
    })
    .unwrap_err();
    assert!(matches!(&some, Refusal::Mirror { points } if points.len() == 4), "{some:?}");
    // A longer decimal is rounded to the grid; a length too large says so.
    let long = read(&|file| {
        file.as_object_mut().unwrap().remove("mirror");
        file["points"][0][0] = json!("-1.0000000000000002");
        file["points"][0][1] = json!("-33.333333333333333e-2");
    })
    .unwrap();
    assert_eq!(long.points()[0][..2], [num("-1"), num("-0.333333333")]);
    let far = read(&|file| file["points"][0][0] = json!("2e7")).unwrap_err();
    assert!(far.to_string().contains("more than ten million millimetres"), "{far}");
}

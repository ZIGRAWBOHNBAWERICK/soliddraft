//! Opposite-hand parts: every configuration is mirrored with the bodies it has, and an
//! opposite hand has an opposite hand of its own.

use std::sync::Arc;

use soliddraft_kernel_api::Kernel;
use soliddraft_kernel_catallax::CatallaxKernel;
use soliddraft_model::{
    BuiltinShape, Command, DatumPlane, Document, EndCondition, ExtrudeFeature, ExtrudeOp, FeatureId, FeatureKind,
    ProfileSource,
};

fn kernel() -> Arc<dyn Kernel> {
    Arc::new(CatallaxKernel::new())
}

/// The opposite hand of `bytes`, as it opens from its file.
fn opposite(bytes: &[u8]) -> Document {
    let made = Document::opposite_hand(bytes, kernel(), "source.dwprt", None).unwrap();
    let back = Document::from_bytes(&made.to_bytes().unwrap(), kernel()).unwrap();
    assert_eq!(back.part_json(), made.part_json());
    assert!(!back.edited_since_made());
    back
}

/// Each body's volume and centre x, in body order.
fn bodies(doc: &Document) -> Vec<(f64, f64)> {
    let round = |v: f64| (v * 1e6).round() / 1e6 + 0.0;
    let mass = |body| doc.kernel().mass_properties(body).unwrap();
    doc.live_bodies()
        .into_iter()
        .map(|(_, b)| (round(mass(b).volume.without_mark()), round(mass(b).centroid.x)))
        .collect()
}

fn add(doc: &mut Document, body: u32, width: f64, depth: f64) -> FeatureId {
    let shape = BuiltinShape::Rectangle { width, height: 10.0 };
    let kind = FeatureKind::Extrude(ExtrudeFeature {
        profile: ProfileSource::Shape { datum: DatumPlane::Right, shape },
        operation: ExtrudeOp::Boss,
        end: EndCondition::Blind { depth },
        reverse: false,
        options: Default::default(),
    });
    let command = Command::AddFeatureInBody { body, kind, via_assistant: false, position: None };
    doc.execute(command).unwrap().created.unwrap()
}

/// Review 3: a part with named configurations, one of them with a body the others lack.
#[test]
fn every_configuration_of_a_part_is_mirrored() {
    let main = include_bytes!("fixtures/main-configured.dwprt");
    let mut source = Document::from_bytes(main, kernel()).unwrap();
    let mut mirrored = opposite(main);
    let configurations = source.configuration_names();
    assert!(configurations.len() > 1);
    for (id, name) in configurations {
        source.show_configuration(&id).unwrap();
        mirrored.show_configuration(&id).unwrap();
        let wanted: Vec<_> = bodies(&source).into_iter().map(|(volume, x)| (volume, 0.0 - x)).collect();
        assert_eq!(bodies(&mirrored), wanted, "{name}");
    }

    // Two bodies along +X, 10 and 20 long; the second only in Both.
    let mut part = Document::new("Part", kernel());
    add(&mut part, 0, 10.0, 10.0);
    let second = add(&mut part, 1, 4.0, 20.0);
    part.execute(Command::AddConfiguration { name: "Both".into() }).unwrap();
    part.execute(Command::SetSuppressed { id: second, suppressed: true }).unwrap();
    part.execute(Command::ActivateConfiguration { name: "Both".into() }).unwrap();
    part.execute(Command::SetSuppressed { id: second, suppressed: false }).unwrap();
    part.execute(Command::ActivateConfiguration { name: "Default".into() }).unwrap();
    assert_eq!(bodies(&part), [(1000.0, 5.0)]);
    let mut mirrored = opposite(&part.to_bytes().unwrap());
    assert_eq!(bodies(&mirrored), [(1000.0, -5.0)]);
    mirrored.execute(Command::ActivateConfiguration { name: "Both".into() }).unwrap();
    assert_eq!(bodies(&mirrored), [(1000.0, -5.0), (800.0, -10.0)]);
}

/// Review 4: mirrored twice, the part is where it started.
#[test]
fn an_opposite_hand_has_an_opposite_hand() {
    let mut part = Document::new("Part", kernel());
    add(&mut part, 0, 10.0, 10.0);
    let once = opposite(&part.to_bytes().unwrap());
    assert_eq!(bodies(&once), [(1000.0, -5.0)]);
    let twice = opposite(&once.to_bytes().unwrap());
    assert_eq!(bodies(&twice), [(1000.0, 5.0)]);
    assert_eq!(twice.opposite_of().unwrap().document, once.id());
}

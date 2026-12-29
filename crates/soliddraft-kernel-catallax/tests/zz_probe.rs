#![allow(missing_docs, unused)]
use catallax_import::tolerant::opened::{self, BodyView};
use catallax_numbers::Decider;
#[test]
fn zz() {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../");
    let mut files = vec!["crates/soliddraft-app/tests/data/bored-block.step".to_owned()];
    for dir in ["site/parts", "ci/fixtures/import", "crates/soliddraft-app/tests/data"] {
        for entry in std::fs::read_dir(format!("{root}{dir}")).unwrap() {
            let name = entry.unwrap().file_name().into_string().unwrap();
            if name.ends_with(".step") {
                files.push(format!("{dir}/{name}"));
            }
        }
    }
    for name in files {
        let bytes = std::fs::read(format!("{root}{name}")).unwrap();
        let sha = catallax_import::sha256_hex(&bytes);
        let step = catallax_recipe::StepId::new("s").unwrap();
        let mut o = match opened::open_step(&bytes, &sha, &step, Default::default(), &mut Decider::default()) {
            Ok(o) => o,
            Err(e) => {
                println!("ZZ {name}: OPEN {e:?}");
                continue;
            }
        };
        for i in 0..o.bodies().len().min(3) {
            let b = &o.bodies()[i];
            println!(
                "ZZ {name} {i}: {:?} approx {} left {} moved {} certified {} checked {:?}",
                b.tier(),
                b.approximate(),
                b.proof_left(),
                b.moved().len(),
                matches!(o.body(i), Some(BodyView::Certified { .. })),
                b.checked_refusal()
            );
            if name.contains("bored-block") {
                println!("ZZ   {:?}", b.changes());
            }
            if b.proof_left() {
                let r = o.prove(i, &mut Decider::default());
                println!("ZZ   prove {r:?} {:?}", o.bodies()[i].tier());
            }
        }
    }
}

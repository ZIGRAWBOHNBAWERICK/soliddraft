#![allow(missing_docs, unused)]
use catallax_import::tolerant::opened::{self, BodyView};
use catallax_numbers::Decider;
fn open(name: &str, bytes: &[u8]) {
    let sha = catallax_import::sha256_hex(bytes);
    let step = catallax_recipe::StepId::new("s").unwrap();
    let mut o = match opened::open_step(bytes, &sha, &step, Default::default(), &mut Decider::default()) {
        Ok(o) => o,
        Err(e) => {
            println!("{name}: OPEN {e:?}");
            return;
        }
    };
    println!(
        "== {name}: read {} native {} upgrade {}",
        o.read_work_used(),
        o.native_admission_work_used(),
        o.checked_upgrade_work_used()
    );
    for i in 0..o.bodies().len() {
        let b = &o.bodies()[i];
        println!(
            "  {i}: tier {:?} approx {} left {} refusal {:?} checked {:?} blocker {:?} changes {} unsure {:?} turned {:?}",
            b.tier(),
            b.approximate(),
            b.proof_left(),
            b.refusal(),
            b.checked_refusal(),
            b.first_blocker(),
            b.changes().len(),
            o.unsure_side(i),
            o.turned_faces(i)
        );
        if let Some(BodyView::Tolerant { import, body }) = o.body(i) {
            for f in import.bodies()[body].definition().shells().iter().flat_map(|s| &s.faces) {
                println!("     face {} same_sense {}", f.name, f.same_sense);
            }
        }
        let w = catallax_import::tolerant::edit::weigh_opened(&o, i, 1e-9, &mut Decider::default());
        match w {
            Ok((w, _)) => println!("     volume {:?} area {:?}", w.volume, w.area),
            Err(e) => println!("     weigh {e:?}"),
        }
        let r = o.prove(i, &mut Decider::default());
        println!("     prove {r:?} -> {:?}", o.bodies()[i].tier());
    }
}
#[test]
fn zz() {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../");
    for f in [
        "ci/fixtures/import/block-closed.step",
        "ci/fixtures/import/block-seam-4um.step",
        "ci/fixtures/import/block-seam-20um.step",
        "ci/fixtures/import/two-blocks-5um.step",
        "crates/soliddraft-app/tests/data/turned-disc.step",
        "crates/soliddraft-app/tests/data/native-tolerant-vertex.step",
    ] {
        open(f, &std::fs::read(format!("{root}{f}")).unwrap());
    }
}

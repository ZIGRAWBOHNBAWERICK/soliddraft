//! Standard parts: each family at the ends and the middle of its sizes against volumes worked
//! out here, the gear, pulley and spline pairs turned without a clash, a size changed
//! afterwards, parts placed in an assembly from the form, and what they build on: a turned cut,
//! the common part of two bodies and a thread mark, by command and written as a script. The
//! browser places parts in `ci/browser-script.mjs`.

#[path = "support/ui.rs"]
mod ribbon;

use std::f64::consts::PI;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui_kittest::kittest::Queryable;
use serde_json::{Value, json};
use soliddraft_app::app_tools::AppTools;
use soliddraft_app::assembly::{self, AssemblyAction};
use soliddraft_app::document::Document;
use soliddraft_app::generators::{self, sizes};
use soliddraft_app::script;
use soliddraft_app::state::AppState;
use soliddraft_assembly::{KernelSource, Placement};
use soliddraft_assistant::Caller;
use soliddraft_assistant::tools::call_checked;
use soliddraft_kernel_catallax::CatallaxKernel;

fn state() -> AppState {
    // The app is its own script engine, and this process is the test runner.
    script::use_engine(env!("CARGO_BIN_EXE_soliddraft-app"));
    AppState::new(Document::new("Part1", soliddraft_app::startup::kernel()))
}

fn tried(state: &mut AppState, name: &str, input: Value) -> Result<Value, String> {
    let out = call_checked(&mut AppTools { state }, name, input, &Caller::Mcp { client: "test".into() });
    if out.is_error { Err(out.content) } else { Ok(serde_json::from_str(&out.content).unwrap()) }
}

fn tool(state: &mut AppState, name: &str, input: Value) -> Value {
    tried(state, name, input).unwrap_or_else(|error| panic!("{name}: {error}"))
}

/// Sizes by name, where they differ from the generator's own.
type Sizes<'a> = &'a [(&'a str, f64)];

/// The script of a generator at other sizes than its own.
fn sized(id: &str, values: Sizes) -> String {
    let generator = generators::get(id).unwrap();
    let mut own = generator.sizes();
    for (name, value) in values {
        own.iter_mut().find(|size| size.name == *name).unwrap().value = *value;
    }
    sizes::with_sizes(generator.source, &own).unwrap()
}

fn made(id: &str, values: Sizes) -> (AppState, Value) {
    let mut state = state();
    let source = sized(id, values);
    let ran = script::run(&mut state.doc, &source, "").unwrap_or_else(|failure| panic!("{id}: {failure}"));
    (state, ran.0)
}

fn volume(state: &AppState) -> f64 {
    let kernel = state.doc.kernel();
    let bodies = state.doc.model().live_bodies();
    bodies.iter().map(|(_, body)| kernel.mass_properties(*body).unwrap().volume.without_mark()).sum()
}

/// How far the part reaches from the Z axis.
fn reach(state: &AppState) -> f64 {
    let kernel = state.doc.kernel();
    let params = soliddraft_kernel_api::TessellationParams::default();
    let meshes = state.doc.model().live_bodies().into_iter().map(|(_, body)| kernel.tessellate(body, &params).unwrap());
    meshes.flat_map(|mesh| mesh.positions).fold(0.0, |far, [x, y, _]| far.max(f64::from(x).hypot(f64::from(y))))
}

fn close(got: f64, wanted: f64, what: &str) {
    assert!((got - wanted).abs() < 0.01, "{what}: {got}, not {wanted}");
}

/// The area of a splined section: `count` splines `width` wide, from diameter `d` to `major`.
fn splined(count: f64, d: f64, major: f64, width: f64) -> f64 {
    let half = width / 2.0;
    let strip = |r: f64| half * (r * r - half * half).sqrt() + r * r * (half / r).asin();
    PI * d * d / 4.0 + count * (strip(major / 2.0) - strip(d / 2.0))
}

/// A hexagon head and its shank: what the cone leaves of the hexagon, summed over a twelfth.
fn screw(d: f64, flats: f64, height: f64, length: f64) -> f64 {
    let (flat, slope) = (0.95 * flats / 2.0, (PI / 6.0).tan());
    let steps = 20_000;
    let twelfth: f64 = (0..steps)
        .map(|i| {
            let reach = flats / 2.0 / ((f64::from(i) + 0.5) / f64::from(steps) * PI / 6.0).cos();
            // The height is `height` up to `flat` and falls with the slope of the cone after it.
            let top = height + flat * slope;
            let outer = top * (reach * reach - flat * flat) / 2.0 - slope * (reach.powi(3) - flat.powi(3)) / 3.0;
            (height * flat * flat / 2.0 + outer) * PI / 6.0 / f64::from(steps)
        })
        .sum();
    12.0 * twelfth + PI * d * d / 4.0 * length
}

/// The part's STEP file.
fn exported(state: &mut AppState, id: &str, values: Sizes) -> String {
    // Windows takes no quotation mark in a file's name.
    let sizes: String = values.iter().map(|(name, value)| format!("-{name}-{value}")).collect();
    let path = std::env::temp_dir().join(format!("soliddraft-{id}-{}{sizes}.step", std::process::id()));
    tried(state, "export_step", json!({ "path": path })).unwrap_or_else(|error| panic!("{id} {values:?}: {error}"));
    let step = std::fs::read_to_string(&path).unwrap();
    assert!(step.contains("MANIFOLD_SOLID_BREP"), "{id} {values:?}");
    std::fs::remove_file(&path).unwrap();
    step
}

/// A part made at these sizes: an exact solid with the number of bodies said, its volume within
/// `within` of `wanted`, and its STEP file, which is answered.
fn proven(id: &str, values: Sizes, bodies: usize, wanted: f64, within: f64) -> (AppState, String) {
    let began = Instant::now();
    let (mut state, report) = made(id, values);
    eprintln!("{id} {values:?} made in {:.1} s", began.elapsed().as_secs_f64());
    let got = volume(&state);
    assert!((got - wanted).abs() < within, "{id} {values:?}: {got}, not {wanted}");
    let listed = report["bodies"].as_array().unwrap();
    assert_eq!(listed.len(), bodies, "{id} {values:?}: {report}");
    // Round a belt's or a pulley's many arcs the engine estimates the volume; the solid and its
    // STEP file are exact all the same.
    let estimated = ["belt", "pulley"].contains(&id);
    assert!(estimated || listed.iter().all(|body| body["estimate"].is_null()), "{id} {values:?}: {report}");
    assert!(state.doc.model().script().is_some(), "{id} keeps its script");
    let step = exported(&mut state, id, values);
    drawn_and_reopened(&state, id, values);
    (state, step)
}

/// Every body of the part is drawn, and the saved file opens again with all of them.
fn drawn_and_reopened(state: &AppState, id: &str, values: Sizes) {
    assert_eq!(state.doc.display_failure(), None, "{id} {values:?}");
    for (_, body) in state.doc.model().live_bodies() {
        let drawn = state.doc.meshes.get(&body).is_some_and(|mesh| !mesh.indices.is_empty());
        assert!(drawn, "{id} {values:?}: a body is not drawn");
    }
    let saved = state.doc.model().to_bytes().unwrap_or_else(|error| panic!("{id} {values:?}: {error}"));
    let lost = state.doc.model().open_check().problem(&saved, soliddraft_app::startup::kernel());
    assert_eq!(lost, None, "{id} {values:?}");
}

/// A hexagon with a cone of 30 degrees on both faces: what a nut is before its hole.
fn hexagon_chamfered_twice(flats: f64, height: f64) -> f64 {
    let prism = 3f64.sqrt() / 2.0 * flats * flats * height;
    // The head of a screw has one cone: each cone takes off what that one does.
    prism - 2.0 * (prism - screw(0.0, flats, height, 0.0))
}

#[test]
fn screws_nuts_and_washers_at_the_ends_and_the_middle_of_their_sizes() {
    for (d, length, flats, head) in [(3.0, 6.0, 5.5, 2.0), (12.0, 60.0, 18.0, 7.5), (24.0, 100.0, 36.0, 15.0)] {
        proven("bolt", &[("diameter", d), ("length", length)], 1, screw(d, flats, head, length), 0.01);
    }
    let (_, step) = proven("bolt", &[], 1, 2277.50, 0.01);
    assert!(step.contains("'M8x1.25-6g'"));

    // The head's width and height, and the socket's width and depth.
    for (d, length, [across, height, key, deep]) in [
        (3.0, 6.0, [5.5, 3.0, 2.5, 1.3]),
        (12.0, 60.0, [18.0, 12.0, 10.0, 6.0]),
        (24.0, 100.0, [36.0, 24.0, 19.0, 12.0]),
    ] {
        let head = PI / 4.0 * across * across * height - 3f64.sqrt() / 2.0 * key * key * deep;
        let wanted = head + PI / 4.0 * d * d * length;
        proven("cap_screw", &[("diameter", d), ("length", length)], 1, wanted, 0.01);
    }

    // The last number is the tap drill of the coarse thread, ISO 2306.
    for (d, flats, height, drill) in
        [(3.0, 5.5, 2.4, 2.5), (12.0, 18.0, 10.8, 10.2), (24.0, 36.0, 21.5, 21.0), (8.0, 13.0, 6.8, 6.8)]
    {
        let wanted = hexagon_chamfered_twice(flats, height) - PI / 4.0 * drill * drill * height;
        let (state, step) = proven("nut", &[("diameter", d)], 1, wanted, 0.01);
        let callouts: Vec<String> = state.doc.model().pmi_rows().iter().map(|row| row.callout()).collect();
        assert!(callouts.iter().any(|callout| callout.contains("-6H")), "M{d}: {callouts:?}");
        assert_eq!(step.contains("'M8x1.25-6H'"), d == 8.0, "M{d}");
    }

    let washer = |hole: f64, outside: f64, thick: f64| PI / 4.0 * (outside * outside - hole * hole) * thick;
    proven("washer", &[("diameter", 3.0)], 1, washer(3.2, 7.0, 0.5), 0.01);
    proven("washer", &[("diameter", 12.0)], 1, washer(13.0, 24.0, 2.5), 0.01);
    proven("washer", &[("diameter", 24.0)], 1, washer(25.0, 44.0, 4.0), 0.01);
    proven("washer", &[], 1, 233.03, 0.01);
}

#[test]
fn splined_shafts_and_hubs_of_both_series_at_the_ends_and_the_middle_of_their_sizes() {
    let shaft = |count: f64, d: f64, major: f64, width: f64| 40.0 * splined(count, d, major, width);
    let hub = |outside: f64, count: f64, d: f64, major: f64, width: f64| {
        40.0 * (PI * outside * outside / 4.0 - splined(count, d, major, width))
    };
    proven("spline_shaft", &[], 1, 23_823.23, 0.01);
    proven("spline_hub", &[], 1, 48_195.09, 0.01);
    proven("spline_shaft", &[("bore", 23.0)], 1, shaft(6.0, 22.9695, 25.635, 5.946), 0.01);
    proven("spline_hub", &[("bore", 23.0)], 1, hub(44.0, 6.0, 23.0105, 26.042, 6.015), 0.01);
    proven("spline_shaft", &[("bore", 36.0), ("series", 2.0)], 1, shaft(8.0, 35.9625, 41.6, 6.931), 0.01);
    proven("spline_hub", &[("bore", 36.0), ("series", 2.0)], 1, hub(60.0, 8.0, 36.0125, 42.05, 7.018), 0.01);
    proven("spline_shaft", &[("bore", 62.0), ("series", 2.0)], 1, shaft(8.0, 61.955, 71.545, 11.915), 0.01);
    proven("spline_hub", &[("bore", 62.0), ("series", 2.0)], 1, hub(90.0, 8.0, 62.015, 72.06, 12.0215), 0.01);
}

/// One ring of a bearing as discs stacked along its axis: `wall` is its bore or outside, where
/// the corners have radius `corner`, and its groove of radius `groove` is centred `centre` off
/// the axis.
fn ring(wall: f64, shoulder: f64, width: f64, corner: f64, centre: f64, groove: f64) -> f64 {
    let outwards = (shoulder - wall).signum();
    let steps = 200_000;
    let step = width / f64::from(steps);
    (0..steps)
        .map(|i| {
            let z = (f64::from(i) + 0.5) * step;
            let into = (corner - z).max(corner - (width - z)).max(0.0);
            let near = wall + outwards * (corner - (corner * corner - into * into).sqrt());
            let off: f64 = z - width / 2.0;
            let cut = (groove * groove - off * off).max(0.0).sqrt();
            let far = if outwards > 0.0 { shoulder.min(centre - cut) } else { shoulder.max(centre + cut) };
            PI * (far * far - near * near).abs() * step
        })
        .sum()
}

#[test]
fn ball_bearings_at_the_ends_and_the_middle_of_their_sizes() {
    // Bore, outside, width, corner radius, ball and number of balls.
    for (bore, outside, width, corner, ball, balls) in [
        (10.0, 30.0, 9.0, 0.6, 6.35, 6),
        (30.0, 62.0, 16.0, 1.0, 9.525, 9),
        (50.0, 90.0, 20.0, 1.1, 11.90625, 11),
        (20.0, 47.0, 14.0, 1.0, 7.9375, 8),
    ] {
        let circle = (bore + outside) / 4.0;
        let groove = 0.52 * ball;
        let off = 0.02 * ball - 0.005;
        let inner = ring(bore / 2.0, circle - 0.3 * ball, width, corner, circle + off, groove);
        let outer = ring(outside / 2.0, circle + 0.3 * ball, width, corner, circle - off, groove);
        let spheres = f64::from(balls) * PI / 6.0 * ball * ball * ball;
        let (state, _) = proven("bearing", &[("bore", bore)], 2 + balls as usize, inner + outer + spheres, 0.05);
        // The first ball shares no space with either ring and stands off both.
        let bodies: Vec<_> = state.doc.model().live_bodies().into_iter().map(|(_, body)| body).collect();
        let still =
            |body| soliddraft_kernel_api::PlacedBody { body, translation: [0.0; 3], rotation: [0.0, 0.0, 0.0, 1.0] };
        for ring in [bodies[0], bodies[1]] {
            let relation = state.doc.kernel().body_relation(still(ring), still(bodies[2]), Some(0.004), 0.0).unwrap();
            assert_eq!(relation.overlap.map(|overlap| overlap.positive), Ok(Some(false)), "bore {bore}");
            let gap = relation.gap.expect("a clearance asks for the gap").expect("the gap is known");
            assert_eq!(gap.exceeds_clearance, Some(true), "bore {bore}: {gap:?}");
        }
    }
}

/// The area inside a shape that looks the same after every `1 / z` of a turn and on both sides
/// of a gap's middle: `removed` says whether the tool takes the point at this radius and angle
/// from that middle, and `(low, high)` are radii it surely spares and surely reaches.
fn rolled_area(z: f64, (low, high): (f64, f64), removed: impl Fn(f64, f64) -> bool) -> f64 {
    let steps = 600;
    let step = PI / z / f64::from(steps);
    let sum: f64 = (0..steps)
        .map(|i| {
            let angle = (f64::from(i) + 0.5) * step;
            let (mut kept, mut cut) = (low, high);
            if !removed(high, angle) {
                return high * high * step;
            }
            for _ in 0..30 {
                let middle = (kept + cut) / 2.0;
                if removed(middle, angle) { cut = middle } else { kept = middle }
            }
            kept * kept * step
        })
        .sum();
    z * sum
}

/// Whether a rack rolling on the circle of radius `pitch_radius` ever covers the point at this
/// radius and angle: `tool(u, h)` says so for one tooth, `u` along the rack from its middle
/// and `h` from its pitch line towards the axis.
fn rolls_over(pitch_radius: f64, rack_pitch: f64, tool: impl Fn(f64, f64) -> bool, radius: f64, angle: f64) -> bool {
    let turns = 3000;
    let reach = 1.5 * rack_pitch / pitch_radius;
    (0..=turns).any(|i| {
        let turn = angle + reach * (f64::from(i) / f64::from(turns) * 2.0 - 1.0);
        let (s, c) = (angle - turn).sin_cos();
        let along = pitch_radius * turn + radius * s;
        let across = along - rack_pitch * (along / rack_pitch).round();
        tool(across.abs(), pitch_radius - radius * c)
    })
}

/// Whether a tooth of a rack with a rounded tip covers the point: `half` is its half width
/// where the tip's flank lines meet the depth `h = 0`, `end` the depth of its tip.
fn in_tooth(u: f64, h: f64, half: f64, flank: f64, end: f64, round: f64) -> bool {
    // Within `round` of the shape that lies that far inside.
    let (s, c) = flank.sin_cos();
    let (bottom, edge) = (end - round, half - round / c);
    let corner = edge - bottom * s / c;
    let (past_flank, past_tip) = (u * c + h * s - edge * c, h - bottom);
    if past_flank <= 0.0 && past_tip <= 0.0 {
        return true;
    }
    let along_flank = (u - corner) * -s + (h - bottom) * c;
    if past_flank > 0.0 && along_flank <= 0.0 {
        return past_flank <= round;
    }
    if past_tip > 0.0 && u <= corner {
        return past_tip <= round;
    }
    (u - corner).hypot(h - bottom) <= round
}

/// The volume of a gear, from its rack rolling over its blank and no formula of its flanks.
fn gear(module: f64, z: f64, width: f64, bore: f64) -> f64 {
    let flank = 20f64.to_radians();
    let radius = module * z / 2.0;
    let half = PI * module / 4.0 + 0.025;
    let tool = |u: f64, h: f64| in_tooth(u, h, half, flank, 1.25 * module, 0.38 * module);
    let removed = |r: f64, angle: f64| rolls_over(radius, PI * module, tool, r, angle);
    let area = rolled_area(z, (radius - 1.3 * module, radius + module), removed);
    width * (area - PI * bore * bore / 4.0)
}

fn spur_gear(module: f64, z: f64, width: f64, bore: f64) {
    let sizes = [("module", module), ("teeth", z), ("width", width), ("bore", bore)];
    // Each flank is drawn within 0.001 of its curve: that much on every flank is the most the
    // volume can be off.
    let within = 0.001 * z * 2.0 * 2.6 * module * width;
    proven("gear", &sizes, 1, gear(module, z, width, bore), within);
}

#[test]
fn the_smallest_spur_gear() {
    spur_gear(1.0, 17.0, 10.0, 6.0);
}

#[test]
fn the_middle_spur_gear() {
    spur_gear(2.5, 48.0, 20.0, 20.0);
}

#[test]
fn the_largest_spur_gear() {
    spur_gear(5.0, 100.0, 40.0, 60.0);
}

/// The volume of a pulley, from the generating tool rack of ISO 5294 rolling over its blank.
fn pulley(z: f64, width: f64, bore: f64) -> f64 {
    let flank = 25f64.to_radians();
    let radius = z * 5.08 / (2.0 * PI);
    let (outside, end) = (radius - 0.254, 0.254 + 1.4);
    let half = 1.27 / 2.0 + end * flank.tan();
    let (s, c) = flank.sin_cos();
    // The round at the rack's root, which rounds the edge of each groove.
    let centre = (half - (0.254 + 0.61) * s / c + 0.61 / c, 0.254 + 0.61);
    let tool = |u: f64, h: f64| {
        let edge = half - h * s / c;
        in_tooth(u, h, half, flank, end, 0.61)
            || (h <= centre.1 - 0.61 * s && u >= edge && u <= centre.0 && (u - centre.0).hypot(h - centre.1) >= 0.61)
    };
    let removed = |r: f64, angle: f64| rolls_over(radius, 5.08, tool, r, angle);
    let area = rolled_area(z, (outside - 1.5, outside), removed);
    width * (area - PI * bore * bore / 4.0)
}

/// A pulley of these sizes: its volume, its width across and its STEP file.
fn belt_pulley(z: f64, bore: f64) {
    let width = 11.0;
    // The arcs keep within 0.005 of the rack's curves, over about 5.5 of groove per tooth.
    let within = 0.005 * z * 5.5 * width;
    let sizes = [("teeth", z), ("width", width), ("bore", bore)];
    let (state, _) = proven("pulley", &sizes, 1, pulley(z, width, bore), within);
    assert!(state.doc.name.ends_with(&format!("{z} XL, {width} wide, bore {bore}")), "{}", state.doc.name);
    // Across the land between the grooves: the pitch diameter less 0.508, which is the
    // agreed 31.832 at 20 teeth.
    let across = 2.0 * reach(&state);
    assert!((across - (z * 5.08 / PI - 0.508)).abs() < 0.001, "{z}: {across}");
    assert!(z != 20.0 || (across - 31.832).abs() < 0.001, "{across}");
}

// One test for each size: a large pulley or belt takes minutes to measure.
#[test]
fn the_smallest_belt_pulley() {
    belt_pulley(10.0, 4.0);
}

#[test]
fn the_middle_belt_pulley() {
    belt_pulley(20.0, 8.0);
}

#[test]
fn the_largest_belt_pulley() {
    belt_pulley(72.0, 12.0);
}

/// The area a belt's tooth adds under a land that curves round a pulley with this radius, the
/// tooth towards its centre. On a flat land the rounds at root and tip add and take the same.
fn tooth_on(radius: Option<f64>) -> f64 {
    let flank = 25f64.to_radians();
    let (half, height, round) = (1.285 - 0.025, 1.27, 0.38);
    let (s, c) = flank.sin_cos();
    let t = s / c;
    let Some(radius) = radius else {
        return 2.0 * (half * height - t * height * height / 2.0);
    };
    // The centre of the root's round: that far out of the flank and inside the land's circle,
    // with the pulley's centre at (0, radius) below the tooth's middle.
    let base = half + round / c;
    let (a, b, e) = (1.0 + t * t, -2.0 * (base * t + radius), base * base + radius * radius - (radius - round).powi(2));
    let down = (-b - (b * b - 4.0 * a * e).sqrt()) / (2.0 * a);
    let centre = (base - down * t, down);
    let reach = (centre.0, centre.1 - radius);
    let scale = radius / reach.0.hypot(reach.1);
    let meet = (reach.0 * scale, radius + reach.1 * scale);
    let leaves = (centre.0 - round * c, centre.1 - round * s);
    let tip = (half - (height - round) * t - round / c, height - round);
    // The right half of the outline, from the middle of the land to the middle of the tip.
    let arc = |middle: (f64, f64), r: f64, from: (f64, f64), to: (f64, f64)| {
        let at = |p: (f64, f64)| (p.1 - middle.1).atan2(p.0 - middle.0);
        let (start, mut sweep) = (at(from), at(to) - at(from));
        sweep -= (sweep / (2.0 * PI)).round() * 2.0 * PI;
        (0..=2000).map(move |i| {
            let angle = start + sweep * f64::from(i) / 2000.0;
            (middle.0 + r * angle.cos(), middle.1 + r * angle.sin())
        })
    };
    let mut outline: Vec<(f64, f64)> = arc((0.0, radius), radius, (0.0, 0.0), meet).collect();
    outline.extend(arc(centre, round, meet, leaves));
    outline.extend(arc(tip, round, (tip.0 + round * c, tip.1 + round * s), (tip.0, height)));
    outline.push((0.0, height));
    let twice: f64 = (0..outline.len())
        .map(|i| {
            let (p, q) = (outline[i], outline[(i + 1) % outline.len()]);
            p.0 * q.1 - q.0 * p.1
        })
        .sum();
    twice.abs()
}

/// The distance between two pulleys' axes at which a belt of this many teeth is taut.
fn apart(first: f64, second: f64, teeth: f64) -> f64 {
    let (a, b) = (first * 5.08 / (2.0 * PI), second * 5.08 / (2.0 * PI));
    let around = |d: f64| {
        let lean = ((b - a) / d).asin();
        2.0 * d * lean.cos() + a * (PI - 2.0 * lean) + b * (PI + 2.0 * lean)
    };
    let (mut near, mut far) = (a + b - 0.508 + 1.0, teeth * 5.08);
    for _ in 0..100 {
        let middle = (near + far) / 2.0;
        if around(middle) > teeth * 5.08 { far = middle } else { near = middle }
    }
    near
}

/// A belt on two pulleys alike, with no tooth over the point where it leaves one: each pulley
/// holds half its own number of teeth and the spans hold the rest.
fn timing_belt(z: f64, teeth: f64, width: f64) {
    let radius = z * 5.08 / (2.0 * PI);
    let span = apart(z, z, teeth);
    let (land, back) = (radius - 0.254 + 0.025, radius - 0.254 + 0.025 + 2.3 - 1.27);
    let ring = PI * (back * back - land * land) + 2.0 * span * (back - land);
    let area = ring + z * tooth_on(Some(land)) + (teeth - z) * tooth_on(None);
    let sizes = [("first", z), ("second", z), ("teeth", teeth), ("width", width)];
    let (state, _) = proven("belt", &sizes, 1, area * width, 0.05 * width);
    assert!(state.doc.name.contains(&format!("{span:.3} apart")), "{}", state.doc.name);
}

#[test]
fn the_smallest_timing_belt() {
    timing_belt(10.0, 30.0, 6.4);
}

#[test]
fn the_middle_timing_belt() {
    timing_belt(22.0, 60.0, 7.9);
}

#[test]
fn the_largest_timing_belt() {
    timing_belt(70.0, 130.0, 9.5);
}

#[test]
fn a_size_the_part_cannot_have_is_refused_with_the_reason() {
    for (id, values, why) in [
        ("gear", &[("teeth", 16.0)][..], "A gear needs at least 17 teeth"),
        ("gear", &[("bore", 40.0)], "so that metal stays under the teeth"),
        ("pulley", &[("bore", 30.0)], "so that metal stays under the grooves"),
        ("pulley", &[("teeth", 20.5)], "a whole number of teeth"),
        (
            "belt",
            &[("first", 72.0), ("second", 72.0), ("teeth", 100.0)],
            "too short for these pulleys. It needs at least",
        ),
    ] {
        let mut state = state();
        let failure = script::run(&mut state.doc, &sized(id, values), "").map(|_| ()).unwrap_err().to_string();
        assert!(failure.contains(why), "{id} {values:?}: {failure}");
    }
    // Changed afterwards, a part refuses the same and stays as it was.
    let (mut state, _) = made("pulley", &[("teeth", 12.0)]);
    let before = volume(&state);
    let why = tried(&mut state, "set_value", json!({ "name": "teeth", "expression": "12.5" })).unwrap_err();
    assert!(why.contains("a whole number of teeth"), "{why}");
    close(volume(&state), before, "the pulley as it was");
}

/// The pulley and the belt with the most to write: the engine's work grows with their teeth.
#[test]
fn the_largest_pulley_and_belt_save_as_step() {
    let pulley = ("pulley", vec![("teeth", 72.0), ("width", 200.0), ("bore", 40.0)]);
    let belt = ("belt", vec![("first", 72.0), ("second", 72.0), ("teeth", 130.0)]);
    for (id, values) in [pulley, belt] {
        let mut state = state();
        script::build(&mut state.doc, &sized(id, &values)).unwrap_or_else(|failure| panic!("{id}: {failure}"));
        exported(&mut state, id, &values);
        drawn_and_reopened(&state, id, &values);
    }
}

#[test]
fn every_standard_part_is_made_from_the_form() {
    for generator in &generators::GENERATORS {
        let mut state = state();
        state.generators.panel.pick(generator);
        state.generators.panel.open = true;
        let began = Instant::now();
        generators::place(&mut state);
        while state.generators.panel.open {
            assert_eq!(state.generators.panel.failed, None, "{}", generator.id);
            assert!(began.elapsed() < Duration::from_secs(600), "{} was not made", generator.id);
            script::poll(&mut state);
            std::thread::sleep(Duration::from_millis(5));
        }
        eprintln!("{} placed in {:.1} s", generator.id, began.elapsed().as_secs_f64());
        drawn_and_reopened(&state, generator.id, &[]);
    }
}

#[test]
fn a_size_changed_afterwards_rebuilds_the_part_with_no_other_edit() {
    let (mut state, _) = made("bolt", &[]);
    tool(&mut state, "set_value", json!({ "name": "diameter", "expression": "10" }));
    let script = |state: &AppState| state.doc.model().script().unwrap().source.clone();
    assert_eq!(script(&state), sized("bolt", &[("diameter", 10.0)]));
    close(volume(&state), screw(10.0, 16.0, 6.4, 30.0), "M10");
    let threads = |state: &AppState| -> Vec<String> {
        state.doc.model().pmi_rows().iter().filter(|row| row.feature.is_some()).map(|row| row.callout()).collect()
    };
    assert_eq!(threads(&state), ["M10x1.5-6g \u{d7} 30"]);

    // A size the standard does not have is taken back, and says which it has.
    let why = tried(&mut state, "set_value", json!({ "name": "diameter", "expression": "7" })).unwrap_err();
    assert!(why.contains("Thread size must be one of 3, 4, 5"), "{why}");
    assert_eq!(threads(&state), ["M10x1.5-6g \u{d7} 30"]);
    state.doc.undo().unwrap();
    assert_eq!((script(&state), threads(&state)), (sized("bolt", &[]), vec!["M8x1.25-6g \u{d7} 30".to_owned()]));

    // Saved and opened, it is the same part and still follows its sizes.
    let bytes = state.doc.model().to_bytes().unwrap();
    let mut opened = self::state();
    opened.doc =
        soliddraft_app::file::open_bytes("bolt.dwprt", &bytes, soliddraft_app::startup::kernel(), None).unwrap();
    assert_eq!(threads(&opened), threads(&state));
    tool(&mut opened, "set_value", json!({ "name": "length", "expression": "45" }));
    close(volume(&opened), screw(8.0, 13.0, 5.3, 45.0), "M8 x 45");
}

/// Makes the part the form describes and waits until it is placed.
fn place(state: &mut AppState, id: &str, placed: usize) {
    state.generators.panel.pick(generators::get(id).unwrap());
    state.generators.panel.open = true;
    generators::place(state);
    let began = Instant::now();
    while state.assembly.session.as_ref().unwrap().components().len() < placed {
        assert_eq!(state.generators.panel.failed, None, "{id}");
        assert!(began.elapsed() < Duration::from_secs(600), "{id} was not placed");
        script::poll(state);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!state.generators.panel.open, "the form closes");
}

/// A new assembly, saved in `folder`, with each of these parts made, saved and placed in it.
fn assembled(
    folder: &std::path::Path,
    parts: &[(&str, &str, String)],
) -> (AppState, Vec<soliddraft_assembly::OccurrencePath>) {
    std::fs::create_dir_all(folder).unwrap();
    let mut state = state();
    assembly::apply(&mut state, AssemblyAction::New);
    assembly::apply(&mut state, AssemblyAction::Save(Some(folder.join("pair.dwasm"))));
    state.assembly.active = true;
    for (placed, (name, id, source)) in parts.iter().enumerate() {
        let mut part = self::state();
        script::build(&mut part.doc, source).unwrap_or_else(|failure| panic!("{id}: {failure}"));
        let path = folder.join(format!("{name}.dwprt"));
        soliddraft_app::file::save(&mut part.doc, &path).unwrap();
        assembly::apply(&mut state, AssemblyAction::Insert(Some(vec![path])));
        let began = Instant::now();
        while state.assembly.session.as_ref().unwrap().components().len() <= placed {
            assert!(began.elapsed() < Duration::from_secs(600), "{name} was not placed");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    let session = state.assembly.session.as_ref().unwrap();
    let paths: Vec<_> = session.components().iter().map(|&id| session.doc.table().path(id)).collect();
    for path in &paths {
        assembly::apply(&mut state, AssemblyAction::SetFixed(Some(path.clone()), false));
    }
    (state, paths)
}

/// A pin on the Z axis and a part beside it, mated on a face of the part; then one of the part's
/// sizes changes and the assembly is updated. Answers the assembly as it was mated, and as it is
/// after the update or why that was refused.
fn mated_and_resized(id: &str, before: Sizes, face: &str, name: &str, to: f64) -> (Value, Result<Value, String>) {
    let folder = std::env::temp_dir().join(format!("soliddraft-mated-{id}-{name}-{to}-{}", std::process::id()));
    let pin = "version(1);\npart.sketch({ plane: \"top\", shapes: [{ shape: \"circle\", center: [0, 0], diameter: 2 }] });\npart.extrude({ sketch: \"previous\", depth: 60, flip: false });";
    let parts = [("pin", "pin", pin.to_owned()), ("part", id, sized(id, before))];
    let (mut state, paths) = assembled(&folder, &parts);
    assembly::apply(&mut state, AssemblyAction::SetFixed(Some(paths[0].clone()), true));
    let pin = json!({ "component": paths[0].to_string(), "feature": "Boss-Extrude1", "generator": "side" });
    let part = json!({ "component": paths[1].to_string(), "face": face });
    let mated = tool(&mut state, "assembly_mate_concentric", json!({ "name": "On the pin", "a": pin, "b": part }));
    assembly::apply(&mut state, AssemblyAction::Save(None));
    let file = folder.join("part.dwprt");
    tool(&mut state, "open", json!({ "path": file }));
    tool(&mut state, "set_value", json!({ "name": name, "expression": to.to_string() }));
    tool(&mut state, "save", json!({ "path": file }));
    state.assembly.active = true;
    let after = tried(&mut state, "assembly_update", json!({}));
    std::fs::remove_dir_all(&folder).unwrap();
    (mated["assembly"].clone(), after.map(|after| after["assembly"].clone()))
}

/// A face that means the same thing keeps its name at every size, so a mate on it stays where it
/// was put: here each part stays on the pin.
#[test]
fn a_mate_stays_on_its_face_when_a_size_changes() {
    let cases: [(&str, Sizes, &str, &str, f64); 10] = [
        ("bolt", &[], "Shank · Wall of circle 1", "diameter", 10.0),
        ("cap_screw", &[], "Shank · Wall of circle 1", "diameter", 10.0),
        ("nut", &[], "Hole1 · Hole 1 wall", "diameter", 10.0),
        ("washer", &[], "Washer · Wall of circle 2", "diameter", 12.0),
        ("gear", &[], "Gear · Wall of circle 1", "teeth", 24.0),
        ("spline_shaft", &[], "Splines · Side of arc 104", "bore", 32.0),
        ("spline_hub", &[], "Hub · Wall of circle 1", "bore", 32.0),
        ("pulley", &[("teeth", 10.0), ("bore", 4.0)], "Pulley · Wall of circle 1", "teeth", 11.0),
        ("belt", &[], "Belt · Side of arc 1", "first", 24.0),
        ("bearing", &[], "Inner ring · Side of line 7", "bore", 25.0),
    ];
    for (id, before, face, name, to) in cases {
        let (mated, after) = mated_and_resized(id, before, face, name, to);
        let after = after.unwrap_or_else(|why| panic!("{id}: {why}"));
        for (when, seen) in [("mated", &mated), ("updated", &after)] {
            assert_eq!(seen["mates"][0]["status"], json!("ok"), "{id} {when}: {}", seen["mates"]);
            let at = &seen["components"][1]["translation"];
            let off = |i: usize| at[i].as_f64().unwrap_or_else(|| panic!("{id}: {seen}")).abs();
            assert!(off(0) < 1e-6 && off(1) < 1e-6, "{id} {when}: {at}");
        }
    }
    // A face that is gone is asked for again: a hub of six splines has no eighth.
    let (mated, after) = mated_and_resized("spline_hub", &[("bore", 32.0)], "Hub · Side of arc 804", "bore", 26.0);
    assert_eq!(mated["mates"][0]["status"], json!("ok"), "{}", mated["mates"]);
    let why = after.unwrap_err();
    assert!(why.contains("Side of arc 804") && why.contains("no longer makes"), "{why}");
}

/// A 6204 on a shaft of 20 and in a housing of 47, mated by its bore, its outside and its side, and
/// then made a 6205: the parts stay on one axis, the bigger bearing runs into the housing and stands
/// off the shaft, and through it all it is one part, of eleven bodies, to every list and check.
#[test]
fn a_bearing_is_mated_checked_listed_and_drawn_as_one_part() {
    let folder = std::env::temp_dir().join(format!("soliddraft-bearing-seat-{}", std::process::id()));
    let round = |shapes: &str, depth: f64| {
        format!(
            "version(1);\npart.sketch({{ plane: \"top\", shapes: [{shapes}] }});\npart.extrude({{ sketch: \"previous\", depth: {depth}, flip: false }});"
        )
    };
    let circle = |across: f64| format!("{{ shape: \"circle\", center: [0, 0], diameter: {across} }}");
    let parts = [
        ("shaft", "shaft", round(&circle(20.0), 40.0)),
        ("housing", "housing", round(&format!("{}, {}", circle(70.0), circle(47.0)), 14.0)),
        ("bearing", "bearing", sized("bearing", &[])),
    ];
    let (mut state, paths) = assembled(&folder, &parts);
    assembly::apply(&mut state, AssemblyAction::SetFixed(Some(paths[0].clone()), true));
    let face = |part: usize, name: &str| json!({ "component": paths[part].to_string(), "face": name });
    let made = |part: usize, by: &str| json!({ "component": paths[part].to_string(), "feature": "Boss-Extrude1", "generator": by });
    let bearing = |ring: &str, line: u32| face(2, &format!("{ring} ring · Side of line {line}"));
    for (tool_name, name, a, b) in [
        ("assembly_mate_concentric", "Bore", made(0, "side"), bearing("Inner", 7)),
        ("assembly_mate_coincident", "Side", made(0, "start_cap"), bearing("Inner", 1)),
        ("assembly_mate_concentric", "Outside", face(1, "Boss-Extrude1 · Wall of circle 2"), bearing("Outer", 7)),
        ("assembly_mate_coincident", "Shoulder", made(1, "start_cap"), bearing("Outer", 1)),
    ] {
        let input = json!({ "name": name, "a": a, "b": b, "alignment": "aligned" });
        tool(&mut state, tool_name, input);
    }
    let seated = |state: &mut AppState, when: &str| {
        let seen = tool(state, "show_assembly", json!({}));
        let seen = if seen["assembly"].is_null() { &seen } else { &seen["assembly"] };
        for mate in seen["mates"].as_array().unwrap() {
            assert_eq!(mate["status"], json!("ok"), "{when}: {mate}");
        }
        for part in seen["components"].as_array().unwrap() {
            for at in part["translation"].as_array().unwrap() {
                assert!(at.as_f64().unwrap().abs() < 1e-6, "{when}: {part}");
            }
        }
        // One line for the bearing, with its number and size, and one each for the others.
        let bill = tool(state, "assembly_bom", json!({}));
        let lines = bill["lines"].as_array().unwrap_or_else(|| panic!("{bill}"));
        assert_eq!(lines.len(), 3, "{when}: {bill}");
        assert!(lines.iter().all(|line| line["quantity"] == json!(1)), "{when}: {bill}");
        tool(state, "assembly_check_interference", json!({}))["report"].clone()
    };
    let pair = |report: &Value, a: usize, b: usize| {
        let (a, b) = (json!(paths[a].to_string()), json!(paths[b].to_string()));
        let found = report["results"].as_array().unwrap().iter().find(|p| p["a"] == a && p["b"] == b);
        found.map_or(json!("clear"), |p| p["outcome"].clone())
    };
    // It fills the housing and the shaft fills it: they touch and none is into another.
    let report = seated(&mut state, "6204");
    assert_eq!((&report["pairs"], &report["complete"]), (&json!(3), &json!(true)), "{report}");
    assert_eq!((&report["interferes"], &pair(&report, 0, 1)), (&json!(0), &json!("clear")), "{report}");
    assert_eq!((pair(&report, 0, 2), pair(&report, 1, 2)), (json!("touching"), json!("touching")), "{report}");

    assembly::apply(&mut state, AssemblyAction::Save(None));
    let drawn = tool(&mut state, "assembly_make_drawing", json!({ "views": ["top"] }));
    let sheet = &drawn["drawing"]["sheets"][0];
    assert_eq!(sheet["tables"][0]["bom"].as_array().unwrap().len(), 3, "{}", sheet["tables"]);
    let balloons = sheet["annotations"].as_array().unwrap().iter().filter(|a| a.to_string().contains("occurrence"));
    assert_eq!(balloons.count(), 3, "{}", sheet["annotations"]);
    tool(&mut state, "drawing_close", json!({}));

    let file = folder.join("bearing.dwprt");
    tool(&mut state, "open", json!({ "path": file }));
    tool(&mut state, "set_value", json!({ "name": "bore", "expression": "25" }));
    tool(&mut state, "save", json!({ "path": file }));
    state.assembly.active = true;
    tool(&mut state, "assembly_update", json!({}));
    let report = seated(&mut state, "6205");
    assert_eq!((&report["pairs"], &report["complete"]), (&json!(3), &json!(true)), "{report}");
    assert_eq!((pair(&report, 0, 2), pair(&report, 1, 2)), (json!("clear"), json!("interferes")), "{report}");
    std::fs::remove_dir_all(&folder).unwrap();
}

/// A part of two blocks, 40 x 20 x 10 and 10 x 10 x 20 beside it, goes everywhere whole: weighed, cut
/// by a section, drawn exploded, patterned, mirrored to an opposite hand, checked and exported.
#[test]
fn a_part_of_two_blocks_is_weighed_drawn_copied_and_exported_whole() {
    let folder = std::env::temp_dir().join(format!("soliddraft-two-blocks-{}", std::process::id()));
    let block = |x: f64, size: [f64; 2], depth: f64| {
        let [width, height] = size;
        format!(
            "part.sketch({{ plane: \"top\", shapes: [{{ shape: \"rectangle\", center: [{x}, 0], width: {width}, height: {height} }}] }});\npart.extrude({{ sketch: \"previous\", depth: {depth}, flip: false, merge: false }});\n"
        )
    };
    let two = format!("version(1);\n{}{}", block(0.0, [40.0, 20.0], 10.0), block(40.0, [10.0, 10.0], 20.0));
    let (mut state, paths) = assembled(&folder, &[("two", "two", two)]);
    let at = Placement::translation(glam::DVec3::new(100.0, 0.0, 0.0));
    assembly::apply(&mut state, AssemblyAction::Place(paths[0].clone(), at));
    let path = paths[0].to_string();
    let volume = |state: &mut AppState| {
        let report = tool(state, "assembly_mass_properties", json!({}))["mass_properties"].clone();
        assert_eq!(report["left_out"], json!([]), "{report}");
        report["volume_mm3"].as_f64().unwrap()
    };
    close(volume(&mut state), 10_000.0, "both blocks");

    // A section along both cuts both.
    assembly::apply(&mut state, AssemblyAction::Save(None));
    let made = tool(&mut state, "assembly_make_drawing", json!({ "views": ["top"] }));
    let top = made["drawing"]["sheets"][0]["views"][0]["id"].clone();
    let along = json!({ "view": top, "through": [100, 0, 5], "direction": "horizontal", "flip": false });
    tool(&mut state, "drawing_section", along);
    let drawing = folder.join("cut.dwdrw");
    tool(&mut state, "drawing_save", json!({ "path": drawing }));
    let (cut, _) = soliddraft_drawing::file::read(&drawing).unwrap();
    assert_eq!(cut.sheets[0].views.last().unwrap().geometry.hatch.len(), 2, "both blocks are hatched");
    tool(&mut state, "drawing_close", json!({}));
    tool(&mut state, "show_assembly", json!({}));

    // Exploded, both blocks move together: 65 wide and 20 high from the front.
    let step = json!({ "paths": [path], "direction": [0, 0, 1], "distance": 30 });
    tool(&mut state, "assembly_explode_step", step);
    assembly::apply(&mut state, AssemblyAction::Save(None));
    let made = tool(&mut state, "assembly_make_drawing", json!({ "views": ["front"], "exploded": true }));
    let drawing = folder.join("exploded.dwdrw");
    tool(&mut state, "drawing_save", json!({ "path": drawing }));
    let (apart, _) = soliddraft_drawing::file::read(&drawing).unwrap();
    let [x0, y0, x1, y1] = apart.sheets[0].views[0].geometry.bbox;
    assert!(((x1 - x0) / (y1 - y0) - 65.0 / 20.0).abs() < 1e-3, "{made}");
    tool(&mut state, "drawing_close", json!({}));
    tool(&mut state, "show_assembly", json!({}));

    let row = json!({ "paths": [path], "kind": "linear", "direction": [0, 1, 0], "spacing": 40, "count": 2 });
    tool(&mut state, "assembly_pattern", row);
    let hand = tool(&mut state, "assembly_mirror", json!({ "paths": [path], "plane": "right", "as": "opposite" }));
    assert_eq!(hand["added"].as_array().unwrap().len(), 1, "{hand}");
    close(volume(&mut state), 30_000.0, "the part, its copy and its opposite hand");
    let report = tool(&mut state, "assembly_check_interference", json!({}))["report"].clone();
    clear(&report, 3, "the copies");

    // One mesh each for the part and its opposite hand, of twelve triangles a block.
    let glb = folder.join("two.glb");
    tool(&mut state, "assembly_export_glb", json!({ "path": glb }));
    let bytes = std::fs::read(&glb).unwrap();
    let length = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
    let scene: Value = serde_json::from_slice(&bytes[20..20 + length]).unwrap();
    let corners: u64 = (scene["meshes"].as_array().unwrap().iter())
        .flat_map(|mesh| mesh["primitives"].as_array().unwrap())
        .filter(|p| p["mode"].as_u64().is_none_or(|mode| mode == 4))
        .map(|p| scene["accessors"][p["indices"].as_u64().unwrap() as usize]["count"].as_u64().unwrap())
        .sum();
    assert_eq!(corners, 2 * 2 * 36, "{scene}");
    tool(&mut state, "assembly_export_urdf", json!({ "path": folder.join("robot/two.urdf") }));
    let step = tool(&mut state, "assembly_export_step", json!({ "path": folder.join("two.step") }));
    assert_eq!((&step["problems"], &step["occurrences"]), (&json!([]), &json!(3)), "{step}");
    std::fs::remove_dir_all(&folder).unwrap();
}

/// Puts each part at its angle about Z and its place along X, and says which pairs clash.
fn clashes(state: &mut AppState, places: &[(&soliddraft_assembly::OccurrencePath, f64, glam::DVec3)]) -> Value {
    for &(path, angle, at) in places {
        let placement = Placement::new(glam::DQuat::from_rotation_z(angle), at);
        assembly::apply(state, AssemblyAction::Place(path.clone(), placement));
    }
    tool(state, "assembly_check_interference", json!({}))["report"].clone()
}

/// Every pair was looked at and found clear: none clashes, touches or is left undecided.
fn clear(report: &Value, pairs: u64, what: &str) {
    let got = (&report["pairs"], &report["clear"], &report["complete"]);
    assert_eq!(got, (&json!(pairs), &json!(pairs), &json!(true)), "{what}: {report}");
}

/// The distance between two parallel faces that touch `over` teeth of a gear from outside: what
/// a gear calliper reads, taken from the splines of the part's own sketch.
fn over_teeth(state: &AppState, module: f64, teeth: f64, over: f64) -> f64 {
    let mut reach: (f64, f64) = (0.0, 0.0);
    let limit = over * PI / teeth;
    for feature in state.doc.features.iter() {
        let soliddraft_app::document::FeatureKind::Sketch(sketch) = &feature.kind else { continue };
        for entity in &sketch.sketch.entities {
            let soliddraft_sketch::EntityKind::Spline { mode, points } = &entity.kind else { continue };
            for span in soliddraft_sketch::spline::spans(*mode, points).unwrap() {
                for i in 0..=2000 {
                    let p = span.at(f64::from(i) / 2000.0);
                    // The faces touch near the pitch circle, never at a root.
                    if p.v.atan2(p.u).abs() < limit && p.u.hypot(p.v) > module * (teeth - 1.0) / 2.0 {
                        reach = (reach.0.min(p.v), reach.1.max(p.v));
                    }
                }
            }
        }
    }
    reach.1 - reach.0
}

#[test]
fn the_agreed_gear_pair_turns_a_full_turn_without_a_clash() {
    // Module 2, 20 and 40 teeth, 60 apart. Over three teeth of the small gear: 15.274. Over
    // five of the large one: 27.643.
    for (teeth, over, wanted) in [(20.0, 3.0, 15.274), (40.0, 5.0, 27.643)] {
        let (state, _) = made("gear", &[("teeth", teeth)]);
        let got = over_teeth(&state, 2.0, teeth, over);
        assert!((got - wanted).abs() < 0.002, "{teeth} teeth: {got}");
    }
    let folder = std::env::temp_dir().join(format!("soliddraft-gear-pair-{}", std::process::id()));
    let parts = [("small", "gear", sized("gear", &[])), ("large", "gear", sized("gear", &[("teeth", 40.0)]))];
    let (mut state, paths) = assembled(&folder, &parts);
    // A gap of the large gear faces the tooth of the small one that points at it.
    let meshed = PI - PI / 40.0;
    let (middle, beside) = (glam::DVec3::ZERO, glam::DVec3::new(60.0, 0.0, 0.0));
    // Angles that fall at a different place on a tooth each time, all the way round.
    for step in 0..12 {
        let turn = f64::from(step) * 31f64.to_radians();
        let report = clashes(&mut state, &[(&paths[0], turn, middle), (&paths[1], meshed - turn / 2.0, beside)]);
        clear(&report, 1, &format!("turned {step} steps"));
        eprintln!("turned {step} steps: {report}");
    }
    // Half a tooth out of step, they clash: the check does look at the teeth.
    let report = clashes(&mut state, &[(&paths[0], PI / 20.0, middle), (&paths[1], meshed, beside)]);
    assert_eq!(report["interferes"], json!(1), "{report}");
    std::fs::remove_dir_all(&folder).unwrap();
}

/// A belt on two unlike pulleys, so that teeth stand over the points where it leaves them, run on
/// by `quarter` quarters of a tooth. A belt that has run on by a whole tooth is the same belt,
/// its pulleys each a groove further: so these places of the tooth are all the places of a full
/// turn. Checking a drive for clashes takes minutes, so each place is a test.
fn belt_drive(quarter: u32) {
    let folder = std::env::temp_dir().join(format!("soliddraft-belt-drive-{quarter}-{}", std::process::id()));
    let (first, second, teeth) = (10.0, 14.0, 30.0);
    let span = apart(first, second, teeth);
    let radius = |z: f64| z * 5.08 / (2.0 * PI);
    let lean = ((radius(second) - radius(first)) / span).asin();
    // The first pulley's part of the belt runs a quarter turn less its lean each way from the
    // far side; then the span, then the second pulley.
    let reaches = radius(first) * (PI / 2.0 - lean) + span * lean.cos();
    let lead = 1.27 * f64::from(quarter);
    let belt = sized("belt", &[("first", first), ("second", second), ("teeth", teeth)]);
    let parts = [
        ("first", "pulley", sized("pulley", &[("teeth", first), ("bore", 4.0)])),
        ("second", "pulley", sized("pulley", &[("teeth", second)])),
        ("belt", "belt", belt.replace("const lead = 0;", &format!("const lead = {lead};"))),
    ];
    let (mut state, paths) = assembled(&folder, &parts);
    // A groove of each pulley under a tooth of the belt.
    let one = PI + lead / radius(first);
    let tooth = ((reaches - lead) / 5.08).ceil() * 5.08 + lead;
    let other = -(PI / 2.0 + lean) + (tooth - reaches) / radius(second);
    let (middle, beside) = (glam::DVec3::ZERO, glam::DVec3::new(span, 0.0, 0.0));
    let places = [(&paths[0], one, middle), (&paths[1], other, beside), (&paths[2], 0.0, middle)];
    clear(&clashes(&mut state, &places), 3, &format!("run on {lead}"));
    std::fs::remove_dir_all(&folder).unwrap();
}

// So the checks of the places above do look at the teeth.
#[test]
#[ignore = "measuring the volume a belt and pulley share takes minutes more than CI gives a test"]
fn a_belt_a_groove_s_half_out_of_step_clashes() {
    let folder = std::env::temp_dir().join(format!("soliddraft-belt-out-{}", std::process::id()));
    let parts = [
        ("pulley", "pulley", sized("pulley", &[("teeth", 10.0), ("bore", 4.0)])),
        ("belt", "belt", sized("belt", &[("first", 10.0), ("second", 14.0), ("teeth", 30.0)])),
    ];
    let (mut state, paths) = assembled(&folder, &parts);
    let out = PI + PI / 10.0;
    let report = clashes(&mut state, &[(&paths[0], out, glam::DVec3::ZERO), (&paths[1], 0.0, glam::DVec3::ZERO)]);
    assert_eq!(report["interferes"], json!(1), "{report}");
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn a_belt_sits_in_the_grooves_of_its_pulleys() {
    belt_drive(0);
}

#[test]
fn a_belt_run_on_a_quarter_tooth_sits_in_the_grooves() {
    belt_drive(1);
}

#[test]
fn a_belt_run_on_half_a_tooth_sits_in_the_grooves() {
    belt_drive(2);
}

#[test]
fn a_belt_run_on_three_quarters_of_a_tooth_sits_in_the_grooves() {
    belt_drive(3);
}

#[test]
fn a_splined_shaft_and_its_hub_placed_in_an_assembly_fit_without_a_clash() {
    let folder = std::env::temp_dir().join(format!("soliddraft-splined-pair-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let mut state = state();
    assembly::apply(&mut state, AssemblyAction::New);
    assembly::apply(&mut state, AssemblyAction::Save(Some(folder.join("pair.dwasm"))));
    state.assembly.active = true;
    place(&mut state, "spline_shaft", 1);
    place(&mut state, "spline_hub", 2);
    // Each is an ordinary part in a file of its own, beside the assembly.
    for name in ["Splined shaft.dwprt", "Splined hub.dwprt"] {
        let part = std::fs::read(folder.join(name)).unwrap_or_else(|error| panic!("{name}: {error}"));
        let part = soliddraft_model::Document::from_bytes(&part, soliddraft_app::startup::kernel()).unwrap();
        assert!(part.script().is_some_and(|script| script.source.contains("size(\"bore\", 26")), "{name}");
    }
    let hub = {
        let session = state.assembly.session.as_ref().unwrap();
        session.doc.table().path(session.components()[1])
    };
    assembly::apply(&mut state, AssemblyAction::Place(hub.clone(), Placement::IDENTITY));
    let report = tool(&mut state, "assembly_check_interference", json!({}))["report"].clone();
    clear(&report, 1, "as placed");
    // Turned together, they stay clear all the way round.
    let shaft = {
        let session = state.assembly.session.as_ref().unwrap();
        session.doc.table().path(session.components()[0])
    };
    for turn in [37f64.to_radians(), 200f64.to_radians(), 315f64.to_radians()] {
        let turned = Placement::new(glam::DQuat::from_rotation_z(turn), glam::DVec3::ZERO);
        assembly::apply(&mut state, AssemblyAction::SetFixed(Some(shaft.clone()), false));
        assembly::apply(&mut state, AssemblyAction::Place(shaft.clone(), turned));
        assembly::apply(&mut state, AssemblyAction::Place(hub.clone(), turned));
        let report = tool(&mut state, "assembly_check_interference", json!({}))["report"].clone();
        clear(&report, 1, "turned together");
    }
    assembly::apply(&mut state, AssemblyAction::Place(shaft, Placement::IDENTITY));

    // Turned by half a spline, the splines run into the hub: the check does look inside.
    let turned = Placement::new(glam::DQuat::from_rotation_z(PI / 6.0), glam::DVec3::ZERO);
    assembly::apply(&mut state, AssemblyAction::Place(hub, turned));
    let report = tool(&mut state, "assembly_check_interference", json!({}))["report"].clone();
    assert_eq!(report["interferes"], json!(1), "{report}");
    std::fs::remove_dir_all(&folder).unwrap();
}

/// The parts list as (part number, name, file, quantity).
fn parts_list(state: &mut AppState) -> Vec<(String, String, String, u32)> {
    let bom = state.assembly.session.as_mut().unwrap().doc.bom(soliddraft_assembly::BomView::Parts);
    bom.lines.into_iter().map(|line| (line.part_number, line.name, line.file, line.quantity)).collect()
}

/// An assembly saved in a folder of its own, with the washer placed as often as said.
fn washers(folder: &std::path::Path, count: usize) -> AppState {
    std::fs::create_dir_all(folder).unwrap();
    let mut state = state();
    assembly::apply(&mut state, AssemblyAction::New);
    assembly::apply(&mut state, AssemblyAction::Save(Some(folder.join("stack.dwasm"))));
    state.assembly.active = true;
    for placed in 1..=count {
        place(&mut state, "washer", placed);
    }
    state
}

fn row(name: &str, file: &str, quantity: u32) -> (String, String, String, u32) {
    (name.to_owned(), name.to_owned(), file.to_owned(), quantity)
}

#[test]
fn the_same_standard_part_placed_twice_is_one_part_of_quantity_two() {
    let folder = std::env::temp_dir().join(format!("soliddraft-two-washers-{}", std::process::id()));
    let mut state = washers(&folder, 2);
    assert_eq!(parts_list(&mut state), [row("Plain washer M8", "Plain washer.dwprt", 2)]);
    // Another size is another part, and the list tells the two apart.
    let size = &mut state.generators.panel.sizes[0];
    size.value = 12.0;
    generators::place(&mut state);
    let began = Instant::now();
    while state.assembly.session.as_ref().unwrap().components().len() < 3 {
        assert!(began.elapsed() < Duration::from_secs(600), "the M12 washer was not placed");
        script::poll(&mut state);
        std::thread::sleep(Duration::from_millis(5));
    }
    let list = [row("Plain washer M8", "Plain washer.dwprt", 2), row("Plain washer M12", "Plain washer (2).dwprt", 1)];
    assert_eq!(parts_list(&mut state), list);
    // A check reads the parts as they were made, and builds none again.
    let doc = &mut state.assembly.session.as_mut().unwrap().doc;
    assert_eq!(doc.check_interference(&Default::default()).unwrap().pairs, 3);
    assert_eq!(doc.parts_rebuilt_for_proofs(), 0);
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn the_name_the_parts_list_and_the_drawing_follow_the_size_until_the_user_renames_the_part() {
    let folder = std::env::temp_dir().join(format!("soliddraft-washer-name-{}", std::process::id()));
    let mut state = washers(&folder, 1);
    let file = folder.join("Plain washer.dwprt");
    tool(&mut state, "open", json!({ "path": file }));
    assert_eq!(state.doc.name, "Plain washer M8");
    tool(&mut state, "make_drawing", json!({ "template": "iso-a3" }));
    let title = |state: &AppState| state.drawing.session.as_ref().unwrap().doc.drawing.meta.title.clone();
    assert_eq!(title(&state), "Plain washer M8");

    state.drawing.session.as_mut().unwrap().doc.drawing.settings.automatic_update = false;
    tool(&mut state, "set_value", json!({ "name": "diameter", "expression": "12" }));
    assert_eq!((state.doc.name.as_str(), state.doc.file_name().as_str()), ("Plain washer M12", "Plain washer"));
    assert_eq!(title(&state), "Plain washer M8", "the title waits for the views");
    state.doc.undo().unwrap();
    assert_eq!(state.doc.name, "Plain washer M8");
    state.doc.redo().unwrap();
    tool(&mut state, "save", json!({ "path": file }));
    let drawn = tool(&mut state, "drawing_rebuild", json!({}));
    assert_eq!(title(&state), "Plain washer M12", "{drawn}");
    let sheet = &state.drawing.session.as_ref().unwrap().doc.drawing.sheets[0];
    assert!(!sheet.format_overrides.contains_key("title"), "{drawn}");
    tool(&mut state, "assembly_update", json!({}));
    assert_eq!(parts_list(&mut state), [row("Plain washer M12", "Plain washer.dwprt", 1)]);

    // A file the user calls otherwise is a part the user has named.
    soliddraft_app::file::save(&mut state.doc, &folder.join("Spacer.dwprt")).unwrap();
    tool(&mut state, "set_value", json!({ "name": "diameter", "expression": "10" }));
    assert_eq!(state.doc.name, "Spacer");
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn a_placed_standard_part_keeps_the_size_it_is_pinned_at() {
    let folder = std::env::temp_dir().join(format!("soliddraft-pinned-washer-{}", std::process::id()));
    let mut state = washers(&folder, 1);
    let file = folder.join("Plain washer.dwprt");
    tool(&mut state, "open", json!({ "path": file }));
    tool(&mut state, "set_value", json!({ "name": "diameter", "expression": "12" }));
    tool(&mut state, "save", json!({ "path": file }));
    // Another part placed reads the structure again, with the washer's file a size on.
    state.assembly.active = true;
    place(&mut state, "bolt", 2);
    assert_eq!(parts_list(&mut state)[0], row("Plain washer M8", "Plain washer.dwprt", 1));
    let doc = &state.assembly.session.as_ref().unwrap().doc;
    let washer = doc.table().children(soliddraft_assembly::OccurrenceIndex::ROOT).next().unwrap();
    assert_eq!(doc.tree_label(washer), "Plain washer M8<1>");
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn the_form_makes_a_part_in_a_tab_of_its_own() {
    let case = ribbon::case("standard-part");
    script::use_engine(env!("CARGO_BIN_EXE_soliddraft-app"));
    let mut app = ribbon::app(ribbon::plate());
    let folder = std::env::temp_dir().join(format!("soliddraft-standard-part-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    case.run(&mut app, |app| {
        // A drawing of the plate is on screen: the new part still comes to the front.
        let state = &mut app.state_mut().state;
        tool(state, "save", json!({ "path": folder.join("Ribbon acceptance.dwprt") }));
        tool(state, "make_drawing", json!({ "template": "iso-a3" }));
        tool(state, "show_drawing", json!({}));
        app.run_steps(8);
        assert!(app.state().state.drawing.active);
        ribbon::run_command(app, "standard_part");
        app.run_steps(4);
        ribbon::type_field(app, "Length", "20");
        case.frame(app, "form");
        app.get_by_label("Make part").click();
        ribbon::until(app, "the screw", |app| app.state().state.doc.features.iter().any(|f| f.name == "Shank"));
        app.run_steps(8);
        let state = &app.state().state;
        assert_eq!(state.doc.name, "Hexagon head screw M8 x 20");
        assert!(state.doc.dirty, "it is not saved yet");
        assert!(!state.drawing.active && !state.assembly.active, "the part is in front");
        close(volume(state), screw(8.0, 13.0, 5.3, 20.0), "M8 x 20");
        case.frame(app, "made");
        // The part that was open is still there.
        ribbon::document_tab(app, "Ribbon acceptance");
        app.run_steps(8);
        close(volume(&app.state().state), 48_000.0, "the plate");
    });
}

const HEXAGON: f64 = 13.0;

/// The hexagon of an M8 head and the two shapes that round it: the ring a turned cut takes off,
/// and the cone it has in common with a body of its own.
fn hexagon(state: &mut AppState) {
    let corner = |i: u32| {
        let turn = f64::from(i) * PI / 3.0;
        json!({ "u": HEXAGON / 3f64.sqrt() * turn.cos(), "v": HEXAGON / 3f64.sqrt() * turn.sin() })
    };
    let lines: Vec<Value> = (0..6)
        .map(|i| json!({ "id": i + 1, "kind": { "type": "line", "a": corner(i), "b": corner((i + 1) % 6) } }))
        .collect();
    let source = format!(
        "part.draw({{ plane: 'top', entities: {} }}); part.extrude({{ sketch: 'previous', depth: 5.3, flip: false }});",
        json!(lines)
    );
    script::run(&mut state.doc, &source, "").unwrap_or_else(|failure| panic!("{failure}"));
    // It goes on without the script, as a part built by hand.
    state.doc.drop_script().unwrap();
}

fn meridian(state: &mut AppState, points: &[[f64; 2]]) -> String {
    let at = |i: usize| json!({ "u": points[i % points.len()][0], "v": points[i % points.len()][1] });
    let lines: Vec<Value> = (0..points.len())
        .map(|i| json!({ "id": i + 1, "kind": { "type": "line", "a": at(i), "b": at(i + 1) } }))
        .collect();
    let source = format!("part.draw({{ plane: 'front', entities: {} }});", json!(lines));
    script::run(&mut state.doc, &source, "").unwrap_or_else(|failure| panic!("{failure}"));
    state.doc.features.last().unwrap().name.clone()
}

#[test]
fn a_turned_cut_the_common_part_and_a_thread_are_commands_and_script_lines() {
    let head = screw(0.0, HEXAGON, 5.3, 0.0);
    let (flat, outside) = (0.95 * HEXAGON / 2.0, 0.6 * HEXAGON);
    let edge = 5.3 - (outside - flat) * (PI / 6.0).tan();
    let turn = |sketch: &str| json!({ "sketch": sketch, "axis_origin": [0, 0, 0], "axis_direction": [0, 0, 1], "angle_deg": 360 });
    let with = |mut input: Value, key: &str, value: Value| {
        input[key] = value;
        input
    };

    // The ring outside the cone, turned off the hexagon.
    let mut cut = state();
    hexagon(&mut cut);
    let ring = meridian(&mut cut, &[[outside, edge], [outside, 6.0], [flat, 6.0], [flat, 5.3]]);
    tool(&mut cut, "revolve", with(turn(&ring), "cut", json!(true)));
    close(volume(&cut), head, "the turned cut");
    let feature = tool(&mut cut, "feature", json!({ "name": "Cut-Revolve1" }));
    assert_eq!(feature["cut"], json!(true), "{feature}");
    let why =
        tried(&mut cut, "revolve", with(with(turn(&ring), "cut", json!(true)), "merge", json!(false))).unwrap_err();
    assert!(why.contains("takes from the part"), "{why}");

    // The cone as a body of its own, and what the two share.
    let mut common = state();
    hexagon(&mut common);
    let cone = meridian(&mut common, &[[0.0, 0.0], [outside, 0.0], [outside, edge], [flat, 5.3], [0.0, 5.3]]);
    tool(&mut common, "revolve", with(turn(&cone), "merge", json!(false)));
    assert_eq!(common.doc.model().live_bodies().len(), 2);
    let extrusion = common.doc.features[1].name.clone();
    let combined = json!({ "body": extrusion, "with": "Revolve1", "operation": "common" });
    tool(&mut common, "combine", combined);
    assert_eq!(common.doc.model().live_bodies().len(), 1);
    close(volume(&common), head, "the common part");

    // A shank under it with a thread mark from its end.
    let circle = json!([{ "shape": "circle", "center": [0, 0], "diameter": 8 }]);
    tool(&mut common, "sketch", json!({ "plane": "top", "shapes": circle }));
    let sketch = common.doc.features.last().unwrap().name.clone();
    tool(&mut common, "extrude", json!({ "sketch": sketch, "depth": 30, "flip": true }));
    let shank = common.doc.features.last().unwrap().name.clone();
    let edges = tool(&mut common, "feature", json!({ "name": shank }))["edges"].clone();
    let end = edges.as_array().unwrap().iter().find(|e| e["midpoint"][2] == json!(-30.0)).unwrap()["name"].clone();
    tool(&mut common, "thread", json!({ "edge": end, "size": 8, "length": 22 }));
    close(volume(&common), 2277.50, "a thread is a mark");
    tool(&mut common, "thread", json!({ "feature": "Thread1", "size": 8, "pitch": 1, "length": 20 }));
    let thread = tool(&mut common, "feature", json!({ "name": "Thread1" }));
    assert_eq!((&thread["thread"], &thread["length"]), (&json!("M8x1-6g"), &json!(20.0)), "{thread}");
    let why = tried(&mut common, "thread", json!({ "feature": "Thread1", "size": 10 })).unwrap_err();
    assert!(why.contains("this shaft is Ø8"), "{why}");

    // Saved as a script, each is the line a person would write, and makes the same part.
    for (state, lines) in [
        (&mut cut, &["cut: true"][..]),
        (&mut common, &["merge: false", "operation: \"common\"", "part.thread({", "pitch: 1", "between: ["][..]),
    ] {
        let source = script::save_as_script(&mut state.doc).unwrap();
        for line in lines {
            assert!(source.contains(line), "{line}: {source}");
        }
        assert!(!source.contains("part.add("), "{source}");
        let mut again = self::state();
        script::run(&mut again.doc, &source, "").unwrap_or_else(|failure| panic!("{failure}"));
        close(volume(&again), volume(state), "the script's part");
    }
    // An edit of the mark in the app goes into its line.
    tool(&mut common, "thread", json!({ "feature": "Thread1", "size": 8, "pitch": 1, "length": 25 }));
    let source = common.doc.model().script().unwrap().source.clone();
    assert!(source.contains("length: 25"), "{source}");
}

/// A part's volume and the names of its faces.
fn shape(part: &soliddraft_model::Document) -> (f64, Vec<String>) {
    let mut volume = 0.0;
    let mut faces = Vec::new();
    for (_, body) in part.live_bodies() {
        volume += part.kernel().mass_properties(body).unwrap().volume.without_mark();
        for face in &part.kernel().topology(body).unwrap().faces {
            faces.push(serde_json::to_string(&part.face_ref(face.id).unwrap()).unwrap());
        }
    }
    faces.sort();
    (volume, faces)
}

/// An assembly with a gear in it, which is then placed again, joined by a washer, moved,
/// patterned and taken back step by step. `after` runs when each of these is done.
fn gear_rearranged(folder: &std::path::Path, kernel: &Arc<CatallaxKernel>, mut after: impl FnMut(&str, &mut AppState)) {
    std::fs::create_dir_all(folder).unwrap();
    script::use_engine(env!("CARGO_BIN_EXE_soliddraft-app"));
    let mut state = AppState::new(Document::new("Part1", kernel.clone()));
    assembly::apply(&mut state, AssemblyAction::New);
    assembly::apply(&mut state, AssemblyAction::Save(Some(folder.join("gears.dwasm"))));
    state.assembly.active = true;
    place(&mut state, "gear", 1);
    after("placed", &mut state);
    place(&mut state, "gear", 2);
    after("placed again", &mut state);
    place(&mut state, "washer", 3);
    after("another part placed", &mut state);
    let session = state.assembly.session.as_ref().unwrap();
    let gear = session.doc.table().path(session.components()[0]);
    assembly::apply(&mut state, AssemblyAction::SetFixed(Some(gear.clone()), false));
    let to = Placement::new(glam::DQuat::from_rotation_z(0.4), glam::DVec3::new(300.0, 20.0, 5.0));
    assembly::apply(&mut state, AssemblyAction::Place(gear.clone(), to));
    after("moved", &mut state);
    let row =
        json!({ "paths": [gear.to_string()], "kind": "linear", "direction": [0, 1, 0], "spacing": 100, "count": 3 });
    tool(&mut state, "assembly_pattern", row);
    after("patterned", &mut state);
    for step in ["pattern undone", "move undone", "float undone", "washer undone"] {
        assembly::apply(&mut state, AssemblyAction::Undo);
        after(step, &mut state);
    }
}

/// The built part the first component shows, as a click on one of its faces asks for it.
fn built(state: &mut AppState, kernel: &Arc<CatallaxKernel>) -> Arc<Mutex<soliddraft_model::Document>> {
    let session = state.assembly.session.as_mut().unwrap();
    let placed = session.components()[0];
    let definition = session.doc.table().definition(placed);
    session.doc.exact(definition, &KernelSource::new(kernel.clone())).unwrap()
}

#[test]
fn a_gear_that_is_placed_again_moved_or_copied_is_not_built_again() {
    let folder = std::env::temp_dir().join(format!("soliddraft-gear-builds-{}", std::process::id()));
    let kernel = Arc::new(CatallaxKernel::with_operation_log());
    let extruded = |kernel: &CatallaxKernel| {
        let log = kernel.take_diagnostics().unwrap();
        log["calls"].as_array().unwrap().iter().filter(|call| call["operation"] == "extrude").count()
    };
    gear_rearranged(&folder, &kernel, |what, state| {
        // Making a part builds it, once. Nothing after that does.
        let made = usize::from(what == "placed" || what == "another part placed");
        built(state, &kernel);
        assert_eq!(extruded(&kernel), made, "{what}");
    });
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn the_kept_gear_is_the_one_its_file_builds() {
    let folder = std::env::temp_dir().join(format!("soliddraft-gear-kept-{}", std::process::id()));
    let kernel = Arc::new(CatallaxKernel::with_operation_log());
    let mut fresh = None;
    gear_rearranged(&folder, &kernel, |what, state| {
        let (volume, faces) = fresh.get_or_insert_with(|| {
            let file = std::fs::read(folder.join("Spur gear.dwprt")).unwrap();
            shape(&soliddraft_model::Document::from_bytes(&file, soliddraft_app::startup::kernel()).unwrap())
        });
        let kept = shape(&built(state, &kernel).lock().unwrap());
        close(kept.0, *volume, what);
        assert_eq!(&kept.1, faces, "{what}");
    });
    std::fs::remove_dir_all(&folder).unwrap();
}

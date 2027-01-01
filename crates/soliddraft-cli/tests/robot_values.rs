//! Simulator values edited in a robot file of each format come back through
//! `soliddraft asm read-values`, by the same ids: the robot is built through the MCP tools,
//! exported and read back by the command line.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};

struct Dir(PathBuf);

impl Dir {
    fn new() -> Dir {
        let dir =
            std::env::temp_dir().join(format!("soliddraft-robot-values-{}", soliddraft_document::DocumentId::new()));
        std::fs::create_dir_all(&dir).unwrap();
        Dir(dir)
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_soliddraft"));
        command.args(args).current_dir(&self.0).env("SOLIDDRAFT_CONFIG_DIR", self.0.join(".config"));
        command
    }

    fn ok(&self, args: &[&str]) -> String {
        let out = self.command(args).output().expect("running soliddraft");
        assert!(out.status.success(), "soliddraft {args:?} failed: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap()
    }

    fn json(&self, args: &[&str]) -> Value {
        let stdout = self.ok(args);
        // A command that changes the assembly says so on a line after its answer.
        let first = stdout.lines().next().unwrap_or_default();
        let read = serde_json::from_str(first).or_else(|_| serde_json::from_str(stdout.trim()));
        read.unwrap_or_else(|e| panic!("{e}: {stdout}"))
    }

    fn text(&self, name: &str) -> String {
        std::fs::read_to_string(self.0.join(name)).unwrap()
    }

    fn put(&self, name: &str, text: &str) {
        std::fs::write(self.0.join(name), text).unwrap();
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Two pins, one hinged on the other with stops, saved as `rig.dwasm`.
fn hinged(dir: &Dir) {
    let mut child = dir.command(&["mcp"]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().expect("soliddraft mcp");
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut next = 0;
    let mut request = |method: &str, params: Value| -> Value {
        next += 1;
        writeln!(input, "{}", json!({ "jsonrpc": "2.0", "id": next, "method": method, "params": params })).unwrap();
        input.flush().unwrap();
        let mut line = String::new();
        output.read_line(&mut line).unwrap();
        serde_json::from_str::<Value>(&line).unwrap_or_else(|e| panic!("{e}: {line}"))["result"].clone()
    };
    request(
        "initialize",
        json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "t", "version": "1" } }),
    );
    let mut call = |name: &str, arguments: Value| -> Value {
        let result = request("tools/call", json!({ "name": name, "arguments": arguments }));
        assert_eq!(result["isError"], false, "{name}: {result}");
        result["structuredContent"].clone()
    };
    let circle = json!({ "shape": "circle", "center": [0, 0, 0], "diameter": 8 });
    call("sketch", json!({ "plane": "top", "shapes": [circle] }));
    call("extrude", json!({ "sketch": "Sketch1", "depth": 30, "flip": false }));
    call("set_material", json!({ "material": "Test stock", "density_kg_m3": 2700 }));
    let pin = dir.0.join("pin.dwprt");
    call("save", json!({ "path": pin }));
    let made = call("make_assembly", json!({}));
    let first: u64 = made["assembly"]["components"][0]["path"].as_str().unwrap().parse().unwrap();
    call("assembly_mate_origin", json!({ "name": "Fixed", "component": first, "align_axes": true }));
    let second = call("insert_component", json!({ "paths": [pin] }));
    let second: u64 = second["inserted"].as_str().unwrap().parse().unwrap();
    let face = |c: u64, which: &str| json!({ "component": c, "feature": "Boss-Extrude1", "generator": which });
    let hinge = json!({
        "name": "H",
        "axes": [face(first, "side"), face(second, "side")],
        "planes": [face(first, "end_cap"), face(second, "start_cap")],
        "plane_alignment": "opposed",
        "angle_limits": [-45, 45],
    });
    call("assembly_mate_hinge", hinge);
    call("assembly_save", json!({ "path": dir.0.join("rig.dwasm") }));
    drop(input);
    assert!(child.wait().unwrap().success());
}

/// The stored values of the one moving joint and of its child link, and their ids.
fn stored(dir: &Dir) -> (Value, Value) {
    let robot = dir.json(&["asm", "robot", "rig.dwasm", "--json"]);
    let joint = robot["joints"].as_array().unwrap().iter().find(|j| j["motion"] != "fixed").unwrap().clone();
    let child = robot["links"][joint["child"].as_u64().unwrap() as usize].clone();
    (joint, child)
}

/// `text` with the first `from` after `after` replaced.
fn changed(text: &str, after: &str, from: &str, to: &str) -> String {
    let at = text.find(after).unwrap_or_else(|| panic!("no {after} in {text}"));
    let found = at + text[at..].find(from).unwrap_or_else(|| panic!("no {from} after {after} in {text}"));
    format!("{}{to}{}", &text[..found], &text[found + from.len()..])
}

fn values(joint: &Value) -> [Option<f64>; 4] {
    ["effort", "velocity", "damping", "friction"].map(|key| joint["values"][key].as_f64())
}

fn friction(link: &Value) -> Option<f64> {
    link["values"]["friction"][0].as_f64()
}

fn read(dir: &Dir, name: &str) -> Value {
    dir.json(&["asm", "read-values", "rig.dwasm", name, "--json"])
}

#[test]
fn values_edited_in_an_sdf_file_come_back_by_id_and_keep_what_it_adds() {
    let dir = Dir::new();
    hinged(&dir);
    dir.ok(&["asm", "export", "rig.dwasm", "arm.sdf"]);
    // Read straight back, an export changes nothing.
    let same = read(&dir, "arm.sdf");
    assert_eq!(same["notes"], json!([]), "{same}");
    assert_eq!(values(&stored(&dir).0), [None; 4]);

    let (joint, child) = stored(&dir);
    let name = joint["name"].as_str().unwrap().to_owned();
    let link = child["name"].as_str().unwrap().to_owned();
    let text = dir.text("arm.sdf");
    let at = format!("<joint name=\"{name}\"");
    let text = changed(&text, &at, "<effort>100</effort>", "<effort>55</effort>");
    let text = changed(
        &text,
        &at,
        "</limit>",
        "</limit>\n        <dynamics><damping>0.7</damping><friction>0.2</friction><spring_stiffness>3</spring_stiffness></dynamics>",
    );
    // Another tool's friction, on every shape of the link, and a plugin of the model's.
    let start = text.find(&format!("<link name=\"{link}\"")).unwrap();
    let end = start + text[start..].find("</link>").unwrap();
    let rough = text[start..end].replace(
        "</collision>",
        "<surface><friction><ode><mu>0.8</mu><mu2>0.8</mu2></ode></friction></surface></collision>",
    );
    let text = format!("{}{rough}{}", &text[..start], &text[end..]);
    let text = changed(
        &text,
        "<model ",
        "</model>",
        "<plugin name=\"drive\" filename=\"libdrive.so\"><joint_name>NAME</joint_name></plugin>\n  </model>",
    )
    .replace("NAME", &name);
    dir.put("edited.sdf", &text);
    let got = read(&dir, "edited.sdf");
    assert_eq!(got["notes"], json!([]), "{got}");
    let (after, child) = stored(&dir);
    let velocity = None;
    assert_eq!(values(&after), [Some(55.0), velocity, Some(0.7), Some(0.2)]);
    assert_eq!(friction(&child), Some(0.8));
    assert_eq!((after["id"].clone(), child["id"].clone()), (joint["id"].clone(), stored(&dir).1["id"].clone()));

    // They go out again, with what was added, under the part's new name.
    let components = dir.json(&["asm", "tree", "rig.dwasm", "--json"]);
    let turning = components[1]["path"].as_str().unwrap();
    dir.ok(&["asm", "rename", "rig.dwasm", turning, "forearm"]);
    dir.ok(&["asm", "export", "rig.dwasm", "arm.sdf"]);
    let out = dir.text("arm.sdf");
    let renamed = stored(&dir).0["name"].as_str().unwrap().to_owned();
    for kept in [
        "<effort>55</effort>",
        "<damping>0.7</damping>",
        "<spring_stiffness>3</spring_stiffness>",
        "<mu>0.8</mu>",
        "<plugin name=\"drive\" filename=\"libdrive.so\">",
        &format!("<joint_name>{renamed}</joint_name>"),
    ] {
        assert!(out.contains(kept), "{kept} is not in {out}");
    }
    assert_eq!(out.matches("<dynamics>").count(), 1, "{out}");
    let same = read(&dir, "arm.sdf");
    assert_eq!(same["notes"], json!([]), "{same}");
}

#[test]
fn values_edited_in_an_openusd_file_come_back_by_id() {
    let dir = Dir::new();
    hinged(&dir);
    dir.ok(&["asm", "export", "rig.dwasm", "arm.usda"]);
    let same = read(&dir, "arm.usda");
    assert_eq!(same["notes"], json!([]), "{same}");
    assert_eq!(values(&stored(&dir).0), [None; 4]);

    let (joint, child) = stored(&dir);
    let name = joint["name"].as_str().unwrap().to_owned();
    let text = dir.text("arm.usda");
    let at = format!("def PhysicsRevoluteJoint \"{name}\"");
    let text = changed(&text, &at, "drive:angular:physics:maxForce = 100", "drive:angular:physics:maxForce = 55");
    // 0.01 per degree per second is 0.5729578 per radian per second; 90 degrees is a
    // quarter turn.
    let text = changed(&text, &at, "drive:angular:physics:damping = 0", "drive:angular:physics:damping = 0.01");
    let text = changed(
        &text,
        &at,
        "float state:angular:physics:position",
        "float physxJointAxis:angular:maxJointVelocity = 90\n            \
         float physxJointAxis:angular:staticFrictionEffort = 0.2\n            \
         float physxJointAxis:angular:dynamicFrictionEffort = 0.2\n            \
         float state:angular:physics:position",
    );
    // A mass, which the model decides.
    let text = changed(&text, "float physics:mass = ", "physics:mass = ", "physics:mass = 9");
    dir.put("edited.usda", &text);
    let got = read(&dir, "edited.usda");
    let notes = got["notes"].to_string();
    assert!(notes.contains("the model decides these") && notes.contains("physics:mass"), "{got}");
    let after = stored(&dir).0;
    let [effort, velocity, damping, drag] = values(&after);
    assert_eq!((effort, drag), (Some(55.0), Some(0.2)));
    assert!((velocity.unwrap() - std::f64::consts::FRAC_PI_2).abs() < 1e-6, "{velocity:?}");
    assert!((damping.unwrap() - 0.01_f64.to_degrees()).abs() < 1e-6, "{damping:?}");
    assert_eq!(after["id"], joint["id"]);

    // Stored friction of a link goes out as its physics material, and an edit of that
    // material comes back.
    let id = child["id"].as_str().unwrap();
    dir.ok(&["asm", "value", "rig.dwasm", id, "friction=0.5"]);
    dir.ok(&["asm", "export", "rig.dwasm", "arm.usda"]);
    let text = dir.text("arm.usda").replace("Friction = 0.5\n", "Friction = 0.9\n");
    dir.put("edited.usda", &text);
    read(&dir, "edited.usda");
    assert_eq!(friction(&stored(&dir).1), Some(0.9));

    // Another name for the part: the values follow it.
    let components = dir.json(&["asm", "tree", "rig.dwasm", "--json"]);
    dir.ok(&["asm", "rename", "rig.dwasm", components[1]["path"].as_str().unwrap(), "forearm"]);
    let renamed = read(&dir, "edited.usda");
    assert_eq!(values(&stored(&dir).0)[0], Some(55.0), "{renamed}");
    assert_eq!(friction(&stored(&dir).1), Some(0.9), "{renamed}");
}

#[test]
fn a_value_that_cannot_be_read_leaves_the_stored_one_in_every_format() {
    let dir = Dir::new();
    hinged(&dir);
    let (joint, child) = stored(&dir);
    let (id, link) = (joint["id"].as_str().unwrap(), child["id"].as_str().unwrap());
    dir.ok(&["asm", "value", "rig.dwasm", id, "effort=12", "velocity=2", "damping=0.16", "friction=0.26"]);
    dir.ok(&["asm", "value", "rig.dwasm", link, "friction=0.5"]);
    let stored_now = || {
        let (joint, child) = stored(&dir);
        (values(&joint), friction(&child))
    };
    let was = stored_now();
    // Each format's damping of the joint and friction of the link, spoilt.
    let spoilt: [(&str, [(&str, &str); 2]); 4] = [
        ("urdf", [("damping=\"0.16\"", "damping=\"banana-0.16\""), ("<mu1>0.5<", "<mu1>banana<")]),
        ("xml", [("damping=\"0.16\"", "damping=\"banana-0.16\""), ("friction=\"0.5", "friction=\"banana")]),
        ("sdf", [("<damping>0.16<", "<damping>banana-0.16<"), ("<mu>0.5<", "<mu>banana<")]),
        (
            "usda",
            [
                ("float drive:angular:physics:damping = ", "string drive:angular:physics:damping = \"banana-0.16\" #"),
                ("float physics:staticFriction = 0.5", "float physics:staticFriction = nan"),
            ],
        ),
    ];
    for (ending, edits) in spoilt {
        let name = format!("arm.{ending}");
        dir.ok(&["asm", "export", "rig.dwasm", &name]);
        let mut text = dir.text(&name);
        for (from, to) in edits {
            assert!(text.contains(from), "no {from} in {text}");
            text = text.replacen(from, to, 1);
        }
        dir.put(&name, &text);
        let got = read(&dir, &name);
        let notes = got["notes"].to_string();
        let damping = format!("damping of {}", joint["name"].as_str().unwrap());
        let drag = format!("friction of {}", child["name"].as_str().unwrap());
        for said in ["could not be read", "banana", damping.as_str(), drag.as_str()] {
            assert!(notes.contains(said), "{ending}: no {said} in {got}");
        }
        assert!(!notes.contains("were removed"), "{ending}: {got}");
        assert_eq!(stored_now(), was, "{ending}: {got}");
    }
}

#[test]
fn a_file_that_is_no_robot_is_refused() {
    let dir = Dir::new();
    hinged(&dir);
    dir.put("empty.usda", "#usda 1.0\n(\n    defaultPrim = \"W\"\n)\ndef Xform \"W\" {}\n");
    let out = dir.command(&["asm", "read-values", "rig.dwasm", "empty.usda"]).output().unwrap();
    assert!(!out.status.success());
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(said.contains("names none of this robot's links or joints"), "{said}");
    assert!(Path::new(&dir.0).join("rig.dwasm").exists());
}

//! The live link: a simulator moves the open assembly's joints and reads where its links
//! are, by the ids robot export writes. It listens on this computer only, is off until
//! the user turns it on, and changes nothing in the assembly: the pose is only shown, and
//! the assembled positions come back when the simulator disconnects.
//!
//! One connection at a time, one JSON object a line each way. `{"op":"robot"}` lists the
//! links and joints with their ids, values and positions. `{"op":"move","joints":{id:
//! position}}` moves joints and answers with each link's pose; a position is radians or
//! metres from where the assembly has the joint, or a list for a joint with more than one
//! freedom. The first line that is not such an object ends the connection, so a web page
//! cannot speak to it.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Map, Value, json};
use soliddraft_document::ContentHash;
use soliddraft_scene::export::{Articulation, ExportJoint, JointMotion, Positions, freedoms};

use crate::state::AppState;

/// The port it asks for, so a simulator's script can name it; a free one when that is
/// taken.
const PORT: u16 = 47_800;
/// The longest line it takes.
const LONGEST: u64 = 1 << 20;

enum Call {
    Line(Value, Sender<Value>),
    Closed,
}

type Waker = Arc<dyn Fn() + Send + Sync>;

/// A running live link.
pub struct LiveLink {
    addr: SocketAddr,
    calls: Receiver<Call>,
    stop: Arc<AtomicBool>,
    peer: Arc<Mutex<Option<TcpStream>>>,
    /// The model of one revision of the assembly.
    model: Option<(ContentHash, Articulation)>,
    positions: Positions,
}

impl Drop for LiveLink {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Ok(peer) = self.peer.lock()
            && let Some(peer) = peer.as_ref()
        {
            let _ = peer.shutdown(Shutdown::Both);
        }
        // Wake the accept loop so it sees the flag.
        let _ = TcpStream::connect_timeout(&self.addr, Duration::from_millis(200));
    }
}

/// Serves one connection until it closes or says something else.
fn serve(stream: TcpStream, calls: &Sender<Call>, wake: Option<&Waker>) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut writer = stream;
    let mut line = Vec::new();
    loop {
        line.clear();
        if (&mut reader).take(LONGEST).read_until(b'\n', &mut line)? == 0 || line.last() != Some(&b'\n') {
            return Ok(());
        }
        let Ok(said) = serde_json::from_slice::<Value>(&line) else { return Ok(()) };
        if !said["op"].is_string() {
            return Ok(());
        }
        let (reply, answer) = channel();
        if calls.send(Call::Line(said, reply)).is_err() {
            return Ok(());
        }
        if let Some(wake) = wake {
            wake();
        }
        let Ok(answer) = answer.recv_timeout(Duration::from_secs(60)) else { return Ok(()) };
        writeln!(writer, "{answer}")?;
    }
}

/// A frame as a position in metres and a quaternion w, x, y, z.
fn pose(frame: &glam::DMat4) -> Value {
    let (_, q, t) = frame.to_scale_rotation_translation();
    json!({ "position": (t * 0.001).to_array(), "rotation": [q.w, q.x, q.y, q.z] })
}

/// A joint's limits in the units its position takes.
fn limits(j: &ExportJoint) -> Option<[f64; 2]> {
    let to_si = |v: f64| if j.motion == JointMotion::Prismatic { v * 0.001 } else { v.to_radians() };
    j.limits.map(|l| l.map(to_si))
}

fn robot(a: &Articulation, positions: &Positions) -> Value {
    let positions = a.positions(positions);
    let frames = a.link_frames(&positions);
    let links: Vec<Value> = a
        .links
        .iter()
        .zip(&frames)
        .map(|(l, frame)| json!({ "id": l.id, "name": l.name, "values": l.values, "pose": pose(frame) }))
        .collect();
    let tree = a.joints.iter().enumerate().map(|(k, j)| (j, positions.get(&k)));
    let joints: Vec<Value> = tree
        .chain(a.loops.iter().map(|j| (j, None)))
        .map(|(j, position)| {
            json!({
                "id": j.id,
                "name": j.name,
                "motion": j.motion.words(),
                "parent": a.links[j.parent].id,
                "child": a.links[j.child].id,
                "limits": limits(j),
                "values": j.values,
                "position": position,
            })
        })
        .collect();
    json!({ "robot": a.name, "links": links, "joints": joints })
}

/// The positions a `move` gives, all of them or an error.
fn given(a: &Articulation, joints: &Map<String, Value>) -> Result<Positions, String> {
    let mut out = Positions::new();
    for (id, value) in joints {
        let (k, joint) = a.joint_by_id(id).ok_or_else(|| format!("the robot has no joint {id}"))?;
        if k >= a.joints.len() {
            return Err(format!("{id} closes a loop: move the other joints of the loop"));
        }
        let values: Option<Vec<f64>> = match value {
            Value::Array(values) => values.iter().map(Value::as_f64).collect(),
            value => value.as_f64().map(|v| vec![v]),
        };
        let wanted = freedoms(joint.motion);
        match values.filter(|v| v.len() == wanted && wanted > 0) {
            Some(values) => out.insert(k, values),
            None => return Err(format!("{id} is a {} joint and takes {wanted} numbers", joint.motion.words())),
        };
    }
    Ok(out)
}

impl LiveLink {
    /// Starts listening; `wake` runs after each line so an idle interface answers it.
    pub fn start(wake: Option<Waker>) -> Result<LiveLink, String> {
        let listener = TcpListener::bind(("127.0.0.1", PORT))
            .or_else(|_| TcpListener::bind(("127.0.0.1", 0)))
            .map_err(|e| format!("The live link cannot listen: {e}"))?;
        let addr = listener.local_addr().map_err(|e| format!("The live link cannot listen: {e}"))?;
        let stop = Arc::new(AtomicBool::new(false));
        let peer = Arc::new(Mutex::new(None));
        let (tx, calls) = channel();
        let (stopping, current) = (stop.clone(), peer.clone());
        std::thread::Builder::new()
            .name("live-link".into())
            .spawn(move || {
                for stream in listener.incoming() {
                    if stopping.load(Ordering::SeqCst) {
                        break;
                    }
                    let Ok(stream) = stream else { continue };
                    if let Ok(mut current) = current.lock() {
                        *current = stream.try_clone().ok();
                    }
                    if let Err(e) = serve(stream, &tx, wake.as_ref()) {
                        log::debug!("live link connection closed: {e}");
                    }
                    // The handle kept for turning the link off would hold it open.
                    if let Ok(mut current) = current.lock()
                        && let Some(done) = current.take()
                    {
                        let _ = done.shutdown(Shutdown::Both);
                    }
                    if tx.send(Call::Closed).is_err() {
                        break;
                    }
                    if let Some(wake) = &wake {
                        wake();
                    }
                }
            })
            .map_err(|e| format!("The live link cannot start: {e}"))?;
        Ok(LiveLink { addr, calls, stop, peer, model: None, positions: Positions::new() })
    }

    /// Where a simulator connects.
    pub fn address(&self) -> SocketAddr {
        self.addr
    }

    /// Answers what has arrived.
    pub fn service(&mut self, state: &mut AppState) {
        while let Ok(call) = self.calls.try_recv() {
            match call {
                Call::Line(said, reply) => {
                    let answer = self.answer(&said, state).unwrap_or_else(|e| json!({ "error": e }));
                    let _ = reply.send(answer);
                }
                Call::Closed => {
                    self.positions.clear();
                    if let Some(s) = state.assembly.session.as_mut() {
                        s.doc.end_pose();
                    }
                }
            }
        }
    }

    fn answer(&mut self, said: &Value, state: &mut AppState) -> Result<Value, String> {
        let s = state.assembly.session.as_mut().ok_or("no assembly is open")?;
        let revision = s.doc.revision();
        if self.model.as_ref().is_none_or(|(at, _)| *at != revision) {
            self.positions.clear();
            self.model = Some((revision, super::robot::model(state)?));
        }
        let Some((_, a)) = &self.model else { return Err("there is no model".into()) };
        match said["op"].as_str() {
            Some("robot") => Ok(robot(a, &self.positions)),
            Some("move") => {
                let joints = said["joints"].as_object().ok_or("move takes joints by id")?;
                self.positions.extend(given(a, joints)?);
                let frames = a.link_frames(&self.positions);
                let s = state.assembly.session.as_mut().ok_or("no assembly is open")?;
                s.doc.show_pose(&a.part_places(&frames));
                let links: Map<String, Value> =
                    a.links.iter().zip(&frames).map(|(l, f)| (l.id.clone(), pose(f))).collect();
                Ok(json!({ "links": links }))
            }
            _ => Err("the operations are robot and move".into()),
        }
    }
}

impl AppState {
    /// Turns the live link on or off.
    pub fn set_live_link(&mut self, on: bool, wake: Option<Waker>) -> Result<(), String> {
        if !on {
            self.live_link = None;
            if let Some(s) = self.assembly.session.as_mut() {
                s.doc.end_pose();
            }
        } else if self.live_link.is_none() {
            self.live_link = Some(LiveLink::start(wake)?);
        }
        Ok(())
    }

    /// Answers the live link's waiting lines.
    pub fn service_live_link(&mut self) {
        if let Some(mut link) = self.live_link.take() {
            link.service(self);
            self.live_link = Some(link);
        }
    }
}

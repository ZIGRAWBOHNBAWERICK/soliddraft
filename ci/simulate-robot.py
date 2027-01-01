#!/usr/bin/env python3
"""Runs an exported MJCF robot in MuJoCo under control.

usage: simulate-robot.py ROBOT.xml EXPECTED.json [--link HOST:PORT]

ROBOT.xml is SolidDraft's export of the arm and gripper, EXPECTED.json what the assembly says
of it (crates/soliddraft-scene/tests/robot.rs). The script adds what a controller needs, one
position servo to each joint, and checks:

- nothing starts inside anything else, and each link weighs what the assembly says;
- each joint, driven on its own, goes to a target and back, the child turning or sliding the
  way the assembly's axis says, with loops and couplings holding;
- a joint stops at its limit, and its servo never gives more than the joint's stored effort;
- the gripper holds a block in the air, carries it when the arm moves, and drops it when it
  opens.

With --link it also speaks to SolidDraft's live link while MuJoCo runs: it sends the joint
positions by the ids in the file and checks that SolidDraft puts every link where MuJoCo has
it.
"""
import json
import pathlib
import socket
import sys
import tempfile
import xml.etree.ElementTree as xml

import mujoco
import numpy as np

# How far two shapes may reach into each other at the start, and while moving.
TOUCH, MOVING_TOUCH = 1e-5, 1e-3
# The servos' natural frequency, rad/s, and the step of the simulation, s.
SPEED, STEP = 12.0, 0.001
# How near a joint comes to its target, rad or m, and how near a loop stays closed, m.
REACHED_TURN, REACHED_SLIDE, CLOSED = 2e-3, 2e-4, 5e-4
# The block the gripper holds, kg.
BLOCK = 0.005


class Findings(list):
    def need(self, ok, what):
        if not ok and what not in self:
            self.append(what)


class Link:
    """SolidDraft's live link: one JSON object a line each way."""

    def __init__(self, address):
        host, port = address.rsplit(":", 1)
        self.socket = socket.create_connection((host, int(port)), timeout=120)
        self.lines = self.socket.makefile("rw", encoding="utf-8")
        self.asked = 0
        self.robot = self.ask({"op": "robot"})

    def ask(self, line):
        self.lines.write(json.dumps(line) + "\n")
        self.lines.flush()
        answer = self.lines.readline()
        if not answer:
            raise RuntimeError("the live link closed")
        self.asked += 1
        answer = json.loads(answer)
        if "error" in answer:
            raise RuntimeError(f"the live link says {answer['error']}")
        return answer


class Robot:
    def __init__(self, path, block=None):
        """The model at `path` with a servo on each joint, and with a free block of half sizes
        and place `block` when given."""
        tree = xml.parse(path)
        root = tree.getroot()
        # The export's names for its bodies' and joints' ids.
        self.ids = {"body": {}, "joint": {}}
        for text in root.iterfind("custom/text"):
            for kind, ids in self.ids.items():
                prefix = f"soliddraft_{kind}_"
                if text.get("name").startswith(prefix):
                    ids[text.get("name")[len(prefix):]] = text.get("data")
        self.joints = [joint.get("name") for joint in root.find("worldbody").iter("joint")]
        actuators = xml.SubElement(root, "actuator")
        for name in self.joints:
            xml.SubElement(actuators, "general", name=name, joint=name, biastype="affine")
        # Elliptic friction with no slip, or a held block creeps out of the fingers.
        xml.SubElement(root, "option", timestep=str(STEP), integrator="implicitfast", cone="elliptic",
                       impratio="10", noslip_iterations="4")
        if block:
            size, place = block
            body = xml.SubElement(root.find("worldbody"), "body", name="block", pos=" ".join(map(str, place)))
            xml.SubElement(body, "freejoint", name="block")
            # The export weighs only shapes of group 3.
            xml.SubElement(body, "geom", name="block", type="box", group="3", mass=str(BLOCK),
                           friction="1.5 0.01 0.001", condim="4", size=" ".join(map(str, size)))
        # Beside the export, where its meshes are found.
        with tempfile.NamedTemporaryFile("wb", suffix=".xml", dir=path.parent, delete=False) as out:
            tree.write(out)
        try:
            self.model = mujoco.MjModel.from_xml_path(out.name)
        finally:
            pathlib.Path(out.name).unlink()
        self.data = mujoco.MjData(self.model)
        mujoco.mj_forward(self.model, self.data)
        self.start = self.data.xpos.copy(), self.data.xmat.copy()
        self.damping = self.model.dof_damping.copy()
        self.deepest = 0.0

    def joint(self, name):
        return self.model.joint(name)

    def position(self, name):
        return float(self.data.qpos[self.joint(name).qposadr[0]])

    def servos(self, driven, firm=None):
        """Holds the joints named in `driven` with their servos, and damps the others. A joint in
        `firm` takes the stiffness given there, to press on what it meets."""
        model = self.model
        for i, name in enumerate(self.joints):
            dof = self.joint(name).dofadr[0]
            mass = 1.0 / model.dof_invweight0[dof]
            stiff = (firm or {}).get(name, mass * SPEED**2)
            damped = 2.0 * np.sqrt(mass * stiff)
            on = name in driven
            model.actuator_gainprm[i, 0] = stiff if on else 0.0
            model.actuator_biasprm[i, 1] = -stiff if on else 0.0
            model.actuator_biasprm[i, 2] = -damped if on else 0.0
            model.dof_damping[dof] = self.damping[dof] + (0.0 if on else 0.2 * damped)

    def run(self, targets, seconds, found, what, link=None):
        """Drives the servos to `targets` for `seconds`."""
        model, data = self.model, self.data
        for name, target in targets.items():
            data.ctrl[self.joints.index(name)] = target
        ids = {name: model.joint(name).id for name in self.joints}
        efforts = {name: model.jnt_actfrcrange[j][1] for name, j in ids.items() if model.jnt_actfrclimited[j]}
        for step in range(round(seconds / STEP)):
            mujoco.mj_step(model, data)
            for name, most in efforts.items():
                given = abs(data.qfrc_actuator[model.joint(name).dofadr[0]])
                found.need(given <= most + 1e-9, f"{what}: the servo of {name} gives {given}, more than its {most}")
            for contact in data.contact:
                a, b = (model.body(model.geom_bodyid[g]).name for g in contact.geom)
                if "block" not in (a, b) and contact.dist < -MOVING_TOUCH:
                    found.append(f"{what}: {a} and {b} run {-contact.dist:.4f} m into each other")
                    return
            if link and step % 50 == 0:
                self.show(link, found, what)
        found.need(np.isfinite(data.qpos).all() and not any(w.number for w in data.warning), f"{what}: it goes wrong")
        for kind, error in zip(data.efc_type, data.efc_pos):
            if kind == mujoco.mjtConstraint.mjCNSTR_EQUALITY:
                found.need(abs(error) <= CLOSED, f"{what}: a loop or coupling is {error} apart")
        if link:
            self.show(link, found, what)

    def show(self, link, found, what):
        """Sends the joints' positions to SolidDraft and compares where it puts the links."""
        mujoco.mj_kinematics(self.model, self.data)
        move = {self.ids["joint"][name]: self.position(name) for name in self.joints}
        poses = link.ask({"op": "move", "joints": move})["links"]
        for name, id in self.ids["body"].items():
            body = self.data.body(name)
            pose = poses[id]
            apart = np.linalg.norm(np.array(pose["position"]) - body.xpos)
            turned = 1.0 - abs(float(np.dot(pose["rotation"], body.xquat)))
            found.need(apart <= 1e-6 and turned <= 1e-9,
                       f"{what}: SolidDraft has {name} {apart} m and {turned} from where MuJoCo has it")

    def moved(self, name, axis):
        """How far joint `name` has turned or slid its child against its parent about or along
        `axis`, in the world as it started."""
        child = self.joint(name).bodyid[0]
        parent = self.model.body_parentid[child]
        places, turns = self.start
        data = self.data
        turn0, turn1 = (turns[i].reshape(3, 3) for i in (parent, child))
        now0, now1 = (data.xmat[i].reshape(3, 3) for i in (parent, child))
        if self.joint(name).type[0] == mujoco.mjtJoint.mjJNT_SLIDE:
            # The child's place in its parent's frame, then and now, back in the world.
            before = turn0.T @ (places[child] - places[parent])
            after = now0.T @ (data.xpos[child] - data.xpos[parent])
            return float(np.dot(turn0 @ (after - before), axis))
        change = turn0 @ (now0.T @ now1) @ (turn1.T @ turn0) @ turn0.T
        about = np.array([change[2, 1] - change[1, 2], change[0, 2] - change[2, 0], change[1, 0] - change[0, 1]])
        angle = np.arctan2(np.linalg.norm(about) / 2.0, (np.trace(change) - 1.0) / 2.0)
        return float(angle * np.sign(np.dot(about, axis)))


def start(found, robot, expected):
    for contact in robot.data.contact:
        a, b = (robot.model.body(robot.model.geom_bodyid[g]).name for g in contact.geom)
        found.need(contact.dist >= -TOUCH, f"{a} and {b} start {-contact.dist:.6f} m inside each other")
    for name, want in expected["links"].items():
        mass = float(robot.model.body(name).mass[0])
        found.need(abs(mass - want["mass"]) <= 1e-9, f"{name} weighs {mass}, not {want['mass']}")
    total = float(robot.model.body_mass.sum())
    found.need(abs(total - expected["total"]) <= 1e-9, f"the robot weighs {total}, not {expected['total']}")
    found.need(set(expected["joints"]) == set(robot.joints), f"the joints are {robot.joints}")


def each_joint(found, path, expected, link):
    for name in expected["joints"]:
        robot = Robot(path)
        joint = robot.joint(name)
        slides = joint.type[0] == mujoco.mjtJoint.mjJNT_SLIDE
        near = REACHED_SLIDE if slides else REACHED_TURN
        low, high = joint.range if joint.limited[0] else (None, None)
        target = high / 2.0 if joint.limited[0] else (0.004 if slides else 0.4)
        axis = expected["joints"][name]["axis"]
        robot.servos({name})
        for wanted in (target, -target, 0.0):
            what = f"{name} to {wanted:.4f}"
            robot.run({name: wanted}, 6.0, found, what, link)
            at = robot.position(name)
            found.need(abs(at - wanted) <= near, f"{what}: it is at {at}")
            moved = robot.moved(name, axis)
            found.need(abs(moved - wanted) <= 2 * near, f"{what}: the assembly's axis says its child moved {moved}")
        if robot.model.jnt_actfrclimited[joint.id]:
            # Asked for far too much, the servo gives the joint's stored effort and no more.
            robot.data.ctrl[robot.joints.index(name)] = 1e6
            mujoco.mj_forward(robot.model, robot.data)
            most = robot.model.jnt_actfrcrange[joint.id][1]
            given = abs(float(robot.data.qfrc_actuator[joint.dofadr[0]]))
            found.need(abs(given - most) <= 1e-9, f"{name}: asked for all it can, its servo gives {given}, not {most}")
            robot.data.ctrl[robot.joints.index(name)] = 0.0
        if joint.limited[0]:
            for limit, beyond in ((high, high + (high - low) / 4.0), (low, low - (high - low) / 4.0)):
                what = f"{name} past its limit {limit:.4f}"
                robot.run({name: beyond}, 6.0, found, what, link)
                at = robot.position(name)
                found.need(abs(at - limit) <= (high - low) / 100.0, f"{what}: it is at {at}")


def fingers(robot):
    """The two joints a coupling makes mirror each other: the one it follows, and it."""
    model = robot.model
    for i in range(model.neq):
        if model.eq_type[i] == mujoco.mjtEq.mjEQ_JOINT:
            follower, leader = (model.joint(int(j)) for j in (model.eq_obj1id[i], model.eq_obj2id[i]))
            if leader.type[0] == mujoco.mjtJoint.mjJNT_SLIDE:
                return leader.name, follower.name
    raise RuntimeError("the robot has no pair of fingers")


def grip(found, path, expected, link):
    robot = Robot(path)
    leader, follower = fingers(robot)
    data, model = robot.data, robot.model
    axis = np.array(expected["joints"][leader]["axis"])
    jaws = [robot.joint(name).bodyid[0] for name in (leader, follower)]
    boxes = [g for body in jaws for g in range(model.ngeom)
             if model.geom_bodyid[g] == body and model.geom_type[g] == mujoco.mjtGeom.mjGEOM_BOX]
    assert len(boxes) == 2, boxes
    centres = [data.geom_xpos[g].copy() for g in boxes]
    # Each finger's half width along the slide.
    halves = [float(np.abs(data.geom_xmat[g].reshape(3, 3).T @ axis) @ model.geom_size[g]) for g in boxes]
    open_gap = abs(float(np.dot(centres[0] - centres[1], axis))) - sum(halves)
    low = float(robot.joint(leader).range[0])
    closed_gap = open_gap + 2.0 * low
    assert closed_gap < open_gap, (low, open_gap)
    # Between the fingers, wide enough that both meet it half way.
    width = (open_gap + max(closed_gap, 0.0)) / 2.0
    middle = (centres[0] + centres[1]) / 2.0
    size = [width / 2.0 if abs(a) > 0.5 else 0.004 for a in axis]
    robot = Robot(path, (size, middle.tolist()))
    data = robot.data
    for contact in data.contact:
        found.need(contact.dist >= -TOUCH, "the block starts inside the robot")
    # Each finger presses with about 0.15 N on a block that weighs 0.05 N. The servo would
    # take its finger that much farther than where it meets the block.
    robot.servos(set(robot.joints) - {follower}, {leader: 0.15 / abs((closed_gap - width) / 2.0)})
    # The block as the gripper's frame has it.
    hand = int(robot.model.body_parentid[robot.joint(leader).bodyid[0]])

    def held():
        return data.xmat[hand].reshape(3, 3).T @ (data.body("block").xpos - data.xpos[hand])

    # Before the fingers meet it the block is only falling, so close quickly.
    robot.model.opt.gravity[:] = 0.0
    robot.run({leader: low}, 2.0, found, "closing on the block", link)
    robot.model.opt.gravity[:] = (0.0, 0.0, -9.81)
    gripped = held()
    height = float(data.body("block").xpos[2])
    robot.run({leader: low}, 1.0, found, "holding the block", link)
    found.need(abs(float(data.body("block").xpos[2]) - height) <= 1e-3, "the gripper does not hold the block up")
    # The arm carries it: move the shoulder, the first joint, and back.
    for turn in (0.3, 0.0):
        robot.run({robot.joints[0]: turn}, 4.0, found, f"carrying the block to {turn}", link)
        found.need(np.linalg.norm(held() - gripped) <= 2e-3, "the block does not go with the gripper")
    robot.run({leader: 0.0}, 2.0, found, "letting go", link)
    fell = height - float(data.body("block").xpos[2])
    found.need(fell >= 2e-3, f"the block does not fall when the gripper opens: it drops {fell} m")


def main(arguments):
    path, expected = pathlib.Path(arguments[0]).resolve(), json.loads(pathlib.Path(arguments[1]).read_text())
    link = Link(arguments[3]) if arguments[2:3] == ["--link"] else None
    found = Findings()
    start(found, Robot(path), expected)
    each_joint(found, path, expected, link)
    grip(found, path, expected, link)
    for line in found:
        print(f"FAIL {line}")
    said = f", {link.asked} lines with SolidDraft's live link" if link else ""
    print(f"{path.name} run under control in MuJoCo {mujoco.__version__}{said}; {len(found)} findings")
    return int(bool(found))


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))

#!/usr/bin/env python3
"""Reads the robot export with programs that are not SolidDraft.

usage: check-robot-files.py FOLDER

FOLDER is what `SD_ROBOT_PROOF` leaves (crates/soliddraft-scene/tests/robot.rs): the arm and
gripper in all four formats, `expected.json`, and a folder for each other case. Every robot
file under it is read:

- MJCF by MuJoCo, which also steps it;
- URDF by urdfdom's check_urdf and by MuJoCo;
- SDF by libsdformat;
- OpenUSD by NVIDIA's asset validator with its own rules, and by SimReady against the profile
  the file declares.

The arm and gripper are then compared with `expected.json`: each link's mass and centre of
mass, and each moving joint's place and axis.
"""
import json
import logging
import pathlib
import re
import subprocess
import sys
import tempfile

import mujoco
import numpy as np
import sdformat14 as sdf
import simready.validate
from pxr import Gf, Usd, UsdGeom, UsdPhysics

# kg, m and the difference of unit vectors. The files hold 17 digits and single-precision
# USD attributes hold 7.
MASS, LENGTH, AXIS = 1e-6, 1e-6, 1e-5
# How far two shapes may reach into each other at the start: parts that touch.
TOUCH = 1e-5
# The rule categories of usd-validate itself.
USD_RULES = ("Basic", "Geometry", "Layer", "Layout", "Material", "Other", "Physics")
# Left out: large arrays belong in a binary file, but the export is text; and a model's origin
# belongs at the bottom of its bounds, but the export keeps the assembly's, as all formats do.
USD_LEFT_OUT = ("UsdAsciiPerformanceChecker", "AssetPivotPlacementChecker")


class Findings(list):
    def need(self, ok, what):
        if not ok:
            self.append(what)


def compare(found, where, expected, links, joints):
    """`links` is {name: (mass, com)} and `joints` {name: (at, axis)}, both in the world."""
    for name, want in expected["links"].items():
        if name not in links:
            found.append(f"{where}: no link {name}")
            continue
        mass, com = links[name]
        found.need(abs(mass - want["mass"]) <= MASS, f"{where}: {name} weighs {mass}, not {want['mass']}")
        found.need(np.allclose(com, want["com"], atol=LENGTH), f"{where}: {name} has its centre at {com}, not {want['com']}")
    for name, want in expected["joints"].items():
        if name not in joints:
            found.append(f"{where}: no joint {name}")
            continue
        at, axis = joints[name]
        found.need(np.allclose(at, want["at"], atol=LENGTH), f"{where}: {name} is at {at}, not {want['at']}")
        found.need(np.allclose(axis, want["axis"], atol=AXIS), f"{where}: {name} turns about {axis}, not {want['axis']}")


def simulate(found, where, model, expected):
    data = mujoco.MjData(model)
    mujoco.mj_forward(model, data)
    for contact in data.contact:
        a, b = (model.body(model.geom_bodyid[g]).name for g in contact.geom)
        found.need(contact.dist >= -TOUCH, f"{where}: {a} and {b} start {-contact.dist:.6f} m inside each other")
    for kind, error in zip(data.efc_type, data.efc_pos):
        if kind == mujoco.mjtConstraint.mjCNSTR_EQUALITY:
            found.need(abs(error) <= LENGTH, f"{where}: a loop or coupling starts {error} apart")
    if expected:
        links = {model.body(i).name: (float(model.body_mass[i]), data.xipos[i].copy()) for i in range(1, model.nbody)}
        joints = {model.joint(i).name: (data.xanchor[i].copy(), data.xaxis[i].copy()) for i in range(model.njnt)}
        compare(found, where, expected, links, joints)
    for _ in range(500):
        mujoco.mj_step(model, data)
    bad = [w.number for w in data.warning if w.number]
    found.need(np.isfinite(data.qpos).all() and not bad, f"{where}: a second of simulation goes wrong: {bad}")


def mjcf(found, path, expected):
    simulate(found, path.name, mujoco.MjModel.from_xml_path(str(path)), expected)


def urdf(found, path, expected):
    read = subprocess.run(["check_urdf", str(path)], capture_output=True, text=True)
    said = read.stdout + read.stderr
    found.need(read.returncode == 0 and not re.search(r"^(Error|Warning)", said, re.M), f"{path.name}: check_urdf says {said}")
    # MuJoCo finds a URDF's meshes by their file names, and reads no loop or coupling: the
    # loop's joint is not in the file.
    text = path.read_text()
    assets = {}
    for name in re.findall(r'<mesh filename="([^"]+)"', text):
        mesh = path.parent / name
        found.need(mesh.is_file(), f"{path.name}: {name} is not there")
        if mesh.suffix == ".stl" and mesh.is_file():
            assets[mesh.name] = mesh.read_bytes()
    if ".obj" not in text:
        # By default MuJoCo merges a fixed link into its parent, and its mass goes unread.
        kept = re.sub(r"<robot\b[^>]*>", r'\g<0><mujoco><compiler fusestatic="false"/></mujoco>', text, count=1)
        model = mujoco.MjModel.from_xml_string(kept, assets)
        # Its own contacts are all between links, so a URDF's tied links would touch.
        data = mujoco.MjData(model)
        mujoco.mj_forward(model, data)
        if expected:
            links = {model.body(i).name: (float(model.body_mass[i]), data.xipos[i].copy()) for i in range(1, model.nbody)}
            joints = {model.joint(i).name: (data.xanchor[i].copy(), data.xaxis[i].copy()) for i in range(model.njnt)}
            compare(found, f"{path.name} in MuJoCo", expected, links, joints)


def sdformat(found, path, expected):
    root = sdf.Root()
    root.load(str(path))
    model = root.model()
    links, joints = {}, {}
    for i in range(model.link_count()):
        link = model.link_by_index(i)
        pose = link.semantic_pose().resolve("__model__")
        inertial = link.inertial()
        matrix = inertial.mass_matrix()
        found.need(matrix.is_valid(), f"{path.name}: {link.name()} has an inertia no body can have")
        com = (pose * inertial.pose()).pos()
        links[link.name()] = (matrix.mass(), np.array([com.x(), com.y(), com.z()]))
    for i in range(model.joint_count()):
        joint = model.joint_by_index(i)
        pose = joint.semantic_pose().resolve("__model__").pos()
        axis = joint.axis(0)
        along = None
        if axis is not None:
            v = axis.resolve_xyz("__model__")
            along = np.array([v.x(), v.y(), v.z()])
        joints[joint.name()] = (np.array([pose.x(), pose.y(), pose.z()]), along)
    for uri in re.findall(r"<uri>([^<]+)</uri>", path.read_text()):
        found.need((path.parent / uri).is_file(), f"{path.name}: {uri} is not there")
    if expected:
        compare(found, path.name, expected, links, joints)


def validate(found, path):
    """NVIDIA's validator with its own rules. The SimReady packages add the rules of every
    profile to it, so the profile the file declares is checked apart, by `simready_profile`.
    Only failures count: co-located points are a warning, as each face has its own."""
    with tempfile.TemporaryDirectory() as folder:
        report = pathlib.Path(folder) / "report.json"
        options = [word for category in USD_RULES for word in ("--category", category)]
        read = subprocess.run(
            [str(pathlib.Path(sys.executable).parent / "usd-validate"), "--no-init-rules", *options,
             *(word for rule in USD_LEFT_OUT for word in ("--disable-rule", rule)),
             "--json-output", str(report), str(path)],
            capture_output=True, text=True)
        if not report.is_file():
            found.append(f"{path.name}: usd-validate did not finish: {read.stdout}{read.stderr}")
            return
        rules = json.loads(report.read_text())["rules"]
    found.need(rules is not None, f"{path.name}: usd-validate ran no rule")
    for issue in (issue for rule in rules or [] for issue in rule["issues"]):
        if issue["severity"] != "WARNING":
            found.append(f"{path.name}: usd-validate, {issue['rule']['name']}: {issue['message']}")


def simready_profile(found, path, stage):
    declared = stage.GetRootLayer().customLayerData.get("SimReady_Metadata", {}).get("validation", {})
    profile, version = declared.get("profile"), declared.get("profile_version")
    if version not in simready.validate.get_available_profiles().get(profile, []):
        found.append(f"{path.name}: it declares the SimReady profile {profile} {version}, which SimReady does not have")
        return
    result = simready.validate.validate_asset(
        simready.validate.AssetValidationConfig(asset_path=str(path), profile_id=profile, profile_version=version))
    for feature, verdict in result.features_summary.items():
        found.need(not simready.validate.is_blocking_failure(verdict),
                   f"{path.name}: SimReady {profile} {version}, {feature}: {verdict.get('failing requirements')}")


def openusd(found, path, expected):
    validate(found, path)
    stage = Usd.Stage.Open(str(path))
    simready_profile(found, path, stage)
    found.need(UsdGeom.GetStageMetersPerUnit(stage) == 1 and UsdPhysics.GetStageKilogramsPerUnit(stage) == 1,
               f"{path.name}: the units are not metres and kilograms")
    cache = UsdGeom.XformCache()
    world = lambda prim: cache.GetLocalToWorldTransform(prim)
    links, joints = {}, {}
    for prim in stage.Traverse():
        if prim.HasAPI(UsdPhysics.MassAPI):
            mass = UsdPhysics.MassAPI(prim)
            com = world(prim).Transform(Gf.Vec3d(mass.GetCenterOfMassAttr().Get()))
            links[prim.GetName()] = (mass.GetMassAttr().Get(), np.array(com))
        joint = UsdPhysics.Joint(prim)
        if not joint:
            continue
        bodies = joint.GetBody0Rel().GetTargets()
        frame = world(stage.GetPrimAtPath(bodies[0])) if bodies else Gf.Matrix4d(1)
        at = frame.Transform(Gf.Vec3d(joint.GetLocalPos0Attr().Get()))
        turn = Gf.Rotation(Gf.Quatd(joint.GetLocalRot0Attr().Get()))
        axis = frame.TransformDir(turn.TransformDir(Gf.Vec3d(1, 0, 0)))
        joints[prim.GetName()] = (np.array(at), np.array(axis))
    if expected:
        compare(found, path.name, expected, links, joints)


READERS = {".xml": mjcf, ".urdf": urdf, ".sdf": sdformat, ".usda": openusd}


def main(folder):
    folder = pathlib.Path(folder)
    simready.validate.initialize([], [], [])
    logging.disable(logging.CRITICAL)
    expected = json.loads((folder / "expected.json").read_text())
    arm = {folder / f"arm{suffix}" for suffix in READERS}
    files = sorted(path for path in folder.rglob("*") if path.suffix in READERS)
    found = Findings(f"{path.name} was not written" for path in arm if path not in files)
    for path in files:
        try:
            READERS[path.suffix](found, path, expected if path in arm else None)
        except Exception as error:  # A reader that refuses a file is a finding like any other.
            found.append(f"{path.relative_to(folder)}: {type(error).__name__}: {error}")
        print(f"read {path.relative_to(folder)}", flush=True)
    for line in found:
        print(f"FAIL {line}")
    print(f"{len(files)} files read by MuJoCo {mujoco.__version__}, check_urdf, libsdformat, usd-validate and SimReady; "
          f"{len(found)} findings")
    return int(bool(found))


if __name__ == "__main__":
    sys.exit(main(sys.argv[1]))

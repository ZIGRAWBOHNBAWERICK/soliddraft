#!/usr/bin/env python3
"""Release-only metadata, archives and integrity checks. No application hooks."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tarfile
import tomllib
import zipfile

ROOT = Path(__file__).resolve().parent.parent
TARGETS = {
    "linux": ("x86_64-unknown-linux-gnu", ["AppImage", "deb"]),
    "windows": ("x86_64-pc-windows-msvc", ["msi"]),
    "macos": ("universal-apple-darwin", ["dmg"]),
}
# Every release builds the Windows cell; other runs only for a manual catch-up. See docs/ci.md.
DESKTOP = [
    {"platform": "linux", "os": "ubuntu-22.04", "target": "x86_64-unknown-linux-gnu", "formats": "appimage,deb"},
    {"platform": "windows", "os": "windows-2022", "target": "x86_64-pc-windows-msvc", "formats": "wix"},
    {"platform": "macos", "os": "macos-26", "target": "universal-apple-darwin", "formats": "dmg"},
]


def version():
    value = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]["package"]["version"]
    if not re.fullmatch(r"(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)", value):
        raise ValueError("Release versions must be X.Y.Z, without dates or suffixes")
    return value


def check_source(tag):
    branch = f"release/{version()}"
    if tag != f"v{version()}":
        raise ValueError("Release tag must match the workspace version")
    subprocess.run(["git", "merge-base", "--is-ancestor", "HEAD", f"origin/{branch}"],
                   cwd=ROOT, check=True)
    if not user_notes():
        raise ValueError(f"Write {user_notes_path().relative_to(ROOT)}, the release notes for users")
    return branch


def prefix(platform):
    architecture = {"linux": "linux-x86_64", "windows": "windows-x64", "macos": "macos-universal", "web": "web"}
    return f"soliddraft-{version()}-{architecture[platform]}"


def configure(platform):
    target, _ = TARGETS[platform]
    config = json.loads((ROOT / "packaging/Packager.json").read_text())
    config.update(version=version(), targetTriple=target,
                  binariesDir=str(ROOT / "target" / target / "release"),
                  outDir=str(ROOT / "target/packages"))
    # Only the protected tag path supplies signing secrets. Partial credentials fail closed.
    if platform == "macos" and os.environ.get("APPLE_CERTIFICATE"):
        for key in ("APPLE_CERTIFICATE_PASSWORD", "APPLE_SIGNING_IDENTITY", "APPLE_ID", "APPLE_PASSWORD", "APPLE_TEAM_ID"):
            if not os.environ.get(key):
                raise ValueError(f"Missing {key} for signed, notarized macOS distribution")
        config["macos"]["signingIdentity"] = os.environ["APPLE_SIGNING_IDENTITY"]
    if platform == "windows" and os.environ.get("WINDOWS_CERTIFICATE_THUMBPRINT"):
        config["windows"].update(certificateThumbprint=os.environ["WINDOWS_CERTIFICATE_THUMBPRINT"],
                                 digestAlgorithm="sha256", tsp=True,
                                 timestampUrl="http://timestamp.digicert.com")
    # Keep beside the template so its resource paths stay relative to packaging/.
    (ROOT / "packaging/Packager.generated.json").write_text(json.dumps(config, indent=2) + "\n")


def archive(platform, source):
    output = ROOT / "dist"
    output.mkdir(exist_ok=True)
    if platform == "linux":
        with tarfile.open(output / f"{prefix(platform)}.tar.gz", "w:gz") as package:
            for path in (source / "soliddraft-app", ROOT / "LICENSE", ROOT / "NOTICE", ROOT / "THIRD-PARTY.md"):
                package.add(path, arcname=f"{prefix(platform)}/{path.name}")
    else:
        with zipfile.ZipFile(output / f"{prefix(platform)}.zip", "w", zipfile.ZIP_DEFLATED) as package:
            files = sorted(source.rglob("*")) if platform == "web" else [source / "soliddraft-app.exe"]
            for path in files:
                if path.is_file():
                    package.write(path, path.relative_to(source))
            for path in (ROOT / "LICENSE", ROOT / "NOTICE", ROOT / "THIRD-PARTY.md"):
                # A second copy under one name makes unzip stop and ask which to keep.
                if path.name not in package.namelist():
                    package.write(path, path.name)


def collect(platform):
    output = ROOT / "dist"
    output.mkdir(exist_ok=True)
    for extension in TARGETS[platform][1]:
        matches = list((ROOT / "target/packages").glob(f"*.{extension}"))
        if len(matches) != 1:
            raise ValueError(f"Expected one {extension} package, found {matches}")
        shutil.copy2(matches[0], output / f"{prefix(platform)}.{extension}")
    if platform != "macos":
        archive(platform, ROOT / "target" / TARGETS[platform][0] / "release")


def desktop(windows):
    return [cell for cell in DESKTOP if windows or cell["platform"] != "windows"]


def checksums(windows):
    output = ROOT / "dist"
    expected = {
        f"{prefix('linux')}.AppImage", f"{prefix('linux')}.deb", f"{prefix('linux')}.tar.gz",
        f"{prefix('macos')}.dmg", f"{prefix('web')}.zip", "release-notes.md", f"soliddraft-{version()}.spdx.json",
    }
    if windows:
        expected |= {f"{prefix('windows')}.msi", f"{prefix('windows')}.zip"}
    actual = {p.name for p in output.iterdir() if p.is_file()}
    if actual != expected:
        raise ValueError(f"Release inventory mismatch: missing={expected - actual}, extra={actual - expected}")
    lines = []
    for name in sorted(expected):
        with (output / name).open("rb") as stream:
            digest = hashlib.file_digest(stream, "sha256").hexdigest()
        lines.append(f"{digest}  {name}\n")
    (output / "SHA256SUMS").write_text("".join(lines))


def formats(ref):
    path = "crates/soliddraft-document/src/kind.rs"
    text = subprocess.check_output(["git", "show", f"{ref}:{path}"], cwd=ROOT, text=True)
    found = re.findall(r'DocKind::(Part|Assembly|Drawing)\s*=>\s*"(soliddraft-[^"]+/\d+(?:\.\d+)?)"', text)
    if len(found) != 3:
        raise ValueError(f"Cannot read all document format versions at {ref}")
    return dict(found)


def previous_release(releases):
    current = tuple(map(int, version().split(".")))
    candidates = []
    for tag in json.loads(releases.read_text()):
        if not re.fullmatch(r"v\d+\.\d+\.\d+", tag):
            continue
        released = tuple(map(int, tag[1:].split(".")))
        if released < current:
            candidates.append((released, tag))
    return max(candidates)[1] if candidates else ""


def release_commits(ref):
    history = subprocess.check_output(["git", "log", "--format=%H%n%B", ref], cwd=ROOT, text=True)
    commits = set(re.findall(r"^[0-9a-f]{40}$", history, re.MULTILINE))
    # Release branches retain the original merge SHA in git cherry-pick -x trailers.
    commits.update(re.findall(r"^\(cherry picked from commit ([0-9a-f]{40})\)$", history, re.MULTILINE))
    return commits


def pull_request_notes(pulls, previous):
    commits = release_commits("HEAD")
    if previous:
        commits -= release_commits(previous)
    merged = [pr for page in json.loads(pulls.read_text()) for pr in page
              if pr.get("merged_at") and pr.get("merge_commit_sha") in commits]
    merged.sort(key=lambda pr: pr["number"])
    if not merged:
        return "## Merged pull requests\n\nNo merged pull requests in this revision range.\n"
    # The titles are for developers, so the list is folded away.
    return "## Merged pull requests\n\n<details>\n<summary>The changes, for developers</summary>\n\n" + "\n".join(
        f"- {pr['title']} by @{pr['user']['login']} in {pr['html_url']}" for pr in merged
    ) + "\n\n</details>"


def source_revisions():
    revision = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip()
    adapter = ROOT / "crates/soliddraft-kernel-catallax"
    manifest = tomllib.loads((adapter / "Cargo.toml").read_text())
    pins = {dependency["rev"] for name, dependency in manifest["dependencies"].items()
            if name.startswith("catallax-")}
    if len(pins) != 1 or not re.fullmatch(r"[0-9a-f]{40}", next(iter(pins))):
        raise ValueError("Catallax dependencies must share one full commit pin")
    kernel = pins.pop()
    declared = re.findall(r'^pub const CATALLAX_REVISION: &str = "([0-9a-f]{40})";$',
                          (adapter / "src/lib.rs").read_text(), re.MULTILINE)
    if declared != [kernel]:
        raise ValueError("Catallax backend identity differs from its dependency pin")
    locked = tomllib.loads((ROOT / "Cargo.lock").read_text())["package"]
    expected = f"git+https://github.com/BohnBawerick/catallax?rev={kernel}#{kernel}"
    sources = {package.get("source") for package in locked
               if package["name"].startswith("catallax-")}
    if sources != {expected}:
        raise ValueError("Locked Catallax sources differ from the dependency pin")
    return revision, kernel


# The words for each tool listed in ci/known-over-budget.json.
SLOW_CHANGES = {"edit_extrude": "an extrusion", "edit_dimension": "a dimension"}


def known_gap_notes():
    policy = json.loads((ROOT / "ci/known-over-budget.json").read_text())
    steps = {}
    for entry in policy["steps"]:
        steps.setdefault(entry["scenario"], []).append(f"{entry['step']} ({entry['tool']})")
    lines = ["## Known limitations", ""]
    slow = sorted({SLOW_CHANGES[entry["tool"]] for entry in policy["steps"]})
    if slow:
        lines += [f"Changing {' or '.join(slow)} can take more than a second on some parts "
                  f"([follow-up]({policy['follow_up']})).", "",
                  "<details>", "<summary>The measured steps, for developers</summary>", "",
                  "These application steps took longer than the 1,000 ms feature click budget when measured; "
                  "this is not a claim of meeting the budget.", "",
                  *[f"- {scenario}: steps {', '.join(numbers)}." for scenario, numbers in steps.items()],
                  "", "</details>", ""]
    if version() == "0.7.0":
        lines += ["### Fillet selection and STEP re-import", "",
                  "Two curved sample-part edges, `Boss-Extrude3 · Edge 6` and "
                  "`Boss-Extrude3 · Edge 8`, cannot be named or selected for a fillet through the interface. "
                  "The numerical STEP re-import catch-up is not included; STEP files exported from "
                  "approximate bodies cannot be re-imported by this release.", ""]
    if version() == "0.7.1":
        lines += ["### STEP import", "",
                  "SolidDraft 0.7.1 runs on Catallax 0.4.0. Import STEP can reopen supported "
                  "approximate bodies as Tolerant, while sources that certify remain Certified. "
                  "The two formerly unnamed curved sample-part edges can now be selected and filleted.", "",
                  "The owner pocket-rim R2 fillet builds, displays, saves and exports. Reopening its "
                  "exported STEP reaches the unchanged 100,000,000-unit opening allowance and refuses "
                  "with \"This file is too complex to open yet.\" No blank import feature or partial body "
                  "is published; the existing part stays unchanged. Bounded reopening awaits the Catallax "
                  "opening fix. Supported box fillet STEP round trips remain available.", ""]
    releases = policy.get("release_limitations", {})
    limitation = releases.get("0.7.0" if version() == "0.7.1" else version()) if releases else None
    if limitation:
        timing = limitation["strict_timing_scenarios"]
        timeouts = limitation["stl_export_timeouts"]
        validation_version = "0.7.0 carried-forward" if version() == "0.7.1" else version()
        lines += [f"### {validation_version} validation", "",
                  f"Validation of SolidDraft `{limitation['source']}` with Catallax `{limitation['kernel']}` "
                  "did not pass the full strict scenario verdict. Timing budgets remain unchanged.", "",
                  f"{len(timing)} scenarios passed functional checks but exceeded strict timing budgets:", "",
                  *[f"- `{scenario}`." for scenario in timing], "",
                  f"STL export timed out after {timeouts['seconds']} seconds in {len(timeouts['scenarios'])} scenarios: "
                  + ", ".join(f"`{scenario}`" for scenario in timeouts["scenarios"]) + ". "
                  "Those exports did not complete in that run.", "",
                  limitation["measurement_context"], "",
                  f"[Validation report]({limitation['report']}). "
                  f"[Timing follow-up]({policy['follow_up']}).", ""]
    return lines


def windows_notes(signed):
    lines = ["### Windows", ""]
    if not signed:
        lines += ["The Windows installer (`.msi`) and the portable `.zip` are unsigned. "
                  "When you open the installer, Windows SmartScreen says \"Windows protected your PC\" "
                  "and names an unknown publisher. Select **More info**, then **Run anyway**.", ""]
    lines += ["The installer installs SolidDraft for every user of the computer, so Windows asks for "
              "administrator approval. It registers `.dwprt` parts and `.dwdrw` drawings to open in SolidDraft. "
              "The portable zip registers no file types.", ""]
    if version() == "0.11.2":
        lines += ["The Windows installer now registers `.dwprt` and `.dwdrw`, so double-clicking a part or a "
                  "drawing opens SolidDraft. The 0.11.1 installer registered neither.", ""]
    lines += ["When SolidDraft draws through Direct3D 12, the GPU preview of a rebuilt part is off, "
              "because Direct3D 12's shader compiler cannot build it. The part shows through the CPU preview "
              "instead, which can take longer on large parts. Drawing through Vulkan keeps the GPU preview.", ""]
    return lines


def user_notes_path():
    return ROOT / f"docs/release-notes/{version()}.md"


def user_notes():
    """What the release means to the people who use it, written by hand. Comments are left out."""
    path = user_notes_path()
    if not path.is_file():
        return []
    text = re.sub(r"<!--.*?-->", "", path.read_text(), flags=re.DOTALL).strip()
    return [text, ""] if text else []


def notes(pulls, previous, windows, windows_signed=False):
    current = formats("HEAD")
    old = formats(previous) if previous else {}
    revision, kernel = source_revisions()
    lines = [f"# SolidDraft {version()}{' alpha' if version().startswith('0.') else ''}", "",
             "Alpha software. Keep backups of your documents before opening or saving them in a newer release.", "",
             "[SolidDraft website](https://soliddraft.zigrawbohnbawerick.org/)", "",
             *user_notes(),
             "## Source revisions", "",
             f"- SolidDraft: `{revision}`.",
             f"- Catallax dependency and lockfile: `{kernel}`.", "",
             "These identify the packaged sources, not a claim of completed application acceptance.", "",
             "## Document formats", ""]
    for kind, value in current.items():
        change = f"changed from {old[kind]}" if kind in old and old[kind] != value else "unchanged" if old else "first release"
        lines.append(f"- {kind}: `{value}` ({change}).")
    lines += ["", "Files keep the `.dwprt`, `.dwasm` and `.dwdrw` extensions. "
              "Assemblies open from inside the application; installers register no `.dwasm` file association.", ""]
    lines += known_gap_notes()
    lines += [
              "## Installation and verification", "",
              *([] if windows else ["This release has no Windows packages.", ""]),
              f"Unsigned downloads trigger {'Windows SmartScreen and ' if windows else ''}macOS Gatekeeper warnings. "
              "Signing is enabled only when the release credentials are configured. "
              "Check SHA256SUMS and verify GitHub build attestations before installing.", "",
              "The browser zip runs locally. GitHub Pages has no assistant relay or API keys.", "",
              *(windows_notes(windows_signed) if windows else []),
              pull_request_notes(pulls, previous)]
    (ROOT / "dist").mkdir(exist_ok=True)
    (ROOT / "dist/release-notes.md").write_text("\n".join(lines) + "\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("version")
    commands.add_parser("check-source").add_argument("tag")
    commands.add_parser("previous").add_argument("releases", type=Path)
    for name in ("configure", "collect"):
        commands.add_parser(name).add_argument("platform", choices=TARGETS)
    commands.add_parser("web").add_argument("source", type=Path)
    for name in ("desktop", "checksums"):
        command = commands.add_parser(name)
        command.add_argument("--windows", action="store_true")
    note = commands.add_parser("notes")
    note.add_argument("pulls", type=Path)
    note.add_argument("--previous")
    note.add_argument("--windows", action="store_true")
    note.add_argument("--windows-signed", action="store_true")
    args = parser.parse_args()
    if args.command == "version":
        print(version())
    elif args.command == "check-source":
        print(check_source(args.tag))
    elif args.command == "previous":
        print(previous_release(args.releases))
    elif args.command == "configure":
        configure(args.platform)
    elif args.command == "collect":
        collect(args.platform)
    elif args.command == "web":
        archive("web", args.source)
    elif args.command == "desktop":
        print(json.dumps(desktop(args.windows), separators=(",", ":")))
    elif args.command == "checksums":
        checksums(args.windows)
    elif args.command == "notes":
        notes(args.pulls, args.previous, args.windows, args.windows_signed)


if __name__ == "__main__":
    main()

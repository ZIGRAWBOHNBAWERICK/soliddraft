#!/usr/bin/env bash
set -euo pipefail

# Executed inside an sd-offload checkout of the release commit, not the tools branch.
if [[ ${1:-} == --worker ]]; then
  platform=$2
  [[ $platform == linux || $platform == macos ]] || exit 2
  if [[ $platform == linux ]] && ! command -v file >/dev/null; then
    echo 'Install the file package in the Linux build environment; AppImage packaging requires it.' >&2
    exit 1
  fi
  export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}" CARGO_INCREMENTAL=0 CARGO_PROFILE_RELEASE_DEBUG=0 RUSTUP_TOOLCHAIN="$4"
  : "${CARGO_TARGET_DIR:?Run through sd-offload}"
  results=$CARGO_TARGET_DIR/release-assets
  tools=$CARGO_TARGET_DIR/release-tools
  export PATH="$CARGO_TARGET_DIR/python/bin:/opt/homebrew/bin:$HOME/.local/bin:$PATH"
  python=python3
  if ! "$python" -c 'import tomllib; from hashlib import file_digest' 2>/dev/null; then
    python=$(uv python find --offline '>=3.11' 2>/dev/null) || {
      echo 'Install Python 3.11 or newer as python3 or make it discoverable by uv.' >&2
      exit 1
    }
  fi
  manifest="$tools/manifest/ci"
  mkdir -p "$results" "$manifest"
  cp ci/install-tool.py "$manifest/"
  "$python" -c 'import base64, sys; sys.stdout.buffer.write(base64.b64decode(sys.argv[1]))' "$3" > "$manifest/tools"
  [[ ! -e dist && ! -L dist && ! -e target && ! -L target ]]
  ln -s "$CARGO_TARGET_DIR" target
  ln -s "$results" dist
  trap 'rm -f -- dist target packaging/Packager.generated.json' EXIT

  pinned() {
    "$python" "$manifest/install-tool.py" "$tools/manifest" "$tools/$1" "$1"
    export PATH="$tools/$1/bin:$PATH"
  }

  pinned cargo-packager
  case "$platform" in
    linux)
      # The archive helper preserves source modes; offload checkouts can use 0600.
      chmod 0644 LICENSE NOTICE THIRD-PARTY.md
      export APPIMAGE_EXTRACT_AND_RUN=1 XDG_CACHE_HOME="$tools/cache"
      helpers="$XDG_CACHE_HOME/.cargo-packager/AppImage"
      mkdir -p "$helpers"
      for pair in apprun:AppRun-x86_64 linuxdeploy:linuxdeploy-x86_64.AppImage \
        appimage-plugin:linuxdeploy-plugin-appimage.AppImage appimage-runtime:runtime-x86_64; do
        pinned "${pair%%:*}"
        install -m755 "$tools/${pair%%:*}/bin/${pair#*:}" "$helpers/${pair#*:}"
      done
      export LDAI_RUNTIME_FILE="$helpers/runtime-x86_64"
      cargo build --release --locked -p soliddraft-app --target x86_64-unknown-linux-gnu
      # A newer build host must not silently raise the published Debian ABI floor.
      readelf --version-info target/x86_64-unknown-linux-gnu/release/soliddraft-app | "$python" -c '
import json, re, sys
def version(text):
    return tuple(map(int, (text.split(".") + ["0"])[:3]))
config = json.load(open("packaging/Packager.json"))
floor = next(re.fullmatch(r"libc6 \(>= ([\d.]+)\)", dep)[1]
             for dep in config["deb"]["depends"] if dep.startswith("libc6 "))
required = max(re.findall(r"\bGLIBC_([\d.]+)", sys.stdin.read()), key=version)
if version(required) > version(floor):
    sys.exit(f"Linux build requires GLIBC {required}; rebuild in the workflow environment (GLIBC {floor})")
'
      "$python" packaging/release.py configure linux
      cargo packager --config packaging/Packager.generated.json --formats appimage,deb
      "$python" packaging/release.py collect linux
      dpkg-deb --extract dist/*-linux-x86_64.deb "$tools/deb-associations"
      "$python" packaging/smoke-linux-associations.py "$tools/deb-associations"

      rustup target add --toolchain "$RUSTUP_TOOLCHAIN" wasm32-unknown-unknown
      pinned trunk-release
      pinned wasm-bindgen
      pinned wasm-opt-release
      export SOLIDDRAFT_COMMIT; SOLIDDRAFT_COMMIT=$(git rev-parse HEAD)
      (cd crates/soliddraft-web && trunk build --release --locked --public-url ./ --dist ../../target/web-dist)
      "$python" packaging/release.py web target/web-dist
      ;;
    macos)
      export MACOSX_DEPLOYMENT_TARGET=11.0 CARGO_BUILD_JOBS=2
      rustup target add --toolchain "$RUSTUP_TOOLCHAIN" aarch64-apple-darwin x86_64-apple-darwin
      for triple in aarch64-apple-darwin x86_64-apple-darwin; do
        cargo build --release --locked -p soliddraft-app --target "$triple"
      done
      universal=target/universal-apple-darwin/release/soliddraft-app
      mkdir -p "$(dirname "$universal")"
      lipo -create target/{aarch64,x86_64}-apple-darwin/release/soliddraft-app -output "$universal"
      lipo "$universal" -verify_arch arm64 x86_64
      "$python" packaging/release.py configure macos
      # Match Actions' CI environment; cargo-packager then skips GUI Finder styling.
      CI=true cargo packager --config packaging/Packager.generated.json --formats dmg
      "$python" packaging/release.py collect macos
      ;;
    *) exit 2 ;;
  esac
  exit
fi

usage() {
  echo 'Usage: bash ci/local-release.sh {--dry-run|--publish} vX.Y.Z OUTPUT_DIR' >&2
  exit 2
}
want=${1:-}
[[ $# == 3 && ( $want == --dry-run || $want == --publish ) && $2 =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || usage
# The build hosts are private, so the script has no default names for them.
linux=${SOLIDDRAFT_LINUX_HOST:?Set SOLIDDRAFT_LINUX_HOST to the SSH host that builds Linux}
mac=${SOLIDDRAFT_MAC_HOST:?Set SOLIDDRAFT_MAC_HOST to the SSH host that builds macOS}
linux_guard=${SOLIDDRAFT_LINUX_GUARD:-}
[[ -z $linux_guard || $linux_guard =~ ^[a-zA-Z0-9_./-]+$ ]] || { echo 'SOLIDDRAFT_LINUX_GUARD must be one command name or path' >&2; exit 2; }
root=$(git -C "$(dirname "$0")" rev-parse --show-toplevel)
script="$root/ci/local-release.sh"
repo=ZIGRAWBOHNBAWERICK/soliddraft
forge=${GH_CLI:-gh}
tag=$2
version=${tag#v}
mkdir -p -- "$(dirname "$3")"
out=$(realpath -m "$3")
mkdir -- "$out"
commit=$(git -C "$root" rev-parse "refs/tags/$tag^{commit}")
remote=$(git -C "$root" ls-remote --exit-code origin "refs/tags/$tag" "refs/tags/$tag^{}" | tail -n 1 | cut -f1)
[[ $commit == "$remote" ]] || { echo "$tag does not match the published tag" >&2; exit 1; }
if [[ $want == --publish ]]; then
  git -C "$root" fetch origin "refs/heads/release/$version"
  git -C "$root" merge-base --is-ancestor "$commit" FETCH_HEAD
fi

# Read the exact tagged tree without changing this worktree. A private Git directory
# supplies HEAD and tags to the original notes generator using the local object store.
scratch=$(mktemp -d "$(dirname "$out")/.soliddraft-release.XXXXXXXX")
trap 'rm -rf -- "$scratch"' EXIT
source=$scratch/soliddraft
mkdir "$source"
git -C "$root" archive "$commit" | tar -xf - -C "$source"
objects=$(git -C "$root" rev-parse --path-format=absolute --git-path objects)
git init --quiet --bare "$scratch/source.git"
printf '%s\n' "$objects" > "$scratch/source.git/objects/info/alternates"
git --git-dir="$scratch/source.git" update-ref --no-deref HEAD "$commit"
while read -r object ref; do
  git --git-dir="$scratch/source.git" update-ref "$ref" "$object"
done < <(git -C "$root" for-each-ref --format='%(objectname) %(refname)' refs/tags)
ln -s "$out" "$source/dist"
export SYFT_CHECK_FOR_APP_UPDATE=false

# The alternate forge CLI renders release list data rather than exposing gh's JSON flags.
api_format=()
if [[ ${forge##*/} == gh-axi ]]; then
  api_format=(--full)
  "$forge" release list --repo "$repo" --limit 1000 --exclude-drafts |
    awk -F, '/^  v[0-9]+\.[0-9]+\.[0-9]+,/ {sub(/^  /,"",$1); print $1}' | jq -R -s 'split("\n")[:-1]' > "$scratch/releases.json"
else
  "$forge" api "repos/$repo/releases?per_page=100" --paginate --slurp |
    jq '[.[][] | select(.draft == false) | .tag_name]' > "$scratch/releases.json"
fi
# An encoded line per page avoids truncating long titles in the forge CLI's human output.
"$forge" api "repos/$repo/pulls?state=closed&per_page=100" --paginate "${api_format[@]}" \
  --jq 'map({number,title,user:{login:.user.login},html_url,merged_at,merge_commit_sha}) | @base64' |
  jq -R 'select(length > 0) | @base64d | fromjson' | jq -s . > "$scratch/pulls.json"
(
  cd "$source"
  export GIT_DIR="$scratch/source.git" GIT_WORK_TREE="$source"
  [[ $(python3 packaging/release.py version) == "$version" ]]
  previous=$(python3 packaging/release.py previous "$scratch/releases.json")
  notes=("$scratch/pulls.json")
  if [[ -n $previous ]]; then notes+=(--previous "$previous"); fi
  python3 packaging/release.py notes "${notes[@]}"
)

lane=${SOLIDDRAFT_OFFLOAD_LANE:-soliddraft-release-$version-$$}
[[ $lane =~ ^[a-zA-Z0-9_-]+$ ]] || usage
# Keep the same pins as today's workflow, even when an old tag's rolling
# upstream asset has since disappeared. The application source stays on the tag.
tool_manifest=$(base64 -w0 "$root/ci/tools")
rust=$(sed -n 's/^channel = "\(.*\)"$/\1/p' "$root/rust-toolchain.toml")
# With SOLIDDRAFT_LINUX_GUARD the Linux build goes through that command's `ssh` and `run`
# subcommands. Otherwise an SSH host runs bin/sd-offload directly.
build() {
  local platform=$1 host=$2 toolchain=$rust wrapper='' guard=''
  if [[ $platform == linux ]]; then
    toolchain=${SOLIDDRAFT_LINUX_TOOLCHAIN:-$rust}
    wrapper=${SOLIDDRAFT_LINUX_WRAPPER:-}
    guard=$linux_guard
  fi
  [[ $toolchain =~ ^[a-zA-Z0-9_.-]+$ && ( -z $wrapper || $wrapper =~ ^/[a-zA-Z0-9_./-]+$ ) ]] || return 2
  local -a remote=(ssh "$host")
  if [[ -n $guard ]]; then
    remote=("$guard" ssh "$host")
    GIT_SSH_COMMAND="$guard ssh" git -C "$root" push "$host:offload-sd/soliddraft.git" "+$commit:refs/heads/$lane"
    # The guard does not need to forward the coordinator's stdin.
    "$guard" run "$host" sd "$lane" "$commit" -- bash -c \
      'run=(); if [[ -n $5 ]]; then run=("$5"); fi; printf %s "$1" | base64 -d | "${run[@]}" bash -s -- --worker "$2" "$3" "$4"' \
      _ "$(base64 -w0 "$script")" "$platform" "$tool_manifest" "$toolchain" "$wrapper"
  else
    git -C "$root" push "$host:offload-sd/soliddraft.git" "+$commit:refs/heads/$lane"
    if [[ $platform == macos ]]; then
      "${remote[@]}" 'uptime' | awk -F 'load averages?: ' '{if ($2=="" || $2+0 >= 8) exit 1}' ||
        { echo "$host load is at least 8; retry when it is idle" >&2; return 1; }
    fi
    "${remote[@]}" "CARGO_BUILD_JOBS=2 bin/sd-offload $lane $commit -- $wrapper bash -s -- --worker $platform $tool_manifest $toolchain" < "$script"
  fi
  "${remote[@]}" "tar -C \"\$HOME/offload-sd/target/$lane/release-assets\" -cf - ." | tar -xf - -C "$out"
  "${remote[@]}" "rm -rf -- \"\$HOME/offload-sd/target/$lane\""
}

build linux "$linux" &
linux_pid=$!
build macos "$mac" &
mac_pid=$!
result=0
wait "$linux_pid" || result=1
wait "$mac_pid" || result=1
(( result == 0 ))

(
  cd "$source"
  "$root/ci/bootstrap" --tools "$scratch/syft" syft
  # Scan the source and packaged assets together, as in packages.yml.
  rm dist
  mv "$out" dist
  trap 'mv dist "$out"' EXIT
  "$scratch/syft/bin/syft" scan dir:. -o spdx-json > "$scratch/sbom.json"
  mv "$scratch/sbom.json" "dist/soliddraft-$version.spdx.json"
  python3 packaging/release.py checksums
)
(cd "$out" && sha256sum -c SHA256SUMS)
if [[ $want == --dry-run ]]; then
  printf 'Dry run; no GitHub release changes. Assets: %s\n' "$out"
  exit
fi

# Manual packages cannot receive GitHub Actions build-provenance attestations.
{ cat "$out/release-notes.md"; printf '\nManual build: GitHub Actions attestations are not available for these files.\n'; } > "$scratch/release-body.md"
title="SolidDraft $version"
release_args=(--prerelease=false)
if [[ $version == 0.* ]]; then title="$title alpha"; release_args=(--prerelease); fi
if "$forge" release view "$tag" --repo "$repo" >/dev/null 2>&1; then
  if [[ ${forge##*/} == gh-axi ]]; then
    # gh-axi has no --clobber. Remove only assets the next upload will replace.
    assets=$("$forge" api "repos/$repo/releases/tags/$tag" --jq '.assets[] | [.name, .id] | @tsv')
    while IFS=$'\t' read -r name id; do
      if [[ $id =~ ^[0-9]+$ && $name != .* && $name != */* && -f $out/$name ]]; then
        "$forge" api -X DELETE "repos/$repo/releases/assets/$id" >/dev/null
      fi
    done <<< "$assets"
    "$forge" release upload "$tag" "$out"/* --repo "$repo"
  else
    "$forge" release upload "$tag" "$out"/* --clobber --repo "$repo"
  fi
  "$forge" release edit "$tag" --repo "$repo" --title "$title" --notes-file "$scratch/release-body.md" "${release_args[@]}"
else
  [[ $version == 0.* ]] || release_args=()
  "$forge" release create "$tag" "$out"/* --repo "$repo" --verify-tag --title "$title" \
    --notes-file "$scratch/release-body.md" "${release_args[@]}"
fi

#!/usr/bin/env bash
# disk.sh start|end, run by run.js. It removes files only on GitHub-hosted machines, which
# are thrown away after the job, never on our own.
set -euo pipefail

show() {
  echo "Disk space $1:"
  df -h "$GITHUB_WORKSPACE" "$RUNNER_TEMP" $(if [[ -d /mnt ]]; then echo /mnt; fi)
}

free_kib() {
  df -Pk "$1" | awk 'NR == 2 { print $4 }'
}

if [[ "$1" = end ]]; then
  show 'at the end of the job'
  for path in "${CARGO_TARGET_DIR:-$GITHUB_WORKSPACE/target}" "${SOLIDDRAFT_SCRATCH:-}/workspace-tests.tar.zst"; do
    if [[ -e "$path" ]]; then du -sh "$path" || true; fi
  done
  exit
fi

show 'at the start of the job'
scratch=$RUNNER_TEMP
if [[ "${RUNNER_ENVIRONMENT:-}" = github-hosted && "$(uname)" = Linux ]]; then
  # The Android, .NET, Swift and Haskell tools and CodeQL that the image carries.
  sudo rm -rf -- /usr/local/lib/android /usr/share/dotnet /usr/share/swift /opt/ghc /usr/local/.ghcup \
    /opt/hostedtoolcache/CodeQL
  show 'after removing the tools these jobs do not use'
  # Some machines have a second disk. Large output goes there when it has more room.
  if mountpoint -q /mnt && (( $(free_kib /mnt) > $(free_kib "$RUNNER_TEMP") )); then
    sudo install -d -o "$(id -u)" -g "$(id -g)" /mnt/scratch
    scratch=/mnt/scratch
  fi
fi
echo "SOLIDDRAFT_SCRATCH=$scratch" >> "$GITHUB_ENV"

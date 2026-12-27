#!/usr/bin/env bash
# Fails when a file under DIR holds an AI service's API key:
#
#   bash packaging/no-keys.sh DIR
#
# The app itself knows how each service's keys start, so only a whole key counts. OpenAI's
# keys, old and new, have the same eight letters in the middle.
set -euo pipefail

keys=(
  'sk-ant-[a-z]+[0-9]{2}-[A-Za-z0-9_-]{24}'
  'sk-or-v[0-9]+-[A-Za-z0-9]{24}'
  'sk-[A-Za-z0-9_-]{16,}T3BlbkFJ[A-Za-z0-9_-]{16}'
  'sk-(proj|svcacct|admin)-[A-Za-z0-9_-]{60}'
  'sk-[A-Za-z0-9]{40}'
  'AIzaSy[A-Za-z0-9_-]{33}'
)
test -d "$1"
found=0
# Only the names of the files are printed.
grep -rlaE "$(IFS='|'; echo "${keys[*]}")" "$1" || found=$?
case $found in
  0) echo 'These files hold an API key.' >&2; exit 1 ;;
  1) ;;
  *) exit "$found" ;;
esac

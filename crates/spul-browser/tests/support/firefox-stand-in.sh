#!/bin/sh
# Stands in for Firefox in a test that serves its BiDi connection itself.
# --answers-at=<ws url>: what it says it listens on.
# --pids=<file>: where it adds its process id.
for arg; do
  case $arg in
    --answers-at=*) echo "WebDriver BiDi listening on ${arg#*=}" >&2 ;;
    --pids=*) echo $$ >> "${arg#*=}" ;;
  esac
done
exec sleep 120

#!/bin/sh
# Stands in for the chromedriver that npm installs: a program that starts the
# driver, passes on what it says, and does not end it when it is killed. The
# driver here does nothing, and leaves its pid where drivers keep their files.
sh -c 'echo $$ > "$TMPDIR/pid"; echo "started successfully"; exec sleep 60' &
wait

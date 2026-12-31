#!/bin/sh
# Runs a test binary under gdb, so that a crash prints where every thread was.
exec gdb -q -batch -return-child-result \
  -ex 'set print thread-events off' \
  -ex 'handle SIGPIPE nostop noprint pass' \
  -ex run \
  -ex 'thread apply all bt' \
  --args "$@"

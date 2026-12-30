#!/usr/bin/env bash
# Hands the debug build of Spul's own crates from one job of a run to the
# others, at the root of the repository:
#
#     built.sh keep DIR    writes what cargo built here to DIR
#     built.sh take DIR    puts it in target/, for cargo to go on from
#
# The crates they depend on are in the Rust cache, which leaves Spul's own out.
#
# Cargo builds a crate again when a file of it is newer than its last build,
# and a checkout makes every file new. So `take` makes them all old, which is
# right only for the very same code: for any other, cargo would miss what
# changed. Then it takes nothing, and cargo builds as it would have.
set -euo pipefail

dir=${2:?usage: built.sh keep|take DIR}
tree=$(git rev-parse 'HEAD^{tree}')

case $1 in
  keep)
    mkdir -p "$dir"
    echo "$tree" > "$dir/tree"
    (shopt -s nullglob && tar -cf - target/debug/{spul,libspul}* target/debug/build/spul*) | zstd -q -f -T0 -o "$dir/crates.tar.zst"
    ;;
  take)
    if [ "$(cat "$dir/tree")" != "$tree" ]; then
      echo "::warning::The earlier job built other code than this, so Spul's crates are built again"
      exit 0
    fi
    zstd -q -d -c "$dir/crates.tar.zst" | tar -xf -
    # The directories too: a build script can name one as what it reads.
    { git ls-files -z; git ls-tree -rdz --name-only HEAD; } | xargs -0 touch -h -d 2020-01-01
    ;;
  *)
    echo "usage: built.sh keep|take DIR" >&2
    exit 2
    ;;
esac

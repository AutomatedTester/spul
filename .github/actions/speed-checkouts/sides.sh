#!/usr/bin/env bash
# The two sides of a comparison of speed, at the root of the repository: this
# commit's and those of BASE.
#
#     sides.sh build BASE SIDES BUILT    builds both, and spul-bench, into BUILT
#     sides.sh lay BASE SIDES BUILT      checks both out in SIDES, each with its
#                                        npm packages and its spul from BUILT
#
# One machine and one compiler build both, so that all that differs is the
# commits. The machines that measure them can be others: each measures both.
#
# The base is built where it is checked out to be measured, as a program has the
# path of its sources in it. They have one target directory, so the base
# compiles only Spul's own crates.
set -euo pipefail

usage="usage: sides.sh build|lay BASE SIDES BUILT"
base=${2:?$usage} sides=${3:?$usage} built=${4:?$usage}

case $1 in
  build)
    cargo build --release -p spul
    cargo build --release -p spul-bench
    mkdir -p "$built" "$sides"
    cp -p target/release/spul target/release/spul-bench "$built/"
    git worktree add --detach "$sides/base" "$base"
    (target="$PWD/target" && cd "$sides/base" && CARGO_TARGET_DIR="$target" cargo build --release -p spul)
    cp -p target/release/spul "$built/spul-base"
    # The next build here is this commit's again.
    cp -p "$built/spul" target/release/spul
    git worktree remove --force "$sides/base"
    ;;
  lay)
    # An artifact does not keep that a file is a program.
    chmod +x "$built"/spul{,-base,-bench}
    git worktree add --detach "$sides/ours" HEAD
    git worktree add --detach "$sides/base" "$base"
    for side in ours base; do
      (cd "$sides/$side" && npm ci && mkdir -p target/release)
    done
    cp -p "$built/spul" "$sides/ours/target/release/spul"
    cp -p "$built/spul-base" "$sides/base/target/release/spul"
    ;;
  *)
    echo "$usage" >&2
    exit 2
    ;;
esac

#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Portions of Rattle (Apache-2.0): copyright 2026 Anthropic PBC
#
# Builds the compiler of Rattle from its sources, in parts.
#
# Upstream's bootstrap.sh does everything in one go: four to six hours on twelve
# cores. A runner of GitHub has four and ends a job after six hours. This runs
# the same steps, which are the functions of upstream's bootstrap/steps.sh, and
# remembers which ones are done.
#
#   build-in-parts.sh run FOLDER MINUTES     0: the compiler is there
#                                            75: the time is over, go on later
#   build-in-parts.sh save FOLDER ARCHIVE    what a later part needs, packed
#                                            as the name of ARCHIVE says
#   build-in-parts.sh restore FOLDER ARCHIVE
#
# FOLDER is a checkout of github.com/anthropics/rattle. The compiler is
# FOLDER/rattle/build/rattle at the end.

set -euo pipefail

order=$1
folder=$(realpath "$2")
readonly OVER=75

# once NAME COMMAND: runs it, unless a part before this one has finished it.
once() {
  if [ -e "build/done/$1" ]; then
    return
  fi
  echo "$(date -u +%H:%M) $1"
  "$2"
  touch "build/done/$1"
}

antt_and_sources() {
  build_antt
  generate_sources
  bootstrap/mounts/generate.sh
}

# The slow one. It keeps what it has in build/stage1/bootstrap.work, and goes on
# from there when it is started again.
first_compiler() {
  compile_with_antt build/stage1/bootstrap
}

whole_compiler() {
  compile_with_prover build/stage1/bootstrap build/stage2
}

image_with_antt() {
  build_image
}

second() {
  link build/stage1/bootstrap build/stage2 rattle --image "$image"
}

third() {
  optimize build/stage2/rattle build/stage3
  link build/stage2/rattle build/stage3 rattle --image "$image"
}

fourth() {
  optimize build/stage3/rattle build/stage4 -O3 --profile compiler/cli/rattle/profile.txt
  link build/stage3/rattle build/stage4 rattle --image "$image"
}

fifth() {
  optimize build/stage4/rattle build/stage5 -O3 --profile compiler/cli/rattle/profile.txt
  link build/stage4/rattle build/stage5 rattle --image "$image"
}

# The compiler has built itself twice, and both have to be the same.
the_same_twice() {
  diff --recursive --brief build/stage4 build/stage5
  install build/stage5/rattle build/rattle
  sha256sum build/rattle
}

steps() {
  cd "$folder/rattle"
  # shellcheck source=/dev/null
  source bootstrap/steps.sh
  mkdir -p build/done build/stage{1..5}
  # Two builds that share antt's cache write over each other's modules.
  export ANTT_CACHE_DIR=$PWD/build/stage1/antt-cache
  once antt antt_and_sources
  once first first_compiler
  once whole whole_compiler
  once image image_with_antt
  once second second
  once third third
  once fourth fourth
  once fifth fifth
  once compared the_same_twice
}

# What Cargo has built is made again where it is needed, but for three files.
kept() {
  find build -path build/cargo -prune -o -print
  local file
  for file in build/cargo/release/antt build/cargo/antt/Cargo.lock \
    build/cargo/x86_64-unknown-linux-musl/release/image; do
    if [ -e "$file" ]; then
      echo "$file"
    fi
  done
}

case $order in
  run)
    status=0
    timeout --kill-after=60 "$3m" "$0" steps "$folder" || status=$?
    case $status in
      124 | 137) echo "the time of this part is over" && exit "$OVER" ;;
      *) exit "$status" ;;
    esac
    ;;
  steps)
    # A part ends with 75 when its time is over, and `timeout` with 124 or 137. A step
    # that fails can end so as well: xargs, which starts upstream's jobs, makes 124 of
    # it, and 137 is one that the system has killed.
    status=0
    "$0" all "$folder" || status=$?
    case $status in
      "$OVER" | 124 | 137) exit 1 ;;
      *) exit "$status" ;;
    esac
    ;;
  all) steps ;;
  save)
    archive=$(realpath -m "$3")
    cd "$folder/rattle"
    kept | tar --create --auto-compress --no-recursion --files-from=- --file "$archive"
    ;;
  restore)
    tar --extract --file "$3" --directory "$folder/rattle"
    ;;
  *)
    echo "it knows run, save and restore" >&2
    exit 2
    ;;
esac

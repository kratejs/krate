#!/usr/bin/env bash
# The Go test names are fixed. Concurrent copies would declare them twice.
created_tests=()
install_dump_test() {
  local src=$1 target=$2
  if [[ -e "$target" || -L "$target" ]] || ! (set -o noclobber; : > "$target"); then
    printf 'Refusing to overwrite %s\n' "$target" >&2
    return 1
  fi
  created_tests+=("$target")
  cat "$src" > "$target"
}

remove_dump_tests() {
  if (( ${#created_tests[@]} )); then
    rm -f -- "${created_tests[@]}"
  fi
}

#!/usr/bin/env bash
# Compares every instruction of ARM and RV32IM with QEMU, and records some of the
# results in crates/isa-*/tests/data/qemu.txt for the normal tests. Needs clang,
# lld and QEMU's user mode.
#
# Usage: scripts/qemu-fixtures.sh
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p target/qemu

record() { # the name in isa-NAME, and the target for clang
  local runner="$PWD/target/qemu/$1"
  # The addresses are far from those of the cases, see recording.rs.
  clang "${@:2}" -O2 -ffreestanding -fno-builtin -nostdlib -static -Wall -Werror \
    -fuse-ld=lld -Wl,-Ttext=0x70000000 -Wl,--section-start=.arena=0x04000000 \
    scripts/qemu-runner.c -o "$runner"
  QEMU_RUNNER="$runner" cargo test --package "isa-$1" --test qemu -- --ignored --nocapture
}
record riscv --target=riscv32-none-linux-gnu -march=rv32im -mabi=ilp32
record arm --target=armv4-none-linux-gnueabi

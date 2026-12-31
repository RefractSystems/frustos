#!/usr/bin/env bash
set -euo pipefail

PKG_DIR="examples/frustos"
if [ ! -f "${PKG_DIR}/BUILD.bazel" ] && [ -n "${TEST_SRCDIR:-}" ]; then
  PKG_DIR="${TEST_SRCDIR}/_main/examples/frustos"
fi

python3 - "${PKG_DIR}" <<'PY'
import pathlib, re, sys

pkg = pathlib.Path(sys.argv[1])
port_dir = pkg / "src" / "port"
mod_rs = (port_dir / "mod.rs").read_text(encoding="utf-8")
build_bzl = (pkg / "BUILD.bazel").read_text(encoding="utf-8")

required_fns = [
    "init_task_stack",
    "yield_port",
    "enter_critical_port",
    "exit_critical_port",
    "irq_save",
    "irq_restore",
    "is_inside_interrupt",
    "start_scheduler_port",
    "set_current_sp_ptr",
]

# Required VirtMCU guest/board test mapping per hardware port.
port_guests = {
    "cortex_m0": "stm32f030_rs_guest.c",
    "cortex_m4": "s32k344_rs_guest.c",
    "cortex_m33": "gd32w515_rs_guest.c",
    "riscv32": "esp32c6_twai_rs_guest.c",
}

hw_ports = sorted(
    p.stem
    for p in port_dir.glob("*.rs")
    if p.stem not in {"mod", "test_port", "frames", "cortex_m_fpu"}
)
assert hw_ports, "no hardware ports found under src/port/"

for port in hw_ports:
    src = (port_dir / f"{port}.rs").read_text(encoding="utf-8")
    for fn in required_fns:
        assert re.search(rf"\bpub\s+(?:const\s+)?fn\s+{fn}\b", src), (
            f"port {port}.rs missing required pub fn {fn}"
        )
    assert f"pub mod {port};" in mod_rs, f"src/port/mod.rs missing `pub mod {port};`"
    assert f'"src/port/{port}.rs"' in build_bzl, f"BUILD.bazel missing src/port/{port}.rs"
    assert port in port_guests, (
        f"port {port} has no registered VirtMCU qualification guest in verify_ports.sh"
    )
    guest_path = pkg / "tests" / port_guests[port]
    assert guest_path.is_file(), f"missing qualification guest {guest_path} for port {port}"

frames_src = (port_dir / "frames.rs").read_text(encoding="utf-8")
assert "#![forbid(unsafe_code)]" in frames_src, "src/port/frames.rs must forbid unsafe_code"
assert '"src/port/frames.rs"' in build_bzl, "BUILD.bazel missing src/port/frames.rs"
assert '"src/port/test_port.rs"' in build_bzl, "BUILD.bazel missing src/port/test_port.rs"

print(f"PASS: verified {len(hw_ports)} hardware ports ({', '.join(hw_ports)}), frames.rs, and test_port.rs")
PY

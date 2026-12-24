# CardputerOS experimental fork

Source snapshot from [pocket-nexus/quickjs-oxide](https://github.com/pocket-nexus/quickjs-oxide/tree/d0bd0da8af07c2dc9c6bb115c8a27ae335add65a).
See LICENSE, NOTICE and LICENSES for the original terms. This subset contains
the runtime, the frontend used by the freestanding build and the regexp engine.
Upstream tools, host tests and the workspace are omitted. Consult the pinned
tree for the upstream generators and compatibility metadata.

Local changes include standalone manifests, the no_std port, CZC consumption,
the Cortex-A53 backend and runtime fast paths. The application ABI and Cargo
lockfile live in ../../lib/oxide. The target is a privileged diagnostic kernel
with a single trusted application. Do not use this fork to run untrusted input.

Start at core/src/vm/interp/jit.rs for instruction selection and call frames.
handlers.rs shares opcode bodies between constant-specialized C ABI entries.
The build script assembles abi.S and splits the relocation-free text at add_leaf.
The pmu feature emits three separate run entries for tests/oxide only.
See [the harness](../../tests/oxide/README.md) for build and test instructions.

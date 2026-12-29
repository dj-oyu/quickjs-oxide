# CardputerOS experimental fork

Source snapshot from [pocket-nexus/quickjs-oxide](https://github.com/pocket-nexus/quickjs-oxide/tree/a8fa79c178b045b4ce7434284bbf8126c5faf898).
See LICENSE, NOTICE and LICENSES for the original terms. This subset contains
the runtime, the frontend used by the freestanding build and the regexp engine.
Upstream tools, host tests and the workspace are omitted. Consult the pinned
tree for the upstream generators and compatibility metadata.

Local changes include standalone manifests, the no_std port, CZC consumption,
the Cortex-A53 backend and runtime fast paths. The application ABI and Cargo
lockfile live in ../../lib/oxide. The target is a privileged diagnostic kernel
with a single trusted application. Do not use this fork to run untrusted input.

The frontend is upstream's streaming compiler: an outline of the whole text, then
one function after the other is parsed again, lowered and dropped. Its eager path
(all functions parsed first), which upstream keeps for its tests, is a feature here:
`Parsed` (frontend/src/engine/api/core/compile.rs) parses a text without a runtime,
on a worker core of the kernel, and the thread that owns the runtime lowers it.
Both paths give the same code; frontend/tests/compile.rs compares them. Run it with
`cargo test -p frontend --release --features oxide-core/stock,oxide-core/oracle`
in a workspace of the three crates.

Start at core/src/vm/interp/jit.rs for instruction selection and call frames.
handlers.rs shares opcode bodies between constant-specialized C ABI entries.
The build script assembles abi.S and splits the relocation-free text at add_leaf.
The pmu feature emits three separate run entries for tests/oxide only.
See [the harness](../../tests/oxide/README.md) for build and test instructions.

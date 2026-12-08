# On-demand Wasm fork continuations

A source-only proof of concept using CPython 3.15.2, with three independent
components:

```text
aot-transpiler/           Native Rust program that instruments an application
continuation-transpiler/  Rust library compiled to Wasm, invoked at fork time
runtime/                 JavaScript process cloning and resume dispatch
example/                 CPython fork demo
tools/                   Third-party build configuration
Makefile                 Build all components and assemble the browser demo
```

## Build and run

Requirements: Bash, Git, curl, make, a native C compiler, Rust, Python,
and Binaryen (`wasm-opt` on PATH). Install the Rust Wasm target:

```sh
rustup target add wasm32-unknown-unknown
make
make serve
```

Open http://127.0.0.1:8000/example/ in Chromium.

All generated files live in the sibling `poc-cpython-build/` directory.
No Wasm binaries or vendored dependencies are in the source tree. On
Linux x86_64, make fetches pinned WASI SDK 34 and CPython 3.15.2 source.
Binaryen is supplied by the system, and the browser imports WASI shim
0.4.2 directly from jsDelivr (an Internet connection is required).
Use `WASI_SDK_PATH` to specify an installed SDK, `WASM_OPT` to override
`wasm-opt`, `JOBS` to control build parallelism, and `BUILD_DIR` to choose
an external build directory.

Individual targets:

```sh
make aot-transpiler
make continuation-transpiler
make cpython
make runtime
```

## How the three components interact

1. **AOT transpiler** identifies potentially forking calls, spills carried
   operands and inserts exception-based capture handlers. It appends a
   compact DRC2 index into the resulting bytecode.
2. **Continuation transpiler** receives that instrumented binary and the
   captured function/site IDs. It parses only the captured function
   bodies, reconstructs structured control flow, and appends native
   resume functions to the original module. The first partial iteration
   of an active loop is split from its unchanged subsequent iterations.
3. **Runtime** catches the private fork exception, calls the continuation
   transpiler, clones memory/globals/tables into two instances, and invokes
   the resume functions in leaf-to-root order. The compiler is loaded at
   startup for simplicity, but no continuation code is generated unless
   a fork occurs.

### Where to read the code

| Component | File | Role |
|---|---|---|
| AOT | `main.rs` | CLI |
| AOT | `scan.rs` | Module layout and call graph |
| AOT | `analysis.rs` | Control flow and local liveness |
| AOT | `capture.rs` | Operand spilling and exception handlers |
| AOT | `capture_index.rs` | Compact capture-index writer |
| AOT | `instrument.rs` | Wasm section and function rewriting |
| Continuation | `lib.rs` | Transpiler entry point |
| Continuation | `index.rs` | Read requested capture records |
| Continuation | `function.rs` | Decode captured functions |
| Continuation | `emit.rs` | Restore stack and generate native continuations |
| Continuation | `append.rs` | Append new functions to the existing Wasm module |
| Continuation | `ffi.rs` | Small Wasm ABI for the browser |
| Runtime | `fork-runtime.mjs` | Fork control flow and resume dispatch |
| Runtime | `state.mjs` | Copy memory, globals and function tables |
| Runtime | `continuation-compiler.mjs` | Call the continuation transpiler through its Wasm ABI |
| Runtime | `wasi-host.mjs` | WASI host and filesystem |
| Runtime | `fork-import.h` | Declare `fork()` as a direct Wasm import |

See [ABI.md](ABI.md) for the narrow contract between these components.

## Scope

The demo runs actual CPython's `os.fork()` method (including its
pre/post-fork hooks), but declares the final syscall as a direct JavaScript
import. It verifies no prefix replay, independent Python heaps, and
correct parent/child return values. It is a scalar Wasm, single-fork
demonstration, not a full POSIX kernel or complete Kandelo integration.

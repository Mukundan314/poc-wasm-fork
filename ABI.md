# Component contract

The AOT transpiler takes a scalar wasm32 module importing
`runtime.fork: () -> i32`. The runtime supplies the fork import and four
capture imports:

```text
exp_fork.unwind               private exception tag
exp_fork.begin(fnId, siteId)  begin one captured frame
exp_fork.push32(bits)         one i32 or f32 bit pattern
exp_fork.push64(bits)         one i64 or f64 bit pattern
```

Frames are captured innermost first. Function IDs are pre-instrumentation
indices; the transpiler inserts three function imports, so defined
functions move by three in the instrumented module.

The custom section `cold.direct` contains DRC2:

- Four-byte magic, then ULEB128 original import count, table count, and
  global count. Each global is a one-byte scalar type and mutable flag.
- Record count, then records indexed by original function ID.
- A record contains the delta-encoded ordered captured local indices,
  spill-slot map ((stack position, scalar type) → local), delta-encoded
  resume offsets (relative to the instrumented body including its local
  declarations), and sparse stack shapes at capture sites and region
  boundaries. Scalar shapes pack four types per byte.

The AOT transpiler also exports `__xf_memory`, `__xf_gN` globals,
`__xf_tN` original tables and `__xf_functions`, a table of all original
functions in original index order, so the runtime can reconstruct a
child's function references.

The continuation transpiler accepts the retained instrumented binary
and a list of (function ID, site ordinal) pairs. It returns one combined
Wasm module, preserving all original indices and bodies, with native
continuation exports named `r<function>_<site>`. Each takes the completed
callee's result values followed by the captured local bit patterns,
and returns the original function's result values.

The JavaScript runtime restores a process's state, feeds the fork
return value to the innermost continuation, and feeds its return value
to the next continuation until the original root returns.

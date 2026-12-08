// The compiler is already instantiated. Only generation happens on a fork.
export function createContinuationCompiler(tool, applicationBytes) {
  const application = tool.alloc(applicationBytes.length);
  new Uint8Array(
    tool.memory.buffer, application, applicationBytes.length,
  ).set(applicationBytes);

  return async function compile(frames) {
    // The ABI accepts an array of (original function ID, site ID) pairs.
    const size = frames.length * 8;
    const pointer = tool.alloc(size);
    try {
      const requests = new DataView(tool.memory.buffer, pointer, size);
      for (const [i, frame] of frames.entries()) {
        requests.setUint32(i * 8, frame.function, true);
        requests.setUint32(i * 8 + 4, frame.pc, true);
      }

      const ok = tool.compile_continuations(
        application, applicationBytes.length, pointer, frames.length,
      );
      const output = new Uint8Array(
        tool.memory.buffer, tool.output_ptr(), tool.output_len(),
      ).slice();
      if (!ok) throw Error(new TextDecoder().decode(output));
      return WebAssembly.compile(output);
    } finally {
      tool.free(pointer, size);
    }
  };
}

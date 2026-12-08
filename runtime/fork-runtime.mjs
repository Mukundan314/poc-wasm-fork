import {copyState, readStateLayout} from "./state.mjs";

// A process holds an independent Wasm instance, host state and capture stack.
async function instantiate(module, host) {
  const unwind = new WebAssembly.Tag({parameters: []});
  const frames = [];

  const instance = await WebAssembly.instantiate(module, {
    ...host.imports,
    runtime: {
      fork() {
        throw new WebAssembly.Exception(unwind, []);
      },
    },
    exp_fork: {
      unwind,
      begin(functionId, siteId) {
        frames.push({function: functionId, pc: siteId, bits: []});
      },
      push32(value) {
        frames.at(-1).bits.push(value);
      },
      push64(value) {
        frames.at(-1).bits.push(value);
      },
    },
  });
  host.bind(instance);
  return {instance, host, unwind, frames};
}

function finish(process, run) {
  let exitCode = 0;
  let result;
  try {
    result = run();
  } catch (error) {
    exitCode = process.host.exitCode(error);
    if (typeof exitCode !== "number") throw error;
  }
  const finished = {exitCode, ...process.host.finish()};
  if (result !== undefined) finished.result = result;
  return finished;
}

const continuationName = frame => `r${frame.function}_${frame.pc}`;

function resume(process, frames, forkReturn) {
  return finish(process, () => {
    let results = [forkReturn];
    // The frames were captured innermost first. Pass each callee's return
    // values to its caller's newly generated native Wasm continuation.
    for (const frame of frames) {
      const result = process.instance.exports[continuationName(frame)](...results, ...frame.bits);
      results = result === undefined ? [] : Array.isArray(result) ? result : [result];
    }
    if (results.length === 0) return undefined;
    return results.length === 1 ? results[0] : results;
  });
}

// A single-fork proof of concept. No-fork execution generates no continuations.
export async function runWithFork(module, compile, createHost, entry = "_start") {
  const original = await instantiate(module, createHost());
  try {
    const process = finish(original, () => original.instance.exports[entry]());
    return {processes: [process], fork: null};
  } catch (error) {
    if (!(error instanceof WebAssembly.Exception) || !error.is(original.unwind)) {
      throw error;
    }
  }

  if (original.frames.length === 0) throw Error("Empty capture stack");

  // On demand: append native resume bodies to the original module.
  const frames = original.frames;
  const combined = await compile(frames);
  const layout = readStateLayout(module);

  // Both branches now execute the same combined native module, but with
  // independent process state. The host shares only inherited open files.
  const childHost = createHost(original.host);
  const parent = await instantiate(combined, original.host);
  const child = await instantiate(combined, childHost);
  copyState(original.instance, parent.instance, layout);
  copyState(original.instance, child.instance, layout);

  return {
    processes: [resume(parent, frames, 2), resume(child, frames, 0)],
    fork: {
      capturedFrames: frames.length,
      generatedFunctions: new Set(frames.map(continuationName)).size,
    },
  };
}

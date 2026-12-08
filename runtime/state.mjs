// The header of the AOT capture index describes the original process state.
// Only the continuation transpiler needs the variable-length frame records.
export function readStateLayout(module) {
  const sections = WebAssembly.Module.customSections(module, "cold.direct");
  if (sections.length !== 1) throw Error("Missing capture index");

  const bytes = new Uint8Array(sections[0]);
  if (String.fromCharCode(...bytes.subarray(0, 4)) !== "DRC2") {
    throw Error("Invalid capture index");
  }

  let position = 4;
  function readU32() {
    let value = 0;
    for (let shift = 0; shift < 35; shift += 7) {
      const byte = bytes[position++];
      if (byte === undefined) throw Error("Truncated capture index");
      value |= (byte & 127) << shift;
      if (byte < 128) return value >>> 0;
    }
    throw Error("Invalid capture index");
  }

  readU32(); // original function import count
  const tables = readU32();
  const globals = Array.from({length: readU32()}, () => ({
    type: bytes[position++],
    mutable: bytes[position++] !== 0,
  }));
  return {tables, globals};
}

function copyMemory(source, target) {
  const pages = (source.buffer.byteLength - target.buffer.byteLength) / 65536;
  if (pages > 0) target.grow(pages);
  new Uint8Array(target.buffer).set(new Uint8Array(source.buffer));
}

function copyGlobals(source, target, globals) {
  for (const [i, global] of globals.entries()) {
    if (global.mutable) {
      target[`__xf_g${i}`].value = source[`__xf_g${i}`].value;
    }
  }
}

function copyTables(source, target, tableCount) {
  // Wasm function references belong to an instance. Translate them via the
  // AOT pass's all-original-functions table, which has the same index order
  // in every instance.
  const functionIds = new Map();
  for (let i = 0; i < source.__xf_functions.length; i++) {
    functionIds.set(source.__xf_functions.get(i), i);
  }

  for (let i = 0; i < tableCount; i++) {
    const from = source[`__xf_t${i}`];
    const to = target[`__xf_t${i}`];
    if (to.length < from.length) to.grow(from.length - to.length);

    for (let slot = 0; slot < from.length; slot++) {
      const reference = from.get(slot);
      if (reference === null) {
        to.set(slot, null);
      } else {
        const id = functionIds.get(reference);
        if (id === undefined) throw Error("Unexpected function reference");
        to.set(slot, target.__xf_functions.get(id));
      }
    }
  }
}

export function copyState(from, to, layout) {
  const source = from.exports;
  const target = to.exports;
  copyMemory(source.__xf_memory, target.__xf_memory);
  copyGlobals(source, target, layout.globals);
  copyTables(source, target, layout.tables);
}

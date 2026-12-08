import {hostFactory} from "../runtime/wasi-host.mjs";
import {createContinuationCompiler} from "../runtime/continuation-compiler.mjs";
import {runWithFork} from "../runtime/fork-runtime.mjs";

const status = document.querySelector("#status"), output = document.querySelector("#output");
const decode = new TextDecoder();
const check = (ok, message) => { if (!ok) throw Error(message); };
async function getBytes(path) {
  const r = await fetch(path);
  check(r.ok, path + ": " + r.status);
  return new Uint8Array(await r.arrayBuffer());
}

async function main() {
  const [bytes, stdlib, source, compilerBytes] = await Promise.all([
    getBytes("../cpython.wasm"),
    getBytes("../python315.zip"),
    getBytes("demo.py").then(bytes => decode.decode(bytes)),
    getBytes("../continuation-transpiler.wasm"),
  ]);
  const module = await WebAssembly.compile(bytes);
  const {instance} = await WebAssembly.instantiate(compilerBytes);
  const transpile = createContinuationCompiler(instance.exports, bytes);
  let compilations = 0;
  const compile = frames => {
    compilations++;
    return transpile(frames);
  };

  status.textContent = "Running CPython without a fork…";
  const normal = await runWithFork(module, compile, hostFactory(stdlib, source, false));
  check(normal.fork === null && compilations === 0, "generated continuations without fork");
  check(normal.processes[0].exitCode === 0, "normal Python failed");
  const normalData = JSON.parse(normal.processes[0].stdout.trim().split("\n").at(-1));
  check(normalData.pid === -1 && normalData.first === 300, "wrong normal output");

  status.textContent = "Running CPython with os.fork()…";
  const forked = await runWithFork(module, compile, hostFactory(stdlib, source, true));
  check(forked.fork !== null && forked.processes.length === 2 && compilations === 1, "fork failed");
  const checksum = Array.from({length: 10000}, (_, i) => i*i%997).reduce((a,b) => a+b,0);
  for (let i = 0; i < 2; i++) {
    const p = forked.processes[i], lines = p.stdout.trim().split("\n");
    const data = JSON.parse(lines.at(-1)), pid = i === 0 ? 2 : 0, marker = i === 0 ? 300 : 700;
    check(p.exitCode === 0 && !p.stderr, "Python failed: " + p.stderr);
    check(data.pid === pid && data.first === marker && data.checksum === checksum + marker, "bad resumed state");
    check(lines.filter(l => l.startsWith("BEFORE ")).length === (i === 0 ? 1 : 0), "prefix replayed");
  }
  return {normal, forked};
}
window.result = main().then(result => {
  status.textContent = "PASS: both Python processes resumed in Wasm.";
  output.textContent = JSON.stringify(result, null, 2);
  return result;
}).catch(error => {
  status.textContent = "FAIL";
  output.textContent = error.stack;
  throw error;
});

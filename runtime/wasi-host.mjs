import {
  WASI, WASIProcExit, File, OpenFile, Directory, PreopenDirectory,
} from "https://cdn.jsdelivr.net/npm/@bjorn3/browser_wasi_shim@0.4.2/dist/index.js";

const decoder = new TextDecoder();

function standardLibrary(stdlib) {
  const lib = new Directory([
    ["python315.zip", new File(stdlib, {readonly: true})],
    ["python3.15", new Directory([["lib-dynload", new Directory([])]])],
  ]);
  return new PreopenDirectory("/", new Map([
    ["usr", new Directory([["local", new Directory([["lib", lib]])]])],
  ]));
}

export function hostFactory(stdlib, source, doFork) {
  const args = ["python", "-B", "-S", "-c", source, doFork ? "fork" : "normal"];
  const env = [
    "LANG=C",
    "HOME=/",
    "PYTHONHASHSEED=0",
    "PYTHONHOME=/usr/local",
    "PYTHONPATH=/usr/local/lib/python315.zip",
    "PYTHONDONTWRITEBYTECODE=1",
  ];

  return parent => {
    // Inherit existing open descriptions, but capture stdout/stderr per branch
    // so the demo can independently verify what each process printed.
    const fds = parent
      ? parent.wasi.fds.slice()
      : [new OpenFile(new File([])), null, null, standardLibrary(stdlib)];

    const stdout = new File([]);
    const stderr = new File([]);
    fds[1] = new OpenFile(stdout);
    fds[2] = new OpenFile(stderr);

    const wasi = new WASI(args, env, fds);
    return {
      wasi,
      imports: {wasi_snapshot_preview1: wasi.wasiImport},
      bind(instance) {
        wasi.inst = instance;
      },
      exitCode(error) {
        return error instanceof WASIProcExit ? error.code : undefined;
      },
      finish() {
        return {
          stdout: decoder.decode(stdout.data),
          stderr: decoder.decode(stderr.data),
        };
      },
    };
  };
}

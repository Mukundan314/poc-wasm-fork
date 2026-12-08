// WASI has no fork declaration. Import it directly with the wasm32 pid_t ABI.
__attribute__((import_module("runtime"), import_name("fork")))
int fork(void);

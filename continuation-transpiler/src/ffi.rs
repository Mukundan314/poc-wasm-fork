//! Small Wasm ABI used by runtime/continuation-compiler.mjs.
use std::cell::RefCell;

thread_local! {
    static OUTPUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

#[unsafe(no_mangle)]
pub extern "C" fn alloc(length: u32) -> *mut u8 {
    Box::into_raw(vec![0u8; length as usize].into_boxed_slice()) as *mut u8
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn free(pointer: *mut u8, length: u32) {
    // SAFETY: the runtime returns a pointer and length from alloc.
    unsafe {
        drop(Box::from_raw(std::ptr::slice_from_raw_parts_mut(
            pointer,
            length as usize,
        )));
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn compile_continuations(
    input: *const u8,
    length: u32,
    requests: *const u32,
    count: u32,
) -> u32 {
    // SAFETY: the runtime owns these buffers in this Wasm instance.
    let input = unsafe { std::slice::from_raw_parts(input, length as usize) };
    // alloc returns a byte-aligned buffer, so read pairs unaligned.
    let sites = (0..count as usize)
        .map(|i| unsafe {
            (
                requests.add(2 * i).read_unaligned(),
                requests.add(2 * i + 1).read_unaligned(),
            )
        })
        .collect::<Vec<_>>();

    let (success, output) = match super::transpile(input, &sites) {
        Ok(bytes) => (1, bytes),
        Err(error) => (0, format!("{error:#}").into_bytes()),
    };
    OUTPUT.with(|buffer| *buffer.borrow_mut() = output);
    success
}

#[unsafe(no_mangle)]
pub extern "C" fn output_ptr() -> *const u8 {
    OUTPUT.with(|buffer| buffer.borrow().as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn output_len() -> usize {
    OUTPUT.with(|buffer| buffer.borrow().len())
}

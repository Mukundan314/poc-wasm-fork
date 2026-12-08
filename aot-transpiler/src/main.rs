//! AOT instrumentation: exception-only frame capture and compact site index.
use anyhow::{Result, ensure};
use std::{env, fs};

mod analysis;
mod capture;
mod capture_index;
mod instrument;
mod scan;

fn main() -> Result<()> {
    let a = env::args().skip(1).collect::<Vec<_>>();
    ensure!(a.len() == 2, "usage: aot-transpiler input.wasm output.wasm");
    let data = fs::read(&a[0])?;
    let scan = scan::scan(&data)?;
    let functions = analysis::analyze(&data, &scan, &scan.closure())?;
    eprintln!(
        "closure: {} of {} defined functions, {} fork sites",
        functions.len(),
        scan.bodies.len(),
        functions.values().map(|f| f.sites.len()).sum::<usize>()
    );
    fs::write(&a[1], instrument::instrument(&data, &scan, &functions)?)?;
    Ok(())
}

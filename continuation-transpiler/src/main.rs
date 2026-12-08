//! Optional native CLI for inspecting a generated combined module.
use anyhow::{Context, Result, ensure};
use std::{env, fs};

fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    ensure!(
        args.len() >= 3,
        "usage: continuation-transpiler input.wasm output.wasm function:site ..."
    );
    let sites = args[2..]
        .iter()
        .map(|arg| {
            let (function, site) = arg.split_once(':').context("expected function:site")?;
            Ok((function.parse()?, site.parse()?))
        })
        .collect::<Result<Vec<_>>>()?;
    let output = continuation_transpiler::transpile(&fs::read(&args[0])?, &sites)?;
    wasmparser::Validator::new_with_features(wasmparser::WasmFeatures::all())
        .validate_all(&output)?;
    fs::write(&args[1], output)?;
    Ok(())
}

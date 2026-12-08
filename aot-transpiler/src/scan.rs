//! Identify the transitive fork call closure and original module state.
use anyhow::{Result, bail, ensure};
use std::collections::{HashMap, HashSet};
use wasm_encoder as e;
use wasmparser::{self as p, Operator as O, Payload, ValType as V};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Sig {
    pub(crate) params: Vec<u8>,
    pub(crate) results: Vec<u8>,
}
pub(crate) fn ty(v: V) -> Result<u8> {
    Ok(match v {
        V::I32 => 0x7f,
        V::I64 => 0x7e,
        V::F32 => 0x7d,
        V::F64 => 0x7c,
        _ => bail!("non-scalar type {v:?}"),
    })
}
fn types(vs: &[V]) -> Result<Vec<u8>> {
    vs.iter().copied().map(ty).collect()
}
pub(crate) fn ety(v: u8) -> e::ValType {
    match v {
        0x7f => e::ValType::I32,
        0x7e => e::ValType::I64,
        0x7d => e::ValType::F32,
        0x7c => e::ValType::F64,
        _ => unreachable!(),
    }
}
fn sig(t: &p::FuncType) -> Result<Sig> {
    Ok(Sig {
        params: types(t.params())?,
        results: types(t.results())?,
    })
}
pub(crate) struct Scan {
    pub(crate) sigs: Vec<Sig>,
    pub(crate) ftypes: Vec<u32>,
    pub(crate) imports: u32,
    pub(crate) tables: u32,
    memories: u32,
    pub(crate) globals: Vec<(u8, bool)>,
    fork: u32,
    pub(crate) bodies: Vec<(Vec<u32>, Vec<(u32, u32)>)>,
    table_targets: HashMap<u32, HashSet<u32>>,
    dynamic_table: bool,
}
pub(crate) fn scan(data: &[u8]) -> Result<Scan> {
    let mut s = Scan {
        sigs: vec![],
        ftypes: vec![],
        imports: 0,
        tables: 0,
        memories: 0,
        globals: vec![],
        fork: u32::MAX,
        bodies: vec![],
        table_targets: HashMap::new(),
        dynamic_table: false,
    };
    for item in p::Parser::new(0).parse_all(data) {
        match item? {
            Payload::TypeSection(r) => {
                for t in r.into_iter_err_on_gc_types() {
                    s.sigs.push(sig(&t?)?);
                }
            }
            Payload::ImportSection(r) => {
                for i in r.into_imports() {
                    let i = i?;
                    match i.ty {
                        p::TypeRef::Func(t) => {
                            if i.module == "runtime" && i.name == "fork" {
                                s.fork = s.ftypes.len() as u32;
                            }
                            s.ftypes.push(t);
                            s.imports += 1;
                        }
                        _ => bail!("prototype expects function-only source imports"),
                    }
                }
            }
            Payload::FunctionSection(r) => {
                for t in r {
                    s.ftypes.push(t?);
                }
            }
            Payload::TableSection(r) => {
                for t in r {
                    let t = t?.ty;
                    ensure!(
                        !t.table64 && t.element_type == p::RefType::FUNCREF,
                        "only funcref tables supported"
                    );
                    s.tables += 1;
                }
            }
            Payload::GlobalSection(r) => {
                for g in r {
                    let t = g?.ty;
                    s.globals.push((ty(t.content_type)?, t.mutable));
                }
            }
            Payload::MemorySection(r) => {
                for m in r {
                    let m = m?;
                    ensure!(
                        !m.memory64 && !m.shared,
                        "only unshared wasm32 memory supported"
                    );
                    s.memories += 1;
                }
            }
            Payload::StartSection { .. } => {
                bail!("source start sections unsupported; use exported entry")
            }
            Payload::TagSection(_) => {
                bail!("source exception handlers not supported by cold replay prototype")
            }
            Payload::ElementSection(r) => {
                for item in r {
                    let item = item?;
                    let table = match item.kind {
                        p::ElementKind::Active { table_index, .. } => table_index.unwrap_or(0),
                        p::ElementKind::Declared => continue,
                        p::ElementKind::Passive => {
                            s.dynamic_table = true;
                            continue;
                        }
                    };
                    let dst = s.table_targets.entry(table).or_default();
                    match item.items {
                        p::ElementItems::Functions(f) => {
                            for n in f {
                                dst.insert(n?);
                            }
                        }
                        p::ElementItems::Expressions(_, exprs) => {
                            for x in exprs {
                                match x?.get_operators_reader().read()? {
                                    O::RefFunc { function_index } => {
                                        dst.insert(function_index);
                                    }
                                    O::RefNull { .. } => {}
                                    _ => s.dynamic_table = true,
                                }
                            }
                        }
                    }
                }
            }
            Payload::CodeSectionEntry(b) => {
                let mut r = b.get_operators_reader()?;
                let mut d = vec![];
                let mut i = vec![];
                while !r.eof() {
                    match r.read()? {
                        O::Call { function_index } => d.push(function_index),
                        O::CallIndirect {
                            type_index,
                            table_index,
                        } => i.push((type_index, table_index)),
                        O::TableSet { .. }
                        | O::TableInit { .. }
                        | O::TableFill { .. }
                        | O::TableCopy { .. }
                        | O::TableGrow { .. } => s.dynamic_table = true,
                        O::TryTable { .. }
                        | O::Try { .. }
                        | O::CallRef { .. }
                        | O::ReturnCall { .. }
                        | O::ReturnCallIndirect { .. }
                        | O::ReturnCallRef { .. } => {
                            bail!("unsupported source EH, typed function references or tail calls")
                        }
                        _ => {}
                    }
                }
                s.bodies.push((d, i));
            }
            _ => {}
        }
    }
    ensure!(s.fork != u32::MAX, "missing runtime.fork import");
    ensure!(s.memories == 1, "prototype requires exactly one memory");
    ensure!(
        s.sigs[s.ftypes[s.fork as usize] as usize].params.is_empty()
            && s.sigs[s.ftypes[s.fork as usize] as usize].results == [0x7f],
        "expected fork () -> i32"
    );
    Ok(s)
}
impl Scan {
    // Only parameter arity matters for carried operands at control boundaries.
    pub(crate) fn block_params(&self, block: p::BlockType) -> Result<usize> {
        Ok(match block {
            p::BlockType::Empty => 0,
            p::BlockType::Type(v) => {
                ty(v)?;
                0
            }
            p::BlockType::FuncType(i) => self.sigs[i as usize].params.len(),
        })
    }

    pub(crate) fn fsig(&self, f: u32) -> &Sig {
        &self.sigs[self.ftypes[f as usize] as usize]
    }
    pub(crate) fn indirect(&self, t: u32, table: u32, reachable: &[bool]) -> bool {
        let sig = &self.sigs[t as usize];
        if self.dynamic_table {
            return self
                .ftypes
                .iter()
                .enumerate()
                .any(|(f, &ty)| reachable[f] && &self.sigs[ty as usize] == sig);
        }
        self.table_targets.get(&table).is_some_and(|targets| {
            targets
                .iter()
                .any(|&f| reachable[f as usize] && self.fsig(f) == sig)
        })
    }
    pub(crate) fn closure(&self) -> Vec<bool> {
        let mut reach = vec![false; self.ftypes.len()];
        reach[self.fork as usize] = true;
        loop {
            let mut changed = false;
            for (n, (d, i)) in self.bodies.iter().enumerate() {
                let ix = n + self.imports as usize;
                if !reach[ix]
                    && (d.iter().any(|&f| reach[f as usize])
                        || i.iter().any(|&(t, tab)| self.indirect(t, tab, &reach)))
                {
                    reach[ix] = true;
                    changed = true;
                }
            }
            if !changed {
                return reach;
            }
        }
    }
}

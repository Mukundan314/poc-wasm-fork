//! Rewrite the module: capture imports, original-state exports, and fork handlers.
use crate::{
    analysis::Analysis,
    capture, capture_index,
    scan::{Scan, Sig, ety},
};
use anyhow::{Context, Result};
use std::collections::{BTreeMap, HashMap};
use wasm_encoder::reencode::{Error as RE, Reencode, utils};
use wasm_encoder::{self as e, BlockType as B, Instruction as I};
use wasmparser as p;

pub(crate) struct Encoder<'a> {
    pub(crate) s: &'a Scan,
    meta: &'a Analysis,
    types: Vec<Sig>,
    type_ids: HashMap<Sig, u32>,
    next_body: u32,
    table_done: bool,
    elem_done: bool,
    spill_plans: BTreeMap<u32, capture::SpillPlan>,
    capture_records: Vec<capture_index::CaptureRecord>,
}
impl<'a> Encoder<'a> {
    fn new(s: &'a Scan, meta: &'a Analysis) -> Self {
        let mut x = Self {
            s,
            meta,
            types: s.sigs.clone(),
            type_ids: s
                .sigs
                .iter()
                .cloned()
                .enumerate()
                .map(|(i, s)| (s, i as u32))
                .collect(),
            next_body: s.imports,
            table_done: false,
            elem_done: false,
            spill_plans: BTreeMap::new(),
            capture_records: Vec::new(),
        };
        for sig in [
            Sig {
                params: vec![0x7f, 0x7f],
                results: vec![],
            },
            Sig {
                params: vec![0x7f],
                results: vec![],
            },
            Sig {
                params: vec![0x7e],
                results: vec![],
            },
            Sig {
                params: vec![],
                results: vec![],
            },
        ] {
            x.add_type(sig);
        }
        for (&idx, f) in meta {
            if f.sites.is_empty() {
                continue;
            }
            x.add_type(Sig {
                params: vec![],
                results: s.fsig(idx).results.clone(),
            });
        }
        x
    }
    fn add_type(&mut self, s: Sig) -> u32 {
        if let Some(&i) = self.type_ids.get(&s) {
            i
        } else {
            let i = self.types.len() as u32;
            self.types.push(s.clone());
            self.type_ids.insert(s, i);
            i
        }
    }
    fn tid(&self, p: Vec<u8>, r: Vec<u8>) -> u32 {
        self.type_ids[&Sig {
            params: p,
            results: r,
        }]
    }
    pub(crate) fn bt(&self, p: &[u8], r: &[u8]) -> B {
        if p.is_empty() {
            if r.is_empty() {
                return B::Empty;
            }
            if r.len() == 1 {
                return B::Result(ety(r[0]));
            }
        }
        B::FunctionType(self.tid(p.to_vec(), r.to_vec()))
    }
    pub(crate) fn save(
        &self,
        w: &mut e::Function,
        idx: u32,
        pc: Option<u32>,
        pc_local: u32,
        ls: &[u8],
        live: &[u32],
    ) {
        w.instruction(&I::I32Const(idx as i32));
        match pc {
            Some(p) => w.instruction(&I::I32Const(p as i32)),
            None => w.instruction(&I::LocalGet(pc_local)),
        };
        w.instruction(&I::Call(self.s.imports));
        for &i in live {
            w.instruction(&I::LocalGet(i));
            let t = ls[i as usize];
            if t == 0x7d {
                w.instruction(&I::I32ReinterpretF32);
            }
            if t == 0x7c {
                w.instruction(&I::I64ReinterpretF64);
            }
            w.instruction(&I::Call(
                self.s.imports + if t == 0x7f || t == 0x7d { 1 } else { 2 },
            ));
        }
    }
    fn extra_table(&mut self, t: &mut e::TableSection) {
        let n = self.s.ftypes.len() as u64;
        t.table(e::TableType {
            element_type: e::RefType::FUNCREF,
            table64: false,
            minimum: n,
            maximum: Some(n),
            shared: false,
        });
        self.table_done = true;
    }
    fn extra_elem(&mut self, elements: &mut e::ElementSection) {
        let fs = (0..self.s.ftypes.len() as u32)
            .map(|i| if i < self.s.imports { i } else { i + 3 })
            .collect::<Vec<_>>();
        elements.active(
            Some(self.s.tables),
            &e::ConstExpr::i32_const(0),
            e::Elements::Functions(std::borrow::Cow::Owned(fs)),
        );
        self.elem_done = true;
    }
}
impl Reencode for Encoder<'_> {
    type Error = String;
    fn function_index(&mut self, f: u32) -> std::result::Result<u32, RE<String>> {
        Ok(if f < self.s.imports { f } else { f + 3 })
    }
    fn parse_type_section(
        &mut self,
        t: &mut e::TypeSection,
        r: p::TypeSectionReader<'_>,
    ) -> std::result::Result<(), RE<String>> {
        utils::parse_type_section(self, t, r)?;
        for s in &self.types[self.s.sigs.len()..] {
            t.ty().function(
                s.params.iter().copied().map(ety),
                s.results.iter().copied().map(ety),
            );
        }
        Ok(())
    }
    fn parse_import_section(
        &mut self,
        i: &mut e::ImportSection,
        r: p::ImportSectionReader<'_>,
    ) -> std::result::Result<(), RE<String>> {
        utils::parse_import_section(self, i, r)?;
        i.import(
            "exp_fork",
            "begin",
            e::EntityType::Function(self.tid(vec![0x7f, 0x7f], vec![])),
        );
        i.import(
            "exp_fork",
            "push32",
            e::EntityType::Function(self.tid(vec![0x7f], vec![])),
        );
        i.import(
            "exp_fork",
            "push64",
            e::EntityType::Function(self.tid(vec![0x7e], vec![])),
        );
        i.import(
            "exp_fork",
            "unwind",
            e::EntityType::Tag(e::TagType {
                kind: e::TagKind::Exception,
                func_type_idx: self.tid(vec![], vec![]),
            }),
        );
        Ok(())
    }
    fn parse_table_section(
        &mut self,
        t: &mut e::TableSection,
        r: p::TableSectionReader<'_>,
    ) -> std::result::Result<(), RE<String>> {
        utils::parse_table_section(self, t, r)?;
        self.extra_table(t);
        Ok(())
    }
    fn parse_element_section(
        &mut self,
        e: &mut e::ElementSection,
        r: p::ElementSectionReader<'_>,
    ) -> std::result::Result<(), RE<String>> {
        utils::parse_element_section(self, e, r)?;
        self.extra_elem(e);
        Ok(())
    }
    fn parse_export_section(
        &mut self,
        x: &mut e::ExportSection,
        r: p::ExportSectionReader<'_>,
    ) -> std::result::Result<(), RE<String>> {
        utils::parse_export_section(self, x, r)?;
        x.export("__xf_functions", e::ExportKind::Table, self.s.tables);
        for t in 0..self.s.tables {
            x.export(&format!("__xf_t{t}"), e::ExportKind::Table, t);
        }
        for g in 0..self.s.globals.len() {
            x.export(&format!("__xf_g{g}"), e::ExportKind::Global, g as u32);
        }
        x.export("__xf_memory", e::ExportKind::Memory, 0);
        Ok(())
    }
    fn intersperse_section_hook(
        &mut self,
        module: &mut e::Module,
        _after: Option<e::SectionId>,
        before: Option<e::SectionId>,
    ) -> std::result::Result<(), RE<String>> {
        if !self.table_done
            && (before == Some(e::SectionId::Memory)
                || before == Some(e::SectionId::Global)
                || before == Some(e::SectionId::Export))
        {
            let mut t = e::TableSection::new();
            self.extra_table(&mut t);
            module.section(&t);
        }
        if !self.elem_done
            && (before == Some(e::SectionId::DataCount) || before == Some(e::SectionId::Code))
        {
            let mut e = e::ElementSection::new();
            self.extra_elem(&mut e);
            module.section(&e);
        }
        Ok(())
    }
    fn parse_function_body(
        &mut self,
        code: &mut e::CodeSection,
        body: p::FunctionBody<'_>,
    ) -> std::result::Result<(), RE<String>> {
        let idx = self.next_body;
        self.next_body += 1;
        let Some(f) = self.meta.get(&idx) else {
            return utils::parse_function_body(self, code, body);
        };
        if f.sites.is_empty() {
            return utils::parse_function_body(self, code, body);
        }
        let plan = self.spill_plans.remove(&idx).expect("missing spill plan");
        let (w, record) = capture::instrument_function(self, idx, f, body, plan)
            .map_err(|e| RE::UserError(format!("{e:?}")))?;
        code.function(&w);
        self.capture_records.push(record);
        Ok(())
    }
}
pub(crate) fn instrument(data: &[u8], s: &Scan, meta: &Analysis) -> Result<Vec<u8>> {
    let mut x = Encoder::new(s, meta);
    x.spill_plans = capture::plan_spills(data, meta)?;
    let mut module = e::Module::new();
    x.parse_core_module(&mut module, p::Parser::new(0), data)
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    let index = capture_index::encode(&x.capture_records, s);
    eprintln!(
        "capture index: {} bytes for {} functions",
        index.len(),
        x.capture_records.len()
    );
    module.section(&e::CustomSection {
        name: "cold.direct".into(),
        data: std::borrow::Cow::Owned(index),
    });
    let bytes = module.finish();
    p::Validator::new_with_features(p::WasmFeatures::all())
        .validate_all(&bytes)
        .context("validate rewritten module")?;
    Ok(bytes)
}

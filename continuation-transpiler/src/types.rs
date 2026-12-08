use anyhow::{Result, bail};
use std::collections::HashMap;
use wasm_encoder::{BlockType, ValType as EncodedType};
use wasmparser::{BlockType as ParsedBlock, ValType};

pub(crate) const I32: u8 = 0x7f;
pub(crate) const I64: u8 = 0x7e;
pub(crate) const F32: u8 = 0x7d;
pub(crate) const F64: u8 = 0x7c;

pub(crate) type Signature = (Vec<u8>, Vec<u8>);

pub(crate) fn scalar_type(ty: ValType) -> Result<u8> {
    Ok(match ty {
        ValType::I32 => I32,
        ValType::I64 => I64,
        ValType::F32 => F32,
        ValType::F64 => F64,
        _ => bail!("non-scalar type {ty:?}"),
    })
}

pub(crate) fn encode_type(ty: u8) -> EncodedType {
    match ty {
        I32 => EncodedType::I32,
        I64 => EncodedType::I64,
        F32 => EncodedType::F32,
        F64 => EncodedType::F64,
        _ => panic!("invalid scalar type"),
    }
}

// Floating-point locals are captured as their exact integer bit patterns.
pub(crate) fn capture_type(ty: u8) -> u8 {
    match ty {
        F32 => I32,
        F64 => I64,
        _ => ty,
    }
}

#[derive(Default)]
pub(crate) struct ModuleTypes {
    pub(crate) signatures: Vec<Signature>,
    pub(crate) function_types: Vec<u32>,
    type_ids: HashMap<Signature, u32>,
}

impl ModuleTypes {
    pub(crate) fn add_original(&mut self, params: &[ValType], results: &[ValType]) -> Result<()> {
        let signature = (
            params
                .iter()
                .copied()
                .map(scalar_type)
                .collect::<Result<_>>()?,
            results
                .iter()
                .copied()
                .map(scalar_type)
                .collect::<Result<_>>()?,
        );
        self.type_ids
            .insert(signature.clone(), self.signatures.len() as u32);
        self.signatures.push(signature);
        Ok(())
    }

    pub(crate) fn function_signature(&self, function: u32) -> &Signature {
        &self.signatures[self.function_types[function as usize] as usize]
    }

    pub(crate) fn block_signature(&self, ty: ParsedBlock) -> Result<Signature> {
        Ok(match ty {
            ParsedBlock::Empty => (vec![], vec![]),
            ParsedBlock::Type(ty) => (vec![], vec![scalar_type(ty)?]),
            ParsedBlock::FuncType(index) => self.signatures[index as usize].clone(),
        })
    }

    pub(crate) fn type_id(&mut self, params: &[u8], results: &[u8]) -> u32 {
        let signature = (params.to_vec(), results.to_vec());
        if let Some(&id) = self.type_ids.get(&signature) {
            return id;
        }
        let id = self.signatures.len() as u32;
        self.signatures.push(signature.clone());
        self.type_ids.insert(signature, id);
        id
    }

    pub(crate) fn block_type(&mut self, params: &[u8], results: &[u8]) -> BlockType {
        match (params, results) {
            ([], []) => BlockType::Empty,
            ([], [result]) => BlockType::Result(encode_type(*result)),
            _ => BlockType::FunctionType(self.type_id(params, results)),
        }
    }
}

pub mod checker;
pub mod symbols;
pub mod ty;
pub mod value_form;

use faro_diag::Diagnostic;
use faro_syntax::ast;
use std::collections::{BTreeSet, HashMap};

pub struct CheckUnit<'a> {
    pub module_id: &'a str,
    pub file: &'a ast::File,
}

#[derive(Debug, Clone)]
pub struct TypeCheckOutput {
    pub symbols: symbols::SymbolTable,
    pub type_props: HashMap<String, ty::TypeProperties>,
    pub expr_types: HashMap<(String, usize, usize), ty::Ty>,
    pub expr_errors: HashMap<(String, usize, usize), BTreeSet<String>>,
    pub diagnostics: Vec<Diagnostic>,
}

pub fn check_files(units: &[CheckUnit<'_>]) -> TypeCheckOutput {
    checker::check_files(units)
}

pub fn check_single_file(module_id: &str, file: &ast::File) -> TypeCheckOutput {
    check_files(&[CheckUnit { module_id, file }])
}

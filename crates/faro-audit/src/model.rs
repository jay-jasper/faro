use faro_diag::{Diagnostic, Span};
use faro_syntax::ast::ParamMode;
use faro_types::ty::ValueForm;
use std::collections::BTreeSet;

/// Complete §3.6 contract-first audit output for a checked Faro workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditReport {
    /// Whether the workspace passed parsing, type checking, and static analysis with zero diagnostics.
    pub ok: bool,
    /// Total elapsed wall-clock time in milliseconds to check and extract the audit report.
    pub elapsed_ms: u64,
    /// Diagnostics produced while checking the workspace (empty when `ok` is true).
    pub diagnostics: Vec<Diagnostic>,
    /// Per-module audit views in workspace file order.
    pub modules: Vec<ModuleAudit>,
}

/// All seven §3.6 audit sections for a single Faro module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleAudit {
    /// Module/file identifier (matching `SourceFile.name`).
    pub module: String,
    /// Section 1: Exported types (`struct`, `view struct`, `unique struct`, `enum`, `type`).
    pub types: Vec<TypeAudit>,
    /// Section 2 & 4: Public functions and methods with signatures, errors, `uses`, contracts, and verification status.
    pub pub_fns: Vec<FnAudit>,
    /// Section 3: Private functions and methods with compiler-inferred capability sets.
    pub private_fns: Vec<PrivateFnAudit>,
    /// Section 5: `with` capability binding points and the capabilities digested by each implementation.
    pub cap_bindings: Vec<CapBindingAudit>,
    /// Section 6: Inventory of `unsafe` blocks, `Hardware.map`/`asm`, `static mut`, and `extern` declarations/calls.
    pub unsafe_items: Vec<UnsafeItemAudit>,
    /// Section 7: `unique` type `discard` hooks, required discard capabilities, and default drop order.
    pub unique_discards: Vec<UniqueDiscardAudit>,
}

/// Classification of an exported Faro type declaration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypeKind {
    Struct,
    ViewStruct,
    UniqueStruct,
    Enum,
    TypeAlias,
}

impl TypeKind {
    /// Canonical lowercase label for text and JSON serialization.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Struct => "struct",
            Self::ViewStruct => "view struct",
            Self::UniqueStruct => "unique struct",
            Self::Enum => "enum",
            Self::TypeAlias => "type",
        }
    }
}

/// Audit summary for an exported type (`pub struct`, `pub enum`, or `pub type`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeAudit {
    /// Leading `///` documentation comment above the declaration, if any.
    pub doc: Option<String>,
    /// Declaration kind (`struct`, `view struct`, `unique struct`, `enum`, or `type`).
    pub kind: TypeKind,
    /// Declared type name.
    pub name: String,
    /// Declared generic parameter names, if any.
    pub generics: Vec<String>,
    /// Classified value form (`Trivial`, `Shared`, `Owned`, `Unique`, or `View`).
    pub value_form: ValueForm,
    /// Whether values of this type may cross async/task boundaries.
    pub sendable: bool,
    /// Struct fields (empty for enums and aliases).
    pub fields: Vec<FieldAudit>,
    /// Enum variants (empty for structs and aliases).
    pub variants: Vec<VariantAudit>,
    /// Raw source expressions of struct `invariant` clauses.
    pub invariants: Vec<String>,
    /// Target type expression for `type` aliases (`None` for structs and enums).
    pub alias_target: Option<String>,
    /// Source span of the type declaration.
    pub span: Span,
}

/// Audit summary for a struct field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldAudit {
    /// Whether the field is declared `pub`.
    pub is_pub: bool,
    /// Field name.
    pub name: String,
    /// Rendered field type expression.
    pub ty: String,
    /// True when the field is `pub`, marking it readable but read-only outside its defining module.
    pub cross_module_readonly: bool,
    /// Source span of the field declaration.
    pub span: Span,
}

/// Audit summary for an enum variant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VariantAudit {
    /// Variant name.
    pub name: String,
    /// Rendered payload types (empty for unit variants).
    pub payload: Vec<String>,
    /// Source span of the variant declaration.
    pub span: Span,
}

/// Audit summary for a single function or method parameter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParamAudit {
    /// Ownership passing mode (`Borrow`, `Inout`, or `Take`).
    pub mode: ParamMode,
    /// Parameter name (`"self"` for method receivers).
    pub name: String,
    /// Rendered parameter type (`"Self"` or receiver type for `self`).
    pub ty: String,
    /// True when this parameter is a `self` receiver.
    pub is_self: bool,
}

/// Audit summary of a function's `contract { ... }` clauses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContractAudit {
    /// Source expressions of `require` preconditions.
    pub requires: Vec<String>,
    /// Source expressions of `ensure` postconditions.
    pub ensures: Vec<String>,
    /// Source expressions of `onfail` failure-preservation postconditions.
    pub onfails: Vec<String>,
    /// Source span of the `contract` block.
    pub span: Span,
}

/// Contract verification status placeholder (populated by `faro-verify` in later milestones).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerificationStatus {
    /// Result of Tier 2 property/contract test execution (`None` if not yet run).
    pub tier2_passed: Option<bool>,
    /// Contract mutation kill rate percentage (`None` if not yet measured).
    pub kill_rate_pct: Option<u8>,
    /// Tier 3 formal verification status (e.g., `"not_enabled"` or `"enabled (@verify)"`).
    pub tier3_status: String,
}

impl Default for VerificationStatus {
    fn default() -> Self {
        Self {
            tier2_passed: None,
            kill_rate_pct: None,
            tier3_status: "not_enabled".to_string(),
        }
    }
}

/// Audit summary for a public function or method.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FnAudit {
    /// Leading `///` documentation comment above the function, if any.
    pub doc: Option<String>,
    /// Function or method name.
    pub name: String,
    /// Owning type or inline module name for methods and `mod` functions, if any.
    pub owner: Option<String>,
    /// Trait or capability name for `impl TraitOrCap for Type` methods, if any.
    pub impl_trait: Option<String>,
    /// Declared generic and capability parameters, if any.
    pub generics: Vec<String>,
    /// Whether the function/method is declared `pub`.
    pub is_pub: bool,
    /// Parameter list including any `self` receiver.
    pub params: Vec<ParamAudit>,
    /// Rendered return type (e.g. `"()"` or `"u64"`).
    pub ret_ty: String,
    /// Declared error enum names from `! E1 | E2`.
    pub declared_errors: BTreeSet<String>,
    /// Exact error variants inferred across `fail`, `?`, and `match` arms.
    pub inferred_errors: BTreeSet<String>,
    /// Capabilities literally written in the function's `uses [...]` clause.
    pub declared_uses: Vec<String>,
    /// Capabilities after expanding `cap` aliases and enclosing `impl ... uses [...]` clauses.
    pub expanded_uses: BTreeSet<String>,
    /// True when `expanded_uses` contains `Alloc`.
    pub alloc: bool,
    /// True when `expanded_uses` contains `Async`.
    pub suspends: bool,
    /// True when the function body contains an `unsafe { ... }` block.
    pub has_unsafe: bool,
    /// Optional `contract { ... }` block summary.
    pub contract: Option<ContractAudit>,
    /// Tier 2 / Tier 3 contract verification summary.
    pub verification: VerificationStatus,
    /// Source span of the function declaration.
    pub span: Span,
}

/// Audit summary for a private function or method (collapsed by default in text output).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrivateFnAudit {
    /// Function or method name.
    pub name: String,
    /// Owning type or inline module name for methods and `mod` functions, if any.
    pub owner: Option<String>,
    /// Compiler-inferred capability set for this private function.
    pub inferred_uses: BTreeSet<String>,
    /// True when `inferred_uses` contains `Alloc`.
    pub alloc: bool,
    /// True when `inferred_uses` contains `Async`.
    pub suspends: bool,
    /// True when the function body contains an `unsafe { ... }` block.
    pub has_unsafe: bool,
    /// Source span of the function declaration.
    pub span: Span,
}

/// Audit summary for a `with { Cap: [inout] impl_expr }` capability binding point.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapBindingAudit {
    /// Key of the enclosing function or method where the `with` block appears.
    pub enclosing_fn: String,
    /// Bound capability name.
    pub cap_name: String,
    /// Concrete type of the capability implementation expression.
    pub impl_ty: String,
    /// Whether the capability handler was bound as `inout`.
    pub is_inout: bool,
    /// Underlying capabilities encapsulated ("digested") by the bound implementation.
    pub digested_caps: BTreeSet<String>,
    /// Source span of the `with` binding.
    pub span: Span,
}

/// Classification of an unsafe or privileged FFI/hardware construct.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnsafeKind {
    UnsafeBlock,
    HardwareMap,
    HardwareAsm,
    StaticMut,
    ExternDecl,
    ExternCall,
}

impl UnsafeKind {
    /// Canonical lowercase label for text and JSON serialization.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::UnsafeBlock => "unsafe_block",
            Self::HardwareMap => "hardware_map",
            Self::HardwareAsm => "hardware_asm",
            Self::StaticMut => "static_mut",
            Self::ExternDecl => "extern_decl",
            Self::ExternCall => "extern_call",
        }
    }
}

/// Single entry in the §3.6 unsafe inventory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsafeItemAudit {
    /// Category of unsafe/privileged operation.
    pub kind: UnsafeKind,
    /// Enclosing function or method key, or `None` for module-level items (`static mut`, `extern`).
    pub enclosing_fn: Option<String>,
    /// Concise contextual description (e.g., `Hardware.map` address, `asm` template, symbol name).
    pub detail: String,
    /// Source span of the unsafe construct.
    pub span: Span,
}

/// Audit summary of `discard` behavior for a `unique struct`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UniqueDiscardAudit {
    /// Name of the `unique struct`.
    pub type_name: String,
    /// True when the type implements a custom `discard(take self)`.
    pub custom_discard: bool,
    /// Capabilities required when discarding a value of this type.
    pub discard_caps: BTreeSet<String>,
    /// Field drop order (empty for custom `discard`, reverse declaration order for default drop).
    pub drop_order: Vec<String>,
    /// Source span of the `discard` method (if custom) or `unique struct` declaration.
    pub span: Span,
}

impl AuditReport {
    /// Apply Tier 2 verification results `(module, fn_name, owner, passed, kill_rate_pct)`
    /// onto matching public function entries in `self.modules`.
    #[allow(clippy::type_complexity)]
    pub fn apply_verification_results(
        &mut self,
        results: &[(String, String, Option<String>, bool, Option<u8>)],
    ) {
        for (module, fn_name, owner, passed, kill_rate_pct) in results {
            for mod_audit in &mut self.modules {
                if mod_audit.module != *module {
                    continue;
                }
                for fn_audit in &mut mod_audit.pub_fns {
                    let owner_matches = match (&fn_audit.owner, owner) {
                        (Some(a), Some(b)) => {
                            a == b || a.replace("::", ".") == b.replace("::", ".")
                        }
                        (None, None) => true,
                        _ => false,
                    };
                    if fn_audit.name == *fn_name && owner_matches {
                        fn_audit.verification.tier2_passed = Some(*passed);
                        fn_audit.verification.kill_rate_pct = *kill_rate_pct;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::audit_single_source;

    #[test]
    fn apply_verification_results_updates_top_level_and_impl_methods() {
        let src = r#"pub struct Vault {
    pub total: u64,
}

impl Vault {
    @verify
    pub fn deposit(inout self, amount: u64)
    contract {
        require amount > 0
        ensure self.total == old(self.total) + amount
    } {
        self.total = self.total + amount
    }
}

pub fn ping(x: u64) -> u64 {
    return x + 1
}
"#;
        let mut report = audit_single_source("vault.faro", src);
        assert!(report.ok, "diagnostics: {:?}", report.diagnostics);

        report.apply_verification_results(&[
            (
                "vault.faro".to_string(),
                "deposit".to_string(),
                Some("Vault".to_string()),
                true,
                Some(88),
            ),
            (
                "vault.faro".to_string(),
                "ping".to_string(),
                None,
                false,
                None,
            ),
            (
                "other.faro".to_string(),
                "deposit".to_string(),
                Some("Vault".to_string()),
                false,
                Some(0),
            ),
        ]);

        let pub_fns = &report.modules[0].pub_fns;
        let ping = pub_fns.iter().find(|f| f.name == "ping").unwrap();
        assert_eq!(ping.verification.tier2_passed, Some(false));
        assert_eq!(ping.verification.kill_rate_pct, None);

        let deposit = pub_fns.iter().find(|f| f.name == "deposit").unwrap();
        assert_eq!(deposit.verification.tier2_passed, Some(true));
        assert_eq!(deposit.verification.kill_rate_pct, Some(88));

        let text = report.to_text(false);
        assert!(
            text.contains(
                "  verification: Tier 2 passed · kill rate 88% · Tier 3: enabled (@verify)"
            ),
            "{text}"
        );
        assert!(
            text.contains("  verification: Tier 2 failed · kill rate n/a · Tier 3: not_enabled"),
            "{text}"
        );

        let json = report.to_json();
        assert!(
            json.contains(
                r#""tier2_passed":true,"kill_rate_pct":88,"tier3_status":"enabled (@verify)""#
            ),
            "{json}"
        );
        assert!(
            json.contains(
                r#""tier2_passed":false,"kill_rate_pct":null,"tier3_status":"not_enabled""#
            ),
            "{json}"
        );
    }
}

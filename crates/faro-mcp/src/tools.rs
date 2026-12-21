use crate::explain::{explain_code, suggest_codes};
use crate::json::{parse_json, Json};
use crate::std_lookup::lookup_std_symbol;
use faro_audit::{audit_workspace, FnAudit};
use faro_check::{check_workspace, check_workspace_detailed, CheckedWorkspace, SourceFile};
use faro_diag::{CheckReport, PatchEdit, Span};
use faro_syntax::ast::{
    ArmBody, Block, CapBody, ContractClause, Expr, ExprKind, FnDecl, FnSig, GenericParam, ImplDecl,
    Item, ItemKind, LoopClause, Param, Pattern, PatternKind, Stmt, StmtKind, StructDecl,
    StructMember, TypeExpr, TypePath, UseDecl,
};
use faro_syntax::rustisms::apply_edits;
use faro_types::symbols::{type_head_name, SymbolTable};
use faro_types::ty::{PrimTy, Ty};
use faro_verify::{
    verify_workspace, verify_workspace_tier3, FnVerifyReport, SmtFnReport, SmtStatus, VerifyConfig,
    VerifyStatus,
};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::fmt;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::Instant;

const SKIPPED_DIRS: &[&str] = &[".git", "target", "results", ".superpowers"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolError {
    InvalidParams(String),
    ExecutionError(String),
}

impl fmt::Display for ToolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ToolError::InvalidParams(msg) => write!(f, "invalid params: {msg}"),
            ToolError::ExecutionError(msg) => write!(f, "execution error: {msg}"),
        }
    }
}

impl std::error::Error for ToolError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpWorkspace {
    root: PathBuf,
}

impl McpWorkspace {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Normalize a file path for virtual overlays / span edits, rejecting any `..` traversal
    /// that escapes `self.root` and normalizing paths inside `self.root` to forward-slash
    /// relative form (e.g. `"sub/b.faro"`).
    pub fn normalize_virtual_path(&self, raw: &str) -> Result<String, ToolError> {
        if raw.trim().is_empty() {
            return Err(ToolError::InvalidParams(
                "file path must not be empty or whitespace".to_string(),
            ));
        }
        let (_, display) = self.resolve_path(raw)?;
        if display == "." || display.ends_with('/') {
            return Err(ToolError::InvalidParams(format!(
                "file path `{raw}` must name a file, not a directory"
            )));
        }
        Ok(display)
    }

    /// Deterministically collect all `.faro` source files under `self.root`, skipping
    /// `.git`, `target`, `results`, and `.superpowers` directories.
    pub fn collect_faro_files(&self) -> Result<Vec<SourceFile>, ToolError> {
        if !self.root.exists() {
            return Err(ToolError::ExecutionError(format!(
                "workspace root does not exist: {}",
                self.root.display()
            )));
        }
        let mut paths = Vec::new();
        let mut visited_dirs = HashSet::new();
        let canon_root = fs::canonicalize(&self.root).ok();
        self.walk_faro_dir(
            &self.root,
            canon_root.as_deref(),
            &mut visited_dirs,
            &mut paths,
        )?;
        self.read_source_files(&paths)
    }

    /// Collect `.faro` source files from `paths` (if provided) or `self.root` (if `None`).
    pub fn collect_from_optional_paths(
        &self,
        paths: Option<&[String]>,
    ) -> Result<Vec<SourceFile>, ToolError> {
        match paths {
            None => self.collect_faro_files(),
            Some(list) => self.collect_explicit_paths(list),
        }
    }

    fn collect_explicit_paths(&self, paths: &[String]) -> Result<Vec<SourceFile>, ToolError> {
        if paths.is_empty() {
            return Err(ToolError::InvalidParams(
                "`paths` array must not be empty".to_string(),
            ));
        }
        let mut collected = Vec::new();
        let mut visited_dirs = HashSet::new();
        let canon_root = fs::canonicalize(&self.root).ok();
        for raw in paths {
            let (disk_path, _) = self.resolve_path(raw)?;
            if !disk_path.exists() {
                return Err(ToolError::InvalidParams(format!(
                    "path does not exist: {raw}"
                )));
            }
            if disk_path.is_file() {
                collected.push(disk_path);
            } else if disk_path.is_dir() {
                self.walk_faro_dir(
                    &disk_path,
                    canon_root.as_deref(),
                    &mut visited_dirs,
                    &mut collected,
                )?;
            } else {
                return Err(ToolError::InvalidParams(format!(
                    "unsupported path kind: {raw}"
                )));
            }
        }
        self.read_source_files(&collected)
    }

    fn resolve_path(&self, raw: &str) -> Result<(PathBuf, String), ToolError> {
        if raw.trim().is_empty() || raw.contains('\0') {
            return Err(ToolError::InvalidParams(
                "file path must be a non-empty string".to_string(),
            ));
        }

        let normalized_input = raw.replace('\\', "/");
        let path = Path::new(&normalized_input);

        if path.is_relative() {
            let mut stack: Vec<String> = Vec::new();
            for comp in path.components() {
                match comp {
                    Component::CurDir => {}
                    Component::Normal(seg) => stack.push(seg.to_string_lossy().into_owned()),
                    Component::ParentDir => {
                        if stack.pop().is_none() {
                            return Err(ToolError::InvalidParams(format!(
                                "path `{raw}` escapes workspace root"
                            )));
                        }
                    }
                    Component::RootDir | Component::Prefix(_) => {}
                }
            }

            let disk_path = if stack.is_empty() {
                self.root.clone()
            } else {
                let mut p = self.root.clone();
                for seg in &stack {
                    p.push(seg);
                }
                p
            };
            self.ensure_not_symlink_escape(&stack, raw)?;

            let display = if stack.is_empty() {
                ".".to_string()
            } else {
                stack.join("/")
            };
            return Ok((disk_path, display));
        }

        // Absolute path: reject any path outside workspace root (including symlink escapes).
        let mut stack: Vec<String> = Vec::new();
        for comp in path.components() {
            match comp {
                Component::RootDir | Component::Prefix(_) | Component::CurDir => {}
                Component::Normal(seg) => stack.push(seg.to_string_lossy().into_owned()),
                Component::ParentDir => {
                    stack.pop();
                }
            }
        }
        let mut normalized_abs = PathBuf::from("/");
        for seg in &stack {
            normalized_abs.push(seg);
        }

        if let Some(rel_display) = self.strip_root_display(&normalized_abs) {
            if rel_display != "." {
                let rel_segs: Vec<String> = rel_display.split('/').map(str::to_string).collect();
                self.ensure_not_symlink_escape(&rel_segs, raw)?;
            }
            return Ok((normalized_abs, rel_display));
        }

        Err(ToolError::InvalidParams(format!(
            "path `{raw}` escapes workspace root"
        )))
    }

    fn ensure_not_symlink_escape(&self, stack: &[String], raw: &str) -> Result<(), ToolError> {
        let Ok(canon_root) = fs::canonicalize(&self.root) else {
            return Ok(());
        };
        let mut cur = self.root.clone();
        for seg in stack {
            cur.push(seg);
            match fs::symlink_metadata(&cur) {
                Ok(meta) => {
                    if meta.file_type().is_symlink() {
                        if let Ok(canon_target) = fs::canonicalize(&cur) {
                            if !canon_target.starts_with(&canon_root) {
                                return Err(ToolError::InvalidParams(format!(
                                    "path `{raw}` escapes workspace root via symlink"
                                )));
                            }
                        } else {
                            let link_target = fs::read_link(&cur).map_err(|_| {
                                ToolError::InvalidParams(format!(
                                    "path `{raw}` contains unreadable symlink"
                                ))
                            })?;
                            let resolved = if link_target.is_absolute() {
                                lexical_normalize_abs(&link_target)
                            } else {
                                let parent = cur.parent().unwrap_or(&self.root);
                                let base = fs::canonicalize(parent)
                                    .unwrap_or_else(|_| parent.to_path_buf());
                                lexical_normalize_abs(&base.join(&link_target))
                            };
                            if !resolved.starts_with(&canon_root)
                                && !resolved.starts_with(&self.root)
                            {
                                return Err(ToolError::InvalidParams(format!(
                                    "path `{raw}` escapes workspace root via broken symlink"
                                )));
                            }
                        }
                    } else if let Ok(canon_cur) = fs::canonicalize(&cur) {
                        if !canon_cur.starts_with(&canon_root) {
                            return Err(ToolError::InvalidParams(format!(
                                "path `{raw}` escapes workspace root via symlink"
                            )));
                        }
                    }
                }
                Err(_) => break,
            }
        }
        Ok(())
    }

    fn effective_abs_root(&self) -> PathBuf {
        if self.root.is_relative() {
            std::env::current_dir()
                .map(|cwd| lexical_normalize_abs(&cwd.join(&self.root)))
                .unwrap_or_else(|_| self.root.clone())
        } else {
            lexical_normalize_abs(&self.root)
        }
    }

    fn strip_root_display(&self, abs_path: &Path) -> Option<String> {
        let norm_abs = lexical_normalize_abs(abs_path);
        let eff_root = self.effective_abs_root();
        if let Ok(rel) = norm_abs.strip_prefix(&eff_root) {
            let s = path_to_forward_slash(rel);
            return Some(if s.is_empty() { ".".to_string() } else { s });
        }

        let canon_root = fs::canonicalize(&self.root).ok()?;
        // Resolve the deepest existing ancestor so non-existent virtual paths inside a
        // symlinked or relative workspace root (e.g., `.` or `/var` -> `/private/var`)
        // still map cleanly inside `canon_root`.
        let mut tail_rev: Vec<String> = Vec::new();
        let mut probe: &Path = &norm_abs;
        loop {
            if let Ok(canon_probe) = fs::canonicalize(probe) {
                if let Ok(rel_prefix) = canon_probe.strip_prefix(&canon_root) {
                    let mut parts: Vec<String> = rel_prefix
                        .components()
                        .filter_map(|c| match c {
                            Component::Normal(seg) => Some(seg.to_string_lossy().into_owned()),
                            _ => None,
                        })
                        .collect();
                    parts.extend(tail_rev.into_iter().rev());
                    return Some(if parts.is_empty() {
                        ".".to_string()
                    } else {
                        parts.join("/")
                    });
                }
                return None;
            }
            let name = probe.file_name()?;
            tail_rev.push(name.to_string_lossy().into_owned());
            probe = probe.parent()?;
        }
    }

    fn display_name_for_path(&self, disk_path: &Path) -> String {
        if let Some(rel) = self.strip_root_display(disk_path) {
            return rel;
        }
        if let Ok(rel) = disk_path.strip_prefix(&self.root) {
            let s = path_to_forward_slash(rel);
            if !s.is_empty() {
                return s;
            }
        }
        path_to_forward_slash(disk_path)
    }

    fn walk_faro_dir(
        &self,
        dir: &Path,
        canon_root: Option<&Path>,
        visited_dirs: &mut HashSet<PathBuf>,
        out: &mut Vec<PathBuf>,
    ) -> Result<(), ToolError> {
        if let Ok(canon_dir) = fs::canonicalize(dir) {
            if let Some(root) = canon_root {
                if !canon_dir.starts_with(root) {
                    return Ok(());
                }
            }
            if !visited_dirs.insert(canon_dir) {
                return Ok(());
            }
        }

        let mut entries: Vec<PathBuf> = fs::read_dir(dir)
            .map_err(|e| {
                ToolError::ExecutionError(format!(
                    "failed to read directory {}: {e}",
                    dir.display()
                ))
            })?
            .map(|entry| entry.map(|e| e.path()))
            .collect::<Result<_, _>>()
            .map_err(|e| {
                ToolError::ExecutionError(format!("failed to iterate {}: {e}", dir.display()))
            })?;

        entries.sort();

        for path in entries {
            let file_name = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or_default();
            let meta = fs::symlink_metadata(&path).map_err(|e| {
                ToolError::ExecutionError(format!("failed to stat {}: {e}", path.display()))
            })?;

            if meta.file_type().is_symlink() {
                let Ok(canon_target) = fs::canonicalize(&path) else {
                    // Broken symlink: skip during workspace discovery.
                    continue;
                };
                if let Some(root) = canon_root {
                    if !canon_target.starts_with(root) {
                        continue;
                    }
                }
                let Ok(target_meta) = fs::metadata(&path) else {
                    continue;
                };
                if target_meta.is_dir() {
                    if SKIPPED_DIRS.contains(&file_name) {
                        continue;
                    }
                    self.walk_faro_dir(&path, canon_root, visited_dirs, out)?;
                } else if target_meta.is_file()
                    && path.extension().and_then(|s| s.to_str()) == Some("faro")
                {
                    out.push(path);
                }
            } else if meta.is_dir() {
                if SKIPPED_DIRS.contains(&file_name) {
                    continue;
                }
                self.walk_faro_dir(&path, canon_root, visited_dirs, out)?;
            } else if meta.is_file() && path.extension().and_then(|s| s.to_str()) == Some("faro") {
                out.push(path);
            }
        }
        Ok(())
    }

    fn read_source_files(&self, raw_paths: &[PathBuf]) -> Result<Vec<SourceFile>, ToolError> {
        let mut seen = HashSet::new();
        let mut files = Vec::new();
        for path in raw_paths {
            let dedup_key = fs::canonicalize(path).unwrap_or_else(|_| path.clone());
            if !seen.insert(dedup_key) {
                continue;
            }
            let content = fs::read_to_string(path).map_err(|e| {
                ToolError::ExecutionError(format!("failed to read {}: {e}", path.display()))
            })?;
            files.push(SourceFile {
                name: self.display_name_for_path(path),
                content,
            });
        }
        files.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(files)
    }
}

fn lexical_normalize_abs(path: &Path) -> PathBuf {
    let mut stack: Vec<String> = Vec::new();
    for comp in path.components() {
        match comp {
            Component::RootDir | Component::Prefix(_) | Component::CurDir => {}
            Component::Normal(seg) => stack.push(seg.to_string_lossy().into_owned()),
            Component::ParentDir => {
                stack.pop();
            }
        }
    }
    let mut out = PathBuf::from("/");
    for seg in &stack {
        out.push(seg);
    }
    out
}

fn path_to_forward_slash(path: &Path) -> String {
    let parts: Vec<String> = path
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    if path.is_absolute() {
        format!("/{}", parts.join("/"))
    } else {
        parts.join("/")
    }
}

/// Dispatch an MCP tool call by name with JSON arguments.
pub fn call_tool(ws: &McpWorkspace, name: &str, args: &Json) -> Result<Json, ToolError> {
    if args.as_obj().is_none() {
        return Err(ToolError::InvalidParams(
            "tool arguments must be a JSON object".to_string(),
        ));
    }

    match name {
        "query_audit" => handle_query_audit(ws, args),
        "std_lookup" => handle_std_lookup(args),
        "speculative_check" => handle_speculative_check(ws, args),
        "blast_radius" => handle_blast_radius(ws, args),
        "explain" => handle_explain(args),
        "run_contracts" => handle_run_contracts(ws, args),
        _ => Err(ToolError::InvalidParams(format!("unknown tool `{name}`"))),
    }
}

fn reject_unknown_keys(
    obj: &BTreeMap<String, Json>,
    allowed: &[&str],
    context: &str,
) -> Result<(), ToolError> {
    for key in obj.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(ToolError::InvalidParams(format!(
                "unknown field `{key}` in {context}"
            )));
        }
    }
    Ok(())
}

fn require_non_empty_str<'a>(args: &'a Json, field: &str) -> Result<&'a str, ToolError> {
    let val = args
        .get(field)
        .and_then(Json::as_str)
        .ok_or_else(|| ToolError::InvalidParams(format!("missing string field `{field}`")))?;
    let trimmed = val.trim();
    if trimmed.is_empty() {
        return Err(ToolError::InvalidParams(format!(
            "field `{field}` must not be empty"
        )));
    }
    Ok(trimmed)
}

fn optional_bool(args: &Json, field: &str, default: bool) -> Result<bool, ToolError> {
    match args.get(field) {
        None | Some(Json::Null) => Ok(default),
        Some(v) => v
            .as_bool()
            .ok_or_else(|| ToolError::InvalidParams(format!("field `{field}` must be a boolean"))),
    }
}

fn optional_string_array(args: &Json, field: &str) -> Result<Option<Vec<String>>, ToolError> {
    match args.get(field) {
        None | Some(Json::Null) => Ok(None),
        Some(v) => {
            let items = v.as_array().ok_or_else(|| {
                ToolError::InvalidParams(format!("field `{field}` must be an array of strings"))
            })?;
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                let s = item.as_str().ok_or_else(|| {
                    ToolError::InvalidParams(format!("every element of `{field}` must be a string"))
                })?;
                if s.trim().is_empty() {
                    return Err(ToolError::InvalidParams(format!(
                        "`{field}` entries must not be empty"
                    )));
                }
                out.push(s.to_string());
            }
            Ok(Some(out))
        }
    }
}

fn handle_query_audit(ws: &McpWorkspace, args: &Json) -> Result<Json, ToolError> {
    if let Some(obj) = args.as_obj() {
        reject_unknown_keys(obj, &["module", "show_private"], "query_audit arguments")?;
    }
    let module = require_non_empty_str(args, "module")?;
    let show_private = optional_bool(args, "show_private", false)?;
    let files = ws.collect_explicit_paths(&[module.to_string()])?;
    if files.is_empty() {
        return Err(ToolError::InvalidParams(format!(
            "no `.faro` files found in `{module}`"
        )));
    }

    let report = audit_workspace(&files);
    let text = report.to_text(show_private);
    let audit = parse_json(&report.to_json())
        .map_err(|e| ToolError::ExecutionError(format!("failed to parse AuditReport JSON: {e}")))?;

    Ok(Json::obj([
        ("ok", Json::Bool(report.ok)),
        ("text", Json::Str(text)),
        ("audit", audit),
    ]))
}

fn handle_std_lookup(args: &Json) -> Result<Json, ToolError> {
    if let Some(obj) = args.as_obj() {
        reject_unknown_keys(obj, &["symbol"], "std_lookup arguments")?;
    }
    let symbol = require_non_empty_str(args, "symbol")?;
    let matches = lookup_std_symbol(symbol);
    let count = matches.len() as i64;
    let json_matches: Vec<Json> = matches.into_iter().map(|m| m.to_json()).collect();

    Ok(Json::obj([
        ("query", Json::Str(symbol.to_string())),
        ("count", Json::Int(count)),
        ("matches", Json::Array(json_matches)),
    ]))
}

fn handle_explain(args: &Json) -> Result<Json, ToolError> {
    if let Some(obj) = args.as_obj() {
        reject_unknown_keys(obj, &["code"], "explain arguments")?;
    }
    let code = require_non_empty_str(args, "code")?;
    if let Some(exp) = explain_code(code) {
        Ok(Json::obj([
            ("found", Json::Bool(true)),
            ("explanation", exp.to_json()),
        ]))
    } else {
        let suggestions: Vec<Json> = suggest_codes(code)
            .into_iter()
            .map(|s| Json::Str(s.to_string()))
            .collect();
        Ok(Json::obj([
            ("found", Json::Bool(false)),
            ("code", Json::Str(code.to_string())),
            ("suggestions", Json::Array(suggestions)),
        ]))
    }
}

enum ParsedEdit {
    FullOverlay {
        file: String,
        content: String,
    },
    SpanEdit {
        file: String,
        start: usize,
        end: usize,
        replacement: String,
    },
}

fn parse_edit(ws: &McpWorkspace, entry: &Json, idx: usize) -> Result<ParsedEdit, ToolError> {
    let Some(obj) = entry.as_obj() else {
        return Err(ToolError::InvalidParams(format!(
            "edits[{idx}] must be a JSON object"
        )));
    };
    reject_unknown_keys(
        obj,
        &["file", "content", "start", "end", "replacement"],
        &format!("edits[{idx}]"),
    )?;
    let raw_file = entry
        .get("file")
        .and_then(Json::as_str)
        .ok_or_else(|| ToolError::InvalidParams(format!("edits[{idx}].file must be a string")))?;
    let file = ws.normalize_virtual_path(raw_file)?;

    let has_content = entry.get("content").is_some();
    let has_span_fields = entry.get("start").is_some()
        || entry.get("end").is_some()
        || entry.get("replacement").is_some();

    if has_content && has_span_fields {
        return Err(ToolError::InvalidParams(format!(
            "edits[{idx}] cannot combine `content` overlay with span fields"
        )));
    }

    if let Some(content_val) = entry.get("content") {
        let content = content_val.as_str().ok_or_else(|| {
            ToolError::InvalidParams(format!("edits[{idx}].content must be a string"))
        })?;
        return Ok(ParsedEdit::FullOverlay {
            file,
            content: content.to_string(),
        });
    }

    let start_u64 = entry.get("start").and_then(Json::as_u64).ok_or_else(|| {
        ToolError::InvalidParams(format!(
            "edits[{idx}] requires either `content` or non-negative integer `start`/`end` + `replacement`"
        ))
    })?;
    let end_u64 = entry.get("end").and_then(Json::as_u64).ok_or_else(|| {
        ToolError::InvalidParams(format!("edits[{idx}].end must be a non-negative integer"))
    })?;
    let replacement = entry
        .get("replacement")
        .and_then(Json::as_str)
        .ok_or_else(|| {
            ToolError::InvalidParams(format!("edits[{idx}].replacement must be a string"))
        })?;

    let start = usize::try_from(start_u64)
        .map_err(|_| ToolError::InvalidParams(format!("edits[{idx}].start overflows usize")))?;
    let end = usize::try_from(end_u64)
        .map_err(|_| ToolError::InvalidParams(format!("edits[{idx}].end overflows usize")))?;

    Ok(ParsedEdit::SpanEdit {
        file,
        start,
        end,
        replacement: replacement.to_string(),
    })
}

fn flush_span_edits(
    file_map: &mut BTreeMap<String, String>,
    pending: &mut BTreeMap<String, Vec<PatchEdit>>,
    only_file: Option<&str>,
) -> Result<(), ToolError> {
    let to_apply: Vec<(String, Vec<PatchEdit>)> = match only_file {
        Some(target) => match pending.remove(target) {
            Some(edits) => vec![(target.to_string(), edits)],
            None => Vec::new(),
        },
        None => std::mem::take(pending).into_iter().collect(),
    };

    for (file, patch_edits) in to_apply {
        let existing = file_map.get(&file).ok_or_else(|| {
            ToolError::InvalidParams(format!("span edit targets unknown file `{file}`"))
        })?;
        let patched = apply_edits(existing, &patch_edits).ok_or_else(|| {
            ToolError::InvalidParams(format!(
                "invalid, out-of-bounds, or overlapping span edits for `{file}`"
            ))
        })?;
        file_map.insert(file, patched);
    }
    Ok(())
}

fn handle_speculative_check(ws: &McpWorkspace, args: &Json) -> Result<Json, ToolError> {
    if let Some(obj) = args.as_obj() {
        reject_unknown_keys(obj, &["edits", "paths"], "speculative_check arguments")?;
    }
    let edits_arr = args
        .get("edits")
        .and_then(Json::as_array)
        .ok_or_else(|| ToolError::InvalidParams("missing array field `edits`".to_string()))?;

    let mut parsed_edits = Vec::with_capacity(edits_arr.len());
    for (idx, item) in edits_arr.iter().enumerate() {
        parsed_edits.push(parse_edit(ws, item, idx)?);
    }

    let paths_opt = optional_string_array(args, "paths")?;
    let base_files = ws.collect_from_optional_paths(paths_opt.as_deref())?;

    if paths_opt.is_some() && base_files.is_empty() {
        return Err(ToolError::InvalidParams(
            "no `.faro` files found in specified `paths`".to_string(),
        ));
    }

    let has_full_overlay = parsed_edits
        .iter()
        .any(|e| matches!(e, ParsedEdit::FullOverlay { .. }));
    if base_files.is_empty() && !has_full_overlay {
        return Err(ToolError::InvalidParams(
            "workspace contains no `.faro` files and no full-content overlay was provided"
                .to_string(),
        ));
    }

    let mut file_map: BTreeMap<String, String> = BTreeMap::new();
    for sf in base_files {
        file_map.insert(sf.name, sf.content);
    }

    let mut pending_spans: BTreeMap<String, Vec<PatchEdit>> = BTreeMap::new();
    for edit in parsed_edits {
        match edit {
            ParsedEdit::FullOverlay { file, content } => {
                // Flush any preceding span edits for this file before replacing it.
                flush_span_edits(&mut file_map, &mut pending_spans, Some(&file))?;
                file_map.insert(file, content);
            }
            ParsedEdit::SpanEdit {
                file,
                start,
                end,
                replacement,
            } => {
                pending_spans
                    .entry(file.clone())
                    .or_default()
                    .push(PatchEdit {
                        file,
                        start,
                        end,
                        replacement,
                    });
            }
        }
    }
    flush_span_edits(&mut file_map, &mut pending_spans, None)?;

    let virtual_files: Vec<SourceFile> = file_map
        .into_iter()
        .map(|(name, content)| SourceFile { name, content })
        .collect();

    let started = Instant::now();
    let result = check_workspace(&virtual_files);
    let elapsed_ms = started.elapsed().as_millis() as u64;
    let report = CheckReport {
        ok: result.diagnostics.is_empty(),
        elapsed_ms,
        diagnostics: result.diagnostics,
    };

    parse_json(&report.to_json())
        .map_err(|e| ToolError::ExecutionError(format!("failed to parse CheckReport JSON: {e}")))
}

fn fn_matches_symbol(f: &FnAudit, module_name: &str, symbol: &str) -> bool {
    if f.name == symbol {
        return true;
    }
    if let Some(owner) = f.owner.as_deref() {
        let owner_norm = owner.replace("::", ".");
        if format!("{owner}.{}", f.name) == symbol
            || format!("{owner_norm}.{}", f.name) == symbol
            || format!("{module_name}.{owner}.{}", f.name) == symbol
            || format!("{module_name}.{owner_norm}.{}", f.name) == symbol
        {
            return true;
        }
    }
    format!("{module_name}.{}", f.name) == symbol
}

fn property_result_to_json(r: &FnVerifyReport) -> Json {
    let p = &r.property;
    let ce_json = p.counterexample.as_ref().map_or(Json::Null, |ce| {
        Json::obj([
            (
                "args",
                Json::Array(ce.args.iter().cloned().map(Json::Str).collect()),
            ),
            ("trap_kind", Json::Str(ce.trap_kind.clone())),
            ("message", Json::Str(ce.message.clone())),
        ])
    });
    Json::obj([
        ("fn_name", Json::Str(p.fn_name.clone())),
        ("module", Json::Str(p.module.clone())),
        ("passed", Json::Bool(p.passed)),
        (
            "skipped_reason",
            p.skipped_reason
                .as_ref()
                .map_or(Json::Null, |s| Json::Str(s.clone())),
        ),
        ("cases_run", Json::Int(p.cases_run as i64)),
        ("passed_cases", Json::Int(p.passed_cases as i64)),
        ("fail_cases", Json::Int(p.fail_cases as i64)),
        ("discarded_inputs", Json::Int(p.discarded_inputs as i64)),
        ("counterexample", ce_json),
    ])
}

fn mutation_result_to_json(r: &FnVerifyReport) -> Option<Json> {
    let m = r.mutation.as_ref()?;
    let survivors: Vec<Json> = m
        .survivors
        .iter()
        .map(|s| {
            Json::obj([
                ("id", Json::Int(s.id as i64)),
                ("kind", Json::Str(s.kind.to_string())),
                ("block", Json::Int(s.block as i64)),
                ("description", Json::Str(s.description.clone())),
                ("killed", Json::Bool(s.killed)),
                (
                    "killed_by",
                    s.killed_by
                        .as_ref()
                        .map_or(Json::Null, |k| Json::Str(k.clone())),
                ),
            ])
        })
        .collect();
    Some(Json::obj([
        ("fn_name", Json::Str(r.fn_name.clone())),
        ("total_mutants", Json::Int(m.total_mutants as i64)),
        ("killed_mutants", Json::Int(m.killed_mutants as i64)),
        ("survived_mutants", Json::Int(m.survived_mutants as i64)),
        ("kill_rate_pct", Json::Int(i64::from(m.kill_rate_pct))),
        ("survivors", Json::Array(survivors)),
    ]))
}

fn tier3_result_to_json(r: &SmtFnReport) -> Json {
    let (status_str, detail) = match &r.status {
        SmtStatus::Proved => ("proved", Json::Null),
        SmtStatus::Counterexample(ce) => ("counterexample", Json::Str(ce.clone())),
        SmtStatus::Unknown(reason) => ("unknown", Json::Str(reason.clone())),
        SmtStatus::SolverUnavailable => (
            "solver_unavailable",
            Json::Str("z3 binary not found".to_string()),
        ),
    };
    Json::obj([
        ("fn_name", Json::Str(r.fn_name.clone())),
        ("module", Json::Str(r.module.clone())),
        ("status", Json::Str(status_str.to_string())),
        (
            "obligations_checked",
            Json::Int(r.obligations_checked as i64),
        ),
        ("elapsed_ms", Json::Int(r.elapsed_ms as i64)),
        ("detail", detail),
    ])
}

fn diagnostics_to_json(diags: &[faro_diag::Diagnostic]) -> Result<Json, ToolError> {
    let mut diags_json = String::from("[");
    for (idx, diag) in diags.iter().enumerate() {
        if idx > 0 {
            diags_json.push(',');
        }
        faro_diag::write_diagnostic(&mut diags_json, diag);
    }
    diags_json.push(']');
    parse_json(&diags_json)
        .map_err(|e| ToolError::ExecutionError(format!("failed to parse diagnostics JSON: {e}")))
}

fn handle_run_contracts(ws: &McpWorkspace, args: &Json) -> Result<Json, ToolError> {
    if let Some(obj) = args.as_obj() {
        reject_unknown_keys(obj, &["symbol", "paths"], "run_contracts arguments")?;
    }
    let raw_symbol = require_non_empty_str(args, "symbol")?;
    let symbol = raw_symbol.replace("::", ".");
    let symbol = symbol.as_str();
    let paths_opt = optional_string_array(args, "paths")?;
    let files = ws.collect_from_optional_paths(paths_opt.as_deref())?;
    if files.is_empty() {
        return Err(ToolError::InvalidParams(
            "no `.faro` files found to inspect contracts".to_string(),
        ));
    }

    let mut report = audit_workspace(&files);
    let has_matching_fn = report.modules.iter().any(|module| {
        module
            .pub_fns
            .iter()
            .any(|f| fn_matches_symbol(f, &module.module, symbol))
    });

    let (verify_results, verify_diagnostics) = if report.ok && has_matching_fn {
        let verify_report = verify_workspace(&files, Some(symbol), &VerifyConfig::default());
        let applied: Vec<_> = verify_report
            .results
            .iter()
            .filter_map(|r| {
                let (passed, kill_rate) = match r.status {
                    VerifyStatus::Passed => (true, r.mutation.as_ref().map(|m| m.kill_rate_pct)),
                    VerifyStatus::Failed => (false, None),
                    VerifyStatus::Skipped => return None,
                };
                let (audit_module, audit_owner) = match r.module.split_once("::") {
                    Some((file_mod, inline_mod)) => (
                        file_mod.to_string(),
                        r.owner
                            .clone()
                            .or_else(|| Some(inline_mod.replace("::", "."))),
                    ),
                    None => (r.module.clone(), r.owner.clone()),
                };
                Some((
                    audit_module,
                    r.fn_name.clone(),
                    audit_owner,
                    passed,
                    kill_rate,
                ))
            })
            .collect();
        report.apply_verification_results(&applied);
        (verify_report.results, verify_report.diagnostics)
    } else {
        (Vec::new(), Vec::new())
    };
    let tier3_results = if report.ok && has_matching_fn {
        verify_workspace_tier3(&files, Some(symbol), 5_000)
    } else {
        Vec::new()
    };

    let mut contracts = Vec::new();
    let mut invariants = Vec::new();
    let mut matched = false;
    let mut tier3_enabled = false;
    let mut tier2_passed: Option<bool> = None;
    let mut kill_rate_pct: Option<u8> = None;

    for module in &report.modules {
        for f in &module.pub_fns {
            if !fn_matches_symbol(f, &module.module, symbol) {
                continue;
            }
            matched = true;
            if f.verification.tier3_status != "not_enabled" {
                tier3_enabled = true;
            }
            match f.verification.tier2_passed {
                Some(false) => tier2_passed = Some(false),
                Some(true) if tier2_passed.is_none() => tier2_passed = Some(true),
                _ => {}
            }
            if let Some(pct) = f.verification.kill_rate_pct {
                kill_rate_pct = Some(kill_rate_pct.map_or(pct, |prev| prev.min(pct)));
            }
            if let Some(c) = &f.contract {
                contracts.push(Json::obj([
                    ("fn", Json::Str(f.name.clone())),
                    ("module", Json::Str(module.module.clone())),
                    (
                        "requires",
                        Json::Array(c.requires.iter().cloned().map(Json::Str).collect()),
                    ),
                    (
                        "ensures",
                        Json::Array(c.ensures.iter().cloned().map(Json::Str).collect()),
                    ),
                    (
                        "onfails",
                        Json::Array(c.onfails.iter().cloned().map(Json::Str).collect()),
                    ),
                    ("span", span_to_json(&c.span)),
                ]));
            }
        }

        for ty in &module.types {
            let ty_norm = ty.name.replace("::", ".");
            if ty.name != symbol && ty_norm != symbol {
                continue;
            }
            matched = true;
            if !ty.invariants.is_empty() {
                invariants.push(Json::obj([
                    ("type", Json::Str(ty.name.clone())),
                    ("module", Json::Str(module.module.clone())),
                    (
                        "clauses",
                        Json::Array(ty.invariants.iter().cloned().map(Json::Str).collect()),
                    ),
                    ("span", span_to_json(&ty.span)),
                ]));
            }
        }
    }

    let tier3_has_counterexample = tier3_results
        .iter()
        .any(|r| matches!(r.status, SmtStatus::Counterexample(_)));
    let overall_ok = report.ok && verify_diagnostics.is_empty() && !tier3_has_counterexample;
    let status = if !verify_diagnostics.is_empty() {
        "tier2_failed"
    } else if !matched {
        "not_found"
    } else if tier3_has_counterexample {
        "tier3_failed"
    } else if verify_results.is_empty() {
        "no_contracts"
    } else if verify_results
        .iter()
        .any(|r| r.status == VerifyStatus::Failed)
    {
        "tier2_failed"
    } else if verify_results
        .iter()
        .all(|r| r.status == VerifyStatus::Skipped)
    {
        "tier2_skipped"
    } else {
        "tier2_passed"
    };

    let tier3_status = if tier3_enabled {
        "enabled (@verify)"
    } else {
        "not_enabled"
    };
    let verification = Json::obj([
        ("tier2_passed", tier2_passed.map_or(Json::Null, Json::Bool)),
        (
            "kill_rate_pct",
            kill_rate_pct.map_or(Json::Null, |p| Json::Int(i64::from(p))),
        ),
        ("tier3_status", Json::Str(tier3_status.to_string())),
    ]);

    let property_json: Vec<Json> = verify_results.iter().map(property_result_to_json).collect();
    let mutation_json: Vec<Json> = verify_results
        .iter()
        .filter_map(mutation_result_to_json)
        .collect();
    let tier3_json: Vec<Json> = tier3_results.iter().map(tier3_result_to_json).collect();

    let mut entries = vec![
        ("found", Json::Bool(matched)),
        ("symbol", Json::Str(symbol.to_string())),
        ("status", Json::Str(status.to_string())),
        ("ok", Json::Bool(overall_ok)),
        ("contracts", Json::Array(contracts)),
        ("invariants", Json::Array(invariants)),
        ("verification", verification),
        ("property", Json::Array(property_json)),
        ("mutation", Json::Array(mutation_json)),
        ("tier3", Json::Array(tier3_json)),
    ];
    if !report.ok {
        if let Ok(parsed_audit) = parse_json(&report.to_json()) {
            if let Some(diags) = parsed_audit.get("diagnostics") {
                entries.push(("diagnostics", diags.clone()));
            }
        }
    } else if !verify_diagnostics.is_empty() {
        entries.push(("diagnostics", diagnostics_to_json(&verify_diagnostics)?));
    }

    Ok(Json::obj(entries))
}

fn span_to_json(span: &Span) -> Json {
    Json::obj([
        ("file", Json::Str(span.file.clone())),
        ("start", Json::Int(span.start as i64)),
        ("end", Json::Int(span.end as i64)),
    ])
}

// ---------------------------------------------------------------------------
// blast_radius implementation
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct DirectRef {
    file: String,
    start: usize,
    end: usize,
    enclosing_fn: Option<String>,
    kind: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct FnNodeId {
    scope: String,
    name: String,
}

impl FnNodeId {
    fn public(name: impl Into<String>) -> Self {
        Self {
            scope: String::new(),
            name: name.into(),
        }
    }

    fn private(scope: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            scope: scope.into(),
            name: name.into(),
        }
    }
}

#[derive(Debug, Clone)]
struct FnMetadata {
    file: String,
    owner: Option<String>,
    uses: BTreeSet<String>,
    clauses: Vec<String>,
    has_contract: bool,
}

#[derive(Debug, Clone)]
struct StructInvariantInfo {
    name: String,
    file: String,
    clauses: Vec<String>,
    references_symbol: bool,
}

#[derive(Clone, Default)]
struct LocalScopes {
    scopes: Vec<BTreeSet<String>>,
}

impl LocalScopes {
    fn from_fn_params(params: &[Param]) -> Self {
        let mut s = BTreeSet::new();
        for p in params {
            if let Param::Named { name, .. } = p {
                s.insert(name.clone());
            }
        }
        Self { scopes: vec![s] }
    }

    fn push(&mut self) {
        self.scopes.push(BTreeSet::new());
    }

    fn pop(&mut self) {
        self.scopes.pop();
    }

    fn insert(&mut self, name: &str) {
        if name != "_" && name != "None" {
            if let Some(top) = self.scopes.last_mut() {
                top.insert(name.to_string());
            }
        }
    }

    fn bind_pattern(&mut self, pat: &Pattern) {
        match &pat.kind {
            PatternKind::Ident(name) => self.insert(name),
            PatternKind::Tuple(elems) | PatternKind::Call { args: elems, .. } => {
                for p in elems {
                    self.bind_pattern(p);
                }
            }
            _ => {}
        }
    }

    fn contains(&self, name: &str) -> bool {
        self.scopes.iter().rev().any(|s| s.contains(name))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum CalleeRef {
    Node(FnNodeId),
    External(String),
}

impl CalleeRef {
    fn display_name(&self) -> &str {
        match self {
            CalleeRef::Node(n) => &n.name,
            CalleeRef::External(s) => s,
        }
    }
}

struct BlastWalker<'a> {
    target: &'a str,
    checked: &'a CheckedWorkspace,
    sources: HashMap<&'a str, &'a str>,
    fn_meta: HashMap<FnNodeId, FnMetadata>,
    direct_refs: Vec<DirectRef>,
    direct_caller_nodes: BTreeSet<FnNodeId>,
    direct_edges: BTreeSet<(FnNodeId, CalleeRef)>,
    reverse_edges: HashMap<FnNodeId, BTreeSet<FnNodeId>>,
    contract_ref_nodes: BTreeSet<FnNodeId>,
    struct_invariants: Vec<StructInvariantInfo>,
}

impl<'a> BlastWalker<'a> {
    fn new(target: &'a str, checked: &'a CheckedWorkspace) -> Self {
        let sources = checked
            .files
            .iter()
            .map(|sf| (sf.name.as_str(), sf.content.as_str()))
            .collect();
        Self {
            target,
            checked,
            sources,
            fn_meta: HashMap::new(),
            direct_refs: Vec::new(),
            direct_caller_nodes: BTreeSet::new(),
            direct_edges: BTreeSet::new(),
            reverse_edges: HashMap::new(),
            contract_ref_nodes: BTreeSet::new(),
            struct_invariants: Vec::new(),
        }
    }

    fn symbols(&self) -> Option<&SymbolTable> {
        self.checked.typed.as_ref().map(|t| &t.symbols)
    }

    fn run(mut self) -> Result<Json, ToolError> {
        // First pass: register all functions and their capabilities/contracts
        for (file_name, ast_file) in &self.checked.parsed {
            self.register_items(file_name, None, &ast_file.items);
        }

        // Second pass: walk AST items/bodies/contracts/invariants to collect references and call edges
        for (file_name, ast_file) in &self.checked.parsed {
            self.walk_items(file_name, None, &ast_file.items);
        }

        self.build_result()
    }

    fn register_items(&mut self, file_name: &str, mod_prefix: Option<&str>, items: &[Item]) {
        let cap_module_id = match mod_prefix {
            Some(prefix) => format!("{file_name}::{prefix}"),
            None => file_name.to_string(),
        };

        for item in items {
            match &item.kind {
                ItemKind::Fn(f) => {
                    let fn_key = qualified_name(mod_prefix, &f.sig.name);
                    let is_test = item.attrs.iter().any(|a| a.name == "test");
                    let node = if item.is_pub {
                        FnNodeId::public(fn_key.clone())
                    } else {
                        FnNodeId::private(cap_module_id.clone(), fn_key.clone())
                    };
                    let uses = self.resolve_fn_uses(
                        &cap_module_id,
                        &f.sig.name,
                        &f.sig.uses,
                        &[],
                        item.is_pub,
                        is_test,
                        f.sig.has_uses_clause,
                    );
                    let clauses = self.extract_contract_clauses(f.contract.as_ref());
                    self.register_fn_node(
                        node,
                        FnMetadata {
                            file: file_name.to_string(),
                            owner: mod_prefix.map(str::to_string),
                            uses,
                            has_contract: f.contract.is_some(),
                            clauses,
                        },
                    );
                }
                ItemKind::Impl(imp) => {
                    let recv_name = impl_receiver_name(imp);
                    let impl_uses: Vec<String> =
                        imp.uses.iter().map(|p| p.segments.join(".")).collect();
                    let is_trait_impl = imp.for_type.is_some();

                    for m in &imp.methods {
                        let raw_key = format!("{recv_name}.{}", m.func.sig.name);
                        let fn_key = qualified_name(mod_prefix, &raw_key);
                        let is_pub = m.is_pub || is_trait_impl;
                        let node = if is_pub {
                            FnNodeId::public(fn_key.clone())
                        } else {
                            FnNodeId::private(cap_module_id.clone(), fn_key.clone())
                        };
                        let uses = self.resolve_fn_uses(
                            &cap_module_id,
                            &raw_key,
                            &m.func.sig.uses,
                            &impl_uses,
                            is_pub,
                            false,
                            m.func.sig.has_uses_clause,
                        );
                        let clauses = self.extract_contract_clauses(m.func.contract.as_ref());
                        self.register_fn_node(
                            node,
                            FnMetadata {
                                file: file_name.to_string(),
                                owner: Some(recv_name.clone()),
                                uses,
                                has_contract: m.func.contract.is_some(),
                                clauses,
                            },
                        );
                    }
                }
                ItemKind::Mod(m) => {
                    if let Some(sub_items) = &m.items {
                        let next_prefix = qualified_name(mod_prefix, &m.name);
                        self.register_items(file_name, Some(&next_prefix), sub_items);
                    }
                }
                _ => {}
            }
        }
    }

    fn register_fn_node(&mut self, node: FnNodeId, meta: FnMetadata) {
        self.fn_meta.insert(node, meta);
    }

    #[allow(clippy::too_many_arguments)]
    fn resolve_fn_uses(
        &self,
        cap_module_id: &str,
        cap_fn_key: &str,
        sig_uses: &[TypePath],
        impl_uses: &[String],
        is_pub: bool,
        is_test: bool,
        has_uses_clause: bool,
    ) -> BTreeSet<String> {
        let mut uses = BTreeSet::new();
        if let Some(cap_analysis) = &self.checked.cap_analysis {
            if !is_pub {
                if let Some(inferred) = cap_analysis
                    .inferred_private_uses
                    .get(&(cap_module_id.to_string(), cap_fn_key.to_string()))
                {
                    return inferred.clone();
                }
            }
            if is_test && !has_uses_clause {
                if let Some(avail) = cap_analysis
                    .fn_available_caps
                    .get(&(cap_module_id.to_string(), cap_fn_key.to_string()))
                {
                    return avail.clone();
                }
            }
        }

        let mut raw_names: Vec<String> = sig_uses.iter().map(|p| p.segments.join(".")).collect();
        raw_names.extend(impl_uses.iter().cloned());
        if let Some(symbols) = self.symbols() {
            uses = expand_cap_names(symbols, &raw_names);
        } else {
            uses.extend(raw_names);
        }
        uses
    }

    fn extract_contract_clauses(
        &self,
        contract: Option<&faro_syntax::ast::Contract>,
    ) -> Vec<String> {
        let Some(c) = contract else {
            return Vec::new();
        };
        c.clauses
            .iter()
            .map(|clause| match clause {
                ContractClause::Require(expr, _) => {
                    format!("require {}", expr_snippet(&self.sources, expr))
                }
                ContractClause::Ensure(expr, _) => {
                    format!("ensure {}", expr_snippet(&self.sources, expr))
                }
                ContractClause::Onfail(expr, _) => {
                    format!("onfail {}", expr_snippet(&self.sources, expr))
                }
            })
            .collect()
    }

    fn walk_items(&mut self, file_name: &str, mod_prefix: Option<&str>, items: &[Item]) {
        let cap_module_id = match mod_prefix {
            Some(prefix) => format!("{file_name}::{prefix}"),
            None => file_name.to_string(),
        };

        for item in items {
            match &item.kind {
                ItemKind::Fn(f) => {
                    let fn_key = qualified_name(mod_prefix, &f.sig.name);
                    let node = if item.is_pub {
                        FnNodeId::public(fn_key)
                    } else {
                        FnNodeId::private(cap_module_id.clone(), fn_key)
                    };
                    self.walk_fn_decl(file_name, mod_prefix, None, &node, f);
                }
                ItemKind::Impl(imp) => {
                    let recv_name = impl_receiver_name(imp);
                    let is_trait_impl = imp.for_type.is_some();
                    self.walk_generics(file_name, None, &imp.generics);
                    self.walk_type_expr(
                        file_name,
                        None,
                        &imp.target_or_trait,
                        "impl_target",
                        &LocalScopes::default(),
                    );
                    if let Some(for_ty) = &imp.for_type {
                        self.walk_type_expr(
                            file_name,
                            None,
                            for_ty,
                            "impl_target",
                            &LocalScopes::default(),
                        );
                    }
                    for cap_path in &imp.uses {
                        self.check_cap_path(None, cap_path, "uses_clause");
                    }
                    for m in &imp.methods {
                        let raw_key = format!("{recv_name}.{}", m.func.sig.name);
                        let fn_key = qualified_name(mod_prefix, &raw_key);
                        let is_pub = m.is_pub || is_trait_impl;
                        let node = if is_pub {
                            FnNodeId::public(fn_key)
                        } else {
                            FnNodeId::private(cap_module_id.clone(), fn_key)
                        };
                        self.walk_fn_decl(
                            file_name,
                            mod_prefix,
                            Some(recv_name.as_str()),
                            &node,
                            &m.func,
                        );
                    }
                }
                ItemKind::Struct(s) => {
                    self.walk_struct_decl(file_name, mod_prefix, s);
                }
                ItemKind::Enum(e) => {
                    self.walk_generics(file_name, None, &e.generics);
                    for v in &e.variants {
                        for ty in &v.payload {
                            self.walk_type_expr(
                                file_name,
                                None,
                                ty,
                                "type_ref",
                                &LocalScopes::default(),
                            );
                        }
                    }
                }
                ItemKind::Trait(t) => {
                    self.walk_generics(file_name, None, &t.generics);
                    for sig in &t.methods {
                        self.walk_fn_sig(file_name, None, sig);
                    }
                }
                ItemKind::Cap(c) => match &c.body {
                    CapBody::Ops(sigs) => {
                        for sig in sigs {
                            self.walk_fn_sig(file_name, None, sig);
                        }
                    }
                    CapBody::Alias(paths) => {
                        for p in paths {
                            self.check_cap_path(None, p, "cap_alias");
                        }
                    }
                },
                ItemKind::TypeAlias(ta) => {
                    self.walk_generics(file_name, None, &ta.generics);
                    self.walk_type_expr(
                        file_name,
                        None,
                        &ta.ty,
                        "type_ref",
                        &LocalScopes::default(),
                    );
                }
                ItemKind::Const(c) => {
                    self.walk_type_expr(
                        file_name,
                        None,
                        &c.ty,
                        "type_ref",
                        &LocalScopes::default(),
                    );
                    self.walk_expr(
                        file_name,
                        mod_prefix,
                        None,
                        None,
                        &c.value,
                        &LocalScopes::default(),
                        false,
                    );
                }
                ItemKind::Static(s) => {
                    self.walk_type_expr(
                        file_name,
                        None,
                        &s.ty,
                        "type_ref",
                        &LocalScopes::default(),
                    );
                    self.walk_expr(
                        file_name,
                        mod_prefix,
                        None,
                        None,
                        &s.value,
                        &LocalScopes::default(),
                        false,
                    );
                }
                ItemKind::Extern(ext) => {
                    for sig in &ext.sigs {
                        self.walk_fn_sig(file_name, None, sig);
                    }
                }
                ItemKind::Use(u) => {
                    self.check_use_decl(u);
                }
                ItemKind::Mod(m) => {
                    if let Some(sub_items) = &m.items {
                        let next_prefix = qualified_name(mod_prefix, &m.name);
                        self.walk_items(file_name, Some(&next_prefix), sub_items);
                    }
                }
                ItemKind::Comptime(block) => {
                    let mut locals = LocalScopes::default();
                    self.walk_block(file_name, mod_prefix, None, None, block, &mut locals, false);
                }
            }
        }
    }

    fn walk_struct_decl(&mut self, file_name: &str, mod_prefix: Option<&str>, s: &StructDecl) {
        self.walk_generics(file_name, None, &s.generics);
        let struct_name = qualified_name(mod_prefix, &s.name);
        let mut field_scopes = LocalScopes::default();
        let mut clauses = Vec::new();

        for member in &s.members {
            match member {
                StructMember::Field(f) => {
                    field_scopes.insert(&f.name);
                    self.walk_type_expr(
                        file_name,
                        None,
                        &f.ty,
                        "field_type_ref",
                        &LocalScopes::default(),
                    );
                }
                StructMember::Invariant(expr, _) => {
                    clauses.push(format!("invariant {}", expr_snippet(&self.sources, expr)));
                }
            }
        }

        let refs_before = self.direct_refs.len();
        for member in &s.members {
            if let StructMember::Invariant(expr, _) = member {
                self.walk_expr(
                    file_name,
                    mod_prefix,
                    None,
                    None,
                    expr,
                    &field_scopes,
                    false,
                );
            }
        }
        let inv_refs_symbol = self.direct_refs.len() > refs_before;

        if !clauses.is_empty() {
            self.struct_invariants.push(StructInvariantInfo {
                name: struct_name.clone(),
                file: file_name.to_string(),
                clauses,
                references_symbol: struct_name == self.target || inv_refs_symbol,
            });
        }
    }

    fn walk_fn_decl(
        &mut self,
        file_name: &str,
        mod_prefix: Option<&str>,
        owner: Option<&str>,
        node: &FnNodeId,
        f: &FnDecl,
    ) {
        self.walk_fn_sig(file_name, Some(node), &f.sig);
        let mut locals = LocalScopes::from_fn_params(&f.sig.params);

        if let Some(contract) = &f.contract {
            let refs_before = self.direct_refs.len();
            locals.push();
            locals.insert("result");
            locals.insert("err");
            for clause in &contract.clauses {
                let expr = match clause {
                    ContractClause::Require(e, _)
                    | ContractClause::Ensure(e, _)
                    | ContractClause::Onfail(e, _) => e,
                };
                self.walk_expr(
                    file_name,
                    mod_prefix,
                    owner,
                    Some(node),
                    expr,
                    &locals,
                    true,
                );
            }
            locals.pop();
            if self.direct_refs.len() > refs_before {
                self.contract_ref_nodes.insert(node.clone());
            }
        }

        self.walk_block(
            file_name,
            mod_prefix,
            owner,
            Some(node),
            &f.body,
            &mut locals,
            false,
        );
    }

    fn walk_fn_sig(&mut self, file_name: &str, enclosing: Option<&FnNodeId>, sig: &FnSig) {
        self.walk_generics(file_name, enclosing, &sig.generics);
        let locals = LocalScopes::default();
        for p in &sig.params {
            if let Param::Named { ty, .. } = p {
                self.walk_type_expr(file_name, enclosing, ty, "type_ref", &locals);
            }
        }
        if let Some(ret) = &sig.ret {
            self.walk_type_expr(file_name, enclosing, &ret.ty, "type_ref", &locals);
            for err in &ret.errors {
                if path_matches_symbol(err, self.target) {
                    self.record_ref(&err.span, enclosing, "error_type_ref");
                }
            }
        }
        for cap in &sig.uses {
            self.check_cap_path(enclosing, cap, "uses_clause");
        }
    }

    fn walk_generics(
        &mut self,
        file_name: &str,
        enclosing: Option<&FnNodeId>,
        generics: &[GenericParam],
    ) {
        let locals = LocalScopes::default();
        for g in generics {
            if let GenericParam::Type { bounds, .. } = g {
                for b in bounds {
                    if path_matches_symbol(&b.path, self.target) {
                        self.record_ref(&b.path.span, enclosing, "type_ref");
                    }
                    for arg in &b.args {
                        self.walk_type_expr(file_name, enclosing, arg, "type_ref", &locals);
                    }
                }
            }
        }
    }

    fn walk_type_expr(
        &mut self,
        file_name: &str,
        enclosing: Option<&FnNodeId>,
        ty: &TypeExpr,
        kind: &str,
        locals: &LocalScopes,
    ) {
        match ty {
            TypeExpr::Named { path, args, .. } => {
                if path_matches_symbol(path, self.target) {
                    self.record_ref(&path.span, enclosing, kind);
                }
                for a in args {
                    self.walk_type_expr(file_name, enclosing, a, "type_ref", locals);
                }
            }
            TypeExpr::Static { inner, .. } => {
                self.walk_type_expr(file_name, enclosing, inner, kind, locals);
            }
            TypeExpr::Tuple { elems, .. } => {
                for e in elems {
                    self.walk_type_expr(file_name, enclosing, e, kind, locals);
                }
            }
            TypeExpr::Array { elem, len, .. } => {
                self.walk_type_expr(file_name, enclosing, elem, kind, locals);
                self.walk_expr(file_name, None, None, enclosing, len, locals, false);
            }
            TypeExpr::Fn {
                params, ret, uses, ..
            } => {
                for p in params {
                    self.walk_type_expr(file_name, enclosing, &p.ty, "type_ref", locals);
                }
                if let Some(r) = ret {
                    self.walk_type_expr(file_name, enclosing, &r.ty, "type_ref", locals);
                    for err in &r.errors {
                        if path_matches_symbol(err, self.target) {
                            self.record_ref(&err.span, enclosing, "error_type_ref");
                        }
                    }
                }
                for cap in uses {
                    self.check_cap_path(enclosing, cap, "uses_clause");
                }
            }
            TypeExpr::Error(_) => {}
        }
    }

    fn check_cap_path(&mut self, enclosing: Option<&FnNodeId>, path: &TypePath, kind: &str) {
        let cap_name = path.segments.join(".");
        let matches_direct = cap_name == self.target;
        let matches_alias = self.symbols().is_some_and(|syms| {
            let expanded = expand_cap_names(syms, std::slice::from_ref(&cap_name));
            expanded.contains(self.target)
        });
        if matches_direct || matches_alias {
            self.record_ref(&path.span, enclosing, kind);
        }
    }

    fn check_use_decl(&mut self, u: &UseDecl) {
        let prefix = u.tree.prefix.join(".");
        match &u.tree.group {
            None => {
                if prefix == self.target {
                    self.record_ref(&u.span, None, "use_ref");
                }
            }
            Some(items) => {
                for item in items {
                    let full = if prefix.is_empty() {
                        item.clone()
                    } else {
                        format!("{prefix}.{item}")
                    };
                    if full == self.target || item == self.target {
                        self.record_ref(&u.span, None, "use_ref");
                        break;
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn walk_block(
        &mut self,
        file_name: &str,
        mod_prefix: Option<&str>,
        owner: Option<&str>,
        enclosing: Option<&FnNodeId>,
        block: &Block,
        locals: &mut LocalScopes,
        in_contract: bool,
    ) {
        locals.push();
        for stmt in &block.stmts {
            self.walk_stmt(
                file_name,
                mod_prefix,
                owner,
                enclosing,
                stmt,
                locals,
                in_contract,
            );
        }
        locals.pop();
    }

    #[allow(clippy::too_many_arguments)]
    fn walk_stmt(
        &mut self,
        file_name: &str,
        mod_prefix: Option<&str>,
        owner: Option<&str>,
        enclosing: Option<&FnNodeId>,
        stmt: &Stmt,
        locals: &mut LocalScopes,
        in_contract: bool,
    ) {
        match &stmt.kind {
            StmtKind::Let {
                pattern, ty, value, ..
            } => {
                if let Some(ty_expr) = ty {
                    self.walk_type_expr(file_name, enclosing, ty_expr, "type_ref", locals);
                }
                self.walk_expr(
                    file_name,
                    mod_prefix,
                    owner,
                    enclosing,
                    value,
                    locals,
                    in_contract,
                );
                self.walk_pattern(enclosing, pattern);
                locals.bind_pattern(pattern);
            }
            StmtKind::Return(Some(e)) | StmtKind::Fail(e) | StmtKind::Expr(e) => {
                self.walk_expr(
                    file_name,
                    mod_prefix,
                    owner,
                    enclosing,
                    e,
                    locals,
                    in_contract,
                );
            }
            StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
            StmtKind::While {
                cond,
                clauses,
                body,
            } => {
                self.walk_expr(
                    file_name,
                    mod_prefix,
                    owner,
                    enclosing,
                    cond,
                    locals,
                    in_contract,
                );
                for clause in clauses {
                    let e = match clause {
                        LoopClause::Invariant(e, _) | LoopClause::Decreases(e, _) => e,
                    };
                    self.walk_expr(
                        file_name,
                        mod_prefix,
                        owner,
                        enclosing,
                        e,
                        locals,
                        in_contract,
                    );
                }
                self.walk_block(
                    file_name,
                    mod_prefix,
                    owner,
                    enclosing,
                    body,
                    locals,
                    in_contract,
                );
            }
            StmtKind::For {
                pattern,
                iter,
                body,
                ..
            } => {
                self.walk_expr(
                    file_name,
                    mod_prefix,
                    owner,
                    enclosing,
                    iter,
                    locals,
                    in_contract,
                );
                locals.push();
                self.walk_pattern(enclosing, pattern);
                locals.bind_pattern(pattern);
                self.walk_block(
                    file_name,
                    mod_prefix,
                    owner,
                    enclosing,
                    body,
                    locals,
                    in_contract,
                );
                locals.pop();
            }
            StmtKind::With { bindings, body } => {
                for b in bindings {
                    if b.cap_name == self.target {
                        self.record_ref(&b.span, enclosing, "with_binding");
                    }
                    self.walk_expr(
                        file_name,
                        mod_prefix,
                        owner,
                        enclosing,
                        &b.value,
                        locals,
                        in_contract,
                    );
                }
                self.walk_block(
                    file_name,
                    mod_prefix,
                    owner,
                    enclosing,
                    body,
                    locals,
                    in_contract,
                );
            }
            StmtKind::Assign { target, value } => {
                self.walk_expr(
                    file_name,
                    mod_prefix,
                    owner,
                    enclosing,
                    target,
                    locals,
                    in_contract,
                );
                self.walk_expr(
                    file_name,
                    mod_prefix,
                    owner,
                    enclosing,
                    value,
                    locals,
                    in_contract,
                );
            }
        }
    }

    fn walk_pattern(&mut self, enclosing: Option<&FnNodeId>, pat: &Pattern) {
        match &pat.kind {
            PatternKind::Path(segs) => {
                let full = segs.join(".");
                if full == self.target || segs.first().is_some_and(|s| s == self.target) {
                    self.record_ref(&pat.span, enclosing, "pattern_ref");
                }
            }
            PatternKind::Call { path, args } => {
                let full = path.join(".");
                if full == self.target || path.first().is_some_and(|s| s == self.target) {
                    self.record_ref(&pat.span, enclosing, "pattern_ref");
                }
                for a in args {
                    self.walk_pattern(enclosing, a);
                }
            }
            PatternKind::Tuple(elems) => {
                for p in elems {
                    self.walk_pattern(enclosing, p);
                }
            }
            PatternKind::Ident(_)
            | PatternKind::Int(_)
            | PatternKind::Float(_)
            | PatternKind::Str(_)
            | PatternKind::Char(_)
            | PatternKind::Bool(_)
            | PatternKind::Error => {}
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn walk_expr(
        &mut self,
        file_name: &str,
        mod_prefix: Option<&str>,
        owner: Option<&str>,
        enclosing: Option<&FnNodeId>,
        expr: &Expr,
        locals: &LocalScopes,
        in_contract: bool,
    ) {
        match &expr.kind {
            ExprKind::Ident(name) => {
                if !locals.contains(name) {
                    let qualified_local = mod_prefix.map(|p| format!("{p}.{name}"));
                    if name == self.target || qualified_local.as_deref() == Some(self.target) {
                        self.record_ref(&expr.span, enclosing, "ident");
                    }
                }
            }
            ExprKind::Field { base, field } => {
                let base_unwrapped = unwrap_parens(base);
                if let ExprKind::Ident(head) = &base_unwrapped.kind {
                    if !locals.contains(head)
                        && self
                            .expr_head_ty(file_name, owner, base_unwrapped)
                            .is_none()
                    {
                        let full = format!("{head}.{field}");
                        if full == self.target || head == self.target {
                            let kind = if self.is_cap_name(head) {
                                "cap_op"
                            } else {
                                "variant_ref"
                            };
                            self.record_ref(&expr.span, enclosing, kind);
                            return;
                        }
                    }
                }
                self.walk_expr(
                    file_name,
                    mod_prefix,
                    owner,
                    enclosing,
                    base,
                    locals,
                    in_contract,
                );
            }
            ExprKind::Call { callee, args } => {
                for arg in args {
                    self.walk_expr(
                        file_name,
                        mod_prefix,
                        owner,
                        enclosing,
                        &arg.value,
                        locals,
                        in_contract,
                    );
                }
                self.handle_call_expr(
                    file_name,
                    mod_prefix,
                    owner,
                    enclosing,
                    expr,
                    callee,
                    locals,
                    in_contract,
                );
            }
            ExprKind::Tuple(elems) | ExprKind::Array(elems) => {
                for e in elems {
                    self.walk_expr(
                        file_name,
                        mod_prefix,
                        owner,
                        enclosing,
                        e,
                        locals,
                        in_contract,
                    );
                }
            }
            ExprKind::ArrayRepeat { elem, count } => {
                self.walk_expr(
                    file_name,
                    mod_prefix,
                    owner,
                    enclosing,
                    elem,
                    locals,
                    in_contract,
                );
                self.walk_expr(
                    file_name,
                    mod_prefix,
                    owner,
                    enclosing,
                    count,
                    locals,
                    in_contract,
                );
            }
            ExprKind::Unary { expr: inner, .. } | ExprKind::Await(inner) | ExprKind::Try(inner) => {
                self.walk_expr(
                    file_name,
                    mod_prefix,
                    owner,
                    enclosing,
                    inner,
                    locals,
                    in_contract,
                );
            }
            ExprKind::Binary { lhs, rhs, .. } => {
                self.walk_expr(
                    file_name,
                    mod_prefix,
                    owner,
                    enclosing,
                    lhs,
                    locals,
                    in_contract,
                );
                self.walk_expr(
                    file_name,
                    mod_prefix,
                    owner,
                    enclosing,
                    rhs,
                    locals,
                    in_contract,
                );
            }
            ExprKind::Index { base, index } => {
                self.walk_expr(
                    file_name,
                    mod_prefix,
                    owner,
                    enclosing,
                    base,
                    locals,
                    in_contract,
                );
                self.walk_expr(
                    file_name,
                    mod_prefix,
                    owner,
                    enclosing,
                    index,
                    locals,
                    in_contract,
                );
            }
            ExprKind::Closure { params, body } => {
                let mut child = locals.clone();
                child.push();
                for p in params {
                    child.insert(&p.name);
                }
                self.walk_expr(
                    file_name,
                    mod_prefix,
                    owner,
                    enclosing,
                    body,
                    &child,
                    in_contract,
                );
            }
            ExprKind::If {
                cond,
                then_block,
                else_branch,
            } => {
                self.walk_expr(
                    file_name,
                    mod_prefix,
                    owner,
                    enclosing,
                    cond,
                    locals,
                    in_contract,
                );
                let mut then_locals = locals.clone();
                self.walk_block(
                    file_name,
                    mod_prefix,
                    owner,
                    enclosing,
                    then_block,
                    &mut then_locals,
                    in_contract,
                );
                if let Some(eb) = else_branch {
                    self.walk_expr(
                        file_name,
                        mod_prefix,
                        owner,
                        enclosing,
                        eb,
                        locals,
                        in_contract,
                    );
                }
            }
            ExprKind::Match { scrutinee, arms } => {
                self.walk_expr(
                    file_name,
                    mod_prefix,
                    owner,
                    enclosing,
                    scrutinee,
                    locals,
                    in_contract,
                );
                for arm in arms {
                    let mut arm_locals = locals.clone();
                    arm_locals.push();
                    self.walk_pattern(enclosing, &arm.pattern);
                    arm_locals.bind_pattern(&arm.pattern);
                    match &arm.body {
                        ArmBody::Expr(e) | ArmBody::Fail(e) | ArmBody::Return(Some(e)) => {
                            self.walk_expr(
                                file_name,
                                mod_prefix,
                                owner,
                                enclosing,
                                e,
                                &arm_locals,
                                in_contract,
                            );
                        }
                        ArmBody::Return(None) | ArmBody::Break | ArmBody::Continue => {}
                    }
                }
            }
            ExprKind::Unsafe(block) | ExprKind::Comptime(block) | ExprKind::Block(block) => {
                let mut block_locals = locals.clone();
                self.walk_block(
                    file_name,
                    mod_prefix,
                    owner,
                    enclosing,
                    block,
                    &mut block_locals,
                    in_contract,
                );
            }
            ExprKind::SelfRef
            | ExprKind::Int(_)
            | ExprKind::Float(_)
            | ExprKind::Str(_)
            | ExprKind::Char(_)
            | ExprKind::Bool(_)
            | ExprKind::Error => {}
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_call_expr(
        &mut self,
        file_name: &str,
        mod_prefix: Option<&str>,
        owner: Option<&str>,
        enclosing: Option<&FnNodeId>,
        call_expr: &Expr,
        callee: &Expr,
        locals: &LocalScopes,
        in_contract: bool,
    ) {
        let callee_unwrapped = unwrap_parens(callee);
        match &callee_unwrapped.kind {
            ExprKind::Ident(name) => {
                if locals.contains(name) {
                    return;
                }
                let is_struct_ctor = self.is_struct_name(name);
                let resolved_node = self.resolve_ident_callee(file_name, mod_prefix, name);
                let display_callee = resolved_node
                    .as_ref()
                    .map(|n| n.name.clone())
                    .unwrap_or_else(|| name.clone());

                if !is_struct_ctor {
                    if let Some(caller) = enclosing {
                        if let Some(callee_node) = &resolved_node {
                            self.record_call_edge(caller, callee_node);
                        }
                    }
                }

                let matches = display_callee == self.target || name == self.target;
                if matches {
                    let kind = if is_struct_ctor { "construct" } else { "call" };
                    self.record_ref(&call_expr.span, enclosing, kind);
                    if let Some(caller) = enclosing {
                        let target_ref = resolved_node
                            .filter(|_| !is_struct_ctor)
                            .map(CalleeRef::Node)
                            .unwrap_or_else(|| CalleeRef::External(display_callee));
                        self.direct_edges.insert((caller.clone(), target_ref));
                    }
                }
            }
            ExprKind::Field { base, field } => {
                let base_unwrapped = unwrap_parens(base);
                let receiver_ty = self.expr_head_ty(file_name, owner, base_unwrapped);

                if receiver_ty.is_none() {
                    if let ExprKind::Ident(head) = &base_unwrapped.kind {
                        if !locals.contains(head) {
                            let full_callee = format!("{head}.{field}");
                            let resolved_node =
                                self.resolve_qualified_callee(file_name, mod_prefix, head, field);
                            if let Some(caller) = enclosing {
                                if let Some(callee_node) = &resolved_node {
                                    self.record_call_edge(caller, callee_node);
                                }
                            }
                            let resolved_matches = resolved_node
                                .as_ref()
                                .is_some_and(|n| n.name == self.target);
                            if resolved_matches || full_callee == self.target || head == self.target
                            {
                                let kind = if self.is_cap_name(head) {
                                    "cap_op"
                                } else if self.is_enum_name(head) {
                                    "variant_ref"
                                } else {
                                    "call"
                                };
                                self.record_ref(&call_expr.span, enclosing, kind);
                                if let Some(caller) = enclosing {
                                    let target_ref = resolved_node
                                        .map(CalleeRef::Node)
                                        .unwrap_or_else(|| CalleeRef::External(full_callee));
                                    self.direct_edges.insert((caller.clone(), target_ref));
                                }
                            }
                            return;
                        }
                    }
                }

                // Instance method call (e.g., `acc.debit(10)` or `get_acc().debit(10)`):
                self.walk_expr(
                    file_name,
                    mod_prefix,
                    owner,
                    enclosing,
                    base,
                    locals,
                    in_contract,
                );

                if let Some(recv_head) = receiver_ty {
                    let full_callee = format!("{recv_head}.{field}");
                    let resolved_node =
                        self.resolve_qualified_callee(file_name, mod_prefix, &recv_head, field);
                    if let Some(caller) = enclosing {
                        if let Some(callee_node) = &resolved_node {
                            self.record_call_edge(caller, callee_node);
                        }
                    }
                    let resolved_matches = resolved_node
                        .as_ref()
                        .is_some_and(|n| n.name == self.target);
                    if resolved_matches || full_callee == self.target || recv_head == self.target {
                        self.record_ref(&call_expr.span, enclosing, "call");
                        if let Some(caller) = enclosing {
                            let target_ref = resolved_node
                                .map(CalleeRef::Node)
                                .unwrap_or_else(|| CalleeRef::External(full_callee));
                            self.direct_edges.insert((caller.clone(), target_ref));
                        }
                    }
                }
            }
            _ => {
                self.walk_expr(
                    file_name,
                    mod_prefix,
                    owner,
                    enclosing,
                    callee,
                    locals,
                    in_contract,
                );
            }
        }
    }

    fn resolve_ident_callee(
        &self,
        file_name: &str,
        mod_prefix: Option<&str>,
        name: &str,
    ) -> Option<FnNodeId> {
        let cap_module_id = match mod_prefix {
            Some(p) => format!("{file_name}::{p}"),
            None => file_name.to_string(),
        };
        if let Some(prefix) = mod_prefix {
            let mod_qualified = format!("{prefix}.{name}");
            let priv_node = FnNodeId::private(cap_module_id.clone(), mod_qualified.clone());
            if self.fn_meta.contains_key(&priv_node) {
                return Some(priv_node);
            }
            let pub_node = FnNodeId::public(mod_qualified);
            if self.fn_meta.contains_key(&pub_node) {
                return Some(pub_node);
            }
        }
        let priv_file_node = FnNodeId::private(file_name.to_string(), name.to_string());
        if self.fn_meta.contains_key(&priv_file_node) {
            return Some(priv_file_node);
        }
        let pub_node = FnNodeId::public(name.to_string());
        if self.fn_meta.contains_key(&pub_node) {
            return Some(pub_node);
        }
        None
    }

    fn resolve_qualified_callee(
        &self,
        file_name: &str,
        mod_prefix: Option<&str>,
        head: &str,
        member: &str,
    ) -> Option<FnNodeId> {
        let cap_module_id = match mod_prefix {
            Some(p) => format!("{file_name}::{p}"),
            None => file_name.to_string(),
        };
        let full = format!("{head}.{member}");

        if let Some(prefix) = mod_prefix {
            let nested_full = format!("{prefix}.{full}");
            let nested_priv =
                FnNodeId::private(format!("{cap_module_id}::{head}"), nested_full.clone());
            if self.fn_meta.contains_key(&nested_priv) {
                return Some(nested_priv);
            }
            let nested_pub = FnNodeId::public(nested_full);
            if self.fn_meta.contains_key(&nested_pub) {
                return Some(nested_pub);
            }
        }

        // Private `impl` method in the current module scope
        let priv_same_scope = FnNodeId::private(cap_module_id.clone(), full.clone());
        if self.fn_meta.contains_key(&priv_same_scope) {
            return Some(priv_same_scope);
        }

        // Private `mod` function in `<cap_module_id>::<head>` or `<file_name>::<head>`
        let priv_nested_mod = FnNodeId::private(format!("{cap_module_id}::{head}"), full.clone());
        if self.fn_meta.contains_key(&priv_nested_mod) {
            return Some(priv_nested_mod);
        }
        let priv_file_mod = FnNodeId::private(format!("{file_name}::{head}"), full.clone());
        if self.fn_meta.contains_key(&priv_file_mod) {
            return Some(priv_file_mod);
        }

        let pub_node = FnNodeId::public(full);
        if self.fn_meta.contains_key(&pub_node) {
            return Some(pub_node);
        }
        None
    }

    fn record_call_edge(&mut self, caller: &FnNodeId, callee: &FnNodeId) {
        self.reverse_edges
            .entry(callee.clone())
            .or_default()
            .insert(caller.clone());
    }

    fn record_ref(&mut self, span: &Span, enclosing: Option<&FnNodeId>, kind: &str) {
        self.direct_refs.push(DirectRef {
            file: span.file.clone(),
            start: span.start,
            end: span.end,
            enclosing_fn: enclosing.map(|n| n.name.clone()),
            kind: kind.to_string(),
        });
        if let Some(caller) = enclosing {
            self.direct_caller_nodes.insert(caller.clone());
        }
    }

    fn expr_head_ty(&self, file_name: &str, owner: Option<&str>, expr: &Expr) -> Option<String> {
        if matches!(expr.kind, ExprKind::SelfRef) {
            if let Some(own) = owner {
                return Some(own.to_string());
            }
        }
        let typed = self.checked.typed.as_ref()?;
        let ty = typed
            .expr_types
            .get(&(file_name.to_string(), expr.span.start, expr.span.end))?;
        let unwrapped = match ty {
            Ty::Named { name, args } if matches!(name.as_str(), "Ref" | "MutRef") => {
                args.first().unwrap_or(ty)
            }
            other => other,
        };
        match unwrapped {
            Ty::Prim(PrimTy::StaticStr) | Ty::StrLit => Some("str".to_string()),
            Ty::IntVar => Some("i64".to_string()),
            Ty::FloatVar => Some("f64".to_string()),
            other => type_head_name(other),
        }
    }

    fn is_cap_name(&self, name: &str) -> bool {
        self.symbols()
            .is_some_and(|syms| syms.caps.contains_key(name))
    }

    fn is_enum_name(&self, name: &str) -> bool {
        self.symbols()
            .is_some_and(|syms| syms.enums.contains_key(name))
    }

    fn is_struct_name(&self, name: &str) -> bool {
        self.symbols()
            .is_some_and(|syms| syms.structs.contains_key(name))
    }

    fn lookup_node_uses(&self, node: &FnNodeId) -> BTreeSet<String> {
        self.fn_meta
            .get(node)
            .map(|m| m.uses.clone())
            .unwrap_or_default()
    }

    fn lookup_external_uses(&self, callee_name: &str) -> BTreeSet<String> {
        let Some(syms) = self.symbols() else {
            return BTreeSet::new();
        };
        if let Some((head, member)) = callee_name.split_once('.') {
            if let Some(op) = syms.lookup_cap_op(head, member) {
                return expand_cap_names(syms, &op.uses);
            }
            if let Some(m) = syms.lookup_method(head, member) {
                return expand_cap_names(syms, &m.uses);
            }
            if let Some(mf) = syms.mod_fns.get(&(head.to_string(), member.to_string())) {
                return expand_cap_names(syms, &mf.uses);
            }
        }
        if let Some(f) = syms.fns.get(callee_name) {
            return expand_cap_names(syms, &f.uses);
        }
        if syms.caps.contains_key(callee_name) {
            return expand_cap_names(syms, &[callee_name.to_string()]);
        }
        BTreeSet::new()
    }

    fn lookup_callee_ref_uses(&self, callee: &CalleeRef) -> BTreeSet<String> {
        match callee {
            CalleeRef::Node(node) => self.lookup_node_uses(node),
            CalleeRef::External(name) => self.lookup_external_uses(name),
        }
    }

    fn build_result(mut self) -> Result<Json, ToolError> {
        self.direct_refs.sort();
        self.direct_refs.dedup();

        let direct_callers_set: BTreeSet<String> = self
            .direct_caller_nodes
            .iter()
            .map(|n| n.name.clone())
            .collect();

        // BFS fixed-point reverse call graph starting from direct_callers
        let mut reachable_nodes: BTreeSet<FnNodeId> = self.direct_caller_nodes.clone();
        let mut queue: VecDeque<FnNodeId> = self.direct_caller_nodes.iter().cloned().collect();
        let target_is_directly_recursive = direct_callers_set.contains(self.target);

        let mut chain_edges: BTreeSet<(FnNodeId, CalleeRef)> = self.direct_edges.clone();

        while let Some(node) = queue.pop_front() {
            if let Some(callers) = self.reverse_edges.get(&node) {
                for caller in callers {
                    chain_edges.insert((caller.clone(), CalleeRef::Node(node.clone())));
                    if caller.name == self.target && !target_is_directly_recursive {
                        if reachable_nodes.insert(caller.clone()) {
                            queue.push_back(caller.clone());
                        }
                        continue;
                    }
                    if reachable_nodes.insert(caller.clone()) {
                        queue.push_back(caller.clone());
                    }
                }
            }
        }

        let mut transitive_callers_set: BTreeSet<String> =
            reachable_nodes.iter().map(|n| n.name.clone()).collect();
        if !target_is_directly_recursive
            && !reachable_nodes.iter().any(|n| {
                n.name == self.target && self.reverse_edges.get(n).is_some_and(|c| !c.is_empty())
            })
        {
            transitive_callers_set.remove(self.target);
        }

        // Build capability chains along reverse call-graph edges reachable from symbol
        let mut chain_rows: Vec<(String, String, BTreeSet<String>, BTreeSet<String>)> = Vec::new();
        for (caller_node, callee_ref) in chain_edges {
            let caller_uses = self.lookup_node_uses(&caller_node);
            let callee_uses = self.lookup_callee_ref_uses(&callee_ref);
            chain_rows.push((
                caller_node.name,
                callee_ref.display_name().to_string(),
                caller_uses,
                callee_uses,
            ));
        }
        chain_rows.sort();
        chain_rows.dedup();

        // Affected contracts:
        // 1) fn_contract for every function with a contract that is symbol, directly/transitively calls symbol,
        //    references symbol in its contract, or is an `impl <symbol>` method when querying a type.
        // 2) struct_invariant for every struct that is symbol or whose invariant references symbol.
        let mut affected_contracts: Vec<(String, String, String, Vec<String>)> = Vec::new();
        for (node, meta) in &self.fn_meta {
            if !meta.has_contract {
                continue;
            }
            let affected = node.name == self.target
                || reachable_nodes.contains(node)
                || self.contract_ref_nodes.contains(node)
                || meta.owner.as_deref() == Some(self.target);
            if affected {
                affected_contracts.push((
                    "fn_contract".to_string(),
                    node.name.clone(),
                    meta.file.clone(),
                    meta.clauses.clone(),
                ));
            }
        }
        for inv in &self.struct_invariants {
            if inv.references_symbol {
                affected_contracts.push((
                    "struct_invariant".to_string(),
                    inv.name.clone(),
                    inv.file.clone(),
                    inv.clauses.clone(),
                ));
            }
        }
        affected_contracts.sort();
        affected_contracts.dedup();

        let diagnostics = diagnostics_to_json(&self.checked.diagnostics)?;

        Ok(Json::obj([
            ("ok", Json::Bool(self.checked.diagnostics.is_empty())),
            ("diagnostics", diagnostics),
            ("symbol", Json::Str(self.target.to_string())),
            (
                "direct_references",
                Json::Array(
                    self.direct_refs
                        .into_iter()
                        .map(|r| {
                            Json::obj([
                                ("file", Json::Str(r.file)),
                                ("start", Json::Int(r.start as i64)),
                                ("end", Json::Int(r.end as i64)),
                                ("enclosing_fn", r.enclosing_fn.map_or(Json::Null, Json::Str)),
                                ("kind", Json::Str(r.kind)),
                            ])
                        })
                        .collect(),
                ),
            ),
            (
                "direct_callers",
                Json::Array(direct_callers_set.into_iter().map(Json::Str).collect()),
            ),
            (
                "transitive_callers",
                Json::Array(transitive_callers_set.into_iter().map(Json::Str).collect()),
            ),
            (
                "capability_chains",
                Json::Array(
                    chain_rows
                        .into_iter()
                        .map(|(caller, callee, caller_uses, callee_uses)| {
                            Json::obj([
                                ("caller", Json::Str(caller)),
                                ("callee", Json::Str(callee)),
                                (
                                    "caller_uses",
                                    Json::Array(caller_uses.into_iter().map(Json::Str).collect()),
                                ),
                                (
                                    "callee_uses",
                                    Json::Array(callee_uses.into_iter().map(Json::Str).collect()),
                                ),
                            ])
                        })
                        .collect(),
                ),
            ),
            (
                "affected_contracts",
                Json::Array(
                    affected_contracts
                        .into_iter()
                        .map(|(kind, name, file, clauses)| {
                            Json::obj([
                                ("kind", Json::Str(kind)),
                                ("name", Json::Str(name)),
                                ("file", Json::Str(file)),
                                (
                                    "clauses",
                                    Json::Array(clauses.into_iter().map(Json::Str).collect()),
                                ),
                            ])
                        })
                        .collect(),
                ),
            ),
        ]))
    }
}

fn handle_blast_radius(ws: &McpWorkspace, args: &Json) -> Result<Json, ToolError> {
    if let Some(obj) = args.as_obj() {
        reject_unknown_keys(obj, &["symbol", "paths"], "blast_radius arguments")?;
    }
    let raw_symbol = require_non_empty_str(args, "symbol")?;
    let symbol = raw_symbol.replace("::", ".");
    let paths_opt = optional_string_array(args, "paths")?;
    let files = ws.collect_from_optional_paths(paths_opt.as_deref())?;
    if files.is_empty() {
        return Err(ToolError::InvalidParams(
            "no `.faro` files found for `blast_radius`".to_string(),
        ));
    }

    let checked = check_workspace_detailed(&files);
    BlastWalker::new(&symbol, &checked).run()
}

fn unwrap_parens(mut expr: &Expr) -> &Expr {
    while let ExprKind::Tuple(elems) = &expr.kind {
        if elems.len() == 1 {
            expr = &elems[0];
        } else {
            break;
        }
    }
    expr
}

fn qualified_name(mod_prefix: Option<&str>, name: &str) -> String {
    match mod_prefix {
        Some(prefix) => format!("{prefix}.{name}"),
        None => name.to_string(),
    }
}

fn impl_receiver_name(imp: &ImplDecl) -> String {
    let target = imp.for_type.as_ref().unwrap_or(&imp.target_or_trait);
    type_expr_head_name(target)
}

fn type_expr_head_name(ty: &TypeExpr) -> String {
    match ty {
        TypeExpr::Named { path, .. } => path.segments.join("."),
        TypeExpr::Static { inner, .. } => type_expr_head_name(inner),
        TypeExpr::Tuple { .. } => "Tuple".to_string(),
        TypeExpr::Array { .. } => "Array".to_string(),
        TypeExpr::Fn { .. } => "Fn".to_string(),
        TypeExpr::Error(_) => "<error>".to_string(),
    }
}

fn path_matches_symbol(path: &TypePath, target: &str) -> bool {
    let full = path.segments.join(".");
    full == target || path.segments.last().is_some_and(|last| last == target)
}

fn expr_snippet(sources: &HashMap<&str, &str>, expr: &Expr) -> String {
    sources
        .get(expr.span.file.as_str())
        .and_then(|src| src.get(expr.span.start..expr.span.end))
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| "<expr>".to_string())
}

fn expand_cap_names(symbols: &SymbolTable, caps: &[String]) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut queue: VecDeque<String> = caps.iter().cloned().collect();
    let mut visited = BTreeSet::new();
    while let Some(name) = queue.pop_front() {
        if !visited.insert(name.clone()) {
            continue;
        }
        if let Some(info) = symbols.caps.get(&name) {
            if let Some(targets) = &info.alias_targets {
                for t in targets {
                    queue.push_back(t.clone());
                }
                continue;
            }
        }
        out.insert(name);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_ID: AtomicU64 = AtomicU64::new(0);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(prefix: &str) -> Self {
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "faro_mcp_tools_test_{prefix}_{}_{id}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).expect("create temp dir");
            Self { path: dir }
        }

        fn write(&self, rel: &str, content: &str) -> PathBuf {
            let full = self.path.join(rel);
            if let Some(parent) = full.parent() {
                fs::create_dir_all(parent).expect("create parent dirs");
            }
            fs::write(&full, content).expect("write test file");
            full
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn workspace_collects_faro_files_deterministically_skips_ignored_dirs_and_rejects_traversal() {
        let tmp = TempDir::new("collect");
        tmp.write("z.faro", "pub fn z() {}\n");
        tmp.write("a.faro", "pub fn a() {}\n");
        tmp.write("sub/b.faro", "pub fn b() {}\n");
        tmp.write("sub/notes.txt", "ignored");
        tmp.write(".git/hook.faro", "pub fn ignored_git() {}\n");
        tmp.write("target/gen.faro", "pub fn ignored_target() {}\n");
        tmp.write("results/out.faro", "pub fn ignored_results() {}\n");
        tmp.write(".superpowers/draft.faro", "pub fn ignored_sp() {}\n");

        let ws = McpWorkspace::new(tmp.path.clone());
        assert_eq!(ws.root(), tmp.path.as_path());

        let files = ws.collect_faro_files().expect("collect files");
        let names: Vec<&str> = files.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, vec!["a.faro", "sub/b.faro", "z.faro"]);

        assert_eq!(
            ws.normalize_virtual_path("./sub/b.faro").unwrap(),
            "sub/b.faro"
        );
        assert_eq!(
            ws.normalize_virtual_path("sub/../a.faro").unwrap(),
            "a.faro"
        );
        let abs_sub = tmp.path.join("sub/b.faro");
        assert_eq!(
            ws.normalize_virtual_path(&abs_sub.to_string_lossy())
                .unwrap(),
            "sub/b.faro"
        );

        assert!(matches!(
            ws.normalize_virtual_path("../outside.faro"),
            Err(ToolError::InvalidParams(_))
        ));
        assert!(matches!(
            ws.normalize_virtual_path("sub/../../outside.faro"),
            Err(ToolError::InvalidParams(_))
        ));
    }

    #[test]
    fn query_audit_returns_ok_text_and_parsed_audit_json() {
        let tmp = TempDir::new("audit");
        tmp.write(
            "ledger.faro",
            r#"pub struct Account {
    pub balance: u64,
    invariant balance >= 0
}

fn secret_check(x: u64) -> u64 {
    return x
}

pub fn ping(acc: Account) -> u64 uses [Clock]
contract {
    require acc.balance >= 0
    ensure result >= 0
}
{
    let _ = secret_check(acc.balance)
    return Clock.now()
}
"#,
        );
        let ws = McpWorkspace::new(tmp.path.clone());

        let res_collapsed = call_tool(
            &ws,
            "query_audit",
            &Json::obj([("module", Json::Str("ledger.faro".into()))]),
        )
        .expect("query_audit should succeed");

        assert_eq!(res_collapsed.get("ok").and_then(Json::as_bool), Some(true));
        let text_collapsed = res_collapsed.get("text").and_then(Json::as_str).unwrap();
        assert!(text_collapsed.contains("private fns: 1 (use --show-private to expand)"));
        assert!(!text_collapsed.contains("fn secret_check"));

        let res_expanded = call_tool(
            &ws,
            "query_audit",
            &Json::obj([
                ("module", Json::Str(".".into())),
                ("show_private", Json::Bool(true)),
            ]),
        )
        .expect("query_audit show_private should succeed");
        let text_expanded = res_expanded.get("text").and_then(Json::as_str).unwrap();
        assert!(text_expanded.contains("fn secret_check"));
        let audit = res_expanded.get("audit").expect("audit object");
        assert_eq!(audit.get("ok").and_then(Json::as_bool), Some(true));
        let modules = audit.get("modules").and_then(Json::as_array).unwrap();
        assert_eq!(modules.len(), 1);
        assert_eq!(
            modules[0].get("module").and_then(Json::as_str),
            Some("ledger.faro")
        );
    }

    #[test]
    fn std_lookup_returns_query_count_and_matches() {
        let tmp = TempDir::new("std");
        let ws = McpWorkspace::new(tmp.path.clone());

        let res = call_tool(
            &ws,
            "std_lookup",
            &Json::obj([("symbol", Json::Str("Vec.push".into()))]),
        )
        .expect("std_lookup");

        assert_eq!(res.get("query").and_then(Json::as_str), Some("Vec.push"));
        assert_eq!(res.get("count").and_then(Json::as_i64), Some(1));
        let matches = res.get("matches").and_then(Json::as_array).unwrap();
        assert_eq!(matches.len(), 1);
        assert_eq!(
            matches[0].get("symbol").and_then(Json::as_str),
            Some("Vec.push")
        );
    }

    #[test]
    fn speculative_check_fixes_missing_inout_and_exposes_cap_missing_without_modifying_disk() {
        let tmp = TempDir::new("speculative");
        let original = concat!(
            "pub fn bump(inout x: u64) {\n",
            "    x = x + 1\n",
            "}\n",
            "\n",
            "pub fn run() -> u64 {\n",
            "    let mut v: u64 = 1\n",
            "    bump(v)\n",
            "    return v\n",
            "}\n",
        );
        let disk_path = tmp.write("sub/main.faro", original);
        let ws = McpWorkspace::new(tmp.path.clone());

        // Base file has E_MISSING_INOUT
        let base_res = call_tool(
            &ws,
            "speculative_check",
            &Json::obj([("edits", Json::Array(vec![]))]),
        )
        .expect("base speculative check");
        assert_eq!(base_res.get("ok").and_then(Json::as_bool), Some(false));
        let base_diags = base_res
            .get("diagnostics")
            .and_then(Json::as_array)
            .unwrap();
        assert!(
            base_diags
                .iter()
                .any(|d| d.get("code").and_then(Json::as_str) == Some("E_MISSING_INOUT")),
            "expected E_MISSING_INOUT, got {base_diags:?}"
        );

        // Span edit fixes `bump(v)` -> `bump(inout v)` in memory
        let call_arg_start = original.find("bump(v)").unwrap() + "bump(".len();
        let call_arg_end = call_arg_start + "v".len();
        let fixed_res = call_tool(
            &ws,
            "speculative_check",
            &Json::obj([(
                "edits",
                Json::Array(vec![Json::obj([
                    ("file", Json::Str("./sub/main.faro".into())),
                    ("start", Json::Int(call_arg_start as i64)),
                    ("end", Json::Int(call_arg_end as i64)),
                    ("replacement", Json::Str("inout v".into())),
                ])]),
            )]),
        )
        .expect("fixed speculative check");
        assert_eq!(fixed_res.get("ok").and_then(Json::as_bool), Some(true));
        assert!(fixed_res
            .get("diagnostics")
            .and_then(Json::as_array)
            .unwrap()
            .is_empty());

        // Second speculative edit also calls Clock.now() without `uses [Clock]` -> exposes E_CAP_MISSING
        let body_insert = original.find("return v").unwrap();
        let cap_res = call_tool(
            &ws,
            "speculative_check",
            &Json::obj([(
                "edits",
                Json::Array(vec![
                    Json::obj([
                        ("file", Json::Str("sub/main.faro".into())),
                        ("start", Json::Int(call_arg_start as i64)),
                        ("end", Json::Int(call_arg_end as i64)),
                        ("replacement", Json::Str("inout v".into())),
                    ]),
                    Json::obj([
                        ("file", Json::Str("sub/main.faro".into())),
                        ("start", Json::Int(body_insert as i64)),
                        ("end", Json::Int(body_insert as i64)),
                        (
                            "replacement",
                            Json::Str("let _t = Clock.now()\n    ".into()),
                        ),
                    ]),
                ]),
            )]),
        )
        .expect("cap-missing speculative check");
        assert_eq!(cap_res.get("ok").and_then(Json::as_bool), Some(false));
        let cap_diags = cap_res.get("diagnostics").and_then(Json::as_array).unwrap();
        assert!(
            cap_diags
                .iter()
                .any(|d| d.get("code").and_then(Json::as_str) == Some("E_CAP_MISSING")),
            "expected E_CAP_MISSING, got {cap_diags:?}"
        );
        assert!(!cap_diags
            .iter()
            .any(|d| d.get("code").and_then(Json::as_str) == Some("E_MISSING_INOUT")));

        // Verify disk file was NEVER modified
        let on_disk_after = fs::read_to_string(&disk_path).expect("read disk file");
        assert_eq!(on_disk_after, original);

        // Also test virtual-only overlay on an empty workspace
        let empty_tmp = TempDir::new("empty_spec");
        let empty_ws = McpWorkspace::new(empty_tmp.path.clone());
        let virt_res = call_tool(
            &empty_ws,
            "speculative_check",
            &Json::obj([(
                "edits",
                Json::Array(vec![Json::obj([
                    ("file", Json::Str("virtual.faro".into())),
                    (
                        "content",
                        Json::Str(
                            "pub fn v() -> Vec<u8> uses [Alloc] { return Vec::new() }\n".into(),
                        ),
                    ),
                ])]),
            )]),
        )
        .expect("virtual-only speculative check");
        assert_eq!(virt_res.get("ok").and_then(Json::as_bool), Some(false));
        let virt_diags = virt_res
            .get("diagnostics")
            .and_then(Json::as_array)
            .unwrap();
        assert_eq!(
            virt_diags[0].get("code").and_then(Json::as_str),
            Some("E_RUSTISM_DOUBLE_COLON")
        );
        assert_eq!(
            virt_diags[0]
                .get("verified_patches")
                .and_then(Json::as_array)
                .unwrap()[0]
                .get("verified")
                .and_then(Json::as_bool),
            Some(true)
        );
    }

    #[test]
    fn blast_radius_traces_multi_file_callers_cap_chains_and_affected_contracts() {
        let tmp = TempDir::new("blast");
        tmp.write(
            "ledger.faro",
            r#"pub struct Account {
    pub balance: u64,
    invariant balance >= 0
}

impl Account {
    pub fn debit(inout self, amount: u64) uses [Clock]
    contract {
        require amount > 0
        ensure self.balance <= old(self.balance)
    }
    {
        let _t = Clock.now()
        self.balance = self.balance - amount
    }
}
"#,
        );
        tmp.write(
            "service.faro",
            r#"fn apply_fee(inout acc: Account) {
    acc.debit(10)
}

pub fn settle(inout acc: Account) uses [Clock]
contract {
    require acc.balance >= 10
    ensure acc.balance < old(acc.balance)
}
{
    apply_fee(inout acc)
}
"#,
        );
        let ws = McpWorkspace::new(tmp.path.clone());

        // 1. Query method `Account.debit`
        let res_debit = call_tool(
            &ws,
            "blast_radius",
            &Json::obj([("symbol", Json::Str("Account.debit".into()))]),
        )
        .expect("blast_radius Account.debit");

        let direct_callers: Vec<&str> = res_debit
            .get("direct_callers")
            .and_then(Json::as_array)
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert_eq!(direct_callers, vec!["apply_fee"]);

        let transitive: Vec<&str> = res_debit
            .get("transitive_callers")
            .and_then(Json::as_array)
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert_eq!(transitive, vec!["apply_fee", "settle"]);

        let direct_refs = res_debit
            .get("direct_references")
            .and_then(Json::as_array)
            .unwrap();
        assert!(direct_refs.iter().any(|r| {
            r.get("file").and_then(Json::as_str) == Some("service.faro")
                && r.get("enclosing_fn").and_then(Json::as_str) == Some("apply_fee")
        }));

        let chains = res_debit
            .get("capability_chains")
            .and_then(Json::as_array)
            .unwrap();
        assert!(chains.iter().any(|c| {
            c.get("caller").and_then(Json::as_str) == Some("apply_fee")
                && c.get("callee").and_then(Json::as_str) == Some("Account.debit")
                && c.get("caller_uses")
                    .and_then(Json::as_array)
                    .unwrap()
                    .contains(&Json::Str("Clock".into()))
        }));
        assert!(chains.iter().any(|c| {
            c.get("caller").and_then(Json::as_str) == Some("settle")
                && c.get("callee").and_then(Json::as_str) == Some("apply_fee")
        }));

        let contracts = res_debit
            .get("affected_contracts")
            .and_then(Json::as_array)
            .unwrap();
        let contract_names: Vec<&str> = contracts
            .iter()
            .map(|c| c.get("name").and_then(Json::as_str).unwrap())
            .collect();
        assert!(contract_names.contains(&"Account.debit"));
        assert!(contract_names.contains(&"settle"));

        // 2. Query cap op `Clock.now`
        let res_clock = call_tool(
            &ws,
            "blast_radius",
            &Json::obj([("symbol", Json::Str("Clock.now".into()))]),
        )
        .expect("blast_radius Clock.now");
        let clock_direct: Vec<&str> = res_clock
            .get("direct_callers")
            .and_then(Json::as_array)
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert_eq!(clock_direct, vec!["Account.debit"]);
        let clock_trans: Vec<&str> = res_clock
            .get("transitive_callers")
            .and_then(Json::as_array)
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert_eq!(clock_trans, vec!["Account.debit", "apply_fee", "settle"]);

        // 3. Query type `Account`
        let res_type = call_tool(
            &ws,
            "blast_radius",
            &Json::obj([("symbol", Json::Str("Account".into()))]),
        )
        .expect("blast_radius Account");
        let type_contracts = res_type
            .get("affected_contracts")
            .and_then(Json::as_array)
            .unwrap();
        assert!(type_contracts.iter().any(|c| {
            c.get("kind").and_then(Json::as_str) == Some("struct_invariant")
                && c.get("name").and_then(Json::as_str) == Some("Account")
        }));
    }

    #[test]
    fn explain_returns_explanation_or_suggestions() {
        let tmp = TempDir::new("explain");
        let ws = McpWorkspace::new(tmp.path.clone());

        let found = call_tool(
            &ws,
            "explain",
            &Json::obj([("code", Json::Str("E_CAP_MISSING".into()))]),
        )
        .expect("explain known code");
        assert_eq!(found.get("found").and_then(Json::as_bool), Some(true));
        assert_eq!(
            found
                .get("explanation")
                .and_then(|e| e.get("code"))
                .and_then(Json::as_str),
            Some("E_CAP_MISSING")
        );

        let missing = call_tool(
            &ws,
            "explain",
            &Json::obj([("code", Json::Str("E_CAP_BOGUS".into()))]),
        )
        .expect("explain unknown code");
        assert_eq!(missing.get("found").and_then(Json::as_bool), Some(false));
        assert_eq!(
            missing.get("code").and_then(Json::as_str),
            Some("E_CAP_BOGUS")
        );
        let suggestions = missing.get("suggestions").and_then(Json::as_array).unwrap();
        assert!(!suggestions.is_empty());
    }

    #[test]
    fn run_contracts_extracts_fn_contracts_and_type_invariants() {
        let tmp = TempDir::new("contracts");
        tmp.write(
            "bank.faro",
            r#"pub struct Vault {
    pub total: u64,
    invariant total >= 0
}

impl Vault {
    @verify
    pub fn deposit(inout self, amount: u64)
    contract {
        require amount > 0
        ensure self.total == old(self.total) + amount
    }
    {
        self.total = self.total + amount
    }
}
"#,
        );
        let ws = McpWorkspace::new(tmp.path.clone());

        let fn_res = call_tool(
            &ws,
            "run_contracts",
            &Json::obj([("symbol", Json::Str("Vault.deposit".into()))]),
        )
        .expect("run_contracts Vault.deposit");
        assert_eq!(fn_res.get("found").and_then(Json::as_bool), Some(true));
        assert_eq!(
            fn_res.get("status").and_then(Json::as_str),
            Some("tier2_passed")
        );
        assert!(fn_res.get("note").is_none());
        let contracts = fn_res.get("contracts").and_then(Json::as_array).unwrap();
        assert_eq!(contracts.len(), 1);
        let verification = fn_res.get("verification").unwrap();
        assert_eq!(
            verification.get("tier2_passed").and_then(Json::as_bool),
            Some(true)
        );
        let kill_rate = verification
            .get("kill_rate_pct")
            .and_then(Json::as_i64)
            .expect("kill_rate_pct must be present");
        assert!(
            kill_rate > 0,
            "expected positive kill rate, got {kill_rate}"
        );
        assert_eq!(
            verification.get("tier3_status").and_then(Json::as_str),
            Some("enabled (@verify)")
        );
        let props = fn_res.get("property").and_then(Json::as_array).unwrap();
        assert_eq!(props.len(), 1);
        assert_eq!(
            props[0].get("fn_name").and_then(Json::as_str),
            Some("deposit")
        );
        assert_eq!(props[0].get("passed").and_then(Json::as_bool), Some(true));
        assert!(props[0].get("cases_run").and_then(Json::as_i64).unwrap() > 0);
        assert_eq!(props[0].get("counterexample"), Some(&Json::Null));
        let muts = fn_res.get("mutation").and_then(Json::as_array).unwrap();
        assert_eq!(muts.len(), 1);
        assert_eq!(
            muts[0].get("fn_name").and_then(Json::as_str),
            Some("deposit")
        );
        assert!(muts[0].get("total_mutants").and_then(Json::as_i64).unwrap() > 0);
        assert_eq!(
            muts[0].get("kill_rate_pct").and_then(Json::as_i64),
            Some(kill_rate)
        );

        let type_res = call_tool(
            &ws,
            "run_contracts",
            &Json::obj([("symbol", Json::Str("Vault".into()))]),
        )
        .expect("run_contracts Vault");
        assert_eq!(type_res.get("found").and_then(Json::as_bool), Some(true));
        assert_eq!(
            type_res.get("status").and_then(Json::as_str),
            Some("no_contracts")
        );
        let invariants = type_res.get("invariants").and_then(Json::as_array).unwrap();
        assert_eq!(invariants.len(), 1);
        assert!(type_res
            .get("property")
            .and_then(Json::as_array)
            .unwrap()
            .is_empty());
        assert!(type_res
            .get("mutation")
            .and_then(Json::as_array)
            .unwrap()
            .is_empty());

        let missing_res = call_tool(
            &ws,
            "run_contracts",
            &Json::obj([("symbol", Json::Str("NoSuchFn".into()))]),
        )
        .expect("run_contracts missing");
        assert_eq!(
            missing_res.get("found").and_then(Json::as_bool),
            Some(false)
        );
        assert_eq!(
            missing_res.get("status").and_then(Json::as_str),
            Some("not_found")
        );
    }

    #[test]
    fn run_contracts_reports_tier2_failed_with_counterexample_and_tier2_skipped() {
        let tmp = TempDir::new("contracts_fail_skip");
        tmp.write(
            "bad.faro",
            r#"pub fn buggy_abs(x: i32) -> i32
contract {
    ensure result >= 0
} {
    return x
}

pub fn read_ptr(p: Ptr<u8>) -> Ptr<u8>
contract {
    require true
} {
    return p
}
"#,
        );
        let ws = McpWorkspace::new(tmp.path.clone());

        let fail_res = call_tool(
            &ws,
            "run_contracts",
            &Json::obj([("symbol", Json::Str("buggy_abs".into()))]),
        )
        .expect("run_contracts buggy_abs");
        assert_eq!(fail_res.get("found").and_then(Json::as_bool), Some(true));
        assert_eq!(
            fail_res.get("status").and_then(Json::as_str),
            Some("tier2_failed")
        );
        let ver = fail_res.get("verification").unwrap();
        assert_eq!(ver.get("tier2_passed").and_then(Json::as_bool), Some(false));
        assert_eq!(ver.get("kill_rate_pct"), Some(&Json::Null));

        let props = fail_res.get("property").and_then(Json::as_array).unwrap();
        assert_eq!(props.len(), 1);
        assert_eq!(props[0].get("passed").and_then(Json::as_bool), Some(false));
        let ce = props[0]
            .get("counterexample")
            .expect("counterexample expected");
        assert_eq!(
            ce.get("trap_kind").and_then(Json::as_str),
            Some("ContractViolation")
        );
        assert!(!ce.get("args").and_then(Json::as_array).unwrap().is_empty());
        assert!(fail_res
            .get("mutation")
            .and_then(Json::as_array)
            .unwrap()
            .is_empty());

        let skip_res = call_tool(
            &ws,
            "run_contracts",
            &Json::obj([("symbol", Json::Str("read_ptr".into()))]),
        )
        .expect("run_contracts read_ptr");
        assert_eq!(skip_res.get("found").and_then(Json::as_bool), Some(true));
        assert_eq!(
            skip_res.get("status").and_then(Json::as_str),
            Some("tier2_skipped")
        );
        let skip_props = skip_res.get("property").and_then(Json::as_array).unwrap();
        assert_eq!(skip_props.len(), 1);
        assert!(skip_props[0]
            .get("skipped_reason")
            .and_then(Json::as_str)
            .is_some());
    }

    #[test]
    fn run_contracts_forwards_diagnostics_on_invalid_code_and_handles_inline_mod() {
        let tmp = TempDir::new("contracts_diag_mod");
        tmp.write(
            "inline_mod.faro",
            r#"pub mod inner {
    pub fn inc(x: u64) -> u64
    contract {
        require x < 100
        ensure result == x + 1
    } {
        return x + 1
    }
}
"#,
        );
        let ws = McpWorkspace::new(tmp.path.clone());
        let mod_res = call_tool(
            &ws,
            "run_contracts",
            &Json::obj([("symbol", Json::Str("inner::inc".into()))]),
        )
        .expect("run_contracts inline mod");
        assert_eq!(mod_res.get("ok").and_then(Json::as_bool), Some(true));
        assert_eq!(mod_res.get("found").and_then(Json::as_bool), Some(true));
        assert_eq!(
            mod_res.get("status").and_then(Json::as_str),
            Some("tier2_passed")
        );
        assert_eq!(
            mod_res
                .get("verification")
                .and_then(|v| v.get("tier2_passed"))
                .and_then(Json::as_bool),
            Some(true)
        );
        assert!(mod_res
            .get("verification")
            .and_then(|v| v.get("kill_rate_pct"))
            .and_then(Json::as_i64)
            .is_some());

        tmp.write(
            "broken.faro",
            r#"pub fn broken() -> u64 {
    return Clock.now()
}
"#,
        );
        let diag_res = call_tool(
            &ws,
            "run_contracts",
            &Json::obj([("symbol", Json::Str("broken".into()))]),
        )
        .expect("run_contracts invalid code");
        assert_eq!(diag_res.get("ok").and_then(Json::as_bool), Some(false));
        let diags = diag_res
            .get("diagnostics")
            .and_then(Json::as_array)
            .expect("diagnostics array must be forwarded on invalid code");
        assert!(!diags.is_empty());
        assert_eq!(
            diags[0].get("code").and_then(Json::as_str),
            Some("E_CAP_MISSING")
        );
    }

    #[test]
    fn blast_radius_handles_cap_aliases_and_recursion_and_query_audit_reports_errors() {
        let tmp = TempDir::new("cap_alias_rec");
        tmp.write(
            "net.faro",
            r#"pub cap NetClock = Net + Clock

pub fn countdown(n: u64) -> u64 {
    if n == 0 {
        return 0
    }
    return countdown(n - 1)
}

pub fn fetch_time() -> u64 uses [NetClock] {
    let _ = countdown(3)
    return Clock.now()
}
"#,
        );
        let ws = McpWorkspace::new(tmp.path.clone());

        let clock_blast = call_tool(
            &ws,
            "blast_radius",
            &Json::obj([("symbol", Json::Str("Clock".into()))]),
        )
        .expect("blast_radius Clock with alias");
        let direct_callers: Vec<&str> = clock_blast
            .get("direct_callers")
            .and_then(Json::as_array)
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert_eq!(direct_callers, vec!["fetch_time"]);

        let rec_blast = call_tool(
            &ws,
            "blast_radius",
            &Json::obj([("symbol", Json::Str("countdown".into()))]),
        )
        .expect("blast_radius recursive");
        let rec_direct: Vec<&str> = rec_blast
            .get("direct_callers")
            .and_then(Json::as_array)
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert_eq!(rec_direct, vec!["countdown", "fetch_time"]);

        tmp.write(
            "broken.faro",
            "pub fn bad() -> u64 { return Clock.now() }\n",
        );
        let bad_audit = call_tool(
            &ws,
            "query_audit",
            &Json::obj([("module", Json::Str("broken.faro".into()))]),
        )
        .expect("query_audit on invalid module still returns report");
        assert_eq!(bad_audit.get("ok").and_then(Json::as_bool), Some(false));
        assert!(bad_audit
            .get("text")
            .and_then(Json::as_str)
            .unwrap()
            .contains("E_CAP_MISSING"));
    }

    #[test]
    fn call_tool_rejects_invalid_params_and_unknown_tools() {
        let tmp = TempDir::new("errors");
        tmp.write("a.faro", "pub fn a() -> u64 { return 1 }\n");
        let ws = McpWorkspace::new(tmp.path.clone());

        assert!(matches!(
            call_tool(&ws, "unknown_tool", &Json::Object(BTreeMap::new())),
            Err(ToolError::InvalidParams(_))
        ));
        assert!(matches!(
            call_tool(&ws, "query_audit", &Json::Object(BTreeMap::new())),
            Err(ToolError::InvalidParams(_))
        ));
        assert!(matches!(
            call_tool(
                &ws,
                "query_audit",
                &Json::obj([("module", Json::Str("../escape.faro".into()))])
            ),
            Err(ToolError::InvalidParams(_))
        ));
        assert!(matches!(
            call_tool(
                &ws,
                "std_lookup",
                &Json::obj([("symbol", Json::Str("   ".into()))])
            ),
            Err(ToolError::InvalidParams(_))
        ));
        assert!(matches!(
            call_tool(&ws, "explain", &Json::obj([("code", Json::Int(42))])),
            Err(ToolError::InvalidParams(_))
        ));
        assert!(matches!(
            call_tool(
                &ws,
                "speculative_check",
                &Json::obj([(
                    "edits",
                    Json::Array(vec![Json::obj([
                        ("file", Json::Str("nonexistent.faro".into())),
                        ("start", Json::Int(0)),
                        ("end", Json::Int(1)),
                        ("replacement", Json::Str("x".into())),
                    ])])
                )])
            ),
            Err(ToolError::InvalidParams(_))
        ));
        assert!(matches!(
            call_tool(
                &ws,
                "speculative_check",
                &Json::obj([(
                    "edits",
                    Json::Array(vec![
                        Json::obj([
                            ("file", Json::Str("a.faro".into())),
                            ("start", Json::Int(0)),
                            ("end", Json::Int(5)),
                            ("replacement", Json::Str("x".into())),
                        ]),
                        Json::obj([
                            ("file", Json::Str("a.faro".into())),
                            ("start", Json::Int(3)),
                            ("end", Json::Int(8)),
                            ("replacement", Json::Str("y".into())),
                        ]),
                    ])
                )])
            ),
            Err(ToolError::InvalidParams(_))
        ));
        assert!(matches!(
            call_tool(
                &ws,
                "speculative_check",
                &Json::obj([(
                    "edits",
                    Json::Array(vec![Json::obj([
                        ("file", Json::Str("a.faro".into())),
                        ("start", Json::Int(-1)),
                        ("end", Json::Int(2)),
                        ("replacement", Json::Str("x".into())),
                    ])])
                )])
            ),
            Err(ToolError::InvalidParams(_))
        ));
        assert!(matches!(
            call_tool(
                &ws,
                "speculative_check",
                &Json::obj([(
                    "edits",
                    Json::Array(vec![Json::obj([
                        ("file", Json::Str("   ".into())),
                        ("content", Json::Str("pub fn x() {}\n".into())),
                    ])])
                )])
            ),
            Err(ToolError::InvalidParams(_))
        ));
        assert!(matches!(
            call_tool(
                &ws,
                "speculative_check",
                &Json::obj([(
                    "edits",
                    Json::Array(vec![Json::obj([
                        ("file", Json::Str("./".into())),
                        ("content", Json::Str("pub fn x() {}\n".into())),
                    ])])
                )])
            ),
            Err(ToolError::InvalidParams(_))
        ));
    }

    #[test]
    fn speculative_check_applies_mixed_span_and_overlay_edits_sequentially() {
        let tmp = TempDir::new("seq_edits");
        let base = "pub fn f() -> u64 { return 1 }\n";
        tmp.write("a.faro", base);
        let ws = McpWorkspace::new(tmp.path.clone());

        // [SpanEdit, FullOverlay] -> FullOverlay wins cleanly
        let pos_one = base.find('1').unwrap();
        let overlay_wins = call_tool(
            &ws,
            "speculative_check",
            &Json::obj([(
                "edits",
                Json::Array(vec![
                    Json::obj([
                        ("file", Json::Str("a.faro".into())),
                        ("start", Json::Int(pos_one as i64)),
                        ("end", Json::Int((pos_one + 1) as i64)),
                        ("replacement", Json::Str("true".into())),
                    ]),
                    Json::obj([
                        ("file", Json::Str("a.faro".into())),
                        (
                            "content",
                            Json::Str("pub fn f() -> u64 { return 42 }\n".into()),
                        ),
                    ]),
                ]),
            )]),
        )
        .expect("overlay after span edit should succeed");
        assert_eq!(overlay_wins.get("ok").and_then(Json::as_bool), Some(true));

        // [FullOverlay, SpanEdit] -> SpanEdit applies on top of FullOverlay
        let overlay_src = "pub fn f() -> u64 { return 99 }\n";
        let pos_99 = overlay_src.find("99").unwrap();
        let span_after_overlay = call_tool(
            &ws,
            "speculative_check",
            &Json::obj([(
                "edits",
                Json::Array(vec![
                    Json::obj([
                        ("file", Json::Str("a.faro".into())),
                        ("content", Json::Str(overlay_src.into())),
                    ]),
                    Json::obj([
                        ("file", Json::Str("a.faro".into())),
                        ("start", Json::Int(pos_99 as i64)),
                        ("end", Json::Int((pos_99 + 2) as i64)),
                        ("replacement", Json::Str("true".into())),
                    ]),
                ]),
            )]),
        )
        .expect("span edit after overlay should run");
        assert_eq!(
            span_after_overlay.get("ok").and_then(Json::as_bool),
            Some(false)
        );
        let diags = span_after_overlay
            .get("diagnostics")
            .and_then(Json::as_array)
            .unwrap();
        assert!(diags
            .iter()
            .any(|d| d.get("code").and_then(Json::as_str) == Some("E_TYPE_MISMATCH")));
    }

    #[test]
    fn blast_radius_respects_shadowing_surfaces_diagnostics_mod_fn_and_private_cap_isolation() {
        let tmp = TempDir::new("shadow_mod_diag");
        tmp.write(
            "shadow.faro",
            r#"pub fn target() -> u64 {
    return 1
}

pub fn shadowed_param(target: u64) -> u64 {
    return target
}

pub fn shadowed_let() -> u64 {
    let target: u64 = 2
    return target
}

pub fn shadowed_closure() -> u64 {
    let g: fn(u64) -> u64 = |target| target + 1
    return g(3)
}

pub fn real_caller() -> u64 {
    return (target)()
}
"#,
        );
        tmp.write(
            "mods.faro",
            r#"mod inner {
    fn secret() -> u64 {
        return Clock.now()
    }

    pub fn api() -> u64 uses [Clock]
    contract {
        ensure result >= 0
    }
    {
        return secret()
    }
}

pub fn outer() -> u64 uses [Clock] {
    return inner.api()
}
"#,
        );
        tmp.write(
            "f1.faro",
            r#"fn helper() -> u64 {
    return Clock.now()
}

pub fn pub_a() -> u64 uses [Clock] {
    return helper()
}
"#,
        );
        tmp.write(
            "f2.faro",
            r#"fn helper() -> u64 {
    return 7
}

pub fn pub_b() -> u64 {
    return helper()
}
"#,
        );

        let ws = McpWorkspace::new(tmp.path.clone());

        // 1. Shadowing + parenthesized callee unwrap
        let shadow_res = call_tool(
            &ws,
            "blast_radius",
            &Json::obj([("symbol", Json::Str("target".into()))]),
        )
        .expect("blast_radius target");
        assert_eq!(shadow_res.get("ok").and_then(Json::as_bool), Some(true));
        let direct: Vec<&str> = shadow_res
            .get("direct_callers")
            .and_then(Json::as_array)
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert_eq!(direct, vec!["real_caller"]);

        // 2. `mod::fn` normalization + private `mod` fn tracing
        let mod_priv_res = call_tool(
            &ws,
            "blast_radius",
            &Json::obj([("symbol", Json::Str("inner::secret".into()))]),
        )
        .expect("blast_radius inner::secret");
        let mod_direct: Vec<&str> = mod_priv_res
            .get("direct_callers")
            .and_then(Json::as_array)
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert_eq!(mod_direct, vec!["inner.api"]);
        let mod_trans: Vec<&str> = mod_priv_res
            .get("transitive_callers")
            .and_then(Json::as_array)
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert_eq!(mod_trans, vec!["inner.api", "outer"]);

        // `run_contracts` also normalizes `::` -> `.`
        let rc_mod = call_tool(
            &ws,
            "run_contracts",
            &Json::obj([("symbol", Json::Str("inner::api".into()))]),
        )
        .expect("run_contracts inner::api");
        assert_eq!(rc_mod.get("found").and_then(Json::as_bool), Some(true));
        assert_eq!(
            rc_mod
                .get("contracts")
                .and_then(Json::as_array)
                .unwrap()
                .len(),
            1
        );

        // 3. Same-named private functions in different files keep distinct `callee_uses`
        let helper_res = call_tool(
            &ws,
            "blast_radius",
            &Json::obj([("symbol", Json::Str("helper".into()))]),
        )
        .expect("blast_radius helper");
        let chains = helper_res
            .get("capability_chains")
            .and_then(Json::as_array)
            .unwrap();
        let pub_a_chain = chains
            .iter()
            .find(|c| c.get("caller").and_then(Json::as_str) == Some("pub_a"))
            .expect("pub_a chain");
        assert!(pub_a_chain
            .get("callee_uses")
            .and_then(Json::as_array)
            .unwrap()
            .contains(&Json::Str("Clock".into())));
        let pub_b_chain = chains
            .iter()
            .find(|c| c.get("caller").and_then(Json::as_str) == Some("pub_b"))
            .expect("pub_b chain");
        assert!(pub_b_chain
            .get("callee_uses")
            .and_then(Json::as_array)
            .unwrap()
            .is_empty());

        // 4. Parse/type errors surface `ok: false` and non-empty `diagnostics` in `blast_radius`
        tmp.write("broken.faro", "pub fn broken( {");
        let err_res = call_tool(
            &ws,
            "blast_radius",
            &Json::obj([("symbol", Json::Str("target".into()))]),
        )
        .expect("blast_radius with broken file");
        assert_eq!(err_res.get("ok").and_then(Json::as_bool), Some(false));
        assert!(!err_res
            .get("diagnostics")
            .and_then(Json::as_array)
            .unwrap()
            .is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn workspace_rejects_external_symlinks_handles_cycles_and_normalizes_relative_root() {
        use std::os::unix::fs::symlink;

        let outside = TempDir::new("outside_sym");
        let outside_file = outside.write("secret.faro", "pub fn secret() {}\n");

        let tmp = TempDir::new("ws_sym");
        tmp.write("ok.faro", "pub fn ok() {}\n");
        tmp.write("sub/inner.faro", "pub fn inner() {}\n");

        // External valid symlink
        symlink(&outside_file, tmp.path.join("ext_link.faro")).expect("valid ext symlink");
        // External broken symlink
        symlink(
            outside.path.join("does_not_exist.faro"),
            tmp.path.join("broken_ext.faro"),
        )
        .expect("broken ext symlink");
        // Internal directory cycle: `sub/loop -> ..`
        symlink(Path::new(".."), tmp.path.join("sub/loop")).expect("cycle symlink");

        let ws = McpWorkspace::new(tmp.path.clone());

        // Directory walk skips external/broken symlinks and does not hang on cycles
        let collected = ws.collect_faro_files().expect("collect with symlinks");
        let names: Vec<&str> = collected.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, vec!["ok.faro", "sub/inner.faro"]);

        // Explicit relative paths through valid or broken external symlinks are rejected
        assert!(matches!(
            ws.normalize_virtual_path("ext_link.faro"),
            Err(ToolError::InvalidParams(_))
        ));
        assert!(matches!(
            ws.normalize_virtual_path("broken_ext.faro"),
            Err(ToolError::InvalidParams(_))
        ));

        // Relative root `.` + non-existent absolute path inside cwd normalizes cleanly
        let cwd = std::env::current_dir().expect("cwd");
        let rel_ws = McpWorkspace::new(PathBuf::from("."));
        let virt_abs = cwd.join("crates/faro-mcp/src/../src/virtual_test.faro");
        let norm = rel_ws
            .normalize_virtual_path(&virt_abs.to_string_lossy())
            .expect("relative root with non-existent virtual path inside root");
        assert_eq!(norm, "crates/faro-mcp/src/virtual_test.faro");
    }

    #[test]
    fn rejects_external_absolute_paths_without_parent_traversal() {
        let outside = TempDir::new("outside_abs");
        let outside_file = outside.write("secret.faro", "pub fn secret() -> u64 { return 1 }\n");
        let outside_str = outside_file.to_string_lossy().into_owned();

        let ws_dir = TempDir::new("ws_abs");
        ws_dir.write("ok.faro", "pub fn ok() -> u64 { return 2 }\n");
        let ws = McpWorkspace::new(ws_dir.path.clone());

        assert!(matches!(
            ws.normalize_virtual_path(&outside_str),
            Err(ToolError::InvalidParams(_))
        ));
        assert!(matches!(
            call_tool(
                &ws,
                "query_audit",
                &Json::obj([("module", Json::Str(outside_str.clone()))])
            ),
            Err(ToolError::InvalidParams(_))
        ));
        assert!(matches!(
            call_tool(
                &ws,
                "blast_radius",
                &Json::obj([
                    ("symbol", Json::Str("secret".into())),
                    ("paths", Json::Array(vec![Json::Str(outside_str.clone())])),
                ])
            ),
            Err(ToolError::InvalidParams(_))
        ));
        assert!(matches!(
            call_tool(
                &ws,
                "run_contracts",
                &Json::obj([
                    ("symbol", Json::Str("secret".into())),
                    ("paths", Json::Array(vec![Json::Str(outside_str.clone())])),
                ])
            ),
            Err(ToolError::InvalidParams(_))
        ));
        assert!(matches!(
            call_tool(
                &ws,
                "speculative_check",
                &Json::obj([(
                    "edits",
                    Json::Array(vec![Json::obj([
                        ("file", Json::Str(outside_str.clone())),
                        ("content", Json::Str("pub fn secret() {}\n".into())),
                    ])])
                )])
            ),
            Err(ToolError::InvalidParams(_))
        ));
        assert!(matches!(
            call_tool(
                &ws,
                "speculative_check",
                &Json::obj([
                    (
                        "edits",
                        Json::Array(vec![Json::obj([
                            ("file", Json::Str("ok.faro".into())),
                            (
                                "content",
                                Json::Str("pub fn ok() -> u64 { return 3 }\n".into())
                            ),
                        ])])
                    ),
                    ("paths", Json::Array(vec![Json::Str(outside_str)])),
                ])
            ),
            Err(ToolError::InvalidParams(_))
        ));
    }

    #[cfg(unix)]
    #[test]
    fn canonicalized_root_symlink_escapes_are_rejected() {
        use std::os::unix::fs::symlink;

        let outside = TempDir::new("outside_canon");
        let outside_file = outside.write("secret.faro", "pub fn secret() -> u64 { return 1 }\n");

        let holder = TempDir::new("canon_holder");
        let real_ws = holder.path.join("real_ws");
        fs::create_dir_all(&real_ws).expect("create real_ws");
        fs::write(real_ws.join("ok.faro"), "pub fn ok() -> u64 { return 1 }\n")
            .expect("write ok.faro");

        symlink(&outside_file, real_ws.join("ext_link.faro")).expect("ext_link symlink");
        symlink(
            outside.path.join("missing.faro"),
            real_ws.join("broken_ext.faro"),
        )
        .expect("broken_ext symlink");
        symlink(&outside.path, real_ws.join("ext_dir")).expect("ext_dir symlink");

        // Workspace root itself is a symlink (simulating `/var` -> `/private/var`).
        let ws_link = holder.path.join("ws_link");
        symlink(&real_ws, &ws_link).expect("ws_link symlink");
        let ws = McpWorkspace::new(ws_link);
        let canon_root = fs::canonicalize(&real_ws).expect("canonicalize real_ws");

        assert_eq!(
            ws.normalize_virtual_path(&canon_root.join("ok.faro").to_string_lossy())
                .unwrap(),
            "ok.faro"
        );
        for escaped in ["ext_link.faro", "broken_ext.faro", "ext_dir/virtual.faro"] {
            let abs_escaped = canon_root.join(escaped).to_string_lossy().into_owned();
            assert!(
                matches!(
                    ws.normalize_virtual_path(&abs_escaped),
                    Err(ToolError::InvalidParams(_))
                ),
                "expected InvalidParams for {abs_escaped}"
            );
        }
        assert!(matches!(
            call_tool(
                &ws,
                "query_audit",
                &Json::obj([(
                    "module",
                    Json::Str(
                        canon_root
                            .join("ext_link.faro")
                            .to_string_lossy()
                            .into_owned()
                    )
                )])
            ),
            Err(ToolError::InvalidParams(_))
        ));
    }

    #[test]
    fn rejects_unknown_keys_in_all_tools_and_edit_items() {
        let tmp = TempDir::new("unknown_keys");
        tmp.write("a.faro", "pub fn a() -> u64 { return 1 }\n");
        let ws = McpWorkspace::new(tmp.path.clone());

        let cases = [
            (
                "query_audit",
                Json::obj([
                    ("module", Json::Str("a.faro".into())),
                    ("showPrivate", Json::Bool(true)),
                ]),
            ),
            (
                "std_lookup",
                Json::obj([("symbol", Json::Str("Vec".into())), ("extra", Json::Int(1))]),
            ),
            (
                "speculative_check",
                Json::obj([
                    ("edits", Json::Array(vec![])),
                    ("path", Json::Array(vec![Json::Str("a.faro".into())])),
                ]),
            ),
            (
                "speculative_check",
                Json::obj([(
                    "edits",
                    Json::Array(vec![Json::obj([
                        ("file", Json::Str("a.faro".into())),
                        (
                            "content",
                            Json::Str("pub fn a() -> u64 { return 2 }\n".into()),
                        ),
                        ("extra", Json::Bool(true)),
                    ])]),
                )]),
            ),
            (
                "speculative_check",
                Json::obj([(
                    "edits",
                    Json::Array(vec![Json::obj([
                        ("file", Json::Str("a.faro".into())),
                        ("start", Json::Int(0)),
                        ("end", Json::Int(1)),
                        ("replacement", Json::Str("x".into())),
                        ("extra", Json::Bool(true)),
                    ])]),
                )]),
            ),
            (
                "blast_radius",
                Json::obj([
                    ("symbol", Json::Str("a".into())),
                    ("path", Json::Array(vec![Json::Str("a.faro".into())])),
                ]),
            ),
            (
                "explain",
                Json::obj([
                    ("code", Json::Str("E_CAP_MISSING".into())),
                    ("verbose", Json::Bool(true)),
                ]),
            ),
            (
                "run_contracts",
                Json::obj([("symbol", Json::Str("a".into())), ("tier", Json::Int(2))]),
            ),
        ];

        for (tool, args) in cases {
            assert!(
                matches!(
                    call_tool(&ws, tool, &args),
                    Err(ToolError::InvalidParams(_))
                ),
                "expected InvalidParams for tool `{tool}` with args {args:?}"
            );
        }
    }
}

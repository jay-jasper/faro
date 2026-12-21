use std::collections::HashSet;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

/// Package artifact kind declared in `[package].kind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackageKind {
    Bin,
    Lib,
    Freestanding,
}

impl PackageKind {
    /// Returns the canonical manifest string representation for this package kind.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Bin => "bin",
            Self::Lib => "lib",
            Self::Freestanding => "freestanding",
        }
    }

    /// Parses a package kind string (`"bin"`, `"lib"`, or `"freestanding"`).
    pub fn parse(s: &str) -> Result<Self, String> {
        match s {
            "bin" => Ok(Self::Bin),
            "lib" => Ok(Self::Lib),
            "freestanding" => Ok(Self::Freestanding),
            other => Err(format!(
                "invalid package kind `{other}` (expected \"bin\", \"lib\", or \"freestanding\")"
            )),
        }
    }
}

/// A local path dependency declared under `[dependencies]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathDep {
    pub name: String,
    pub path: PathBuf,
}

/// Parsed contents of a `faro.toml` manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageManifest {
    pub name: String,
    pub version: String,
    pub kind: PackageKind,
    pub contracts: Option<String>,
    pub verify_elide: bool,
    pub dependencies: Vec<PathDep>,
}

/// A single resolved package in a project dependency graph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedPackage {
    pub root: PathBuf,
    pub manifest: PackageManifest,
    pub src_files: Vec<PathBuf>,
    pub test_files: Vec<PathBuf>,
}

/// Resolved project graph with transitive dependencies ordered topologically before `root_pkg`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedProject {
    pub root_pkg: ResolvedPackage,
    pub deps_topo: Vec<ResolvedPackage>,
}

impl ResolvedProject {
    /// Returns all dependency library `src_files` (excluding each dependency's `src/main.faro`
    /// binary entry point) in topological order followed by `root_pkg.src_files`.
    pub fn all_src_files(&self) -> Vec<PathBuf> {
        let mut files = Vec::new();
        for dep in &self.deps_topo {
            let dep_main = dep.root.join("src").join("main.faro");
            files.extend(dep.src_files.iter().filter(|p| *p != &dep_main).cloned());
        }
        files.extend(self.root_pkg.src_files.iter().cloned());
        files
    }

    /// Returns `all_src_files()` followed by `root_pkg.test_files`.
    pub fn all_test_files(&self) -> Vec<PathBuf> {
        let mut files = self.all_src_files();
        files.extend(self.root_pkg.test_files.iter().cloned());
        files
    }

    /// Returns `root_pkg.src_files` followed by `root_pkg.test_files`.
    pub fn root_fmt_files(&self) -> Vec<PathBuf> {
        let mut files = Vec::new();
        files.extend(self.root_pkg.src_files.iter().cloned());
        files.extend(self.root_pkg.test_files.iter().cloned());
        files
    }
}

/// Returns `true` if `name` matches `[A-Za-z_][A-Za-z0-9_-]*`.
pub fn is_valid_pkg_name(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == '_') {
        return false;
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Section {
    Package,
    Dependencies,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TomlValue {
    Str(String),
    Bool(bool),
    InlineTable(Vec<(String, String)>),
}

struct LineScanner<'a> {
    src: &'a str,
    pos: usize,
    line_no: usize,
}

impl<'a> LineScanner<'a> {
    fn new(src: &'a str, line_no: usize) -> Self {
        Self {
            src,
            pos: 0,
            line_no,
        }
    }

    fn rest(&self) -> &'a str {
        &self.src[self.pos..]
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn bump(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.pos += ch.len_utf8();
        Some(ch)
    }

    fn skip_ws(&mut self) {
        while let Some(ch) = self.peek() {
            if ch == ' ' || ch == '\t' {
                self.bump();
            } else {
                break;
            }
        }
    }

    fn is_eol_or_comment(&mut self) -> bool {
        self.skip_ws();
        matches!(self.peek(), None | Some('#'))
    }

    fn expect_eol_or_comment(&mut self) -> Result<(), String> {
        self.skip_ws();
        match self.peek() {
            None | Some('#') => Ok(()),
            Some(_) => Err(format!(
                "line {}: unexpected trailing content `{}`",
                self.line_no,
                self.rest().trim_end()
            )),
        }
    }

    fn parse_bare_ident(&mut self) -> Result<&'a str, String> {
        let start = self.pos;
        while let Some(ch) = self.peek() {
            if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
                self.bump();
            } else {
                break;
            }
        }
        if self.pos == start {
            return Err(format!("line {}: expected identifier", self.line_no));
        }
        Ok(&self.src[start..self.pos])
    }

    fn parse_section_header(&mut self) -> Result<&'a str, String> {
        if self.bump() != Some('[') {
            return Err(format!("line {}: expected `[`", self.line_no));
        }
        self.skip_ws();
        let name = self.parse_bare_ident()?;
        self.skip_ws();
        if self.bump() != Some(']') {
            return Err(format!(
                "line {}: expected `]` after section `{name}`",
                self.line_no
            ));
        }
        self.expect_eol_or_comment()?;
        Ok(name)
    }

    fn parse_string(&mut self) -> Result<String, String> {
        if self.bump() != Some('"') {
            return Err(format!("line {}: expected `\"`", self.line_no));
        }
        let mut out = String::new();
        while let Some(ch) = self.bump() {
            match ch {
                '"' => return Ok(out),
                '\\' => {
                    let Some(esc) = self.bump() else {
                        return Err(format!(
                            "line {}: unterminated escape sequence in string",
                            self.line_no
                        ));
                    };
                    match esc {
                        '"' => out.push('"'),
                        '\\' => out.push('\\'),
                        'n' => out.push('\n'),
                        't' => out.push('\t'),
                        other => {
                            return Err(format!(
                                "line {}: unsupported escape sequence `\\{other}`",
                                self.line_no
                            ));
                        }
                    }
                }
                other => out.push(other),
            }
        }
        Err(format!(
            "line {}: unterminated string literal",
            self.line_no
        ))
    }

    fn parse_inline_table(&mut self) -> Result<Vec<(String, String)>, String> {
        if self.bump() != Some('{') {
            return Err(format!("line {}: expected `{{`", self.line_no));
        }
        let mut entries: Vec<(String, String)> = Vec::new();
        let mut seen_keys = HashSet::new();
        self.skip_ws();
        loop {
            if self.peek() == Some('}') {
                self.bump();
                return Ok(entries);
            }
            let key = self.parse_bare_ident()?.to_string();
            if !seen_keys.insert(key.clone()) {
                return Err(format!(
                    "line {}: duplicate key `{key}` in inline table",
                    self.line_no
                ));
            }
            self.skip_ws();
            if self.bump() != Some('=') {
                return Err(format!(
                    "line {}: expected `=` after key `{key}` in inline table",
                    self.line_no
                ));
            }
            self.skip_ws();
            if self.peek() != Some('"') {
                return Err(format!(
                    "line {}: expected string value for `{key}` in inline table",
                    self.line_no
                ));
            }
            let val = self.parse_string()?;
            entries.push((key, val));
            self.skip_ws();
            match self.peek() {
                Some(',') => {
                    self.bump();
                    self.skip_ws();
                }
                Some('}') => {
                    self.bump();
                    return Ok(entries);
                }
                _ => {
                    return Err(format!(
                        "line {}: expected `,` or `}}` in inline table",
                        self.line_no
                    ));
                }
            }
        }
    }

    fn parse_value(&mut self) -> Result<TomlValue, String> {
        self.skip_ws();
        match self.peek() {
            Some('"') => self.parse_string().map(TomlValue::Str),
            Some('{') => self.parse_inline_table().map(TomlValue::InlineTable),
            Some('t') | Some('f') => {
                let word = self.parse_bare_ident()?;
                match word {
                    "true" => Ok(TomlValue::Bool(true)),
                    "false" => Ok(TomlValue::Bool(false)),
                    other => Err(format!("line {}: invalid value `{other}`", self.line_no)),
                }
            }
            Some(ch) => Err(format!(
                "line {}: unexpected value starting with `{ch}`",
                self.line_no
            )),
            None => Err(format!("line {}: expected value after `=`", self.line_no)),
        }
    }
}

/// Parses a `faro.toml` manifest using a strict TOML subset.
pub fn parse_manifest(src: &str) -> Result<PackageManifest, String> {
    let src = src.strip_prefix('\u{FEFF}').unwrap_or(src);

    let mut current_section: Option<Section> = None;
    let mut seen_package_section = false;
    let mut seen_deps_section = false;
    let mut seen_pkg_keys: HashSet<String> = HashSet::new();
    let mut seen_dep_keys: HashSet<String> = HashSet::new();

    let mut name: Option<String> = None;
    let mut version: Option<String> = None;
    let mut kind: Option<PackageKind> = None;
    let mut contracts: Option<String> = None;
    let mut verify_elide: Option<bool> = None;
    let mut dependencies: Vec<PathDep> = Vec::new();

    for (idx, raw_line) in src.lines().enumerate() {
        let line_no = idx + 1;
        let mut scanner = LineScanner::new(raw_line, line_no);
        if scanner.is_eol_or_comment() {
            continue;
        }

        if scanner.peek() == Some('[') {
            let section_name = scanner.parse_section_header()?;
            match section_name {
                "package" => {
                    if seen_package_section {
                        return Err(format!("line {line_no}: duplicate `[package]` section"));
                    }
                    seen_package_section = true;
                    current_section = Some(Section::Package);
                }
                "dependencies" => {
                    if seen_deps_section {
                        return Err(format!(
                            "line {line_no}: duplicate `[dependencies]` section"
                        ));
                    }
                    seen_deps_section = true;
                    current_section = Some(Section::Dependencies);
                }
                other => {
                    return Err(format!("line {line_no}: unknown section `[{other}]`"));
                }
            }
            continue;
        }

        let Some(section) = current_section else {
            return Err(format!(
                "line {line_no}: key-value entry outside of `[package]` or `[dependencies]` section"
            ));
        };

        let key = scanner.parse_bare_ident()?.to_string();
        scanner.skip_ws();
        if scanner.bump() != Some('=') {
            return Err(format!("line {line_no}: expected `=` after key `{key}`"));
        }
        let val = scanner.parse_value()?;
        scanner.expect_eol_or_comment()?;

        match section {
            Section::Package => {
                if !seen_pkg_keys.insert(key.clone()) {
                    return Err(format!(
                        "line {line_no}: duplicate key `{key}` in `[package]`"
                    ));
                }
                match key.as_str() {
                    "name" => {
                        let s = expect_string(line_no, &key, val)?;
                        if !is_valid_pkg_name(&s) {
                            return Err(format!(
                                "line {line_no}: invalid package name `{s}` (expected [A-Za-z_][A-Za-z0-9_-]*)"
                            ));
                        }
                        name = Some(s);
                    }
                    "version" => {
                        let s = expect_string(line_no, &key, val)?;
                        if s.is_empty() {
                            return Err(format!("line {line_no}: `version` must not be empty"));
                        }
                        version = Some(s);
                    }
                    "kind" => {
                        let s = expect_string(line_no, &key, val)?;
                        let parsed = PackageKind::parse(&s)
                            .map_err(|msg| format!("line {line_no}: {msg}"))?;
                        kind = Some(parsed);
                    }
                    "contracts" => {
                        let s = expect_string(line_no, &key, val)?;
                        if !matches!(s.as_str(), "pub" | "all" | "none") {
                            return Err(format!(
                                "line {line_no}: invalid `contracts` mode `{s}` (expected \"pub\", \"all\", or \"none\")"
                            ));
                        }
                        contracts = Some(s);
                    }
                    "verify_elide" => {
                        let TomlValue::Bool(b) = val else {
                            return Err(format!(
                                "line {line_no}: expected boolean for `verify_elide`"
                            ));
                        };
                        verify_elide = Some(b);
                    }
                    other => {
                        return Err(format!(
                            "line {line_no}: unknown key `{other}` in `[package]`"
                        ));
                    }
                }
            }
            Section::Dependencies => {
                if !is_valid_pkg_name(&key) {
                    return Err(format!(
                        "line {line_no}: invalid dependency name `{key}` (expected [A-Za-z_][A-Za-z0-9_-]*)"
                    ));
                }
                if !seen_dep_keys.insert(key.clone()) {
                    return Err(format!(
                        "line {line_no}: duplicate dependency `{key}` in `[dependencies]`"
                    ));
                }
                let dep_path = parse_dep_value(line_no, &key, val)?;
                dependencies.push(PathDep {
                    name: key,
                    path: PathBuf::from(dep_path),
                });
            }
        }
    }

    if !seen_package_section {
        return Err("missing required `[package]` section".to_string());
    }
    let name = name.ok_or_else(|| "missing required key `name` in `[package]`".to_string())?;
    let version =
        version.ok_or_else(|| "missing required key `version` in `[package]`".to_string())?;

    Ok(PackageManifest {
        name,
        version,
        kind: kind.unwrap_or(PackageKind::Bin),
        contracts,
        verify_elide: verify_elide.unwrap_or(false),
        dependencies,
    })
}

fn expect_string(line_no: usize, key: &str, val: TomlValue) -> Result<String, String> {
    match val {
        TomlValue::Str(s) => Ok(s),
        _ => Err(format!("line {line_no}: expected string for `{key}`")),
    }
}

fn parse_dep_value(line_no: usize, dep_name: &str, val: TomlValue) -> Result<String, String> {
    match val {
        TomlValue::Str(path) => {
            if path.is_empty() {
                return Err(format!(
                    "line {line_no}: dependency `{dep_name}` path must not be empty"
                ));
            }
            Ok(path)
        }
        TomlValue::InlineTable(entries) => {
            let mut path: Option<String> = None;
            for (k, v) in entries {
                if k == "path" {
                    path = Some(v);
                } else {
                    return Err(format!(
                        "line {line_no}: unknown key `{k}` in dependency `{dep_name}`"
                    ));
                }
            }
            let Some(path) = path else {
                return Err(format!(
                    "line {line_no}: dependency `{dep_name}` table must specify `path = \"...\"`"
                ));
            };
            if path.is_empty() {
                return Err(format!(
                    "line {line_no}: dependency `{dep_name}` path must not be empty"
                ));
            }
            Ok(path)
        }
        TomlValue::Bool(_) => Err(format!(
            "line {line_no}: dependency `{dep_name}` must be a path string or `{{ path = \"...\" }}`"
        )),
    }
}

/// Walks `start_dir` and its ancestors upward looking for `faro.toml`.
pub fn find_manifest_upward(start_dir: &Path) -> Option<PathBuf> {
    let abs_start = if start_dir.is_relative() {
        match env::current_dir() {
            Ok(cwd) => cwd.join(start_dir),
            Err(_) => start_dir.to_path_buf(),
        }
    } else {
        start_dir.to_path_buf()
    };

    for dir in abs_start.ancestors() {
        let candidate = dir.join("faro.toml");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

struct ResolveCtx {
    visiting: Vec<(PathBuf, String)>,
    visited: HashSet<PathBuf>,
    deps_topo: Vec<ResolvedPackage>,
}

/// Resolves a `faro.toml` manifest and its transitive local `path` dependencies.
pub fn resolve_project(manifest_path: &Path) -> Result<ResolvedProject, String> {
    if !manifest_path.is_file() {
        return Err(format!(
            "manifest file does not exist: {}",
            manifest_path.display()
        ));
    }
    let raw_root = manifest_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let canon_root = fs::canonicalize(raw_root).map_err(|err| {
        format!(
            "failed to resolve package directory {}: {err}",
            raw_root.display()
        )
    })?;

    let mut ctx = ResolveCtx {
        visiting: Vec::new(),
        visited: HashSet::new(),
        deps_topo: Vec::new(),
    };

    let root_pkg = resolve_pkg_rec(&canon_root, manifest_path, &mut ctx)?;
    Ok(ResolvedProject {
        root_pkg,
        deps_topo: ctx.deps_topo,
    })
}

fn resolve_pkg_rec(
    canon_root: &Path,
    manifest_path: &Path,
    ctx: &mut ResolveCtx,
) -> Result<ResolvedPackage, String> {
    let raw = fs::read_to_string(manifest_path)
        .map_err(|err| format!("failed to read {}: {err}", manifest_path.display()))?;
    let manifest =
        parse_manifest(&raw).map_err(|err| format!("{}: {err}", manifest_path.display()))?;

    ctx.visiting
        .push((canon_root.to_path_buf(), manifest.name.clone()));

    for dep in &manifest.dependencies {
        let dep_dir = canon_root.join(&dep.path);
        if !dep_dir.is_dir() {
            return Err(format!(
                "package `{}` dependency `{}` directory does not exist: {}",
                manifest.name,
                dep.name,
                dep_dir.display()
            ));
        }
        let dep_manifest = dep_dir.join("faro.toml");
        if !dep_manifest.is_file() {
            return Err(format!(
                "package `{}` dependency `{}` missing manifest: {}",
                manifest.name,
                dep.name,
                dep_manifest.display()
            ));
        }
        let dep_canon = fs::canonicalize(&dep_dir).map_err(|err| {
            format!(
                "failed to resolve dependency `{}` directory {}: {err}",
                dep.name,
                dep_dir.display()
            )
        })?;

        if let Some(pos) = ctx.visiting.iter().position(|(p, _)| p == &dep_canon) {
            let mut chain: Vec<String> = ctx.visiting[pos..]
                .iter()
                .map(|(_, label)| label.clone())
                .collect();
            chain.push(ctx.visiting[pos].1.clone());
            return Err(format!("dependency cycle detected: {}", chain.join(" -> ")));
        }

        if !ctx.visited.contains(&dep_canon) {
            let resolved_dep = resolve_pkg_rec(&dep_canon, &dep_manifest, ctx)?;
            ctx.deps_topo.push(resolved_dep);
        }
    }

    ctx.visiting.pop();
    ctx.visited.insert(canon_root.to_path_buf());

    let src_files = collect_faro_files(&canon_root.join("src"))?;
    let test_files = collect_faro_files(&canon_root.join("tests"))?;

    Ok(ResolvedPackage {
        root: canon_root.to_path_buf(),
        manifest,
        src_files,
        test_files,
    })
}

fn collect_faro_files(dir: &Path) -> Result<Vec<PathBuf>, String> {
    if !dir.exists() {
        return Ok(Vec::new());
    }
    if !dir.is_dir() {
        return Err(format!("expected directory, found file: {}", dir.display()));
    }
    let mut out = Vec::new();
    collect_faro_files_rec(dir, &mut out)?;
    out.sort();
    Ok(out)
}

fn collect_faro_files_rec(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .map_err(|err| format!("failed to read directory {}: {err}", dir.display()))?
        .map(|entry| entry.map(|e| e.path()))
        .collect::<Result<_, _>>()
        .map_err(|err| format!("failed to iterate directory {}: {err}", dir.display()))?;
    entries.sort();
    for path in entries {
        if path.is_dir() {
            collect_faro_files_rec(&path, out)?;
        } else if path.is_file() && path.extension().and_then(|e| e.to_str()) == Some("faro") {
            out.push(path);
        }
    }
    Ok(())
}

/// Scaffolds a new Faro package directory with `faro.toml` and starter `.faro` files.
pub fn scaffold_project(dir: &Path, name: &str, kind: PackageKind) -> Result<Vec<PathBuf>, String> {
    if !is_valid_pkg_name(name) {
        return Err(format!(
            "invalid package name `{name}` (expected [A-Za-z_][A-Za-z0-9_-]*)"
        ));
    }

    let manifest_path = dir.join("faro.toml");
    if manifest_path.exists() {
        return Err(format!(
            "refusing to overwrite existing manifest: {}",
            manifest_path.display()
        ));
    }

    let src_dir = dir.join("src");
    fs::create_dir_all(&src_dir)
        .map_err(|err| format!("failed to create {}: {err}", src_dir.display()))?;

    let mut created = Vec::new();

    let manifest_src = format!(
        "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nkind = \"{}\"\n",
        kind.as_str()
    );
    fs::write(&manifest_path, manifest_src)
        .map_err(|err| format!("failed to write {}: {err}", manifest_path.display()))?;
    created.push(manifest_path);

    match kind {
        PackageKind::Bin => {
            let main_path = src_dir.join("main.faro");
            fs::write(&main_path, BIN_MAIN_TEMPLATE)
                .map_err(|err| format!("failed to write {}: {err}", main_path.display()))?;
            created.push(main_path);

            let tests_dir = dir.join("tests");
            fs::create_dir_all(&tests_dir)
                .map_err(|err| format!("failed to create {}: {err}", tests_dir.display()))?;
            let test_path = tests_dir.join("basic_test.faro");
            fs::write(&test_path, BIN_TEST_TEMPLATE)
                .map_err(|err| format!("failed to write {}: {err}", test_path.display()))?;
            created.push(test_path);
        }
        PackageKind::Lib => {
            let lib_path = src_dir.join("lib.faro");
            fs::write(&lib_path, LIB_SRC_TEMPLATE)
                .map_err(|err| format!("failed to write {}: {err}", lib_path.display()))?;
            created.push(lib_path);

            let tests_dir = dir.join("tests");
            fs::create_dir_all(&tests_dir)
                .map_err(|err| format!("failed to create {}: {err}", tests_dir.display()))?;
            let test_path = tests_dir.join("basic_test.faro");
            fs::write(&test_path, LIB_TEST_TEMPLATE)
                .map_err(|err| format!("failed to write {}: {err}", test_path.display()))?;
            created.push(test_path);
        }
        PackageKind::Freestanding => {
            let lib_path = src_dir.join("lib.faro");
            fs::write(&lib_path, FREESTANDING_SRC_TEMPLATE)
                .map_err(|err| format!("failed to write {}: {err}", lib_path.display()))?;
            created.push(lib_path);
        }
    }

    Ok(created)
}

const BIN_MAIN_TEMPLATE: &str = "\
pub fn add(a: i64, b: i64) -> i64 {
    return a + b
}

pub fn main() {
    let _ = add(20, 22)
}
";

const BIN_TEST_TEMPLATE: &str = "\
@test
fn test_add() {
    assert(add(20, 22) == 42)
}
";

const LIB_SRC_TEMPLATE: &str = "\
@repr(C)
pub struct Counter {
    pub value: i64,
}

pub fn increment(inout c: Counter, delta: i64) -> i64
contract {
    require delta >= 0
    ensure result == old(c.value) + delta
} {
    c.value = c.value + delta
    return c.value
}
";

const LIB_TEST_TEMPLATE: &str = "\
@test
fn test_increment() {
    let mut c = Counter(value: 10)
    let next = increment(inout c, 5)
    assert(next == 15)
    assert(c.value == 15)
}
";

const FREESTANDING_SRC_TEMPLATE: &str = "\
@repr(C)
pub struct StatusRegs {
    pub ctrl: Volatile<u8>,
    _reserved: [u8; 3],
    pub status: Volatile<u8>,
}

comptime { assert(size_of(StatusRegs) == 5) }

static TICKS: Atomic<u64> = Atomic.new(0)

@interrupt
pub fn timer_isr() uses [Global] {
    TICKS.fetch_add(1, Ordering.Relaxed)
}

@export(\"C\")
pub fn read_ticks() -> u64 uses [Global] {
    return TICKS.load(Ordering.Acquire)
}
";

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(prefix: &str) -> Self {
            let pid = std::process::id();
            let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let path = env::temp_dir().join(format!("faro_pkg_test_{prefix}_{pid}_{seq}"));
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }

        fn write(&self, rel: &str, content: &str) -> PathBuf {
            let full = self.path.join(rel);
            if let Some(parent) = full.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::write(&full, content).unwrap();
            full
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn parse_valid_manifest_all_fields_and_deps() {
        let src = r#"
# Package metadata
[package]
name = "my_app-1" # inline comment
version = "0.2.0"
kind = "lib"
contracts = "all"
verify_elide = true

[dependencies]
math = { path = "../pkg_math" }
util = "../pkg_util" # shorthand path with # inside? no, outside quotes
hash_note = { path = "dir#with#hash/sub\"quoted\"\t\n" }
"#;
        let m = parse_manifest(src).unwrap();
        assert_eq!(m.name, "my_app-1");
        assert_eq!(m.version, "0.2.0");
        assert_eq!(m.kind, PackageKind::Lib);
        assert_eq!(m.contracts.as_deref(), Some("all"));
        assert!(m.verify_elide);
        assert_eq!(
            m.dependencies,
            vec![
                PathDep {
                    name: "math".to_string(),
                    path: PathBuf::from("../pkg_math"),
                },
                PathDep {
                    name: "util".to_string(),
                    path: PathBuf::from("../pkg_util"),
                },
                PathDep {
                    name: "hash_note".to_string(),
                    path: PathBuf::from("dir#with#hash/sub\"quoted\"\t\n"),
                },
            ]
        );
    }

    #[test]
    fn parse_manifest_defaults_kind_and_verify_elide() {
        let src = r#"
[package]
name = "hello"
version = "0.1.0"
"#;
        let m = parse_manifest(src).unwrap();
        assert_eq!(m.kind, PackageKind::Bin);
        assert_eq!(m.contracts, None);
        assert!(!m.verify_elide);
        assert!(m.dependencies.is_empty());
    }

    #[test]
    fn parse_manifest_reports_line_numbered_errors() {
        let cases = [
            (
                "[package]\nname = \"ok\"\nversion = \"0.1.0\"\nextra = \"bad\"\n",
                "line 4:",
            ),
            (
                "[package]\nname = \"ok\"\nversion = \"0.1.0\"\nkind = \"wasm\"\n",
                "line 4:",
            ),
            (
                "[package]\nname = \"ok\"\nversion = \"0.1.0\"\ncontracts = \"strict\"\n",
                "line 4:",
            ),
            (
                "[package]\nname = \"1bad\"\nversion = \"0.1.0\"\n",
                "line 2:",
            ),
            (
                "[package]\nname = \"ok\"\nname = \"dup\"\nversion = \"0.1.0\"\n",
                "line 3:",
            ),
            (
                "[unknown]\nfoo = \"bar\"\n",
                "line 1:",
            ),
            (
                "name = \"outside\"\n",
                "line 1:",
            ),
            (
                "[package]\nname = \"ok\"\nversion = \"0.1.0\"\n[dependencies]\na = { git = \"https://example.com\" }\n",
                "line 5:",
            ),
            (
                "[package]\nname = \"ok\"\nversion = \"0.1.0\"\nverify_elide = \"true\"\n",
                "line 4:",
            ),
        ];

        for (src, expected_prefix) in cases {
            let err = parse_manifest(src).expect_err(&format!("expected error for:\n{src}"));
            assert!(
                err.contains(expected_prefix),
                "expected `{expected_prefix}` in `{err}`"
            );
        }
    }

    #[test]
    fn find_manifest_upward_discovers_nearest_ancestor() {
        let tmp = TempDir::new("upward");
        let root_manifest = tmp.write(
            "faro.toml",
            "[package]\nname = \"root\"\nversion = \"0.1.0\"\n",
        );
        let nested_dir = tmp.path.join("src/deep/mod");
        fs::create_dir_all(&nested_dir).unwrap();

        assert_eq!(
            find_manifest_upward(&nested_dir),
            Some(root_manifest.clone())
        );

        let sub_pkg_manifest = tmp.write(
            "sub/faro.toml",
            "[package]\nname = \"sub\"\nversion = \"0.1.0\"\n",
        );
        let sub_nested = tmp.path.join("sub/src");
        fs::create_dir_all(&sub_nested).unwrap();
        assert_eq!(find_manifest_upward(&sub_nested), Some(sub_pkg_manifest));

        let outside = TempDir::new("no_manifest");
        assert_eq!(find_manifest_upward(&outside.path), None);
    }

    #[test]
    fn resolve_project_handles_diamond_dependencies_in_topological_order() {
        let tmp = TempDir::new("diamond");
        tmp.write(
            "d/faro.toml",
            "[package]\nname = \"pkg_d\"\nversion = \"0.1.0\"\nkind = \"lib\"\n",
        );
        tmp.write("d/src/d.faro", "pub fn d_val() -> i64 { return 1 }\n");

        tmp.write(
            "b/faro.toml",
            "[package]\nname = \"pkg_b\"\nversion = \"0.1.0\"\nkind = \"lib\"\n\n[dependencies]\nd = { path = \"../d\" }\n",
        );
        tmp.write(
            "b/src/b.faro",
            "pub fn b_val() -> i64 { return d_val() + 1 }\n",
        );

        tmp.write(
            "c/faro.toml",
            "[package]\nname = \"pkg_c\"\nversion = \"0.1.0\"\nkind = \"lib\"\n\n[dependencies]\nd = \"../d\"\n",
        );
        tmp.write(
            "c/src/c.faro",
            "pub fn c_val() -> i64 { return d_val() + 2 }\n",
        );

        let a_manifest = tmp.write(
            "a/faro.toml",
            "[package]\nname = \"pkg_a\"\nversion = \"0.1.0\"\nkind = \"bin\"\n\n[dependencies]\nb = { path = \"../b\" }\nc = { path = \"../c\" }\n",
        );
        tmp.write(
            "a/src/main.faro",
            "pub fn main() { let _ = b_val() + c_val() }\n",
        );
        tmp.write("a/tests/a_test.faro", "@test\nfn t() { assert(true) }\n");
        // Dependency tests must not leak into root's all_test_files().
        tmp.write("b/tests/b_test.faro", "@test\nfn tb() { assert(true) }\n");

        let resolved = resolve_project(&a_manifest).unwrap();
        let dep_names: Vec<&str> = resolved
            .deps_topo
            .iter()
            .map(|p| p.manifest.name.as_str())
            .collect();
        assert_eq!(dep_names, vec!["pkg_d", "pkg_b", "pkg_c"]);
        assert_eq!(resolved.root_pkg.manifest.name, "pkg_a");

        let all_src: Vec<String> = resolved
            .all_src_files()
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(all_src, vec!["d.faro", "b.faro", "c.faro", "main.faro"]);

        let all_tests: Vec<String> = resolved
            .all_test_files()
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            all_tests,
            vec!["d.faro", "b.faro", "c.faro", "main.faro", "a_test.faro"]
        );

        let root_fmt: Vec<String> = resolved
            .root_fmt_files()
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(root_fmt, vec!["main.faro", "a_test.faro"]);
    }

    #[test]
    fn resolve_project_excludes_dependency_src_main_faro_from_all_src_files() {
        let tmp = TempDir::new("dep_bin_main");
        tmp.write(
            "dep/faro.toml",
            "[package]\nname = \"dep_tool\"\nversion = \"0.1.0\"\nkind = \"bin\"\n",
        );
        tmp.write("dep/src/lib.faro", "pub fn helper() -> i64 { return 7 }\n");
        tmp.write("dep/src/main.faro", "pub fn main() {}\n");

        let app_manifest = tmp.write(
            "app/faro.toml",
            "[package]\nname = \"app_tool\"\nversion = \"0.1.0\"\nkind = \"bin\"\n\n[dependencies]\ndep_tool = { path = \"../dep\" }\n",
        );
        tmp.write("app/src/main.faro", "pub fn main() { let _ = helper() }\n");

        let resolved = resolve_project(&app_manifest).unwrap();
        let all_src: Vec<String> = resolved
            .all_src_files()
            .iter()
            .map(|p| {
                let pkg = p
                    .parent()
                    .and_then(|s| s.parent())
                    .and_then(|d| d.file_name())
                    .unwrap()
                    .to_string_lossy();
                let file = p.file_name().unwrap().to_string_lossy();
                format!("{pkg}/{file}")
            })
            .collect();
        assert_eq!(all_src, vec!["dep/lib.faro", "app/main.faro"]);
    }

    #[test]
    fn resolve_project_detects_dependency_cycles() {
        let tmp = TempDir::new("cycle");
        let a_manifest = tmp.write(
            "a/faro.toml",
            "[package]\nname = \"pkg_a\"\nversion = \"0.1.0\"\n\n[dependencies]\nb = { path = \"../b\" }\n",
        );
        tmp.write(
            "b/faro.toml",
            "[package]\nname = \"pkg_b\"\nversion = \"0.1.0\"\n\n[dependencies]\na = { path = \"../a\" }\n",
        );

        let err = resolve_project(&a_manifest).unwrap_err();
        assert!(
            err.contains("dependency cycle detected: pkg_a -> pkg_b -> pkg_a"),
            "unexpected cycle error: {err}"
        );

        let self_manifest = tmp.write(
            "self_dep/faro.toml",
            "[package]\nname = \"pkg_self\"\nversion = \"0.1.0\"\n\n[dependencies]\nself_ref = { path = \".\" }\n",
        );
        let self_err = resolve_project(&self_manifest).unwrap_err();
        assert!(
            self_err.contains("dependency cycle detected: pkg_self -> pkg_self"),
            "unexpected self-cycle error: {self_err}"
        );
    }

    #[test]
    fn scaffold_project_creates_all_kinds_and_refuses_overwrite() {
        let tmp = TempDir::new("scaffold");

        let bin_dir = tmp.path.join("my_bin");
        let bin_files = scaffold_project(&bin_dir, "my_bin", PackageKind::Bin).unwrap();
        assert_eq!(bin_files.len(), 3);
        let bin_resolved = resolve_project(&bin_dir.join("faro.toml")).unwrap();
        assert_eq!(bin_resolved.root_pkg.manifest.kind, PackageKind::Bin);
        assert_eq!(bin_resolved.root_pkg.src_files.len(), 1);
        assert_eq!(bin_resolved.root_pkg.test_files.len(), 1);

        let overwrite_err = scaffold_project(&bin_dir, "my_bin", PackageKind::Bin).unwrap_err();
        assert!(overwrite_err.contains("refusing to overwrite"));

        let lib_dir = tmp.path.join("my_lib");
        let lib_files = scaffold_project(&lib_dir, "my_lib", PackageKind::Lib).unwrap();
        assert_eq!(lib_files.len(), 3);
        let lib_resolved = resolve_project(&lib_dir.join("faro.toml")).unwrap();
        assert_eq!(lib_resolved.root_pkg.manifest.kind, PackageKind::Lib);
        assert_eq!(lib_resolved.root_pkg.src_files.len(), 1);
        assert_eq!(lib_resolved.root_pkg.test_files.len(), 1);

        let free_dir = tmp.path.join("my_fw");
        let free_files = scaffold_project(&free_dir, "my_fw", PackageKind::Freestanding).unwrap();
        assert_eq!(free_files.len(), 2);
        let free_resolved = resolve_project(&free_dir.join("faro.toml")).unwrap();
        assert_eq!(
            free_resolved.root_pkg.manifest.kind,
            PackageKind::Freestanding
        );
        assert_eq!(free_resolved.root_pkg.src_files.len(), 1);
        assert!(free_resolved.root_pkg.test_files.is_empty());

        assert!(scaffold_project(&tmp.path.join("bad"), "1bad", PackageKind::Bin).is_err());
    }
}

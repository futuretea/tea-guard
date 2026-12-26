pub mod c_cpp;
pub mod csharp;
pub mod go;
pub mod jvm;
pub mod python;
pub mod rust;
pub mod scripting;
pub mod swift;
pub mod syntax;
pub mod typescript;

pub use jvm::java;
pub use syntax as metrics;
pub use syntax::{tree_sitter_language, ParsedFile};

use crate::config::LanguagesConfig;
use crate::lang::c_cpp::{CCppAdapter, CCppResolverConfig};
use crate::lang::csharp::{CSharpAdapter, CSharpResolverConfig};
use crate::lang::go::{GoAdapter, GoResolverConfig};
use crate::lang::jvm::JvmResolverConfig;
use crate::lang::python::{PyResolverConfig, PythonAdapter};
use crate::lang::rust::{RustAdapter, RustResolverConfig};
use crate::lang::scripting::lua::LuaResolverConfig;
use crate::lang::scripting::php::PhpResolverConfig;
use crate::lang::scripting::ruby::RubyResolverConfig;
use crate::lang::swift::SwiftResolverConfig;
use crate::lang::syntax::{parse_tree, TsResolverConfig};
use crate::lang::typescript::TypeScriptAdapter;
use crate::model::{normalize_rel_path, AppError, FileSnapshot, FunctionMetric, Language};
use rayon::prelude::*;
use std::collections::HashSet;
use std::path::Path;

#[derive(Debug, Default)]
pub struct ResolverContext {
    pub(crate) scanned_files: HashSet<String>,
    pub(crate) ts: TsResolverConfig,
    pub(crate) go: GoResolverConfig,
    pub(crate) py: PyResolverConfig,
    pub(crate) rust: RustResolverConfig,
    pub(crate) jvm: JvmResolverConfig,
    pub(crate) swift: SwiftResolverConfig,
    pub(crate) php: PhpResolverConfig,
    pub(crate) ruby: RubyResolverConfig,
    pub(crate) csharp: CSharpResolverConfig,
    pub(crate) c_cpp: CCppResolverConfig,
    pub(crate) lua: LuaResolverConfig,
}

impl ResolverContext {
    pub fn build(
        repo_root: &Path,
        files: &[FileSnapshot],
        cfg: &LanguagesConfig,
    ) -> Result<Self, AppError> {
        let scanned_files: HashSet<String> = files
            .iter()
            .map(|f| normalize_rel_path(&f.rel_path))
            .collect();
        let ts = TsResolverConfig::load(repo_root, &scanned_files, &cfg.typescript)?;
        let go = GoResolverConfig::load(repo_root, &scanned_files, &cfg.go)?;
        let py = PyResolverConfig::load(&cfg.python);
        let rust = RustResolverConfig::build(&scanned_files);
        let jvm = JvmResolverConfig::build(files, &cfg.java, &cfg.kotlin, &cfg.scala);
        let swift = SwiftResolverConfig::build(&scanned_files, &cfg.swift);
        let php = PhpResolverConfig::load(repo_root, files, &cfg.php)?;
        let ruby = RubyResolverConfig::load(&cfg.ruby);
        let csharp = CSharpResolverConfig::build(files);
        let c_cpp = CCppResolverConfig::build(&scanned_files, &cfg.c, &cfg.cpp);
        let lua = LuaResolverConfig::load(&cfg.lua);
        Ok(Self {
            scanned_files,
            ts,
            go,
            py,
            rust,
            jvm,
            swift,
            php,
            ruby,
            csharp,
            c_cpp,
            lua,
        })
    }
}

pub trait LanguageAdapter: Send + Sync {
    fn tree_sitter_language(&self, lang: Language) -> tree_sitter::Language;
    fn parse_file(
        &self,
        file: &FileSnapshot,
        lang: Language,
        ctx: &ResolverContext,
    ) -> ParsedFile;
}

type ParseFn = fn(&FileSnapshot, Language, &ResolverContext) -> ParsedFile;

const PARSE_TABLE: &[(Language, ParseFn)] = &[
    (Language::TypeScript, |f, l, c| TypeScriptAdapter.parse_file(f, l, c)),
    (Language::Tsx, |f, l, c| TypeScriptAdapter.parse_file(f, l, c)),
    (Language::JavaScript, |f, l, c| TypeScriptAdapter.parse_file(f, l, c)),
    (Language::Jsx, |f, l, c| TypeScriptAdapter.parse_file(f, l, c)),
    (Language::Go, |f, l, c| GoAdapter.parse_file(f, l, c)),
    (Language::Python, |f, l, c| PythonAdapter.parse_file(f, l, c)),
    (Language::Rust, |f, l, c| RustAdapter.parse_file(f, l, c)),
    (Language::Java, |f, l, c| jvm::java::parse_file(f, l, &c.jvm, &c.scanned_files)),
    (Language::Kotlin, |f, l, c| jvm::kotlin::parse_file(f, l, &c.jvm, &c.scanned_files)),
    (Language::Scala, |f, l, c| jvm::scala::parse_file(f, l, &c.jvm, &c.scanned_files)),
    (Language::Swift, |f, l, c| swift::parse_file(f, l, &c.swift)),
    (Language::Php, |f, l, c| scripting::php::parse_file(f, l, &c.php, &c.scanned_files)),
    (Language::Ruby, |f, l, c| scripting::ruby::parse_file(f, l, &c.ruby, &c.scanned_files)),
    (Language::CSharp, |f, l, c| CSharpAdapter.parse_file(f, l, c)),
    (Language::C, |f, l, c| CCppAdapter.parse_file(f, l, c)),
    (Language::Cpp, |f, l, c| CCppAdapter.parse_file(f, l, c)),
    (Language::Lua, |f, l, c| scripting::lua::parse_file(f, l, &c.lua, &c.scanned_files)),
];

pub fn parse_file(file: &FileSnapshot, ctx: &ResolverContext) -> Option<ParsedFile> {
    let lang = Language::from_path(&file.rel_path)?;
    let parser = PARSE_TABLE
        .iter()
        .find_map(|&(l, f)| (l == lang).then_some(f))?;
    Some(parser(file, lang, ctx))
}

pub fn parse_all(files: &[FileSnapshot], ctx: &ResolverContext) -> Vec<ParsedFile> {
    let mut parsed: Vec<ParsedFile> = files
        .par_iter()
        .filter_map(|f| parse_file(f, ctx))
        .collect();
    parsed.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    parsed
}

/// Free independent syntax trees in parallel instead of tearing down a large repository serially.
pub(crate) fn drop_parsed_files(files: Vec<ParsedFile>) {
    files.into_par_iter().for_each(drop);
}

type ExtractFn = fn(tree_sitter::Node<'_>, &str) -> Vec<FunctionMetric>;

const EXTRACT_FN_TABLE: &[(Language, ExtractFn)] = &[
    (Language::TypeScript, typescript::extract_functions),
    (Language::Tsx, typescript::extract_functions),
    (Language::JavaScript, typescript::extract_functions),
    (Language::Jsx, typescript::extract_functions),
    (Language::Go, go::extract_functions),
    (Language::Python, python::extract_functions),
    (Language::Rust, rust::extract_functions),
    (Language::Java, jvm::java::extract_functions),
    (Language::Kotlin, jvm::kotlin::extract_functions),
    (Language::Scala, jvm::scala::extract_functions),
    (Language::Swift, swift::extract_functions),
    (Language::Php, scripting::php::extract_functions),
    (Language::Ruby, scripting::ruby::extract_functions),
    (Language::CSharp, csharp::extract_functions),
    (Language::C, c_cpp::extract_functions),
    (Language::Cpp, c_cpp::extract_functions),
    (Language::Lua, scripting::lua::extract_functions),
];

pub fn extract_functions_from_str(rel_path: &str, content: &str) -> Vec<FunctionMetric> {
    let Some(lang) = Language::from_path(rel_path) else {
        return Vec::new();
    };
    let tree = parse_tree(lang, content);
    let root = tree.root_node();
    EXTRACT_FN_TABLE
        .iter()
        .find_map(|&(l, f)| (l == lang).then_some(f))
        .map(|f| f(root, content))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::scan_repo;
    use crate::model::ImportTarget;
    use std::path::PathBuf;

    fn fixture_dir(sub: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/lang")
            .join(sub)
    }

    #[test]
    fn typescript_resolves_tsconfig_aliases_relative_imports_symbols_and_blind_spots() {
        let root = fixture_dir("ts");
        let files = scan_repo(&root, &[]).unwrap();
        let ctx = ResolverContext::build(&root, &files, &LanguagesConfig::default()).unwrap();
        let parsed = parse_all(&files, &ctx);

        let main = parsed
            .iter()
            .find(|p| p.rel_path == "src/app/main.ts")
            .expect("main.ts should be parsed");

        // Alias @/utils/helper -> src/utils/helper.ts
        assert!(main.imports.iter().any(|e| {
            e.target == ImportTarget::InternalFile("src/utils/helper.ts".into())
                && e.raw_specifier == "@/utils/helper"
        }));
        // Relative parent ../utils/helper marked as relative parent
        assert!(main.imports.iter().any(|e| {
            e.target == ImportTarget::InternalFile("src/utils/helper.ts".into())
                && e.is_relative_parent
        }));
        // Type-only import flagged
        assert!(main.imports.iter().any(|e| e.is_type_only));
        // External named symbol extraction
        assert!(main.imports.iter().any(|e| {
            e.target == ImportTarget::External("zod".into()) && e.symbols.contains(&"z".to_string())
        }));
        // Dynamic import(expr) recorded as unresolved blind spot (P3)
        assert!(!main.unresolved_imports.is_empty());
        // Function metrics + cyclomatic complexity > 1 for branching function
        let fn_metric = main
            .functions
            .iter()
            .find(|f| f.name == "compute")
            .expect("compute function should be extracted");
        assert!(fn_metric.cyclomatic >= 3);
        // Comment extraction
        assert!(main
            .comments
            .iter()
            .any(|c| c.text.contains("tea-guard:ignore")));
    }

    #[test]
    fn go_resolves_gomod_packages_external_test_pkg_and_dot_import_blind_spot() {
        let root = fixture_dir("go");
        let files = scan_repo(&root, &[]).unwrap();
        let ctx = ResolverContext::build(&root, &files, &LanguagesConfig::default()).unwrap();
        let parsed = parse_all(&files, &ctx);

        let svc = parsed
            .iter()
            .find(|p| p.rel_path == "internal/svc/svc.go")
            .expect("svc.go should be parsed");
        assert!(svc.imports.iter().any(|e| {
            e.target == ImportTarget::InternalPackage("internal/db".into())
                && e.from_pkg.as_deref() == Some("internal/svc")
                && !e.is_external_test_pkg
        }));
        assert!(svc
            .imports
            .iter()
            .any(|e| e.target == ImportTarget::External("github.com/foo/bar".into())));
        assert!(
            !svc.unresolved_imports.is_empty(),
            "Go dot-import should be recorded as unresolved blind spot"
        );

        let svc_test = parsed
            .iter()
            .find(|p| p.rel_path == "internal/svc/svc_test.go")
            .expect("svc_test.go should be parsed");
        assert!(svc_test.imports.iter().all(|e| e.is_external_test_pkg));
    }

    #[test]
    fn python_resolves_relative_imports_named_symbols_and_blind_spots() {
        let root = fixture_dir("py");
        let files = scan_repo(&root, &[]).unwrap();
        let ctx = ResolverContext::build(&root, &files, &LanguagesConfig::default()).unwrap();
        let parsed = parse_all(&files, &ctx);

        let handler = parsed
            .iter()
            .find(|p| p.rel_path == "pkg/api/handler.py")
            .expect("handler.py should be parsed");
        assert!(handler.imports.iter().any(|e| {
            e.target == ImportTarget::InternalFile("pkg/core/util.py".into())
                && e.is_relative_parent
        }));
        assert!(handler.imports.iter().any(|e| {
            e.target == ImportTarget::External("external_lib".into())
                && e.symbols.contains(&"secret_fn".to_string())
        }));
        assert!(
            handler.unresolved_imports.len() >= 2,
            "star import and dynamic __import__ should be recorded as unresolved blind spots"
        );
    }

    #[test]
    fn typescript_tsconfig_extends_esm_remap_reexport_and_require() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("src/core")).unwrap();
        std::fs::write(
            root.join("tsconfig.base.json"),
            r#"{ /* base */ "compilerOptions": { "baseUrl": ".", "paths": { "@core/*": ["./src/core/*",], }, }, }"#,
        )
        .unwrap();
        std::fs::write(
            root.join("tsconfig.json"),
            r#"{ "extends": "./tsconfig.base", "compilerOptions": {} }"#,
        )
        .unwrap();
        std::fs::write(
            root.join("src/core/util.ts"),
            "export const add = (a: number, b: number) => a + b;\nexport type Opts = { ok: boolean };\n",
        )
        .unwrap();
        std::fs::write(
            root.join("src/index.ts"),
            r#"import { type Opts } from "@core/util.js";
export { add } from "./core/util.js";
const req = require("./core/util");
const dyn = require(procName);
const missing = require("@core/nope"); // inline comment
export const run = (o: Opts) => (o.ok ? req.add(1, 2) : dyn);
"#,
        )
        .unwrap();

        let files = scan_repo(root, &[]).unwrap();
        let ctx = ResolverContext::build(root, &files, &LanguagesConfig::default()).unwrap();
        let parsed = parse_all(&files, &ctx);
        let idx = parsed.iter().find(|p| p.rel_path == "src/index.ts").unwrap();

        assert!(idx.imports.iter().any(|e| {
            e.target == ImportTarget::InternalFile("src/core/util.ts".into())
                && e.raw_specifier == "@core/util.js"
                && e.is_type_only
                && e.symbols.contains(&"Opts".to_string())
        }));
        assert!(idx.imports.iter().any(|e| {
            e.target == ImportTarget::InternalFile("src/core/util.ts".into())
                && e.raw_specifier == "./core/util.js"
                && e.symbols.contains(&"add".to_string())
        }));
        assert!(idx.imports.iter().any(|e| {
            e.target == ImportTarget::InternalFile("src/core/util.ts".into())
                && e.raw_specifier == "./core/util"
        }));
        assert_eq!(idx.unresolved_imports.len(), 2);
        assert!(idx.comments.iter().any(|c| c.is_inline && c.text.contains("inline comment")));
        assert!(idx.functions.iter().any(|f| f.name == "run" && f.cyclomatic == 2));
    }

    #[test]
    fn go_work_and_python_source_roots_and_extract_functions_from_str() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("svc/a")).unwrap();
        std::fs::create_dir_all(root.join("src/app")).unwrap();
        std::fs::write(root.join("go.work"), "go 1.22\nuse (\n\t./svc\n)\n").unwrap();
        std::fs::write(root.join("svc/go.mod"), "module example.com/svc\n").unwrap();
        std::fs::write(
            root.join("svc/a/a.go"),
            "package a\nimport \"example.com/svc/a\"\nfunc F(x int) int {\n\tif x > 0 && x < 5 {\n\t\treturn x\n\t}\n\treturn 0\n}\n",
        )
        .unwrap();
        std::fs::write(root.join("src/app/lib.py"), "def ping():\n    return 1\n").unwrap();
        std::fs::write(
            root.join("src/app/main.py"),
            "import importlib\nfrom app.lib import (\n    ping,\n)\nmod = importlib.import_module(\"app.lib\")\ndyn = importlib.import_module(target)\n",
        )
        .unwrap();

        let files = scan_repo(root, &[]).unwrap();
        let ctx = ResolverContext::build(root, &files, &LanguagesConfig::default()).unwrap();
        let parsed = parse_all(&files, &ctx);

        let go_a = parsed.iter().find(|p| p.rel_path == "svc/a/a.go").unwrap();
        assert!(go_a.imports.iter().any(|e| e.target == ImportTarget::InternalPackage("svc/a".into())));

        let py_main = parsed.iter().find(|p| p.rel_path == "src/app/main.py").unwrap();
        assert_eq!(
            py_main.imports.iter().filter(|e| e.target == ImportTarget::InternalFile("src/app/lib.py".into())).count(),
            2
        );
        assert_eq!(py_main.unresolved_imports.len(), 1);

        let fns_ts = extract_functions_from_str("a.ts", "function f(a: boolean) { return a ? 1 : 2; }");
        assert_eq!(fns_ts.len(), 1);
        assert_eq!(fns_ts[0].cyclomatic, 2);
        let fns_go = extract_functions_from_str("a.go", "package p\nfunc g(a bool) { if a {} }");
        assert_eq!(fns_go.len(), 1);
        assert_eq!(fns_go[0].cyclomatic, 2);
        let fns_py = extract_functions_from_str("a.py", "def h(a, b):\n    if a or b:\n        return 1\n    return 0\n");
        assert_eq!(fns_py.len(), 1);
        assert_eq!(fns_py[0].cyclomatic, 3);
    }

    #[test]
    fn go_mod_local_replace_resolves_internal_package_and_ignores_remote_or_escaping_replace() {
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("ext.go"), "package ext\n").unwrap();

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("third_party/yaml.v3")).unwrap();
        std::fs::create_dir_all(root.join("third_party/clip/sub")).unwrap();
        std::fs::write(
            root.join("go.mod"),
            concat!(
                "module example.com/app\n\n",
                "replace gopkg.in/yaml.v3 => ./third_party/yaml.v3\n",
                "replace (\n",
                "  github.com/atotto/clipboard v0.1.4 => ./third_party/clip // comment\n",
                "  example.com/remote => github.com/fork/remote v1.0.0\n",
                "  example.com/escape => ../outside\n",
                ")\n"
            ),
        )
        .unwrap();
        std::fs::write(root.join("third_party/yaml.v3/yaml.go"), "package yaml\n").unwrap();
        std::fs::write(root.join("third_party/clip/sub/clip.go"), "package sub\n").unwrap();
        std::fs::write(
            root.join("main.go"),
            concat!(
                "package main\n",
                "import (\n",
                "  \"gopkg.in/yaml.v3\"\n",
                "  \"github.com/atotto/clipboard/sub\"\n",
                "  \"example.com/remote\"\n",
                "  \"example.com/escape\"\n",
                ")\n",
            ),
        )
        .unwrap();

        let files = scan_repo(root, &[]).unwrap();
        let ctx = ResolverContext::build(root, &files, &LanguagesConfig::default()).unwrap();
        let parsed = parse_all(&files, &ctx);
        let main = parsed.iter().find(|p| p.rel_path == "main.go").unwrap();
        assert!(main.imports.iter().any(|e| e.target == ImportTarget::InternalPackage("third_party/yaml.v3".into())));
        assert!(main.imports.iter().any(|e| e.target == ImportTarget::InternalPackage("third_party/clip/sub".into())));
        assert!(main.imports.iter().any(|e| e.target == ImportTarget::External("example.com/remote".into())));
        assert!(main.imports.iter().any(|e| e.target == ImportTarget::External("example.com/escape".into())));
    }

    #[test]
    fn go_work_replace_overrides_go_mod_and_supports_parent_dotdot() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("third_party/yaml.v3")).unwrap();
        std::fs::create_dir_all(root.join("override_yaml")).unwrap();
        std::fs::create_dir_all(root.join("svc")).unwrap();
        std::fs::write(
            root.join("go.mod"),
            "module example.com/app\nreplace gopkg.in/yaml.v3 => ./third_party/yaml.v3\n",
        )
        .unwrap();
        std::fs::write(root.join("third_party/yaml.v3/yaml.go"), "package yaml\n").unwrap();
        std::fs::write(root.join("override_yaml/yaml.go"), "package yaml\n").unwrap();
        std::fs::write(root.join("main.go"), "package main\nimport \"gopkg.in/yaml.v3\"\n").unwrap();
        std::fs::write(
            root.join("svc/go.mod"),
            "module example.com/svc\nreplace example.com/root => ..\n",
        )
        .unwrap();
        std::fs::write(root.join("svc/s.go"), "package svc\nimport \"example.com/root\"\n").unwrap();
        std::fs::write(
            root.join("go.work"),
            "go 1.22\nuse (\n  .\n  ./svc\n)\nreplace gopkg.in/yaml.v3 => ./override_yaml\n",
        )
        .unwrap();

        let files = scan_repo(root, &[]).unwrap();
        let ctx = ResolverContext::build(root, &files, &LanguagesConfig::default()).unwrap();
        let parsed = parse_all(&files, &ctx);
        let main = parsed.iter().find(|p| p.rel_path == "main.go").unwrap();
        assert!(
            main.imports.iter().any(|e| e.target == ImportTarget::InternalPackage("override_yaml".into())),
            "go.work replace must override go.mod replace: {:?}",
            main.imports
        );
        let svc = parsed.iter().find(|p| p.rel_path == "svc/s.go").unwrap();
        assert!(
            svc.imports.iter().any(|e| e.target == ImportTarget::InternalPackage(".".into())),
            "replace => .. from svc/go.mod should resolve to root '.': {:?}",
            svc.imports
        );
    }
}

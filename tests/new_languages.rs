mod common;

use std::fs;
use std::path::Path;
use tea_guard::config::LanguagesConfig;
use tea_guard::fs::scan_repo;
use tea_guard::lang::{extract_functions_from_str, parse_all, ResolverContext};
use tea_guard::model::{is_test_path, ImportTarget};
use tempfile::TempDir;

fn write_files(root: &Path, entries: &[(&str, &str)]) {
    for (rel, content) in entries {
        let p = root.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(p, content).unwrap();
    }
}

fn check_rules(repo: &Path, cfg_dir: &Path) -> (Vec<String>, serde_json::Value) {
    let out = common::run_cli(repo, cfg_dir, &["check", "--all", "--format", "json"]);
    assert_eq!(out.status.code(), Some(1), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let rules = json["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["rule_id"].as_str().unwrap().to_string())
        .collect();
    (rules, json)
}

fn report_orphans(repo: &Path, cfg_dir: &Path) -> Vec<String> {
    let out = common::run_cli(repo, cfg_dir, &["report", "--format", "json"]);
    assert_eq!(out.status.code(), Some(0), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    json["orphan_files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["file"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn java_graph_size_pattern_and_radar_work_end_to_end() {
    let (cfg_dir, repo) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    write_files(
        repo.path(),
        &[
            (
                "tea-guard.yaml",
                "version: 1\nextends_defaults: false\ngraph:\n  layer_stacks:\n    - name: java-layers\n      layers:\n        - name: db\n          paths: [\"src/main/java/com/acme/db/**\"]\n        - name: ui\n          paths: [\"src/main/java/com/acme/ui/**\"]\n  isolate:\n    - name: java-domains\n      pattern: \"src/main/java/com/acme/domains/*/**\"\n  no_cycles:\n    - name: java-cycles\n      paths: [\"src/main/java/**\"]\n  forbid_imports:\n    - name: no-raw-sql\n      from: [\"src/main/java/**\"]\n      to: [\"java.sql.Connection\"]\n      symbols: [\"Connection\"]\npattern:\n  presets: [\"no-empty-catch\"]\n  rules:\n    - id: no-sys-exit\n      paths: [\"src/main/java/**\"]\n      language: java\n      query: '(method_invocation name: (identifier) @m (#eq? @m \"exit\"))'\n      message: \"Do not call System.exit directly\"\n",
            ),
            (
                "src/main/java/com/acme/db/Repo.java",
                "package com.acme.db;\nimport com.acme.ui.View;\nimport com.acme.ui.*;\nimport java.sql.Connection;\npublic class Repo {\n  public static final int VERSION = 1;\n  public int run(int x, boolean ok) {\n    try { if (x > 0 && ok) { System.exit(1); } } catch (Exception e) {}\n    return View.id();\n  }\n}\n",
            ),
            (
                "src/main/java/com/acme/ui/View.java",
                "package com.acme.ui;\nimport com.acme.db.Repo;\nimport static com.acme.db.Repo.VERSION;\npublic class View { public static int id() { return VERSION; } public Repo r() { return new Repo(); } }\n",
            ),
            (
                "src/main/java/com/acme/domains/alpha/Alpha.java",
                "package com.acme.domains.alpha;\nimport com.acme.domains.beta.Beta;\npublic class Alpha { Beta b; }\n",
            ),
            (
                "src/main/java/com/acme/domains/beta/Beta.java",
                "package com.acme.domains.beta;\npublic class Beta {}\n",
            ),
            (
                "src/main/java/com/acme/AppMain.java",
                "package com.acme;\nimport com.acme.domains.alpha.Alpha;\npublic class AppMain { public static void main(String[] args) { new Alpha(); } }\n",
            ),
            (
                "src/main/java/com/acme/unused/Dead.java",
                "package com.acme.unused;\npublic class Dead {}\n",
            ),
            (
                "src/test/java/com/acme/db/RepoTest.java",
                "package com.acme.db;\npublic class RepoTest {}\n",
            ),
        ],
    );

    let (rules, json) = check_rules(repo.path(), cfg_dir.path());
    for expected in [
        "graph/layer/java-layers",
        "graph/isolate/java-domains",
        "graph/no-cycles",
        "graph/forbid/no-raw-sql",
        "pattern/no-empty-catch",
        "pattern/no-sys-exit",
    ] {
        assert!(rules.iter().any(|r| r == expected), "missing {expected} in {rules:?}");
    }
    assert!(json["unresolved_import_count"].as_u64().unwrap() >= 1);

    let orphans = report_orphans(repo.path(), cfg_dir.path());
    assert!(orphans.iter().any(|o| o == "src/main/java/com/acme/unused/Dead.java"), "{orphans:?}");
    assert!(!orphans.iter().any(|o| o == "src/main/java/com/acme/AppMain.java"), "{orphans:?}");
    assert!(!orphans.iter().any(|o| o == "src/test/java/com/acme/db/RepoTest.java"), "{orphans:?}");

    let fns = extract_functions_from_str(
        "Repo.java",
        "interface I { void decl(); }\nclass C { int f(int x, boolean y) { if (x > 0 && y) return 1; return x < 0 ? 2 : 3; } }\n",
    );
    assert_eq!(fns.len(), 1);
    assert_eq!((fns[0].name.as_str(), fns[0].cyclomatic), ("f", 4));
}

#[test]
fn csharp_graph_pattern_alias_and_radar_work_end_to_end() {
    let (cfg_dir, repo) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    write_files(
        repo.path(),
        &[
            (
                "tea-guard.yaml",
                "version: 1\nextends_defaults: false\ngraph:\n  layer_stacks:\n    - name: cs-layers\n      layers:\n        - name: domain\n          paths: [\"src/Domain/**\"]\n        - name: api\n          paths: [\"src/Api/**\"]\n  isolate:\n    - name: cs-features\n      pattern: \"src/Features/*/**\"\n  no_cycles:\n    - name: cs-cycles\n      paths: [\"src/**\"]\n  forbid_imports:\n    - name: no-raw-sqlclient\n      from: [\"src/**\"]\n      to: [\"System.Data.SqlClient\"]\npattern:\n  presets: [\"no-empty-catch\"]\n  rules:\n    - id: no-goto\n      paths: [\"src/**\"]\n      language: c#\n      query: '(goto_statement) @g'\n      message: \"Avoid goto\"\n",
            ),
            (
                "src/Domain/Order.cs",
                "using MyApp.Api;\nusing System.Data.SqlClient;\nnamespace MyApp.Domain;\npublic class Order {\n  public int Score(int x, int? y) {\n    try { if (x > 0 && (y ?? 0) > 0) goto Done; } catch (System.Exception) {}\n  Done:\n    return x > 10 ? 1 : 0;\n  }\n}\n",
            ),
            (
                "src/Api/OrderController.cs",
                "using MyApp.Domain;\nusing OrderAlias = MyApp.Domain.Order;\nnamespace MyApp.Api { public class OrderController { public OrderAlias Get() => new Order(); } }\n",
            ),
            (
                "src/Features/Billing/BillingSvc.cs",
                "using MyApp.Features.Auth;\nnamespace MyApp.Features.Billing;\npublic class BillingSvc {}\n",
            ),
            (
                "src/Features/Auth/AuthSvc.cs",
                "namespace MyApp.Features.Auth;\npublic class AuthSvc {}\n",
            ),
            (
                "src/Program.cs",
                "using MyApp.Features.Billing;\nSystem.Console.WriteLine(typeof(BillingSvc));\n",
            ),
            ("src/Unused/Dead.cs", "namespace MyApp.Unused;\npublic class Dead {}\n"),
        ],
    );

    let (rules, _) = check_rules(repo.path(), cfg_dir.path());
    for expected in [
        "graph/layer/cs-layers",
        "graph/isolate/cs-features",
        "graph/no-cycles",
        "graph/forbid/no-raw-sqlclient",
        "pattern/no-empty-catch",
        "pattern/no-goto",
    ] {
        assert!(rules.iter().any(|r| r == expected), "missing {expected} in {rules:?}");
    }

    let orphans = report_orphans(repo.path(), cfg_dir.path());
    assert!(orphans.iter().any(|o| o == "src/Unused/Dead.cs"), "{orphans:?}");
    assert!(!orphans.iter().any(|o| o == "src/Program.cs"), "{orphans:?}");

    let fns = extract_functions_from_str(
        "Sample.cs",
        "interface I { void Sig(); }\nclass C { int Run(int x, int? y) { if (x > 0 && (y ?? 1) > 0) return 1; return 0; } }\n",
    );
    assert_eq!(fns.len(), 1);
    assert_eq!((fns[0].name.as_str(), fns[0].cyclomatic), ("Run", 4));
}

#[test]
fn c_and_cpp_graph_pattern_size_and_radar_work_end_to_end() {
    let (cfg_dir, repo) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    write_files(
        repo.path(),
        &[
            (
                "tea-guard.yaml",
                "version: 1\nextends_defaults: false\ngraph:\n  no_relative_parent:\n    - paths: [\"src/**\"]\n  layer_stacks:\n    - name: native-layers\n      layers:\n        - name: core\n          paths: [\"include/core/**\", \"src/core/**\"]\n        - name: app\n          paths: [\"include/app/**\", \"src/app/**\"]\n  isolate:\n    - name: native-modules\n      pattern: \"src/modules/*/**\"\n  no_cycles:\n    - name: native-cycles\n      paths: [\"include/**\", \"src/**\"]\n  forbid_imports:\n    - name: no-banned-header\n      from: [\"src/**\"]\n      to: [\"openssl/**\"]\npattern:\n  presets: [\"no-empty-catch\"]\n  rules:\n    - id: no-c-goto\n      paths: [\"src/**/*.c\"]\n      language: c\n      query: '(goto_statement) @g'\n      message: \"Avoid goto in C\"\n    - id: no-cpp-goto\n      paths: [\"src/**/*.cpp\"]\n      language: c++\n      query: '(goto_statement) @g'\n      message: \"Avoid goto in C++\"\n",
            ),
            ("include/core/db.h", "#pragma once\n#include \"../app/view.hpp\"\nint db_open(int flags);\n"),
            ("include/app/view.hpp", "#pragma once\n#include <core/db.h>\nclass View { public: int render(int n); };\n"),
            (
                "src/core/db.c",
                "#include <core/db.h>\n#include \"../app/view.hpp\"\n#include <openssl/ssl.h>\n#include \"./missing_local.h\"\n#include DYNAMIC_HDR\nint db_open(int flags) { if (flags > 0 && flags < 10) goto done; done: return flags; }\n",
            ),
            (
                "src/app/view.cpp",
                "#include \"app/view.hpp\"\n#include <vector>\nint View::render(int n) { try { for (int i = 0; i < n; ++i) { if (i == 2) goto end; } } catch (...) {} end: return n; }\n",
            ),
            ("src/modules/a/a.cpp", "#include \"../b/b.hpp\"\nint call_b() { return 1; }\n"),
            ("src/modules/b/b.hpp", "#pragma once\nint b_val();\n"),
            ("src/entry.cpp", "#include \"app/view.hpp\"\nint main() { return 0; }\n"),
            ("src/dead/orphan.c", "int never_called(void) { return 0; }\n"),
        ],
    );

    let (rules, json) = check_rules(repo.path(), cfg_dir.path());
    for expected in [
        "graph/no-relative-parent",
        "graph/layer/native-layers",
        "graph/isolate/native-modules",
        "graph/no-cycles",
        "graph/forbid/no-banned-header",
        "pattern/no-empty-catch",
        "pattern/no-c-goto",
        "pattern/no-cpp-goto",
    ] {
        assert!(rules.iter().any(|r| r == expected), "missing {expected} in {rules:?}");
    }
    assert!(json["unresolved_import_count"].as_u64().unwrap() >= 2);

    let orphans = report_orphans(repo.path(), cfg_dir.path());
    assert!(orphans.iter().any(|o| o == "src/dead/orphan.c"), "{orphans:?}");
    assert!(!orphans.iter().any(|o| o == "src/entry.cpp"), "{orphans:?}");
    assert!(!orphans.iter().any(|o| o == "src/core/db.c"), "{orphans:?}");
    assert!(!orphans.iter().any(|o| o == "src/app/view.cpp"), "{orphans:?}");

    let fns_c = extract_functions_from_str(
        "util.c",
        "char *pick(int x) { switch (x) { case 1: return 0; default: return 0; } }\n",
    );
    assert_eq!((fns_c[0].name.as_str(), fns_c[0].cyclomatic), ("pick", 2));
    let fns_cpp = extract_functions_from_str(
        "util.cpp",
        "void Foo::bar(const int* xs) { if (xs && *xs > 0) { for (int i = 0; i < 3; ++i) {} } }\n",
    );
    assert_eq!((fns_cpp[0].name.as_str(), fns_cpp[0].cyclomatic), ("Foo::bar", 4));
}

#[test]
fn lua_graph_pattern_ignore_and_radar_work_end_to_end() {
    let (cfg_dir, repo) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    write_files(
        repo.path(),
        &[
            (
                "tea-guard.yaml",
                "version: 1\nextends_defaults: false\ngraph:\n  layer_stacks:\n    - name: lua-layers\n      layers:\n        - name: core\n          paths: [\"lua/app/core/**\"]\n        - name: ui\n          paths: [\"lua/app/ui/**\"]\n  isolate:\n    - name: lua-plugins\n      pattern: \"lua/app/plugins/*/**\"\n  no_cycles:\n    - name: lua-cycles\n      paths: [\"lua/**\"]\n  forbid_imports:\n    - name: no-ffi\n      from: [\"lua/**\"]\n      to: [\"ffi\"]\npattern:\n  rules:\n    - id: no-loadstring\n      paths: [\"lua/**\"]\n      language: lua\n      query: '(function_call name: (identifier) @fn (#eq? @fn \"loadstring\"))'\n      message: \"Avoid loadstring\"\n",
            ),
            (
                "lua/app/core/init.lua",
                "local ui = require(\"app.ui.view\")\nlocal ffi = require \"ffi\"\nlocal ok, dyn = pcall(require, dynamic_mod)\nlocal M = {}\nfunction M.compute(a, b)\n  if a and b then return loadstring(\"return 1\") elseif a or b then return 2 end\n  return ui.render()\nend\n-- tea-guard:ignore pattern/no-loadstring -- line comment suppression\nlocal s1 = loadstring(\"return 0\")\n--[[ tea-guard:ignore pattern/no-loadstring -- block comment suppression ]]\nlocal s2 = loadstring(\"return 2\")\nreturn M\n",
            ),
            (
                "lua/app/ui/view.lua",
                "local core = require('app.core')\nreturn { render = function() return core end }\n",
            ),
            (
                "lua/app/plugins/alpha/mod.lua",
                "local beta = require [[app.plugins.beta.mod]]\nreturn beta\n",
            ),
            ("lua/app/plugins/beta/mod.lua", "return {}\n"),
            ("lua/app/unused/dead.lua", "return {}\n"),
            ("init.lua", "return require('app.plugins.alpha.mod')\n"),
        ],
    );

    let (rules, json) = check_rules(repo.path(), cfg_dir.path());
    for expected in [
        "graph/layer/lua-layers",
        "graph/isolate/lua-plugins",
        "graph/no-cycles",
        "graph/forbid/no-ffi",
    ] {
        assert!(rules.iter().any(|r| r == expected), "missing {expected} in {rules:?}");
    }
    assert_eq!(rules.iter().filter(|r| r.as_str() == "pattern/no-loadstring").count(), 1);
    assert_eq!(json["suppressed_count"].as_u64(), Some(2));
    assert!(json["unresolved_import_count"].as_u64().unwrap() >= 1);

    let orphans = report_orphans(repo.path(), cfg_dir.path());
    assert!(orphans.iter().any(|o| o == "lua/app/unused/dead.lua"), "{orphans:?}");
    assert!(!orphans.iter().any(|o| o == "init.lua"), "{orphans:?}");

    let fns = extract_functions_from_str(
        "m.lua",
        "local M = { run = function(x) if x then return 1 end end }\nfunction M:go(a, b) if a and b then return 1 elseif a then return 2 end end\n",
    );
    assert_eq!((fns[0].name.as_str(), fns[0].cyclomatic), ("run", 2));
    assert_eq!((fns[1].name.as_str(), fns[1].cyclomatic), ("M:go", 4));
}

#[test]
fn smart_init_detects_all_five_new_languages_and_test_paths() {
    let (cfg_dir, repo) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    write_files(
        repo.path(),
        &[
            ("src/App.java", "class App {}\n"),
            ("src/App.cs", "namespace Demo; class App {}\n"),
            ("src/lib.c", "int f(void) { return 1; }\n"),
            ("src/lib.cpp", "int g() { return 1; }\n"),
            ("src/mod.lua", "return {}\n"),
        ],
    );

    let out = common::run_cli(repo.path(), cfg_dir.path(), &["init"]);
    assert_eq!(out.status.code(), Some(0), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let yaml = fs::read_to_string(repo.path().join("tea-guard.yaml")).unwrap();
    for lang in ["c", "cpp", "csharp", "java", "lua"] {
        assert!(yaml.contains(lang), "expected {lang} in generated yaml:\n{yaml}");
    }

    let files = scan_repo(repo.path(), &[]).unwrap();
    let ctx = ResolverContext::build(repo.path(), &files, &LanguagesConfig::default()).unwrap();
    let parsed = parse_all(&files, &ctx);
    assert_eq!(parsed.len(), 5);
    assert!(parsed.iter().all(|p| {
        p.imports
            .iter()
            .all(|e| !matches!(e.target, ImportTarget::InternalFile(ref f) if f == &p.rel_path))
    }));

    assert!(is_test_path("src/test/java/com/acme/Foo.java"));
    assert!(is_test_path("com/acme/FooTest.java"));
    assert!(is_test_path("src/OrderTests.cs"));
    assert!(is_test_path("src/parser_test.c"));
    assert!(is_test_path("src/engine_test.cpp"));
    assert!(is_test_path("lua/util_spec.lua"));
    assert!(!is_test_path("src/main/java/com/acme/App.java"));
}

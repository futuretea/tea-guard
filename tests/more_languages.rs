mod common;

use std::fs;
use std::path::Path;
use tea_guard::lang::extract_functions_from_str;
use tea_guard::model::is_test_path;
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
fn kotlin_and_java_interop_graph_pattern_and_radar_work() {
    let (cfg_dir, repo) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    write_files(
        repo.path(),
        &[
            (
                "tea-guard.yaml",
                "version: 1\nextends_defaults: false\ngraph:\n  layer_stacks:\n    - name: kt-layers\n      layers:\n        - name: db\n          paths: [\"src/main/kotlin/com/acme/db/**\", \"src/main/java/com/acme/db/**\"]\n        - name: ui\n          paths: [\"src/main/kotlin/com/acme/ui/**\"]\n  isolate:\n    - name: kt-features\n      pattern: \"src/main/kotlin/com/acme/features/*/**\"\n  no_cycles:\n    - name: jvm-cycles\n      paths: [\"src/main/**\"]\n  forbid_imports:\n    - name: no-raw-jdbc\n      from: [\"src/main/**\"]\n      to: [\"java.sql.DriverManager\"]\npattern:\n  presets: [\"no-empty-catch\"]\n  rules:\n    - id: no-println\n      paths: [\"src/main/kotlin/**\"]\n      language: kotlin\n      query: '(call_expression (identifier) @fn (#eq? @fn \"println\"))'\n      message: \"Use structured logger instead of println\"\n",
            ),
            (
                "src/main/java/com/acme/db/LegacyRepo.java",
                "package com.acme.db;\nimport com.acme.ui.Screen;\npublic class LegacyRepo { Screen s; }\n",
            ),
            (
                "src/main/kotlin/com/acme/ui/Screen.kt",
                "package com.acme.ui\nimport com.acme.db.LegacyRepo\nimport com.acme.db.*\nimport java.sql.DriverManager\nclass Screen {\n  fun render(x: Int?) {\n    try { println(x ?: 0) } catch (e: Exception) {}\n  }\n}\n",
            ),
            (
                "src/main/kotlin/com/acme/features/a/Alpha.kt",
                "package com.acme.features.a\nimport com.acme.features.b.Beta as B\nclass Alpha(val b: B)\n",
            ),
            (
                "src/main/kotlin/com/acme/features/b/Beta.kt",
                "package com.acme.features.b\nclass Beta\n",
            ),
            (
                "src/main/kotlin/com/acme/Entry.kt",
                "package com.acme\nimport com.acme.features.a.Alpha\nfun main() { Alpha::class }\n",
            ),
            ("src/main/kotlin/com/acme/unused/Dead.kt", "package com.acme.unused\nclass Dead\n"),
        ],
    );

    let (rules, json) = check_rules(repo.path(), cfg_dir.path());
    for expected in [
        "graph/layer/kt-layers",
        "graph/isolate/kt-features",
        "graph/no-cycles",
        "graph/forbid/no-raw-jdbc",
        "pattern/no-empty-catch",
        "pattern/no-println",
    ] {
        assert!(rules.iter().any(|r| r == expected), "missing {expected} in {rules:?}");
    }
    assert!(json["unresolved_import_count"].as_u64().unwrap() >= 1);

    let orphans = report_orphans(repo.path(), cfg_dir.path());
    assert!(orphans.iter().any(|o| o == "src/main/kotlin/com/acme/unused/Dead.kt"), "{orphans:?}");
    assert!(!orphans.iter().any(|o| o == "src/main/kotlin/com/acme/Entry.kt"), "{orphans:?}");

    let fns = extract_functions_from_str(
        "Calc.kt",
        "interface I { fun sig() }\nfun score(x: Int?, ok: Boolean): Int { val v = x ?: 0; return when (v) { 1 -> if (ok && v > 0) 1 else 2; else -> 0 } }\n",
    );
    assert_eq!(fns.len(), 1);
    assert_eq!((fns[0].name.as_str(), fns[0].cyclomatic), ("score", 5));
}

#[test]
fn scala_graph_pattern_size_and_radar_work() {
    let (cfg_dir, repo) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    write_files(
        repo.path(),
        &[
            (
                "tea-guard.yaml",
                "version: 1\nextends_defaults: false\ngraph:\n  layer_stacks:\n    - name: scala-layers\n      layers:\n        - name: core\n          paths: [\"src/main/scala/acme/core/**\"]\n        - name: api\n          paths: [\"src/main/scala/acme/api/**\"]\n  no_cycles:\n    - name: scala-cycles\n      paths: [\"src/main/scala/**\"]\n  forbid_imports:\n    - name: no-unsafe-sys\n      from: [\"src/main/scala/**\"]\n      to: [\"scala.sys.process.*\"]\npattern:\n  presets: [\"no-empty-catch\"]\n  rules:\n    - id: no-var\n      paths: [\"src/main/scala/**\"]\n      language: scala\n      query: '(var_definition) @v'\n      message: \"Prefer immutable val over var\"\n",
            ),
            (
                "src/main/scala/acme/core/Store.scala",
                "package acme.core\nimport acme.api.{Routes => R, Ignored => _}\nimport scala.sys.process.Process\nobject Store {\n  var count = 0\n  def run(x: Int): Int = try { if (x > 0 && x < 5) 1 else 0 } catch { case _: Exception => {} }\n}\n",
            ),
            (
                "src/main/scala/acme/api/Routes.scala",
                "package acme.api\nimport acme.core.Store\nimport acme.core._\nobject Routes { def go(): Int = Store.run(1) }\n",
            ),
            (
                "src/main/scala/acme/Boot.scala",
                "package acme\nimport acme.api.Routes\nobject Boot extends App { Routes.go() }\n",
            ),
            ("src/main/scala/acme/unused/Dead.scala", "package acme.unused\nobject Dead\n"),
        ],
    );

    let (rules, json) = check_rules(repo.path(), cfg_dir.path());
    for expected in [
        "graph/layer/scala-layers",
        "graph/no-cycles",
        "graph/forbid/no-unsafe-sys",
        "pattern/no-empty-catch",
        "pattern/no-var",
    ] {
        assert!(rules.iter().any(|r| r == expected), "missing {expected} in {rules:?}");
    }
    assert!(json["unresolved_import_count"].as_u64().unwrap() >= 1);

    let orphans = report_orphans(repo.path(), cfg_dir.path());
    assert!(orphans.iter().any(|o| o == "src/main/scala/acme/unused/Dead.scala"), "{orphans:?}");
    assert!(!orphans.iter().any(|o| o == "src/main/scala/acme/Boot.scala"), "{orphans:?}");

    let fns = extract_functions_from_str(
        "Calc.scala",
        "trait T { def sig(): Int }\nobject O { def calc(x: Int): Int = x match { case 1 => 10; case _ => 0 } }\n",
    );
    assert_eq!(fns.len(), 1);
    assert_eq!((fns[0].name.as_str(), fns[0].cyclomatic), ("calc", 2));
}

#[test]
fn swift_spm_modules_pattern_ignore_and_radar_work() {
    let (cfg_dir, repo) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    write_files(
        repo.path(),
        &[
            (
                "tea-guard.yaml",
                "version: 1\nextends_defaults: false\ngraph:\n  layer_stacks:\n    - name: swift-layers\n      layers:\n        - name: core\n          paths: [\"Sources/CoreKit/**\"]\n        - name: ui\n          paths: [\"Sources/UIKitApp/**\"]\n  isolate:\n    - name: swift-features\n      pattern: \"Sources/*/**\"\n      allow_shared: [\"Sources/CoreKit/**\", \"Sources/UIKitApp/**\"]\n  no_cycles:\n    - name: swift-cycles\n      paths: [\"Sources/**\"]\n  forbid_imports:\n    - name: no-alamofire\n      from: [\"Sources/**\"]\n      to: [\"Alamofire\"]\npattern:\n  presets: [\"no-empty-catch\"]\n  rules:\n    - id: no-fatal-error\n      paths: [\"Sources/**\"]\n      language: swift\n      query: '(call_expression (simple_identifier) @fn (#eq? @fn \"fatalError\"))'\n      message: \"Avoid fatalError in production code\"\n",
            ),
            (
                "Sources/CoreKit/Store.swift",
                "import UIKitApp\nimport Alamofire\npublic func load(_ x: Int?) -> Int {\n  guard let v = x else { return 0 }\n  do { fatalError(\"bad\") } catch {}\n  /* tea-guard:ignore pattern/no-fatal-error -- intentional */\n  fatalError(\"ignored\")\n  return v\n}\n",
            ),
            ("Sources/UIKitApp/Sub/View.swift", "import CoreKit\npublic struct View {}\n"),
            ("Sources/FeatureA/A.swift", "import FeatureB\npublic struct A {}\n"),
            ("Sources/FeatureB/B.swift", "public struct B {}\n"),
            ("Sources/Launcher/Boot.swift", "@main\nstruct Boot { static func main() {} }\n"),
            ("Sources/DeadMod/Dead.swift", "public struct Dead {}\n"),
        ],
    );

    let (rules, json) = check_rules(repo.path(), cfg_dir.path());
    for expected in [
        "graph/layer/swift-layers",
        "graph/isolate/swift-features",
        "graph/no-cycles",
        "graph/forbid/no-alamofire",
        "pattern/no-empty-catch",
    ] {
        assert!(rules.iter().any(|r| r == expected), "missing {expected} in {rules:?}");
    }
    assert_eq!(rules.iter().filter(|r| r.as_str() == "pattern/no-fatal-error").count(), 1);
    assert_eq!(json["suppressed_count"].as_u64(), Some(1));

    let orphans = report_orphans(repo.path(), cfg_dir.path());
    assert!(orphans.iter().any(|o| o == "Sources/DeadMod/Dead.swift"), "{orphans:?}");
    assert!(!orphans.iter().any(|o| o == "Sources/Launcher/Boot.swift"), "{orphans:?}");
    assert!(!orphans.iter().any(|o| o == "Sources/UIKitApp/Sub/View.swift"), "{orphans:?}");

    let fns = extract_functions_from_str(
        "Util.swift",
        "func pick(_ x: Int?, _ ok: Bool) -> Int { guard let v = x else { return 0 }; switch v { case 1: return ok && v > 0 ? 1 : 2; default: return 0 } }\n",
    );
    assert_eq!((fns[0].name.as_str(), fns[0].cyclomatic), ("pick", 5));
}

#[test]
fn php_psr4_and_ruby_graph_pattern_and_radar_work() {
    let (cfg_dir, php_repo, rb_repo) = (
        TempDir::new().unwrap(),
        TempDir::new().unwrap(),
        TempDir::new().unwrap(),
    );
    write_files(
        php_repo.path(),
        &[
            ("composer.json", r#"{"autoload":{"psr-4":{"App\\":"src/"}}}"#),
            (
                "tea-guard.yaml",
                "version: 1\nextends_defaults: false\ngraph:\n  layer_stacks:\n    - name: php-layers\n      layers:\n        - name: db\n          paths: [\"src/Db/**\"]\n        - name: web\n          paths: [\"src/Web/**\"]\n  no_cycles:\n    - name: php-cycles\n      paths: [\"src/**\"]\n  forbid_imports:\n    - name: no-raw-pdo\n      from: [\"src/**\"]\n      to: [\"PDO\"]\npattern:\n  presets: [\"no-empty-catch\"]\n  rules:\n    - id: no-var-dump\n      paths: [\"src/**\"]\n      language: php\n      query: '(function_call_expression function: (name) @fn (#eq? @fn \"var_dump\"))'\n      message: \"Remove var_dump\"\n",
            ),
            (
                "src/Db/Repo.php",
                "<?php\nnamespace App\\Db;\nuse App\\Web\\{Controller};\nuse PDO;\nclass Repo {\n  public function run($x) {\n    require $dyn;\n    try { if ($x > 0 && $x < 5) { var_dump($x); } } catch (\\Exception $e) {}\n  }\n}\n",
            ),
            (
                "src/Web/Controller.php",
                "<?php\nnamespace App\\Web;\nuse App\\Db\\Repo;\nclass Controller { public function go() { return new Repo(); } }\n",
            ),
            ("public/index.php", "<?php\nuse App\\Web\\Controller;\n"),
            ("src/Unused/Dead.php", "<?php\nnamespace App\\Unused;\nclass Dead {}\n"),
        ],
    );

    let (php_rules, php_json) = check_rules(php_repo.path(), cfg_dir.path());
    for expected in [
        "graph/layer/php-layers",
        "graph/no-cycles",
        "graph/forbid/no-raw-pdo",
        "pattern/no-empty-catch",
        "pattern/no-var-dump",
    ] {
        assert!(php_rules.iter().any(|r| r == expected), "missing {expected} in {php_rules:?}");
    }
    assert!(php_json["unresolved_import_count"].as_u64().unwrap() >= 1);
    let php_orphans = report_orphans(php_repo.path(), cfg_dir.path());
    assert!(php_orphans.iter().any(|o| o == "src/Unused/Dead.php"), "{php_orphans:?}");
    assert!(!php_orphans.iter().any(|o| o == "public/index.php"), "{php_orphans:?}");

    write_files(
        rb_repo.path(),
        &[
            (
                "tea-guard.yaml",
                "version: 1\nextends_defaults: false\ngraph:\n  no_relative_parent:\n    - paths: [\"lib/**\"]\n  layer_stacks:\n    - name: rb-layers\n      layers:\n        - name: core\n          paths: [\"lib/core/**\"]\n        - name: web\n          paths: [\"lib/web/**\"]\n  no_cycles:\n    - name: rb-cycles\n      paths: [\"lib/**\"]\n  forbid_imports:\n    - name: no-open3\n      from: [\"lib/**\"]\n      to: [\"open3\"]\npattern:\n  presets: [\"no-empty-catch\"]\n  rules:\n    - id: no-eval\n      paths: [\"lib/**\"]\n      language: ruby\n      query: '(call method: (identifier) @m (#eq? @m \"eval\"))'\n      message: \"Avoid eval\"\n",
            ),
            (
                "lib/core/repo.rb",
                "require_relative '../web/view'\nrequire 'open3'\nrequire dynamic_mod\nclass Repo\n  def self.run(x)\n    eval('1') if x && x > 0\n  rescue StandardError\n  end\nend\n",
            ),
            ("lib/web/view.rb", "require 'core/repo'\nclass View; end\n"),
            ("lib/dead.rb", "class Dead; end\n"),
            ("spec/repo_spec.rb", "require 'core/repo'\n"),
        ],
    );

    let (rb_rules, rb_json) = check_rules(rb_repo.path(), cfg_dir.path());
    for expected in [
        "graph/no-relative-parent",
        "graph/layer/rb-layers",
        "graph/no-cycles",
        "graph/forbid/no-open3",
        "pattern/no-empty-catch",
        "pattern/no-eval",
    ] {
        assert!(rb_rules.iter().any(|r| r == expected), "missing {expected} in {rb_rules:?}");
    }
    assert!(rb_json["unresolved_import_count"].as_u64().unwrap() >= 1);
    let rb_orphans = report_orphans(rb_repo.path(), cfg_dir.path());
    assert!(rb_orphans.iter().any(|o| o == "lib/dead.rb"), "{rb_orphans:?}");
    assert!(!rb_orphans.iter().any(|o| o == "spec/repo_spec.rb"), "{rb_orphans:?}");

    let fns = extract_functions_from_str(
        "util.rb",
        "def self.check(a, b)\n  return 1 if a && b\n  unless a\n    0\n  end\nend\n",
    );
    assert_eq!((fns[0].name.as_str(), fns[0].cyclomatic), ("self.check", 4));
}

#[test]
fn smart_init_detects_kotlin_scala_swift_php_ruby_and_test_paths() {
    let (cfg_dir, repo) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    write_files(
        repo.path(),
        &[
            ("src/App.kt", "fun main() {}\n"),
            ("src/App.scala", "object App\n"),
            ("Sources/App/App.swift", "struct App {}\n"),
            ("src/App.php", "<?php\nclass App {}\n"),
            ("lib/app.rb", "class App; end\n"),
        ],
    );
    let out = common::run_cli(repo.path(), cfg_dir.path(), &["init"]);
    assert_eq!(out.status.code(), Some(0), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let yaml = fs::read_to_string(repo.path().join("tea-guard.yaml")).unwrap();
    for lang in ["kotlin", "php", "ruby", "scala", "swift"] {
        assert!(yaml.contains(lang), "expected {lang} in generated yaml:\n{yaml}");
    }

    assert!(is_test_path("src/test/kotlin/AppTest.kt"));
    assert!(is_test_path("src/test/scala/AppSpec.scala"));
    assert!(is_test_path("Tests/CoreTests/StoreTests.swift"));
    assert!(is_test_path("tests/RepoTest.php"));
    assert!(is_test_path("spec/repo_spec.rb"));
    assert!(!is_test_path("Sources/CoreKit/Store.swift"));
}

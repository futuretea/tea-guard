mod common;

use common::{git_commit_all, init_git_repo, tea_guard_bin};
use ristretto_classfile::attributes::{Annotation, Attribute, Instruction, LineNumber};
use ristretto_classfile::{
    ClassAccessFlags, ClassFile, ConstantPool, Field, FieldAccessFlags, FieldType, Method,
    MethodAccessFlags, Version,
};
use serde_json::Value;
use std::fs;
use std::path::Path;
use std::process::{Command, Output};
use tempfile::TempDir;

fn run_cli_with_env(dir: &Path, cfg_dir: &Path, args: &[&str], ci_val: Option<&str>) -> Output {
    let mut cmd = Command::new(tea_guard_bin());
    cmd.args(args)
        .current_dir(dir)
        .env("TEA_GUARD_CONFIG_DIR", cfg_dir)
        .env_remove("CI");
    if let Some(v) = ci_val {
        cmd.env("CI", v);
    }
    cmd.output().expect("tea-guard binary must execute")
}

fn write_file(root: &Path, rel: &str, content: &str) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

fn write_bytes(root: &Path, rel: &str, bytes: &[u8]) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, bytes).unwrap();
}

fn synth_class(
    internal_name: &str,
    super_internal: &str,
    source_file: &str,
    class_ann: Option<&str>,
    autowired_field: Option<(&str, &str)>,
    static_call: Option<(&str, &str, &str, u16)>,
) -> Vec<u8> {
    let mut cp = ConstantPool::default();
    let this_class = cp.add_class(internal_name).unwrap();
    let super_class = cp.add_class(super_internal).unwrap();
    let mut attributes = Vec::new();
    let sf_name = cp.add_utf8("SourceFile").unwrap();
    let sf_val = cp.add_utf8(source_file).unwrap();
    attributes.push(Attribute::SourceFile {
        name_index: sf_name,
        source_file_index: sf_val,
    });
    if let Some(ann) = class_ann {
        let attr_name = cp.add_utf8("RuntimeVisibleAnnotations").unwrap();
        let type_index = cp.add_utf8(ann).unwrap();
        attributes.push(Attribute::RuntimeVisibleAnnotations {
            name_index: attr_name,
            annotations: vec![Annotation {
                type_index,
                elements: Vec::new(),
            }],
        });
    }
    let mut fields = Vec::new();
    if let Some((fname, fdesc)) = autowired_field {
        let name_index = cp.add_utf8(fname).unwrap();
        let descriptor_index = cp.add_utf8(fdesc).unwrap();
        let attr_name = cp.add_utf8("RuntimeVisibleAnnotations").unwrap();
        let type_index = cp
            .add_utf8("Lorg/springframework/beans/factory/annotation/Autowired;")
            .unwrap();
        fields.push(Field {
            access_flags: FieldAccessFlags::PRIVATE,
            name_index,
            descriptor_index,
            field_type: FieldType::parse(fdesc).unwrap(),
            attributes: vec![Attribute::RuntimeVisibleAnnotations {
                name_index: attr_name,
                annotations: vec![Annotation {
                    type_index,
                    elements: Vec::new(),
                }],
            }],
        });
    }
    let mut methods = Vec::new();
    if let Some((owner, mname, mdesc, line)) = static_call {
        let owner_idx = cp.add_class(owner).unwrap();
        let mref = cp.add_method_ref(owner_idx, mname, mdesc).unwrap();
        let code_name = cp.add_utf8("Code").unwrap();
        let lnt_name = cp.add_utf8("LineNumberTable").unwrap();
        let fn_name = cp.add_utf8("run").unwrap();
        let fn_desc = cp.add_utf8("()V").unwrap();
        methods.push(Method {
            access_flags: MethodAccessFlags::PUBLIC,
            name_index: fn_name,
            descriptor_index: fn_desc,
            attributes: vec![Attribute::Code {
                name_index: code_name,
                max_stack: 2,
                max_locals: 1,
                code: vec![Instruction::Invokestatic(mref), Instruction::Return],
                exception_table: Vec::new(),
                attributes: vec![Attribute::LineNumberTable {
                    name_index: lnt_name,
                    line_numbers: vec![LineNumber {
                        start_pc: 0,
                        line_number: line,
                    }],
                }],
            }],
        });
    }
    let cf = ClassFile {
        version: Version::Java17 { minor: 0 },
        constant_pool: cp,
        access_flags: ClassAccessFlags::PUBLIC,
        this_class,
        super_class,
        interfaces: Vec::new(),
        fields,
        methods,
        attributes,
        ..ClassFile::default()
    };
    let mut out = Vec::new();
    cf.to_bytes(&mut out).unwrap();
    out
}

#[test]
fn java_source_fqn_expressions_and_same_package_refs_work_end_to_end() {
    let repo = TempDir::new().unwrap();
    let cfg_dir = TempDir::new().unwrap();
    write_file(
        repo.path(),
        "tea-guard.yaml",
        concat!(
            "version: 1\n",
            "extends_defaults: false\n",
            "graph:\n",
            "  layer_stacks:\n",
            "    - name: app\n",
            "      layers:\n",
            "        - name: db\n",
            "          paths: [\"src/main/java/com/acme/db/**\"]\n",
            "        - name: web\n",
            "          paths: [\"src/main/java/com/acme/web/**\"]\n",
            "  forbid_imports:\n",
            "    - name: no-jdbc-driver\n",
            "      from: [\"src/main/java/**\"]\n",
            "      to: [\"java.sql.DriverManager\"]\n",
        ),
    );
    write_file(
        repo.path(),
        "src/main/java/com/acme/db/Repo.java",
        "package com.acme.db;\npublic class Repo { public static void query() { com.acme.web.WebUtil.ping(); } }\n",
    );
    write_file(
        repo.path(),
        "src/main/java/com/acme/web/WebUtil.java",
        "package com.acme.web;\npublic class WebUtil { public static void ping() { WebHelper.help(); } }\n",
    );
    write_file(
        repo.path(),
        "src/main/java/com/acme/web/WebHelper.java",
        "package com.acme.web;\npublic class WebHelper { public static void help() { try { java.sql.DriverManager.getDrivers(); } catch (Exception e) {} } }\n",
    );

    let out = run_cli_with_env(
        repo.path(),
        cfg_dir.path(),
        &["check", "--all", "--format", "json"],
        None,
    );
    assert_eq!(out.status.code(), Some(1));
    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    let diags = json["diagnostics"].as_array().unwrap();
    assert!(
        diags
            .iter()
            .any(|d| d["rule_id"] == "graph/layer/app" && d["file"] == "src/main/java/com/acme/db/Repo.java"),
        "expected inline FQN layer violation: {diags:?}"
    );
    assert!(
        diags.iter().any(|d| {
            d["rule_id"] == "graph/forbid/no-jdbc-driver"
                && d["file"] == "src/main/java/com/acme/web/WebHelper.java"
        }),
        "expected inline FQN forbid violation: {diags:?}"
    );

    // Same-package WebHelper referenced without import must NOT appear as an orphan in radar report
    let rep = run_cli_with_env(
        repo.path(),
        cfg_dir.path(),
        &["report", "--format", "json"],
        None,
    );
    assert_eq!(rep.status.code(), Some(0));
    let rjson: Value = serde_json::from_slice(&rep.stdout).unwrap();
    let orphans = rjson["orphan_files"].as_array().unwrap();
    assert!(
        !orphans
            .iter()
            .any(|o| o["file"] == "src/main/java/com/acme/web/WebHelper.java"),
        "WebHelper should not be flagged as orphan when referenced in same package: {orphans:?}"
    );
}

#[test]
fn class_engine_cli_bytecode_rules_ci_strictness_and_test_command() {
    let repo = init_git_repo();
    let cfg_dir = TempDir::new().unwrap();
    write_file(
        repo.path(),
        "tea-guard.yaml",
        concat!(
            "version: 1\n",
            "extends_defaults: false\n",
            "class:\n",
            "  forbid_reflection: true\n",
            "  forbid_field_injection: true\n",
            "  rules:\n",
            "    - id: controllers-in-web\n",
            "      select:\n",
            "        annotated_with: [\"org.springframework.web.bind.annotation.RestController\"]\n",
            "      must:\n",
            "        reside_in: [\"com.acme.**.web\"]\n",
            "        name_matching: \".*Controller$\"\n",
        ),
    );
    write_file(
        repo.path(),
        "src/main/java/com/acme/service/BadEndpoint.java",
        "package com.acme.service;\npublic class BadEndpoint {}\n",
    );
    git_commit_all(repo.path(), "initial java source without compiled classes");

    // 1. Missing .class locally -> exit 0 + warning
    let local_out = run_cli_with_env(
        repo.path(),
        cfg_dir.path(),
        &["check", "--all", "--format", "json"],
        None,
    );
    assert_eq!(
        local_out.status.code(),
        Some(0),
        "local missing .class should warn, not fail: {}",
        String::from_utf8_lossy(&local_out.stdout)
    );
    let local_json: Value = serde_json::from_slice(&local_out.stdout).unwrap();
    assert_eq!(local_json["diagnostics"][0]["rule_id"], "class/missing-bytecode");
    assert_eq!(local_json["diagnostics"][0]["severity"], "warn");

    // 2. Missing .class in CI -> exit 1 + error
    let ci_out = run_cli_with_env(
        repo.path(),
        cfg_dir.path(),
        &["check", "--all", "--format", "json"],
        Some("true"),
    );
    assert_eq!(ci_out.status.code(), Some(1));
    let ci_json: Value = serde_json::from_slice(&ci_out.stdout).unwrap();
    assert_eq!(ci_json["diagnostics"][0]["rule_id"], "class/missing-bytecode");
    assert_eq!(ci_json["diagnostics"][0]["severity"], "error");

    // 3. Add compiled .class under default Maven `target/classes` (even though `target` is builtin-excluded for text scan!)
    let bytes = synth_class(
        "com/acme/service/BadEndpoint",
        "java/lang/Object",
        "BadEndpoint.java",
        Some("Lorg/springframework/web/bind/annotation/RestController;"),
        Some(("dep", "Ljava/lang/String;")),
        Some(("java/lang/Class", "forName", "(Ljava/lang/String;)Ljava/lang/Class;", 19)),
    );
    write_bytes(
        repo.path(),
        "target/classes/com/acme/service/BadEndpoint.class",
        &bytes,
    );

    let full_out = run_cli_with_env(
        repo.path(),
        cfg_dir.path(),
        &["check", "--all", "--format", "json"],
        Some("true"),
    );
    assert_eq!(full_out.status.code(), Some(1));
    let full_json: Value = serde_json::from_slice(&full_out.stdout).unwrap();
    let diags = full_json["diagnostics"].as_array().unwrap();
    assert!(
        diags.iter().any(|d| d["rule_id"] == "class/forbid-reflection"
            && d["file"] == "src/main/java/com/acme/service/BadEndpoint.java"
            && d["line"] == 19),
        "expected reflection diag mapped to .java:19, got {diags:?}"
    );
    assert!(
        diags.iter().any(|d| d["rule_id"] == "class/forbid-field-injection"),
        "expected field injection diag, got {diags:?}"
    );
    assert!(
        diags.iter().filter(|d| d["rule_id"] == "class/controllers-in-web").count() == 2,
        "expected reside_in + name_matching violations, got {diags:?}"
    );
}

#[test]
fn class_config_locks_and_path_traversal_confinement_are_enforced() {
    let repo = TempDir::new().unwrap();
    let cfg_dir = TempDir::new().unwrap();

    // Path traversal in classes_dirs must exit 2
    write_file(
        repo.path(),
        "tea-guard.yaml",
        concat!(
            "version: 1\n",
            "extends_defaults: false\n",
            "class:\n",
            "  classes_dirs: [\"../outside\"]\n",
            "  forbid_reflection: true\n",
        ),
    );
    let trav = run_cli_with_env(repo.path(), cfg_dir.path(), &["check", "--all"], None);
    assert_eq!(trav.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&trav.stderr).contains("repository-relative path"));

    // Locked class rules cannot be weakened by child config
    write_file(
        repo.path(),
        "base.yaml",
        concat!(
            "version: 1\n",
            "extends_defaults: false\n",
            "class:\n",
            "  forbid_reflection: true\n",
            "locked:\n",
            "  rules: [\"class\"]\n",
        ),
    );
    write_file(
        repo.path(),
        "tea-guard.yaml",
        concat!(
            "version: 1\n",
            "extends: [\"base.yaml\"]\n",
            "class:\n",
            "  forbid_reflection: false\n",
        ),
    );
    let locked_out = run_cli_with_env(repo.path(), cfg_dir.path(), &["check", "--all"], None);
    assert_eq!(locked_out.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&locked_out.stderr).contains("cannot disable locked class rule"),
        "stderr: {}",
        String::from_utf8_lossy(&locked_out.stderr)
    );

    // P0-1 regression: child config cannot override auto-discovered `classes_dirs` when locked
    write_file(
        repo.path(),
        "tea-guard.yaml",
        concat!(
            "version: 1\n",
            "extends: [\"base.yaml\"]\n",
            "class:\n",
            "  classes_dirs: [\"dummy-dir\"]\n",
        ),
    );
    let override_dirs = run_cli_with_env(repo.path(), cfg_dir.path(), &["check", "--all"], None);
    assert_eq!(override_dirs.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&override_dirs.stderr).contains("cannot override auto-discovered `class.classes_dirs`"),
        "stderr: {}",
        String::from_utf8_lossy(&override_dirs.stderr)
    );

    // P0-2 regression: strict stale-bytecode cannot be bypassed via `disable: ["class/stale-bytecode"]`
    let stale_repo = TempDir::new().unwrap();
    write_file(
        stale_repo.path(),
        "tea-guard.yaml",
        concat!(
            "version: 1\n",
            "extends_defaults: false\n",
            "disable: [\"class/stale-bytecode\"]\n",
            "class:\n",
            "  require_bytecode: true\n",
            "  forbid_reflection: true\n",
        ),
    );
    let bytes = synth_class(
        "com/acme/App",
        "java/lang/Object",
        "App.java",
        None,
        None,
        None,
    );
    write_bytes(
        stale_repo.path(),
        "target/classes/com/acme/App.class",
        &bytes,
    );
    std::thread::sleep(std::time::Duration::from_millis(1100));
    write_file(
        stale_repo.path(),
        "src/main/java/com/acme/App.java",
        "package com.acme;\npublic class App {}\n",
    );
    let stale_strict = run_cli_with_env(
        stale_repo.path(),
        cfg_dir.path(),
        &["check", "--all", "--format", "json"],
        None,
    );
    assert_eq!(stale_strict.status.code(), Some(1));
    let sjson: Value = serde_json::from_slice(&stale_strict.stdout).unwrap();
    assert!(
        sjson["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["rule_id"] == "class/stale-bytecode" && d["severity"] == "error"),
        "strict stale-bytecode must be unsuppressible: {sjson}"
    );
}

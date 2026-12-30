mod common;

use std::fs;
use tempfile::TempDir;

const TS_CLONE_A: &str = r#"
export function scoreOrders(orders: number[], minVal: number) {
  let acc = 0;
  for (let i = 0; i < orders.length; i++) {
    const item = orders[i];
    if (item > minVal && item < 500) {
      acc += item * 2;
    } else {
      acc += item;
    }
  }
  return acc;
}
"#;

const TS_CLONE_B: &str = r#"
export function totalInvoices(invoices: number[], floor: number) {
  let sum = 0;
  for (let idx = 0; idx < invoices.length; idx++) {
    const entry = invoices[idx];
    if (entry > floor && entry < 999) {
      sum += entry * 4;
    } else {
      sum += entry;
    }
  }
  return sum;
}
"#;

const GO_CLONE_A: &str = r#"package alpha

func CalcA(xs []int, limit int) int {
	sum := 0
	for _, x := range xs {
		if x > limit && x < 100 {
			sum += x * 2
		} else {
			sum += x
		}
	}
	return sum
}
"#;

const GO_CLONE_B: &str = r#"package beta

func CalcB(ys []int, bound int) int {
	acc := 0
	for _, y := range ys {
		if y > bound && y < 200 {
			acc += y * 3
		} else {
			acc += y
		}
	}
	return acc
}
"#;

#[test]
fn report_surfaces_cross_language_ast_clones_and_check_gate_respects_diff_new_only() {
    let repo = common::init_git_repo();
    let cfg_dir = TempDir::new().unwrap();
    fs::write(
        repo.path().join("tea-guard.yaml"),
        r#"
version: 1
extends_defaults: false
clones:
  enabled: true
  min_nodes: 20
  min_lines: 5
  diff_new_only: true
radar:
  top_clones: 10
  clone_min_nodes: 20
  clone_min_lines: 5
"#,
    )
    .unwrap();
    fs::create_dir_all(repo.path().join("src")).unwrap();
    fs::create_dir_all(repo.path().join("pkg/a")).unwrap();
    fs::create_dir_all(repo.path().join("pkg/b")).unwrap();
    fs::write(repo.path().join("src/orders.ts"), TS_CLONE_A).unwrap();
    fs::write(repo.path().join("src/invoices.ts"), TS_CLONE_B).unwrap();
    fs::write(repo.path().join("pkg/a/a.go"), GO_CLONE_A).unwrap();
    fs::write(repo.path().join("pkg/b/b.go"), GO_CLONE_B).unwrap();
    common::git_commit_all(repo.path(), "init legacy clones");

    // 1. Report surfaces both TS and Go clone families
    let rep = common::run_cli(repo.path(), cfg_dir.path(), &["report", "--format", "json"]);
    assert_eq!(rep.status.code(), Some(0));
    let rjson: serde_json::Value = serde_json::from_slice(&rep.stdout).unwrap();
    let clones = rjson["clones"].as_array().unwrap();
    assert_eq!(clones.len(), 2, "expected 1 TS + 1 Go clone family: {clones:?}");
    let langs: Vec<&str> = clones
        .iter()
        .map(|c| c["language"].as_str().unwrap())
        .collect();
    assert!(langs.contains(&"typescript"));
    assert!(langs.contains(&"go"));

    // Agent format includes CLONE lines
    let rep_agent = common::run_cli(repo.path(), cfg_dir.path(), &["report", "--format", "agent"]);
    assert!(String::from_utf8_lossy(&rep_agent.stdout).contains("CLONE "));

    // 2. Full check reports both clone families
    let full = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(full.status.code(), Some(1));
    let fjson: serde_json::Value = serde_json::from_slice(&full.stdout).unwrap();
    assert_eq!(fjson["diagnostics"].as_array().unwrap().len(), 2);
    assert_eq!(
        fjson["diagnostics"][0]["rule_id"].as_str(),
        Some("clones/duplicate-structure")
    );

    // 3. Diff check with clean tree stays green (diff_new_only: true)
    let clean_diff = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--format", "json"]);
    assert_eq!(clean_diff.status.code(), Some(0));

    // 4. Adding a third TS copy in working tree triggers diff gate
    fs::write(repo.path().join("src/quotes.ts"), TS_CLONE_B).unwrap();
    let new_diff = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--format", "json"]);
    assert_eq!(new_diff.status.code(), Some(1));
    let njson: serde_json::Value = serde_json::from_slice(&new_diff.stdout).unwrap();
    let diags = njson["diagnostics"].as_array().unwrap();
    assert_eq!(diags.len(), 1);
    assert_eq!(diags[0]["file"].as_str(), Some("src/quotes.ts"));
}

#[test]
fn locked_clones_blocks_child_disable_and_threshold_relaxation() {
    let repo = TempDir::new().unwrap();
    let cfg_dir = TempDir::new().unwrap();
    fs::write(
        repo.path().join("base.yaml"),
        r#"
version: 1
clones:
  enabled: true
  min_nodes: 25
  min_lines: 6
locked:
  rules: ["clones"]
"#,
    )
    .unwrap();
    fs::write(
        repo.path().join("tea-guard.yaml"),
        r#"
version: 1
extends: ["base.yaml"]
clones:
  min_nodes: 40
"#,
    )
    .unwrap();

    let res = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--all"]);
    assert_eq!(res.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&res.stderr).contains("clones"),
        "stderr: {}",
        String::from_utf8_lossy(&res.stderr)
    );
}

#[test]
fn report_clones_stay_active_when_radar_top_clones_is_zero_and_large_file_keeps_helper_clones() {
    let repo = TempDir::new().unwrap();
    let cfg_dir = TempDir::new().unwrap();
    fs::write(
        repo.path().join("tea-guard.yaml"),
        r#"
version: 1
extends_defaults: false
clones:
  enabled: true
  min_nodes: 20
  min_lines: 5
radar:
  top_clones: 0
"#,
    )
    .unwrap();
    fs::create_dir_all(repo.path().join("src")).unwrap();
    fs::write(
        repo.path().join("src/a.ts"),
        format!(
            "// tea-guard:ignore clones/duplicate-structure -- intentional mirror\n{}",
            TS_CLONE_A.trim_start()
        ),
    )
    .unwrap();
    fs::write(repo.path().join("src/b.ts"), TS_CLONE_B).unwrap();

    // Even when radar.top_clones == 0, report still extracts fragments for clones gate so ignore is not falsely stale
    let rep = common::run_cli(repo.path(), cfg_dir.path(), &["report", "--format", "json"]);
    assert_eq!(rep.status.code(), Some(0));
    let rjson: serde_json::Value = serde_json::from_slice(&rep.stdout).unwrap();
    assert!(
        rjson["stale_ignores"].as_array().unwrap().is_empty(),
        "expected no false stale ignore: {}",
        rjson["stale_ignores"]
    );

    // Large first function with many sub-blocks must not evict duplicated helper functions later in the file
    let mut big = String::from("export function giant(n: number) {\n  let total = 0;\n");
    for i in 0..80 {
        big.push_str(&format!(
            "  if (n > {i}) {{ total += (n + {i}) * 2; }} else {{ total -= {i}; }}\n"
        ));
    }
    big.push_str("  return total;\n}\n");
    big.push_str(TS_CLONE_A);
    big.push_str(TS_CLONE_B);
    fs::remove_file(repo.path().join("src/a.ts")).unwrap();
    fs::remove_file(repo.path().join("src/b.ts")).unwrap();
    fs::write(repo.path().join("src/giant_and_helpers.ts"), big).unwrap();

    let check = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(check.status.code(), Some(1), "stdout: {}", String::from_utf8_lossy(&check.stdout));
    let cjson: serde_json::Value = serde_json::from_slice(&check.stdout).unwrap();
    assert!(
        cjson["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["rule_id"] == "clones/duplicate-structure"),
        "expected duplicated helper functions inside large file to be detected"
    );
}

#[test]
fn clones_skips_static_data_tables_import_lists_and_generated_code_while_keeping_real_logic() {
    let repo = TempDir::new().unwrap();
    let cfg_dir = TempDir::new().unwrap();
    fs::write(
        repo.path().join("tea-guard.yaml"),
        r#"
version: 1
extends_defaults: false
clones:
  enabled: true
  min_nodes: 20
  min_lines: 5
  exclude_tests: true
"#,
    )
    .unwrap();
    fs::create_dir_all(repo.path().join("src")).unwrap();
    fs::create_dir_all(repo.path().join("pkg/pb")).unwrap();
    fs::create_dir_all(repo.path().join("src/__fixtures__")).unwrap();

    // 1. Static JS/TS data tables (no control flow / returns / JSX) -> must NOT trigger clones
    let data_table = r#"
export const TABLE_A = [
  { key: "a/1", id: "1", source: "x", meta: { a: "1", b: "2", tags: ["s1", "s2", "s3"] } },
  { key: "a/2", id: "2", source: "x", meta: { a: "3", b: "4", tags: ["s4", "s5", "s6"] } },
  { key: "a/3", id: "3", source: "x", meta: { a: "5", b: "6", tags: ["s7", "s8", "s9"] } },
];
export const SETS_A = {
  roleA: new Set(["aria-a", "aria-b", "aria-c", "aria-d", "aria-e", "aria-f", "aria-g"]),
  roleB: new Set(["aria-1", "aria-2", "aria-3", "aria-4", "aria-5", "aria-6", "aria-7"]),
};
"#;
    fs::write(repo.path().join("src/table_a.ts"), data_table).unwrap();
    fs::write(repo.path().join("src/table_b.ts"), data_table.replace("_A", "_B")).unwrap();

    // 2. Identical Go import blocks -> must NOT trigger clones
    let go_imports = "package p\n\nimport (\n\t\"bufio\"\n\t\"context\"\n\t\"fmt\"\n\t\"os\"\n\t\"path/filepath\"\n\t\"strings\"\n\t\"time\"\n)\n";
    fs::write(repo.path().join("src/imp_a.go"), go_imports).unwrap();
    fs::write(repo.path().join("src/imp_b.go"), go_imports).unwrap();

    // 3. Auto-generated protobuf & codegen header files -> must NOT trigger clones
    fs::write(
        repo.path().join("pkg/pb/a.pb.go"),
        format!("// Code generated by protoc-gen-go. DO NOT EDIT.\n{GO_CLONE_A}"),
    )
    .unwrap();
    fs::write(
        repo.path().join("pkg/pb/b.pb.go"),
        format!("// Code generated by protoc-gen-go. DO NOT EDIT.\n{GO_CLONE_B}"),
    )
    .unwrap();
    fs::write(
        repo.path().join("src/gen_a.ts"),
        format!("// @generated\n{TS_CLONE_A}"),
    )
    .unwrap();
    fs::write(
        repo.path().join("src/gen_b.ts"),
        format!("// @generated\n{TS_CLONE_B}"),
    )
    .unwrap();

    // 4. Test fixtures (__fixtures__/) & plural *_tests.rs -> excluded when exclude_tests: true
    fs::write(repo.path().join("src/__fixtures__/f1.ts"), TS_CLONE_A).unwrap();
    fs::write(repo.path().join("src/__fixtures__/f2.ts"), TS_CLONE_B).unwrap();

    // 5. Kubernetes/CNCF Apache 2.0 license block (>15 lines) before `// Code generated` & zz_generated.*
    let apache_gen = concat!(
        "/*\n",
        "Copyright Authors.\n\n",
        "Licensed under the Apache License, Version 2.0 (the \"License\");\n",
        "you may not use this file except in compliance with the License.\n",
        "You may obtain a copy of the License at\n\n",
        "    http://www.apache.org/licenses/LICENSE-2.0\n\n",
        "Unless required by applicable law or agreed to in writing, software\n",
        "distributed under the License is distributed on an \"AS IS\" BASIS,\n",
        "WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.\n",
        "See the License for the specific language governing permissions and\n",
        "limitations under the License.\n",
        "*/\n\n",
        "// Code generated by applyconfiguration-gen. DO NOT EDIT.\n\n",
    );
    fs::write(repo.path().join("pkg/pb/gen1.go"), format!("{apache_gen}{GO_CLONE_A}")).unwrap();
    fs::write(repo.path().join("pkg/pb/gen2.go"), format!("{apache_gen}{GO_CLONE_B}")).unwrap();
    fs::write(repo.path().join("pkg/pb/zz_generated.deepcopy.go"), GO_CLONE_A).unwrap();
    fs::write(repo.path().join("pkg/pb/zz_generated.defaults.go"), GO_CLONE_B).unwrap();

    let clean = common::run_cli(repo.path(), cfg_dir.path(), &["check", "--all", "--format", "json"]);
    assert_eq!(
        clean.status.code(),
        Some(0),
        "data tables, import blocks, generated code, and __fixtures__ must not trigger clones: {}",
        String::from_utf8_lossy(&clean.stdout)
    );

    // 6. Partial-site parent/child subsumption: 2 identical outer functions + 1 file with only the
    // inner loop body must emit ONLY 1 clone group (not re-emit the inner loop across all 3 sites).
    let sub_repo = TempDir::new().unwrap();
    fs::write(
        sub_repo.path().join("tea-guard.yaml"),
        "version: 1\nextends_defaults: false\nclones:\n  enabled: true\n  min_nodes: 20\n  min_lines: 5\n",
    )
    .unwrap();
    fs::create_dir_all(sub_repo.path().join("src")).unwrap();
    fs::write(sub_repo.path().join("src/p1.ts"), TS_CLONE_A).unwrap();
    fs::write(sub_repo.path().join("src/p2.ts"), TS_CLONE_B).unwrap();
    fs::write(
        sub_repo.path().join("src/p3.ts"),
        r#"
export function extraWrapper(items: number[], floor: number) {
  const start = floor + 1;
  let sum = start;
  for (let idx = 0; idx < items.length; idx++) {
    const entry = items[idx];
    if (entry > floor && entry < 999) {
      sum += entry * 4;
    } else {
      sum += entry;
    }
  }
  return sum * 2;
}
"#,
    )
    .unwrap();
    let sub_out = common::run_cli(
        sub_repo.path(),
        cfg_dir.path(),
        &["check", "--all", "--format", "json"],
    );
    assert_eq!(sub_out.status.code(), Some(1));
    let sub_json: serde_json::Value = serde_json::from_slice(&sub_out.stdout).unwrap();
    let sub_diags = sub_json["diagnostics"].as_array().unwrap();
    assert_eq!(
        sub_diags.len(),
        1,
        "partial-site child subsumption must collapse nested loop into 1 group: {sub_diags:?}"
    );
}

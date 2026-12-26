mod common;

use common::{init_git_repo, tea_guard_bin};
use serde_json::Value;
use std::path::Path;
use std::process::{Command, Output};
use tempfile::TempDir;

fn run_cli_with_env(dir: &Path, config_dir: &Path, args: &[&str], envs: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(tea_guard_bin());
    cmd.args(args)
        .current_dir(dir)
        .env("TEA_GUARD_CONFIG_DIR", config_dir);
    for (k, v) in envs {
        cmd.env(k, v);
    }
    cmd.output().expect("tea-guard binary must execute")
}

fn extract_embedded_json(html: &str) -> Value {
    let start_marker = r#"<script type="application/json" id="thermal-data">"#;
    let start = html
        .find(start_marker)
        .expect("missing thermal-data script tag")
        + start_marker.len();
    let end = html[start..]
        .find("</script>")
        .expect("missing closing script tag");
    serde_json::from_str(&html[start..start + end]).expect("valid embedded thermal json")
}

#[test]
fn report_html_renders_layers_real_diagnostics_and_supports_output_and_open() {
    let repo = init_git_repo();
    let cfg_dir = TempDir::new().unwrap();
    let out_dir = TempDir::new().unwrap();

    std::fs::write(
        repo.path().join("tea-guard.yaml"),
        r#"version: 1
extends_defaults: false
disable:
  - pattern/disabled-rule
graph:
  layer_stacks:
    - name: app-layers
      exclude: ["src/app/excluded.ts"]
      layers:
        - name: core
          paths: ["src/core/**"]
        - name: app
          paths: ["src/**"]
structure:
  paths: ["src/**"]
  forbid_dir_names: ["utils"]
pattern:
  rules:
    - id: no-eval
      paths: ["src/**"]
      regex: '\beval\('
      message: "no eval"
    - id: disabled-rule
      paths: ["src/**"]
      regex: 'SHOULD_BE_DISABLED'
      message: "disabled"
"#,
    )
    .unwrap();
    std::fs::create_dir_all(repo.path().join("src/core")).unwrap();
    std::fs::create_dir_all(repo.path().join("src/app")).unwrap();
    std::fs::create_dir_all(repo.path().join("src/utils")).unwrap();

    // Reverse layer violation (core imports app) + bare TODO + inline-ignored eval + disabled rule token
    std::fs::write(
        repo.path().join("src/core/model.ts"),
        "import { run } from '../app/main';\n// TODO: untagged debt\n// tea-guard:ignore pattern/no-eval -- legacy test\neval('ignored');\nexport const x = run;\nexport const d = 'SHOULD_BE_DISABLED';\n",
    )
    .unwrap();
    std::fs::write(
        repo.path().join("src/app/main.ts"),
        "export function run() { return eval('1'); }\n",
    )
    .unwrap();
    std::fs::write(
        repo.path().join("src/app/excluded.ts"),
        "export const skipped = 1;\n",
    )
    .unwrap();
    std::fs::write(
        repo.path().join("src/app/main.test.ts"),
        "export const t = 1;\n",
    )
    .unwrap();
    // Directory-level structure/forbid-dir-name error on src/utils
    std::fs::write(
        repo.path().join("src/utils/helper.ts"),
        "export const h = 1;\n",
    )
    .unwrap();
    // Clean non-source data file must be omitted from thermal HTML when source files exist
    std::fs::create_dir_all(repo.path().join("locales")).unwrap();
    std::fs::write(repo.path().join("locales/en.json"), "{\"a\": \"b\"}\n").unwrap();

    // 1. `--open` with non-html format must exit 2
    let bad_open = run_cli_with_env(
        repo.path(),
        cfg_dir.path(),
        &["report", "--format", "json", "--open"],
        &[("TEA_GUARD_NO_BROWSER", "1")],
    );
    assert_eq!(bad_open.status.code(), Some(2));

    // 2. `--format html` to stdout embeds layers (bottom-up precedence, exclude respected) and real diagnostics
    let stdout_html = run_cli_with_env(
        repo.path(),
        cfg_dir.path(),
        &["report", "--format", "html", "--exclude-tests"],
        &[],
    );
    assert_eq!(stdout_html.status.code(), Some(0));
    let html_str = String::from_utf8_lossy(&stdout_html.stdout);
    assert!(html_str.starts_with("<!DOCTYPE html>"));
    assert!(!html_str.contains("https://"));
    assert_eq!(
        html_str.matches("http://").count(),
        html_str.matches("http://www.w3.org/2000/svg").count()
    );

    let data = extract_embedded_json(&html_str);
    let layers = data["layers"].as_array().unwrap();
    assert_eq!(layers.len(), 2);
    assert_eq!(layers[0]["name"], "app");
    assert_eq!(layers[0]["id"], "L1");
    assert_eq!(layers[1]["name"], "core");
    assert_eq!(layers[1]["id"], "L0");

    let files = data["files"].as_array().unwrap();
    // `--exclude-tests` omits main.test.ts and clean non-source data files are omitted
    assert!(!files.iter().any(|f| f["path"] == "src/app/main.test.ts"));
    assert!(!files.iter().any(|f| f["path"] == "locales/en.json"));

    // Overlapping `app: src/**` must NOT steal `src/core/model.ts` from bottom-up `core: src/core/**`
    let core_file = files.iter().find(|f| f["path"] == "src/core/model.ts").unwrap();
    assert_eq!(core_file["layer_index"], 1);
    assert_eq!(core_file["bare_todos"], 1);
    let core_errs = core_file["errors"].as_array().unwrap();
    // Layer violation fires; inline-ignored no-eval and disabled-rule are excluded
    assert!(core_errs.iter().any(|e| e["rule"].as_str().unwrap_or("").contains("layer")));
    assert!(!core_errs.iter().any(|e| e["rule"] == "pattern/no-eval"));
    assert!(!core_errs.iter().any(|e| e["rule"] == "pattern/disabled-rule"));

    // Stack exclude leaves src/app/excluded.ts unlayered (`null`)
    let excluded_file = files.iter().find(|f| f["path"] == "src/app/excluded.ts").unwrap();
    assert!(excluded_file["layer_index"].is_null());

    // Directory-level `structure/forbid-dir-name` surfaces on files inside src/utils
    let utils_file = files.iter().find(|f| f["path"] == "src/utils/helper.ts").unwrap();
    assert!(utils_file["errors"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["rule"] == "structure/forbid-dir-name"));

    let app_file = files.iter().find(|f| f["path"] == "src/app/main.ts").unwrap();
    assert_eq!(app_file["layer_index"], 0);
    assert_eq!(app_file["max_func_lines"], 1);
    assert_eq!(app_file["max_cc"], 1);
    assert!(app_file["errors"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["rule"] == "pattern/no-eval"));

    // 3. `-o <path> --open` with `--scope` writes scoped HTML file
    let out_file = out_dir.path().join("nested/thermal.html");
    let opened = run_cli_with_env(
        repo.path(),
        cfg_dir.path(),
        &[
            "report",
            "--format",
            "html",
            "-o",
            out_file.to_str().unwrap(),
            "--open",
            "--scope",
            "src/app/**",
        ],
        &[("TEA_GUARD_NO_BROWSER", "1")],
    );
    assert_eq!(opened.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&opened.stdout).contains("Opened thermal report:"));
    assert!(out_file.is_file());
    let scoped_data = extract_embedded_json(&std::fs::read_to_string(&out_file).unwrap());
    assert_eq!(scoped_data["scope"][0], "src/app/**");
    assert!(scoped_data["files"]
        .as_array()
        .unwrap()
        .iter()
        .all(|f| f["path"].as_str().unwrap().starts_with("src/app/")));

    // 4. `--open` without `-o` writes private temp file and reports path
    let temp_open = run_cli_with_env(
        repo.path(),
        cfg_dir.path(),
        &["report", "--format", "html", "--open"],
        &[("TEA_GUARD_NO_BROWSER", "1")],
    );
    assert_eq!(temp_open.status.code(), Some(0));
    let temp_stdout = String::from_utf8_lossy(&temp_open.stdout);
    let temp_path = temp_stdout
        .trim()
        .strip_prefix("Opened thermal report: ")
        .expect("must print Opened thermal report path");
    assert!(Path::new(temp_path).is_file());
    let _ = std::fs::remove_file(temp_path);

    // 5. `-o` without `--open` works for non-HTML formats too (`--format json`)
    let json_file = out_dir.path().join("radar.json");
    let json_out = run_cli_with_env(
        repo.path(),
        cfg_dir.path(),
        &["report", "--format", "json", "-o", json_file.to_str().unwrap()],
        &[],
    );
    assert_eq!(json_out.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&json_out.stdout).contains("Wrote report:"));
    let parsed_json: Value = serde_json::from_str(&std::fs::read_to_string(&json_file).unwrap()).unwrap();
    assert_eq!(parsed_json["schema_version"], 1);
}

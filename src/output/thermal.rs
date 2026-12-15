use crate::model::ThermalReport;

const HTML_SHELL: &str = include_str!("thermal.html");
const CSS_ASSET: &str = include_str!("thermal.css");
const JS_CORE_ASSET: &str = include_str!("thermal_core.js");
const JS_ASSET: &str = include_str!("thermal.js");
const CSS_PLACEHOLDER: &str = "__TEA_GUARD_THERMAL_CSS__";
const JS_PLACEHOLDER: &str = "__TEA_GUARD_THERMAL_JS__";
const DATA_PLACEHOLDER: &str = "__TEA_GUARD_THERMAL_JSON__";

pub fn render_radar_html(data: &ThermalReport) -> String {
    let raw_json = serde_json::to_string(data).unwrap_or_else(|_| "{}".to_string());
    let safe_json = escape_inline_json(&raw_json);
    let combined_js = format!("{JS_CORE_ASSET}\n{JS_ASSET}");
    HTML_SHELL
        .replace(CSS_PLACEHOLDER, CSS_ASSET)
        .replace(JS_PLACEHOLDER, &combined_js)
        .replace(DATA_PLACEHOLDER, &safe_json)
}

fn escape_inline_json(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 32);
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("\\u0026"),
            '<' => out.push_str("\\u003c"),
            '>' => out.push_str("\\u003e"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ThermalFile, ThermalFinding, ThermalSizeLimits};
    use std::collections::BTreeMap;

    #[test]
    fn html_renderer_escapes_script_injection_and_contains_no_external_urls() {
        for asset in [HTML_SHELL, CSS_ASSET, JS_CORE_ASSET, JS_ASSET] {
            assert!(!asset.contains("https://"));
            assert_eq!(
                asset.matches("http://").count(),
                asset.matches("http://www.w3.org/2000/svg").count(),
                "template assets must not contain external http:// URLs outside the SVG XML namespace"
            );
        }

        let data = ThermalReport {
            repo_name: "evil</script><img src=x onerror=alert(1)>".to_string(),
            scope: vec!["src/**".to_string()],
            git_available: true,
            warnings: vec![],
            size_limits: ThermalSizeLimits {
                max_file_lines: 600,
                warn_file_lines: Some(400),
                max_func_lines: 80,
                warn_func_lines: Some(60),
                max_cyclomatic: 15,
                warn_cyclomatic: Some(10),
            },
            layers: vec![],
            files: vec![ThermalFile {
                path: "src/a.rs".to_string(),
                dir: "src".to_string(),
                layer_index: None,
                is_source: true,
                is_test: false,
                loc: 120,
                max_func_lines: 20,
                max_cc: 4,
                touches: 2,
                bare_todos: 0,
                ignores: 0,
                is_orphan: false,
                errors: vec![ThermalFinding {
                    rule: "pattern/xss".to_string(),
                    tag: "ERR".to_string(),
                    msg: "</script><script>alert(1)</script>".to_string(),
                    line: 1,
                }],
                warns: vec![],
            }],
            dir_edges: BTreeMap::new(),
            dir_cycles: vec![],
        };

        let html = render_radar_html(&data);
        assert!(html.starts_with("<!DOCTYPE html>"));
        assert!(!html.contains("</script><img"));
        assert!(!html.contains("</script><script>alert(1)"));
        assert!(html.contains("\\u003c/script\\u003e"));
        assert!(!html.contains(DATA_PLACEHOLDER));
    }
}

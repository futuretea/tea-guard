use super::*;
use crate::config::{KeyParityRule, MirrorRule};
use crate::model::{DiffBaseline, FileSnapshot, Severity};

fn snap(rel: &str, content: &str) -> FileSnapshot {
    FileSnapshot {
        rel_path: rel.into(),
        content: content.into(),
        line_count: content.lines().count(),
    }
}

#[test]
fn mirror_detects_missing_and_drifted_targets_and_respects_diff_mode() {
    let cfg = SyncConfig {
        mirrors: vec![MirrorRule {
            name: "locales".into(),
            source: "shared/locales/{stem}.json".into(),
            target: "desktop/locales/{stem}.json".into(),
            exclude: vec![],
            ignore_line_endings: true,
            severity: Severity::Error,
            why: None,
            hint: Some("Run sync script".into()),
        }],
        key_parity: vec![],
    };

    let files = vec![
        snap("shared/locales/en.json", "{\"a\": \"1\"}\n"),
        snap("desktop/locales/en.json", "{\"a\": \"1\"}\r\n"),
        snap("shared/locales/zh.json", "{\"a\": \"一\"}\n"),
        snap("desktop/locales/zh.json", "{\"a\": \"旧\"}\n"),
        snap("shared/locales/ja.json", "{\"a\": \"一\"}\n"),
    ];

    // Full mode catches drifted zh.json and missing ja.json, while CRLF-only en.json passes
    let full = run_sync(&cfg, &files, None, "tea-guard.yaml").unwrap();
    assert_eq!(full.len(), 2, "got: {full:#?}");
    assert!(full.iter().any(|d| d.file == "desktop/locales/zh.json" && d.message.contains("differs")));
    assert!(full.iter().any(|d| d.file == "shared/locales/ja.json" && d.message.contains("missing")));

    // Diff mode touching only en.json reports 0 errors
    let mut base = DiffBaseline::default();
    base.changed_files.insert("shared/locales/en.json".into());
    let diff_clean = run_sync(&cfg, &files, Some(&base), "tea-guard.yaml").unwrap();
    assert!(diff_clean.is_empty(), "untouched drifted pair should not fire in diff mode: {diff_clean:#?}");

    // Diff mode touching zh.json reports only zh.json
    base.changed_files.insert("shared/locales/zh.json".into());
    let diff_hit = run_sync(&cfg, &files, Some(&base), "tea-guard.yaml").unwrap();
    assert_eq!(diff_hit.len(), 1);
    assert_eq!(diff_hit[0].file, "desktop/locales/zh.json");
}

#[test]
fn key_parity_checks_json_yaml_strings_cldr_plurals_and_stale_allowlist() {
    let cfg = SyncConfig {
        mirrors: vec![],
        key_parity: vec![
            KeyParityRule {
                name: "locales".into(),
                base: "locales/en.json".into(),
                targets: vec!["locales/*.json".into()],
                exclude: vec![],
                forbid_extra: true,
                forbid_empty: true,
                ignore_plural_suffixes: vec!["_one".into(), "_few".into(), "_many".into(), "_other".into()],
                allowlist: vec!["legacy.ok".into(), "stale.key".into()],
                severity: Severity::Error,
                why: None,
                hint: None,
            },
            KeyParityRule {
                name: "ios-strings".into(),
                base: "ios/en.strings".into(),
                targets: vec!["ios/*.strings".into()],
                exclude: vec![],
                forbid_extra: true,
                forbid_empty: false,
                ignore_plural_suffixes: vec![],
                allowlist: vec![],
                severity: Severity::Error,
                why: None,
                hint: None,
            },
        ],
    };

    let files = vec![
        snap(
            "locales/en.json",
            r#"{"app":{"title":"Alma"},"count_one":"1 item","count_other":"{{count}} items","legacy":{"ok":"ok"},"missing_me":"hi"}"#,
        ),
        snap(
            "locales/ru.json",
            r#"{"app":{"title":" "},"count_one":"1","count_few":"2","count_many":"5","extra_key":"x"}"#,
        ),
        snap(
            "ios/en.strings",
            "/* Header */\n\"hello\" = \"Hello\";\n\"bye\" = \"Bye\";\n",
        ),
        snap(
            "ios/zh.strings",
            "// comment\n\"hello\" = \"你好\";\n",
        ),
    ];

    let diags = run_sync(&cfg, &files, None, "tea-guard.yaml").unwrap();
    let msgs: Vec<(&str, &str)> = diags
        .iter()
        .map(|d| (d.rule_id.as_str(), d.message.as_str()))
        .collect();
    // Missing 'missing_me', extra 'extra_key', empty 'app.title', stale 'stale.key', and ios missing 'bye'.
    // CLDR plurals 'count_few'/'count_many' and allowlisted 'legacy.ok' must NOT fire.
    assert!(msgs.iter().any(|(r, m)| *r == "sync/key-parity/locales" && m.contains("missing_me")), "{msgs:#?}");
    assert!(msgs.iter().any(|(r, m)| *r == "sync/key-parity/locales" && m.contains("extra_key")), "{msgs:#?}");
    assert!(msgs.iter().any(|(r, m)| *r == "sync/key-parity/locales" && m.contains("app.title")), "{msgs:#?}");
    assert!(msgs.iter().any(|(r, m)| *r == "sync/key-parity-stale-allowlist/locales" && m.contains("stale.key")), "{msgs:#?}");
    assert!(msgs.iter().any(|(r, m)| *r == "sync/key-parity/ios-strings" && m.contains("bye")), "{msgs:#?}");
    assert!(!msgs.iter().any(|(_, m)| m.contains("count_few") || m.contains("count_many")), "{msgs:#?}");
    assert!(!msgs.iter().any(|(_, m)| m.contains("legacy.ok")), "{msgs:#?}");
}

#[test]
fn strings_bom_utf8_malformed_does_not_panic_and_parse_error_suppresses_stale_allowlist() {
    let cfg = SyncConfig {
        mirrors: vec![],
        key_parity: vec![KeyParityRule {
            name: "ios".into(),
            base: "ios/en.strings".into(),
            targets: vec!["ios/*.strings".into()],
            exclude: vec![],
            forbid_extra: true,
            forbid_empty: false,
            ignore_plural_suffixes: vec![],
            allowlist: vec!["only_broken_target".into()],
            severity: Severity::Error,
            why: None,
            hint: None,
        }],
    };
    let files = vec![
        snap("ios/en.strings", "\u{feff}\"ok\" = \"你好\";\n\"only_broken_target\" = \"x\";\n"),
        snap("ios/broken_utf8.strings", "\u{feff}你好 = \"unquoted\";\n"),
        snap("ios/unterminated.strings", "\"k\" = \"你好"),
        snap("ios/bad_comment.strings", "/* unterminated"),
    ];

    let diags = run_sync(&cfg, &files, None, "tea-guard.yaml").unwrap();
    assert_eq!(diags.len(), 3, "each malformed .strings file must emit a parse error: {diags:#?}");
    assert!(diags.iter().all(|d| d.rule_id == "sync/key-parity/ios" && d.message.contains("Failed to parse")));
    assert!(
        !diags.iter().any(|d| d.rule_id.contains("stale-allowlist")),
        "parse failure must suppress stale-allowlist false positives: {diags:#?}"
    );
}

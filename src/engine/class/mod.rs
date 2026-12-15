mod builtins;
mod classfile;
mod hierarchy;
mod matcher;
mod rules;
mod signature;
#[cfg(test)]
mod tests;

use crate::config::ClassConfig;
use crate::model::{
    sort_diagnostics, AppError, ClassArtifact, Diagnostic, DiffBaseline, EngineKind, FileSnapshot,
    RuleMatchCount, Severity,
};
use hierarchy::ClassWorld;
use matcher::{matches_any_dot_pattern, matches_any_reside_in};
use std::collections::HashMap;

pub struct ClassRunContext<'a> {
    pub files: &'a [FileSnapshot],
    pub class_artifacts: &'a [ClassArtifact],
    pub source_mtimes: &'a HashMap<String, u128>,
    pub baseline: Option<&'a DiffBaseline>,
    pub config_file: &'a str,
    pub strict_bytecode: bool,
}

#[derive(Debug, Default)]
pub struct ClassRunOutput {
    pub diagnostics: Vec<Diagnostic>,
    pub warnings: Vec<String>,
}

pub fn run_class(
    cfg: &ClassConfig,
    ctx: &ClassRunContext<'_>,
) -> Result<ClassRunOutput, AppError> {
    if !cfg.is_active() {
        return Ok(ClassRunOutput::default());
    }

    let mut out = ClassRunOutput::default();
    if ctx.class_artifacts.is_empty() {
        handle_missing_bytecode(ctx, &mut out);
        return Ok(out);
    }

    let parsed_classes = parse_artifacts(cfg, ctx.class_artifacts, ctx.strict_bytecode, &mut out.diagnostics);
    let world = ClassWorld::build(parsed_classes, ctx.files, ctx.source_mtimes);
    let active_indices = select_active_classes(cfg, &world, ctx.strict_bytecode, &mut out);

    let mut rule_diags = Vec::new();
    builtins::evaluate_builtins(cfg, &world, &active_indices, &mut rule_diags);
    rules::evaluate_custom_rules(cfg, &world, &active_indices, &mut rule_diags);

    if let Some(base) = ctx.baseline {
        rule_diags.retain(|d| {
            base.changed_files.contains(&d.file)
                || d.related_files.iter().any(|rf| base.changed_files.contains(rf))
        });
    }

    out.diagnostics.extend(rule_diags);
    sort_diagnostics(&mut out.diagnostics);
    Ok(out)
}

fn parse_artifacts(
    cfg: &ClassConfig,
    artifacts: &[ClassArtifact],
    strict_bytecode: bool,
    diags: &mut Vec<Diagnostic>,
) -> Vec<classfile::ParsedBytecodeClass> {
    let mut parsed_classes = Vec::with_capacity(artifacts.len());
    for artifact in artifacts {
        match classfile::parse_class_artifact(artifact) {
            Ok(parsed) => parsed_classes.push(parsed),
            Err(err) => {
                let sev = if strict_bytecode {
                    Severity::Error
                } else {
                    cfg.severity
                };
                let mut diag = Diagnostic::new(
                    "class/invalid-classfile",
                    EngineKind::Class,
                    sev,
                    &artifact.rel_path,
                    0,
                    format!("Failed to parse JVM classfile '{}': {err}", artifact.rel_path),
                )
                .with_fingerprint_key(format!("class-invalid:{}", artifact.rel_path))
                .with_hint("Recompile your project or exclude corrupt `.class` outputs.");
                if strict_bytecode {
                    diag = diag.unsuppressible();
                }
                diags.push(diag);
            }
        }
    }
    parsed_classes
}

fn is_class_in_scope(cfg: &ClassConfig, cls: &hierarchy::IndexedClass) -> bool {
    if cls.parsed.is_synthetic || (cfg.exclude_tests && cls.is_test) {
        return false;
    }
    if !cfg.packages.is_empty()
        && !matches_any_reside_in(&cfg.packages, &cls.parsed.fqn, &cls.parsed.package_name)
    {
        return false;
    }
    !(matches_any_reside_in(&cfg.exclude_packages, &cls.parsed.fqn, &cls.parsed.package_name)
        || matches_any_dot_pattern(&cfg.exclude_packages, &cls.parsed.fqn))
}

fn select_active_classes(
    cfg: &ClassConfig,
    world: &ClassWorld,
    strict_bytecode: bool,
    out: &mut ClassRunOutput,
) -> Vec<usize> {
    let mut active_indices = Vec::new();
    let mut stale_count = 0usize;
    let stale_sev = if strict_bytecode {
        Severity::Error
    } else {
        Severity::Warn
    };

    for (idx, cls) in world.classes.iter().enumerate() {
        if !is_class_in_scope(cfg, cls) {
            continue;
        }
        if cls.is_stale {
            stale_count += 1;
            let mut diag = Diagnostic::new(
                "class/stale-bytecode",
                EngineKind::Class,
                stale_sev,
                &cls.display_file,
                1,
                format!(
                    "Compiled class '{}' ('{}') is older than source file '{}'; skipped bytecode rules for this class",
                    cls.parsed.fqn, cls.parsed.class_rel_path, cls.display_file
                ),
            )
            .with_fingerprint_key(format!("class-stale:{}", cls.parsed.fqn))
            .with_why("Stale `.class` files can produce misleading bytecode diagnostics after source edits.")
            .with_hint("Recompile JVM sources (e.g. `mvn compile`, `gradle classes`, or `javac`) and re-run `tea-guard check`.");
            if strict_bytecode {
                diag = diag.unsuppressible();
            }
            out.diagnostics.push(diag);
            continue;
        }
        active_indices.push(idx);
    }

    if stale_count > 0 && !strict_bytecode {
        out.warnings.push(format!(
            "Skipped {stale_count} stale `.class` file(s) older than their JVM source; recompile to run full `class` checks."
        ));
    }
    active_indices
}

fn handle_missing_bytecode(ctx: &ClassRunContext<'_>, out: &mut ClassRunOutput) {
    let severity = if ctx.strict_bytecode {
        Severity::Error
    } else {
        Severity::Warn
    };
    if !ctx.strict_bytecode {
        out.warnings.push(
            "No `.class` files found for `class` engine; skipped bytecode rules (source-level `graph` checks still ran).".to_string(),
        );
    }
    let mut diag = Diagnostic::new(
        "class/missing-bytecode",
        EngineKind::Class,
        severity,
        ctx.config_file,
        0,
        "No compiled `.class` files found for configured `class` rules",
    )
    .with_fingerprint_key("class-missing-bytecode")
    .with_why(
        "Bytecode rules require compiled `.class` artifacts under `class.classes_dirs` (or Maven/Gradle output dirs).",
    )
    .with_hint(
        "Compile the project first (e.g. `mvn compile`, `gradle classes`, or `javac`), or configure `class.classes_dirs`.",
    );
    if ctx.strict_bytecode {
        diag = diag.unsuppressible();
    }
    out.diagnostics.push(diag);
}

pub fn collect_rule_matches(cfg: &ClassConfig, file_paths: &[String]) -> Vec<RuleMatchCount> {
    if !cfg.is_active() {
        return Vec::new();
    }
    let jvm_sources = file_paths
        .iter()
        .filter(|p| p.ends_with(".java") || p.ends_with(".kt") || p.ends_with(".scala"))
        .count();
    let glob_label = if cfg.classes_dirs.is_empty() {
        "target/classes, build/classes/*/main".to_string()
    } else {
        cfg.classes_dirs.join(", ")
    };
    let mut out = Vec::new();
    if cfg.forbid_reflection {
        out.push(RuleMatchCount {
            rule_id: "class/forbid-reflection".into(),
            engine: EngineKind::Class,
            glob: glob_label.clone(),
            matched_files: jvm_sources,
        });
    }
    if cfg.forbid_field_injection {
        out.push(RuleMatchCount {
            rule_id: "class/forbid-field-injection".into(),
            engine: EngineKind::Class,
            glob: glob_label.clone(),
            matched_files: jvm_sources,
        });
    }
    if cfg.forbid_package_cycles {
        out.push(RuleMatchCount {
            rule_id: "class/forbid-package-cycles".into(),
            engine: EngineKind::Class,
            glob: glob_label.clone(),
            matched_files: jvm_sources,
        });
    }
    for rule in &cfg.rules {
        out.push(RuleMatchCount {
            rule_id: format!("class/{}", rule.id),
            engine: EngineKind::Class,
            glob: glob_label.clone(),
            matched_files: jvm_sources,
        });
    }
    out
}

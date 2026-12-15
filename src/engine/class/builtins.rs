use super::hierarchy::{ClassWorld, IndexedClass};
use super::matcher::match_method_call;
use crate::config::ClassConfig;
use crate::model::{Diagnostic, EngineKind, Severity};
use std::collections::BTreeSet;

const FIELD_INJECTION_ANNOTATIONS: &[&str] = &[
    "org.springframework.beans.factory.annotation.Autowired",
    "jakarta.inject.Inject",
    "javax.inject.Inject",
    "jakarta.annotation.Resource",
    "javax.annotation.Resource",
];

const REFLECTION_METHOD_PATTERNS: &[&str] = &[
    "java.lang.reflect.**",
    "java.lang.Class.forName",
    "java.lang.Class.getDeclared*",
    "java.lang.invoke.MethodHandles.privateLookupIn",
];

pub(crate) fn evaluate_builtins(
    cfg: &ClassConfig,
    world: &ClassWorld,
    active_indices: &[usize],
    diags: &mut Vec<Diagnostic>,
) {
    if cfg.forbid_reflection {
        for &idx in active_indices {
            check_reflection(&world.classes[idx], cfg.severity, diags);
        }
    }
    if cfg.forbid_field_injection {
        for &idx in active_indices {
            check_field_injection(&world.classes[idx], cfg.severity, diags);
        }
    }
    if cfg.forbid_package_cycles {
        for cycle in world.find_package_cycles(active_indices) {
            let pkg_list = cycle.packages.join(" -> ");
            let diag = Diagnostic::new(
                "class/forbid-package-cycles",
                EngineKind::Class,
                cfg.severity,
                &cycle.witness_file,
                cycle.witness_line,
                format!(
                    "Bytecode package cycle detected across [{} -> {}] (e.g. {})",
                    pkg_list, cycle.packages[0], cycle.witness_detail
                ),
            )
            .with_fingerprint_key(format!("class-pkg-cycle:{}", cycle.packages.join("|")))
            .with_why("Cyclic package dependencies couple modules together and hinder layering.")
            .with_hint(
                "Invert one dependency via an interface or extract shared types into a lower package.",
            )
            .with_related_files(cycle.related_files);
            diags.push(diag);
        }
    }
}

fn check_reflection(cls: &IndexedClass, severity: Severity, diags: &mut Vec<Diagnostic>) {
    let mut reported_calls = BTreeSet::new();
    let mut reported_types = BTreeSet::new();
    for call in &cls.parsed.method_calls {
        if REFLECTION_METHOD_PATTERNS
            .iter()
            .any(|pat| match_method_call(pat, &call.owner_fqn, &call.method_name))
        {
            let key = (call.line, call.owner_fqn.clone(), call.method_name.clone());
            if !reported_calls.insert(key) {
                continue;
            }
            reported_types.insert((call.line, call.owner_fqn.clone()));
            diags.push(
                Diagnostic::new(
                    "class/forbid-reflection",
                    EngineKind::Class,
                    severity,
                    &cls.display_file,
                    call.line,
                    format!(
                        "Class '{}' uses reflection API '{}.{}'",
                        cls.parsed.fqn, call.owner_fqn, call.method_name
                    ),
                )
                .with_fingerprint_key(format!(
                    "class-refl:{}:{}.{}",
                    cls.parsed.fqn, call.owner_fqn, call.method_name
                ))
                .with_why(
                    "Reflection bypasses static visibility boundaries and breaks AOT/static analysis.",
                )
                .with_hint(
                    "Replace reflective access with explicit interfaces or compile-time wiring.",
                ),
            );
        }
    }
    for tr in &cls.parsed.type_refs {
        if tr.target_fqn.starts_with("java.lang.reflect.") {
            if !reported_types.insert((tr.line, tr.target_fqn.clone())) {
                continue;
            }
            diags.push(
                Diagnostic::new(
                    "class/forbid-reflection",
                    EngineKind::Class,
                    severity,
                    &cls.display_file,
                    tr.line,
                    format!(
                        "Class '{}' references reflection type '{}'",
                        cls.parsed.fqn, tr.target_fqn
                    ),
                )
                .with_fingerprint_key(format!(
                    "class-refl-type:{}:{}",
                    cls.parsed.fqn, tr.target_fqn
                ))
                .with_why(
                    "Reflection bypasses static visibility boundaries and breaks AOT/static analysis.",
                )
                .with_hint("Remove direct `java.lang.reflect.*` references."),
            );
        }
    }
}

fn check_field_injection(cls: &IndexedClass, severity: Severity, diags: &mut Vec<Diagnostic>) {
    for fa in &cls.parsed.field_annotations {
        if FIELD_INJECTION_ANNOTATIONS.contains(&fa.annotation_fqn.as_str()) {
            diags.push(
                Diagnostic::new(
                    "class/forbid-field-injection",
                    EngineKind::Class,
                    severity,
                    &cls.display_file,
                    cls.parsed.first_line,
                    format!(
                        "Field '{}.{}' uses field injection annotation '@{}'",
                        cls.parsed.fqn, fa.field_name, fa.annotation_fqn
                    ),
                )
                .with_fingerprint_key(format!(
                    "class-field-inj:{}:{}:{}",
                    cls.parsed.fqn, fa.field_name, fa.annotation_fqn
                ))
                .with_why("Field injection hides required dependencies and makes unit testing harder.")
                .with_hint("Use constructor injection with `final` fields instead."),
            );
        }
    }
}

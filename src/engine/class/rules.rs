use super::hierarchy::{ClassWorld, IndexedClass};
use super::matcher::{match_method_call, matches_any_dot_pattern, matches_any_reside_in};
use crate::config::{ClassArchRule, ClassConfig, ClassRuleForbid, ClassRuleMust, ClassSelector};
use crate::model::{Diagnostic, EngineKind, Severity};
use regex::Regex;
use std::collections::BTreeSet;

pub(crate) fn evaluate_custom_rules(
    cfg: &ClassConfig,
    world: &ClassWorld,
    active_indices: &[usize],
    diags: &mut Vec<Diagnostic>,
) {
    for rule in &cfg.rules {
        let select_re = rule
            .select
            .name_matching
            .as_deref()
            .and_then(|p| Regex::new(p).ok());
        let must_re = rule
            .must
            .as_ref()
            .and_then(|m| m.name_matching.as_deref())
            .and_then(|p| Regex::new(p).ok());
        let severity = rule.severity.unwrap_or(cfg.severity);
        let rule_id = format!("class/{}", rule.id);

        for &idx in active_indices {
            let cls = &world.classes[idx];
            if !selector_matches(&rule.select, select_re.as_ref(), cls, world) {
                continue;
            }
            if let Some(ref must) = rule.must {
                check_must(rule, &rule_id, severity, must, must_re.as_ref(), cls, world, diags);
            }
            if let Some(ref forbid) = rule.forbid {
                check_forbid(rule, &rule_id, severity, forbid, cls, world, diags);
            }
        }
    }
}

fn selector_matches(
    sel: &ClassSelector,
    name_re: Option<&Regex>,
    cls: &IndexedClass,
    world: &ClassWorld,
) -> bool {
    if !sel.reside_in.is_empty()
        && !matches_any_reside_in(&sel.reside_in, &cls.parsed.fqn, &cls.parsed.package_name)
    {
        return false;
    }
    if let Some(re) = name_re {
        if !re.is_match(&cls.parsed.simple_name) {
            return false;
        }
    }
    if !sel.annotated_with.is_empty()
        && !cls
            .parsed
            .annotations
            .iter()
            .any(|a| matches_any_dot_pattern(&sel.annotated_with, a))
    {
        return false;
    }
    if !sel.modifiers.is_empty()
        && !sel.modifiers.iter().all(|m| cls.parsed.modifiers.contains(m))
    {
        return false;
    }
    if !sel.extend.is_empty() {
        let supers = world.all_superclasses(&cls.parsed.fqn);
        if !supers.iter().any(|s| matches_any_dot_pattern(&sel.extend, s)) {
            return false;
        }
    }
    if !sel.implement.is_empty() {
        let ifaces = world.all_interfaces(&cls.parsed.fqn);
        if !ifaces.iter().any(|i| matches_any_dot_pattern(&sel.implement, i)) {
            return false;
        }
    }
    true
}

#[allow(clippy::too_many_arguments)]
fn check_must(
    rule: &ClassArchRule,
    rule_id: &str,
    severity: Severity,
    must: &ClassRuleMust,
    must_re: Option<&Regex>,
    cls: &IndexedClass,
    world: &ClassWorld,
    diags: &mut Vec<Diagnostic>,
) {
    let fqn = &cls.parsed.fqn;
    let line = cls.parsed.first_line;

    if !must.reside_in.is_empty()
        && !matches_any_reside_in(&must.reside_in, fqn, &cls.parsed.package_name)
    {
        push_rule_diag(
            rule,
            rule_id,
            severity,
            &cls.display_file,
            line,
            format!("Class '{fqn}' must reside in one of [{}]", must.reside_in.join(", ")),
            format!("class-must-reside:{}:{fqn}", rule.id),
            diags,
        );
    }
    if let Some(re) = must_re {
        if !re.is_match(&cls.parsed.simple_name) {
            push_rule_diag(
                rule,
                rule_id,
                severity,
                &cls.display_file,
                line,
                format!(
                    "Class '{fqn}' simple name '{}' must match /{}/",
                    cls.parsed.simple_name,
                    re.as_str()
                ),
                format!("class-must-name:{}:{fqn}", rule.id),
                diags,
            );
        }
    }
    check_must_annotations_and_mods(rule, rule_id, severity, must, cls, diags);
    check_must_hierarchy(rule, rule_id, severity, must, cls, world, diags);
    if !must.not_depend_on.is_empty() {
        check_forbidden_deps(rule, rule_id, severity, &must.not_depend_on, cls, diags);
    }
}

fn check_must_annotations_and_mods(
    rule: &ClassArchRule,
    rule_id: &str,
    severity: Severity,
    must: &ClassRuleMust,
    cls: &IndexedClass,
    diags: &mut Vec<Diagnostic>,
) {
    let fqn = &cls.parsed.fqn;
    let line = cls.parsed.first_line;

    if !must.annotated_with.is_empty()
        && !cls
            .parsed
            .annotations
            .iter()
            .any(|a| matches_any_dot_pattern(&must.annotated_with, a))
    {
        push_rule_diag(
            rule,
            rule_id,
            severity,
            &cls.display_file,
            line,
            format!(
                "Class '{fqn}' must be annotated with one of [{}]",
                must.annotated_with.join(", ")
            ),
            format!("class-must-ann:{}:{fqn}", rule.id),
            diags,
        );
    }
    for ann in &cls.parsed.annotations {
        if matches_any_dot_pattern(&must.not_annotated_with, ann) {
            push_rule_diag(
                rule,
                rule_id,
                severity,
                &cls.display_file,
                line,
                format!("Class '{fqn}' must not be annotated with '@{ann}'"),
                format!("class-must-not-ann:{}:{fqn}:{ann}", rule.id),
                diags,
            );
        }
    }
    for req_mod in &must.modifiers {
        if !cls.parsed.modifiers.contains(req_mod) {
            push_rule_diag(
                rule,
                rule_id,
                severity,
                &cls.display_file,
                line,
                format!("Class '{fqn}' must have modifier '{req_mod:?}'"),
                format!("class-must-mod:{}:{fqn}:{req_mod:?}", rule.id),
                diags,
            );
        }
    }
}

fn check_must_hierarchy(
    rule: &ClassArchRule,
    rule_id: &str,
    severity: Severity,
    must: &ClassRuleMust,
    cls: &IndexedClass,
    world: &ClassWorld,
    diags: &mut Vec<Diagnostic>,
) {
    let fqn = &cls.parsed.fqn;
    let line = cls.parsed.first_line;
    if !must.extend.is_empty() {
        let supers = world.all_superclasses(fqn);
        if !supers.iter().any(|s| matches_any_dot_pattern(&must.extend, s)) {
            push_rule_diag(
                rule,
                rule_id,
                severity,
                &cls.display_file,
                line,
                format!("Class '{fqn}' must extend one of [{}]", must.extend.join(", ")),
                format!("class-must-ext:{}:{fqn}", rule.id),
                diags,
            );
        }
    }
    if !must.implement.is_empty() {
        let ifaces = world.all_interfaces(fqn);
        if !ifaces.iter().any(|i| matches_any_dot_pattern(&must.implement, i)) {
            push_rule_diag(
                rule,
                rule_id,
                severity,
                &cls.display_file,
                line,
                format!(
                    "Class '{fqn}' must implement one of [{}]",
                    must.implement.join(", ")
                ),
                format!("class-must-impl:{}:{fqn}", rule.id),
                diags,
            );
        }
    }
}

fn check_forbid(
    rule: &ClassArchRule,
    rule_id: &str,
    severity: Severity,
    forbid: &ClassRuleForbid,
    cls: &IndexedClass,
    world: &ClassWorld,
    diags: &mut Vec<Diagnostic>,
) {
    if !forbid.depend_on.is_empty() {
        check_forbidden_deps(rule, rule_id, severity, &forbid.depend_on, cls, diags);
    }
    if !forbid.depend_on_annotated.is_empty() {
        check_forbidden_annotated_deps(
            rule,
            rule_id,
            severity,
            &forbid.depend_on_annotated,
            cls,
            world,
            diags,
        );
    }
    if !forbid.call_methods.is_empty() {
        check_forbidden_calls(rule, rule_id, severity, &forbid.call_methods, cls, diags);
    }
    check_forbid_meta(rule, rule_id, severity, forbid, cls, world, diags);
}

fn check_forbidden_deps(
    rule: &ClassArchRule,
    rule_id: &str,
    severity: Severity,
    patterns: &[String],
    cls: &IndexedClass,
    diags: &mut Vec<Diagnostic>,
) {
    let mut reported = BTreeSet::new();
    for tr in &cls.parsed.type_refs {
        if tr.target_fqn == cls.parsed.fqn {
            continue;
        }
        let target_pkg = tr.target_fqn.rsplit_once('.').map_or("", |(p, _)| p);
        if matches_any_reside_in(patterns, &tr.target_fqn, target_pkg)
            && reported.insert((tr.line, tr.target_fqn.clone()))
        {
            push_rule_diag(
                rule,
                rule_id,
                severity,
                &cls.display_file,
                tr.line,
                format!(
                    "Class '{}' must not depend on '{}'",
                    cls.parsed.fqn, tr.target_fqn
                ),
                format!("class-dep:{}:{}:{}", rule.id, cls.parsed.fqn, tr.target_fqn),
                diags,
            );
        }
    }
}

fn check_forbidden_annotated_deps(
    rule: &ClassArchRule,
    rule_id: &str,
    severity: Severity,
    ann_patterns: &[String],
    cls: &IndexedClass,
    world: &ClassWorld,
    diags: &mut Vec<Diagnostic>,
) {
    let mut reported = BTreeSet::new();
    for tr in &cls.parsed.type_refs {
        if tr.target_fqn == cls.parsed.fqn {
            continue;
        }
        let Some(target_cls) = world.get(&tr.target_fqn) else {
            continue;
        };
        if let Some(matched_ann) = target_cls
            .parsed
            .annotations
            .iter()
            .find(|a| matches_any_dot_pattern(ann_patterns, a))
        {
            if reported.insert((tr.line, tr.target_fqn.clone())) {
                push_rule_diag(
                    rule,
                    rule_id,
                    severity,
                    &cls.display_file,
                    tr.line,
                    format!(
                        "Class '{}' must not depend on '{}' (annotated with '@{}')",
                        cls.parsed.fqn, tr.target_fqn, matched_ann
                    ),
                    format!("class-dep-ann:{}:{}:{}", rule.id, cls.parsed.fqn, tr.target_fqn),
                    diags,
                );
                if let Some(last) = diags.last_mut() {
                    last.related_files.push(target_cls.display_file.clone());
                }
            }
        }
    }
}

fn check_forbidden_calls(
    rule: &ClassArchRule,
    rule_id: &str,
    severity: Severity,
    patterns: &[String],
    cls: &IndexedClass,
    diags: &mut Vec<Diagnostic>,
) {
    let mut reported = BTreeSet::new();
    for call in &cls.parsed.method_calls {
        if patterns
            .iter()
            .any(|p| match_method_call(p, &call.owner_fqn, &call.method_name))
            && reported.insert((call.line, call.owner_fqn.clone(), call.method_name.clone()))
        {
            push_rule_diag(
                rule,
                rule_id,
                severity,
                &cls.display_file,
                call.line,
                format!(
                    "Class '{}' must not call '{}.{}'",
                    cls.parsed.fqn, call.owner_fqn, call.method_name
                ),
                format!(
                    "class-call:{}:{}:{}.{}",
                    rule.id, cls.parsed.fqn, call.owner_fqn, call.method_name
                ),
                diags,
            );
        }
    }
}

fn check_forbid_meta(
    rule: &ClassArchRule,
    rule_id: &str,
    severity: Severity,
    forbid: &ClassRuleForbid,
    cls: &IndexedClass,
    world: &ClassWorld,
    diags: &mut Vec<Diagnostic>,
) {
    let fqn = &cls.parsed.fqn;
    let line = cls.parsed.first_line;
    for ann in &cls.parsed.annotations {
        if matches_any_dot_pattern(&forbid.annotated_with, ann) {
            push_rule_diag(
                rule,
                rule_id,
                severity,
                &cls.display_file,
                line,
                format!("Class '{fqn}' must not be annotated with '@{ann}'"),
                format!("class-forbid-ann:{}:{fqn}:{ann}", rule.id),
                diags,
            );
        }
    }
    if !forbid.extend.is_empty() {
        for sup in world.all_superclasses(fqn) {
            if matches_any_dot_pattern(&forbid.extend, &sup) {
                push_rule_diag(
                    rule,
                    rule_id,
                    severity,
                    &cls.display_file,
                    line,
                    format!("Class '{fqn}' must not extend '{sup}'"),
                    format!("class-forbid-ext:{}:{fqn}:{sup}", rule.id),
                    diags,
                );
            }
        }
    }
    if !forbid.implement.is_empty() {
        for iface in world.all_interfaces(fqn) {
            if matches_any_dot_pattern(&forbid.implement, &iface) {
                push_rule_diag(
                    rule,
                    rule_id,
                    severity,
                    &cls.display_file,
                    line,
                    format!("Class '{fqn}' must not implement '{iface}'"),
                    format!("class-forbid-impl:{}:{fqn}:{iface}", rule.id),
                    diags,
                );
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn push_rule_diag(
    rule: &ClassArchRule,
    rule_id: &str,
    severity: Severity,
    file: &str,
    line: usize,
    message: String,
    fp_key: String,
    diags: &mut Vec<Diagnostic>,
) {
    let mut diag = Diagnostic::new(rule_id, EngineKind::Class, severity, file, line, message)
        .with_fingerprint_key(fp_key);
    if let Some(ref why) = rule.why {
        diag = diag.with_why(why.clone());
    } else if let Some(ref desc) = rule.description {
        diag = diag.with_why(desc.clone());
    }
    if let Some(ref hint) = rule.hint {
        diag = diag.with_hint(hint.clone());
    }
    diags.push(diag);
}

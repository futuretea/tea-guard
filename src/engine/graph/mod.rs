mod cycles;
mod forbid;
#[cfg(test)]
mod tests;
mod unreachable;

pub use unreachable::run_unreachable;

use crate::config::{GraphConfig, LayerDef, LayerStack};
use crate::model::{
    sort_diagnostics, AppError, Diagnostic, EngineKind, ImportEdge, ImportTarget, RuleMatchCount,
    Severity,
};
use globset::{GlobBuilder, GlobMatcher, GlobSet, GlobSetBuilder};
use std::collections::BTreeSet;

pub fn run_graph(
    cfg: &GraphConfig,
    edges: &[ImportEdge],
    changed_files: Option<&BTreeSet<String>>,
) -> Result<Vec<Diagnostic>, AppError> {
    let mut diags = Vec::new();
    check_no_relative_parent(cfg, edges, &mut diags)?;
    check_layer_stacks(cfg, edges, &mut diags)?;
    check_isolate(cfg, edges, &mut diags)?;
    cycles::check_no_cycles(cfg, edges, changed_files, &mut diags)?;
    forbid::check_forbid_imports(cfg, edges, &mut diags)?;
    sort_diagnostics(&mut diags);
    Ok(diags)
}

pub fn collect_rule_matches(cfg: &GraphConfig, files: &[String]) -> Vec<RuleMatchCount> {
    let mut out = Vec::new();
    for r in &cfg.no_relative_parent {
        add_rule_matches(&mut out, "graph/no-relative-parent", &r.paths, None, &r.exclude, files);
    }
    for s in &cfg.layer_stacks {
        if let Some(sc) = &s.scope {
            add_rule_matches(&mut out, &format!("graph/layer/{}", s.name), std::slice::from_ref(sc), None, &s.exclude, files);
        }
        for l in &s.layers {
            add_rule_matches(&mut out, &format!("graph/layer/{}/{}", s.name, l.name), &l.paths, s.scope.as_deref(), &s.exclude, files);
        }
    }
    for r in &cfg.isolate {
        add_rule_matches(&mut out, &format!("graph/isolate/{}", r.name), std::slice::from_ref(&r.pattern), None, &r.exclude, files);
    }
    for r in cfg.no_cycles.iter().filter(|r| !r.from_default) {
        add_rule_matches(&mut out, &format!("graph/no-cycles/{}", r.name), &r.paths, None, &r.exclude, files);
    }
    for r in &cfg.forbid_imports {
        add_rule_matches(&mut out, &format!("graph/forbid/{}", r.name), &r.from, None, &r.except_from, files);
    }
    for r in &cfg.no_unreachable {
        add_rule_matches(&mut out, &format!("graph/no-unreachable/{}", r.name), &r.scope, None, &r.exclude, files);
    }
    out
}

fn add_rule_matches(
    out: &mut Vec<RuleMatchCount>,
    rule_id: &str,
    pats: &[String],
    scope: Option<&str>,
    exc: &[String],
    files: &[String],
) {
    let sc = scope.and_then(|s| compile_glob(s).ok());
    let ex = compile_glob_set(exc).ok();
    for pat in pats {
        let matched_files = compile_glob(pat)
            .map(|m| {
                files
                    .iter()
                    .filter(|f| {
                        m.is_match(f.as_str())
                            && sc.as_ref().is_none_or(|s| s.is_match(f.as_str()))
                            && !ex.as_ref().is_some_and(|e| e.is_match(f.as_str()))
                    })
                    .count()
            })
            .unwrap_or(0);
        out.push(RuleMatchCount {
            rule_id: rule_id.to_string(),
            engine: EngineKind::Graph,
            glob: pat.clone(),
            matched_files,
        });
    }
}

pub(super) fn compile_glob(pat: &str) -> Result<GlobMatcher, AppError> {
    GlobBuilder::new(pat)
        .literal_separator(true)
        .build()
        .map(|g| g.compile_matcher())
        .map_err(|e| AppError::Config(format!("invalid glob '{pat}': {e}")))
}

pub(super) fn compile_glob_set(pats: &[String]) -> Result<GlobSet, AppError> {
    let mut b = GlobSetBuilder::new();
    for pat in pats {
        b.add(
            GlobBuilder::new(pat)
                .literal_separator(true)
                .build()
                .map_err(|e| AppError::Config(format!("invalid glob '{pat}': {e}")))?,
        );
    }
    b.build()
        .map_err(|e| AppError::Config(format!("failed to compile glob set: {e}")))
}

pub(super) fn matches_internal(target: &ImportTarget, pred: impl Fn(&str) -> bool) -> bool {
    match target {
        ImportTarget::InternalFile(p) => pred(p),
        ImportTarget::InternalPackage(pkg) => pred(pkg) || pred(&format!("{pkg}/_")),
        ImportTarget::External(_) => false,
    }
}

pub(super) fn target_display(target: &ImportTarget) -> &str {
    match target {
        ImportTarget::InternalFile(p)
        | ImportTarget::InternalPackage(p)
        | ImportTarget::External(p) => p,
    }
}

pub(super) fn with_why_hint(
    mut d: Diagnostic,
    why: Option<&str>,
    hint: Option<&str>,
) -> Diagnostic {
    if let Some(w) = why {
        d = d.with_why(w);
    }
    if let Some(h) = hint {
        d = d.with_hint(h);
    }
    d
}

pub(super) fn parent_dir(path: &str) -> String {
    path.rsplit_once('/').map_or_else(|| ".".into(), |(dir, _)| dir.into())
}

fn check_no_relative_parent(
    cfg: &GraphConfig,
    edges: &[ImportEdge],
    diags: &mut Vec<Diagnostic>,
) -> Result<(), AppError> {
    for rule in &cfg.no_relative_parent {
        let (paths, exclude) = (compile_glob_set(&rule.paths)?, compile_glob_set(&rule.exclude)?);
        for edge in edges
            .iter()
            .filter(|e| e.is_relative_parent && paths.is_match(&e.from_file) && !exclude.is_match(&e.from_file))
        {
            let spec = if edge.raw_specifier.is_empty() {
                target_display(&edge.target)
            } else {
                &edge.raw_specifier
            };
            let d = Diagnostic::new(
                "graph/no-relative-parent",
                EngineKind::Graph,
                rule.severity,
                &edge.from_file,
                edge.line,
                format!("Relative parent import '{spec}' is forbidden"),
            );
            diags.push(with_why_hint(d, rule.why.as_deref(), rule.hint.as_deref()));
        }
    }
    Ok(())
}

type CompiledLayer<'a> = (
    &'a LayerDef,
    Vec<GlobMatcher>,
    Option<Vec<(&'a str, Option<GlobMatcher>)>>,
);

/// Compiled matcher for classifying files into a `LayerStack` using the same
/// `scope`, `exclude`, and bottom-up precedence rules as `check_layer_stacks`.
pub struct LayerStackMatcher {
    scope: Option<GlobMatcher>,
    exclude: GlobSet,
    layers: Vec<GlobSet>,
}

impl LayerStackMatcher {
    pub fn compile(stack: &LayerStack) -> Result<Self, AppError> {
        let scope = stack.scope.as_deref().map(compile_glob).transpose()?;
        let exclude = compile_glob_set(&stack.exclude)?;
        let layers = stack
            .layers
            .iter()
            .map(|def| compile_glob_set(&def.paths))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            scope,
            exclude,
            layers,
        })
    }

    pub fn layer_count(&self) -> usize {
        self.layers.len()
    }

    /// Return the 0-based bottom-up layer index for `norm_path`.
    pub fn match_file(&self, norm_path: &str) -> Option<usize> {
        if self.scope.as_ref().is_some_and(|s| !s.is_match(norm_path)) {
            return None;
        }
        if self.exclude.is_match(norm_path) {
            return None;
        }
        self.layers.iter().position(|g| g.is_match(norm_path))
    }
}

fn compile_layers(stack: &LayerStack) -> Result<Vec<CompiledLayer<'_>>, AppError> {
    let names: BTreeSet<&str> = stack.layers.iter().map(|l| l.name.as_str()).collect();
    stack
        .layers
        .iter()
        .map(|def| {
            let paths = def.paths.iter().map(|p| compile_glob(p)).collect::<Result<Vec<_>, _>>()?;
            let allow = def
                .can_import
                .as_ref()
                .map(|es| {
                    es.iter()
                        .map(|e| {
                            Ok((
                                e.as_str(),
                                if names.contains(e.as_str()) { None } else { Some(compile_glob(e)?) },
                            ))
                        })
                        .collect::<Result<Vec<_>, AppError>>()
                })
                .transpose()?;
            Ok((def, paths, allow))
        })
        .collect()
}

fn find_layer(layers: &[CompiledLayer<'_>], pred: impl Fn(&GlobMatcher) -> bool) -> Option<(usize, usize)> {
    layers
        .iter()
        .enumerate()
        .find_map(|(li, (_, paths, _))| paths.iter().position(&pred).map(|gi| (li, gi)))
}

fn is_layer_edge_allowed(
    stack: &LayerStack,
    layers: &[CompiledLayer<'_>],
    (si, sg): (usize, usize),
    (di, dg): (usize, usize),
    target: &ImportTarget,
) -> bool {
    let ((src, _, allow), (dst, _, _)) = (&layers[si], &layers[di]);
    let same_ok = si == di && (src.allow_same_layer.unwrap_or(stack.allow_same_layer) || sg == dg);
    if let Some(list) = allow {
        return same_ok
            || list.iter().any(|(raw, g)| {
                *raw == dst.name || g.as_ref().is_some_and(|m| matches_internal(target, |p| m.is_match(p)))
            });
    }
    if si == di { same_ok } else { si > di }
}

fn check_layer_stacks(
    cfg: &GraphConfig,
    edges: &[ImportEdge],
    diags: &mut Vec<Diagnostic>,
) -> Result<(), AppError> {
    for stack in &cfg.layer_stacks {
        let scope = stack.scope.as_deref().map(compile_glob).transpose()?;
        let exclude = compile_glob_set(&stack.exclude)?;
        let layers = compile_layers(stack)?;
        for edge in edges {
            if matches!(edge.target, ImportTarget::External(_)) || exclude.is_match(&edge.from_file) {
                continue;
            }
            if scope.as_ref().is_some_and(|s| {
                !s.is_match(&edge.from_file) || !matches_internal(&edge.target, |p| s.is_match(p))
            }) {
                continue;
            }
            let (Some(src_pos), Some(dst_pos)) = (
                find_layer(&layers, |m| m.is_match(&edge.from_file)),
                find_layer(&layers, |m| matches_internal(&edge.target, |p| m.is_match(p))),
            ) else {
                continue;
            };
            if !is_layer_edge_allowed(stack, &layers, src_pos, dst_pos, &edge.target) {
                diags.push(layer_diag(stack, layers[src_pos.0].0, layers[dst_pos.0].0, src_pos.0 == dst_pos.0, edge));
            }
        }
    }
    Ok(())
}

fn layer_diag(
    stack: &LayerStack,
    src: &LayerDef,
    dst: &LayerDef,
    same: bool,
    edge: &ImportEdge,
) -> Diagnostic {
    let tgt = target_display(&edge.target);
    let (msg, hint) = if same {
        (
            format!("Same-layer import forbidden in '{}' (layer '{}'): '{}' -> '{tgt}'", stack.name, src.name, edge.from_file),
            format!("Move shared code to a lower layer or set allow_same_layer: true on '{}'", src.name),
        )
    } else if src.can_import.is_some() {
        (
            format!("Layer '{}' in '{}' cannot import layer '{}' ('{tgt}')", src.name, stack.name, dst.name),
            format!("Only targets listed in '{}.can_import' are allowed", src.name),
        )
    } else {
        (
            format!("Upward import forbidden in '{}': layer '{}' cannot import higher layer '{}' ('{tgt}')", stack.name, src.name, dst.name),
            format!("Invert the dependency or move shared code to layer '{}' or below", src.name),
        )
    };
    Diagnostic::new(
        format!("graph/layer/{}", stack.name),
        EngineKind::Graph,
        Severity::Error,
        &edge.from_file,
        edge.line,
        msg,
    )
    .with_hint(hint)
}

fn extract_sibling<'a>(path: &'a str, prefix: &str) -> Option<&'a str> {
    path.strip_prefix(prefix)?.split('/').next().filter(|s| !s.is_empty())
}

fn check_isolate(
    cfg: &GraphConfig,
    edges: &[ImportEdge],
    diags: &mut Vec<Diagnostic>,
) -> Result<(), AppError> {
    for rule in &cfg.isolate {
        let pat = compile_glob(&rule.pattern)?;
        let segs: Vec<&str> = rule.pattern.split('/').collect();
        let idx = segs
            .iter()
            .position(|&s| s == "*")
            .ok_or_else(|| AppError::Config(format!("isolate pattern '{}' must contain a `*` segment", rule.pattern)))?;
        let prefix = if idx == 0 { String::new() } else { format!("{}/", segs[..idx].join("/")) };
        let (exclude, shared) = (compile_glob_set(&rule.exclude)?, compile_glob_set(&rule.allow_shared)?);
        for edge in edges {
            if exclude.is_match(&edge.from_file)
                || !pat.is_match(&edge.from_file)
                || !matches_internal(&edge.target, |p| pat.is_match(p))
                || matches_internal(&edge.target, |p| shared.is_match(p))
            {
                continue;
            }
            let (ImportTarget::InternalFile(dst) | ImportTarget::InternalPackage(dst)) = &edge.target else {
                continue;
            };
            let (Some(s1), Some(s2)) = (extract_sibling(&edge.from_file, &prefix), extract_sibling(dst, &prefix)) else {
                continue;
            };
            if s1 != s2 {
                let d = Diagnostic::new(
                    format!("graph/isolate/{}", rule.name),
                    EngineKind::Graph,
                    Severity::Error,
                    &edge.from_file,
                    edge.line,
                    format!("Cross-sibling import forbidden by isolate '{}': '{}' -> '{}' ('{dst}')", rule.name, s1, s2),
                )
                .with_hint(format!("Move shared code out of '{s2}' or add it to `allow_shared`"));
                diags.push(with_why_hint(d, rule.why.as_deref(), None));
            }
        }
    }
    Ok(())
}

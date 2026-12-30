use crate::cli::ReportFormat;
use crate::config::{EffectiveConfig, SizeConfig};
use crate::engine::pattern::{self, CompiledPatterns};
use crate::engine::size;
use crate::lang::{self, syntax, ParsedFile, ResolverContext};
use crate::model::{
    AppError, CloneFragment, CommentLine, Diagnostic, DiffBaseline, FileSnapshot, FunctionMetric,
    IgnoreDirective, ImportEdge, Language, SourceFileMeta, StaleOverrideEntry, UnresolvedImport,
};
use rayon::prelude::*;
use std::collections::HashMap;
use std::sync::OnceLock;

pub(super) enum Mode<'a> {
    Check(Option<&'a DiffBaseline>),
    Files(Option<&'a DiffBaseline>),
    Report(ReportFormat),
}

pub(super) struct ReportSource {
    pub meta: SourceFileMeta,
    pub comments: Vec<CommentLine>,
    pub entrypoint: bool,
}

/// Only owned facts escape the worker. No syntax tree is needed by a repository-wide engine.
#[derive(Default)]
pub(super) struct Analysis {
    // A source with no functions must still participate in reachability and HTML output.
    pub functions: HashMap<String, Vec<FunctionMetric>>,
    pub imports: Vec<ImportEdge>,
    pub unresolved: Vec<UnresolvedImport>,
    pub rust_mod_edges: Vec<(String, String)>,
    pub ignores: Vec<IgnoreDirective>,
    pub report_sources: Vec<ReportSource>,
    pub clone_fragments: Vec<CloneFragment>,
}

impl Analysis {
    pub(super) fn run_size(
        &self,
        cfg: &SizeConfig,
        files: &[FileSnapshot],
        baseline: Option<&DiffBaseline>,
    ) -> Result<Vec<Diagnostic>, AppError> {
        size::run_with_metrics(
            cfg,
            files,
            |path| self.functions.get(path).map(Vec::as_slice),
            baseline,
        )
    }

    pub(super) fn stale_overrides(
        &self,
        cfg: &SizeConfig,
        files: &[FileSnapshot],
    ) -> Vec<StaleOverrideEntry> {
        size::stale_overrides_with_metrics(cfg, files, |path| {
            self.functions.get(path).map(Vec::as_slice)
        })
    }
}

#[derive(Default)]
struct PathAnalysis {
    functions: Option<Vec<FunctionMetric>>,
    imports: Vec<ImportEdge>,
    unresolved: Vec<UnresolvedImport>,
    rust_mod_edges: Vec<(String, String)>,
    report_sources: Vec<ReportSource>,
    diagnostics: Vec<Diagnostic>,
    ignores: Vec<IgnoreDirective>,
    invalid_ignores: Vec<Diagnostic>,
    clone_fragments: Vec<CloneFragment>,
}

fn clone_extract_thresholds(cfg: &EffectiveConfig, mode: &Mode<'_>) -> Option<(usize, usize)> {
    match mode {
        Mode::Check(_) if cfg.clones.enabled => Some((cfg.clones.min_nodes, cfg.clones.min_lines)),
        Mode::Report(_) => match (cfg.radar.top_clones > 0, cfg.clones.enabled) {
            (true, true) => Some((
                cfg.radar.clone_min_nodes.min(cfg.clones.min_nodes),
                cfg.radar.clone_min_lines.min(cfg.clones.min_lines),
            )),
            (true, false) => Some((cfg.radar.clone_min_nodes, cfg.radar.clone_min_lines)),
            (false, true) => Some((cfg.clones.min_nodes, cfg.clones.min_lines)),
            (false, false) => None,
        },
        _ => None,
    }
}

pub(super) fn analyze(
    cfg: &EffectiveConfig,
    files: &[FileSnapshot],
    ctx: &ResolverContext,
    mode: Mode<'_>,
) -> (Analysis, Result<Vec<Diagnostic>, AppError>) {
    let (baseline, need_mods) = match mode {
        Mode::Check(b) => (b, !cfg.graph.no_unreachable.is_empty()),
        Mode::Files(b) => (b, false),
        Mode::Report(_) => (None, true),
    };
    let clone_thresholds = clone_extract_thresholds(cfg, &mode);
    let ignores_only = matches!(mode, Mode::Report(format) if format != ReportFormat::Html);
    // Check must validate queries even on empty input. Plain reports can wait for an ignore.
    let compile = || CompiledPatterns::compile(&cfg.pattern);
    let patterns = if ignores_only {
        OnceLock::new()
    } else {
        OnceLock::from(compile())
    };
    // Scans are sorted by normalized path. Preserve the old path maps' last-wins
    // lookup for patterns and source text without retaining trees across paths.
    let results = files
        .par_chunk_by(|a, b| a.rel_path == b.rel_path)
        .map(|group| {
            let (source, others) = group.split_last().unwrap();
            let parsed = lang::parse_file(source, ctx);
            let mut result = PathAnalysis::default();
            for file in group {
                let (ignores, invalid) = pattern::file_ignores(file, parsed.as_ref());
                result.ignores.extend(ignores);
                result.invalid_ignores.extend(invalid);
            }
            if !ignores_only || !result.ignores.is_empty() {
                if let Ok(rules) = patterns.get_or_init(compile) {
                    for file in group {
                        result.diagnostics.extend(rules.check_file(
                            file,
                            parsed.as_ref(),
                            baseline,
                        ));
                    }
                }
            }
            let earlier = others.iter().filter_map(|f| lang::parse_file(f, ctx));
            for pf in earlier.chain(parsed) {
                result.record_source(pf, source, ctx, &mode, need_mods, clone_thresholds);
            }
            (source.rel_path.as_str(), result)
        })
        .collect();
    let (analysis, diagnostics) = collect_results(results);
    let pattern_res = patterns.into_inner().transpose().map(|_| diagnostics);
    (analysis, pattern_res)
}

impl PathAnalysis {
    fn record_source(
        &mut self,
        pf: ParsedFile,
        source: &FileSnapshot,
        ctx: &ResolverContext,
        mode: &Mode<'_>,
        need_mods: bool,
        clone_thresholds: Option<(usize, usize)>,
    ) {
        if need_mods && pf.language == Language::Rust {
            self.rust_mod_edges.extend(lang::rust::declared_mod_edges(
                &pf,
                &source.content,
                &ctx.scanned_files,
            ));
        }
        if let Some((min_nodes, min_lines)) = clone_thresholds {
            self.clone_fragments.extend(syntax::extract_clone_fragments(
                &pf,
                &source.content,
                min_nodes,
                min_lines,
            ));
        }
        if matches!(mode, Mode::Report(_)) {
            self.report_sources.push(ReportSource {
                entrypoint: is_entrypoint(&pf, &source.content),
                meta: SourceFileMeta {
                    file: pf.rel_path,
                    loc: source.line_count,
                    language: pf.language.canonical_family().to_string(),
                },
                comments: pf.comments,
            });
        }
        self.functions = Some(pf.functions);
        if !matches!(mode, Mode::Files(_)) {
            self.imports.extend(pf.imports);
            self.unresolved.extend(pf.unresolved_imports);
        }
    }
}

fn collect_results(results: Vec<(&str, PathAnalysis)>) -> (Analysis, Vec<Diagnostic>) {
    let mut analysis = Analysis::default();
    let mut diagnostics = Vec::new();
    let mut invalid_ignores = Vec::new();
    for (path, result) in results {
        if let Some(functions) = result.functions {
            analysis.functions.insert(path.to_owned(), functions);
        }
        analysis.imports.extend(result.imports);
        analysis.unresolved.extend(result.unresolved);
        analysis.rust_mod_edges.extend(result.rust_mod_edges);
        analysis.report_sources.extend(result.report_sources);
        analysis.ignores.extend(result.ignores);
        analysis.clone_fragments.extend(result.clone_fragments);
        diagnostics.extend(result.diagnostics);
        invalid_ignores.extend(result.invalid_ignores);
    }
    diagnostics.extend(invalid_ignores);
    (analysis, diagnostics)
}

fn is_entrypoint(pf: &ParsedFile, src: &str) -> bool {
    let has_main = || pf.functions.iter().any(|f| f.name == "main");
    match pf.language {
        Language::Go => lang::go::is_package_main(pf.tree.root_node(), src),
        Language::Java => lang::java::has_main_method(pf.tree.root_node(), src),
        Language::Kotlin | Language::C | Language::Cpp => has_main(),
        Language::Scala => has_main() || lang::jvm::scala::extends_app(src),
        Language::Swift => lang::swift::has_main_attribute(src),
        Language::CSharp => lang::csharp::has_entrypoint(pf.tree.root_node(), src),
        _ => false,
    }
}

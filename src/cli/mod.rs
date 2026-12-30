use clap::{Args, Parser, Subcommand, ValueEnum};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum OutputFormat {
    Human,
    Agent,
    Json,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ReportFormat {
    Human,
    Agent,
    Json,
    Html,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CheckOutputFormat {
    Human,
    Agent,
    Json,
    Github,
    Sarif,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
pub enum FailOnLevel {
    #[default]
    Error,
    Warn,
    None,
}

#[derive(Debug, Parser)]
#[command(
    name = "tea-guard",
    version,
    about = "Cross-language repository entropy control and architecture gate CLI"
)]
pub struct Cli {
    /// Explicit path to tea-guard.yaml configuration file
    #[arg(long, global = true)]
    pub config: Option<PathBuf>,

    /// Repository root directory (defaults to current directory)
    #[arg(long, global = true)]
    pub root: Option<PathBuf>,

    #[command(subcommand)]
    pub command: Commands,
}

#[derive(Debug, Subcommand)]
pub enum Commands {
    /// Run architecture, size, pattern, and plugin checks
    Check(CheckArgs),
    /// Generate a read-only repository entropy report (always exits 0 when config is valid)
    Report(ReportArgs),
    /// Authorize configured external plugins for this repository in user trust ledger
    Trust,
    /// Create a starter tea-guard.yaml configuration file
    Init(InitArgs),
    /// Run pure-static pass/fail self-verification fixture tests for configured rules
    Test(TestArgs),
    /// List and explain active, disabled, and locked rules in the effective configuration
    Rules(RulesArgs),
}

#[derive(Debug, Args)]
pub struct CheckArgs {
    /// Check changes against a Git revision or merge-base (`<base>...` / `<base>...HEAD`)
    #[arg(long, conflicts_with_all = ["all", "staged"])]
    pub diff: Option<String>,

    /// Check the entire repository instead of diff mode
    #[arg(long, conflicts_with_all = ["diff", "staged"])]
    pub all: bool,

    /// Check staged Git index changes against HEAD (for pre-commit hooks; ignores unstaged edits)
    #[arg(long, conflicts_with_all = ["diff", "all", "files", "write_baseline", "prune_baseline"])]
    pub staged: bool,

    /// Limit reported diagnostics to path(s) or glob(s) while keeping full-repository graph context (repeatable)
    #[arg(long = "scope", value_name = "PATH|GLOB", conflicts_with_all = ["files", "write_baseline", "prune_baseline"])]
    pub scope: Vec<String>,

    /// Fast file-local check for specific file(s) without scanning the full repository (ideal for hooks)
    #[arg(long = "files", value_name = "PATH", num_args = 1.., conflicts_with_all = ["scope", "staged", "write_baseline", "prune_baseline"])]
    pub files: Vec<PathBuf>,

    /// Output format
    #[arg(long, value_enum, default_value_t = CheckOutputFormat::Human)]
    pub format: CheckOutputFormat,

    /// Write check output to a file instead of stdout
    #[arg(short = 'o', long, value_name = "PATH")]
    pub output: Option<PathBuf>,

    /// Diagnostic severity threshold that triggers exit code 1 (`error`, `warn`, or `none`)
    #[arg(long, value_enum, default_value_t = FailOnLevel::Error)]
    pub fail_on: FailOnLevel,

    /// Custom exit code (3..=255) when warnings remain and `--fail-on` does not already fail
    #[arg(long, value_name = "CODE")]
    pub warning_exit_code: Option<u8>,

    /// Audit mode: bypass inline ignore directives in memory without modifying files
    #[arg(long, conflicts_with_all = ["write_baseline", "prune_baseline"])]
    pub no_inline_ignores: bool,

    /// Explicitly trust and execute all configured external plugins unconditionally (avoid on untrusted PR CI)
    #[arg(long)]
    pub trust_plugins: bool,

    /// Explicitly trust specific external plugin(s) by content fingerprint (`<id>=<sha256>`).
    /// Repeatable; can also be supplied via `TEA_GUARD_TRUSTED_PLUGINS` (comma or newline separated).
    #[arg(long = "trust-plugin", value_name = "ID=SHA256")]
    pub trust_plugin: Vec<String>,

    /// Write or refresh the configured external baseline file from a full repository scan
    #[arg(long, conflicts_with_all = ["diff", "staged", "scope", "files", "prune_baseline", "no_inline_ignores"])]
    pub write_baseline: bool,

    /// Prune fixed or duplicate entries from the configured baseline file (strictly shrink-only; never adds new violations)
    #[arg(long, conflicts_with_all = ["diff", "staged", "scope", "files", "write_baseline", "no_inline_ignores"])]
    pub prune_baseline: bool,

    /// Include unresolved import blind spots in output
    #[arg(long)]
    pub verbose: bool,
}

#[derive(Debug, Args)]
pub struct ReportArgs {
    /// Output format
    #[arg(long, value_enum, default_value_t = ReportFormat::Human)]
    pub format: ReportFormat,

    /// Write the rendered report to a file instead of stdout
    #[arg(short = 'o', long, value_name = "PATH")]
    pub output: Option<PathBuf>,

    /// Open the generated HTML report in the default browser (requires `--format html`)
    #[arg(long)]
    pub open: bool,

    /// Limit report metrics to path(s) or glob(s) while keeping full-repository graph context (repeatable)
    #[arg(long = "scope", value_name = "PATH|GLOB")]
    pub scope: Vec<String>,

    /// Include detailed unresolved import locations
    #[arg(long)]
    pub verbose: bool,

    /// Exclude common test files from hotspot, growth, and fix-streak metrics
    #[arg(long)]
    pub exclude_tests: bool,
}

#[derive(Debug, Args)]
pub struct InitArgs {
    /// Overwrite existing tea-guard.yaml
    #[arg(long)]
    pub force: bool,

    /// Write the minimal static template instead of scanning the repository
    #[arg(long)]
    pub minimal: bool,
}

#[derive(Debug, Args)]
pub struct TestArgs {
    /// Repository-relative directory containing pass/fail rule fixtures (defaults to governance.fixtures_dir or .tea-guard/tests)
    #[arg(long)]
    pub fixtures: Option<PathBuf>,

    /// Run only fixture case(s) matching the specified rule ID (repeatable)
    #[arg(long = "rule", value_name = "RULE_ID")]
    pub rule: Vec<String>,

    /// Also run a pure-static full-repository scan for tested rule(s) to report existing violation counts and samples
    #[arg(long)]
    pub scan_repo: bool,

    /// Maximum number of sample locations to show per rule with `--scan-repo`
    #[arg(long, default_value_t = 5)]
    pub sample_limit: usize,

    /// Output format
    #[arg(long, value_enum, default_value_t = OutputFormat::Human)]
    pub format: OutputFormat,
}

#[derive(Debug, Args)]
pub struct RulesArgs {
    /// Filter rules by engine (e.g. graph, size, clones, pattern, structure, docs, co-change, sync, openapi, sql, class, plugin, meta)
    #[arg(long)]
    pub engine: Option<String>,

    /// Show only locked rules
    #[arg(long)]
    pub locked_only: bool,

    /// Include disabled rules in output
    #[arg(long)]
    pub include_disabled: bool,

    /// Explain a specific rule ID (exact match or prefix) in detail
    #[arg(long, value_name = "RULE_ID")]
    pub explain: Option<String>,

    /// Output format
    #[arg(long, value_enum, default_value_t = OutputFormat::Human)]
    pub format: OutputFormat,
}

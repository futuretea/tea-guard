use clap::{Args, Parser, Subcommand, ValueEnum};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum OutputFormat {
    Human,
    Agent,
    Json,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CheckOutputFormat {
    Human,
    Agent,
    Json,
    Github,
    Sarif,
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
}

#[derive(Debug, Args)]
pub struct CheckArgs {
    /// Check changes against a Git revision (default: HEAD in Git repos)
    #[arg(long, conflicts_with = "all")]
    pub diff: Option<String>,

    /// Check the entire repository instead of diff mode
    #[arg(long, conflicts_with = "diff")]
    pub all: bool,

    /// Output format
    #[arg(long, value_enum, default_value_t = CheckOutputFormat::Human)]
    pub format: CheckOutputFormat,

    /// Explicitly trust and execute all configured external plugins unconditionally (avoid on untrusted PR CI)
    #[arg(long)]
    pub trust_plugins: bool,

    /// Explicitly trust specific external plugin(s) by content fingerprint (`<id>=<sha256>`).
    /// Repeatable; can also be supplied via `TEA_GUARD_TRUSTED_PLUGINS` (comma or newline separated).
    #[arg(long = "trust-plugin", value_name = "ID=SHA256")]
    pub trust_plugin: Vec<String>,

    /// Write or refresh the configured external baseline file from a full repository scan
    #[arg(long, conflicts_with = "diff")]
    pub write_baseline: bool,

    /// Include unresolved import blind spots in output
    #[arg(long)]
    pub verbose: bool,
}

#[derive(Debug, Args)]
pub struct ReportArgs {
    /// Output format
    #[arg(long, value_enum, default_value_t = OutputFormat::Human)]
    pub format: OutputFormat,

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

    /// Output format
    #[arg(long, value_enum, default_value_t = OutputFormat::Human)]
    pub format: OutputFormat,
}

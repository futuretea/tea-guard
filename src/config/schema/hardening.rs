use super::{default_error_severity, default_true};
use crate::model::Severity;
use serde::{Deserialize, Serialize};

pub const RECOMMENDED_PNPM_MIN_RELEASE_AGE_MINUTES: u64 = 10_080;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackageHardeningConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_pnpm_min_release_age")]
    pub pnpm_min_release_age_minutes: u64,
    #[serde(default = "default_true")]
    pub require_pnpm_block_exotic_subdeps: bool,
    #[serde(default = "default_true")]
    pub require_pnpm_trust_policy: bool,
    #[serde(default = "default_true")]
    pub forbid_exotic_deps: bool,
    #[serde(default)]
    pub allowlist: Vec<String>,
    #[serde(default = "default_error_severity")]
    pub severity: Severity,
}

impl Default for PackageHardeningConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            pnpm_min_release_age_minutes: RECOMMENDED_PNPM_MIN_RELEASE_AGE_MINUTES,
            require_pnpm_block_exotic_subdeps: true,
            require_pnpm_trust_policy: true,
            forbid_exotic_deps: true,
            allowlist: Vec::new(),
            severity: Severity::Error,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawPackageHardeningConfig {
    pub(crate) enabled: Option<bool>,
    pub(crate) pnpm_min_release_age_minutes: Option<u64>,
    pub(crate) require_pnpm_block_exotic_subdeps: Option<bool>,
    pub(crate) require_pnpm_trust_policy: Option<bool>,
    pub(crate) forbid_exotic_deps: Option<bool>,
    #[serde(default)]
    pub(crate) allowlist: Vec<String>,
    pub(crate) severity: Option<Severity>,
}

pub(crate) fn resolve_package_hardening(
    raw: Option<RawPackageHardeningConfig>,
) -> PackageHardeningConfig {
    let d = PackageHardeningConfig::default();
    let Some(r) = raw else { return d };
    PackageHardeningConfig {
        enabled: r.enabled.unwrap_or(d.enabled),
        pnpm_min_release_age_minutes: r
            .pnpm_min_release_age_minutes
            .unwrap_or(d.pnpm_min_release_age_minutes),
        require_pnpm_block_exotic_subdeps: r
            .require_pnpm_block_exotic_subdeps
            .unwrap_or(d.require_pnpm_block_exotic_subdeps),
        require_pnpm_trust_policy: r
            .require_pnpm_trust_policy
            .unwrap_or(d.require_pnpm_trust_policy),
        forbid_exotic_deps: r.forbid_exotic_deps.unwrap_or(d.forbid_exotic_deps),
        allowlist: r.allowlist,
        severity: r.severity.unwrap_or(d.severity),
    }
}

fn default_pnpm_min_release_age() -> u64 {
    RECOMMENDED_PNPM_MIN_RELEASE_AGE_MINUTES
}

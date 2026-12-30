mod extends;
mod init;
mod loader;
mod lock;
mod merge;
mod schema;
mod template;
mod validate;

#[cfg(test)]
mod tests;

pub use init::{format_init_summary, render_init_template, render_smart_init};
pub use loader::{
    default_config, load_config, parse_config_str, resolve_confined_file, resolve_confined_rel_path,
};
pub use template::{compile_path_template, expand_path_template, match_first_template};
pub use schema::{
    co_change_pattern_to_glob, extract_co_change_placeholders, is_known_preset, is_rule_locked,
    validate_rel_config_path, AssetBudgetRule, BaselineConfig, CLangConfig, ClassArchRule, ClassConfig, ClassModifierKind, ClassRuleForbid, ClassRuleMust, ClassSelector, ClonesConfig, CoChangeRule,
    CycleGranularity, DocsConfig, DocsCoverageRule, DocsCoverageTarget, EffectiveConfig,
    EmptyRuleAction, ExtendsDetailed, ExtendsEntry,
    ForbidImportRule, FrozenPathRule, GoLangConfig, GovernanceConfig, GraphConfig, IsolateRule,
    JavaLangConfig, KeyParityRule, LanguagesConfig, LayerDef, LayerStack, LockedConfig,
    LuaLangConfig, MirrorRule, NoCyclesRule, NoRelativeParentRule, NoUnreachableRule,
    OpenApiConfig, OpenApiGroupConfig, PackageHardeningConfig, PatternConfig, PatternRule,
    PatternScope, PluginConfig, PluginProtocol,
    PrimitiveRule, PythonLangConfig, RadarConfig, parse_sql_version_segments, SizeConfig,
    SizeOverride, SourceRootsLangConfig, SqlConfig, SqlDialectKind, SqlMultiTenantConfig,
    SqlPresetKind, SqlRequiredIndex, StructureConfig, StructureDirOverride, SwiftLangConfig,
    SyncConfig, TypeScriptLangConfig, WorkspaceDepsConfig, DEFAULT_PLUGIN_TIMEOUT_MS,
    DEFAULT_PRESETS, MAX_PLUGIN_TIMEOUT_MS,
};

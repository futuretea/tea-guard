use super::normalize_rel_path;
use serde::{Deserialize, Serialize};

const TEST_FILE_SUFFIXES: &[&str] = &[
    "_test.go",
    "_test.py",
    "_test.rs",
    "_test.c",
    "_test.cc",
    "_test.cpp",
    "_test.cxx",
    "_test.lua",
    "_spec.lua",
    "_test.rb",
    "_spec.rb",
    "Test.java",
    "Tests.java",
    "IT.java",
    "Test.kt",
    "Tests.kt",
    "Spec.kt",
    "Test.scala",
    "Tests.scala",
    "Spec.scala",
    "Suite.scala",
    "Test.swift",
    "Tests.swift",
    "Spec.swift",
    "Test.php",
    "Tests.php",
    "Test.cs",
    "Tests.cs",
    ".test.ts",
    ".test.tsx",
    ".test.js",
    ".test.jsx",
    ".test.mjs",
    ".test.cjs",
    ".spec.ts",
    ".spec.tsx",
    ".spec.js",
    ".spec.jsx",
    ".spec.mjs",
    ".spec.cjs",
    ".cy.ts",
    ".cy.tsx",
    ".cy.js",
    ".cy.jsx",
];

pub fn is_test_path(rel_path: &str) -> bool {
    let norm = normalize_rel_path(rel_path);
    let fname = norm.rsplit('/').next().unwrap_or(&norm);
    let is_prefixed_test = (fname.starts_with("test_")
        && matches!(
            fname.rsplit('.').next(),
            Some("py" | "c" | "cc" | "cpp" | "cxx" | "lua" | "rb")
        ))
        || (fname.starts_with("Test")
            && matches!(fname.rsplit('.').next(), Some("java" | "kt" | "scala")));
    if fname == "tests.rs"
        || TEST_FILE_SUFFIXES.iter().any(|s| fname.ends_with(s))
        || is_prefixed_test
    {
        return true;
    }
    norm.starts_with("src/test/")
        || norm.contains("/src/test/")
        || norm.split('/').any(|seg| {
            matches!(
                seg,
                "tests" | "Tests" | "__tests__" | "testdata" | "spec"
            )
        })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    TypeScript,
    Tsx,
    JavaScript,
    Jsx,
    Go,
    Python,
    Rust,
    Java,
    Kotlin,
    Scala,
    Swift,
    Php,
    Ruby,
    CSharp,
    C,
    Cpp,
    Lua,
}

const EXT_TABLE: &[(&str, Language)] = &[
    ("ts", Language::TypeScript),
    ("mts", Language::TypeScript),
    ("cts", Language::TypeScript),
    ("tsx", Language::Tsx),
    ("js", Language::JavaScript),
    ("mjs", Language::JavaScript),
    ("cjs", Language::JavaScript),
    ("jsx", Language::Jsx),
    ("go", Language::Go),
    ("py", Language::Python),
    ("pyi", Language::Python),
    ("rs", Language::Rust),
    ("java", Language::Java),
    ("kt", Language::Kotlin),
    ("kts", Language::Kotlin),
    ("scala", Language::Scala),
    ("sc", Language::Scala),
    ("swift", Language::Swift),
    ("php", Language::Php),
    ("phtml", Language::Php),
    ("rb", Language::Ruby),
    ("rake", Language::Ruby),
    ("cs", Language::CSharp),
    ("c", Language::C),
    ("h", Language::C),
    ("cpp", Language::Cpp),
    ("cc", Language::Cpp),
    ("cxx", Language::Cpp),
    ("c++", Language::Cpp),
    ("hpp", Language::Cpp),
    ("hh", Language::Cpp),
    ("hxx", Language::Cpp),
    ("h++", Language::Cpp),
    ("ipp", Language::Cpp),
    ("tpp", Language::Cpp),
    ("inl", Language::Cpp),
    ("lua", Language::Lua),
];

impl Language {
    pub fn from_path(rel_path: &str) -> Option<Self> {
        let ext = rel_path.rsplit('.').next()?.to_ascii_lowercase();
        EXT_TABLE
            .iter()
            .find_map(|&(e, lang)| (e == ext).then_some(lang))
    }

    pub fn canonical_family(self) -> &'static str {
        const FAMILIES: &[(Language, &str)] = &[
            (Language::TypeScript, "typescript"),
            (Language::Tsx, "typescript"),
            (Language::JavaScript, "javascript"),
            (Language::Jsx, "javascript"),
            (Language::Go, "go"),
            (Language::Python, "python"),
            (Language::Rust, "rust"),
            (Language::Java, "java"),
            (Language::Kotlin, "kotlin"),
            (Language::Scala, "scala"),
            (Language::Swift, "swift"),
            (Language::Php, "php"),
            (Language::Ruby, "ruby"),
            (Language::CSharp, "csharp"),
            (Language::C, "c"),
            (Language::Cpp, "cpp"),
            (Language::Lua, "lua"),
        ];
        FAMILIES
            .iter()
            .find_map(|&(l, name)| (l == self).then_some(name))
            .unwrap_or("unknown")
    }
}

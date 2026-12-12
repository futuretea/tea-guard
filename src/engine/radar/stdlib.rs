use globset::GlobSet;

// Exact or `/`-prefixed submodule ignores (JS/TS, Go, C/C++, Ruby, Swift ubiquitous stdlibs).
const BUILTIN_BYPASS_IGNORE_SLASH: &[&str] = &[
    // JS/TS core runtime
    "node:path",
    "node:url",
    "node:util",
    "react",
    "react-dom",
    "react/jsx-runtime",
    // Go ubiquitous stdlib
    "bytes",
    "context",
    "errors",
    "fmt",
    "io",
    "maps",
    "math",
    "path",
    "path/filepath",
    "regexp",
    "slices",
    "sort",
    "strconv",
    "strings",
    "sync",
    "sync/atomic",
    "testing",
    "time",
    // C/C++ ubiquitous standard headers
    "stdio.h",
    "stdlib.h",
    "stdint.h",
    "string.h",
    "stdbool.h",
    "stddef.h",
    "math.h",
    "errno.h",
    "assert.h",
    "vector",
    "string",
    "memory",
    "iostream",
    "algorithm",
    "map",
    "unordered_map",
    "set",
    "unordered_set",
    "optional",
    "utility",
    "functional",
    "cstdint",
    "cstdio",
    "cstdlib",
    "cstring",
    // Ruby ubiquitous stdlib
    "date",
    "fileutils",
    "json",
    "logger",
    "pathname",
    "securerandom",
    "set",
    "yaml",
];

// Exact or `.`-prefixed submodule ignores (Python, Java, Kotlin, Scala, C#, Swift ubiquitous stdlib).
const BUILTIN_BYPASS_IGNORE_DOT: &[&str] = &[
    "abc",
    "collections",
    "dataclasses",
    "datetime",
    "enum",
    "functools",
    "itertools",
    "json",
    "logging",
    "os",
    "pathlib",
    "re",
    "sys",
    "typing",
    "uuid",
    "java.lang",
    "java.util",
    "java.io",
    "java.nio",
    "java.time",
    "kotlin",
    "scala",
    "System",
    "Foundation",
    "SwiftUI",
    "UIKit",
    "Combine",
    "Dispatch",
];

// Exact or `::`-prefixed submodule ignores (Rust ubiquitous crates/stdlib).
const BUILTIN_BYPASS_IGNORE_COLON: &[&str] = &["alloc", "core", "serde", "serde_json", "std"];

// Exact or `\`-prefixed ignores (PHP core exceptions/types).
const BUILTIN_BYPASS_IGNORE_BACKSLASH: &[&str] = &[
    "DateTime",
    "DateTimeImmutable",
    "Exception",
    "InvalidArgumentException",
    "RuntimeException",
];

fn matches_builtin_prefix(list: &[&str], spec: &str, sep: &str) -> bool {
    list.iter().any(|base| {
        *base == spec || spec.strip_prefix(base).is_some_and(|rest| rest.starts_with(sep))
    })
}

pub(super) fn is_ignored_external(spec: &str, extra_ignore: &GlobSet) -> bool {
    extra_ignore.is_match(spec)
        || matches_builtin_prefix(BUILTIN_BYPASS_IGNORE_SLASH, spec, "/")
        || matches_builtin_prefix(BUILTIN_BYPASS_IGNORE_DOT, spec, ".")
        || matches_builtin_prefix(BUILTIN_BYPASS_IGNORE_COLON, spec, "::")
        || matches_builtin_prefix(BUILTIN_BYPASS_IGNORE_BACKSLASH, spec, "\\")
}

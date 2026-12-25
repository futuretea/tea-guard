use super::*;
use crate::config::SourceRootsLangConfig;
use crate::lang::syntax::ParsedFile;
use std::collections::HashSet;

fn parse_fixture(entries: &[(&str, &str)]) -> Vec<ParsedFile> {
    let files: Vec<FileSnapshot> = entries
        .iter()
        .map(|(rel, content)| FileSnapshot {
            rel_path: (*rel).to_string(),
            content: (*content).to_string(),
            line_count: content.lines().count(),
        })
        .collect();
    let scanned: HashSet<String> = files
        .iter()
        .map(|f| normalize_rel_path(&f.rel_path))
        .collect();
    let empty = SourceRootsLangConfig::default();
    let jvm = JvmResolverConfig::build(&files, &empty, &empty, &empty);
    files
        .iter()
        .filter_map(|f| match Language::from_path(&f.rel_path) {
            Some(Language::Java) => Some(java::parse_file(f, Language::Java, &jvm, &scanned)),
            Some(Language::Kotlin) => Some(kotlin::parse_file(f, Language::Kotlin, &jvm, &scanned)),
            Some(Language::Scala) => Some(scala::parse_file(f, Language::Scala, &jvm, &scanned)),
            _ => None,
        })
        .collect()
}

#[test]
fn jvm_wildcards_emit_external_edges_without_misclassifying_same_package() {
    let parsed = parse_fixture(&[
        (
            "src/main/java/com/acme/svc/Service.java",
            concat!(
                "package com.acme.svc;\n",
                "import com.acme.svc.*;\n",
                "import jakarta.persistence.*;\n",
                "import static org.mockito.Mockito.*;\n",
                "public class Service {}\n",
            ),
        ),
        (
            "src/main/kotlin/com/acme/svc/KtService.kt",
            concat!(
                "package com.acme.svc\n",
                "import com.acme.svc.*\n",
                "import jakarta.persistence.*\n",
                "class KtService\n",
            ),
        ),
        (
            "src/main/scala/com/acme/svc/ScService.scala",
            concat!(
                "package com.acme.svc\n",
                "import com.acme.svc._\n",
                "import jakarta.persistence._\n",
                "class ScService\n",
            ),
        ),
    ]);

    for suffix in ["Service.java", "KtService.kt", "ScService.scala"] {
        let pf = parsed.iter().find(|p| p.rel_path.ends_with(suffix)).unwrap();
        assert!(
            pf.imports
                .iter()
                .any(|e| e.target == ImportTarget::External("jakarta.persistence".into())),
            "{suffix} missing external wildcard edge: {:?}",
            pf.imports
        );
        assert!(
            !pf.imports
                .iter()
                .any(|e| e.target == ImportTarget::External("com.acme.svc".into())),
            "{suffix} misclassified same-package wildcard as External: {:?}",
            pf.imports
        );
        assert_eq!(
            pf.unresolved_imports.len(),
            1,
            "{suffix} should record only internal/same-package wildcards as unresolved (not external): {:?}",
            pf.unresolved_imports
        );
        assert!(
            pf.unresolved_imports[0].specifier.starts_with("com.acme.svc."),
            "{suffix} unexpected unresolved specifier: {:?}",
            pf.unresolved_imports
        );
    }

    let java = parsed.iter().find(|p| p.rel_path.ends_with("Service.java")).unwrap();
    assert!(java
        .imports
        .iter()
        .any(|e| e.target == ImportTarget::External("org.mockito.Mockito".into())));
}

#[test]
fn jvm_inline_fqn_annotations_and_types_extracted_without_nested_type_false_positives() {
    let parsed = parse_fixture(&[
        (
            "src/main/java/com/acme/web/Controller.java",
            concat!(
                "package com.acme.web;\n",
                "@jakarta.persistence.Entity\n",
                "public class Controller {\n",
                "  jakarta.persistence.EntityManager em;\n",
                "  java.util.List<jakarta.persistence.Table> tables;\n",
                "  Map.Entry<String, String> entry;\n",
                "  public String run() { return this.em.toString(); }\n",
                "}\n",
            ),
        ),
        (
            "src/main/kotlin/com/acme/web/KtController.kt",
            concat!(
                "package com.acme.web\n",
                "@jakarta.persistence.Entity\n",
                "class KtController(val em: jakarta.persistence.EntityManager) {\n",
                "  val entry: Map.Entry<String, String>? = null\n",
                "}\n",
            ),
        ),
        (
            "src/main/scala/com/acme/web/ScController.scala",
            concat!(
                "package com.acme.web\n",
                "@jakarta.persistence.Entity\n",
                "class ScController(em: jakarta.persistence.EntityManager)\n",
            ),
        ),
    ]);

    assert_external_fqns(
        &parsed,
        "Controller.java",
        &[
            "jakarta.persistence.Entity",
            "jakarta.persistence.EntityManager",
            "jakarta.persistence.Table",
        ],
        &["Map.Entry", "em"],
    );
    assert_external_fqns(
        &parsed,
        "KtController.kt",
        &["jakarta.persistence.Entity", "jakarta.persistence.EntityManager"],
        &["Map.Entry"],
    );
    assert_external_fqns(
        &parsed,
        "ScController.scala",
        &["jakarta.persistence.Entity", "jakarta.persistence.EntityManager"],
        &[],
    );
}

#[test]
fn java_inline_fqn_expressions_captured_without_shadowed_local_false_positives() {
    let parsed = parse_fixture(&[
        (
            "src/main/java/com/acme/db/Repo.java",
            "package com.acme.db;\npublic class Repo { public static final Repo INSTANCE = new Repo(); public static void query() {} }\n",
        ),
        (
            "src/main/java/com/acme/web/Handler.java",
            concat!(
                "package com.acme.web;\n",
                "public class Handler {\n",
                "  public void bad(Object org) throws Exception {\n",
                "    java.sql.DriverManager.getConnection(\"jdbc:h2:mem:\");\n",
                "    com.acme.db.Repo.query();\n",
                "    Object r = com.acme.db.Repo.INSTANCE;\n",
                "    Object c = new java.io.File(\"a\");\n",
                "    org.toString();\n",
                "    java.lang.Runtime.getRuntime().availableProcessors();\n",
                "  }\n",
                "}\n",
            ),
        ),
    ]);

    let handler = parsed.iter().find(|p| p.rel_path.ends_with("Handler.java")).unwrap();
    assert!(
        handler
            .imports
            .iter()
            .any(|e| e.target == ImportTarget::External("java.sql.DriverManager".into())),
        "missing inline FQN method call edge: {:?}",
        handler.imports
    );
    assert!(
        handler
            .imports
            .iter()
            .any(|e| e.target == ImportTarget::External("java.io.File".into())),
        "missing inline FQN object creation edge: {:?}",
        handler.imports
    );
    assert!(
        handler
            .imports
            .iter()
            .any(|e| e.target == ImportTarget::External("java.lang.Runtime".into())),
        "missing chained FQN method call edge: {:?}",
        handler.imports
    );
    assert!(
        handler
            .imports
            .iter()
            .any(|e| e.target == ImportTarget::InternalFile("src/main/java/com/acme/db/Repo.java".into())),
        "missing internal FQN call/field edge: {:?}",
        handler.imports
    );
    assert!(
        !handler
            .imports
            .iter()
            .any(|e| matches!(&e.target, ImportTarget::External(s) if s.starts_with("org."))),
        "shadowed local parameter `org` must not emit FQN edge: {:?}",
        handler.imports
    );
}

#[test]
fn java_same_package_implicit_refs_and_non_public_top_level_types_resolve_cleanly() {
    let parsed = parse_fixture(&[
        (
            "src/main/java/com/acme/order/OrderHelper.java",
            concat!(
                "package com.acme.order;\n",
                "public class OrderHelper { public static int calc() { return 1; } }\n",
                "class PackageLocalValidator {}\n",
            ),
        ),
        (
            "src/main/java/com/acme/other/OrderHelper.java",
            "package com.acme.other;\npublic class OrderHelper {}\n",
        ),
        (
            "src/main/java/com/acme/order/OrderService.java",
            concat!(
                "package com.acme.order;\n",
                "public class OrderService<T> {\n",
                "  private PackageLocalValidator validator;\n",
                "  public int run(T item) { return OrderHelper.calc(); }\n",
                "}\n",
            ),
        ),
        (
            "src/main/java/com/acme/order/ExplicitImportCaller.java",
            concat!(
                "package com.acme.order;\n",
                "import com.acme.other.OrderHelper;\n",
                "public class ExplicitImportCaller { private OrderHelper h; }\n",
            ),
        ),
    ]);

    let svc = parsed.iter().find(|p| p.rel_path.ends_with("OrderService.java")).unwrap();
    assert!(
        svc.imports.iter().any(|e| {
            e.target == ImportTarget::InternalFile("src/main/java/com/acme/order/OrderHelper.java".into())
                && e.symbols.contains(&"OrderHelper".to_string())
        }),
        "same-package static call should resolve: {:?}",
        svc.imports
    );
    assert!(
        svc.imports.iter().any(|e| {
            e.target == ImportTarget::InternalFile("src/main/java/com/acme/order/OrderHelper.java".into())
                && e.symbols.contains(&"PackageLocalValidator".to_string())
        }),
        "non-public top-level class in same package should resolve: {:?}",
        svc.imports
    );

    let explicit = parsed
        .iter()
        .find(|p| p.rel_path.ends_with("ExplicitImportCaller.java"))
        .unwrap();
    assert!(
        explicit.imports.iter().any(|e| {
            e.target == ImportTarget::InternalFile("src/main/java/com/acme/other/OrderHelper.java".into())
        }),
        "explicit import should resolve to com.acme.other.OrderHelper"
    );
    assert!(
        !explicit.imports.iter().any(|e| {
            e.target == ImportTarget::InternalFile("src/main/java/com/acme/order/OrderHelper.java".into())
        }),
        "explicitly imported simple name must not mislink to same-package type: {:?}",
        explicit.imports
    );
}

#[test]
fn java_nested_classes_not_indexed_top_level_and_static_field_and_constant_guard() {
    let parsed = parse_fixture(&[
        (
            "src/main/java/com/acme/order/Outer.java",
            concat!(
                "package com.acme.order;\n",
                "public class Outer {\n",
                "  public static final Outer INSTANCE = new Outer();\n",
                "  private static class Builder {}\n",
                "}\n",
                "@Deprecated class AnnotatedHelper {}\n",
            ),
        ),
        (
            "src/main/java/com/acme/order/Consumer.java",
            concat!(
                "package com.acme.order;\n",
                "import java.util.*;\n",
                "public class Consumer extends BaseCfg {\n",
                "  private Builder externalBuilder;\n",
                "  private AnnotatedHelper helper;\n",
                "  public Object run() {\n",
                "    int x = inheritedCfg.MAX_RETRIES;\n",
                "    return Outer.INSTANCE;\n",
                "  }\n",
                "}\n",
            ),
        ),
    ]);

    let consumer = parsed.iter().find(|p| p.rel_path.ends_with("Consumer.java")).unwrap();
    // AnnotatedHelper (inline-annotated top-level) and Outer.INSTANCE (same-pkg static field) resolve
    assert!(consumer.imports.iter().any(|e| {
        e.target == ImportTarget::InternalFile("src/main/java/com/acme/order/Outer.java".into())
            && e.symbols.contains(&"AnnotatedHelper".to_string())
    }));
    assert!(consumer.imports.iter().any(|e| {
        e.target == ImportTarget::InternalFile("src/main/java/com/acme/order/Outer.java".into())
            && e.symbols.contains(&"Outer".to_string())
    }));
    // Nested `private static class Builder` must NOT link Consumer.Builder -> Outer.java
    assert!(
        !consumer
            .imports
            .iter()
            .any(|e| e.symbols.contains(&"Builder".to_string())),
        "nested class Builder must not be indexed as top-level: {:?}",
        consumer.imports
    );
    // `inheritedCfg.MAX_RETRIES` must NOT emit a false External FQN edge
    assert!(
        !consumer
            .imports
            .iter()
            .any(|e| matches!(&e.target, ImportTarget::External(s) if s.contains("MAX_RETRIES"))),
        "SCREAMING_SNAKE_CASE field must not emit External FQN: {:?}",
        consumer.imports
    );
}

#[test]
fn java_string_literals_with_slashes_do_not_break_top_level_decl_indexing() {
    let parsed = parse_fixture(&[
        (
            "src/main/java/com/acme/web/ApiController.java",
            concat!(
                "package com.acme.web;\n",
                "@RequestMapping(\"/api/**\")\n",
                "public class ApiController {\n",
                "  private static final String URL = \"https://example.com/中文\";\n",
                "}\n",
                "class SiblingAfterUrl {}\n",
            ),
        ),
        (
            "src/main/java/com/acme/web/WebCaller.java",
            concat!(
                "package com.acme.web;\n",
                "public class WebCaller {\n",
                "  private ApiController ctrl;\n",
                "  private SiblingAfterUrl sibling;\n",
                "}\n",
            ),
        ),
    ]);

    let caller = parsed.iter().find(|p| p.rel_path.ends_with("WebCaller.java")).unwrap();
    assert!(
        caller.imports.iter().any(|e| {
            e.target == ImportTarget::InternalFile("src/main/java/com/acme/web/ApiController.java".into())
                && e.symbols.contains(&"ApiController".to_string())
        }),
        "@RequestMapping(\"/api/**\") must not swallow ApiController declaration: {:?}",
        caller.imports
    );
    assert!(
        caller.imports.iter().any(|e| {
            e.target == ImportTarget::InternalFile("src/main/java/com/acme/web/ApiController.java".into())
                && e.symbols.contains(&"SiblingAfterUrl".to_string())
        }),
        "URL literal with `//` must not desync brace depth: {:?}",
        caller.imports
    );
}

fn assert_external_fqns(
    parsed: &[ParsedFile],
    suffix: &str,
    expected: &[&str],
    forbidden_substrings: &[&str],
) {
    let pf = parsed.iter().find(|p| p.rel_path.ends_with(suffix)).unwrap();
    for exp in expected {
        assert!(
            pf.imports.iter().any(|e| e.target == ImportTarget::External((*exp).into())),
            "{suffix} missing inline FQN {exp}: {:?}",
            pf.imports
        );
    }
    for bad in forbidden_substrings {
        assert!(
            !pf.imports.iter().any(|e| matches!(&e.target, ImportTarget::External(n) if n.contains(bad))),
            "{suffix} emitted false positive FQN containing {bad}: {:?}",
            pf.imports
        );
    }
}

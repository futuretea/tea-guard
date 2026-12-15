use super::matcher::{match_dot_pattern, match_method_call, match_reside_in};
use super::{run_class, ClassRunContext};
use crate::config::{
    ClassArchRule, ClassConfig, ClassModifierKind, ClassRuleForbid, ClassRuleMust, ClassSelector,
};
use crate::model::{ClassArtifact, FileSnapshot, Severity};
use ristretto_classfile::attributes::{Annotation, Attribute, Instruction, LineNumber};
use ristretto_classfile::{
    ClassAccessFlags, ClassFile, ConstantPool, Field, FieldAccessFlags, FieldType, Method,
    MethodAccessFlags, Version,
};
use std::collections::HashMap;

struct ClassBuilder {
    cp: ConstantPool<'static>,
    this_class: u16,
    super_class: u16,
    interfaces: Vec<u16>,
    access_flags: ClassAccessFlags,
    fields: Vec<Field>,
    methods: Vec<Method>,
    attributes: Vec<Attribute>,
}

impl ClassBuilder {
    fn new(internal_name: &str, super_internal: &str) -> Self {
        let mut cp = ConstantPool::default();
        let this_class = cp.add_class(internal_name).unwrap();
        let super_class = cp.add_class(super_internal).unwrap();
        Self {
            cp,
            this_class,
            super_class,
            interfaces: Vec::new(),
            access_flags: ClassAccessFlags::PUBLIC,
            fields: Vec::new(),
            methods: Vec::new(),
            attributes: Vec::new(),
        }
    }

    fn interface_flag(mut self) -> Self {
        self.access_flags |= ClassAccessFlags::INTERFACE | ClassAccessFlags::ABSTRACT;
        self
    }

    fn implements(mut self, iface_internal: &str) -> Self {
        let idx = self.cp.add_class(iface_internal).unwrap();
        self.interfaces.push(idx);
        self
    }

    fn source_file(mut self, file_name: &str) -> Self {
        let name_index = self.cp.add_utf8("SourceFile").unwrap();
        let source_file_index = self.cp.add_utf8(file_name).unwrap();
        self.attributes.push(Attribute::SourceFile {
            name_index,
            source_file_index,
        });
        self
    }

    fn class_annotation(mut self, descriptor: &str) -> Self {
        let attr_name = self.cp.add_utf8("RuntimeVisibleAnnotations").unwrap();
        let type_index = self.cp.add_utf8(descriptor).unwrap();
        self.attributes.push(Attribute::RuntimeVisibleAnnotations {
            name_index: attr_name,
            annotations: vec![Annotation {
                type_index,
                elements: Vec::new(),
            }],
        });
        self
    }

    fn annotated_field(mut self, name: &str, descriptor: &str, ann_descriptor: &str) -> Self {
        let name_index = self.cp.add_utf8(name).unwrap();
        let descriptor_index = self.cp.add_utf8(descriptor).unwrap();
        let attr_name = self.cp.add_utf8("RuntimeVisibleAnnotations").unwrap();
        let type_index = self.cp.add_utf8(ann_descriptor).unwrap();
        let field_type = FieldType::parse(descriptor).unwrap();
        self.fields.push(Field {
            access_flags: FieldAccessFlags::PRIVATE,
            name_index,
            descriptor_index,
            field_type,
            attributes: vec![Attribute::RuntimeVisibleAnnotations {
                name_index: attr_name,
                annotations: vec![Annotation {
                    type_index,
                    elements: Vec::new(),
                }],
            }],
        });
        self
    }

    fn field(mut self, name: &str, descriptor: &str) -> Self {
        let name_index = self.cp.add_utf8(name).unwrap();
        let descriptor_index = self.cp.add_utf8(descriptor).unwrap();
        let field_type = FieldType::parse(descriptor).unwrap();
        self.fields.push(Field {
            access_flags: FieldAccessFlags::PRIVATE,
            name_index,
            descriptor_index,
            field_type,
            attributes: Vec::new(),
        });
        self
    }

    fn method_calling_static(
        mut self,
        name: &str,
        owner_internal: &str,
        callee_name: &str,
        callee_desc: &str,
        line: u16,
    ) -> Self {
        let owner_idx = self.cp.add_class(owner_internal).unwrap();
        let m_ref = self
            .cp
            .add_method_ref(owner_idx, callee_name, callee_desc)
            .unwrap();
        let code_name = self.cp.add_utf8("Code").unwrap();
        let lnt_name = self.cp.add_utf8("LineNumberTable").unwrap();
        let m_name = self.cp.add_utf8(name).unwrap();
        let m_desc = self.cp.add_utf8("()V").unwrap();
        self.methods.push(Method {
            access_flags: MethodAccessFlags::PUBLIC,
            name_index: m_name,
            descriptor_index: m_desc,
            attributes: vec![Attribute::Code {
                name_index: code_name,
                max_stack: 2,
                max_locals: 1,
                code: vec![Instruction::Invokestatic(m_ref), Instruction::Return],
                exception_table: Vec::new(),
                attributes: vec![Attribute::LineNumberTable {
                    name_index: lnt_name,
                    line_numbers: vec![LineNumber {
                        start_pc: 0,
                        line_number: line,
                    }],
                }],
            }],
        });
        self
    }

    fn build_artifact(self, rel_path: &str, modified_ms: Option<u128>) -> ClassArtifact {
        let cf = ClassFile {
            version: Version::Java17 { minor: 0 },
            constant_pool: self.cp,
            access_flags: self.access_flags,
            this_class: self.this_class,
            super_class: self.super_class,
            interfaces: self.interfaces,
            fields: self.fields,
            methods: self.methods,
            attributes: self.attributes,
            ..ClassFile::default()
        };
        let mut bytes = Vec::new();
        cf.to_bytes(&mut bytes).unwrap();
        ClassArtifact {
            rel_path: rel_path.to_string(),
            bytes,
            modified_ms,
        }
    }
}

fn snap(rel_path: &str) -> FileSnapshot {
    FileSnapshot {
        rel_path: rel_path.to_string(),
        content: String::new(),
        line_count: 1,
    }
}

#[test]
fn dot_and_reside_in_pattern_matching() {
    assert!(match_dot_pattern("com.acme.web.*", "com.acme.web.OrderController"));
    assert!(!match_dot_pattern("com.acme.web.*", "com.acme.web.v1.OrderController"));
    assert!(match_dot_pattern("com.acme.**.web.**", "com.acme.web.OrderController"));
    assert!(match_dot_pattern(
        "com.acme.**.web.**",
        "com.acme.orders.web.v1.OrderController"
    ));
    assert!(!match_dot_pattern(
        "com.acme.**.web.**",
        "com.acme.webhook.OrderController"
    ));
    assert!(match_reside_in(
        "com.acme.**.web",
        "com.acme.orders.web.OrderController",
        "com.acme.orders.web"
    ));
    assert!(match_method_call(
        "java.lang.Class.getDeclared*",
        "java.lang.Class",
        "getDeclaredMethod"
    ));
}

#[test]
fn builtins_catch_reflection_field_injection_and_package_cycles_with_source_mapping() {
    let files = vec![
        snap("src/main/java/com/acme/a/Alpha.java"),
        snap("src/main/java/com/acme/b/Beta.java"),
    ];
    let artifacts = vec![
        ClassBuilder::new("com/acme/a/Alpha", "java/lang/Object")
            .source_file("Alpha.java")
            .annotated_field(
                "beta",
                "Lcom/acme/b/Beta;",
                "Lorg/springframework/beans/factory/annotation/Autowired;",
            )
            .method_calling_static(
                "load",
                "java/lang/Class",
                "forName",
                "(Ljava/lang/String;)Ljava/lang/Class;",
                42,
            )
            .build_artifact("target/classes/com/acme/a/Alpha.class", Some(2000)),
        ClassBuilder::new("com/acme/b/Beta", "java/lang/Object")
            .source_file("Beta.java")
            .field("alpha", "Lcom/acme/a/Alpha;")
            .build_artifact("target/classes/com/acme/b/Beta.class", Some(2000)),
    ];

    let cfg = ClassConfig {
        forbid_reflection: true,
        forbid_field_injection: true,
        forbid_package_cycles: true,
        ..ClassConfig::default()
    };
    let mtimes = HashMap::from([
        ("src/main/java/com/acme/a/Alpha.java".to_string(), 1000),
        ("src/main/java/com/acme/b/Beta.java".to_string(), 1000),
    ]);
    let ctx = ClassRunContext {
        files: &files,
        class_artifacts: &artifacts,
        source_mtimes: &mtimes,
        baseline: None,
        config_file: "tea-guard.yaml",
        strict_bytecode: false,
    };

    let out = run_class(&cfg, &ctx).unwrap();
    let refl = out
        .diagnostics
        .iter()
        .find(|d| d.rule_id == "class/forbid-reflection")
        .expect("expected reflection diagnostic");
    assert_eq!(refl.file, "src/main/java/com/acme/a/Alpha.java");
    assert_eq!(refl.line, 42);

    assert!(out
        .diagnostics
        .iter()
        .any(|d| d.rule_id == "class/forbid-field-injection"
            && d.file == "src/main/java/com/acme/a/Alpha.java"));
    assert!(out
        .diagnostics
        .iter()
        .any(|d| d.rule_id == "class/forbid-package-cycles"));
}

#[test]
fn custom_rules_support_transitive_hierarchy_annotations_and_forbidden_calls() {
    let files = vec![
        snap("src/main/java/com/acme/base/Marker.java"),
        snap("src/main/java/com/acme/base/BaseService.java"),
        snap("src/main/java/com/acme/service/OrderSvc.java"),
        snap("src/main/java/com/acme/web/OrderController.java"),
    ];
    let artifacts = vec![
        ClassBuilder::new("com/acme/base/Marker", "java/lang/Object")
            .interface_flag()
            .source_file("Marker.java")
            .build_artifact("target/classes/com/acme/base/Marker.class", Some(2000)),
        ClassBuilder::new("com/acme/base/BaseService", "java/lang/Object")
            .implements("com/acme/base/Marker")
            .source_file("BaseService.java")
            .build_artifact("target/classes/com/acme/base/BaseService.class", Some(2000)),
        ClassBuilder::new("com/acme/web/OrderController", "java/lang/Object")
            .source_file("OrderController.java")
            .class_annotation("Lorg/springframework/web/bind/annotation/RestController;")
            .build_artifact("target/classes/com/acme/web/OrderController.class", Some(2000)),
        ClassBuilder::new("com/acme/service/OrderSvc", "com/acme/base/BaseService")
            .source_file("OrderSvc.java")
            .field("ctrl", "Lcom/acme/web/OrderController;")
            .method_calling_static("halt", "java/lang/System", "exit", "(I)V", 27)
            .build_artifact("target/classes/com/acme/service/OrderSvc.class", Some(2000)),
    ];

    let cfg = ClassConfig {
        rules: vec![ClassArchRule {
            id: "marker-impls".into(),
            description: None,
            select: ClassSelector {
                implement: vec!["com.acme.base.Marker".into()],
                modifiers: vec![ClassModifierKind::Public],
                ..ClassSelector::default()
            },
            must: Some(ClassRuleMust {
                name_matching: Some(".*Service$".into()),
                ..ClassRuleMust::default()
            }),
            forbid: Some(ClassRuleForbid {
                depend_on_annotated: vec![
                    "org.springframework.web.bind.annotation.RestController".into(),
                ],
                call_methods: vec!["java.lang.System.exit".into()],
                ..ClassRuleForbid::default()
            }),
            severity: None,
            why: None,
            hint: Some("Fix service boundaries".into()),
        }],
        ..ClassConfig::default()
    };

    let ctx = ClassRunContext {
        files: &files,
        class_artifacts: &artifacts,
        source_mtimes: &HashMap::new(),
        baseline: None,
        config_file: "tea-guard.yaml",
        strict_bytecode: true,
    };

    let out = run_class(&cfg, &ctx).unwrap();
    let order_diags: Vec<_> = out
        .diagnostics
        .iter()
        .filter(|d| d.file == "src/main/java/com/acme/service/OrderSvc.java")
        .collect();
    assert_eq!(order_diags.len(), 3, "got: {order_diags:?}");
    assert!(order_diags.iter().any(|d| d.message.contains("must match /.*Service$/")));
    assert!(order_diags.iter().any(|d| d.message.contains("OrderController")));
    assert!(order_diags
        .iter()
        .any(|d| d.message.contains("java.lang.System.exit") && d.line == 27));
}

#[test]
fn missing_bytecode_follows_local_warn_vs_strict_error_policy() {
    let files = vec![snap("src/main/java/com/acme/App.java")];
    let cfg = ClassConfig {
        forbid_reflection: true,
        ..ClassConfig::default()
    };

    let local_missing = run_class(
        &cfg,
        &ClassRunContext {
            files: &files,
            class_artifacts: &[],
            source_mtimes: &HashMap::new(),
            baseline: None,
            config_file: "tea-guard.yaml",
            strict_bytecode: false,
        },
    )
    .unwrap();
    assert_eq!(local_missing.diagnostics[0].rule_id, "class/missing-bytecode");
    assert_eq!(local_missing.diagnostics[0].severity, Severity::Warn);
    assert!(!local_missing.warnings.is_empty());

    let strict_missing = run_class(
        &cfg,
        &ClassRunContext {
            files: &files,
            class_artifacts: &[],
            source_mtimes: &HashMap::new(),
            baseline: None,
            config_file: "tea-guard.yaml",
            strict_bytecode: true,
        },
    )
    .unwrap();
    assert_eq!(strict_missing.diagnostics[0].rule_id, "class/missing-bytecode");
    assert_eq!(strict_missing.diagnostics[0].severity, Severity::Error);
}

#[test]
fn stale_bytecode_follows_local_warn_vs_strict_error_policy() {
    let files = vec![snap("src/main/java/com/acme/App.java")];
    let cfg = ClassConfig {
        forbid_reflection: true,
        ..ClassConfig::default()
    };
    let stale_artifact = ClassBuilder::new("com/acme/App", "java/lang/Object")
        .source_file("App.java")
        .method_calling_static(
            "run",
            "java/lang/Class",
            "forName",
            "(Ljava/lang/String;)Ljava/lang/Class;",
            10,
        )
        .build_artifact("target/classes/com/acme/App.class", Some(1000));
    let newer_src = HashMap::from([("src/main/java/com/acme/App.java".to_string(), 5000)]);

    let local_stale = run_class(
        &cfg,
        &ClassRunContext {
            files: &files,
            class_artifacts: std::slice::from_ref(&stale_artifact),
            source_mtimes: &newer_src,
            baseline: None,
            config_file: "tea-guard.yaml",
            strict_bytecode: false,
        },
    )
    .unwrap();
    assert!(local_stale
        .diagnostics
        .iter()
        .any(|d| d.rule_id == "class/stale-bytecode" && d.severity == Severity::Warn));
    assert!(
        !local_stale
            .diagnostics
            .iter()
            .any(|d| d.rule_id == "class/forbid-reflection"),
        "stale class must not emit phantom reflection diagnostics"
    );

    let strict_stale = run_class(
        &cfg,
        &ClassRunContext {
            files: &files,
            class_artifacts: &[stale_artifact],
            source_mtimes: &newer_src,
            baseline: None,
            config_file: "tea-guard.yaml",
            strict_bytecode: true,
        },
    )
    .unwrap();
    assert!(strict_stale
        .diagnostics
        .iter()
        .any(|d| d.rule_id == "class/stale-bytecode"
            && d.severity == Severity::Error
            && !d.suppressible));
}

#[test]
fn review_regressions_generic_signatures_bare_package_depend_on_and_reflection_dedup() {
    use super::signature::extract_descriptor_types;

    // P1-1: Type parameter names containing 'L' (VALUE, ELEMENT) and TVALUE; must not corrupt parsing
    let types = extract_descriptor_types(
        "<VALUE:Lcom/acme/db/Entity;ELEMENT::Lcom/acme/api/Identifiable;>Ljava/lang/Object;Ljava/util/Map<TVALUE;Lcom/acme/dto/Item;>;",
    );
    assert!(types.contains(&"com.acme.db.Entity".to_string()), "got: {types:?}");
    assert!(types.contains(&"com.acme.api.Identifiable".to_string()), "got: {types:?}");
    assert!(types.contains(&"com.acme.dto.Item".to_string()), "got: {types:?}");
    assert!(!types.iter().any(|t| t.contains("UE")), "phantom TVALUE parse: {types:?}");

    // P1-4 + P2-2: bare package name in forbid.depend_on + deduplicated java.lang.reflect.* call
    let files = vec![snap("src/main/java/com/acme/svc/Caller.java")];
    let artifact = ClassBuilder::new("com/acme/svc/Caller", "java/lang/Object")
        .source_file("Caller.java")
        .field("web", "Lcom/acme/web/Endpoint;")
        .method_calling_static(
            "callRefl",
            "java/lang/reflect/Array",
            "getLength",
            "(Ljava/lang/Object;)I",
            33,
        )
        .build_artifact("target/classes/com/acme/svc/Caller.class", Some(2000));

    let cfg = ClassConfig {
        forbid_reflection: true,
        rules: vec![ClassArchRule {
            id: "no-web-pkg".into(),
            description: None,
            select: ClassSelector {
                reside_in: vec!["com.acme.svc".into()],
                ..ClassSelector::default()
            },
            must: None,
            forbid: Some(ClassRuleForbid {
                depend_on: vec!["com.acme.web".into()],
                ..ClassRuleForbid::default()
            }),
            severity: None,
            why: None,
            hint: None,
        }],
        ..ClassConfig::default()
    };
    let out = run_class(
        &cfg,
        &ClassRunContext {
            files: &files,
            class_artifacts: &[artifact],
            source_mtimes: &HashMap::new(),
            baseline: None,
            config_file: "tea-guard.yaml",
            strict_bytecode: false,
        },
    )
    .unwrap();
    assert!(out
        .diagnostics
        .iter()
        .any(|d| d.rule_id == "class/no-web-pkg" && d.message.contains("com.acme.web.Endpoint")));
    let refl_count = out
        .diagnostics
        .iter()
        .filter(|d| d.rule_id == "class/forbid-reflection" && d.line == 33)
        .count();
    assert_eq!(refl_count, 1, "expected 1 deduped reflection diag, got {:?}", out.diagnostics);
}

#[test]
fn corrupt_classfile_emits_diagnostic_without_panicking() {
    let cfg = ClassConfig {
        forbid_reflection: true,
        ..ClassConfig::default()
    };
    let bad = ClassArtifact {
        rel_path: "target/classes/Broken.class".into(),
        bytes: vec![0xDE, 0xAD, 0xBE, 0xEF],
        modified_ms: Some(100),
    };
    let out = run_class(
        &cfg,
        &ClassRunContext {
            files: &[],
            class_artifacts: &[bad],
            source_mtimes: &HashMap::new(),
            baseline: None,
            config_file: "tea-guard.yaml",
            strict_bytecode: false,
        },
    )
    .unwrap();
    assert_eq!(out.diagnostics.len(), 1);
    assert_eq!(out.diagnostics[0].rule_id, "class/invalid-classfile");
}

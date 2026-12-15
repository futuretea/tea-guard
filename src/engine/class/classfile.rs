use super::signature::extract_descriptor_types;
use crate::config::ClassModifierKind;
use crate::model::ClassArtifact;
use ristretto_classfile::attributes::{Annotation, Attribute, BootstrapMethod, Instruction, LineNumber};
use ristretto_classfile::{ClassAccessFlags, ClassFile, Constant, ConstantPool};
use std::collections::BTreeSet;

#[derive(Debug, Clone)]
pub(crate) struct MethodCallSite {
    pub(crate) owner_fqn: String,
    pub(crate) method_name: String,
    pub(crate) line: usize,
}

#[derive(Debug, Clone)]
pub(crate) struct FieldAnnotationSite {
    pub(crate) field_name: String,
    pub(crate) annotation_fqn: String,
}

#[derive(Debug, Clone)]
pub(crate) struct TypeRefSite {
    pub(crate) target_fqn: String,
    pub(crate) line: usize,
}

#[derive(Debug, Clone)]
pub(crate) struct ParsedBytecodeClass {
    pub(crate) fqn: String,
    pub(crate) package_name: String,
    pub(crate) simple_name: String,
    pub(crate) source_file: Option<String>,
    pub(crate) class_rel_path: String,
    pub(crate) modified_ms: Option<u128>,
    pub(crate) modifiers: BTreeSet<ClassModifierKind>,
    pub(crate) is_synthetic: bool,
    pub(crate) super_class: Option<String>,
    pub(crate) interfaces: Vec<String>,
    pub(crate) annotations: BTreeSet<String>,
    pub(crate) field_annotations: Vec<FieldAnnotationSite>,
    pub(crate) type_refs: Vec<TypeRefSite>,
    pub(crate) method_calls: Vec<MethodCallSite>,
    pub(crate) first_line: usize,
}

pub(crate) fn parse_class_artifact(artifact: &ClassArtifact) -> Result<ParsedBytecodeClass, String> {
    let cf = ClassFile::from_bytes(&artifact.bytes).map_err(|e| format!("{e}"))?;
    let cp = &cf.constant_pool;

    let raw_this = cp
        .try_get_class(cf.this_class)
        .map_err(|e| format!("invalid this_class: {e}"))?
        .to_str_lossy()
        .into_owned();
    let fqn = slash_to_dot(&raw_this);
    let (package_name, simple_name) = split_package_and_simple(&fqn);

    let super_class = if cf.super_class == 0 {
        None
    } else {
        cp.try_get_class(cf.super_class)
            .ok()
            .map(|s| slash_to_dot(&s.to_str_lossy()))
    };

    let interfaces: Vec<String> = cf
        .interfaces
        .iter()
        .filter_map(|&idx| cp.try_get_class(idx).ok())
        .map(|s| slash_to_dot(&s.to_str_lossy()))
        .collect();

    let modifiers = extract_modifiers(cf.access_flags, super_class.as_deref());
    let is_synthetic = cf.access_flags.contains(ClassAccessFlags::SYNTHETIC);
    let source_file = extract_source_file(&cf.attributes, cp);
    let bootstrap_methods = extract_bootstrap_methods(&cf.attributes);

    let mut annotations = BTreeSet::new();
    let mut type_refs = Vec::new();
    collect_annotations(&cf.attributes, cp, &mut annotations);
    for ann in &annotations {
        type_refs.push(TypeRefSite {
            target_fqn: ann.clone(),
            line: 1,
        });
    }
    if let Some(ref sup) = super_class {
        type_refs.push(TypeRefSite {
            target_fqn: sup.clone(),
            line: 1,
        });
    }
    for iface in &interfaces {
        type_refs.push(TypeRefSite {
            target_fqn: iface.clone(),
            line: 1,
        });
    }
    collect_signature_refs(&cf.attributes, cp, 1, &mut type_refs);

    let field_annotations = scan_fields(&cf, cp, &mut type_refs);
    let mut method_calls = Vec::new();
    let first_line = scan_methods(&cf, cp, &bootstrap_methods, &mut type_refs, &mut method_calls);

    Ok(ParsedBytecodeClass {
        fqn,
        package_name,
        simple_name,
        source_file,
        class_rel_path: artifact.rel_path.clone(),
        modified_ms: artifact.modified_ms,
        modifiers,
        is_synthetic,
        super_class,
        interfaces,
        annotations,
        field_annotations,
        type_refs,
        method_calls,
        first_line,
    })
}

fn extract_modifiers(
    flags: ClassAccessFlags,
    super_class: Option<&str>,
) -> BTreeSet<ClassModifierKind> {
    let mut out = BTreeSet::new();
    if flags.contains(ClassAccessFlags::PUBLIC) {
        out.insert(ClassModifierKind::Public);
    }
    if flags.contains(ClassAccessFlags::ABSTRACT) {
        out.insert(ClassModifierKind::Abstract);
    }
    if flags.contains(ClassAccessFlags::FINAL) {
        out.insert(ClassModifierKind::Final);
    }
    if flags.contains(ClassAccessFlags::INTERFACE) {
        out.insert(ClassModifierKind::Interface);
    }
    if flags.contains(ClassAccessFlags::ENUM) {
        out.insert(ClassModifierKind::Enum);
    }
    if flags.contains(ClassAccessFlags::ANNOTATION) {
        out.insert(ClassModifierKind::Annotation);
    }
    if super_class == Some("java.lang.Record") {
        out.insert(ClassModifierKind::Record);
    }
    out
}

fn extract_source_file(attrs: &[Attribute], cp: &ConstantPool<'_>) -> Option<String> {
    for attr in attrs {
        if let Attribute::SourceFile {
            source_file_index, ..
        } = attr
        {
            if let Ok(s) = cp.try_get_utf8(*source_file_index) {
                return Some(s.to_str_lossy().into_owned());
            }
        }
    }
    None
}

fn extract_bootstrap_methods(attrs: &[Attribute]) -> Vec<BootstrapMethod> {
    for attr in attrs {
        if let Attribute::BootstrapMethods { methods, .. } = attr {
            return methods.clone();
        }
    }
    Vec::new()
}

fn collect_annotations(attrs: &[Attribute], cp: &ConstantPool<'_>, out: &mut BTreeSet<String>) {
    for attr in attrs {
        let list: &[Annotation] = match attr {
            Attribute::RuntimeVisibleAnnotations { annotations, .. }
            | Attribute::RuntimeInvisibleAnnotations { annotations, .. } => annotations,
            _ => continue,
        };
        for ann in list {
            if let Ok(desc) = cp.try_get_utf8(ann.type_index) {
                for fqn in extract_descriptor_types(&desc.to_str_lossy()) {
                    out.insert(fqn);
                }
            }
        }
    }
}

fn collect_signature_refs(
    attrs: &[Attribute],
    cp: &ConstantPool<'_>,
    line: usize,
    out: &mut Vec<TypeRefSite>,
) {
    for attr in attrs {
        if let Attribute::Signature {
            signature_index, ..
        } = attr
        {
            if let Ok(sig) = cp.try_get_utf8(*signature_index) {
                for fqn in extract_descriptor_types(&sig.to_str_lossy()) {
                    out.push(TypeRefSite {
                        target_fqn: fqn,
                        line,
                    });
                }
            }
        }
    }
}

fn scan_fields(
    cf: &ClassFile<'_>,
    cp: &ConstantPool<'_>,
    type_refs: &mut Vec<TypeRefSite>,
) -> Vec<FieldAnnotationSite> {
    let mut field_anns = Vec::new();
    for field in &cf.fields {
        let field_name = cp
            .try_get_utf8(field.name_index)
            .map(|s| s.to_str_lossy().into_owned())
            .unwrap_or_default();
        if let Ok(desc) = cp.try_get_utf8(field.descriptor_index) {
            for fqn in extract_descriptor_types(&desc.to_str_lossy()) {
                type_refs.push(TypeRefSite {
                    target_fqn: fqn,
                    line: 1,
                });
            }
        }
        collect_signature_refs(&field.attributes, cp, 1, type_refs);
        let mut anns = BTreeSet::new();
        collect_annotations(&field.attributes, cp, &mut anns);
        for ann in anns {
            type_refs.push(TypeRefSite {
                target_fqn: ann.clone(),
                line: 1,
            });
            field_anns.push(FieldAnnotationSite {
                field_name: field_name.clone(),
                annotation_fqn: ann,
            });
        }
    }
    field_anns
}

fn scan_methods(
    cf: &ClassFile<'_>,
    cp: &ConstantPool<'_>,
    bootstrap_methods: &[BootstrapMethod],
    type_refs: &mut Vec<TypeRefSite>,
    method_calls: &mut Vec<MethodCallSite>,
) -> usize {
    let mut min_line: Option<usize> = None;
    for method in &cf.methods {
        if let Some(first) = scan_single_method(method, cp, bootstrap_methods, type_refs, method_calls) {
            min_line = Some(min_line.map_or(first, |cur| cur.min(first)));
        }
    }
    min_line.unwrap_or(1)
}

fn collect_line_table(attrs: &[Attribute]) -> Vec<LineNumber> {
    let mut table = Vec::new();
    for attr in attrs {
        if let Attribute::Code { attributes, .. } = attr {
            for ca in attributes {
                if let Attribute::LineNumberTable { line_numbers, .. } = ca {
                    table.extend(line_numbers.iter().cloned());
                }
            }
        }
    }
    table.sort_by_key(|ln| ln.start_pc);
    table
}

fn scan_single_method(
    method: &ristretto_classfile::Method,
    cp: &ConstantPool<'_>,
    bootstrap_methods: &[BootstrapMethod],
    type_refs: &mut Vec<TypeRefSite>,
    method_calls: &mut Vec<MethodCallSite>,
) -> Option<usize> {
    let line_table = collect_line_table(&method.attributes);
    let first_line = line_table
        .first()
        .map(|ln| usize::from(ln.line_number))
        .filter(|&l| l > 0);
    let method_line = first_line.unwrap_or(1);

    if let Ok(desc) = cp.try_get_utf8(method.descriptor_index) {
        for fqn in extract_descriptor_types(&desc.to_str_lossy()) {
            type_refs.push(TypeRefSite {
                target_fqn: fqn,
                line: method_line,
            });
        }
    }
    collect_signature_refs(&method.attributes, cp, method_line, type_refs);
    let mut method_anns = BTreeSet::new();
    collect_annotations(&method.attributes, cp, &mut method_anns);
    for ann in method_anns {
        type_refs.push(TypeRefSite {
            target_fqn: ann,
            line: method_line,
        });
    }
    scan_method_attributes(&method.attributes, &line_table, method_line, cp, bootstrap_methods, type_refs, method_calls);
    first_line
}

fn scan_method_attributes(
    attrs: &[Attribute],
    line_table: &[LineNumber],
    method_line: usize,
    cp: &ConstantPool<'_>,
    bootstrap_methods: &[BootstrapMethod],
    type_refs: &mut Vec<TypeRefSite>,
    method_calls: &mut Vec<MethodCallSite>,
) {
    for attr in attrs {
        match attr {
            Attribute::Exceptions {
                exception_indexes, ..
            } => {
                for &idx in exception_indexes {
                    if let Ok(cls) = cp.try_get_class(idx) {
                        type_refs.push(TypeRefSite {
                            target_fqn: slash_to_dot(&cls.to_str_lossy()),
                            line: method_line,
                        });
                    }
                }
            }
            Attribute::Code {
                code,
                exception_table,
                ..
            } => {
                for entry in exception_table {
                    if entry.catch_type != 0 {
                        let line = lookup_line(line_table, usize::from(entry.handler_pc));
                        push_class_ref(cp, entry.catch_type, line, type_refs);
                    }
                }
                scan_code_instructions(
                    code,
                    line_table,
                    cp,
                    bootstrap_methods,
                    type_refs,
                    method_calls,
                );
            }
            _ => {}
        }
    }
}

fn scan_code_instructions(
    code: &[Instruction],
    line_table: &[LineNumber],
    cp: &ConstantPool<'_>,
    bootstrap_methods: &[BootstrapMethod],
    type_refs: &mut Vec<TypeRefSite>,
    method_calls: &mut Vec<MethodCallSite>,
) {
    for (idx, inst) in code.iter().enumerate() {
        let line = lookup_line(line_table, idx);
        match *inst {
            Instruction::Invokevirtual(cp_idx)
            | Instruction::Invokespecial(cp_idx)
            | Instruction::Invokestatic(cp_idx)
            | Instruction::Invokeinterface(cp_idx, _) => {
                if let Some((owner, name, desc)) = resolve_member_ref(cp, cp_idx) {
                    type_refs.push(TypeRefSite {
                        target_fqn: owner.clone(),
                        line,
                    });
                    for t in extract_descriptor_types(&desc) {
                        type_refs.push(TypeRefSite { target_fqn: t, line });
                    }
                    method_calls.push(MethodCallSite {
                        owner_fqn: owner,
                        method_name: name,
                        line,
                    });
                }
            }
            Instruction::Getstatic(cp_idx)
            | Instruction::Putstatic(cp_idx)
            | Instruction::Getfield(cp_idx)
            | Instruction::Putfield(cp_idx) => {
                if let Some((owner, _, desc)) = resolve_member_ref(cp, cp_idx) {
                    type_refs.push(TypeRefSite {
                        target_fqn: owner,
                        line,
                    });
                    for t in extract_descriptor_types(&desc) {
                        type_refs.push(TypeRefSite { target_fqn: t, line });
                    }
                }
            }
            Instruction::New(cp_idx)
            | Instruction::Anewarray(cp_idx)
            | Instruction::Multianewarray(cp_idx, _)
            | Instruction::Checkcast(cp_idx)
            | Instruction::Instanceof(cp_idx) => {
                push_class_ref(cp, cp_idx, line, type_refs);
            }
            Instruction::Ldc(cp_idx) => push_class_ref(cp, u16::from(cp_idx), line, type_refs),
            Instruction::Ldc_w(cp_idx) => push_class_ref(cp, cp_idx, line, type_refs),
            Instruction::Invokedynamic(cp_idx) => {
                scan_invokedynamic(cp, cp_idx, bootstrap_methods, line, type_refs, method_calls);
            }
            _ => {}
        }
    }
}

fn scan_invokedynamic(
    cp: &ConstantPool<'_>,
    cp_idx: u16,
    bootstrap_methods: &[BootstrapMethod],
    line: usize,
    type_refs: &mut Vec<TypeRefSite>,
    method_calls: &mut Vec<MethodCallSite>,
) {
    let Some(Constant::InvokeDynamic {
        bootstrap_method_attr_index,
        name_and_type_index,
    }) = cp.get(cp_idx)
    else {
        return;
    };
    if let Ok((_, desc_idx)) = cp.try_get_name_and_type(*name_and_type_index) {
        if let Ok(desc) = cp.try_get_utf8(*desc_idx) {
            for t in extract_descriptor_types(&desc.to_str_lossy()) {
                type_refs.push(TypeRefSite { target_fqn: t, line });
            }
        }
    }
    let Some(bm) = bootstrap_methods.get(usize::from(*bootstrap_method_attr_index)) else {
        return;
    };
    for &arg_idx in &bm.arguments {
        match cp.get(arg_idx) {
            Some(Constant::MethodType(desc_idx)) => {
                if let Ok(desc) = cp.try_get_utf8(*desc_idx) {
                    for t in extract_descriptor_types(&desc.to_str_lossy()) {
                        type_refs.push(TypeRefSite { target_fqn: t, line });
                    }
                }
            }
            Some(Constant::MethodHandle { reference_index, .. }) => {
                let is_field = matches!(cp.get(*reference_index), Some(Constant::FieldRef { .. }));
                if let Some((owner, name, desc)) = resolve_member_ref(cp, *reference_index) {
                    type_refs.push(TypeRefSite {
                        target_fqn: owner.clone(),
                        line,
                    });
                    for t in extract_descriptor_types(&desc) {
                        type_refs.push(TypeRefSite { target_fqn: t, line });
                    }
                    if !is_field {
                        method_calls.push(MethodCallSite {
                            owner_fqn: owner,
                            method_name: name,
                            line,
                        });
                    }
                }
            }
            _ => {}
        }
    }
}

fn resolve_member_ref(cp: &ConstantPool<'_>, index: u16) -> Option<(String, String, String)> {
    let (class_idx, nat_idx) = match cp.get(index)? {
        Constant::MethodRef {
            class_index,
            name_and_type_index,
        }
        | Constant::InterfaceMethodRef {
            class_index,
            name_and_type_index,
        }
        | Constant::FieldRef {
            class_index,
            name_and_type_index,
        } => (*class_index, *name_and_type_index),
        _ => return None,
    };
    let raw_cls = cp.try_get_class(class_idx).ok()?.to_str_lossy().into_owned();
    let owner = normalize_class_name(&raw_cls)?;
    let (name_idx, desc_idx) = cp.try_get_name_and_type(nat_idx).ok()?;
    let name = cp.try_get_utf8(*name_idx).ok()?.to_str_lossy().into_owned();
    let desc = cp.try_get_utf8(*desc_idx).ok()?.to_str_lossy().into_owned();
    Some((owner, name, desc))
}

fn push_class_ref(cp: &ConstantPool<'_>, idx: u16, line: usize, out: &mut Vec<TypeRefSite>) {
    if let Ok(raw) = cp.try_get_class(idx) {
        if let Some(fqn) = normalize_class_name(&raw.to_str_lossy()) {
            out.push(TypeRefSite {
                target_fqn: fqn,
                line,
            });
        }
    }
}

fn lookup_line(line_table: &[LineNumber], inst_idx: usize) -> usize {
    if line_table.is_empty() {
        return 1;
    }
    let key = u16::try_from(inst_idx).unwrap_or(u16::MAX);
    match line_table.binary_search_by_key(&key, |ln| ln.start_pc) {
        Ok(i) => usize::from(line_table[i].line_number).max(1),
        Err(0) => usize::from(line_table[0].line_number).max(1),
        Err(i) => usize::from(line_table[i - 1].line_number).max(1),
    }
}

fn normalize_class_name(raw: &str) -> Option<String> {
    let trimmed = raw.trim_start_matches('[');
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with('L') && trimmed.ends_with(';') {
        return Some(slash_to_dot(&trimmed[1..trimmed.len() - 1]));
    }
    if trimmed.len() == 1 && matches!(trimmed.as_bytes()[0], b'B' | b'C' | b'D' | b'F' | b'I' | b'J' | b'S' | b'Z' | b'V') {
        return None;
    }
    Some(slash_to_dot(trimmed))
}

fn slash_to_dot(raw: &str) -> String {
    raw.replace('/', ".")
}

fn split_package_and_simple(fqn: &str) -> (String, String) {
    match fqn.rsplit_once('.') {
        Some((pkg, simple)) => (pkg.to_string(), simple.to_string()),
        None => (String::new(), fqn.to_string()),
    }
}

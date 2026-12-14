use crate::lang::syntax::{join_rel_path, parent_dir};
use crate::model::{normalize_rel_path, FileSnapshot};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

const MAX_REF_DEPTH: usize = 16;

pub(super) enum RefError {
    Remote(String),
    Broken(String),
    Cycle(String),
}

pub(super) struct RefResolver<'a> {
    files: HashMap<String, &'a str>,
    cache: HashMap<String, Result<Value, String>>,
}

impl<'a> RefResolver<'a> {
    pub(super) fn new(files: &'a [FileSnapshot]) -> Self {
        let map = files
            .iter()
            .map(|f| (normalize_rel_path(&f.rel_path), f.content.as_str()))
            .collect();
        Self {
            files: map,
            cache: HashMap::new(),
        }
    }

    pub(super) fn get_raw(&self, rel_path: &str) -> Option<&'a str> {
        self.files.get(&normalize_rel_path(rel_path)).copied()
    }

    pub(super) fn get_doc(&mut self, rel_path: &str) -> Result<Value, String> {
        let norm = normalize_rel_path(rel_path);
        if let Some(cached) = self.cache.get(&norm) {
            return cached.clone();
        }
        let parsed = match self.files.get(&norm) {
            Some(content) => parse_spec_doc(&norm, content),
            None => Err(format!("referenced file '{norm}' does not exist in repository")),
        };
        self.cache.insert(norm, parsed.clone());
        parsed
    }

    /// Resolve a `$ref` string starting from `from_doc`, returning `(target_doc, pointer, value)`.
    pub(super) fn resolve_ref_detailed(
        &mut self,
        from_doc: &str,
        ref_str: &str,
    ) -> Result<(String, String, Value), RefError> {
        let mut visited = HashSet::new();
        self.resolve_ref_inner(from_doc, ref_str, &mut visited, 0)
    }

    pub(super) fn deref_value(
        &mut self,
        from_doc: &str,
        val: &Value,
    ) -> Result<(String, Value), RefError> {
        if let Some(ref_str) = val
            .as_object()
            .and_then(|m| m.get("$ref"))
            .and_then(Value::as_str)
        {
            self.resolve_ref_detailed(from_doc, ref_str)
                .map(|(doc, _, resolved)| (doc, resolved))
        } else {
            Ok((from_doc.to_string(), val.clone()))
        }
    }

    fn resolve_ref_inner(
        &mut self,
        from_doc: &str,
        ref_str: &str,
        visited: &mut HashSet<(String, String)>,
        depth: usize,
    ) -> Result<(String, String, Value), RefError> {
        if depth >= MAX_REF_DEPTH {
            return Err(RefError::Cycle(format!(
                "$ref chain exceeded max depth ({MAX_REF_DEPTH}) at '{ref_str}'"
            )));
        }
        let trimmed = ref_str.trim();
        if trimmed.is_empty() {
            return Err(RefError::Broken("empty $ref value".to_string()));
        }
        if is_file_uri(trimmed) {
            return Err(RefError::Broken(format!(
                "local file URI '{trimmed}' is not allowed; use a repository-relative path"
            )));
        }
        if is_remote_ref(trimmed) {
            return Err(RefError::Remote(trimmed.to_string()));
        }

        let (file_part, ptr_part) = match trimmed.split_once('#') {
            Some((f, p)) => (f, Some(p)),
            None => (trimmed, None),
        };
        let target_doc = resolve_target_doc(from_doc, file_part)?;
        let ptr_key = ptr_part.unwrap_or("").to_string();
        if !visited.insert((target_doc.clone(), ptr_key.clone())) {
            return Err(RefError::Cycle(format!(
                "circular $ref detected at '{trimmed}'"
            )));
        }

        let doc = self.get_doc(&target_doc).map_err(RefError::Broken)?;
        let resolved = match ptr_part {
            None | Some("") => doc,
            Some(ptr) => lookup_json_pointer(&doc, ptr).ok_or_else(|| {
                RefError::Broken(format!(
                    "$ref '{trimmed}' pointer '#{ptr}' not found in '{target_doc}'"
                ))
            })?,
        };

        if let Some(next_ref) = resolved
            .as_object()
            .and_then(|m| m.get("$ref"))
            .and_then(Value::as_str)
        {
            return self.resolve_ref_inner(&target_doc, next_ref, visited, depth + 1);
        }
        Ok((target_doc, ptr_key, resolved))
    }
}

pub(super) fn parse_spec_doc(rel_path: &str, content: &str) -> Result<Value, String> {
    let is_json = rel_path.to_ascii_lowercase().ends_with(".json");
    let val: Value = if is_json {
        serde_json::from_str(content).map_err(|e| format!("invalid JSON: {e}"))?
    } else {
        serde_saphyr::from_str(content).map_err(|e| format!("invalid YAML: {e}"))?
    };
    if !val.is_object() {
        return Err("OpenAPI document root must be a YAML/JSON object".to_string());
    }
    Ok(val)
}

fn is_file_uri(ref_str: &str) -> bool {
    ref_str.to_ascii_lowercase().starts_with("file:")
}

fn is_remote_ref(ref_str: &str) -> bool {
    let lower = ref_str.to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://") || lower.contains("://")
}

fn has_windows_drive_prefix(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn resolve_target_doc(from_doc: &str, file_part: &str) -> Result<String, RefError> {
    if file_part.is_empty() {
        return Ok(normalize_rel_path(from_doc));
    }
    let decoded = percent_decode(file_part);
    if decoded.starts_with('/')
        || decoded.starts_with('\\')
        || has_windows_drive_prefix(&decoded)
    {
        return Err(RefError::Broken(format!(
            "absolute $ref path '{file_part}' is not confined to repository root"
        )));
    }
    join_rel_path(parent_dir(&normalize_rel_path(from_doc)), &decoded).ok_or_else(|| {
        RefError::Broken(format!(
            "relative $ref path '{file_part}' escapes repository root"
        ))
    })
}

fn lookup_json_pointer(root: &Value, ptr: &str) -> Option<Value> {
    let rest = ptr.strip_prefix('/')?;
    let mut cur = root;
    for raw_seg in rest.split('/') {
        let decoded = percent_decode(raw_seg)
            .replace("~1", "/")
            .replace("~0", "~");
        cur = match cur {
            Value::Object(map) => map.get(&decoded)?,
            Value::Array(arr) => {
                let idx: usize = decoded.parse().ok()?;
                arr.get(idx)?
            }
            _ => return None,
        };
    }
    Some(cur.clone())
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((h << 4) | l);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Collect all `$ref` string values in a parsed OpenAPI document, skipping `example`/`examples`.
pub(super) fn collect_all_refs(val: &Value, out: &mut Vec<String>) {
    match val {
        Value::Object(map) => {
            if let Some(Value::String(r)) = map.get("$ref") {
                out.push(r.clone());
            }
            for (k, v) in map {
                if (k == "$ref" && v.is_string()) || k == "example" || k == "examples" {
                    continue;
                }
                collect_all_refs(v, out);
            }
        }
        Value::Array(arr) => {
            for item in arr {
                collect_all_refs(item, out);
            }
        }
        _ => {}
    }
}

/// Best-effort 1-indexed line lookup for a literal needle in a YAML/JSON file.
pub(super) fn find_line(content: &str, needle: &str) -> usize {
    if needle.is_empty() {
        return 0;
    }
    content
        .lines()
        .enumerate()
        .find_map(|(idx, line)| line.contains(needle).then_some(idx + 1))
        .unwrap_or(0)
}

/// Locate the 1-indexed line of an HTTP method under an exact route key in YAML or JSON.
pub(super) fn find_operation_line(content: &str, route: &str, method: &str) -> usize {
    if content.trim_start().starts_with('{') {
        find_json_operation_line(content, route, method)
    } else {
        find_yaml_operation_line(content, route, method)
    }
}

fn yaml_key_matches(trimmed: &str, key: &str) -> bool {
    let Some(rest) = trimmed
        .strip_prefix(key)
        .or_else(|| trimmed.strip_prefix(&format!("\"{key}\"")))
        .or_else(|| trimmed.strip_prefix(&format!("'{key}'")))
    else {
        return false;
    };
    rest.trim_start().starts_with(':')
}

fn line_indent(line: &str) -> usize {
    line.bytes().take_while(|&b| b == b' ' || b == b'\t').count()
}

fn find_yaml_operation_line(content: &str, route: &str, method: &str) -> usize {
    let lines: Vec<&str> = content.lines().collect();
    let Some(paths_idx) = lines.iter().position(|l| {
        line_indent(l) == 0 && yaml_key_matches(l.trim(), "paths")
    }) else {
        return 0;
    };
    let mut route_idx = None;
    let mut route_indent = 0usize;
    for (idx, &line) in lines.iter().enumerate().skip(paths_idx + 1) {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let ind = line_indent(line);
        if ind == 0 {
            break;
        }
        if yaml_key_matches(trimmed, route) {
            route_idx = Some(idx);
            route_indent = ind;
            break;
        }
    }
    let Some(r_idx) = route_idx else {
        return 0;
    };
    let mut method_indent: Option<usize> = None;
    for (idx, &line) in lines.iter().enumerate().skip(r_idx + 1) {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let ind = line_indent(line);
        if ind <= route_indent {
            break;
        }
        let target_ind = *method_indent.get_or_insert(ind);
        if ind == target_ind && yaml_key_matches(trimmed, method) {
            return idx + 1;
        }
    }
    r_idx + 1
}

fn json_key_matches(line: &str, key: &str) -> bool {
    let needle = format!("\"{key}\"");
    let Some(pos) = line.find(&needle) else {
        return false;
    };
    line[pos + needle.len()..].trim_start().starts_with(':')
}

fn find_json_operation_line(content: &str, route: &str, method: &str) -> usize {
    let lines: Vec<&str> = content.lines().collect();
    let Some(paths_idx) = lines.iter().position(|l| json_key_matches(l, "paths")) else {
        return 0;
    };
    let Some(r_idx) = lines
        .iter()
        .enumerate()
        .skip(paths_idx + 1)
        .find_map(|(i, l)| json_key_matches(l, route).then_some(i))
    else {
        return 0;
    };
    let mut depth = 0i32;
    let mut entered = false;
    for (idx, &line) in lines.iter().enumerate().skip(r_idx) {
        if entered && depth == 1 && json_key_matches(line, method) {
            return idx + 1;
        }
        for ch in line.chars() {
            match ch {
                '{' => {
                    depth += 1;
                    entered = true;
                }
                '}' => depth -= 1,
                _ => {}
            }
        }
        if entered && depth <= 0 {
            break;
        }
    }
    r_idx + 1
}

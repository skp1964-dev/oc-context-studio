//! Minimal, comment-preserving editor for OpenCode's JSONC configuration.
//!
//! Only `mcp.servers.<name>`, the `plugins` array, provider entries
//! (`providers.<id>`, plus the deprecated `provider.<id>`) and the top-level
//! `disabled_providers`/`enabled_providers` arrays are touched. The result is
//! parsed with `json5` before it is written, and the original is backed up first.

use crate::inventory::opencode_config_dir;
use crate::library::valid_name;
use anyhow::{bail, Context, Result};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

fn skip_ws(text: &[u8], mut i: usize, end: usize) -> usize {
    loop {
        while i < end && (text[i] as char).is_whitespace() {
            i += 1;
        }
        if i + 1 < end && text[i] == b'/' && text[i + 1] == b'/' {
            i += 2;
            while i < end && text[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if i + 1 < end && text[i] == b'/' && text[i + 1] == b'*' {
            i += 2;
            while i + 1 < end && !(text[i] == b'*' && text[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(end);
            continue;
        }
        break;
    }
    i
}

fn scan_string(text: &[u8], i: usize, end: usize) -> Option<usize> {
    if text.get(i) != Some(&b'"') {
        return None;
    }
    let mut j = i + 1;
    let mut esc = false;
    while j < end {
        let c = text[j];
        if esc {
            esc = false;
        } else if c == b'\\' {
            esc = true;
        } else if c == b'"' {
            return Some(j + 1);
        }
        j += 1;
    }
    None
}

fn matching(text: &[u8], open: usize, end: usize) -> Option<usize> {
    let open_c = *text.get(open)?;
    let close_c = match open_c {
        b'{' => b'}',
        b'[' => b']',
        _ => return None,
    };
    let mut depth = 0i32;
    let mut i = open;
    while i < end {
        let c = text[i];
        if c == b'"' {
            i = scan_string(text, i, end)?;
            continue;
        }
        if c == b'/' && i + 1 < end && text[i + 1] == b'/' {
            i += 2;
            while i < end && text[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if c == b'/' && i + 1 < end && text[i + 1] == b'*' {
            i += 2;
            while i + 1 < end && !(text[i] == b'*' && text[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(end);
            continue;
        }
        if c == open_c {
            depth += 1;
        } else if c == close_c {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
        }
        i += 1;
    }
    None
}

fn skip_value(text: &[u8], i: usize, end: usize) -> Option<usize> {
    match *text.get(i)? {
        b'{' | b'[' => matching(text, i, end).map(|c| c + 1),
        b'"' => scan_string(text, i, end),
        _ => {
            let mut j = i;
            while j < end && text[j] != b',' && text[j] != b'}' && text[j] != b']' {
                j += 1;
            }
            Some(j)
        }
    }
}

/// Find `"key": { ... }` inside an object; returns (key quote, value open, value close).
fn find_prop(text: &[u8], open: usize, close: usize, key: &str) -> Option<(usize, usize, usize)> {
    let mut i = open + 1;
    while i < close {
        i = skip_ws(text, i, close);
        if i >= close || text[i] == b'}' {
            break;
        }
        if text[i] != b'"' {
            return None;
        }
        let key_start = i;
        let key_end = scan_string(text, i, close)?;
        let key_value = std::str::from_utf8(&text[i + 1..key_end - 1]).ok()?;
        i = skip_ws(text, key_end, close);
        if text.get(i) != Some(&b':') {
            return None;
        }
        i = skip_ws(text, i + 1, close);
        if text.get(i) == Some(&b'{') {
            let vclose = matching(text, i, close)?;
            if key_value == key {
                return Some((key_start, i, vclose));
            }
            i = vclose + 1;
        } else {
            i = skip_value(text, i, close)?;
        }
        i = skip_ws(text, i, close);
        if text.get(i) == Some(&b',') {
            i += 1;
        }
    }
    None
}

fn last_significant(text: &[u8], open: usize, close: usize) -> usize {
    let mut j = close;
    while j > open + 1 {
        j -= 1;
        if !(text[j] as char).is_whitespace() {
            return j;
        }
    }
    open
}

fn indent_before(text: &str, idx: usize) -> String {
    let line_start = text[..idx].rfind('\n').map(|p| p + 1).unwrap_or(0);
    let line = &text[line_start..idx];
    if line.chars().all(|c| c == ' ' || c == '\t') {
        line.to_string()
    } else {
        String::new()
    }
}

fn insert_prop(text: &str, open: usize, close: usize, prop: &str) -> String {
    let bytes = text.as_bytes();
    let first = skip_ws(bytes, open + 1, close);
    if first >= close {
        let indent = indent_before(text, close);
        return format!("{}\n{prop}\n{indent}{}", &text[..open + 1], &text[close..]);
    }
    let last = last_significant(bytes, open, close);
    let sep = if bytes[last] == b',' { "" } else { "," };
    format!("{}{}\n{prop}{}", &text[..last + 1], sep, &text[last + 1..])
}

fn remove_prop(text: &str, key_start: usize, value_close: usize) -> String {
    let line_start = text[..key_start].rfind('\n').map(|p| p + 1).unwrap_or(0);
    let bytes = text.as_bytes();
    let mut end = value_close + 1;
    while end < bytes.len() && matches!(bytes[end], b' ' | b'\t' | b'\r') {
        end += 1;
    }
    if end < bytes.len() && bytes[end] == b',' {
        end += 1;
    }
    if end < bytes.len() && bytes[end] == b'\r' {
        end += 1;
    }
    if end < bytes.len() && bytes[end] == b'\n' {
        end += 1;
    }
    format!("{}{}", &text[..line_start], &text[end..])
}

fn server_block(name: &str, config: &Value, base: &str) -> String {
    let name_indent = format!("{base}    ");
    let field_indent = format!("{base}        ");
    let mut out = format!(
        "{name_indent}{}: {{\n",
        serde_json::to_string(name).unwrap_or_else(|_| "\"server\"".into())
    );
    if let Some(obj) = config.as_object() {
        for (k, v) in obj {
            out.push_str(&format!(
                "{field_indent}{}: {},\n",
                serde_json::to_string(k).unwrap_or_default(),
                serde_json::to_string(v).unwrap_or_else(|_| "null".into())
            ));
        }
    }
    out.push_str(&format!("{name_indent}}}"));
    out
}

/// Insert or replace `mcp.servers.<name>` in a JSONC document.
pub fn upsert_server(text: &str, name: &str, config: &Value, force: bool) -> Result<String> {
    if !valid_name(name) {
        bail!("invalid server name");
    }
    let bytes = text.as_bytes();
    let root_open = skip_ws(bytes, 0, bytes.len());
    if bytes.get(root_open) != Some(&b'{') {
        bail!("configuration is not a JSON object");
    }
    let root_close = matching(bytes, root_open, bytes.len()).context("unbalanced JSON object")?;

    if let Some((_, mcp_open, mcp_close)) = find_prop(bytes, root_open, root_close, "mcp") {
        if let Some((_, servers_open, servers_close)) =
            find_prop(bytes, mcp_open, mcp_close, "servers")
        {
            if let Some((key_start, _, value_close)) =
                find_prop(bytes, servers_open, servers_close, name)
            {
                if !force {
                    bail!("MCP server '{name}' already exists in the global config (use force)");
                }
                let stripped = remove_prop(text, key_start, value_close);
                return upsert_server(&stripped, name, config, false);
            }
            let base = indent_before(text, servers_close);
            let entry = server_block(name, config, &base);
            return Ok(insert_prop(text, servers_open, servers_close, &entry));
        }

        // mcp exists, servers does not.
        let mcp_indent = indent_before(text, mcp_close);
        let servers_indent = format!("{mcp_indent}  ");
        let entry = server_block(name, config, &servers_indent);
        let prop = format!("{servers_indent}\"servers\": {{\n{entry}\n{servers_indent}}}");
        return Ok(insert_prop(text, mcp_open, mcp_close, &prop));
    }

    // No mcp block at all.
    let root_indent = indent_before(text, root_close);
    let mcp_indent = format!("{root_indent}  ");
    let servers_indent = format!("{mcp_indent}  ");
    let entry = server_block(name, config, &servers_indent);
    let servers = format!("{servers_indent}\"servers\": {{\n{entry}\n{servers_indent}}}");
    let mcp = format!("{mcp_indent}\"mcp\": {{\n{servers}\n{mcp_indent}}}");
    Ok(insert_prop(text, root_open, root_close, &mcp))
}

/// Find `"key": [ ... ]` (an array-valued property) inside an object.
fn find_array_prop(
    text: &[u8],
    open: usize,
    close: usize,
    key: &str,
) -> Option<(usize, usize, usize)> {
    let mut i = open + 1;
    while i < close {
        i = skip_ws(text, i, close);
        if i >= close || text[i] == b'}' {
            break;
        }
        if text[i] != b'"' {
            return None;
        }
        let key_start = i;
        let key_end = scan_string(text, i, close)?;
        let key_value = std::str::from_utf8(&text[i + 1..key_end - 1]).ok()?;
        i = skip_ws(text, key_end, close);
        if text.get(i) != Some(&b':') {
            return None;
        }
        i = skip_ws(text, i + 1, close);
        if text.get(i) == Some(&b'[') {
            let vclose = matching(text, i, close)?;
            if key_value == key {
                return Some((key_start, i, vclose));
            }
            i = vclose + 1;
        } else if text.get(i) == Some(&b'{') {
            i = matching(text, i, close)? + 1;
        } else {
            i = skip_value(text, i, close)?;
        }
        i = skip_ws(text, i, close);
        if text.get(i) == Some(&b',') {
            i += 1;
        }
    }
    None
}

/// Spans `(start, end)` of each top-level element of an array.
fn array_elements(text: &[u8], open: usize, close: usize) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut i = open + 1;
    while i < close {
        i = skip_ws(text, i, close);
        if i >= close {
            break;
        }
        let Some(end) = skip_value(text, i, close) else {
            break;
        };
        out.push((i, end));
        i = skip_ws(text, end, close);
        if i < close && text[i] == b',' {
            i += 1;
        }
    }
    out
}

/// The `package` identity of a `plugins` array element: the string itself, or
/// the `package` field of an object entry.
fn element_package(text: &str, start: usize, end: usize) -> Option<String> {
    let v: Value = json5::from_str(&text[start..end]).ok()?;
    match v {
        Value::String(s) => Some(s),
        Value::Object(o) => o.get("package")?.as_str().map(str::to_string),
        _ => None,
    }
}

/// Remove an array element span plus any trailing comma and whitespace.
fn remove_element(text: &str, start: usize, end: usize) -> String {
    let bytes = text.as_bytes();
    let mut e = end;
    while e < bytes.len() && matches!(bytes[e], b' ' | b'\t' | b'\r' | b'\n') {
        e += 1;
    }
    if e < bytes.len() && bytes[e] == b',' {
        e += 1;
    }
    let mut s = start;
    while s > 0 && matches!(bytes[s - 1], b' ' | b'\t') {
        s -= 1;
    }
    format!("{}{}", &text[..s], &text[e..])
}

/// Append `entry` (already serialised JSON) to an array, on its own line.
fn append_array_element(text: &str, arr_open: usize, arr_close: usize, entry: &str) -> String {
    let bytes = text.as_bytes();
    let first = skip_ws(bytes, arr_open + 1, arr_close);
    let indent = indent_before(text, arr_close);
    if first >= arr_close {
        return format!(
            "{}\n{indent}  {entry}\n{indent}{}",
            &text[..arr_open + 1],
            &text[arr_close..]
        );
    }
    let elems = array_elements(bytes, arr_open, arr_close);
    let (_, last_end) = elems[elems.len() - 1];
    let mut p = last_end;
    while p < bytes.len() && matches!(bytes[p], b' ' | b'\t') {
        p += 1;
    }
    if p < bytes.len() && bytes[p] == b',' {
        // A trailing comma is already present: insert the entry after it.
        let insert_at = p + 1;
        format!(
            "{}\n{indent}  {entry},{}",
            &text[..insert_at],
            &text[insert_at..]
        )
    } else {
        // No trailing comma: add one, then the new entry.
        format!("{},\n{indent}  {entry},{}", &text[..p], &text[p..])
    }
}

/// Insert `entry` into the `plugins` array, refusing to clobber an existing
/// entry with the same `package` unless `force` is set.
pub fn upsert_plugin(text: &str, entry: &str, package: &str, force: bool) -> Result<String> {
    let bytes = text.as_bytes();
    let root_open = skip_ws(bytes, 0, bytes.len());
    if bytes.get(root_open) != Some(&b'{') {
        bail!("configuration is not a JSON object");
    }
    let root_close = matching(bytes, root_open, bytes.len()).context("unbalanced JSON object")?;

    if let Some((_, arr_open, arr_close)) = find_array_prop(bytes, root_open, root_close, "plugins")
    {
        for (s, e) in array_elements(bytes, arr_open, arr_close) {
            if element_package(text, s, e).as_deref() == Some(package) {
                if !force {
                    bail!("plugin '{package}' is already registered in the config (use force)");
                }
                let stripped = remove_element(text, s, e);
                return upsert_plugin(&stripped, entry, package, false);
            }
        }
        return Ok(append_array_element(text, arr_open, arr_close, entry));
    }

    // No plugins array: create one at the root.
    let root_indent = indent_before(text, root_close);
    let prop = format!("{root_indent}\"plugins\": [\n{root_indent}  {entry}\n{root_indent}]");
    Ok(insert_prop(text, root_open, root_close, &prop))
}

/// Remove the `plugins` array entry with the given `package`. Returns the
/// updated text and whether anything was removed.
pub fn remove_plugin(text: &str, package: &str) -> Result<(String, bool)> {
    let bytes = text.as_bytes();
    let root_open = skip_ws(bytes, 0, bytes.len());
    if bytes.get(root_open) != Some(&b'{') {
        bail!("configuration is not a JSON object");
    }
    let root_close = matching(bytes, root_open, bytes.len()).context("unbalanced JSON object")?;
    let Some((_, arr_open, arr_close)) = find_array_prop(bytes, root_open, root_close, "plugins")
    else {
        return Ok((text.to_string(), false));
    };
    for (s, e) in array_elements(bytes, arr_open, arr_close) {
        if element_package(text, s, e).as_deref() == Some(package) {
            return Ok((remove_element(text, s, e), true));
        }
    }
    Ok((text.to_string(), false))
}

fn provider_block(id: &str, config: &Value, indent: &str) -> String {
    let field_indent = format!("{indent}  ");
    let pretty_indent = |value: &Value| -> String {
        let pretty = serde_json::to_string_pretty(value)
            .unwrap_or_else(|_| serde_json::to_string(value).unwrap_or_else(|_| "null".into()));
        pretty
            .lines()
            .enumerate()
            .map(|(i, line)| {
                if i == 0 {
                    line.to_string()
                } else {
                    format!("\n{field_indent}{line}")
                }
            })
            .collect()
    };
    let mut out = format!(
        "{indent}{}: {{\n",
        serde_json::to_string(id).unwrap_or_else(|_| "\"provider\"".into())
    );
    if let Some(obj) = config.as_object() {
        let len = obj.len();
        for (i, (k, v)) in obj.iter().enumerate() {
            out.push_str(&format!(
                "{field_indent}{}: {}{}\n",
                serde_json::to_string(k).unwrap_or_default(),
                pretty_indent(v),
                if i + 1 == len { "" } else { "," }
            ));
        }
    }
    out.push_str(&format!("{indent}}}"));
    out
}

fn remove_from_container(text: &str, container: &str, id: &str) -> Result<(String, bool)> {
    let bytes = text.as_bytes();
    let root_open = skip_ws(bytes, 0, bytes.len());
    if bytes.get(root_open) != Some(&b'{') {
        bail!("configuration is not a JSON object");
    }
    let root_close = matching(bytes, root_open, bytes.len()).context("unbalanced JSON object")?;
    let Some((_, container_open, container_close)) =
        find_prop(bytes, root_open, root_close, container)
    else {
        return Ok((text.to_string(), false));
    };
    let Some((key_start, _, value_close)) = find_prop(bytes, container_open, container_close, id)
    else {
        return Ok((text.to_string(), false));
    };
    Ok((remove_prop(text, key_start, value_close), true))
}

/// Insert or replace a top-level provider entry in the V2 `providers` map.
///
/// A matching entry in the deprecated `provider` map is treated as an
/// existing provider: it is refused without `force` and moved on replacement.
pub fn upsert_provider(text: &str, id: &str, config: &Value, force: bool) -> Result<String> {
    if !valid_name(id) {
        bail!("invalid provider id");
    }
    if !config.is_object() {
        bail!("provider configuration must be a JSON object");
    }
    if let Ok(document) = json5::from_str::<Value>(text) {
        if let Some(value) = document.get("providers") {
            if !value.is_object() {
                bail!("`providers` in the configuration is not an object");
            }
        }
        if let Some(value) = document.get("provider") {
            if !value.is_object() {
                bail!("`provider` in the configuration is not an object");
            }
        }
    }
    let bytes = text.as_bytes();
    let root_open = skip_ws(bytes, 0, bytes.len());
    if bytes.get(root_open) != Some(&b'{') {
        bail!("configuration is not a JSON object");
    }
    let root_close = matching(bytes, root_open, bytes.len()).context("unbalanced JSON object")?;

    // A legacy provider with the same id would be overridden silently; refuse
    // unless force is set, then remove it before writing the V2 entry.
    if let Some((_, legacy_open, legacy_close)) =
        find_prop(bytes, root_open, root_close, "provider")
    {
        if let Some((key_start, _, value_close)) = find_prop(bytes, legacy_open, legacy_close, id) {
            if !force {
                bail!("provider '{id}' already exists in the legacy `provider` block (use force)");
            }
            let stripped = remove_prop(text, key_start, value_close);
            return upsert_provider(&stripped, id, config, true);
        }
    }

    if let Some((_, providers_open, providers_close)) =
        find_prop(bytes, root_open, root_close, "providers")
    {
        if let Some((key_start, _, value_close)) =
            find_prop(bytes, providers_open, providers_close, id)
        {
            if !force {
                bail!("provider '{id}' already exists in the config (use force)");
            }
            let stripped = remove_prop(text, key_start, value_close);
            return upsert_provider(&stripped, id, config, true);
        }
        let indent = format!("{}  ", indent_before(text, providers_close));
        let entry = provider_block(id, config, &indent);
        return Ok(insert_prop(text, providers_open, providers_close, &entry));
    }

    let root_indent = indent_before(text, root_close);
    let providers_indent = format!("{root_indent}  ");
    let entry = provider_block(id, config, &format!("{providers_indent}  "));
    let prop = format!("{providers_indent}\"providers\": {{\n{entry}\n{providers_indent}}}");
    Ok(insert_prop(text, root_open, root_close, &prop))
}

/// Remove `id` from the V2 `providers` map and the deprecated `provider` map.
pub fn remove_provider(text: &str, id: &str) -> Result<(String, bool)> {
    if !valid_name(id) {
        bail!("invalid provider id");
    }
    let (first, removed_v2) = remove_from_container(text, "providers", id)?;
    let (second, removed_legacy) = remove_from_container(&first, "provider", id)?;
    Ok((second, removed_v2 || removed_legacy))
}

fn root_object_bounds(text: &str) -> Result<(usize, usize)> {
    let bytes = text.as_bytes();
    let root_open = skip_ws(bytes, 0, bytes.len());
    if bytes.get(root_open) != Some(&b'{') {
        bail!("configuration is not a JSON object");
    }
    let root_close = matching(bytes, root_open, bytes.len()).context("unbalanced JSON object")?;
    Ok((root_open, root_close))
}

fn string_array_values(
    text: &str,
    open: usize,
    close: usize,
) -> Result<Vec<(usize, usize, String)>> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    for (start, end) in array_elements(bytes, open, close) {
        let value: Value = json5::from_str(&text[start..end])
            .with_context(|| format!("invalid array element at byte {start}"))?;
        match value {
            Value::String(item) => out.push((start, end, item)),
            _ => bail!("provider enable/disable lists must contain only strings"),
        }
    }
    Ok(out)
}

/// Add or remove `id` from a top-level string array property. Returns the
/// updated document and whether anything changed.
fn set_top_level_string_member(
    text: &str,
    key: &str,
    id: &str,
    present: bool,
) -> Result<(String, bool)> {
    let document: Value = json5::from_str(text).context("configuration is not valid JSONC")?;
    if !document.is_object() {
        bail!("configuration is not a JSON object");
    }
    if let Some(value) = document.get(key) {
        if !value.is_array() {
            bail!("`{key}` in the configuration is not an array");
        }
    }
    let bytes = text.as_bytes();
    let (root_open, root_close) = root_object_bounds(text)?;
    let existing = find_array_prop(bytes, root_open, root_close, key);
    if present {
        if let Some((_, arr_open, arr_close)) = existing {
            let values = string_array_values(text, arr_open, arr_close)?;
            if values.iter().any(|(_, _, value)| value == id) {
                return Ok((text.to_string(), false));
            }
            let entry = serde_json::to_string(id)?;
            return Ok((
                append_array_element(text, arr_open, arr_close, &entry),
                true,
            ));
        }
        let root_indent = indent_before(text, root_close);
        let entry = serde_json::to_string(id)?;
        let prop = format!("{root_indent}\"{key}\": [\n{root_indent}  {entry}\n{root_indent}]");
        return Ok((insert_prop(text, root_open, root_close, &prop), true));
    }
    let Some((_, arr_open, arr_close)) = existing else {
        return Ok((text.to_string(), false));
    };
    let values = string_array_values(text, arr_open, arr_close)?;
    let Some((start, end, _)) = values.into_iter().find(|(_, _, value)| value == id) else {
        return Ok((text.to_string(), false));
    };
    Ok((remove_element(text, start, end), true))
}

/// Enable or disable a provider by editing only the top-level
/// `disabled_providers` list (and, when an `enabled_providers` allowlist is
/// present, ensuring an enabled provider is listed there). Comments and all
/// other fields are preserved.
pub fn set_provider_disabled(text: &str, id: &str, disabled: bool) -> Result<(String, bool)> {
    if !valid_name(id) {
        bail!("invalid provider id");
    }
    let document: Value = json5::from_str(text).context("configuration is not valid JSONC")?;
    if !document.is_object() {
        bail!("configuration is not a JSON object");
    }
    let (mut out, mut changed) =
        set_top_level_string_member(text, "disabled_providers", id, disabled)?;
    if !disabled && document.get("enabled_providers").is_some() {
        let already_enabled = document
            .get("enabled_providers")
            .and_then(Value::as_array)
            .is_some_and(|items| items.iter().any(|item| item.as_str() == Some(id)));
        if !already_enabled {
            let (next, added) = set_top_level_string_member(&out, "enabled_providers", id, true)?;
            out = next;
            changed |= added;
        }
    }
    if changed {
        json5::from_str::<Value>(&out).context("edited configuration is not valid JSONC")?;
    }
    Ok((out, changed))
}

/// Back up `path` (when present) then atomically replace it with `updated`.
pub fn write_config_atomic(
    dir: &Path,
    path: &Path,
    updated: &str,
    backup_label: &str,
) -> Result<()> {
    if path.is_file() {
        let backup = dir
            .join("backups")
            .join(format!("{backup_label}-{}", crate::models::now_secs()));
        fs::create_dir_all(&backup)?;
        fs::copy(path, backup.join(path.file_name().unwrap_or_default()))?;
    }
    fs::create_dir_all(dir)?;
    let tmp = path.with_extension("jsonc.tmp");
    fs::write(&tmp, updated)?;
    #[cfg(unix)]
    if let Ok(meta) = fs::metadata(path) {
        let _ = fs::set_permissions(&tmp, meta.permissions());
    }
    fs::rename(&tmp, path)?;
    Ok(())
}

/// Path of the active native OpenCode config (prefers an existing JSONC file).
pub fn native_config_path() -> PathBuf {
    let dir = opencode_config_dir();
    if dir.join("opencode.jsonc").is_file() {
        dir.join("opencode.jsonc")
    } else if dir.join("opencode.json").is_file() {
        dir.join("opencode.json")
    } else {
        dir.join("opencode.jsonc")
    }
}

/// Read and parse the active native config, if it exists.
pub fn read_native_config() -> Result<Option<(PathBuf, Value)>> {
    let path = native_config_path();
    let Ok(text) = fs::read_to_string(&path) else {
        return Ok(None);
    };
    let value: Value =
        json5::from_str(&text).with_context(|| format!("parse {}", path.display()))?;
    Ok(Some((path, value)))
}

/// Read `mcp.servers.<name>` from the active native OpenCode config.
pub fn read_native_server(name: &str) -> Result<Option<Value>> {
    if !valid_name(name) {
        bail!("invalid server name");
    }
    let path = native_config_path();
    let Ok(text) = fs::read_to_string(&path) else {
        return Ok(None);
    };
    let document: Value =
        json5::from_str(&text).with_context(|| format!("parse {}", path.display()))?;
    Ok(document.pointer(&format!("/mcp/servers/{name}")).cloned())
}

/// Insert or replace `mcp.servers.<name>` in the active native config through
/// the validated, backed-up, atomic editor.
pub fn upsert_native_server(name: &str, config: &Value, force: bool) -> Result<PathBuf> {
    if !valid_name(name) {
        bail!("invalid server name");
    }
    if !config.is_object() {
        bail!("server configuration must be a JSON object");
    }
    let dir = opencode_config_dir();
    let path = native_config_path();
    let original = fs::read_to_string(&path).unwrap_or_else(|_| "{}\n".to_string());
    let updated = upsert_server(&original, name, config, force)?;

    json5::from_str::<Value>(&updated).context("edited configuration is not valid JSONC")?;
    let check: Value = json5::from_str(&updated)?;
    if check.pointer(&format!("/mcp/servers/{name}")).is_none() {
        bail!("inserted server could not be verified");
    }

    write_config_atomic(&dir, &path, &updated, "mcp")?;
    Ok(path)
}

/// Remove `mcp.servers.<name>` from a JSONC document.
pub fn remove_server(text: &str, name: &str) -> Result<(String, bool)> {
    if !valid_name(name) {
        bail!("invalid server name");
    }
    let bytes = text.as_bytes();
    let root_open = skip_ws(bytes, 0, bytes.len());
    if bytes.get(root_open) != Some(&b'{') {
        bail!("configuration is not a JSON object");
    }
    let root_close = matching(bytes, root_open, bytes.len()).context("unbalanced JSON object")?;
    let Some((_, mcp_open, mcp_close)) = find_prop(bytes, root_open, root_close, "mcp") else {
        return Ok((text.to_string(), false));
    };
    let Some((_, servers_open, servers_close)) = find_prop(bytes, mcp_open, mcp_close, "servers")
    else {
        return Ok((text.to_string(), false));
    };
    let Some((key_start, _, value_close)) = find_prop(bytes, servers_open, servers_close, name)
    else {
        return Ok((text.to_string(), false));
    };
    Ok((remove_prop(text, key_start, value_close), true))
}

/// Insert or replace `providers.<id>` in the active native config through
/// the validated, backed-up, atomic editor.
pub fn upsert_native_provider(id: &str, config: &Value, force: bool) -> Result<PathBuf> {
    if !valid_name(id) {
        bail!("invalid provider id");
    }
    if !config.is_object() {
        bail!("provider configuration must be a JSON object");
    }
    let dir = opencode_config_dir();
    let path = native_config_path();
    let original = fs::read_to_string(&path).unwrap_or_else(|_| "{}\n".to_string());
    let updated = upsert_provider(&original, id, config, force)?;

    json5::from_str::<Value>(&updated).context("edited configuration is not valid JSONC")?;
    let check: Value = json5::from_str(&updated)?;
    if check.pointer(&format!("/providers/{id}")) != Some(config) {
        bail!("inserted provider could not be verified");
    }

    write_config_atomic(&dir, &path, &updated, "provider")?;
    Ok(path)
}

/// Enable or disable a declared provider in the active native config through
/// the validated, comment-preserving, backed-up, atomic editor.
pub fn set_native_provider_disabled(id: &str, disabled: bool) -> Result<(PathBuf, bool)> {
    if !valid_name(id) {
        bail!("invalid provider id");
    }
    let dir = opencode_config_dir();
    let path = native_config_path();
    let original = fs::read_to_string(&path)
        .with_context(|| format!("no native config at {}", path.display()))?;
    let document: Value =
        json5::from_str(&original).with_context(|| format!("parse {}", path.display()))?;
    if document.pointer(&format!("/providers/{id}")).is_none()
        && document.pointer(&format!("/provider/{id}")).is_none()
    {
        bail!("provider '{id}' is not declared in {}", path.display());
    }
    let (updated, changed) = set_provider_disabled(&original, id, disabled)?;
    if !changed {
        return Ok((path, false));
    }
    let check: Value = json5::from_str(&updated)?;
    let listed = check
        .get("disabled_providers")
        .and_then(Value::as_array)
        .is_some_and(|items| items.iter().any(|item| item.as_str() == Some(id)));
    if listed != disabled {
        bail!("provider enable/disable state could not be verified");
    }
    write_config_atomic(&dir, &path, &updated, "provider-toggle")?;
    Ok((path, true))
}

/// Remove a provider from the active native config through the validated
/// editor (both the V2 `providers` and deprecated `provider` maps).
pub fn remove_native_provider(id: &str) -> Result<bool> {
    if !valid_name(id) {
        bail!("invalid provider id");
    }
    let dir = opencode_config_dir();
    let path = native_config_path();
    let Ok(original) = fs::read_to_string(&path) else {
        return Ok(false);
    };
    let (updated, removed) = remove_provider(&original, id)?;
    if !removed {
        return Ok(false);
    }
    json5::from_str::<Value>(&updated).context("edited configuration is not valid JSONC")?;
    let check: Value = json5::from_str(&updated)?;
    if check.pointer(&format!("/providers/{id}")).is_some()
        || check.pointer(&format!("/provider/{id}")).is_some()
    {
        bail!("removed provider could not be verified");
    }
    write_config_atomic(&dir, &path, &updated, "provider-remove")?;
    Ok(true)
}

/// Remove a server from the active native config through the validated editor.
pub fn remove_native_server(name: &str) -> Result<bool> {
    if !valid_name(name) {
        bail!("invalid server name");
    }
    let dir = opencode_config_dir();
    let path = native_config_path();
    let Ok(original) = fs::read_to_string(&path) else {
        return Ok(false);
    };
    let (updated, removed) = remove_server(&original, name)?;
    if !removed {
        return Ok(false);
    }
    json5::from_str::<Value>(&updated).context("edited configuration is not valid JSONC")?;
    let check: Value = json5::from_str(&updated)?;
    if check.pointer(&format!("/mcp/servers/{name}")).is_some() {
        bail!("removed server could not be verified");
    }
    write_config_atomic(&dir, &path, &updated, "mcp-remove")?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const CONFIG: &str = r#"{
  // keep this comment
  "model": "x/y",
  "mcp": {
    "servers": {
        "existing": {
            "type": "remote",
            "url": "https://one.example/mcp",
        },
    },
  },
}
"#;

    fn sample() -> Value {
        json!({"type": "remote", "url": "https://two.example/mcp", "disabled": true})
    }

    #[test]
    fn inserts_into_existing_servers() {
        let out = upsert_server(CONFIG, "second", &sample(), false).unwrap();
        assert!(out.contains("// keep this comment"));
        let parsed: Value = json5::from_str(&out).unwrap();
        assert_eq!(parsed["mcp"]["servers"]["second"]["type"], "remote");
        assert_eq!(
            parsed["mcp"]["servers"]["existing"]["url"],
            "https://one.example/mcp"
        );
    }

    #[test]
    fn removes_a_server_and_preserves_comments() {
        let (out, removed) = remove_server(CONFIG, "existing").unwrap();
        assert!(removed);
        assert!(out.contains("// keep this comment"));
        let parsed: Value = json5::from_str(&out).unwrap();
        assert!(parsed.pointer("/mcp/servers/existing").is_none());

        let (same, removed) = remove_server(CONFIG, "missing").unwrap();
        assert!(!removed);
        assert_eq!(same, CONFIG);
    }

    #[test]
    fn duplicate_needs_force() {
        assert!(upsert_server(CONFIG, "existing", &sample(), false).is_err());
        let out = upsert_server(CONFIG, "existing", &sample(), true).unwrap();
        let parsed: Value = json5::from_str(&out).unwrap();
        assert_eq!(
            parsed["mcp"]["servers"]["existing"]["url"],
            "https://two.example/mcp"
        );
        assert_eq!(parsed["mcp"]["servers"].as_object().unwrap().len(), 1);
    }

    #[test]
    fn adds_servers_when_missing() {
        let text = r#"{
  "mcp": {
    "timeout": { "startup": 1000 }
  }
}"#;
        let out = upsert_server(text, "srv", &sample(), false).unwrap();
        let parsed: Value = json5::from_str(&out).unwrap();
        assert_eq!(
            parsed["mcp"]["servers"]["srv"]["url"],
            "https://two.example/mcp"
        );
        assert_eq!(parsed["mcp"]["timeout"]["startup"], 1000);
    }

    #[test]
    fn adds_mcp_when_missing() {
        let out = upsert_server("{\n  \"model\": \"x/y\"\n}\n", "srv", &sample(), false).unwrap();
        let parsed: Value = json5::from_str(&out).unwrap();
        assert_eq!(
            parsed["mcp"]["servers"]["srv"]["url"],
            "https://two.example/mcp"
        );
        assert_eq!(parsed["model"], "x/y");
    }

    #[test]
    fn inserts_into_empty_root() {
        let out = upsert_server("{}", "srv", &sample(), false).unwrap();
        let parsed: Value = json5::from_str(&out).unwrap();
        assert!(parsed["mcp"]["servers"]["srv"].is_object());
    }

    #[test]
    fn plugin_inserts_into_missing_array() {
        let out = upsert_plugin(
            "{\n  \"model\": \"x/y\"\n}\n",
            "\"/p/ocstudio\"",
            "/p/ocstudio",
            false,
        )
        .unwrap();
        let parsed: Value = json5::from_str(&out).unwrap();
        assert_eq!(parsed["plugins"][0], "/p/ocstudio");
        assert_eq!(parsed["model"], "x/y");
    }

    #[test]
    fn plugin_appends_to_existing_array_preserving_comments() {
        let text = "{\n  // keep\n  \"plugins\": [\n    \"/p/other\",\n  ],\n}\n";
        let out = upsert_plugin(text, "\"/p/ocstudio\"", "/p/ocstudio", false).unwrap();
        assert!(out.contains("// keep"));
        let parsed: Value = json5::from_str(&out).unwrap();
        let arr = parsed["plugins"].as_array().unwrap();
        assert_eq!(arr.len(), 2);
        assert_eq!(arr[0], "/p/other");
        assert_eq!(arr[1], "/p/ocstudio");
    }

    #[test]
    fn plugin_appends_to_single_line_array_without_comma() {
        // Regression: appending to a single-element array that has no trailing
        // comma must insert a comma separator, not `"a" {b}`.
        let text = "{\"plugins\": [\"foreign/pkg\"]}\n";
        let out = upsert_plugin(text, "\"/p/ocstudio\"", "/p/ocstudio", false).unwrap();
        let parsed: Value = json5::from_str(&out).unwrap();
        let arr = parsed["plugins"].as_array().unwrap();
        assert_eq!(arr.len(), 2);
        assert_eq!(arr[0], "foreign/pkg");
        assert_eq!(arr[1], "/p/ocstudio");
    }

    #[test]
    fn plugin_duplicate_needs_force() {
        let text = "{\"plugins\": [{\"package\": \"/p/ocstudio\", \"options\": {}}]}\n";
        assert!(upsert_plugin(text, "\"/p/ocstudio\"", "/p/ocstudio", false).is_err());
        let out = upsert_plugin(text, "\"/p/ocstudio\"", "/p/ocstudio", true).unwrap();
        let parsed: Value = json5::from_str(&out).unwrap();
        assert_eq!(parsed["plugins"].as_array().unwrap().len(), 1);
        assert_eq!(parsed["plugins"][0], "/p/ocstudio");
    }

    #[test]
    fn plugin_object_entry_identity_is_package_field() {
        // An object entry with a matching package field is our entry.
        let text = "{\"plugins\": [{\"package\": \"/p/ocstudio\", \"options\": {\"a\": 1}}]}\n";
        assert!(
            upsert_plugin(text, "{\"package\": \"/p/ocstudio\"}", "/p/ocstudio", false).is_err()
        );
        let (_, removed) = remove_plugin(text, "/p/ocstudio").unwrap();
        assert!(removed);
    }

    #[test]
    fn plugin_remove_is_idempotent_and_scoped() {
        let text = "{\"plugins\": [\"/p/one\", {\"package\": \"/p/ocstudio\"}]}\n";
        let (out, removed) = remove_plugin(text, "/p/ocstudio").unwrap();
        assert!(removed);
        let parsed: Value = json5::from_str(&out).unwrap();
        assert_eq!(parsed["plugins"].as_array().unwrap().len(), 1);
        assert_eq!(parsed["plugins"][0], "/p/one");

        // Removing an absent package removes nothing and reports it.
        let (out2, removed2) = remove_plugin(text, "/p/missing").unwrap();
        assert!(!removed2);
        assert_eq!(out2, text);
    }

    fn sample_provider() -> Value {
        json!({
            "name": "Basalt",
            "package": "@opencode/ai/providers/openai-compatible",
            "settings": { "baseURL": "http://127.0.0.1:8080/v1" },
            "models": { "qwen4": { "name": "qwen4" } }
        })
    }

    #[test]
    fn provider_inserts_when_missing_and_preserves_comments() {
        let out = upsert_provider(CONFIG, "basalt", &sample_provider(), false).unwrap();
        assert!(out.contains("// keep this comment"));
        let parsed: Value = json5::from_str(&out).unwrap();
        assert_eq!(parsed["model"], "x/y");
        assert_eq!(
            parsed["mcp"]["servers"]["existing"]["url"],
            "https://one.example/mcp"
        );
        assert_eq!(
            parsed["providers"]["basalt"]["settings"]["baseURL"],
            "http://127.0.0.1:8080/v1"
        );
        assert_eq!(
            parsed["providers"]["basalt"]["models"]["qwen4"]["name"],
            "qwen4"
        );
    }

    #[test]
    fn provider_inserts_into_existing_map_and_empty_root() {
        let text = r#"{
  // providers comment
  "providers": {
    "other": { "name": "Other" },
  },
}"#;
        let out = upsert_provider(text, "basalt", &sample_provider(), false).unwrap();
        assert!(out.contains("// providers comment"));
        let parsed: Value = json5::from_str(&out).unwrap();
        assert_eq!(parsed["providers"]["other"]["name"], "Other");
        assert_eq!(parsed["providers"]["basalt"]["name"], "Basalt");

        let out = upsert_provider("{}", "basalt", &sample_provider(), false).unwrap();
        let parsed: Value = json5::from_str(&out).unwrap();
        assert_eq!(parsed["providers"]["basalt"]["name"], "Basalt");
    }

    #[test]
    fn provider_duplicate_needs_force_and_replaces_in_place() {
        let text = r#"{
  // keep me
  "providers": {
    "basalt": { "name": "Old" },
    "other": { "name": "Other" },
  },
}
"#;
        assert!(upsert_provider(text, "basalt", &sample_provider(), false).is_err());
        let out = upsert_provider(text, "basalt", &sample_provider(), true).unwrap();
        assert!(out.contains("// keep me"));
        let parsed: Value = json5::from_str(&out).unwrap();
        assert_eq!(parsed["providers"]["basalt"]["name"], "Basalt");
        assert_eq!(parsed["providers"]["other"]["name"], "Other");
        assert_eq!(parsed["providers"].as_object().unwrap().len(), 2);
    }

    #[test]
    fn provider_legacy_duplicate_needs_force_and_moves_to_v2() {
        let text = r#"{
  // keep legacy comment
  "provider": {
    "basalt": { "npm": "@ai-sdk/openai-compatible", "options": { "baseURL": "http://old" } },
    "other": { "npm": "@ai-sdk/openai-compatible" },
  },
  "model": "x/y",
}"#;
        assert!(upsert_provider(text, "basalt", &sample_provider(), false).is_err());
        let out = upsert_provider(text, "basalt", &sample_provider(), true).unwrap();
        assert!(out.contains("// keep legacy comment"));
        let parsed: Value = json5::from_str(&out).unwrap();
        assert!(parsed["provider"].get("basalt").is_none());
        assert_eq!(
            parsed["provider"]["other"]["npm"],
            "@ai-sdk/openai-compatible"
        );
        assert_eq!(
            parsed["providers"]["basalt"]["settings"]["baseURL"],
            "http://127.0.0.1:8080/v1"
        );
        assert_eq!(parsed["model"], "x/y");
    }

    #[test]
    fn provider_rejects_bad_ids_and_non_object_maps() {
        assert!(upsert_provider("{}", "bad id", &sample_provider(), false).is_err());
        assert!(upsert_provider("{}", "bad/id", &sample_provider(), false).is_err());
        assert!(upsert_provider("{}", "ok", &json!("nope"), false).is_err());
        assert!(upsert_provider("{\"providers\": []}", "ok", &sample_provider(), false).is_err());
        assert!(upsert_provider("{\"provider\": []}", "ok", &sample_provider(), false).is_err());
    }

    #[test]
    fn provider_disable_roundtrip_preserves_comments_and_declaration() {
        let text = r#"{
  // keep provider comment
  "model": "x/y",
  "providers": {
    "basalt": { "name": "Basalt" },
  },
}
"#;
        let (disabled, changed) = set_provider_disabled(text, "basalt", true).unwrap();
        assert!(changed);
        assert!(disabled.contains("// keep provider comment"));
        let parsed: Value = json5::from_str(&disabled).unwrap();
        assert_eq!(parsed["disabled_providers"][0], "basalt");
        assert_eq!(parsed["providers"]["basalt"]["name"], "Basalt");

        let (same, again) = set_provider_disabled(&disabled, "basalt", true).unwrap();
        assert!(!again);
        assert_eq!(same, disabled);

        let (enabled, changed) = set_provider_disabled(&disabled, "basalt", false).unwrap();
        assert!(changed);
        assert!(enabled.contains("// keep provider comment"));
        let parsed: Value = json5::from_str(&enabled).unwrap();
        assert!(parsed["disabled_providers"].as_array().unwrap().is_empty());
        assert_eq!(parsed["providers"]["basalt"]["name"], "Basalt");

        let (same, noop) = set_provider_disabled(&enabled, "basalt", false).unwrap();
        assert!(!noop);
        assert_eq!(same, enabled);
        assert!(set_provider_disabled(text, "bad id", true).is_err());
        assert!(set_provider_disabled("{\"disabled_providers\": 1}", "x", true).is_err());
    }

    #[test]
    fn provider_disable_edits_existing_array_and_enabled_allowlist() {
        let text = r#"{
  // keep both comments
  "disabled_providers": ["other"],
  "enabled_providers": ["other", "basalt"],
  "providers": {
    "other": { "name": "Other" },
    "basalt": { "name": "Basalt" },
  },
}
"#;
        let (out, changed) = set_provider_disabled(text, "basalt", true).unwrap();
        assert!(changed);
        assert!(out.contains("// keep both comments"));
        let parsed: Value = json5::from_str(&out).unwrap();
        assert_eq!(parsed["disabled_providers"], json!(["other", "basalt"]));
        assert_eq!(parsed["enabled_providers"], json!(["other", "basalt"]));

        let (out, changed) = set_provider_disabled(&out, "basalt", false).unwrap();
        assert!(changed);
        let parsed: Value = json5::from_str(&out).unwrap();
        assert_eq!(parsed["disabled_providers"], json!(["other"]));
        assert_eq!(parsed["enabled_providers"], json!(["other", "basalt"]));

        // Disabling with an allowlist keeps it untouched; disabled wins natively.
        let (off, changed) = set_provider_disabled(text, "other", true).unwrap();
        assert!(!changed);
        assert_eq!(off, text);

        let text_empty = r#"{
  "enabled_providers": [],
  "providers": { "basalt": { "name": "Basalt" } },
}
"#;
        let (out, changed) = set_provider_disabled(text_empty, "basalt", false).unwrap();
        assert!(changed);
        let parsed: Value = json5::from_str(&out).unwrap();
        assert_eq!(parsed["enabled_providers"], json!(["basalt"]));
    }

    #[test]
    fn provider_remove_cleans_both_maps_and_preserves_comments() {
        let text = r#"{
  // keep comment
  "providers": {
    "basalt": { "name": "V2" },
    "other": { "name": "Other" },
  },
  "provider": {
    "basalt": { "name": "Legacy" },
  },
}"#;
        let (out, removed) = remove_provider(text, "basalt").unwrap();
        assert!(removed);
        assert!(out.contains("// keep comment"));
        let parsed: Value = json5::from_str(&out).unwrap();
        assert!(parsed["providers"].get("basalt").is_none());
        assert_eq!(parsed["providers"]["other"]["name"], "Other");
        assert!(parsed["provider"].get("basalt").is_none());

        let (same, removed) = remove_provider(text, "missing").unwrap();
        assert!(!removed);
        assert_eq!(same, text);
    }
}

use std::collections::HashMap;

/// Parsed filter expression: `$.path op value`
#[derive(Debug, Clone)]
struct ParsedFilter {
    json_path: Vec<String>,
    op: FilterOp,
    value: serde_json::Value,
}

#[derive(Debug, Clone)]
enum FilterOp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Debug)]
struct ActiveFilter {
    filter_expr: String,
    parsed: ParsedFilter,
}

/// Synchronous filter registry that evaluates filter expressions against JSON data.
///
/// When the SM enters a state, filters from the new state's transitions and
/// all entry triggers are registered. When data arrives on a matching source,
/// filters are evaluated synchronously. On state exit, all registrations are cleared.
#[derive(Debug, Default)]
pub struct FilterWatcherManager {
    /// Active filters keyed by source (e.g. "node-id/output_name")
    active_filters: HashMap<String, Vec<ActiveFilter>>,
}

impl FilterWatcherManager {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a filter expression for a given source.
    /// Parses the expression; warns and skips on parse failure.
    pub fn register(&mut self, source: String, filter: String) {
        let parsed = match parse_filter(&filter) {
            Some(p) => p,
            None => {
                tracing::warn!("[sm filter] failed to parse filter expression: {filter}");
                return;
            }
        };
        self.active_filters
            .entry(source)
            .or_default()
            .push(ActiveFilter {
                filter_expr: filter,
                parsed,
            });
    }

    /// Remove all filter registrations.
    pub fn clear_all(&mut self) {
        self.active_filters.clear();
    }

    /// Evaluate registered filters for `source` against `data`.
    ///
    /// Interprets data as UTF-8 JSON and checks each registered filter.
    /// Returns `(source, filter_expr)` pairs for filters that matched.
    pub fn evaluate_data(&self, source: &str, data: &[u8]) -> Vec<(String, String)> {
        let filters = match self.active_filters.get(source) {
            Some(f) => f,
            None => return Vec::new(),
        };

        let json_str = match std::str::from_utf8(data) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };

        let json_val: serde_json::Value = match serde_json::from_str(json_str) {
            Ok(v) => v,
            Err(_) => return Vec::new(),
        };

        let mut matches = Vec::new();
        for af in filters {
            if let Some(field_val) = extract_json_path(&json_val, &af.parsed.json_path) {
                if compare_json(field_val, &af.parsed.op, &af.parsed.value) {
                    matches.push((source.to_string(), af.filter_expr.clone()));
                }
            }
        }
        matches
    }

    /// Check if there are any registered filters.
    pub fn has_filters(&self) -> bool {
        !self.active_filters.is_empty()
    }
}

impl Drop for FilterWatcherManager {
    fn drop(&mut self) {
        self.clear_all();
    }
}

/// Parse a filter expression like `$.field.subfield == "hello"` or `$.value > 100`.
///
/// Format: `$.path op value` where:
/// - path: dot-separated field names (leading `$.` stripped)
/// - op: `==`, `!=`, `<`, `<=`, `>`, `>=`
/// - value: `true`/`false`, number, or `"quoted string"`
fn parse_filter(expr: &str) -> Option<ParsedFilter> {
    let expr = expr.trim();

    // Split into 3 parts: path, operator, value
    // Find operator position
    let (path_str, op, value_str) = split_filter_expr(expr)?;

    // Parse path: strip leading "$." and split on "."
    let path_trimmed = path_str.strip_prefix("$.").unwrap_or(path_str);
    let json_path: Vec<String> = path_trimmed.split('.').map(|s| s.to_string()).collect();
    if json_path.is_empty() || json_path.iter().any(|s| s.is_empty()) {
        return None;
    }

    // Parse value
    let value = parse_value(value_str)?;

    Some(ParsedFilter {
        json_path,
        op,
        value,
    })
}

/// Split expression into (path, operator, value_str).
fn split_filter_expr(expr: &str) -> Option<(&str, FilterOp, &str)> {
    // Try two-char operators first
    for (op_str, op) in &[
        ("==", FilterOp::Eq),
        ("!=", FilterOp::Ne),
        ("<=", FilterOp::Le),
        (">=", FilterOp::Ge),
    ] {
        if let Some(idx) = expr.find(op_str) {
            let path = expr[..idx].trim();
            let val = expr[idx + op_str.len()..].trim();
            if !path.is_empty() && !val.is_empty() {
                return Some((path, op.clone(), val));
            }
        }
    }
    // Single-char operators (must check after two-char to avoid partial match)
    for (op_str, op) in &[("<", FilterOp::Lt), (">", FilterOp::Gt)] {
        if let Some(idx) = expr.find(op_str) {
            // Make sure this isn't part of <= or >=
            let next_char = expr.as_bytes().get(idx + 1);
            if next_char == Some(&b'=') {
                continue;
            }
            let path = expr[..idx].trim();
            let val = expr[idx + op_str.len()..].trim();
            if !path.is_empty() && !val.is_empty() {
                return Some((path, op.clone(), val));
            }
        }
    }
    None
}

/// Parse a value string into a JSON Value.
fn parse_value(s: &str) -> Option<serde_json::Value> {
    if s == "true" {
        return Some(serde_json::Value::Bool(true));
    }
    if s == "false" {
        return Some(serde_json::Value::Bool(false));
    }
    // Quoted string
    if s.starts_with('"') && s.ends_with('"') && s.len() >= 2 {
        return Some(serde_json::Value::String(s[1..s.len() - 1].to_string()));
    }
    // Number (integer or float)
    if let Ok(n) = s.parse::<i64>() {
        return Some(serde_json::json!(n));
    }
    if let Ok(n) = s.parse::<f64>() {
        return Some(serde_json::json!(n));
    }
    None
}

/// A segment in a parsed JSON path.
#[derive(Debug, Clone, PartialEq)]
pub enum PathSegment {
    /// Object field access: `$.field`
    Field(String),
    /// Array index access: `$[0]`
    Index(usize),
}

/// Parse a JSON path expression into segments.
///
/// Supports: `$[0]`, `$.field`, `$.a[1].b`, `$.nested.field[2]`
pub fn parse_json_path(path: &str) -> Vec<PathSegment> {
    let path = path.strip_prefix('$').unwrap_or(path);
    let mut segments = Vec::new();
    let mut remaining = path;

    while !remaining.is_empty() {
        if remaining.starts_with('.') {
            remaining = &remaining[1..];
            // Read field name up to next '.' or '['
            let end = remaining
                .find(|c: char| c == '.' || c == '[')
                .unwrap_or(remaining.len());
            if end > 0 {
                segments.push(PathSegment::Field(remaining[..end].to_string()));
                remaining = &remaining[end..];
            }
        } else if remaining.starts_with('[') {
            // Read index
            if let Some(close) = remaining.find(']') {
                if let Ok(idx) = remaining[1..close].parse::<usize>() {
                    segments.push(PathSegment::Index(idx));
                }
                remaining = &remaining[close + 1..];
            } else {
                break;
            }
        } else {
            // Bare field at start (no leading dot)
            let end = remaining
                .find(|c: char| c == '.' || c == '[')
                .unwrap_or(remaining.len());
            if end > 0 {
                segments.push(PathSegment::Field(remaining[..end].to_string()));
                remaining = &remaining[end..];
            } else {
                break;
            }
        }
    }

    segments
}

/// Extract a value from a JSON tree by following path segments.
pub fn extract_by_path<'a>(
    json: &'a serde_json::Value,
    segments: &[PathSegment],
) -> Option<&'a serde_json::Value> {
    let mut current = json;
    for seg in segments {
        match seg {
            PathSegment::Field(name) => {
                current = current.get(name.as_str())?;
            }
            PathSegment::Index(idx) => {
                current = current.get(*idx)?;
            }
        }
    }
    Some(current)
}

/// Walk a JSON value by path segments (legacy internal helper).
fn extract_json_path<'a>(json: &'a serde_json::Value, path: &[String]) -> Option<&'a serde_json::Value> {
    let mut current = json;
    for segment in path {
        current = current.get(segment.as_str())?;
    }
    Some(current)
}

/// Compare two JSON values with the given operator.
fn compare_json(left: &serde_json::Value, op: &FilterOp, right: &serde_json::Value) -> bool {
    use serde_json::Value;

    match (left, right) {
        (Value::Bool(l), Value::Bool(r)) => match op {
            FilterOp::Eq => l == r,
            FilterOp::Ne => l != r,
            _ => false,
        },
        (Value::String(l), Value::String(r)) => match op {
            FilterOp::Eq => l == r,
            FilterOp::Ne => l != r,
            FilterOp::Lt => l < r,
            FilterOp::Le => l <= r,
            FilterOp::Gt => l > r,
            FilterOp::Ge => l >= r,
        },
        (Value::Number(l), Value::Number(r)) => {
            let lf = l.as_f64();
            let rf = r.as_f64();
            match (lf, rf) {
                (Some(l), Some(r)) => match op {
                    FilterOp::Eq => (l - r).abs() < f64::EPSILON,
                    FilterOp::Ne => (l - r).abs() >= f64::EPSILON,
                    FilterOp::Lt => l < r,
                    FilterOp::Le => l <= r,
                    FilterOp::Gt => l > r,
                    FilterOp::Ge => l >= r,
                },
                _ => false,
            }
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_filter_eq() {
        let parsed = parse_filter("$.field == \"hello\"").unwrap();
        assert_eq!(parsed.json_path, vec!["field"]);
        assert!(matches!(parsed.op, FilterOp::Eq));
        assert_eq!(parsed.value, serde_json::Value::String("hello".into()));
    }

    #[test]
    fn test_parse_filter_comparison() {
        let parsed = parse_filter("$.value > 100").unwrap();
        assert_eq!(parsed.json_path, vec!["value"]);
        assert!(matches!(parsed.op, FilterOp::Gt));
        assert_eq!(parsed.value, serde_json::json!(100));
    }

    #[test]
    fn test_parse_filter_bool() {
        let parsed = parse_filter("$.active == true").unwrap();
        assert_eq!(parsed.json_path, vec!["active"]);
        assert!(matches!(parsed.op, FilterOp::Eq));
        assert_eq!(parsed.value, serde_json::Value::Bool(true));
    }

    #[test]
    fn test_parse_filter_nested() {
        let parsed = parse_filter("$.a.b.c == 1").unwrap();
        assert_eq!(parsed.json_path, vec!["a", "b", "c"]);
        assert!(matches!(parsed.op, FilterOp::Eq));
        assert_eq!(parsed.value, serde_json::json!(1));
    }

    #[test]
    fn test_evaluate_data_match() {
        let mut mgr = FilterWatcherManager::new();
        mgr.register("node/output".into(), "$.status == \"ready\"".into());

        let data = br#"{"status": "ready"}"#;
        let matches = mgr.evaluate_data("node/output", data);
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].0, "node/output");
        assert_eq!(matches[0].1, "$.status == \"ready\"");
    }

    #[test]
    fn test_evaluate_data_no_match() {
        let mut mgr = FilterWatcherManager::new();
        mgr.register("node/output".into(), "$.status == \"ready\"".into());

        let data = br#"{"status": "busy"}"#;
        let matches = mgr.evaluate_data("node/output", data);
        assert_eq!(matches.len(), 0);
    }

    #[test]
    fn test_evaluate_data_not_json() {
        let mut mgr = FilterWatcherManager::new();
        mgr.register("node/output".into(), "$.status == \"ready\"".into());

        let data = b"not json at all";
        let matches = mgr.evaluate_data("node/output", data);
        assert_eq!(matches.len(), 0);
    }

    #[test]
    fn test_register_and_clear() {
        let mut mgr = FilterWatcherManager::new();
        assert!(!mgr.has_filters());

        mgr.register("src1".into(), "$.x == 1".into());
        mgr.register("src2".into(), "$.y == 2".into());
        assert!(mgr.has_filters());

        mgr.clear_all();
        assert!(!mgr.has_filters());
    }

    #[test]
    fn test_parse_json_path_index() {
        let segs = parse_json_path("$[0]");
        assert_eq!(segs, vec![PathSegment::Index(0)]);
    }

    #[test]
    fn test_parse_json_path_field() {
        let segs = parse_json_path("$.field");
        assert_eq!(segs, vec![PathSegment::Field("field".into())]);
    }

    #[test]
    fn test_parse_json_path_nested() {
        let segs = parse_json_path("$.a[1].b");
        assert_eq!(
            segs,
            vec![
                PathSegment::Field("a".into()),
                PathSegment::Index(1),
                PathSegment::Field("b".into()),
            ]
        );
    }

    #[test]
    fn test_extract_by_path_index() {
        let json: serde_json::Value = serde_json::json!([42, 99]);
        let segs = vec![PathSegment::Index(0)];
        assert_eq!(extract_by_path(&json, &segs), Some(&serde_json::json!(42)));
    }

    #[test]
    fn test_extract_by_path_field() {
        let json: serde_json::Value = serde_json::json!({"a": "hello"});
        let segs = vec![PathSegment::Field("a".into())];
        assert_eq!(
            extract_by_path(&json, &segs),
            Some(&serde_json::json!("hello"))
        );
    }

    #[test]
    fn test_extract_by_path_nested() {
        let json: serde_json::Value = serde_json::json!({"data": [10, 20, 30]});
        let segs = vec![PathSegment::Field("data".into()), PathSegment::Index(2)];
        assert_eq!(extract_by_path(&json, &segs), Some(&serde_json::json!(30)));
    }

    #[test]
    fn test_extract_by_path_missing() {
        let json: serde_json::Value = serde_json::json!({"a": 1});
        let segs = vec![PathSegment::Field("b".into())];
        assert_eq!(extract_by_path(&json, &segs), None);
    }
}

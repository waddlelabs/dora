use dora_message::descriptor::{CompareOp, EnvValue, VariableCondition};
use std::collections::BTreeMap;

/// Evaluate a variable condition against the current variable store.
pub fn evaluate_condition(
    condition: &VariableCondition,
    variables: &BTreeMap<String, EnvValue>,
) -> bool {
    let Some(current) = variables.get(&condition.variable) else {
        return false;
    };
    compare(current, &condition.op, &condition.value)
}

/// Compare two `EnvValue`s using the given operator.
///
/// Numeric comparisons coerce both sides to f64.
/// String operations (`contains`, `matches`) coerce both sides to strings.
fn compare(left: &EnvValue, op: &CompareOp, right: &EnvValue) -> bool {
    match op {
        CompareOp::Eq => env_value_eq(left, right),
        CompareOp::Ne => !env_value_eq(left, right),
        CompareOp::Lt => env_value_cmp(left, right).map_or(false, |o| o.is_lt()),
        CompareOp::Le => env_value_cmp(left, right).map_or(false, |o| o.is_le()),
        CompareOp::Gt => env_value_cmp(left, right).map_or(false, |o| o.is_gt()),
        CompareOp::Ge => env_value_cmp(left, right).map_or(false, |o| o.is_ge()),
        CompareOp::Contains => {
            let left_str = left.to_string();
            let right_str = right.to_string();
            left_str.contains(&right_str)
        }
        CompareOp::Matches => {
            let left_str = left.to_string();
            let pattern = right.to_string();
            regex::Regex::new(&pattern)
                .map(|re| re.is_match(&left_str))
                .unwrap_or(false)
        }
    }
}

fn env_value_eq(left: &EnvValue, right: &EnvValue) -> bool {
    match (left, right) {
        (EnvValue::Bool(a), EnvValue::Bool(b)) => a == b,
        (EnvValue::String(a), EnvValue::String(b)) => a == b,
        _ => {
            // Try numeric comparison
            if let (Some(a), Some(b)) = (to_f64(left), to_f64(right)) {
                (a - b).abs() < f64::EPSILON
            } else {
                left.to_string() == right.to_string()
            }
        }
    }
}

fn env_value_cmp(left: &EnvValue, right: &EnvValue) -> Option<std::cmp::Ordering> {
    if let (Some(a), Some(b)) = (to_f64(left), to_f64(right)) {
        a.partial_cmp(&b)
    } else {
        let a = left.to_string();
        let b = right.to_string();
        Some(a.cmp(&b))
    }
}

fn to_f64(val: &EnvValue) -> Option<f64> {
    match val {
        EnvValue::Integer(i) => Some(*i as f64),
        EnvValue::Float(f) => Some(*f),
        EnvValue::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        EnvValue::String(s) => s.parse::<f64>().ok(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(pairs: &[(&str, EnvValue)]) -> BTreeMap<String, EnvValue> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect()
    }

    #[test]
    fn test_eq_integers() {
        let store = vars(&[("count", EnvValue::Integer(3))]);
        let cond = VariableCondition {
            variable: "count".into(),
            op: CompareOp::Eq,
            value: EnvValue::Integer(3),
        };
        assert!(evaluate_condition(&cond, &store));
    }

    #[test]
    fn test_lt_comparison() {
        let store = vars(&[("retry_count", EnvValue::Integer(1))]);
        let cond = VariableCondition {
            variable: "retry_count".into(),
            op: CompareOp::Lt,
            value: EnvValue::Integer(3),
        };
        assert!(evaluate_condition(&cond, &store));
    }

    #[test]
    fn test_ge_comparison() {
        let store = vars(&[("retry_count", EnvValue::Integer(3))]);
        let cond = VariableCondition {
            variable: "retry_count".into(),
            op: CompareOp::Ge,
            value: EnvValue::Integer(3),
        };
        assert!(evaluate_condition(&cond, &store));
    }

    #[test]
    fn test_contains() {
        let store = vars(&[("msg", EnvValue::String("hello world".into()))]);
        let cond = VariableCondition {
            variable: "msg".into(),
            op: CompareOp::Contains,
            value: EnvValue::String("world".into()),
        };
        assert!(evaluate_condition(&cond, &store));
    }

    #[test]
    fn test_matches() {
        let store = vars(&[("msg", EnvValue::String("error_42".into()))]);
        let cond = VariableCondition {
            variable: "msg".into(),
            op: CompareOp::Matches,
            value: EnvValue::String("error_\\d+".into()),
        };
        assert!(evaluate_condition(&cond, &store));
    }

    #[test]
    fn test_missing_variable() {
        let store = BTreeMap::new();
        let cond = VariableCondition {
            variable: "missing".into(),
            op: CompareOp::Eq,
            value: EnvValue::Integer(0),
        };
        assert!(!evaluate_condition(&cond, &store));
    }

    #[test]
    fn test_bool_equality() {
        let store = vars(&[("flag", EnvValue::Bool(true))]);
        let cond = VariableCondition {
            variable: "flag".into(),
            op: CompareOp::Eq,
            value: EnvValue::Bool(true),
        };
        assert!(evaluate_condition(&cond, &store));
    }

    #[test]
    fn test_ne() {
        let store = vars(&[("status", EnvValue::String("ok".into()))]);
        let cond = VariableCondition {
            variable: "status".into(),
            op: CompareOp::Ne,
            value: EnvValue::String("error".into()),
        };
        assert!(evaluate_condition(&cond, &store));
    }
}

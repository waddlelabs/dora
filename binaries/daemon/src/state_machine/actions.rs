use super::filter::{PathSegment, extract_by_path, parse_json_path};
use dora_message::descriptor::{EnvValue, SmAction};
use std::collections::BTreeMap;
use tracing::{info, warn};

/// Event context passed to actions that need access to the triggering event's data.
pub struct EventContext<'a> {
    pub data: &'a [u8],
    pub metadata: &'a dora_message::metadata::Metadata,
}

/// Result of executing actions that need daemon-level handling.
#[derive(Debug, Default)]
pub struct ActionEffects {
    /// Events to emit into the dataflow routing
    pub events_to_emit: Vec<EmitEventEffect>,
    /// Inputs captured for replay to newly spawned nodes
    pub inputs_to_capture: Vec<CapturedInput>,
}

/// An event that needs to be published into the dataflow.
#[derive(Debug)]
pub struct EmitEventEffect {
    pub topic: String,
    pub payload: Option<serde_json::Value>,
}

/// A captured input to be replayed to nodes in the next state.
#[derive(Debug, Clone)]
pub struct CapturedInput {
    pub input_id: String,
    pub data: Vec<u8>,
    pub metadata: dora_message::metadata::Metadata,
}

/// Execute a list of actions, updating variables in place and collecting effects.
pub fn execute_actions(
    actions: &[SmAction],
    variables: &mut BTreeMap<String, EnvValue>,
    machine_id: &str,
    event_ctx: Option<EventContext<'_>>,
) -> ActionEffects {
    let mut effects = ActionEffects::default();

    for action in actions {
        match action {
            SmAction::SetVariable(sv) => {
                variables.insert(sv.set_variable.name.clone(), sv.set_variable.value.clone());
            }
            SmAction::EmitEvent(ee) => {
                info!("[sm:{machine_id}] emit_event: {}", ee.emit_event.topic);
                effects.events_to_emit.push(EmitEventEffect {
                    topic: ee.emit_event.topic.clone(),
                    payload: ee.emit_event.payload.clone(),
                });
            }
            SmAction::Log(la) => {
                info!("[sm:{machine_id}] {}", la.log);
            }
            SmAction::CaptureVariable(cv) => {
                if let Some(ref ctx) = event_ctx {
                    if let Some(value) =
                        extract_value_from_event(ctx, &cv.capture_variable.from, machine_id)
                    {
                        variables.insert(cv.capture_variable.name.clone(), value);
                    }
                } else {
                    warn!(
                        "[sm:{machine_id}] capture_variable `{}`: no event data available",
                        cv.capture_variable.name
                    );
                }
            }
            SmAction::CaptureInput(ci) => {
                if let Some(ref ctx) = event_ctx {
                    effects.inputs_to_capture.push(CapturedInput {
                        input_id: ci.capture_input.input_id.clone(),
                        data: ctx.data.to_vec(),
                        metadata: ctx.metadata.clone(),
                    });
                } else {
                    warn!(
                        "[sm:{machine_id}] capture_input `{}`: no event data available",
                        ci.capture_input.input_id
                    );
                }
            }
        }
    }

    effects
}

/// Extract a scalar value from event data using a JSON path.
///
/// Tries JSON first; falls back to Arrow deserialization.
fn extract_value_from_event(
    ctx: &EventContext<'_>,
    path: &str,
    machine_id: &str,
) -> Option<EnvValue> {
    let segments = parse_json_path(path);

    // Try JSON first
    if let Ok(json_str) = std::str::from_utf8(ctx.data) {
        if let Ok(json_val) = serde_json::from_str::<serde_json::Value>(json_str) {
            if let Some(extracted) = extract_by_path(&json_val, &segments) {
                return json_value_to_env_value(extracted);
            }
        }
    }

    // Fall back to Arrow
    if let Some(value) = try_arrow_extraction(ctx, &segments, machine_id) {
        return Some(value);
    }

    warn!(
        "[sm:{machine_id}] capture_variable: could not extract `{path}` from event data"
    );
    None
}

/// Try to extract a value from Arrow-encoded event data.
fn try_arrow_extraction(
    ctx: &EventContext<'_>,
    segments: &[PathSegment],
    machine_id: &str,
) -> Option<EnvValue> {
    use dora_node_api::arrow::array::Array;
    use dora_node_api::arrow::buffer::Buffer;
    use dora_node_api::arrow_utils::buffer_into_arrow_array;

    // We only support simple index extraction from Arrow arrays
    let index = match segments.first() {
        Some(PathSegment::Index(idx)) if segments.len() == 1 => *idx,
        _ => return None,
    };

    let buffer = Buffer::from(ctx.data);
    let array_data = match buffer_into_arrow_array(&buffer, &ctx.metadata.type_info) {
        Ok(d) => d,
        Err(e) => {
            warn!("[sm:{machine_id}] capture_variable: Arrow parse failed: {e}");
            return None;
        }
    };

    let array = dora_node_api::arrow::array::make_array(array_data);
    if index >= array.len() {
        warn!(
            "[sm:{machine_id}] capture_variable: index {index} out of range (len {})",
            array.len()
        );
        return None;
    }

    arrow_scalar_to_env_value(&*array, index)
}

/// Convert an Arrow array element to an EnvValue.
fn arrow_scalar_to_env_value(
    array: &dyn dora_node_api::arrow::array::Array,
    index: usize,
) -> Option<EnvValue> {
    use dora_node_api::arrow::array::*;
    use dora_node_api::arrow::datatypes::DataType;

    match array.data_type() {
        DataType::Int8 => {
            let arr = array.as_any().downcast_ref::<Int8Array>()?;
            Some(EnvValue::Integer(arr.value(index) as i64))
        }
        DataType::Int16 => {
            let arr = array.as_any().downcast_ref::<Int16Array>()?;
            Some(EnvValue::Integer(arr.value(index) as i64))
        }
        DataType::Int32 => {
            let arr = array.as_any().downcast_ref::<Int32Array>()?;
            Some(EnvValue::Integer(arr.value(index) as i64))
        }
        DataType::Int64 => {
            let arr = array.as_any().downcast_ref::<Int64Array>()?;
            Some(EnvValue::Integer(arr.value(index)))
        }
        DataType::UInt8 => {
            let arr = array.as_any().downcast_ref::<UInt8Array>()?;
            Some(EnvValue::Integer(arr.value(index) as i64))
        }
        DataType::UInt16 => {
            let arr = array.as_any().downcast_ref::<UInt16Array>()?;
            Some(EnvValue::Integer(arr.value(index) as i64))
        }
        DataType::UInt32 => {
            let arr = array.as_any().downcast_ref::<UInt32Array>()?;
            Some(EnvValue::Integer(arr.value(index) as i64))
        }
        DataType::UInt64 => {
            let arr = array.as_any().downcast_ref::<UInt64Array>()?;
            Some(EnvValue::Integer(arr.value(index) as i64))
        }
        DataType::Float32 => {
            let arr = array.as_any().downcast_ref::<Float32Array>()?;
            Some(EnvValue::Float(arr.value(index) as f64))
        }
        DataType::Float64 => {
            let arr = array.as_any().downcast_ref::<Float64Array>()?;
            Some(EnvValue::Float(arr.value(index)))
        }
        DataType::Boolean => {
            let arr = array.as_any().downcast_ref::<BooleanArray>()?;
            Some(EnvValue::Bool(arr.value(index)))
        }
        DataType::Utf8 => {
            let arr = array.as_any().downcast_ref::<StringArray>()?;
            Some(EnvValue::String(arr.value(index).to_string()))
        }
        DataType::LargeUtf8 => {
            let arr = array.as_any().downcast_ref::<LargeStringArray>()?;
            Some(EnvValue::String(arr.value(index).to_string()))
        }
        _ => None,
    }
}

/// Convert a JSON value to an EnvValue.
fn json_value_to_env_value(val: &serde_json::Value) -> Option<EnvValue> {
    match val {
        serde_json::Value::Bool(b) => Some(EnvValue::Bool(*b)),
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Some(EnvValue::Integer(i))
            } else if let Some(f) = n.as_f64() {
                Some(EnvValue::Float(f))
            } else {
                None
            }
        }
        serde_json::Value::String(s) => Some(EnvValue::String(s.clone())),
        _ => None, // arrays/objects/null not supported as EnvValue
    }
}

/// Reset specified variables to their initial values.
pub fn reset_variables(
    var_names: &[String],
    variables: &mut BTreeMap<String, EnvValue>,
    initial_variables: &BTreeMap<String, EnvValue>,
) {
    for name in var_names {
        if let Some(initial) = initial_variables.get(name) {
            variables.insert(name.clone(), initial.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use dora_message::descriptor::*;

    #[test]
    fn test_set_variable() {
        let mut vars = BTreeMap::new();
        vars.insert("count".into(), EnvValue::Integer(0));

        let actions = vec![SmAction::SetVariable(SetVariableAction {
            set_variable: SetVariablePayload {
                name: "count".into(),
                value: EnvValue::Integer(1),
            },
        })];

        let effects = execute_actions(&actions, &mut vars, "test", None);
        assert_eq!(vars["count"], EnvValue::Integer(1));
        assert!(effects.events_to_emit.is_empty());
    }

    #[test]
    fn test_emit_event() {
        let mut vars = BTreeMap::new();
        let actions = vec![SmAction::EmitEvent(EmitEventAction {
            emit_event: EmitEventPayload {
                topic: "system/alert".into(),
                payload: None,
            },
        })];

        let effects = execute_actions(&actions, &mut vars, "test", None);
        assert_eq!(effects.events_to_emit.len(), 1);
        assert_eq!(effects.events_to_emit[0].topic, "system/alert");
    }

    #[test]
    fn test_reset_variables() {
        let initial: BTreeMap<String, EnvValue> = [
            ("count".into(), EnvValue::Integer(0)),
            ("flag".into(), EnvValue::Bool(false)),
        ]
        .into();

        let mut vars = initial.clone();
        vars.insert("count".into(), EnvValue::Integer(5));
        vars.insert("flag".into(), EnvValue::Bool(true));

        reset_variables(&["count".into()], &mut vars, &initial);
        assert_eq!(vars["count"], EnvValue::Integer(0));
        assert_eq!(vars["flag"], EnvValue::Bool(true)); // not reset
    }

    #[test]
    fn test_capture_variable_json_array_index() {
        let mut vars: BTreeMap<String, EnvValue> = BTreeMap::new();
        vars.insert("val".into(), EnvValue::Integer(0));

        let actions = vec![SmAction::CaptureVariable(CaptureVariableAction {
            capture_variable: CaptureVariablePayload {
                name: "val".into(),
                from: "$[0]".into(),
            },
        })];

        let data = b"[42]";
        let metadata = make_test_metadata();
        let ctx = EventContext {
            data: data.as_slice(),
            metadata: &metadata,
        };

        let effects = execute_actions(&actions, &mut vars, "test", Some(ctx));
        assert_eq!(vars["val"], EnvValue::Integer(42));
        assert!(effects.inputs_to_capture.is_empty());
    }

    #[test]
    fn test_capture_variable_json_field() {
        let mut vars: BTreeMap<String, EnvValue> = BTreeMap::new();
        vars.insert("name".into(), EnvValue::String("".into()));

        let actions = vec![SmAction::CaptureVariable(CaptureVariableAction {
            capture_variable: CaptureVariablePayload {
                name: "name".into(),
                from: "$.a".into(),
            },
        })];

        let data = br#"{"a":"hello"}"#;
        let metadata = make_test_metadata();
        let ctx = EventContext {
            data: data.as_slice(),
            metadata: &metadata,
        };

        execute_actions(&actions, &mut vars, "test", Some(ctx));
        assert_eq!(vars["name"], EnvValue::String("hello".into()));
    }

    #[test]
    fn test_capture_variable_no_event_data() {
        let mut vars: BTreeMap<String, EnvValue> = BTreeMap::new();
        vars.insert("val".into(), EnvValue::Integer(99));

        let actions = vec![SmAction::CaptureVariable(CaptureVariableAction {
            capture_variable: CaptureVariablePayload {
                name: "val".into(),
                from: "$[0]".into(),
            },
        })];

        execute_actions(&actions, &mut vars, "test", None);
        // Variable unchanged
        assert_eq!(vars["val"], EnvValue::Integer(99));
    }

    #[test]
    fn test_capture_input_stashes_data() {
        let mut vars: BTreeMap<String, EnvValue> = BTreeMap::new();

        let actions = vec![SmAction::CaptureInput(CaptureInputAction {
            capture_input: CaptureInputPayload {
                input_id: "camera_index".into(),
            },
        })];

        let data = b"[2]";
        let metadata = make_test_metadata();
        let ctx = EventContext {
            data: data.as_slice(),
            metadata: &metadata,
        };

        let effects = execute_actions(&actions, &mut vars, "test", Some(ctx));
        assert_eq!(effects.inputs_to_capture.len(), 1);
        assert_eq!(effects.inputs_to_capture[0].input_id, "camera_index");
        assert_eq!(effects.inputs_to_capture[0].data, b"[2]");
    }

    #[test]
    fn test_capture_input_no_event_data() {
        let mut vars: BTreeMap<String, EnvValue> = BTreeMap::new();

        let actions = vec![SmAction::CaptureInput(CaptureInputAction {
            capture_input: CaptureInputPayload {
                input_id: "camera_index".into(),
            },
        })];

        let effects = execute_actions(&actions, &mut vars, "test", None);
        assert!(effects.inputs_to_capture.is_empty());
    }

    #[test]
    fn test_json_value_to_env_value() {
        assert_eq!(
            json_value_to_env_value(&serde_json::json!(true)),
            Some(EnvValue::Bool(true))
        );
        assert_eq!(
            json_value_to_env_value(&serde_json::json!(42)),
            Some(EnvValue::Integer(42))
        );
        assert_eq!(
            json_value_to_env_value(&serde_json::json!(3.14)),
            Some(EnvValue::Float(3.14))
        );
        assert_eq!(
            json_value_to_env_value(&serde_json::json!("hello")),
            Some(EnvValue::String("hello".into()))
        );
        assert_eq!(json_value_to_env_value(&serde_json::json!(null)), None);
        assert_eq!(
            json_value_to_env_value(&serde_json::json!({"a": 1})),
            None
        );
    }

    fn make_test_metadata() -> dora_message::metadata::Metadata {
        use dora_message::metadata::{ArrowTypeInfo, Metadata};
        use dora_node_api::arrow::datatypes::DataType;
        let type_info = ArrowTypeInfo {
            data_type: DataType::Null,
            len: 0,
            null_count: 0,
            validity: None,
            offset: 0,
            buffer_offsets: vec![],
            child_data: vec![],
        };
        Metadata::new(dora_message::uhlc::HLC::default().new_timestamp(), type_info)
    }
}

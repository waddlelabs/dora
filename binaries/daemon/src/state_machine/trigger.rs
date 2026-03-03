use dora_message::descriptor::{EnvValue, TriggerExpr};
use dora_message::id::NodeId;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::Instant;

/// Events that can satisfy trigger conditions.
#[derive(Debug, Clone)]
pub enum TriggerEvent {
    /// A node produced output on a specific topic
    NodeOutput { source: NodeId, output: String },
    /// A filter-watcher task confirmed a filter match
    FilterMatched { source: String, filter: String },
    /// A node exited (completed)
    NodeCompleted(NodeId),
    /// Periodic timer tick (for evaluating time-based triggers)
    TimerTick,
    /// A variable changed (for evaluating variable triggers)
    VariableChanged,
}

/// Unique key identifying a sub-trigger within an `all` combinator,
/// used to track partial satisfaction.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TriggerKey {
    Timer(u64),
    Event(String),
    FilterEvent(String, String),
    Variable(String),
    Completion(String),
    Nested(usize),
}

/// Tracks partial satisfaction state for `all` combinators.
/// Reset on state entry.
#[derive(Debug, Clone, Default)]
pub struct TriggerEvaluatorState {
    /// For each `all` trigger (identified by its index in the transition list),
    /// track which sub-triggers have been satisfied.
    pub all_satisfied: HashMap<Vec<usize>, HashMap<TriggerKey, bool>>,
}

impl TriggerEvaluatorState {
    pub fn reset(&mut self) {
        self.all_satisfied.clear();
    }
}

/// Evaluate whether a trigger expression fires given the current event.
///
/// `path` tracks the nesting position for `all` combinator state tracking.
pub fn evaluate_trigger(
    expr: &TriggerExpr,
    event: &TriggerEvent,
    state: &mut TriggerEvaluatorState,
    variables: &BTreeMap<String, EnvValue>,
    completed_nodes: &BTreeSet<NodeId>,
    state_entered_at: Instant,
    path: Vec<usize>,
) -> bool {
    match expr {
        TriggerExpr::Timer(tt) => {
            let elapsed = state_entered_at.elapsed();
            elapsed >= tt.timer.to_std_duration()
        }
        TriggerExpr::Event(et) => {
            let ec = &et.event;
            match event {
                TriggerEvent::NodeOutput { source, output } => {
                    if ec.filter.is_some() {
                        // Events with filters are handled by FilterMatched signals
                        false
                    } else {
                        // Match "node-id/output_name" or "node-id"
                        // Operator outputs have an "op_name/" prefix (e.g. "op/person_found"),
                        // so also try matching with the prefix stripped.
                        let source_str = format!("{}/{}", source, output);
                        if ec.source == source_str || ec.source == source.as_ref() {
                            return true;
                        }
                        // Strip operator prefix: "op/person_found" -> "person_found"
                        if let Some(bare_output) = output.split_once('/').map(|(_, rest)| rest) {
                            let bare_source_str = format!("{}/{}", source, bare_output);
                            ec.source == bare_source_str
                        } else {
                            false
                        }
                    }
                }
                TriggerEvent::FilterMatched {
                    source: matched_source,
                    filter: matched_filter,
                } => {
                    ec.source == *matched_source
                        && ec.filter.as_deref() == Some(matched_filter.as_str())
                }
                _ => false,
            }
        }
        TriggerExpr::Variable(vt) => super::variables::evaluate_condition(&vt.variable, variables),
        TriggerExpr::Completion(ct) => {
            let node_name = &ct.completion;
            match event {
                TriggerEvent::NodeCompleted(completed_id) => {
                    completed_id.as_ref() == node_name.as_str()
                }
                _ => {
                    // Also check the accumulated set
                    completed_nodes.contains(&NodeId::from(node_name.clone()))
                }
            }
        }
        TriggerExpr::All(at) => {
            let children = &at.all;
            // Collect which children need evaluation first (to avoid borrow conflict)
            let already_satisfied: Vec<bool> = {
                let satisfied = state.all_satisfied.entry(path.clone()).or_default();
                children
                    .iter()
                    .enumerate()
                    .map(|(i, child)| {
                        let key = trigger_key(child, i);
                        satisfied.get(&key).copied().unwrap_or(false)
                    })
                    .collect()
            };

            // Evaluate unsatisfied children
            for (i, child) in children.iter().enumerate() {
                if already_satisfied[i] {
                    continue;
                }
                let mut child_path = path.clone();
                child_path.push(i);

                if evaluate_trigger(
                    child,
                    event,
                    state,
                    variables,
                    completed_nodes,
                    state_entered_at,
                    child_path,
                ) {
                    let key = trigger_key(child, i);
                    let satisfied = state.all_satisfied.entry(path.clone()).or_default();
                    satisfied.insert(key, true);
                }
            }

            // Check if all children are now satisfied
            let satisfied = state.all_satisfied.entry(path).or_default();
            children.iter().enumerate().all(|(i, child)| {
                let key = trigger_key(child, i);
                satisfied.get(&key).copied().unwrap_or(false)
            })
        }
        TriggerExpr::Any(at) => {
            let children = &at.any;
            children.iter().enumerate().any(|(i, child)| {
                let mut child_path = path.clone();
                child_path.push(i);
                evaluate_trigger(
                    child,
                    event,
                    state,
                    variables,
                    completed_nodes,
                    state_entered_at,
                    child_path,
                )
            })
        }
    }
}

fn trigger_key(expr: &TriggerExpr, index: usize) -> TriggerKey {
    match expr {
        TriggerExpr::Timer(tt) => TriggerKey::Timer(tt.timer.to_std_duration().as_millis() as u64),
        TriggerExpr::Event(et) => {
            if let Some(filter) = &et.event.filter {
                TriggerKey::FilterEvent(et.event.source.clone(), filter.clone())
            } else {
                TriggerKey::Event(et.event.source.clone())
            }
        }
        TriggerExpr::Variable(vt) => TriggerKey::Variable(vt.variable.variable.clone()),
        TriggerExpr::Completion(ct) => TriggerKey::Completion(ct.completion.clone()),
        TriggerExpr::All(_) | TriggerExpr::Any(_) => TriggerKey::Nested(index),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dora_message::descriptor::*;

    fn make_state() -> TriggerEvaluatorState {
        TriggerEvaluatorState::default()
    }

    #[test]
    fn test_simple_event_trigger() {
        let expr = TriggerExpr::Event(EventTrigger {
            event: EventCondition {
                source: "robot-arm/task_complete".into(),
                filter: None,
            },
        });
        let event = TriggerEvent::NodeOutput {
            source: NodeId::from("robot-arm".to_string()),
            output: "task_complete".into(),
        };
        let mut state = make_state();
        let vars = BTreeMap::new();
        let completed = BTreeSet::new();
        let now = Instant::now();

        assert!(evaluate_trigger(
            &expr,
            &event,
            &mut state,
            &vars,
            &completed,
            now,
            vec![]
        ));
    }

    #[test]
    fn test_completion_trigger() {
        let expr = TriggerExpr::Completion(CompletionTrigger {
            completion: "robot-arm".into(),
        });
        let event = TriggerEvent::NodeCompleted(NodeId::from("robot-arm".to_string()));
        let mut state = make_state();
        let vars = BTreeMap::new();
        let completed = BTreeSet::new();
        let now = Instant::now();

        assert!(evaluate_trigger(
            &expr,
            &event,
            &mut state,
            &vars,
            &completed,
            now,
            vec![]
        ));
    }

    #[test]
    fn test_all_trigger_partial() {
        let expr = TriggerExpr::All(AllTrigger {
            all: vec![
                TriggerExpr::Completion(CompletionTrigger {
                    completion: "robot-arm".into(),
                }),
                TriggerExpr::Completion(CompletionTrigger {
                    completion: "gripper".into(),
                }),
            ],
        });
        let mut state = make_state();
        let vars = BTreeMap::new();
        let completed = BTreeSet::new();
        let now = Instant::now();

        // First event: only robot-arm completes
        let event1 = TriggerEvent::NodeCompleted(NodeId::from("robot-arm".to_string()));
        assert!(!evaluate_trigger(
            &expr,
            &event1,
            &mut state,
            &vars,
            &completed,
            now,
            vec![]
        ));

        // Second event: gripper completes
        let event2 = TriggerEvent::NodeCompleted(NodeId::from("gripper".to_string()));
        assert!(evaluate_trigger(
            &expr,
            &event2,
            &mut state,
            &vars,
            &completed,
            now,
            vec![]
        ));
    }

    #[test]
    fn test_any_trigger() {
        let expr = TriggerExpr::Any(AnyTrigger {
            any: vec![
                TriggerExpr::Completion(CompletionTrigger {
                    completion: "robot-arm".into(),
                }),
                TriggerExpr::Completion(CompletionTrigger {
                    completion: "gripper".into(),
                }),
            ],
        });
        let mut state = make_state();
        let vars = BTreeMap::new();
        let completed = BTreeSet::new();
        let now = Instant::now();

        let event = TriggerEvent::NodeCompleted(NodeId::from("gripper".to_string()));
        assert!(evaluate_trigger(
            &expr,
            &event,
            &mut state,
            &vars,
            &completed,
            now,
            vec![]
        ));
    }

    #[test]
    fn test_filter_matched_trigger() {
        let expr = TriggerExpr::Event(EventTrigger {
            event: EventCondition {
                source: "vision-detector/detection_status".into(),
                filter: Some("$.arm_at_target == true".into()),
            },
        });
        let event = TriggerEvent::FilterMatched {
            source: "vision-detector/detection_status".into(),
            filter: "$.arm_at_target == true".into(),
        };
        let mut state = make_state();
        let vars = BTreeMap::new();
        let completed = BTreeSet::new();
        let now = Instant::now();

        assert!(evaluate_trigger(
            &expr,
            &event,
            &mut state,
            &vars,
            &completed,
            now,
            vec![]
        ));
    }

    #[test]
    fn test_timer_trigger() {
        let expr = TriggerExpr::Timer(TimerTrigger {
            timer: SmDuration {
                value: 0.001,
                unit: TimeUnit::Seconds,
            },
        });
        let mut state = make_state();
        let vars = BTreeMap::new();
        let completed = BTreeSet::new();
        // State entered 10ms ago — should exceed 1ms timer
        let entered_at = Instant::now() - std::time::Duration::from_millis(10);

        assert!(evaluate_trigger(
            &expr,
            &TriggerEvent::TimerTick,
            &mut state,
            &vars,
            &completed,
            entered_at,
            vec![]
        ));
    }
}

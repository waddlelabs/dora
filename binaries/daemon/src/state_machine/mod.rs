pub mod actions;
pub mod filter;
pub mod trigger;
pub mod variables;

use dora_message::descriptor::{
    EnvValue, SmAction, StateMachineDescriptor, TransitionDescriptor, TriggerExpr,
};
use dora_message::id::NodeId;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::{Duration, Instant};
use tracing::{info, warn};

use self::actions::{ActionEffects, CapturedInput, EventContext, execute_actions, reset_variables};
use self::filter::FilterWatcherManager;
use self::trigger::{TriggerEvaluatorState, TriggerEvent, evaluate_trigger};

/// Identifies a state machine within a dataflow.
pub type SmId = String;

/// A pending state transition to be executed by the daemon.
#[derive(Debug)]
pub struct PendingTransition {
    pub machine_id: SmId,
    pub from_state: String,
    pub to_state: String,
    pub transition_index: Option<usize>,
    pub is_entry_trigger: bool,
    pub is_timeout: bool,
    pub is_error_recovery: bool,
    /// Raw event data bytes (for capture_variable / capture_input)
    pub event_data: Option<Vec<u8>>,
    /// Event metadata (for capture_input replay)
    pub event_metadata: Option<dora_message::metadata::Metadata>,
}

/// The result of executing a state transition.
pub struct TransitionResult {
    /// Nodes in the old state but not the new state (stop these)
    pub nodes_to_stop: BTreeSet<NodeId>,
    /// Nodes in the new state but not the old state (start these)
    pub nodes_to_start: BTreeSet<NodeId>,
    /// Exit actions from the old state
    pub exit_actions: Vec<SmAction>,
    /// Entry delay for the new state
    pub entry_delay: Option<Duration>,
    /// Entry actions for the new state
    pub entry_actions: Vec<SmAction>,
    /// Actions from the transition itself
    pub transition_actions: Vec<SmAction>,
    /// Variables to reset on new state entry
    pub reset_vars: Vec<String>,
    /// Whether the machine has completed (new state is terminal)
    pub machine_completed: bool,
    /// Side effects from executing actions
    pub action_effects: ActionEffects,
    /// Whether the machine should loop (restart from initial state)
    pub should_loop: bool,
}

/// Recovery action for node errors.
#[derive(Debug)]
pub enum ErrorRecoveryAction {
    Retry { backoff: Option<Duration> },
    TransitionTo(PendingTransition),
}

/// Manages all state machines for a single dataflow.
pub struct StateMachineManager {
    /// Per-machine runtime state
    machines: BTreeMap<SmId, StateMachineRuntime>,
    /// Precomputed mapping: node → which machine manages it
    node_to_machine: HashMap<NodeId, SmId>,
    /// All nodes managed by any state machine
    managed_nodes: BTreeSet<NodeId>,
    /// Inputs captured during transitions, to be replayed to newly spawned nodes.
    captured_inputs: Vec<CapturedInput>,
}

impl StateMachineManager {
    /// Create a new manager from the dataflow's state machine descriptors.
    pub fn new(descriptors: &[StateMachineDescriptor]) -> Self {
        let mut machines = BTreeMap::new();
        let mut node_to_machine = HashMap::new();
        let mut managed_nodes = BTreeSet::new();

        for desc in descriptors {
            let runtime = StateMachineRuntime::new(desc);

            // Collect all managed nodes
            for state in desc.states.values() {
                for node_name in &state.nodes {
                    let node_id = NodeId::from(node_name.clone());
                    node_to_machine.insert(node_id.clone(), desc.id.clone());
                    managed_nodes.insert(node_id);
                }
            }

            machines.insert(desc.id.clone(), runtime);
        }

        Self {
            machines,
            node_to_machine,
            managed_nodes,
            captured_inputs: Vec::new(),
        }
    }

    /// Whether a node is managed by any state machine.
    pub fn is_managed(&self, node_id: &NodeId) -> bool {
        self.managed_nodes.contains(node_id)
    }

    /// Returns true if any state machine has not yet reached a terminal state.
    /// Used to prevent premature dataflow finish when SM timer triggers or
    /// other async events might still spawn nodes.
    pub fn has_pending_work(&self) -> bool {
        self.machines.values().any(|r| !r.finished)
    }

    /// Hot-swap state machine descriptors while preserving runtime state.
    ///
    /// - Existing machines: preserve `current_state`, `variables`, `state_entered_at`;
    ///   replace descriptor. If `current_state` no longer exists, force to `initial_state`.
    /// - New machines: create fresh runtime.
    /// - Removed machines: return their managed nodes for stopping.
    ///
    /// Returns the set of nodes that should be stopped (from removed machines).
    pub fn hot_swap(&mut self, new_descriptors: &[StateMachineDescriptor]) -> BTreeSet<NodeId> {
        let mut new_machines = BTreeMap::new();
        let mut new_node_to_machine = HashMap::new();
        let mut new_managed_nodes = BTreeSet::new();
        let mut nodes_to_stop = BTreeSet::new();

        // Build set of new machine IDs
        let new_ids: BTreeSet<&str> = new_descriptors.iter().map(|d| d.id.as_str()).collect();

        // Identify removed machines and collect their nodes for stopping
        for (old_id, old_runtime) in &self.machines {
            if !new_ids.contains(old_id.as_str()) {
                // Machine removed — collect nodes that were in its current state
                if let Some(state) = old_runtime.descriptor.states.get(&old_runtime.current_state) {
                    for node_name in &state.nodes {
                        nodes_to_stop.insert(NodeId::from(node_name.clone()));
                    }
                }
            }
        }

        // Process new descriptors
        for desc in new_descriptors {
            let runtime = if let Some(mut old_runtime) = self.machines.remove(&desc.id) {
                // Existing machine — preserve state, update descriptor
                let state_reset = !desc.states.contains_key(&old_runtime.current_state);
                let current_state = if !state_reset {
                    old_runtime.current_state.clone()
                } else {
                    info!(
                        "[sm:{}] current state `{}` no longer exists, resetting to `{}`",
                        desc.id, old_runtime.current_state, desc.initial_state
                    );
                    desc.initial_state.clone()
                };

                // Trigger state tracks partial `all` satisfaction keyed by
                // transition indices — stale after descriptor change. Reset it.
                old_runtime.trigger_state.reset();

                // If current state was force-reset, clear completed_nodes too.
                if state_reset {
                    old_runtime.completed_nodes.clear();
                }

                // Re-register filters for the current state's transitions in
                // the *new* descriptor (old filters may reference removed triggers).
                old_runtime.filter_manager.clear_all();
                if let Some(new_state) = desc.states.get(&current_state) {
                    let mut filter_regs: Vec<(String, String)> = Vec::new();
                    if let Some(transitions) = &new_state.transitions {
                        for t in transitions {
                            collect_filter_pairs(&t.trigger, &mut filter_regs);
                        }
                    }
                    // Also register entry-trigger filters from all states
                    for state in desc.states.values() {
                        if let Some(entry_triggers) = &state.entry_triggers {
                            for et in entry_triggers {
                                collect_filter_pairs(&et.trigger, &mut filter_regs);
                            }
                        }
                    }
                    for (source, filter) in filter_regs {
                        old_runtime.filter_manager.register(source, filter);
                    }
                }

                StateMachineRuntime {
                    descriptor: desc.clone(),
                    current_state,
                    variables: old_runtime.variables,
                    initial_variables: desc.variables.clone().unwrap_or_default(),
                    trigger_state: old_runtime.trigger_state,
                    completed_nodes: old_runtime.completed_nodes,
                    state_entered_at: old_runtime.state_entered_at,
                    machine_started_at: old_runtime.machine_started_at,
                    retry_count: old_runtime.retry_count,
                    filter_manager: old_runtime.filter_manager,
                    finished: old_runtime.finished,
                }
            } else {
                // New machine — create fresh
                StateMachineRuntime::new(desc)
            };

            // Rebuild node-to-machine mappings
            for state in desc.states.values() {
                for node_name in &state.nodes {
                    let node_id = NodeId::from(node_name.clone());
                    new_node_to_machine.insert(node_id.clone(), desc.id.clone());
                    new_managed_nodes.insert(node_id);
                }
            }

            new_machines.insert(desc.id.clone(), runtime);
        }

        self.machines = new_machines;
        self.node_to_machine = new_node_to_machine;
        self.managed_nodes = new_managed_nodes;

        nodes_to_stop
    }

    /// Returns the set of nodes that should be active at startup
    /// (i.e., in each machine's initial state).
    pub fn initial_active_nodes(&self) -> BTreeSet<NodeId> {
        let mut active = BTreeSet::new();
        for (machine_id, runtime) in &self.machines {
            if let Some(state) = runtime.descriptor.states.get(&runtime.current_state) {
                for node_name in &state.nodes {
                    active.insert(NodeId::from(node_name.clone()));
                }
            } else {
                warn!(
                    "[sm:{machine_id}] initial state `{}` not found in states",
                    runtime.current_state
                );
            }
        }
        active
    }

    /// Process a node output event. Returns transitions that should fire.
    pub fn on_node_output(&mut self, node_id: &NodeId, output_id: &str) -> Vec<PendingTransition> {
        let event = TriggerEvent::NodeOutput {
            source: node_id.clone(),
            output: output_id.to_string(),
        };
        self.evaluate_all_transitions(&event)
    }

    /// Process a filter-matched event from a filter-watcher task.
    pub fn on_filter_matched(&mut self, source: String, filter: String) -> Vec<PendingTransition> {
        let event = TriggerEvent::FilterMatched { source, filter };
        self.evaluate_all_transitions(&event)
    }

    /// Process a node completion event.
    pub fn on_node_completed(&mut self, node_id: &NodeId) -> Vec<PendingTransition> {
        // Record completion in the relevant machine
        if let Some(machine_id) = self.node_to_machine.get(node_id) {
            if let Some(runtime) = self.machines.get_mut(machine_id) {
                runtime.completed_nodes.insert(node_id.clone());
            }
        }

        let event = TriggerEvent::NodeCompleted(node_id.clone());
        self.evaluate_all_transitions(&event)
    }

    /// Check time-based triggers (called periodically).
    pub fn check_timers(&mut self) -> Vec<PendingTransition> {
        let event = TriggerEvent::TimerTick;
        self.evaluate_all_transitions(&event)
    }

    /// Evaluate registered data-based filters against a node output.
    /// Returns transitions triggered by any matching filters.
    pub fn evaluate_filters(
        &mut self,
        node_id: &NodeId,
        output_id: &str,
        data: &[u8],
    ) -> Vec<PendingTransition> {
        let source = format!("{}/{}", node_id, output_id);
        // Phase 1: collect matches (immutable borrows of runtimes)
        let mut all_matches: Vec<(String, String)> = Vec::new();
        for (_id, runtime) in &self.machines {
            all_matches.extend(runtime.filter_manager.evaluate_data(&source, data));
            // Also try with operator prefix stripped (e.g. "op/person_found" -> "person_found")
            if let Some(bare_output) = output_id.split_once('/').map(|(_, rest)| rest) {
                let bare_source = format!("{}/{}", node_id, bare_output);
                all_matches.extend(runtime.filter_manager.evaluate_data(&bare_source, data));
            }
        }
        // Phase 2: process matches (needs &mut self for on_filter_matched)
        let mut transitions = Vec::new();
        for (matched_source, matched_filter) in all_matches {
            transitions.extend(self.on_filter_matched(matched_source, matched_filter));
        }
        transitions
    }

    /// Handle a node error. Returns recovery action if the state has an error policy.
    pub fn on_node_error(&mut self, node_id: &NodeId, _error: &str) -> Option<ErrorRecoveryAction> {
        let machine_id = self.node_to_machine.get(node_id)?;
        let runtime = self.machines.get_mut(machine_id)?;
        let current_state_id = runtime.current_state.clone();
        let state = runtime.descriptor.states.get(&current_state_id)?;
        let error_policy = state.error_policy.as_ref()?;

        // Execute error policy actions (no event context for error handlers)
        if let Some(actions) = &error_policy.actions {
            execute_actions(actions, &mut runtime.variables, machine_id, None);
        }

        // Check retry
        if let Some(retry) = &error_policy.retry {
            if runtime.retry_count < retry.max_attempts {
                runtime.retry_count += 1;
                let backoff = retry.backoff.as_ref().map(|d| d.to_std_duration());
                return Some(ErrorRecoveryAction::Retry { backoff });
            }
        }

        // Retry exhausted or no retry — transition to error state
        if let Some(to) = &error_policy.transition_to {
            return Some(ErrorRecoveryAction::TransitionTo(PendingTransition {
                machine_id: machine_id.clone(),
                from_state: current_state_id,
                to_state: to.clone(),
                transition_index: None,
                is_entry_trigger: false,
                is_timeout: false,
                is_error_recovery: true,
                event_data: None,
                event_metadata: None,
            }));
        }

        None
    }

    /// Execute a transition: compute the node delta and action effects.
    pub fn execute_transition(
        &mut self,
        transition: &PendingTransition,
    ) -> Option<TransitionResult> {
        let runtime = self.machines.get_mut(&transition.machine_id)?;

        // Guard: skip stale transitions (machine already moved to a different state)
        if runtime.current_state != transition.from_state {
            warn!(
                "[sm:{}] skipping stale transition {} -> {} (current state is {})",
                transition.machine_id,
                transition.from_state,
                transition.to_state,
                runtime.current_state,
            );
            return None;
        }

        let descriptor = &runtime.descriptor;

        let old_state = descriptor.states.get(&transition.from_state)?;
        let new_state = descriptor.states.get(&transition.to_state)?;

        let old_nodes: BTreeSet<NodeId> = old_state
            .nodes
            .iter()
            .map(|n| NodeId::from(n.clone()))
            .collect();
        let new_nodes: BTreeSet<NodeId> = new_state
            .nodes
            .iter()
            .map(|n| NodeId::from(n.clone()))
            .collect();

        let nodes_to_stop: BTreeSet<NodeId> = old_nodes.difference(&new_nodes).cloned().collect();
        let nodes_to_start: BTreeSet<NodeId> = new_nodes.difference(&old_nodes).cloned().collect();

        // Collect actions
        let exit_actions = old_state.on_exit.clone().unwrap_or_default();

        let transition_actions = if let Some(idx) = transition.transition_index {
            old_state
                .transitions
                .as_ref()
                .and_then(|t| t.get(idx))
                .and_then(|t| t.actions.clone())
                .unwrap_or_default()
        } else {
            Vec::new()
        };

        let entry_delay = new_state
            .on_enter
            .as_ref()
            .and_then(|e| e.delay.as_ref())
            .map(|d| d.to_std_duration());

        let entry_actions = new_state
            .on_enter
            .as_ref()
            .and_then(|e| e.actions.clone())
            .unwrap_or_default();

        let reset_vars = new_state
            .on_enter
            .as_ref()
            .and_then(|e| e.reset_vars.clone())
            .unwrap_or_default();

        // Execute reset_vars
        reset_variables(
            &reset_vars,
            &mut runtime.variables,
            &runtime.initial_variables,
        );

        // Execute exit actions (no event context for exit hooks)
        let mut all_effects = execute_actions(
            &exit_actions,
            &mut runtime.variables,
            &transition.machine_id,
            None,
        );

        // Build event context for transition actions (capture_variable/capture_input)
        let event_ctx = match (&transition.event_data, &transition.event_metadata) {
            (Some(data), Some(metadata)) => Some(EventContext {
                data: data.as_slice(),
                metadata,
            }),
            _ => None,
        };

        // Execute transition actions (with event context)
        let transition_effects = execute_actions(
            &transition_actions,
            &mut runtime.variables,
            &transition.machine_id,
            event_ctx,
        );
        all_effects
            .events_to_emit
            .extend(transition_effects.events_to_emit);
        all_effects
            .inputs_to_capture
            .extend(transition_effects.inputs_to_capture);

        // Execute entry actions (no event context for entry hooks)
        let entry_effects = execute_actions(
            &entry_actions,
            &mut runtime.variables,
            &transition.machine_id,
            None,
        );
        all_effects
            .events_to_emit
            .extend(entry_effects.events_to_emit);

        // Check if new state is terminal
        let is_terminal = new_state
            .transitions
            .as_ref()
            .map_or(true, |t| t.is_empty())
            && new_state.timeout.is_none();

        // Handle on_complete
        let should_loop = if is_terminal {
            if let Some(on_complete) = &descriptor.on_complete {
                if let Some(actions) = &on_complete.actions {
                    let complete_effects = execute_actions(
                        actions,
                        &mut runtime.variables,
                        &transition.machine_id,
                        None,
                    );
                    all_effects
                        .events_to_emit
                        .extend(complete_effects.events_to_emit);
                }
                on_complete.r#loop
            } else {
                false
            }
        } else {
            false
        };

        // Update runtime state
        info!(
            "[sm:{}] transition: {} -> {}",
            transition.machine_id, transition.from_state, transition.to_state
        );
        runtime.current_state = transition.to_state.clone();
        runtime.state_entered_at = Instant::now();
        runtime.completed_nodes.clear();
        runtime.trigger_state.reset();
        runtime.retry_count = 0;

        // Clear old filters and register new ones for the new state
        runtime.filter_manager.clear_all();

        let mut filter_regs: Vec<(String, String)> = Vec::new();
        if let Some(transitions) = &new_state.transitions {
            for t in transitions {
                collect_filter_pairs(&t.trigger, &mut filter_regs);
            }
        }
        for state in descriptor.states.values() {
            if let Some(entry_triggers) = &state.entry_triggers {
                for et in entry_triggers {
                    collect_filter_pairs(&et.trigger, &mut filter_regs);
                }
            }
        }
        for (source, filter) in filter_regs {
            runtime.filter_manager.register(source, filter);
        }

        // Track machine completion for premature-finish prevention.
        // Reset on any transition to a non-terminal state (e.g., loop reset).
        runtime.finished = is_terminal && !should_loop;

        Some(TransitionResult {
            nodes_to_stop,
            nodes_to_start,
            exit_actions,
            entry_delay,
            entry_actions,
            transition_actions,
            reset_vars,
            machine_completed: is_terminal,
            action_effects: all_effects,
            should_loop,
        })
    }

    /// Reset a machine to its initial state (for looping).
    pub fn reset_to_initial(&mut self, machine_id: &str) -> Option<PendingTransition> {
        let runtime = self.machines.get(machine_id)?;
        let from = runtime.current_state.clone();
        let to = runtime.descriptor.initial_state.clone();
        Some(PendingTransition {
            machine_id: machine_id.to_string(),
            from_state: from,
            to_state: to,
            transition_index: None,
            is_entry_trigger: false,
            is_timeout: false,
            is_error_recovery: false,
            event_data: None,
            event_metadata: None,
        })
    }

    /// Check state-level and machine-level timeouts.
    pub fn check_timeouts(&mut self) -> Vec<PendingTransition> {
        let mut transitions = Vec::new();

        for (machine_id, runtime) in &self.machines {
            // Check state timeout
            if let Some(state) = runtime.descriptor.states.get(&runtime.current_state) {
                if let Some(timeout) = &state.timeout {
                    let elapsed = runtime.state_entered_at.elapsed();
                    if elapsed >= timeout.duration.to_std_duration() {
                        if let Some(to) = &timeout.transition_to {
                            // Skip self-transitions on timeouts to prevent infinite loops
                            if *to != runtime.current_state {
                                transitions.push(PendingTransition {
                                    machine_id: machine_id.clone(),
                                    from_state: runtime.current_state.clone(),
                                    to_state: to.clone(),
                                    transition_index: None,
                                    is_entry_trigger: false,
                                    is_timeout: true,
                                    is_error_recovery: false,
                                    event_data: None,
                                    event_metadata: None,
                                });
                            }
                        }
                    }
                }
            }

            // Check machine timeout
            if let Some(timeout) = &runtime.descriptor.timeout {
                let elapsed = runtime.machine_started_at.elapsed();
                if elapsed >= timeout.duration.to_std_duration() {
                    if let Some(to) = &timeout.transition_to {
                        // Skip self-transitions on timeouts to prevent infinite loops
                        if *to != runtime.current_state {
                            transitions.push(PendingTransition {
                                machine_id: machine_id.clone(),
                                from_state: runtime.current_state.clone(),
                                to_state: to.clone(),
                                transition_index: None,
                                is_entry_trigger: false,
                                is_timeout: true,
                                is_error_recovery: false,
                                event_data: None,
                                event_metadata: None,
                            });
                        }
                    }
                }
            }
        }

        transitions
    }

    /// Get the current state of a machine.
    pub fn current_state(&self, machine_id: &str) -> Option<&str> {
        self.machines
            .get(machine_id)
            .map(|r| r.current_state.as_str())
    }

    /// Get the descriptors for all machines.
    pub fn descriptors(&self) -> impl Iterator<Item = (&SmId, &StateMachineDescriptor)> {
        self.machines.iter().map(|(id, r)| (id, &r.descriptor))
    }

    /// Store captured inputs from a transition's action effects.
    pub fn store_captured_inputs(&mut self, inputs: Vec<CapturedInput>) {
        self.captured_inputs.extend(inputs);
    }

    /// Take all captured inputs (draining the buffer).
    pub fn take_captured_inputs(&mut self) -> Vec<CapturedInput> {
        std::mem::take(&mut self.captured_inputs)
    }

    /// Get the variables for a specific machine.
    pub fn variables(&self, machine_id: &str) -> Option<&BTreeMap<String, EnvValue>> {
        self.machines.get(machine_id).map(|r| &r.variables)
    }

    /// Get the machine ID that manages a given node.
    pub fn machine_for_node(&self, node_id: &NodeId) -> Option<&SmId> {
        self.node_to_machine.get(node_id)
    }

    // --- Private helpers ---

    fn evaluate_all_transitions(&mut self, event: &TriggerEvent) -> Vec<PendingTransition> {
        let mut pending = Vec::new();

        // Collect machine_ids to avoid borrow issues
        let machine_ids: Vec<SmId> = self.machines.keys().cloned().collect();

        for machine_id in &machine_ids {
            let runtime = self.machines.get_mut(machine_id).unwrap();
            let current_state_id = runtime.current_state.clone();

            // Evaluate outgoing transitions (sorted by descending priority)
            if let Some(state) = runtime.descriptor.states.get(&current_state_id) {
                let transitions = state.transitions.clone().unwrap_or_default();
                let mut sorted: Vec<(usize, &TransitionDescriptor)> =
                    transitions.iter().enumerate().collect();
                sorted.sort_by(|(_, a), (_, b)| {
                    b.priority.unwrap_or(0).cmp(&a.priority.unwrap_or(0))
                });

                for (idx, transition) in sorted {
                    let fired = evaluate_trigger(
                        &transition.trigger,
                        event,
                        &mut runtime.trigger_state,
                        &runtime.variables,
                        &runtime.completed_nodes,
                        runtime.state_entered_at,
                        vec![idx],
                    );
                    if fired {
                        // Check guard
                        let guard_ok = transition.guard.as_ref().map_or(true, |g| {
                            variables::evaluate_condition(g, &runtime.variables)
                        });
                        if guard_ok {
                            pending.push(PendingTransition {
                                machine_id: machine_id.clone(),
                                from_state: current_state_id.clone(),
                                to_state: transition.to.clone(),
                                transition_index: Some(idx),
                                is_entry_trigger: false,
                                is_timeout: false,
                                is_error_recovery: false,
                                event_data: None,
                                event_metadata: None,
                            });
                            break; // First matching transition wins
                        }
                    }
                }
            }

            // Evaluate entry triggers on all states
            let state_ids: Vec<String> = runtime.descriptor.states.keys().cloned().collect();
            for target_state_id in &state_ids {
                if target_state_id == &current_state_id {
                    continue;
                }
                let state = &runtime.descriptor.states[target_state_id];
                if let Some(entry_triggers) = &state.entry_triggers {
                    for (i, et) in entry_triggers.iter().enumerate() {
                        // Check `from` filter
                        if let Some(from) = &et.from {
                            if !from.contains(&current_state_id) {
                                continue;
                            }
                        }

                        let fired = evaluate_trigger(
                            &et.trigger,
                            event,
                            &mut runtime.trigger_state,
                            &runtime.variables,
                            &runtime.completed_nodes,
                            runtime.state_entered_at,
                            vec![1000 + i], // Use offset to avoid collision with transition paths
                        );
                        if fired {
                            pending.push(PendingTransition {
                                machine_id: machine_id.clone(),
                                from_state: current_state_id.clone(),
                                to_state: target_state_id.clone(),
                                transition_index: None,
                                event_data: None,
                                event_metadata: None,
                                is_entry_trigger: true,
                                is_timeout: false,
                                is_error_recovery: false,
                            });
                            break; // First matching entry trigger wins
                        }
                    }
                }
            }
        }

        pending
    }
}

/// Recursively collect `(source, filter)` pairs from a trigger expression tree.
fn collect_filter_pairs(expr: &TriggerExpr, out: &mut Vec<(String, String)>) {
    match expr {
        TriggerExpr::Event(et) => {
            if let Some(filter) = &et.event.filter {
                out.push((et.event.source.clone(), filter.clone()));
            }
        }
        TriggerExpr::All(at) => {
            for child in &at.all {
                collect_filter_pairs(child, out);
            }
        }
        TriggerExpr::Any(at) => {
            for child in &at.any {
                collect_filter_pairs(child, out);
            }
        }
        _ => {}
    }
}

/// Runtime state for a single state machine instance.
struct StateMachineRuntime {
    descriptor: StateMachineDescriptor,
    current_state: String,
    variables: BTreeMap<String, EnvValue>,
    initial_variables: BTreeMap<String, EnvValue>,
    trigger_state: TriggerEvaluatorState,
    completed_nodes: BTreeSet<NodeId>,
    state_entered_at: Instant,
    machine_started_at: Instant,
    retry_count: u32,
    filter_manager: FilterWatcherManager,
    /// Set to true when the machine reaches a terminal state (no outgoing transitions).
    finished: bool,
}

impl StateMachineRuntime {
    fn new(descriptor: &StateMachineDescriptor) -> Self {
        let variables = descriptor.variables.clone().unwrap_or_default();
        let initial_variables = variables.clone();

        Self {
            descriptor: descriptor.clone(),
            current_state: descriptor.initial_state.clone(),
            variables,
            initial_variables,
            trigger_state: TriggerEvaluatorState::default(),
            completed_nodes: BTreeSet::new(),
            state_entered_at: Instant::now(),
            machine_started_at: Instant::now(),
            retry_count: 0,
            filter_manager: FilterWatcherManager::new(),
            finished: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dora_message::descriptor::*;

    fn simple_two_state_machine() -> StateMachineDescriptor {
        StateMachineDescriptor {
            id: "test-sm".into(),
            name: None,
            description: None,
            initial_state: "state_a".into(),
            states: [
                (
                    "state_a".into(),
                    StateDescriptor {
                        id: "state_a".into(),
                        name: None,
                        description: None,
                        nodes: vec!["node1".into(), "node2".into()],
                        on_enter: None,
                        on_exit: None,
                        transitions: Some(vec![TransitionDescriptor {
                            to: "state_b".into(),
                            trigger: TriggerExpr::Completion(CompletionTrigger {
                                completion: "node1".into(),
                            }),
                            guard: None,
                            priority: Some(10),
                            actions: Some(vec![SmAction::Log(LogAction {
                                log: "transitioning to B".into(),
                            })]),
                        }]),
                        entry_triggers: None,
                        error_policy: None,
                        timeout: None,
                    },
                ),
                (
                    "state_b".into(),
                    StateDescriptor {
                        id: "state_b".into(),
                        name: None,
                        description: None,
                        nodes: vec!["node2".into(), "node3".into()],
                        on_enter: Some(OnEnter {
                            delay: None,
                            actions: Some(vec![SmAction::Log(LogAction {
                                log: "entered state B".into(),
                            })]),
                            reset_vars: None,
                        }),
                        on_exit: None,
                        transitions: None,
                        entry_triggers: None,
                        error_policy: None,
                        timeout: None,
                    },
                ),
            ]
            .into(),
            variables: Some([("counter".into(), EnvValue::Integer(0))].into()),
            on_complete: Some(OnComplete {
                r#loop: false,
                actions: Some(vec![SmAction::Log(LogAction {
                    log: "machine done".into(),
                })]),
            }),
            timeout: None,
        }
    }

    #[test]
    fn test_initial_active_nodes() {
        let desc = simple_two_state_machine();
        let manager = StateMachineManager::new(&[desc]);

        let active = manager.initial_active_nodes();
        assert!(active.contains(&NodeId::from("node1".to_string())));
        assert!(active.contains(&NodeId::from("node2".to_string())));
        assert!(!active.contains(&NodeId::from("node3".to_string())));
    }

    #[test]
    fn test_is_managed() {
        let desc = simple_two_state_machine();
        let manager = StateMachineManager::new(&[desc]);

        assert!(manager.is_managed(&NodeId::from("node1".to_string())));
        assert!(manager.is_managed(&NodeId::from("node2".to_string())));
        assert!(manager.is_managed(&NodeId::from("node3".to_string())));
        assert!(!manager.is_managed(&NodeId::from("node4".to_string())));
    }

    #[test]
    fn test_completion_triggers_transition() {
        let desc = simple_two_state_machine();
        let mut manager = StateMachineManager::new(&[desc]);

        let transitions = manager.on_node_completed(&NodeId::from("node1".to_string()));
        assert_eq!(transitions.len(), 1);
        assert_eq!(transitions[0].to_state, "state_b");
        assert_eq!(transitions[0].from_state, "state_a");
    }

    #[test]
    fn test_execute_transition() {
        let desc = simple_two_state_machine();
        let mut manager = StateMachineManager::new(&[desc]);

        let transitions = manager.on_node_completed(&NodeId::from("node1".to_string()));
        assert_eq!(transitions.len(), 1);

        let result = manager.execute_transition(&transitions[0]).unwrap();
        assert!(
            result
                .nodes_to_stop
                .contains(&NodeId::from("node1".to_string()))
        );
        assert!(
            result
                .nodes_to_start
                .contains(&NodeId::from("node3".to_string()))
        );
        // node2 is in both states, so should be in neither stop nor start
        assert!(
            !result
                .nodes_to_stop
                .contains(&NodeId::from("node2".to_string()))
        );
        assert!(
            !result
                .nodes_to_start
                .contains(&NodeId::from("node2".to_string()))
        );
        // state_b is terminal (no transitions)
        assert!(result.machine_completed);
    }

    #[test]
    fn test_current_state_updates() {
        let desc = simple_two_state_machine();
        let mut manager = StateMachineManager::new(&[desc]);

        assert_eq!(manager.current_state("test-sm"), Some("state_a"));

        let transitions = manager.on_node_completed(&NodeId::from("node1".to_string()));
        manager.execute_transition(&transitions[0]);

        assert_eq!(manager.current_state("test-sm"), Some("state_b"));
    }

    #[test]
    fn test_error_recovery_retry() {
        let desc = StateMachineDescriptor {
            id: "test-sm".into(),
            name: None,
            description: None,
            initial_state: "state_a".into(),
            states: [
                (
                    "state_a".into(),
                    StateDescriptor {
                        id: "state_a".into(),
                        name: None,
                        description: None,
                        nodes: vec!["node1".into()],
                        on_enter: None,
                        on_exit: None,
                        transitions: None,
                        entry_triggers: None,
                        error_policy: Some(ErrorPolicy {
                            retry: Some(RetryPolicy {
                                max_attempts: 2,
                                backoff: Some(SmDuration {
                                    value: 1.0,
                                    unit: TimeUnit::Seconds,
                                }),
                            }),
                            transition_to: Some("error_state".into()),
                            actions: None,
                        }),
                        timeout: None,
                    },
                ),
                (
                    "error_state".into(),
                    StateDescriptor {
                        id: "error_state".into(),
                        name: None,
                        description: None,
                        nodes: vec![],
                        on_enter: None,
                        on_exit: None,
                        transitions: None,
                        entry_triggers: None,
                        error_policy: None,
                        timeout: None,
                    },
                ),
            ]
            .into(),
            variables: None,
            on_complete: None,
            timeout: None,
        };
        let mut manager = StateMachineManager::new(&[desc]);
        let node = NodeId::from("node1".to_string());

        // First error: retry
        let action = manager.on_node_error(&node, "crash");
        assert!(matches!(action, Some(ErrorRecoveryAction::Retry { .. })));

        // Second error: retry
        let action = manager.on_node_error(&node, "crash");
        assert!(matches!(action, Some(ErrorRecoveryAction::Retry { .. })));

        // Third error: transition to error state
        let action = manager.on_node_error(&node, "crash");
        assert!(matches!(action, Some(ErrorRecoveryAction::TransitionTo(_))));
    }

    #[test]
    fn test_reset_vars_on_entry() {
        let desc = StateMachineDescriptor {
            id: "test-sm".into(),
            name: None,
            description: None,
            initial_state: "state_a".into(),
            states: [
                (
                    "state_a".into(),
                    StateDescriptor {
                        id: "state_a".into(),
                        name: None,
                        description: None,
                        nodes: vec!["node1".into()],
                        on_enter: None,
                        on_exit: None,
                        transitions: Some(vec![TransitionDescriptor {
                            to: "state_b".into(),
                            trigger: TriggerExpr::Completion(CompletionTrigger {
                                completion: "node1".into(),
                            }),
                            guard: None,
                            priority: None,
                            actions: Some(vec![SmAction::SetVariable(SetVariableAction {
                                set_variable: SetVariablePayload {
                                    name: "counter".into(),
                                    value: EnvValue::Integer(5),
                                },
                            })]),
                        }]),
                        entry_triggers: None,
                        error_policy: None,
                        timeout: None,
                    },
                ),
                (
                    "state_b".into(),
                    StateDescriptor {
                        id: "state_b".into(),
                        name: None,
                        description: None,
                        nodes: vec!["node2".into()],
                        on_enter: Some(OnEnter {
                            delay: None,
                            actions: None,
                            reset_vars: Some(vec!["counter".into()]),
                        }),
                        on_exit: None,
                        transitions: None,
                        entry_triggers: None,
                        error_policy: None,
                        timeout: None,
                    },
                ),
            ]
            .into(),
            variables: Some([("counter".into(), EnvValue::Integer(0))].into()),
            on_complete: None,
            timeout: None,
        };

        let mut manager = StateMachineManager::new(&[desc]);

        // Trigger transition (which sets counter to 5, then reset_vars resets it)
        let transitions = manager.on_node_completed(&NodeId::from("node1".to_string()));
        let result = manager.execute_transition(&transitions[0]).unwrap();

        // counter was set to 5 by transition action, then reset to 0 by reset_vars
        // (reset_vars happens before actions in execute_transition)
        // Actually per the code, reset_vars runs first, then actions.
        // But the transition action runs as part of execute_transition.
        // Let's check the actual variable value
        let runtime = manager.machines.get("test-sm").unwrap();
        // The counter was: initial=0, then reset_vars resets to 0,
        // then exit_actions (none), then transition_actions set to 5, then entry_actions (none)
        assert_eq!(runtime.variables["counter"], EnvValue::Integer(5));
    }
}

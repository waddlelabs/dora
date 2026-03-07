╭───────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────╮
│ Plan to implement                                                                                                                                             │
│                                                                                                                                                               │
│ Plan: Native State Machine Support in Dora's Rust Daemon                                                                                                      │
│                                                                                                                                                               │
│ Context                                                                                                                                                       │
│                                                                                                                                                               │
│ Dora currently orchestrates flat dataflow graphs — all nodes start together and run until completion. The user has designed a CUE-based state machine schema  │
│ (spec/cue/dora/dora-flat.cue) that extends the dataflow model with stateful sequencing: nodes are grouped into states, and the daemon transitions between     │
│ states based on triggers (events, timers, variable conditions, node completions). This enables use cases like sequential robot tasks where only a subset of   │
│ nodes should be active at any given time.                                                                                                                     │
│                                                                                                                                                               │
│ The goal is to make the Rust daemon natively evaluate state machine logic and control node activation/suspension via process start/stop — nodes are spawned   │
│ when their state is entered and stopped when it exits. This keeps the system language-agnostic (no node changes needed).                                      │
│                                                                                                                                                               │
│ Key Architectural Constraint                                                                                                                                  │
│                                                                                                                                                               │
│ The current daemon architecture is firmly "spawn all at once, stop all at once":                                                                              │
│ - spawn_dataflow() sets up all mappings, timers, and spawns all nodes in one shot                                                                             │
│ - There is no method to spawn a single node after startup or stop a single node                                                                               │
│ - PendingNodes / AllNodesReady handshake assumes all nodes are known upfront                                                                                  │
│ - mappings, timers, open_inputs are fixed at spawn time                                                                                                       │
│                                                                                                                                                               │
│ The plan preserves this model where possible and extends it minimally:                                                                                        │
│ - Mappings/timers are still precomputed at dataflow start for ALL nodes (all states)                                                                          │
│ - Only initial-state nodes are spawned at startup; SM-managed nodes not in the initial state skip spawning                                                    │
│ - On state transition: stop leaving-state nodes, spawn entering-state nodes using a stored Spawner                                                            │
│ - SM-managed nodes not in the initial state are excluded from the AllNodesReady handshake                                                                     │
│                                                                                                                                                               │
│ ---                                                                                                                                                           │
│ Implementation Phases                                                                                                                                         │
│                                                                                                                                                               │
│ Phase 1: Descriptor Types (libraries/message/src/descriptor.rs)                                                                                               │
│                                                                                                                                                               │
│ Add serde-deserializable types matching the CUE schema. All new types go in the existing file.                                                                │
│                                                                                                                                                               │
│ New types:                                                                                                                                                    │
│ - StateMachineDescriptor — id, initial_state, states: BTreeMap<String, StateDescriptor>, variables, on_complete, timeout                                      │
│ - StateDescriptor — id, nodes: Vec<String>, on_enter, on_exit, transitions, entry_triggers, error_policy, timeout                                             │
│ - OnEnter — delay: Option<SmDuration>, actions: Vec<SmAction>, reset_vars: Vec<String>                                                                        │
│ - TransitionDescriptor — to, trigger: TriggerExpr, guard: Option<VariableCondition>, priority, actions                                                        │
│ - TriggerExpr (enum, serde single-key map) — Timer(SmDuration), Event(EventCondition), Variable(VariableCondition), Completion(String),                       │
│ All(Vec<TriggerExpr>), Any(Vec<TriggerExpr>)                                                                                                                  │
│ - EventCondition — source: String, filter: Option<String>                                                                                                     │
│ - VariableCondition — variable, op: CompareOp, value: EnvValue                                                                                                │
│ - CompareOp (enum) — ==, !=, <, <=, >, >=, contains, matches                                                                                                  │
│ - SmAction (enum, serde single-key map) — SetVariable { name, value }, EmitEvent { topic, payload }, Log(String)                                              │
│ - EntryTrigger — trigger, from: Vec<String>, priority, actions                                                                                                │
│ - ErrorPolicy — retry: Option<RetryPolicy>, transition_to, actions                                                                                            │
│ - RetryPolicy — max_attempts: u32, backoff: Option<SmDuration>                                                                                                │
│ - StateTimeout, MachineTimeout — duration: SmDuration, transition_to, actions                                                                                 │
│ - SmDuration — value: f64, unit: TimeUnit                                                                                                                     │
│ - TimeUnit (enum) — ns, us, ms, s, min                                                                                                                        │
│ - OnComplete — loop: bool, actions                                                                                                                            │
│                                                                                                                                                               │
│ Modify Descriptor (line 55): Add field:                                                                                                                       │
│ #[serde(default, skip_serializing_if = "Option::is_none")]                                                                                                    │
│ pub state_machines: Option<Vec<StateMachineDescriptor>>,                                                                                                      │
│ This is required because Descriptor uses #[serde(deny_unknown_fields)].                                                                                       │
│                                                                                                                                                               │
│ Files: libraries/message/src/descriptor.rs (~250 new lines)                                                                                                   │
│                                                                                                                                                               │
│ Phase 2: Validation (libraries/core/src/descriptor/validate.rs)                                                                                               │
│                                                                                                                                                               │
│ Add check_state_machines() called from existing check_dataflow().                                                                                             │
│                                                                                                                                                               │
│ Validations:                                                                                                                                                  │
│ - initial_state exists in states                                                                                                                              │
│ - All transition.to / error_policy.transition_to / timeout.transition_to target existing states                                                               │
│ - All node IDs in state.nodes exist in the dataflow's top-level nodes                                                                                         │
│ - No node managed by more than one state machine                                                                                                              │
│ - Variable references in guards/conditions exist in variables                                                                                                 │
│ - Event source fields reference existing node_id/output_id pairs                                                                                              │
│ - entry_triggers[].from references exist in states                                                                                                            │
│                                                                                                                                                               │
│ Files: libraries/core/src/descriptor/validate.rs (~100 new lines)                                                                                             │
│                                                                                                                                                               │
│ Phase 3: State Machine Runtime Engine (binaries/daemon/src/state_machine/)                                                                                    │
│                                                                                                                                                               │
│ New module — the core evaluation logic.                                                                                                                       │
│                                                                                                                                                               │
│ mod.rs — StateMachineManager                                                                                                                                  │
│                                                                                                                                                               │
│ StateMachineManager                                                                                                                                           │
│ ├── machines: BTreeMap<SmId, StateMachineRuntime>                                                                                                             │
│ ├── node_to_machine: HashMap<NodeId, SmId>          // precomputed                                                                                            │
│ ├── managed_nodes: BTreeSet<NodeId>                  // all SM-managed nodes                                                                                  │
│ │                                                                                                                                                             │
│ ├── is_managed(node_id) -> bool                      // whether SM controls this node                                                                         │
│ ├── initial_active_nodes() -> BTreeSet<NodeId>       // nodes in all machines' initial states                                                                 │
│ ├── on_node_output(node, output, data) -> Vec<PendingTransition>                                                                                              │
│ ├── on_node_completed(node) -> Vec<PendingTransition>                                                                                                         │
│ ├── check_timers() -> Vec<PendingTransition>                                                                                                                  │
│ ├── execute_transition(t) -> TransitionResult                                                                                                                 │
│ └── on_node_error(node, err) -> Option<ErrorRecoveryAction>                                                                                                   │
│                                                                                                                                                               │
│ Each StateMachineRuntime tracks:                                                                                                                              │
│ - current_state: String                                                                                                                                       │
│ - variables: BTreeMap<String, EnvValue> (mutable runtime state)                                                                                               │
│ - initial_variables: BTreeMap<String, EnvValue> (for reset_vars)                                                                                              │
│ - trigger_state: TriggerEvaluatorState (tracks partial all satisfaction, reset on state entry)                                                                │
│ - completed_nodes: BTreeSet<NodeId> (for completion triggers, reset on state entry)                                                                           │
│ - state_entered_at: Instant                                                                                                                                   │
│ - machine_started_at: Instant                                                                                                                                 │
│ - retry_count: u32                                                                                                                                            │
│                                                                                                                                                               │
│ TransitionResult returned by execute_transition():                                                                                                            │
│ pub struct TransitionResult {                                                                                                                                 │
│     pub nodes_to_stop: BTreeSet<NodeId>,   // in old state but not new                                                                                        │
│     pub nodes_to_start: BTreeSet<NodeId>,  // in new state but not old                                                                                        │
│     pub exit_actions: Vec<SmAction>,       // old state's on_exit                                                                                             │
│     pub entry_delay: Option<Duration>,     // new state's on_enter.delay                                                                                      │
│     pub entry_actions: Vec<SmAction>,      // new state's on_enter.actions                                                                                    │
│     pub transition_actions: Vec<SmAction>, // transition's own actions                                                                                        │
│     pub reset_vars: Vec<String>,           // new state's on_enter.reset_vars                                                                                 │
│     pub machine_completed: bool,           // new state is terminal                                                                                           │
│ }                                                                                                                                                             │
│                                                                                                                                                               │
│ trigger.rs — Trigger evaluation                                                                                                                               │
│                                                                                                                                                               │
│ - TriggerEvent enum: NodeOutput { source, output }, FilterMatched { source, filter }, NodeCompleted(NodeId), TimerTick, VariableChanged                       │
│ - evaluate_trigger(expr, event, state, variables) -> bool — recursive                                                                                         │
│ - all: tracked in HashMap<TriggerKey, bool>; fires when all satisfied; reset on state entry                                                                   │
│ - any: fires when any sub-trigger fires                                                                                                                       │
│ - Event triggers (no filter): parse source as node_id/output_id, fire when any message arrives on that topic                                                  │
│ - Event triggers (with filter): the SM engine does NOT evaluate filters inline. Instead, filter evaluation is delegated to filter-watcher tasks (see          │
│ filter.rs below). The SM engine receives FilterMatched signals from these tasks.                                                                              │
│ - Timer: compare elapsed since state entry against duration                                                                                                   │
│ - Variable: evaluate VariableCondition against current store                                                                                                  │
│ - Completion: check completed_nodes set                                                                                                                       │
│                                                                                                                                                               │
│ filter.rs — Filter-watcher tasks                                                                                                                              │
│                                                                                                                                                               │
│ Event filters (e.g., filter: $.arm_at_target == true) are implemented as isolated subscriber tasks rather than inline payload inspection:                     │
│                                                                                                                                                               │
│ 1. When the SM enters a state, for each event trigger with a filter:                                                                                          │
│   - The daemon spawns a lightweight async task that subscribes to the source output topic                                                                     │
│   - The task receives messages via the existing routing (subscribe_channels or a parallel tap)                                                                │
│   - It inspects the Arrow payload using Arrow-native field access APIs                                                                                        │
│   - When the condition matches, it sends a FilterMatched signal to the SM engine via events_tx                                                                │
│ 2. When the SM leaves the state, the filter-watcher tasks are aborted (via stored AbortHandles)                                                               │
│                                                                                                                                                               │
│ This keeps the SM engine filter-unaware and avoids adding a JSONPath dependency. The filter expression syntax (e.g., $.field == value) is parsed into simple  │
│ field-access + comparison operations on Arrow data.                                                                                                           │
│                                                                                                                                                               │
│ actions.rs — Action execution                                                                                                                                 │
│                                                                                                                                                               │
│ - SetVariable: update variables map                                                                                                                           │
│ - EmitEvent: publishes an Arrow message to a topic in Dora's normal routing. The daemon injects it as a synthetic output into mappings, so other nodes can    │
│ subscribe to it as an input and other SM triggers can react to it. The topic becomes a virtual OutputId (e.g., OutputId("sm:knot-tying",                      │
│ "system/task_complete")) that participates in normal dataflow routing.                                                                                        │
│ - Log: tracing::info!("[sm:{machine_id}] {msg}")                                                                                                              │
│                                                                                                                                                               │
│ variables.rs — Variable ops                                                                                                                                   │
│                                                                                                                                                               │
│ - evaluate_condition(cond, vars) -> bool with type coercion across EnvValue variants                                                                          │
│ - contains: string substring                                                                                                                                  │
│ - matches: regex                                                                                                                                              │
│                                                                                                                                                               │
│ New files:                                                                                                                                                    │
│ - binaries/daemon/src/state_machine/mod.rs (~350 lines)                                                                                                       │
│ - binaries/daemon/src/state_machine/trigger.rs (~250 lines)                                                                                                   │
│ - binaries/daemon/src/state_machine/filter.rs (~150 lines)                                                                                                    │
│ - binaries/daemon/src/state_machine/actions.rs (~80 lines)                                                                                                    │
│ - binaries/daemon/src/state_machine/variables.rs (~120 lines)                                                                                                 │
│                                                                                                                                                               │
│ No new dependencies — filter evaluation uses Arrow-native field access, no JSONPath library needed.                                                           │
│                                                                                                                                                               │
│ Phase 4: Daemon Integration (binaries/daemon/src/lib.rs)                                                                                                      │
│                                                                                                                                                               │
│ This is the most critical phase. The daemon needs to:                                                                                                         │
│ 1. Pre-compute all mappings but only spawn initial-state nodes                                                                                                │
│ 2. Store the Spawner and ResolvedNode map for later spawning                                                                                                  │
│ 3. Stop/start nodes on state transitions                                                                                                                      │
│ 4. Feed events to the state machine engine                                                                                                                    │
│                                                                                                                                                               │
│ 4a. Extend RunningDataflow (line 2957)                                                                                                                        │
│                                                                                                                                                               │
│ Add fields:                                                                                                                                                   │
│ /// State machine manager (None if no state machines in this dataflow)                                                                                        │
│ state_machine_manager: Option<state_machine::StateMachineManager>,                                                                                            │
│                                                                                                                                                               │
│ /// Stored spawner for spawning nodes on state transitions                                                                                                    │
│ spawner: Option<Spawner>,                                                                                                                                     │
│                                                                                                                                                               │
│ /// All resolved nodes, kept around for re-spawning on state transitions                                                                                      │
│ all_resolved_nodes: BTreeMap<NodeId, ResolvedNode>,                                                                                                           │
│                                                                                                                                                               │
│ /// Working directory info, kept for re-spawning                                                                                                              │
│ base_working_dir: PathBuf,                                                                                                                                    │
│                                                                                                                                                               │
│ 4b. Modify spawn_dataflow() (line 1280)                                                                                                                       │
│                                                                                                                                                               │
│ Currently spawns ALL local nodes. With state machines:                                                                                                        │
│                                                                                                                                                               │
│ 1. Mappings/timers/open_inputs: Still precomputed for ALL nodes (lines 1331-1365) — no change needed. This ensures that when a node is spawned later during a │
│  state transition, its messages can be routed correctly.                                                                                                      │
│ 2. Node spawning loop (lines 1377-1509): Split into "spawn now" vs "spawn later":                                                                             │
│ For each local node:                                                                                                                                          │
│   If SM-managed AND NOT in initial state:                                                                                                                     │
│     → Skip spawning (don't add to pending_nodes or dynamic_nodes)                                                                                             │
│     → Store ResolvedNode for later                                                                                                                            │
│   Else:                                                                                                                                                       │
│     → Spawn as today (add to pending_nodes, spawn process)                                                                                                    │
│ 3. Store Spawner in RunningDataflow for later use during state transitions.                                                                                   │
│ 4. Store all_resolved_nodes (the full nodes map) and base_working_dir for re-spawning.                                                                        │
│ 5. Initialize StateMachineManager from dataflow_descriptor.state_machines.                                                                                    │
│                                                                                                                                                               │
│ 4c. Add single-node spawn method                                                                                                                              │
│                                                                                                                                                               │
│ New method on Daemon:                                                                                                                                         │
│ async fn spawn_single_node(                                                                                                                                   │
│     &mut self,                                                                                                                                                │
│     dataflow_id: DataflowId,                                                                                                                                  │
│     node_id: &NodeId,                                                                                                                                         │
│ ) -> eyre::Result<()>                                                                                                                                         │
│                                                                                                                                                               │
│ Uses the stored Spawner and ResolvedNode to:                                                                                                                  │
│ 1. Call spawner.clone().spawn_node(node, ...)                                                                                                                 │
│ 2. Await preparation, then call prepared.spawn()                                                                                                              │
│ 3. Register the RunningNode in dataflow.running_nodes                                                                                                         │
│ 4. Add to pending_nodes (or handle subscription inline for SM-managed nodes)                                                                                  │
│ 5. Collect the listener abort handle into _listener_tasks                                                                                                     │
│                                                                                                                                                               │
│ 4d. Add single-node stop method                                                                                                                               │
│                                                                                                                                                               │
│ New method on Daemon:                                                                                                                                         │
│ async fn stop_single_node(                                                                                                                                    │
│     &mut self,                                                                                                                                                │
│     dataflow_id: DataflowId,                                                                                                                                  │
│     node_id: &NodeId,                                                                                                                                         │
│ ) -> eyre::Result<()>                                                                                                                                         │
│                                                                                                                                                               │
│ Steps:                                                                                                                                                        │
│ 1. Send NodeEvent::Stop via subscribe_channels[node_id]                                                                                                       │
│ 2. Remove from subscribe_channels                                                                                                                             │
│ 3. Take RunningNode.process handle → SoftKill, then schedule Kill after grace period                                                                          │
│ 4. Mark disable_restart to prevent restart loop from respawning                                                                                               │
│ 5. Do NOT trigger finish_dataflow() — the dataflow is still running                                                                                           │
│                                                                                                                                                               │
│ Critical: The SpawnedNodeResult handler (line 2471) must be modified to recognize SM-managed node exits as intentional (not errors) when the state machine    │
│ triggered the stop. Add a BTreeSet<NodeId> intentionally_stopped to RunningDataflow that is checked before error propagation.                                 │
│                                                                                                                                                               │
│ 4e. Feed node outputs to state machine                                                                                                                        │
│                                                                                                                                                               │
│ In send_out() (line 1899), after send_output_to_local_receivers():                                                                                            │
│ if let Some(sm) = &mut dataflow.state_machine_manager {                                                                                                       │
│     let transitions = sm.on_node_output(&node_id, &output_id, data_bytes.as_deref());                                                                         │
│     // process transitions (see 4g)                                                                                                                           │
│ }                                                                                                                                                             │
│                                                                                                                                                               │
│ 4f. Feed node completions to state machine                                                                                                                    │
│                                                                                                                                                               │
│ In DoraEvent::SpawnedNodeResult handler (line 2471):                                                                                                          │
│ // After existing handling, if not restarting:                                                                                                                │
│ if let Some(sm) = &mut dataflow.state_machine_manager {                                                                                                       │
│     let transitions = sm.on_node_completed(&node_id);                                                                                                         │
│     // process transitions                                                                                                                                    │
│ }                                                                                                                                                             │
│                                                                                                                                                               │
│ And for errors:                                                                                                                                               │
│ if let Some(sm) = &mut dataflow.state_machine_manager {                                                                                                       │
│     if let Some(recovery) = sm.on_node_error(&node_id, &error_msg) {                                                                                          │
│         match recovery {                                                                                                                                      │
│             ErrorRecoveryAction::Retry { backoff } => { /* respawn after backoff */ }                                                                         │
│             ErrorRecoveryAction::TransitionTo { state } => { /* trigger transition */ }                                                                       │
│         }                                                                                                                                                     │
│     }                                                                                                                                                         │
│ }                                                                                                                                                             │
│                                                                                                                                                               │
│ 4g. State machine transition execution                                                                                                                        │
│                                                                                                                                                               │
│ New method process_sm_transitions() on Daemon:                                                                                                                │
│                                                                                                                                                               │
│ async fn process_sm_transitions(                                                                                                                              │
│     &mut self,                                                                                                                                                │
│     dataflow_id: DataflowId,                                                                                                                                  │
│     transitions: Vec<PendingTransition>,                                                                                                                      │
│ ) -> eyre::Result<()>                                                                                                                                         │
│                                                                                                                                                               │
│ For each transition:                                                                                                                                          │
│ 1. Call sm.execute_transition(t) → get TransitionResult                                                                                                       │
│ 2. Execute exit_actions (log, set_variable, emit_event)                                                                                                       │
│ 3. Execute reset_vars (reset specified variables to initial values)                                                                                           │
│ 4. Execute transition_actions                                                                                                                                 │
│ 5. Stop nodes in nodes_to_stop via stop_single_node()                                                                                                         │
│ 6. If entry_delay is Some, spawn a tokio::time::sleep task                                                                                                    │
│ 7. Execute entry_actions                                                                                                                                      │
│ 8. Start nodes in nodes_to_start via spawn_single_node()                                                                                                      │
│ 9. Reset state timeout timer                                                                                                                                  │
│ 10. If machine_completed, handle on_complete (loop → restart from initial state, or finish)                                                                   │
│                                                                                                                                                               │
│ 4h. State machine timers                                                                                                                                      │
│                                                                                                                                                               │
│ Add Event::StateMachineTimer variant to Event enum (line 3275):                                                                                               │
│ StateMachineTimer {                                                                                                                                           │
│     dataflow_id: DataflowId,                                                                                                                                  │
│     machine_id: String,                                                                                                                                       │
│     kind: SmTimeoutKind,                                                                                                                                      │
│ }                                                                                                                                                             │
│                                                                                                                                                               │
│ Where SmTimeoutKind is StateTimeout(String) or MachineTimeout.                                                                                                │
│                                                                                                                                                               │
│ On state entry, spawn a tokio::time::sleep task that sends Event::StateMachineTimer into events_tx. Store the AbortHandle so it can be cancelled on state     │
│ exit.                                                                                                                                                         │
│                                                                                                                                                               │
│ Also add a periodic SM timer check (e.g., 100ms) for evaluating TriggerExpr::Timer triggers in transitions (distinct from state timeouts — these are          │
│ "transition timers" like "after 5 minutes in this state, transition to X").                                                                                   │
│                                                                                                                                                               │
│ 4i. Declare module                                                                                                                                            │
│                                                                                                                                                               │
│ Add mod state_machine; at line 83 alongside existing modules.                                                                                                 │
│                                                                                                                                                               │
│ Files modified:                                                                                                                                               │
│ - binaries/daemon/src/lib.rs (~200 lines of integration)                                                                                                      │
│ - binaries/daemon/Cargo.toml — no new external deps needed                                                                                                    │
│                                                                                                                                                               │
│ Phase 5: Coordinator Validation (binaries/coordinator/src/run/mod.rs)                                                                                         │
│                                                                                                                                                               │
│ In plan_dataflow(), validate that all nodes managed by a single state machine are on the same daemon (v1 limitation):                                         │
│                                                                                                                                                               │
│ if let Some(machines) = &dataflow.state_machines {                                                                                                            │
│     for machine in machines {                                                                                                                                 │
│         let managed: BTreeSet<_> = machine.states.values()                                                                                                    │
│             .flat_map(|s| s.nodes.iter())                                                                                                                     │
│             .collect();                                                                                                                                       │
│         let daemons: BTreeSet<_> = managed.iter()                                                                                                             │
│             .filter_map(|n| node_to_daemon.get(&NodeId::from(*n)))                                                                                            │
│             .collect();                                                                                                                                       │
│         if daemons.len() > 1 {                                                                                                                                │
│             bail!("state machine '{}' spans multiple daemons", machine.id);                                                                                   │
│         }                                                                                                                                                     │
│     }                                                                                                                                                         │
│ }                                                                                                                                                             │
│                                                                                                                                                               │
│ Files: binaries/coordinator/src/run/mod.rs (~20 lines)                                                                                                        │
│                                                                                                                                                               │
│ Phase 6: Tests                                                                                                                                                │
│                                                                                                                                                               │
│ Deserialization tests (in libraries/message/src/descriptor.rs):                                                                                               │
│ - Parse examples/state-machines/dataflow.yaml into Descriptor                                                                                                 │
│ - Each trigger variant round-trips                                                                                                                            │
│ - Backward compat: YAML without state_machines parses fine                                                                                                    │
│                                                                                                                                                               │
│ State machine engine unit tests (in binaries/daemon/src/state_machine/):                                                                                      │
│ - Manager init → correct initial active nodes                                                                                                                 │
│ - Trigger evaluation: event matching, filter-watcher signals, all/any composites                                                                              │
│ - Variable conditions for each CompareOp                                                                                                                      │
│ - Transition execution: correct delta (nodes_to_stop, nodes_to_start)                                                                                         │
│ - reset_vars clears specified vars                                                                                                                            │
│ - Error policy: retry count, backoff, fallback transition                                                                                                     │
│ - State/machine timeouts                                                                                                                                      │
│ - Entry triggers from any state                                                                                                                               │
│ - on_complete with loop                                                                                                                                       │
│                                                                                                                                                               │
│ Integration tests (e.g., binaries/daemon/tests/state_machine_integration.rs):                                                                                 │
│ - Two-state machine with timer transitions                                                                                                                    │
│ - Verify nodes spawn/stop on transitions                                                                                                                      │
│ - Backward compat with existing dataflows                                                                                                                     │
│                                                                                                                                                               │
│ ---                                                                                                                                                           │
│ File Summary                                                                                                                                                  │
│                                                                                                                                                               │
│ ┌────────────────────────────────────────────────┬───────────────────────────────────────────────────────────────────────────────────────────┐                │
│ │                      File                      │                                          Change                                           │                │
│ ├────────────────────────────────────────────────┼───────────────────────────────────────────────────────────────────────────────────────────┤                │
│ │ libraries/message/src/descriptor.rs            │ Add ~250 lines of SM types + field on Descriptor                                          │                │
│ ├────────────────────────────────────────────────┼───────────────────────────────────────────────────────────────────────────────────────────┤                │
│ │ libraries/core/src/descriptor/validate.rs      │ Add check_state_machines() ~100 lines                                                     │                │
│ ├────────────────────────────────────────────────┼───────────────────────────────────────────────────────────────────────────────────────────┤                │
│ │ binaries/daemon/src/state_machine/mod.rs       │ New — SM manager ~350 lines                                                               │                │
│ ├────────────────────────────────────────────────┼───────────────────────────────────────────────────────────────────────────────────────────┤                │
│ │ binaries/daemon/src/state_machine/trigger.rs   │ New — trigger evaluation ~250 lines                                                       │                │
│ ├────────────────────────────────────────────────┼───────────────────────────────────────────────────────────────────────────────────────────┤                │
│ │ binaries/daemon/src/state_machine/filter.rs    │ New — filter-watcher tasks ~150 lines                                                     │                │
│ ├────────────────────────────────────────────────┼───────────────────────────────────────────────────────────────────────────────────────────┤                │
│ │ binaries/daemon/src/state_machine/actions.rs   │ New — action execution ~80 lines                                                          │                │
│ ├────────────────────────────────────────────────┼───────────────────────────────────────────────────────────────────────────────────────────┤                │
│ │ binaries/daemon/src/state_machine/variables.rs │ New — variable store + comparisons ~120 lines                                             │                │
│ ├────────────────────────────────────────────────┼───────────────────────────────────────────────────────────────────────────────────────────┤                │
│ │ binaries/daemon/src/lib.rs                     │ Integration: selective spawn, single-node spawn/stop, event feeding, SM timers ~200 lines │                │
│ ├────────────────────────────────────────────────┼───────────────────────────────────────────────────────────────────────────────────────────┤                │
│ │ binaries/daemon/Cargo.toml                     │ No new external deps                                                                      │                │
│ ├────────────────────────────────────────────────┼───────────────────────────────────────────────────────────────────────────────────────────┤                │
│ │ binaries/coordinator/src/run/mod.rs            │ Single-daemon validation ~20 lines                                                        │                │
│ └────────────────────────────────────────────────┴───────────────────────────────────────────────────────────────────────────────────────────┘                │
│                                                                                                                                                               │
│ Verification                                                                                                                                                  │
│                                                                                                                                                               │
│ 1. Deserialization: cargo test -p dora-message — parse example YAMLs                                                                                          │
│ 2. Engine logic: cargo test -p dora-daemon — state machine unit tests                                                                                         │
│ 3. Compilation: cargo check --workspace passes                                                                                                                │
│ 4. Backward compat: Existing examples (examples/python-dataflow/dataflow.yml) run unchanged                                                                   │
│ 5. E2E: Create minimal 2-state dataflow with timer transitions, run with dora start, verify nodes spawn/stop in daemon logs                                   │
╰───────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────╯

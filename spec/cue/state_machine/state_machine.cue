// Package state_machine defines the schema for grouping graph nodes into named
// execution phases and specifying the transition rules between them.
//
// It is designed to layer on top of graph_core without circular dependencies:
// states reference nodes by ID (plain strings) rather than by typed references,
// so this package can be imported by any graph dialect.
package state_machine

// --- Primitive Values -------------------------------------------------------

// Value types allowed for environment variables and state machine variables.
// Mirrors the set of scalar types representable in JSON/YAML without loss.
#EnvValue: string | int | number | bool

// --- Durations --------------------------------------------------------------

// Supported time units for timers, delays, and state timeouts.
#TimeUnit: "ns" | "us" | "ms" | "s" | "min"

// A positive-valued duration.  Used wherever the schema needs a finite wait:
// state entry delays, timer triggers, state timeouts, and retry backoffs.
#Duration: {
	value: number & >0
	unit:  #TimeUnit
}

// --- Conditions -------------------------------------------------------------

// Comparison operators available for evaluating state machine variables.
#CompareOp: "==" | "!=" | "<" | "<=" | ">" | ">=" | "contains" | "matches"

// A condition evaluated against a named state machine variable.
// The variable name must match a key declared in #StateMachine.variables.
#VariableCondition: {
	variable: string    // key in #StateMachine.variables
	op:       #CompareOp
	value:    #EnvValue
}

// A condition satisfied when a specific node publishes a matching output event.
//
// source format:
//   "node-id/output_name"  – match a specific output port
//   "node-id"              – match any output from that node
//
// filter is an optional expression (CEL / JSONPath / regex) applied to the
// event payload; the condition holds only when the expression evaluates truthy.
#EventCondition: {
	source:  string
	filter?: string
}

// --- Trigger Expressions ----------------------------------------------------

// A trigger describes the condition(s) under which a transition becomes active.
//
// Primitive triggers:
//   timer      – fires after the given duration elapses from state entry
//   event      – fires when a node publishes a matching output
//   variable   – fires when a state machine variable satisfies the condition
//   completion – fires when the named node emits on its well-known "done" output
//
// Compound triggers (combinators):
//   all – fires when ALL child triggers have fired (logical AND)
//   any – fires when ANY child trigger fires   (logical OR)
//
// Combinators may be nested to arbitrary depth, e.g.:
//   {all: [{completion: "robot-arm"}, {variable: {variable: "ok", op: "==", value: true}}]}
#TriggerExpr:
	{timer:      #Duration} |
	{event:      #EventCondition} |
	{variable:   #VariableCondition} |
	{completion: string} |          // node ID whose "done" output fires this trigger
	{all: [...#TriggerExpr]} |      // AND combinator
	{any: [...#TriggerExpr]}        // OR  combinator

// --- Actions ----------------------------------------------------------------

// Side effects declared on state entry, exit, or transitions.
// Actions execute synchronously in the order listed.

// Update a state machine variable to a fixed value.
// The variable must be declared in #StateMachine.variables.
#SetVariableAction: {
	set_variable: {
		name:  string
		value: #EnvValue
	}
}

// Publish an event to the dataflow bus so other nodes or state machines
// can react to it.  The payload is arbitrary and JSON-serialisable.
#EmitEventAction: {
	emit_event: {
		topic:    string  // topic string; subscribers match on exact equality
		payload?: _       // arbitrary JSON-serialisable value
	}
}

// Emit a human-readable message to the runtime log at INFO level.
#LogAction: {
	log: string
}

// Capture a JSON scalar from the triggering event's data into a state
// machine variable.  Only meaningful on transition `actions`.
//
// Data format support:
//   - JSON payloads (from emit_event or JSON-encoded outputs):
//     "$[0]", "$.field", "$.nested.field[2]"
//   - Arrow arrays (native dora format, e.g. pa.array([42])):
//     "$[0]" extracts element 0; auto-converted to EnvValue
//     (int64 → integer, float64 → float, utf8 → string, bool → bool)
//
// Tries JSON first; falls back to Arrow deserialization.
#CaptureVariableAction: {
	capture_variable: {
		name: string   // target variable (must be declared in variables)
		from: string   // extraction path: "$[N]" for index, "$.field" for JSON
	}
}

// Stash the triggering event's full data buffer (Arrow or JSON) and
// replay it as a NodeEvent::Input to nodes spawned in the target state.
// This is the store-and-forward mechanism for passing data across state
// transitions without losing the original Arrow type information.
#CaptureInputAction: {
	capture_input: {
		input_id: string  // input ID that receiving nodes will see
	}
}

// Union of all supported action types.
#Action: #SetVariableAction | #EmitEventAction | #LogAction | #CaptureVariableAction | #CaptureInputAction

// --- Entry Hook -------------------------------------------------------------

// Executed immediately when a state is entered, before its nodes are activated.
// Use `delay` to give hardware time to settle before the first messages arrive.
#OnEnter: {
	// Pause for this duration after entering the state and before activating
	// the state's nodes.  Useful when hardware needs time to initialise.
	delay?: #Duration

	// Ordered list of side effects to run on entry (after any delay).
	actions?: [...#Action]

	// Variables to reset to their declared initial values (#StateMachine.variables)
	// before entry actions run.  Useful for clearing per-state counters.
	reset_vars?: [...string]
}

// --- Transitions ------------------------------------------------------------

// Defines a directed edge from a source state to a target state.
// Transitions are evaluated in descending `priority` order; the first whose
// trigger fires AND whose optional guard holds wins.  When multiple transitions
// share the same priority, declaration order is the tiebreaker.
#Transition: {
	// Target state ID.  Prefer CUE path expressions for compile-time validation:
	//   to: states.pick_rope.id   // typos in "pick_rope" are caught at eval time
	to: string

	// Condition(s) that must hold for this transition to become active.
	trigger: #TriggerExpr

	// Optional secondary guard evaluated at fire time.  Useful for sharing a
	// trigger between success and failure paths (e.g. same event, different
	// variable value).  The guard is an additional AND condition on top of the trigger.
	guard?: #VariableCondition

	// Evaluation priority.  Higher values are checked first; ties broken by
	// declaration order.  Default: 0.
	priority?: int & >=0

	// Side effects executed just before the target state's on_enter hook fires.
	actions?: [...#Action]
}

// --- Error Policy -----------------------------------------------------------

// Controls fault-tolerance behaviour when a node in this state crashes or emits
// on a well-known "error" / "fault" output port.
#ErrorPolicy: {
	// Retry by restarting the state's nodes, up to max_attempts times.
	// Retries reset the state (re-running on_enter) but do not re-evaluate entry
	// triggers; the machine stays in this state between attempts.
	retry?: {
		max_attempts: int & >=1
		backoff?:     #Duration  // wait between attempts; default is immediate
	}

	// After retries are exhausted (or immediately if retry is absent), transition
	// to this state.  Typically a dedicated error-recovery state.
	transition_to?: string

	// Additional side effects executed on error, before any retry or transition.
	actions?: [...#Action]
}

// --- Timeout ----------------------------------------------------------------

// Detects a stuck state: if the machine remains in this state longer than
// `duration`, the timeout fires and optionally transitions to a recovery state.
// The timeout timer resets each time the machine (re-)enters this state.
#Timeout: {
	duration:       #Duration

	// Recovery state to enter when the timeout fires.  If omitted and no
	// error_policy.transition_to is set, the machine halts with an error.
	transition_to?: string

	// Side effects executed when the timeout fires, before transitioning.
	actions?: [...#Action]
}

// --- State ------------------------------------------------------------------

// A named phase of execution.  Only the nodes listed in `nodes` are active
// while the machine is in this state; all other nodes are suspended.
//
// `id` is automatically assigned from the enclosing struct key via the pattern
// constraint on #StateMachine.states — do not set it manually.  Its purpose is
// to allow validated references in CUE source:
//
//   to:            states.thread_knot.id  // evaluates to "thread_knot" on export
//   initial_state: states.move_arm.id     // evaluates to "move_arm" on export
//
// A typo in a state key is caught at CUE evaluation time, not at runtime.
#State: {
	id:           string
	name?:        string
	description?: string

	// IDs of nodes (from the enclosing graph's node list) that are active while
	// the machine is in this state.  All nodes not listed here are suspended.
	nodes: [...string]

	// Entry hook: runs when this state is entered, before nodes are activated.
	on_enter?: #OnEnter

	// Exit actions: run just before leaving this state on ANY outgoing transition.
	// Useful for cleanup that must happen regardless of which transition fires.
	on_exit?: [...#Action]

	// Outgoing transitions evaluated in descending priority order.  The first
	// transition whose trigger fires AND whose guard holds is taken.
	transitions?: [...#Transition]

	// Target-centric entry triggers: conditions from ANY other state that cause
	// the machine to jump directly into THIS state.  Evaluated concurrently with
	// all other states' outgoing transitions.
	//
	// Intended for global interrupt-style events such as emergency-stop signals
	// or supervisor commands that must preempt the current state regardless of
	// where the machine is.
	//
	// from: restricts which source states this trigger applies from; omit for any.
	entry_triggers?: [...{
		trigger:   #TriggerExpr
		from?:     [...string]  // source state IDs; omit = fires from any state
		priority?: int & >=0
		actions?:  [...#Action]
	}]

	// Fault-tolerance policy for nodes running in this state.
	error_policy?: #ErrorPolicy

	// Stuck-state detection; fires if the machine remains in this state too long.
	timeout?: #Timeout
}

// --- State Machine ----------------------------------------------------------

// Groups a set of graph nodes into sequenced execution phases and declares the
// transition rules between them.  Nodes NOT referenced by any state run
// unconditionally alongside the state machine, as in a plain dataflow graph.
//
// State IDs are automatically derived from the struct key via the pattern
// constraint [ID=string]: no manual bookkeeping is required, and references
// like `states.<key>.id` are always compile-time validated.
#StateMachine: {
	id:           string
	name?:        string
	description?: string

	// The state entered immediately when the machine starts.  No trigger is
	// required; the machine transitions here as part of initialisation.
	//
	// Use a CUE path expression for compile-time validation:
	//   initial_state: states.move_arm.id   // caught if "move_arm" is misspelled
	initial_state: string

	// All states keyed by a short identifier.
	// The [ID=string] pattern automatically injects `id: ID` into each state,
	// enabling `states.<key>.id` references without any manual bookkeeping.
	states: [ID=string]: #State & {id: ID}

	// Mutable key-value store shared across all states.
	// Values here are the INITIAL values; actions may update them at runtime.
	variables?: [string]: #EnvValue

	// Behaviour when the machine reaches a terminal state (a state with no
	// outgoing transitions and no timeout).
	on_complete?: {
		loop?:    bool | *false  // if true, restart the machine from initial_state
		actions?: [...#Action]
	}

	// Hard upper bound on total machine runtime.  If this fires before the
	// machine reaches a terminal state, it aborts and optionally transitions
	// to a cleanup/abort state.
	timeout?: {
		duration:       #Duration
		transition_to?: string      // optional cleanup state
		actions?:       [...#Action]
	}
}

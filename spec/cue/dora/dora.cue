// Package dora defines the schema for a dora-rs dataflow graph: a set of
// communicating nodes optionally grouped into execution phases by state machines.
//
// It extends graph_core.#Node with execution, source, I/O, and runtime details,
// and re-exports the state_machine package types so callers only need one import.
package dora

import (
	"waddlelabs.ai/wafl/cue/graph_core"
	sm "waddlelabs.ai/wafl/cue/state_machine"
)

// --- Re-exports -------------------------------------------------------------
// Types from the state_machine package are surfaced directly in this package
// so that files using `package dora` need no additional imports.

#EnvValue:          sm.#EnvValue
#TimeUnit:          sm.#TimeUnit
#Duration:          sm.#Duration
#CompareOp:         sm.#CompareOp
#VariableCondition: sm.#VariableCondition
#EventCondition:    sm.#EventCondition
#TriggerExpr:       sm.#TriggerExpr
#SetVariableAction: sm.#SetVariableAction
#EmitEventAction:   sm.#EmitEventAction
#LogAction:              sm.#LogAction
#CaptureVariableAction: sm.#CaptureVariableAction
#CaptureInputAction:    sm.#CaptureInputAction
#Action:                sm.#Action
#OnEnter:           sm.#OnEnter
#Transition:        sm.#Transition
#ErrorPolicy:       sm.#ErrorPolicy
#Timeout:           sm.#Timeout
#State:             sm.#State
#StateMachine:      sm.#StateMachine

// --- Restart Policy ---------------------------------------------------------

// Controls whether the runtime restarts a node after it exits.
//   "never"      – default; once a node exits it stays stopped
//   "on-failure" – restart only when the node exits with a non-zero status
//   "always"     – restart unconditionally (useful for long-lived services)
#RestartPolicy: "never" | "on-failure" | "always"

// --- Input ------------------------------------------------------------------

// A node input can be a bare source reference string or an object that also
// configures the internal queue used to buffer incoming messages.
//
// Source reference formats:
//   "node-id/output_name"     – subscribe to a specific output port
//   "dora/timer/millis/<N>"   – built-in periodic tick every N ms
//   "dora/timer/secs/<N>"     – built-in periodic tick every N seconds
//   "dora/random"             – built-in stream of random bytes (for testing)
#Input: string | {
	source:      string
	queue_size?: uint & >=0  // maximum messages buffered before backpressure
}

// --- Python Source ----------------------------------------------------------

// A Python operator source can be a bare module path string, or an object that
// also selects the Conda environment to activate before running the operator.
#PythonSource: string | {
	source:     string
	conda_env?: string
}

// --- Operator Definitions ---------------------------------------------------

// A single in-process operator used via the `operator` field.
// Operators run inside the node's host process rather than as a subprocess.
#SingleOperatorDefinition: {
	id?:             string
	name?:           string
	description?:    string
	inputs?: [string]:  #Input
	outputs?: [...string]
	build?:          string
	send_stdout_as?: string
	python?:         #PythonSource
	shared_library?: string
	wasm?:           string
}

// An operator entry used inside the `operators` runtime-node list.
// The `id` field is required when a runtime node hosts multiple operators.
#OperatorDefinition: {
	id: string
	name?:           string
	description?:    string
	inputs?: [string]:  #Input
	outputs?: [...string]
	build?:          string
	send_stdout_as?: string
	python?:         #PythonSource
	shared_library?: string
	wasm?:           string
}

// A runtime node hosts multiple operators in a single shared process.
// Use this when operators need microsecond-latency in-process message exchange.
#RuntimeNode: {
	operators: [...#OperatorDefinition]
}

// --- Deploy -----------------------------------------------------------------

// Unstable: deployment hints for remote or containerised execution backends.
#Deploy: {
	machine?:     string  // target machine label
	working_dir?: string  // working directory on the target machine
}

// --- Node -------------------------------------------------------------------

// A node is the fundamental computational unit in a dora graph.
// It extends graph_core.#Node with execution, source, I/O, and runtime details.
//
// Execution modes (choose one):
//   path + args        – run an executable or script as a subprocess
//   git + path         – clone a repo and run an executable from it
//   operator           – run a single in-process operator (no subprocess)
//   operators          – run multiple operators in one shared process
//
// I/O wiring:
//   inputs  – map from port name to source reference ("node-id/output" or built-in)
//   outputs – list of output port names this node produces
#Node: graph_core.#Node & {
	// Unique identifier within the graph (required).
	id: string

	// Human-readable metadata.
	name?:        string
	description?: string

	// --- Executable ----------------------------------------------------------

	// Executable to launch for this node.
	// Special values: "dynamic" (loaded at runtime), "shell" (run args as shell).
	// Omit when using `operator` / `operators` instead.
	path?: string

	// Additional CLI arguments forwarded to the node process.
	// For Python nodes: path to the script, e.g. "vision_detector.py".
	args?: string

	// Shell commands executed once before the node starts (multi-line supported).
	// Typical use: pip installs, compilation, or one-time initialisation.
	build?: string

	// --- Git Source ----------------------------------------------------------
	// Clone a remote repository and use it as the node source.
	// Exactly one of branch, tag, or rev should accompany a git URL.

	git?:    string  // remote repository URL
	branch?: string  // checkout this branch  (only with git)
	tag?:    string  // checkout this tag     (only with git)
	rev?:    string  // checkout this commit  (only with git)

	// --- I/O -----------------------------------------------------------------

	// Named input ports consumed by this node.
	// Values are source references: "node-id/output" or a dora built-in.
	inputs?: [string]: #Input

	// Names of the output ports this node produces.
	// Consumers reference these as "<this-node-id>/<output-name>".
	outputs?: [...string]

	// --- Environment ---------------------------------------------------------

	// Key-value pairs injected into the node process environment at startup.
	env?: [string]: #EnvValue

	// --- Operator Mode -------------------------------------------------------

	// Use `operator` for a single in-process operator instead of a subprocess.
	// Mutually exclusive with `operators` and should not be combined with `path`.
	operator?: #SingleOperatorDefinition

	// Use `operators` for a runtime node hosting multiple operators in one process.
	// Mutually exclusive with `operator`.
	operators?: #RuntimeNode

	// --- Advanced ------------------------------------------------------------

	// Controls whether (and when) the runtime restarts this node after exit.
	// Default: "never".
	restart_policy?: #RestartPolicy | *"never"

	// Forward this node's stdout to a named output port instead of the console.
	// Useful for nodes that produce structured output but lack native port support.
	send_stdout_as?: string

	// Unstable: deployment target override for this specific node.
	_unstable_deploy?: #Deploy
}

// --- Graph ------------------------------------------------------------------

// Top-level configuration for a dora dataflow graph.
// Combines a flat list of nodes with optional state machines that sequence
// those nodes into discrete execution phases.
//
// Nodes referenced by at least one state machine are managed by that machine
// (activated/suspended per state).  Nodes not referenced by any state machine
// run unconditionally as in a plain dataflow graph.
#Graph: {
	// Global environment variables applied to every node.
	// Node-level env values override these for keys that appear in both.
	env?: [string]: #EnvValue

	// The complete list of nodes in the graph.
	// State machine `nodes` fields reference these by ID.
	nodes: [...#Node]

	// Optional state machines that partition nodes into sequenced phases.
	state_machines?: [...sm.#StateMachine]

	// Internal: dataflow transport configuration (not typically user-facing).
	communication?: _

	// Unstable: global deployment target override (applies to all nodes).
	_unstable_deploy?: #Deploy

	// Unstable: debug features.
	_unstable_debug?: {
		// Mirror all messages to Zenoh for external inspection (performance impact).
		publish_all_messages_to_zenoh?: bool | *false
	}
}

// --- Top-level Fields -------------------------------------------------------
// These allow files in this package to declare a graph as a flat list of nodes
// and state machines at the top level, without wrapping them in a #Graph struct.

// Top-level nodes list.
nodes: [...#Node]

// Top-level state machines list.
state_machines?: [...sm.#StateMachine]

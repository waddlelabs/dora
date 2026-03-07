{
    #EnvValue: string | int | number | bool
    #TimeUnit: "ns" | "us" | "ms" | "s" | "min"
    #Duration: {
        value: >0
        unit:  "ns" | "us" | "ms" | "s" | "min"
    }
    #CompareOp: "==" | "!=" | "<" | "<=" | ">" | ">=" | "contains" | "matches"
    #VariableCondition: {
        variable: string
        op:       "==" | "!=" | "<" | "<=" | ">" | ">=" | "contains" | "matches"
        value:    string | int | number | bool
    }
    #EventCondition: {
        source:  string
        filter?: string
    }
    #TriggerExpr: {
        timer: {
            value: >0
            unit:  "ns" | "us" | "ms" | "s" | "min"
        }
    } | {
        event: {
            source:  string
            filter?: string
        }
    } | {
        variable: {
            variable: string
            op:       "==" | "!=" | "<" | "<=" | ">" | ">=" | "contains" | "matches"
            value:    string | int | number | bool
        }
    } | {
        completion: string
    } | {
        all: []
    } | {
        any: []
    }
    #SetVariableAction: {
        set_variable: {
            name:  string
            value: string | int | number | bool
        }
    }
    #EmitEventAction: {
        emit_event: {
            topic:    string
            payload?: _
        }
    }
    #LogAction: {
        log: string
    }
    #Action: {
        set_variable: {
            name:  string
            value: string | int | number | bool
        }
    } | {
        emit_event: {
            topic:    string
            payload?: _
        }
    } | {
        log: string
    }
    #OnEnter: {
        // Pause for this duration after entering the state and before activating
        // the state's nodes.  Useful when hardware needs time to initialise.
        delay?: {
            value: >0
            unit:  "ns" | "us" | "ms" | "s" | "min"
        }

        // Ordered list of side effects to run on entry (after any delay).
        actions?: []

        // Variables to reset to their declared initial values (#StateMachine.variables)
        // before entry actions run.  Useful for clearing per-state counters.
        reset_vars?: []
    }
    #Transition: {
        // Target state ID.  Prefer CUE path expressions for compile-time validation:
        //   to: states.pick_rope.id   // typos in "pick_rope" are caught at eval time
        to: string

        // Condition(s) that must hold for this transition to become active.
        trigger: {
            timer: {
                value: >0
                unit:  "ns" | "us" | "ms" | "s" | "min"
            }
        } | {
            event: {
                source:  string
                filter?: string
            }
        } | {
            variable: {
                variable: string
                op:       "==" | "!=" | "<" | "<=" | ">" | ">=" | "contains" | "matches"
                value:    string | int | number | bool
            }
        } | {
            completion: string
        } | {
            all: []
        } | {
            any: []
        }

        // Optional secondary guard evaluated at fire time.  Useful for sharing a
        // trigger between success and failure paths (e.g. same event, different
        // variable value).  The guard is an additional AND condition on top of the trigger.
        guard?: {
            variable: string
            op:       "==" | "!=" | "<" | "<=" | ">" | ">=" | "contains" | "matches"
            value:    string | int | number | bool
        }

        // Evaluation priority.  Higher values are checked first; ties broken by
        // declaration order.  Default: 0.
        priority?: int & >=0

        // Side effects executed just before the target state's on_enter hook fires.
        actions?: []
    }
    #ErrorPolicy: {
        // Retry by restarting the state's nodes, up to max_attempts times.
        // Retries reset the state (re-running on_enter) but do not re-evaluate entry
        // triggers; the machine stays in this state between attempts.
        retry?: {
            max_attempts: int & >=1
            backoff?: {
                value: >0
                unit:  "ns" | "us" | "ms" | "s" | "min"
            }
        }

        // After retries are exhausted (or immediately if retry is absent), transition
        // to this state.  Typically a dedicated error-recovery state.
        transition_to?: string

        // Additional side effects executed on error, before any retry or transition.
        actions?: []
    }
    #Timeout: {
        duration: {
            value: >0
            unit:  "ns" | "us" | "ms" | "s" | "min"
        }

        // Recovery state to enter when the timeout fires.  If omitted and no
        // error_policy.transition_to is set, the machine halts with an error.
        transition_to?: string

        // Side effects executed when the timeout fires, before transitioning.
        actions?: []
    }
    #State: {
        id:           string
        name?:        string
        description?: string

        // IDs of nodes (from the enclosing graph's node list) that are active while
        // the machine is in this state.  All nodes not listed here are suspended.
        nodes: []

        // Entry hook: runs when this state is entered, before nodes are activated.
        on_enter?: {
            // Pause for this duration after entering the state and before activating
            // the state's nodes.  Useful when hardware needs time to initialise.
            delay?: {
                value: >0
                unit:  "ns" | "us" | "ms" | "s" | "min"
            }

            // Ordered list of side effects to run on entry (after any delay).
            actions?: []

            // Variables to reset to their declared initial values (#StateMachine.variables)
            // before entry actions run.  Useful for clearing per-state counters.
            reset_vars?: []
        }

        // Exit actions: run just before leaving this state on ANY outgoing transition.
        // Useful for cleanup that must happen regardless of which transition fires.
        on_exit?: []

        // Outgoing transitions evaluated in descending priority order.  The first
        // transition whose trigger fires AND whose guard holds is taken.
        transitions?: []

        // Target-centric entry triggers: conditions from ANY other state that cause
        // the machine to jump directly into THIS state.  Evaluated concurrently with
        // all other states' outgoing transitions.
        //
        // Intended for global interrupt-style events such as emergency-stop signals
        // or supervisor commands that must preempt the current state regardless of
        // where the machine is.
        //
        // from: restricts which source states this trigger applies from; omit for any.
        entry_triggers?: []

        // Fault-tolerance policy for nodes running in this state.
        error_policy?: {
            // Retry by restarting the state's nodes, up to max_attempts times.
            // Retries reset the state (re-running on_enter) but do not re-evaluate entry
            // triggers; the machine stays in this state between attempts.
            retry?: {
                max_attempts: int & >=1
                backoff?: {
                    value: >0
                    unit:  "ns" | "us" | "ms" | "s" | "min"
                }
            }

            // After retries are exhausted (or immediately if retry is absent), transition
            // to this state.  Typically a dedicated error-recovery state.
            transition_to?: string

            // Additional side effects executed on error, before any retry or transition.
            actions?: []
        }

        // Stuck-state detection; fires if the machine remains in this state too long.
        timeout?: {
            duration: {
                value: >0
                unit:  "ns" | "us" | "ms" | "s" | "min"
            }

            // Recovery state to enter when the timeout fires.  If omitted and no
            // error_policy.transition_to is set, the machine halts with an error.
            transition_to?: string

            // Side effects executed when the timeout fires, before transitioning.
            actions?: []
        }
    }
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
        states: {}

        // Mutable key-value store shared across all states.
        // Values here are the INITIAL values; actions may update them at runtime.
        variables?: {}

        // Behaviour when the machine reaches a terminal state (a state with no
        // outgoing transitions and no timeout).
        on_complete?: {
            loop?: false
            actions?: []
        }

        // Hard upper bound on total machine runtime.  If this fires before the
        // machine reaches a terminal state, it aborts and optionally transitions
        // to a cleanup/abort state.
        timeout?: {
            duration: {
                value: >0
                unit:  "ns" | "us" | "ms" | "s" | "min"
            }
            transition_to?: string
            actions?: []
        }
    }

    // Controls whether the runtime restarts a node after it exits.
    //   "never"      – default; once a node exits it stays stopped
    //   "on-failure" – restart only when the node exits with a non-zero status
    //   "always"     – restart unconditionally (useful for long-lived services)
    #RestartPolicy: "never" | "on-failure" | "always"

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
        queue_size?: int & >=0
    }

    // A Python operator source can be a bare module path string, or an object that
    // also selects the Conda environment to activate before running the operator.
    #PythonSource: string | {
        source:     string
        conda_env?: string
    }

    // A single in-process operator used via the `operator` field.
    // Operators run inside the node's host process rather than as a subprocess.
    #SingleOperatorDefinition: {
        id?:          string
        name?:        string
        description?: string
        inputs?: {}
        outputs?: []
        build?:          string
        send_stdout_as?: string
        python?: string | {
            source:     string
            conda_env?: string
        }
        shared_library?: string
        wasm?:           string
    }

    // An operator entry used inside the `operators` runtime-node list.
    // The `id` field is required when a runtime node hosts multiple operators.
    #OperatorDefinition: {
        id:           string
        name?:        string
        description?: string
        inputs?: {}
        outputs?: []
        build?:          string
        send_stdout_as?: string
        python?: string | {
            source:     string
            conda_env?: string
        }
        shared_library?: string
        wasm?:           string
    }

    // A runtime node hosts multiple operators in a single shared process.
    // Use this when operators need microsecond-latency in-process message exchange.
    #RuntimeNode: {
        operators: []
    }

    // Unstable: deployment hints for remote or containerised execution backends.
    #Deploy: {
        machine?:     string
        working_dir?: string
    }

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
    #Node: {
        // Unique identifier within the graph (required).
        id: string

        // Human-readable metadata.
        name?:        string
        description?: string

        // Executable to launch for this node.
        // Special values: "dynamic" (loaded at runtime), "shell" (run args as shell).
        // Omit when using `operator` / `operators` instead.
        path?: string

        // Additional CLI arguments forwarded to the node process.
        // For Python nodes: path to the script, e.g. "vision_detector.py".
        args?: string

        // Shell commands executed once before the node starts (multi-line supported).
        // Typical use: pip installs, compilation, or one-time initialisation.
        build?:  string
        git?:    string
        branch?: string
        tag?:    string
        rev?:    string

        // Named input ports consumed by this node.
        // Values are source references: "node-id/output" or a dora built-in.
        inputs?: {}

        // Names of the output ports this node produces.
        // Consumers reference these as "<this-node-id>/<output-name>".
        outputs?: []

        // Key-value pairs injected into the node process environment at startup.
        env?: {}

        // Use `operator` for a single in-process operator instead of a subprocess.
        // Mutually exclusive with `operators` and should not be combined with `path`.
        operator?: {
            id?:          string
            name?:        string
            description?: string
            inputs?: {}
            outputs?: []
            build?:          string
            send_stdout_as?: string
            python?: string | {
                source:     string
                conda_env?: string
            }
            shared_library?: string
            wasm?:           string
        }

        // Use `operators` for a runtime node hosting multiple operators in one process.
        // Mutually exclusive with `operator`.
        operators?: {
            operators: []
        }

        // Controls whether (and when) the runtime restarts this node after exit.
        // Default: "never".
        restart_policy?: "never"

        // Forward this node's stdout to a named output port instead of the console.
        // Useful for nodes that produce structured output but lack native port support.
        send_stdout_as?: string
    }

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
        env?: {}

        // The complete list of nodes in the graph.
        // State machine `nodes` fields reference these by ID.
        nodes: []

        // Optional state machines that partition nodes into sequenced phases.
        state_machines?: []

        // Internal: dataflow transport configuration (not typically user-facing).
        communication?: _
    }

    // Top-level nodes list.
    nodes: []

    // Top-level state machines list.
    state_machines?: []
}

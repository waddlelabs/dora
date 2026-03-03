# State Machines

Dora state machines extend the dataflow model with **stateful sequencing**: nodes are
grouped into *states*, and the daemon transitions between states based on triggers
(events, timers, variable conditions, node completions). Only nodes belonging to the
current state are running — nodes are spawned on state entry and stopped on state exit.

This enables use cases like sequential robot tasks, multi-phase pipelines, and
fault-tolerant workflows where only a subset of nodes should be active at any time.

## Quick start

Add a `state_machines` section to your existing `dataflow.yaml`:

```yaml
state_machines:
  - id: my-pipeline
    initial_state: collect
    states:
      collect:
        id: collect
        nodes: [sensor]
        transitions:
          - to: process
            trigger:
              completion: sensor
      process:
        id: process
        nodes: [analyzer]
        transitions:
          - to: done
            trigger:
              completion: analyzer
      done:
        id: done
        nodes: []

nodes:
  - id: sensor
    path: sensor.py
    outputs: [measurement]
  - id: analyzer
    path: analyzer.py
    inputs:
      tick: dora/timer/millis/500
    outputs: [result]
```

When this dataflow starts:
1. Only `sensor` is spawned (it belongs to the initial state `collect`).
2. When `sensor` exits, the `completion: sensor` trigger fires.
3. The daemon stops `sensor` and spawns `analyzer` (transition to `process`).
4. When `analyzer` exits, the machine reaches `done` — a terminal state with no nodes.

Nodes **not** listed in any state machine run for the entire dataflow lifetime, as usual.

---

## YAML schema reference

### Top level

The `state_machines` field is an optional list on the `Descriptor`:

```yaml
state_machines:       # Optional. Omit for plain dataflows.
  - id: string                # Required. Unique identifier.
    name: string              # Optional. Human-readable name.
    description: string       # Optional.
    initial_state: string     # Required. Must match a key in `states`.
    states: { ... }           # Required. Map of state ID → StateDescriptor.
    variables: { ... }        # Optional. Initial variable store.
    on_complete: { ... }      # Optional. Terminal-state behaviour.
    timeout: { ... }          # Optional. Machine-level timeout.

nodes:
  - id: ...  # Regular node definitions (unchanged).
```

All nodes referenced in `states[*].nodes` must be defined in the top-level `nodes`
list. A node may appear in multiple states (e.g., a camera shared across states), but
a node may only be managed by **one** state machine.

### `StateDescriptor`

```yaml
states:
  my_state:
    id: my_state              # Required. Must match the map key.
    name: string              # Optional. Human-readable label.
    description: string       # Optional.
    nodes: [node-a, node-b]   # Required. Node IDs active in this state.
    on_enter:                  # Optional. Entry hook.
      delay: { value: 200, unit: ms }      # Optional. Pause before spawning.
      actions: [ ... ]                      # Optional. Actions to run on entry.
      reset_vars: [retry_count]            # Optional. Reset these vars to initial values.
    on_exit:                   # Optional. List of actions run before leaving.
      - log: "Leaving my_state"
    transitions: [ ... ]       # Optional. Outgoing transitions.
    entry_triggers: [ ... ]    # Optional. Target-centric entry triggers.
    error_policy: { ... }      # Optional. Fault-tolerance policy.
    timeout: { ... }           # Optional. Stuck-state timeout.
```

A state with no `transitions` and no `entry_triggers` on other states pointing to it
is effectively a terminal state.

### `TransitionDescriptor`

Transitions are evaluated when events arrive. They are checked in descending
`priority` order; the first match wins.

```yaml
transitions:
  - to: next_state          # Required. Target state ID.
    trigger: { ... }        # Required. TriggerExpr (see below).
    guard:                   # Optional. Variable condition that must also hold.
      variable: retry_count
      op: "<"
      value: 3
    priority: 10             # Optional. Higher = checked first. Default: 0.
    actions:                 # Optional. Side effects on transition.
      - log: "Transitioning to next_state"
      - set_variable:
          name: step
          value: 2
```

### `TriggerExpr`

A trigger expression describes **when** a transition fires. It is written as a
single-key YAML map. Six variants are supported:

#### `timer` — Elapsed time

Fires once the machine has been in the current state for at least the given duration.

```yaml
trigger:
  timer:
    value: 5
    unit: s
```

Supported time units: `ns`, `us`, `ms`, `s`, `min`.

#### `event` — Node output

Fires when a node publishes output on a matching topic.

```yaml
trigger:
  event:
    source: sensor/measurement       # "node-id/output-name" or just "node-id"
    filter: "$.temperature > 100"    # Optional. Payload filter expression.
```

The `filter` field enables inspecting the Arrow payload. Filter expressions use
JSONPath-like syntax (`$.field == value`) and are evaluated by dedicated filter-watcher
tasks.

#### `variable` — Variable condition

Fires when a state machine variable satisfies the given condition.

```yaml
trigger:
  variable:
    variable: retry_count
    op: ">="
    value: 3
```

Operators: `==`, `!=`, `<`, `<=`, `>`, `>=`, `contains`, `matches`.

- Numeric operators coerce both sides to `f64` when possible.
- `contains` checks whether the left string contains the right as a substring.
- `matches` treats the right side as a regex pattern.

Variable values can be `bool`, integer, float, or string (`EnvValue`).

#### `completion` — Node exit

Fires when the named node completes (exits its process).

```yaml
trigger:
  completion: robot-arm
```

#### `all` — AND combinator

Fires when **every** child trigger has fired. Child triggers can fire at different
times — the evaluator tracks partial satisfaction and resets on state entry.

```yaml
trigger:
  all:
    - completion: robot-arm
    - event:
        source: vision/detection_status
        filter: "$.arm_at_target == true"
```

#### `any` — OR combinator

Fires when **any** child trigger fires.

```yaml
trigger:
  any:
    - completion: analyzer
    - timer:
        value: 10
        unit: s
```

Combinators can be nested arbitrarily:

```yaml
trigger:
  all:
    - any:
        - completion: node-a
        - completion: node-b
    - timer:
        value: 5
        unit: s
```

### `SmAction`

Actions are side effects that run on state entry, exit, or transitions.

#### `log`

Emits a log message at INFO level.

```yaml
- log: "Entering error recovery"
```

#### `set_variable`

Updates a state machine variable.

```yaml
- set_variable:
    name: retry_count
    value: 0
```

#### `emit_event`

Publishes an event to the dataflow bus. Other nodes can subscribe to it, and other
state machine triggers can react to it.

```yaml
- emit_event:
    topic: system/task_complete
    payload:                      # Optional. Arbitrary JSON.
      success: true
      reason: "completed normally"
```

#### `capture_variable`

Extracts a scalar from the triggering event's data into an SM variable. Only works
on transition `actions` (exit/entry actions have no event context).

JSON paths: `$[0]`, `$.field`, `$.nested[2].name`. The runtime tries JSON first,
then falls back to Arrow deserialization.

```yaml
- capture_variable:
    name: camera_index      # target SM variable
    from: "$[0]"            # extract first element
```

Arrow arrays are supported: `$[0]` extracts the first element and auto-converts it
to an EnvValue (int64 → integer, float64 → float, utf8 → string, bool → bool).

#### `capture_input`

Stashes the triggering event's full data buffer (Arrow or JSON) and replays it as a
`NodeEvent::Input` to nodes spawned in the target state. This is the store-and-forward
mechanism for passing data across state transitions.

```yaml
- capture_input:
    input_id: camera_index  # input ID that receiving nodes will see
```

Use case: a probe node outputs a camera index, then a transition fires and the webcam
node in the next state receives that index as an input on startup.

### `VariableCondition` (guards)

A guard is an additional condition on a transition. Even if the trigger fires, the
transition only executes if the guard also evaluates to true.

```yaml
guard:
  variable: retry_count
  op: "<"
  value: 3
```

This is the same structure used in `variable` triggers.

### `EntryTrigger`

Entry triggers are **target-centric**: they live on the destination state and pull the
machine into that state from elsewhere. Typical use case: emergency stop.

```yaml
entry_triggers:
  - trigger:
      event:
        source: system/emergency_stop
    from: [collect, process, report]    # Optional. Restrict source states.
    priority: 100                       # Evaluated before regular transitions.
    actions:
      - log: "E-STOP received"
```

If `from` is omitted, the entry trigger applies from any state.

### `ErrorPolicy`

Defines fault-tolerance for nodes in a state. When a node fails:

1. If `retry` is set and attempts remain, the node is respawned after `backoff`.
2. If retries are exhausted (or no retry configured) and `transition_to` is set, the
   machine transitions to that state.
3. `actions` run on the first error occurrence.

```yaml
error_policy:
  retry:
    max_attempts: 3
    backoff:
      value: 1
      unit: s
  transition_to: error_recovery
  actions:
    - log: "Node failed, attempting recovery"
```

### `SmTimeout`

Detects stuck states or machines. Can be set at both state and machine level.

```yaml
# State-level timeout
timeout:
  duration:
    value: 30
    unit: s
  transition_to: error_recovery
  actions:
    - log: "State timed out"

# Machine-level timeout (on the state machine itself)
timeout:
  duration:
    value: 10
    unit: min
  transition_to: error_recovery
  actions:
    - log: "Machine timed out"
```

### `OnComplete`

Controls what happens when the machine reaches a terminal state (a state with no
outgoing transitions).

```yaml
on_complete:
  loop: true           # Restart from initial_state. Default: false.
  actions:
    - log: "Pipeline cycle complete"
    - emit_event:
        topic: system/cycle_done
```

### Variables

Variables are typed values (`bool`, `integer`, `float`, or `string`) stored in a
mutable map that persists across state transitions within a machine.

```yaml
variables:
  retry_count: 0
  batch_ready: false
  status: "idle"
  threshold: 0.95
```

Variables can be:
- **Read** in `variable` triggers and `guard` conditions.
- **Written** via `set_variable` actions or `capture_variable` actions.
- **Reset** via `on_enter.reset_vars` (restores to the initial value defined here).
- **Injected** into node environments as `SM_<UPPER_NAME>` env vars at spawn time.

### Variable injection into node environment

When a node is spawned by a state machine transition, all current SM variables are
injected into its process environment as `SM_<UPPER_NAME>` env vars. For example:

```yaml
variables:
  camera_index: 2
  mode: "fast"
```

Spawned nodes will see:
- `SM_CAMERA_INDEX=2`
- `SM_MODE=fast`

This allows nodes to read SM state without needing a special input wiring.

---

## How it works

### Architecture

The daemon processes state machines alongside normal dataflow execution:

1. **Startup**: All node routing (mappings, timers, open inputs) is precomputed for
   every node across all states. Only nodes in each machine's `initial_state` are
   actually spawned. Non-SM-managed nodes start as usual.

2. **Event loop**: Every node output and node completion event is fed to the state
   machine manager. The manager evaluates triggers against the current state's
   transitions.

3. **Transition**: When a trigger fires (and its optional guard passes), the daemon:
   - Runs the old state's `on_exit` actions
   - Runs the transition's `actions` (with event data context for `capture_variable`/`capture_input`)
   - Stops nodes in the old state that aren't in the new state
   - Waits for `on_enter.delay` (if any)
   - Resets `on_enter.reset_vars` to initial values
   - Runs the new state's `on_enter.actions`
   - Spawns nodes in the new state (with SM variables injected as `SM_*` env vars)
   - Replays any captured inputs to newly spawned nodes

4. **Timers**: A periodic check (100ms) evaluates timer-based triggers and timeouts.

5. **Terminal state**: When a state with no outgoing transitions is reached, the
   machine consults `on_complete`. If `loop: true`, it restarts from `initial_state`.
   Otherwise, the machine stops. Non-SM-managed nodes continue running.

### Constraints

- All nodes managed by a single state machine must be on the **same daemon** (no
  cross-daemon state machines in v1).
- A node can be managed by at most **one** state machine.
- Nodes shared across states (e.g., a camera in multiple states) are only
  stopped/started when moving between states that differ in that node.
- Entry trigger `priority` values are evaluated alongside regular transition
  priorities. Use high values (e.g., 100) for emergency stops.

### Backward compatibility

The `state_machines` field is optional. Existing dataflows without it work exactly as
before — all nodes start together and run until completion.

---

## Complete example

See [`examples/state-machines/`](../examples/state-machines/) for a vision-based
example that searches for objects in two phases using a webcam and YOLO. It
demonstrates timer, event, and completion triggers, guards, all three action types,
entry/exit hooks, error policies, entry triggers, timeouts, and on-complete handling.

Run it with a camera:

```bash
cd examples/state-machines
pip install -r requirements.txt
dora up && dora start dataflow.yaml
```

Or without hardware (`SIMULATE=1` generates synthetic frames and detections):

```bash
SIMULATE=1 dora start dataflow.yaml
```

---

## Validation

The descriptor validator checks:

- `initial_state` exists in `states`
- All `transition.to` targets reference existing states
- All `error_policy.transition_to` and `timeout.transition_to` targets exist
- All node IDs in `state.nodes` exist in the top-level `nodes` list
- No node is managed by more than one state machine
- Variable references in guards/conditions exist in `variables`
- Event `source` fields reference valid `node-id/output-id` pairs
- `entry_triggers[].from` entries reference existing states
- `on_enter.reset_vars` reference existing variables

Validation errors are reported at dataflow load time, before any nodes are spawned.

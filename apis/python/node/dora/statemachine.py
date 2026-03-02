"""State machine abstraction for Dora robotics dataflows.

Provides State, Transition, and StateMachineOperator for building ordered,
sensor-driven execution pipelines on top of the Dora operator protocol.

Typical usage::

    from dora import DoraStatus
    from dora.statemachine import State, StateMachineOperator, Transition

    class Operator(StateMachineOperator):
        def __init__(self):
            super().__init__()
            self.add_state(State("idle", transitions=[
                Transition("start_cmd", "running",
                           condition=lambda e: e["value"][0].as_py() == "go"),
            ]))
            self.add_state(State("running", timeout_seconds=5.0, timeout_target="error"))
            self.add_state(State("error"))
            self.initial_state = "idle"
"""

from __future__ import annotations

import time
from dataclasses import dataclass, field
from typing import Callable


# ---------------------------------------------------------------------------
# Public data classes
# ---------------------------------------------------------------------------

@dataclass
class Transition:
    """Describes an edge in the state graph.

    Args:
        trigger: Input id that may fire this transition.  Use ``"*"`` to match
            any input id.
        target: Name of the state to transition into.
        condition: Optional predicate ``(dora_event) -> bool``.  When *None*
            the transition fires on trigger match alone.
        action: Optional callback ``(dora_event, send_output) -> None`` invoked
            *before* the state change (inside the old state).
    """

    trigger: str
    target: str
    condition: Callable[[dict], bool] | None = None
    action: Callable[[dict, object], None] | None = None


@dataclass
class State:
    """A node in the state graph.

    Args:
        name: Unique state identifier.
        transitions: Ordered list of outgoing transitions checked on every
            matching input event.
        on_enter: Callback ``(dora_event, send_output) -> None`` called when
            the machine enters this state.  *dora_event* is the event that
            triggered the transition (or ``None`` at boot).
        on_exit: Callback ``(dora_event, send_output) -> None`` called just
            before leaving this state.
        timeout_seconds: If set, after this many seconds without a successful
            transition a ``__timeout__`` pseudo-event is synthesised and
            dispatched.  Requires a timer input wired in the YAML (see
            ``StateMachineOperator.TICK_INPUT_ID``).
        timeout_target: State to enter on timeout.  When *None* the
            ``__timeout__`` event is only dispatched to the normal transition
            list (so you can add a ``Transition("__timeout__", …)`` yourself).
        max_retries: Maximum number of unmatched events before exhaustion.
            0 means unlimited retries.
        retry_target: State to enter when ``max_retries`` is exhausted.
            Falls back to ``"error"`` if that state exists, otherwise a
            ``RuntimeError`` is raised.
    """

    name: str
    transitions: list[Transition] = field(default_factory=list)
    on_enter: Callable | None = None
    on_exit: Callable | None = None
    timeout_seconds: float | None = None
    timeout_target: str | None = None
    max_retries: int = 0
    retry_target: str | None = None


# ---------------------------------------------------------------------------
# StateMachineOperator
# ---------------------------------------------------------------------------

class StateMachineOperator:
    """Base class for Dora operators implemented as state machines.

    Subclass this, name your concrete class ``Operator`` (required by the Dora
    runtime), register states in ``__init__``, and set ``self.initial_state``.
    The Dora runtime will call ``on_event`` for every incoming event.

    Timer support
    ~~~~~~~~~~~~~
    Wire a Dora built-in timer to the input named ``TICK_INPUT_ID`` (default
    ``"tick"``) in your YAML::

        inputs:
          tick: dora/timer/millis/100

    The machine uses ``time.monotonic()`` for elapsed measurement; timeout
    resolution equals the timer interval.

    Broadcast outputs
    ~~~~~~~~~~~~~~~~~
    On every state entry the machine attempts to send three standard outputs:

    * ``current_state``  – ``pa.array([state_name])``
    * ``state_status``   – struct array with state, prev_state, retry_count,
      elapsed_seconds
    * ``state_error``    – ``pa.array([message])`` on errors only

    These outputs may be unwired without causing failures.
    """

    TICK_INPUT_ID: str = "tick"

    def __init__(self) -> None:
        self._states: dict[str, State] = {}
        self._current_state: str | None = None
        self._prev_state: str | None = None
        self._initial_state: str | None = None
        self._state_entered_at: float = 0.0
        self._retry_count: int = 0
        self._started: bool = False

    # ------------------------------------------------------------------
    # Builder API
    # ------------------------------------------------------------------

    def add_state(self, state: State) -> "StateMachineOperator":
        """Register *state* with the machine.  Returns *self* for chaining."""
        if state.name in self._states:
            raise ValueError(f"State '{state.name}' already registered")
        self._states[state.name] = state
        return self

    def add_transition(self, from_state: str, transition: Transition) -> "StateMachineOperator":
        """Append *transition* to an already-registered state.  Returns *self*."""
        if from_state not in self._states:
            raise ValueError(f"Unknown state '{from_state}'")
        self._states[from_state].transitions.append(transition)
        return self

    @property
    def initial_state(self) -> str | None:
        """The state the machine boots into."""
        return self._initial_state

    @initial_state.setter
    def initial_state(self, name: str) -> None:
        if name not in self._states:
            raise ValueError(f"Cannot set initial state: '{name}' not registered")
        self._initial_state = name

    # ------------------------------------------------------------------
    # Query helpers
    # ------------------------------------------------------------------

    @property
    def current_state_name(self) -> str | None:
        """Name of the active state, or *None* before boot."""
        return self._current_state

    def is_in_state(self, name: str) -> bool:
        """Return *True* if the machine is currently in state *name*."""
        return self._current_state == name

    def elapsed_in_state(self) -> float:
        """Seconds elapsed since the current state was entered."""
        return time.monotonic() - self._state_entered_at

    # ------------------------------------------------------------------
    # Dora operator protocol
    # ------------------------------------------------------------------

    def on_event(self, dora_event: dict, send_output) -> object:
        """Dora operator entry point — called by the runtime for every event.

        Returns ``DoraStatus.STOP`` on a STOP event or when the machine enters
        a terminal state with no outgoing transitions and no timeout;
        otherwise ``DoraStatus.CONTINUE``.
        """
        # Import here to avoid a hard dependency at module import time (unit
        # tests can mock DoraStatus without installing the full dora package).
        try:
            from dora import DoraStatus
        except ImportError:  # pragma: no cover – only absent in unit tests
            class DoraStatus:  # type: ignore[no-redef]
                CONTINUE = "CONTINUE"
                STOP = "STOP"

        # ---- STOP event --------------------------------------------------
        if dora_event.get("type") == "STOP":
            if self._current_state is not None:
                self._call_hook(
                    self._states[self._current_state].on_exit,
                    dora_event,
                    send_output,
                )
            return DoraStatus.STOP

        # ---- Boot on first event -----------------------------------------
        # The triggering event is used only to initialise the machine; it is
        # NOT dispatched to the initial state's transitions.  This keeps the
        # semantics clean: boot is caused by the first event (e.g. a tick),
        # not by meaningful domain input.
        if not self._started:
            if self._initial_state is None:
                raise RuntimeError(
                    "StateMachineOperator: initial_state not set. "
                    "Call self.initial_state = '<name>' in __init__."
                )
            self._started = True
            self._enter_state(self._initial_state, dora_event, send_output)
            return DoraStatus.CONTINUE

        # ---- Only handle INPUT events from here on -----------------------
        if dora_event.get("type") != "INPUT":
            return DoraStatus.CONTINUE

        input_id: str = dora_event.get("id", "")
        current: State = self._states[self._current_state]

        # ---- Timeout check (triggered by tick events) --------------------
        if (
            input_id == self.TICK_INPUT_ID
            and current.timeout_seconds is not None
            and self.elapsed_in_state() >= current.timeout_seconds
        ):
            timeout_event = {**dora_event, "id": "__timeout__"}
            # Try Transition list first
            if self._try_transitions(current, timeout_event, send_output):
                return DoraStatus.CONTINUE
            # Fall back to timeout_target shorthand
            if current.timeout_target is not None:
                self._transition_to(current.timeout_target, timeout_event, send_output)
                return DoraStatus.CONTINUE
            # No handler — emit error
            self._emit_error(
                f"Timeout in state '{self._current_state}' with no handler",
                send_output,
            )
            if "error" in self._states:
                self._transition_to("error", dora_event, send_output)
            return DoraStatus.CONTINUE

        # ---- Normal transition scan --------------------------------------
        if self._try_transitions(current, dora_event, send_output):
            return DoraStatus.CONTINUE

        # ---- No transition matched — handle retries ----------------------
        if current.max_retries > 0:
            self._retry_count += 1
            if self._retry_count >= current.max_retries:
                target = current.retry_target
                if target is None:
                    if "error" in self._states:
                        target = "error"
                    else:
                        raise RuntimeError(
                            f"Retry exhaustion in state '{self._current_state}': "
                            "no retry_target and no 'error' state defined"
                        )
                self._emit_error(
                    f"Max retries ({current.max_retries}) exhausted in "
                    f"state '{self._current_state}'",
                    send_output,
                )
                self._transition_to(target, dora_event, send_output)

        return DoraStatus.CONTINUE

    # ------------------------------------------------------------------
    # Internal helpers
    # ------------------------------------------------------------------

    def _try_transitions(
        self, state: State, event: dict, send_output
    ) -> bool:
        """Scan *state*'s transitions for a match.  Return True if one fired."""
        input_id = event.get("id", "")
        for transition in state.transitions:
            if transition.trigger != "*" and transition.trigger != input_id:
                continue
            if transition.condition is not None and not transition.condition(event):
                continue
            # Match!
            if transition.action is not None:
                self._call_hook(transition.action, event, send_output)
            self._transition_to(transition.target, event, send_output)
            return True
        return False

    def _transition_to(
        self, target_name: str, event: dict, send_output
    ) -> None:
        """Execute on_exit → state switch → on_enter, broadcast outputs."""
        if target_name not in self._states:
            raise ValueError(
                f"Transition target '{target_name}' is not a registered state"
            )
        # Exit current state
        if self._current_state is not None:
            self._call_hook(
                self._states[self._current_state].on_exit, event, send_output
            )
        self._prev_state = self._current_state
        self._current_state = target_name
        self._state_entered_at = time.monotonic()
        self._retry_count = 0
        # Enter new state
        new_state = self._states[target_name]
        self._call_hook(new_state.on_enter, event, send_output)
        self._broadcast_state(send_output)

    def _enter_state(
        self, name: str, event: dict | None, send_output
    ) -> None:
        """Enter the initial state (no on_exit to call)."""
        if name not in self._states:
            raise ValueError(f"State '{name}' not registered")
        self._current_state = name
        self._state_entered_at = time.monotonic()
        self._retry_count = 0
        state = self._states[name]
        self._call_hook(state.on_enter, event, send_output)
        self._broadcast_state(send_output)

    def _broadcast_state(self, send_output) -> None:
        """Emit current_state and state_status outputs (silently skip if unwired)."""
        import pyarrow as pa

        state_name = self._current_state or ""
        prev_name = self._prev_state or ""

        try:
            send_output("current_state", pa.array([state_name]))
        except Exception:  # noqa: BLE001
            pass

        try:
            status_array = pa.StructArray.from_arrays(
                [
                    pa.array([state_name]),
                    pa.array([prev_name]),
                    pa.array([self._retry_count]),
                    pa.array([self.elapsed_in_state()]),
                ],
                names=["state", "prev_state", "retry_count", "elapsed_seconds"],
            )
            send_output("state_status", status_array)
        except Exception:  # noqa: BLE001
            pass

    def _emit_error(self, message: str, send_output) -> None:
        """Send state_error output and print to stderr."""
        import sys
        print(f"[StateMachine ERROR] {message}", file=sys.stderr)
        try:
            import pyarrow as pa
            send_output("state_error", pa.array([message]))
        except Exception:  # noqa: BLE001
            pass

    @staticmethod
    def _call_hook(hook: Callable | None, event: dict | None, send_output) -> None:
        """Call *hook(event, send_output)* if not None, swallowing nothing."""
        if hook is not None:
            hook(event, send_output)

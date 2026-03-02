"""Unit tests for dora.statemachine.

These tests run without a Dora daemon — they exercise the pure Python logic
by driving the state machine with synthetic events.

Run with:
    python -m pytest tests/test_statemachine.py -v
"""

import sys
import time
from unittest.mock import MagicMock, call, patch

import pyarrow as pa
import pytest

# ---------------------------------------------------------------------------
# Bootstrap: make the dora package importable without the compiled extension.
# We patch dora.DoraStatus so unit tests don't need maturin.
# ---------------------------------------------------------------------------

import types

# Create a minimal fake dora module so `from dora import DoraStatus` works.
_fake_dora = types.ModuleType("dora")

class _DoraStatus:
    CONTINUE = "CONTINUE"
    STOP = "STOP"

_fake_dora.DoraStatus = _DoraStatus
sys.modules.setdefault("dora", _fake_dora)

# Now import statemachine directly (avoids the compiled .dora extension).
import importlib.util, pathlib

_sm_path = (
    pathlib.Path(__file__).parent.parent
    / "apis/python/node/dora/statemachine.py"
)
_spec = importlib.util.spec_from_file_location("dora.statemachine", _sm_path)
_mod = importlib.util.module_from_spec(_spec)
sys.modules["dora.statemachine"] = _mod  # required so @dataclass can resolve cls.__module__
_spec.loader.exec_module(_mod)

State = _mod.State
Transition = _mod.Transition
StateMachineOperator = _mod.StateMachineOperator

# ---------------------------------------------------------------------------
# Helpers
# ---------------------------------------------------------------------------

def _make_input(input_id: str, value=None) -> dict:
    """Construct a synthetic INPUT event."""
    if value is None:
        arr = pa.array([True])
    elif isinstance(value, bool):
        arr = pa.array([value])
    elif isinstance(value, (int, float)):
        arr = pa.array([value])
    else:
        arr = pa.array([value])
    return {"type": "INPUT", "id": input_id, "value": arr}


def _make_stop() -> dict:
    return {"type": "STOP"}


def _noop_send(output_id, data, metadata=None):
    pass


def _build_simple_machine() -> StateMachineOperator:
    """A → B simple machine (no conditions, no timeout)."""
    sm = StateMachineOperator()
    sm.add_state(State("A", transitions=[Transition("go", "B")]))
    sm.add_state(State("B"))
    sm.initial_state = "A"
    return sm


# ---------------------------------------------------------------------------
# Tests
# ---------------------------------------------------------------------------

class TestSimpleTransition:
    def test_boots_into_initial_state(self):
        sm = _build_simple_machine()
        sm.on_event(_make_input("irrelevant"), _noop_send)
        assert sm.current_state_name == "A"

    def test_transition_fires_on_trigger(self):
        sm = _build_simple_machine()
        sm.on_event(_make_input("noise"), _noop_send)
        sm.on_event(_make_input("go"), _noop_send)
        assert sm.current_state_name == "B"

    def test_wrong_trigger_does_not_fire(self):
        sm = _build_simple_machine()
        sm.on_event(_make_input("noise"), _noop_send)
        sm.on_event(_make_input("wrong"), _noop_send)
        assert sm.current_state_name == "A"

    def test_wildcard_trigger(self):
        sm = StateMachineOperator()
        sm.add_state(State("A", transitions=[Transition("*", "B")]))
        sm.add_state(State("B"))
        sm.initial_state = "A"
        sm.on_event(_make_input("anything"), _noop_send)
        sm.on_event(_make_input("truly_anything"), _noop_send)
        assert sm.current_state_name == "B"


class TestConditionGuard:
    def test_condition_false_blocks_transition(self):
        sm = StateMachineOperator()
        sm.add_state(State(
            "A",
            transitions=[Transition("sig", "B", condition=lambda e: False)],
        ))
        sm.add_state(State("B"))
        sm.initial_state = "A"
        sm.on_event(_make_input("noise"), _noop_send)
        sm.on_event(_make_input("sig"), _noop_send)
        assert sm.current_state_name == "A"

    def test_condition_true_allows_transition(self):
        sm = StateMachineOperator()
        sm.add_state(State(
            "A",
            transitions=[
                Transition("sig", "B", condition=lambda e: e["value"][0].as_py() > 5),
            ],
        ))
        sm.add_state(State("B"))
        sm.initial_state = "A"
        sm.on_event(_make_input("noise"), _noop_send)  # boot
        sm.on_event(_make_input("sig", 3), _noop_send)  # condition False
        assert sm.current_state_name == "A"
        sm.on_event(_make_input("sig", 10), _noop_send)  # condition True
        assert sm.current_state_name == "B"


class TestTimeout:
    def test_timeout_fires_after_elapsed(self):
        sm = StateMachineOperator()
        sm.add_state(State(
            "A",
            timeout_seconds=0.05,  # 50ms
            timeout_target="B",
        ))
        sm.add_state(State("B"))
        sm.initial_state = "A"
        sm.on_event(_make_input("noise"), _noop_send)  # boot into A

        # No time has passed — tick should NOT trigger timeout yet
        sm.on_event(_make_input("tick"), _noop_send)
        assert sm.current_state_name == "A"

        # Sleep past timeout
        time.sleep(0.1)
        sm.on_event(_make_input("tick"), _noop_send)
        assert sm.current_state_name == "B"

    def test_timeout_via_transition_object(self):
        """A Transition(trigger='__timeout__') also matches on timeout."""
        sm = StateMachineOperator()
        sm.add_state(State(
            "A",
            transitions=[Transition("__timeout__", "B")],
            timeout_seconds=0.05,
        ))
        sm.add_state(State("B"))
        sm.initial_state = "A"
        sm.on_event(_make_input("noise"), _noop_send)
        time.sleep(0.1)
        sm.on_event(_make_input("tick"), _noop_send)
        assert sm.current_state_name == "B"


class TestRetryExhaustion:
    def _machine_with_retries(self, target=None):
        sm = StateMachineOperator()
        sm.add_state(State(
            "A",
            transitions=[Transition("success", "B")],
            max_retries=3,
            retry_target=target,
        ))
        sm.add_state(State("B"))
        sm.add_state(State("error"))
        sm.initial_state = "A"
        return sm

    def test_retry_increments_on_no_match(self):
        sm = self._machine_with_retries()
        sm.on_event(_make_input("noise"), _noop_send)  # boot
        sm.on_event(_make_input("noise"), _noop_send)
        assert sm._retry_count == 1

    def test_retry_exhaustion_goes_to_retry_target(self):
        sm = self._machine_with_retries(target="error")
        sm.on_event(_make_input("noise"), _noop_send)  # boot
        for _ in range(3):
            sm.on_event(_make_input("noise"), _noop_send)
        assert sm.current_state_name == "error"

    def test_retry_exhaustion_defaults_to_error_state(self):
        sm = self._machine_with_retries(target=None)  # no explicit retry_target
        sm.on_event(_make_input("noise"), _noop_send)  # boot
        for _ in range(3):
            sm.on_event(_make_input("noise"), _noop_send)
        assert sm.current_state_name == "error"

    def test_retry_resets_on_transition(self):
        sm = self._machine_with_retries()
        sm.on_event(_make_input("noise"), _noop_send)  # boot
        sm.on_event(_make_input("noise"), _noop_send)  # retry_count = 1
        sm.on_event(_make_input("success"), _noop_send)  # transition → B, reset
        assert sm._retry_count == 0
        assert sm.current_state_name == "B"


class TestHooks:
    def test_on_enter_called_on_entry(self):
        enter_mock = MagicMock()
        sm = StateMachineOperator()
        sm.add_state(State("A", transitions=[Transition("go", "B")]))
        sm.add_state(State("B", on_enter=enter_mock))
        sm.initial_state = "A"

        first_event = _make_input("noise")
        sm.on_event(first_event, _noop_send)  # boot into A
        assert enter_mock.call_count == 0

        go_event = _make_input("go")
        sm.on_event(go_event, _noop_send)  # transition to B
        enter_mock.assert_called_once_with(go_event, _noop_send)

    def test_on_exit_called_on_exit(self):
        exit_mock = MagicMock()
        sm = StateMachineOperator()
        sm.add_state(State("A", transitions=[Transition("go", "B")], on_exit=exit_mock))
        sm.add_state(State("B"))
        sm.initial_state = "A"

        sm.on_event(_make_input("noise"), _noop_send)  # boot
        go_event = _make_input("go")
        sm.on_event(go_event, _noop_send)
        exit_mock.assert_called_once_with(go_event, _noop_send)

    def test_enter_exit_order(self):
        order = []
        sm = StateMachineOperator()
        sm.add_state(State(
            "A",
            transitions=[Transition("go", "B")],
            on_enter=lambda e, s: order.append("enter_A"),
            on_exit=lambda e, s: order.append("exit_A"),
        ))
        sm.add_state(State(
            "B",
            on_enter=lambda e, s: order.append("enter_B"),
            on_exit=lambda e, s: order.append("exit_B"),
        ))
        sm.initial_state = "A"

        sm.on_event(_make_input("noise"), _noop_send)  # boot → enter_A
        sm.on_event(_make_input("go"), _noop_send)     # exit_A → enter_B
        assert order == ["enter_A", "exit_A", "enter_B"]

    def test_transition_action_called_before_exit(self):
        order = []
        sm = StateMachineOperator()
        sm.add_state(State(
            "A",
            transitions=[
                Transition(
                    "go", "B",
                    action=lambda e, s: order.append("action"),
                )
            ],
            on_exit=lambda e, s: order.append("exit_A"),
        ))
        sm.add_state(State("B", on_enter=lambda e, s: order.append("enter_B")))
        sm.initial_state = "A"

        sm.on_event(_make_input("noise"), _noop_send)  # boot
        sm.on_event(_make_input("go"), _noop_send)
        assert order == ["action", "exit_A", "enter_B"]


class TestStopEvent:
    def test_stop_calls_on_exit_and_returns_stop(self):
        exit_mock = MagicMock()
        sm = StateMachineOperator()
        sm.add_state(State("A", on_exit=exit_mock))
        sm.initial_state = "A"

        sm.on_event(_make_input("noise"), _noop_send)  # boot
        result = sm.on_event(_make_stop(), _noop_send)
        exit_mock.assert_called_once()
        assert result == _DoraStatus.STOP

    def test_stop_before_boot_does_not_crash(self):
        sm = StateMachineOperator()
        sm.add_state(State("A"))
        sm.initial_state = "A"
        result = sm.on_event(_make_stop(), _noop_send)
        assert result == _DoraStatus.STOP


class TestQueryHelpers:
    def test_is_in_state(self):
        sm = _build_simple_machine()
        sm.on_event(_make_input("noise"), _noop_send)
        assert sm.is_in_state("A")
        assert not sm.is_in_state("B")

    def test_elapsed_in_state_increases(self):
        sm = _build_simple_machine()
        sm.on_event(_make_input("noise"), _noop_send)
        t0 = sm.elapsed_in_state()
        time.sleep(0.05)
        t1 = sm.elapsed_in_state()
        assert t1 > t0

    def test_current_state_name_before_boot(self):
        sm = _build_simple_machine()
        assert sm.current_state_name is None


class TestBroadcastOutputs:
    def test_current_state_broadcast(self):
        outputs = {}
        def capture(output_id, data, metadata=None):
            outputs[output_id] = data

        sm = _build_simple_machine()
        sm.on_event(_make_input("noise"), capture)
        assert "current_state" in outputs
        assert outputs["current_state"][0].as_py() == "A"

    def test_state_status_broadcast(self):
        outputs = {}
        def capture(output_id, data, metadata=None):
            outputs[output_id] = data

        sm = _build_simple_machine()
        sm.on_event(_make_input("noise"), capture)
        assert "state_status" in outputs
        row = outputs["state_status"][0].as_py()
        assert row["state"] == "A"
        assert "retry_count" in row
        assert "elapsed_seconds" in row


class TestKnotTyingIntegration:
    """Drive the knot_tying_op.Operator through all states with synthetic events."""

    def test_full_sequence(self):
        import importlib.util, pathlib
        kp = (
            pathlib.Path(__file__).parent.parent
            / "examples/state-machine-dataflow/knot_tying_op.py"
        )
        spec = importlib.util.spec_from_file_location("knot_tying_op", kp)
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)

        captured_states = []

        def capture_send(output_id, data, metadata=None):
            if output_id == "current_state":
                state = data[0].as_py()
                if not captured_states or captured_states[-1] != state:
                    captured_states.append(state)

        op = mod.Operator()

        def feed(input_id, value=True):
            if isinstance(value, str):
                arr = pa.array([value])
            elif isinstance(value, bool):
                arr = pa.array([value])
            else:
                arr = pa.array([float(value)])
            event = {"type": "INPUT", "id": input_id, "value": arr}
            op.on_event(event, capture_send)

        feed("tick")                        # boot → idle (boot event not dispatched)
        feed("start_cmd", "start")          # idle → approach_rope
        feed("position_reached", True)      # approach_rope → grip_rope
        feed("grip_confirmed", True)        # grip_rope → loop_rope
        feed("loop_complete", True)         # loop_rope → pull_through
        feed("tension", 0.9)               # pull_through → verify_knot
        feed("vision_ok", True)             # verify_knot → done

        expected = ["idle", "approach_rope", "grip_rope", "loop_rope",
                    "pull_through", "verify_knot", "done"]
        assert captured_states == expected, f"Got: {captured_states}"

"""Knot-tying state machine operator.

States
------
idle → approach_rope → grip_rope → loop_rope → pull_through → verify_knot → done
                                                                     │
                                                               (vision=False)
                                                                     ↓
                                                               grip_rope  (retry)

All states (except idle/done) have a 5-second timeout that routes to ``error``.
``grip_rope`` allows up to 3 retries before forcing an ``error`` transition.
"""

import pyarrow as pa

from dora import DoraStatus
from dora.statemachine import State, StateMachineOperator, Transition


def _send_arm_cmd(cmd: str):
    """Return an on_enter hook that sends *cmd* to arm-controller."""
    def hook(event, send_output):
        send_output("arm_command", pa.array([cmd]))
    return hook


class Operator(StateMachineOperator):
    def __init__(self):
        super().__init__()

        self.add_state(State(
            name="idle",
            transitions=[
                Transition(
                    trigger="start_cmd",
                    target="approach_rope",
                    condition=lambda e: e["value"][0].as_py() == "start",
                ),
            ],
        ))

        self.add_state(State(
            name="approach_rope",
            on_enter=_send_arm_cmd("move_to_rope"),
            transitions=[
                Transition(
                    trigger="position_reached",
                    target="grip_rope",
                    condition=lambda e: bool(e["value"][0].as_py()),
                ),
            ],
            timeout_seconds=5.0,
            timeout_target="error",
        ))

        self.add_state(State(
            name="grip_rope",
            on_enter=_send_arm_cmd("grip"),
            transitions=[
                Transition(
                    trigger="grip_confirmed",
                    target="loop_rope",
                    condition=lambda e: (
                        e["value"][0].as_py()  # confirmed flag
                    ),
                ),
            ],
            timeout_seconds=5.0,
            timeout_target="error",
            max_retries=3,
            retry_target="error",
        ))

        self.add_state(State(
            name="loop_rope",
            on_enter=_send_arm_cmd("make_loop"),
            transitions=[
                Transition(
                    trigger="loop_complete",
                    target="pull_through",
                    condition=lambda e: bool(e["value"][0].as_py()),
                ),
            ],
            timeout_seconds=5.0,
            timeout_target="error",
        ))

        self.add_state(State(
            name="pull_through",
            on_enter=_send_arm_cmd("pull_through"),
            transitions=[
                Transition(
                    trigger="tension",
                    target="verify_knot",
                    condition=lambda e: float(e["value"][0].as_py()) > 0.5,
                ),
            ],
            timeout_seconds=5.0,
            timeout_target="error",
        ))

        self.add_state(State(
            name="verify_knot",
            on_enter=_send_arm_cmd("hold_position"),
            transitions=[
                Transition(
                    trigger="vision_ok",
                    target="done",
                    condition=lambda e: bool(e["value"][0].as_py()),
                ),
                # Vision check failed — retry from grip_rope
                Transition(
                    trigger="vision_ok",
                    target="grip_rope",
                    condition=lambda e: not bool(e["value"][0].as_py()),
                ),
            ],
            timeout_seconds=5.0,
            timeout_target="error",
        ))

        self.add_state(State(
            name="done",
            on_enter=_send_arm_cmd("release"),
        ))

        self.add_state(State(name="error"))

        self.initial_state = "idle"

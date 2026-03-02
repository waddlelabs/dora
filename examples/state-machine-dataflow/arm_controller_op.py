"""Arm controller operator.

Receives arm commands from the knot-tying state machine and logs them.
In a real system this would drive hardware actuators.
"""

from dora import DoraStatus


class Operator:
    """Stub arm controller — logs every command received."""

    def on_event(self, dora_event, send_output) -> DoraStatus:
        if dora_event["type"] == "INPUT" and dora_event["id"] == "arm_command":
            cmd = dora_event["value"][0].as_py()
            print(f"[arm-controller] Executing command: {cmd}")
        return DoraStatus.CONTINUE

"""Simulated arm sensor node.

Emits synthetic sensor readings that progress the knot-tying state machine
through its full sequence.  In a real deployment this would read from
hardware drivers or ROS2 topics.
"""

import time

import pyarrow as pa
from dora import Node

SEQUENCE = [
    # (delay_s, output_id, value)
    (1.0, "position_reached", True),   # approach_rope → grip_rope
    (1.0, "grip_confirmed",  True),    # grip_rope → loop_rope
    (1.0, "loop_complete",   True),    # loop_rope → pull_through
    (1.0, "tension",         0.8),     # pull_through → verify_knot
    (1.0, "vision_ok",       True),    # verify_knot → done
]


def main():
    node = Node()
    step = 0
    last_sent = time.monotonic()

    for event in node:
        if event["type"] == "STOP":
            break

        if event["type"] == "INPUT" and event["id"] == "tick":
            if step >= len(SEQUENCE):
                continue
            delay, output_id, value = SEQUENCE[step]
            if time.monotonic() - last_sent >= delay:
                if isinstance(value, bool):
                    node.send_output(output_id, pa.array([value]))
                else:
                    node.send_output(output_id, pa.array([float(value)]))
                last_sent = time.monotonic()
                step += 1

        elif event["type"] == "INPUT" and event["id"] == "current_state":
            state = event["value"][0].as_py()
            print(f"[arm-sensor] Machine is in state: {state}")


if __name__ == "__main__":
    main()

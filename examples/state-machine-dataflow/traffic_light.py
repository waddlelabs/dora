"""Simple traffic light state machine.

Runs standalone — no dora daemon required.
States: red → green → yellow → red (loop)

Each state transitions on a "tick" input after its timer expires.
"""

import time
import pyarrow as pa
from dora.statemachine import State, StateMachineOperator, Transition


class TrafficLight(StateMachineOperator):
    def __init__(self):
        super().__init__()

        self.add_state(State(
            name="red",
            on_enter=lambda e, s: print("  🔴 RED   — stop"),
            transitions=[Transition("tick", "green")],
            timeout_seconds=2.0,
            timeout_target="green",
        ))
        self.add_state(State(
            name="green",
            on_enter=lambda e, s: print("  🟢 GREEN — go"),
            transitions=[Transition("tick", "yellow")],
            timeout_seconds=2.0,
            timeout_target="yellow",
        ))
        self.add_state(State(
            name="yellow",
            on_enter=lambda e, s: print("  🟡 YELLOW — slow down"),
            transitions=[Transition("tick", "red")],
            timeout_seconds=1.0,
            timeout_target="red",
        ))

        self.initial_state = "red"


def main():
    light = TrafficLight()

    outputs = []
    def capture(output_id, data, metadata=None):
        if output_id == "current_state":
            outputs.append(data[0].as_py())

    def tick():
        return {"type": "INPUT", "id": "tick", "value": pa.array([True])}

    print("Traffic light starting...\n")

    # Boot
    light.on_event(tick(), capture)

    # Run 3 full cycles (red→green→yellow per cycle = 3 ticks each)
    for cycle in range(1, 4):
        print(f"Cycle {cycle}:")
        # Wait for timeout to fire on each state, then send tick
        time.sleep(2.1)
        light.on_event(tick(), capture)   # red times out → green
        time.sleep(2.1)
        light.on_event(tick(), capture)   # green times out → yellow
        time.sleep(1.1)
        light.on_event(tick(), capture)   # yellow times out → red
        print()

    print("State sequence:", outputs)


if __name__ == "__main__":
    main()

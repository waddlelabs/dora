"""Monitor node — subscribes to state machine outputs and logs transitions."""

import pyarrow as pa
from dora import Node


def main():
    node = Node()
    prev_state = None

    for event in node:
        if event["type"] == "STOP":
            break

        if event["type"] != "INPUT":
            continue

        match event["id"]:
            case "current_state":
                state = event["value"][0].as_py()
                if state != prev_state:
                    print(f"[monitor] State transition: {prev_state!r} → {state!r}")
                    prev_state = state

            case "state_status":
                row = event["value"][0].as_py()
                print(
                    f"[monitor] status — state={row['state']!r}  "
                    f"prev={row['prev_state']!r}  "
                    f"retries={row['retry_count']}  "
                    f"elapsed={row['elapsed_seconds']:.3f}s"
                )

            case "state_error":
                msg = event["value"][0].as_py()
                print(f"[monitor] ERROR: {msg}")


if __name__ == "__main__":
    main()

"""User input node — sends a single "start" command to kick off the state machine."""

import pyarrow as pa
from dora import Node


def main():
    node = Node()
    sent = False

    for event in node:
        if event["type"] == "STOP":
            break
        if event["type"] == "INPUT" and event["id"] == "tick" and not sent:
            print("[user-input] Sending start command")
            node.send_output("start_cmd", pa.array(["start"]))
            sent = True


if __name__ == "__main__":
    main()

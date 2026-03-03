"""Detection verifier operator.

Receives bounding-box data from the detector and checks that a person
(class 0) is present in multiple consecutive frames. Once confirmed,
the operator stops — its completion triggers the state machine transition.
"""

import os

import numpy as np
import pyarrow as pa
from dora import DoraStatus

PERSON_CLASS = 0
CONFIDENCE_THRESHOLD = 0.4
REQUIRED_CONSECUTIVE = int(os.getenv("VERIFY_FRAMES", 2))


class Operator:
    """Confirm detection stability over consecutive frames."""

    def __init__(self):
        self.consecutive = 0

    def on_event(self, dora_event, send_output) -> DoraStatus:
        if dora_event["type"] == "INPUT":
            bboxes = dora_event["value"].to_numpy()
            if bboxes.size == 0:
                self.consecutive = 0
                return DoraStatus.CONTINUE

            bboxes = bboxes.reshape((-1, 6))

            # Check if any detection is a person above threshold
            person_seen = False
            for bbox in bboxes:
                cls, conf = int(bbox[5]), bbox[4]
                if cls == PERSON_CLASS and conf > CONFIDENCE_THRESHOLD:
                    person_seen = True
                    break

            if person_seen:
                self.consecutive += 1
                print(
                    f"verifier: person seen "
                    f"({self.consecutive}/{REQUIRED_CONSECUTIVE})"
                )
            else:
                if self.consecutive > 0:
                    print("verifier: person lost, resetting counter")
                self.consecutive = 0

            if self.consecutive >= REQUIRED_CONSECUTIVE:
                print("verifier: detection confirmed!")
                send_output(
                    "confirmed",
                    pa.array(["person"]),
                    dora_event["metadata"],
                )
                return DoraStatus.STOP

        return DoraStatus.CONTINUE

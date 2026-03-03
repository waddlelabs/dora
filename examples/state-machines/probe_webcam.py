"""Probe available webcam indices and write the first working one to a file.

The operator tries indices 0-9, writes the working index to
/tmp/dora_camera_index, sends a `camera_ready` output, and stops.
"""

import cv2
import numpy as np
import pyarrow as pa
from dora import DoraStatus

MAX_INDEX = 10
INDEX_FILE = "/tmp/dora_camera_index"


class Operator:
    def __init__(self):
        self.probed = False

    def on_event(self, dora_event, send_output) -> DoraStatus:
        if dora_event["type"] == "INPUT" and not self.probed:
            self.probed = True

            for idx in range(MAX_INDEX):
                cap = cv2.VideoCapture(idx)
                if cap.isOpened():
                    ret, frame = cap.read()
                    cap.release()
                    if ret and frame is not None and frame.size > 0:
                        print(f"probe_webcam: found working camera at index {idx}")
                        with open(INDEX_FILE, "w") as f:
                            f.write(str(idx))
                        send_output(
                            "camera_ready",
                            pa.array([idx]),
                            dora_event["metadata"],
                        )
                        return DoraStatus.STOP
                else:
                    cap.release()

            print("probe_webcam: no working camera found!")
            # Write -1 so webcam.py can detect failure
            with open(INDEX_FILE, "w") as f:
                f.write("-1")
            send_output(
                "camera_ready",
                pa.array([-1]),
                dora_event["metadata"],
            )
            return DoraStatus.STOP

        return DoraStatus.CONTINUE

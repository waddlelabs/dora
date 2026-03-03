"""Webcam capture operator. Sends frames at ~20 FPS.

Accepts a `camera_index` input from the probe node. Waits for it
before opening the camera. Falls back to CAMERA_INDEX env var if
no probe input arrives.

Set SIMULATE=1 to generate synthetic frames without a real camera.
"""

import os
import time

import numpy as np
import pyarrow as pa
from dora import DoraStatus

CAMERA_WIDTH = 640
CAMERA_HEIGHT = 480
SIMULATE = os.getenv("SIMULATE", "0") == "1"

font = None
if not SIMULATE:
    import cv2

    font = cv2.FONT_HERSHEY_SIMPLEX


class Operator:
    """Capture frames from a webcam or generate synthetic ones."""

    def __init__(self):
        self.start_time = time.time()
        self.frame_count = 0
        self.video_capture = None

        if SIMULATE:
            pass
        else:
            # Try to open from env var immediately; probe input will override
            default_idx = int(os.getenv("CAMERA_INDEX", -1))
            if default_idx >= 0:
                self._open_camera(default_idx)

    def _open_camera(self, index):
        if self.video_capture is not None:
            self.video_capture.release()
        self.video_capture = cv2.VideoCapture(index)
        self.video_capture.set(cv2.CAP_PROP_FRAME_WIDTH, CAMERA_WIDTH)
        self.video_capture.set(cv2.CAP_PROP_FRAME_HEIGHT, CAMERA_HEIGHT)
        self.failure_count = 0
        self.camera_index = index
        print(f"webcam: opened camera at index {index}")

    def on_event(self, dora_event, send_output) -> DoraStatus:
        if dora_event["type"] == "INPUT":
            input_id = dora_event["id"]

            # Handle camera index from probe node
            if input_id == "camera_index":
                if not SIMULATE:
                    idx = int(dora_event["value"][0].as_py())
                    if idx >= 0:
                        self._open_camera(idx)
                    else:
                        print("webcam: probe found no working camera")
                return DoraStatus.CONTINUE

            # Regular tick — capture a frame
            self.frame_count += 1

            if SIMULATE:
                frame = self._synthetic_frame()
            elif self.video_capture is None:
                # No camera yet, skip
                return DoraStatus.CONTINUE
            else:
                ret, frame = self.video_capture.read()
                if ret:
                    frame = cv2.resize(frame, (CAMERA_WIDTH, CAMERA_HEIGHT))
                    self.failure_count = 0
                elif self.failure_count > 10:
                    frame = np.zeros(
                        (CAMERA_HEIGHT, CAMERA_WIDTH, 3), dtype=np.uint8
                    )
                    cv2.putText(
                        frame,
                        f"No webcam at index {self.camera_index}",
                        (30, 30),
                        font,
                        0.75,
                        (255, 255, 255),
                        2,
                        1,
                    )
                else:
                    self.failure_count += 1
                    return DoraStatus.CONTINUE

            send_output(
                "image",
                pa.array(frame.ravel()),
                dora_event["metadata"],
            )

        elif dora_event["type"] == "STOP":
            print("webcam: received stop")

        return DoraStatus.CONTINUE

    def _synthetic_frame(self):
        """Generate a colored frame with frame counter overlay."""
        # Cycle through muted background colors
        hue = (self.frame_count * 2) % 180
        frame = np.full(
            (CAMERA_HEIGHT, CAMERA_WIDTH, 3), (hue, 40, 200), dtype=np.uint8
        )
        # Fake some structure: a rectangle region in the center
        cx, cy = CAMERA_WIDTH // 2, CAMERA_HEIGHT // 2
        frame[cy - 80 : cy + 80, cx - 60 : cx + 60] = (hue, 80, 255)
        return frame

    def __del__(self):
        if self.video_capture is not None:
            self.video_capture.release()

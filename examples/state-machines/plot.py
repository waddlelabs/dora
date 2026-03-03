"""Visualization operator. Draws detections on the camera feed.

This node is NOT managed by the state machine — it runs the whole time
and displays whatever data arrives. Press 'q' to quit.

In SIMULATE mode, prints detections to stdout instead of showing a window.
"""

import os

import numpy as np
import pyarrow as pa
from dora import DoraStatus

CAMERA_WIDTH = 640
CAMERA_HEIGHT = 480
SIMULATE = os.getenv("SIMULATE", "0") == "1"

LABELS = [
    "person", "bicycle", "car", "motorcycle", "airplane", "bus", "train",
    "truck", "boat", "traffic light", "fire hydrant", "stop sign",
    "parking meter", "bench", "bird", "cat", "dog", "horse", "sheep", "cow",
    "elephant", "bear", "zebra", "giraffe", "backpack", "umbrella", "handbag",
    "tie", "suitcase", "frisbee", "skis", "snowboard", "sports ball", "kite",
    "baseball bat", "baseball glove", "skateboard", "surfboard",
    "tennis racket", "bottle", "wine glass", "cup", "fork", "knife", "spoon",
    "bowl", "banana", "apple", "sandwich", "orange", "broccoli", "carrot",
    "hot dog", "pizza", "donut", "cake", "chair", "couch", "potted plant",
    "bed", "dining table", "toilet", "tv", "laptop", "mouse", "remote",
    "keyboard", "cell phone", "microwave", "oven", "toaster", "sink",
    "refrigerator", "book", "clock", "vase", "scissors", "teddy bear",
    "hair drier", "toothbrush",
]

if not SIMULATE:
    import cv2

    FONT = cv2.FONT_HERSHEY_SIMPLEX


class Operator:
    """Draw bounding boxes on the camera feed and display."""

    def __init__(self):
        self.bboxes = []

    def on_event(self, dora_event, send_output) -> DoraStatus:
        if dora_event["type"] == "INPUT":
            input_id = dora_event["id"]
            value = dora_event["value"]

            if input_id == "bbox":
                arr = value.to_numpy()
                if arr.size > 0:
                    self.bboxes = arr.reshape((-1, 6))
                else:
                    self.bboxes = []

            elif input_id == "image":
                if SIMULATE:
                    if len(self.bboxes) > 0:
                        names = []
                        for b in self.bboxes:
                            cls = int(b[5])
                            name = LABELS[cls] if cls < len(LABELS) else f"class_{cls}"
                            names.append(f"{name}({b[4]:.2f})")
                        print(f"plot: detections: {', '.join(names)}")
                else:
                    image = (
                        value.to_numpy()
                        .reshape((CAMERA_HEIGHT, CAMERA_WIDTH, 3))
                        .copy()
                    )
                    for bbox in self.bboxes:
                        x1, y1, x2, y2, conf, label = bbox
                        cls = int(label)
                        name = LABELS[cls] if cls < len(LABELS) else f"class_{cls}"
                        cv2.rectangle(
                            image,
                            (int(x1), int(y1)),
                            (int(x2), int(y2)),
                            (0, 255, 0),
                            2,
                        )
                        cv2.putText(
                            image,
                            f"{name} {conf:.2f}",
                            (int(x1), int(y1) - 8),
                            FONT,
                            0.5,
                            (0, 255, 0),
                            1,
                        )

                    cv2.imshow("Object Search", image)
                    if cv2.waitKey(1) & 0xFF == ord("q"):
                        send_output(
                            "user_quit", pa.array(["quit"]), dora_event["metadata"]
                        )
                        return DoraStatus.STOP

        return DoraStatus.CONTINUE

"""Object detection operator using YOLOv8.

Outputs:
  bbox         – all detections as (x1, y1, x2, y2, confidence, label) flattened
  person_found – single-element array ["person"] when a person is detected
  object_found – single-element array [label_name] when a non-person object is found

Set SIMULATE=1 to generate fake detections without the YOLO model.
"""

import os

import numpy as np
import pyarrow as pa
from dora import DoraStatus

CAMERA_WIDTH = 640
CAMERA_HEIGHT = 480
CONFIDENCE_THRESHOLD = 0.5
SIMULATE = os.getenv("SIMULATE", "0") == "1"

# COCO class indices
PERSON_CLASS = 0
BOTTLE_CLASS = 39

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
    from ultralytics import YOLO

    model = YOLO("yolov8n.pt")


class Operator:
    """Run YOLOv8 object detection on incoming frames."""

    def __init__(self):
        self.frame_count = 0

    def on_event(self, dora_event, send_output) -> DoraStatus:
        if dora_event["type"] == "INPUT":
            self.frame_count += 1

            if SIMULATE:
                self._simulate(send_output, dora_event["metadata"])
            else:
                self._detect(dora_event, send_output)

        return DoraStatus.CONTINUE

    def _detect(self, dora_event, send_output):
        """Real YOLO detection."""
        frame = (
            dora_event["value"]
            .to_numpy()
            .reshape((CAMERA_HEIGHT, CAMERA_WIDTH, 3))
        )
        frame = frame[:, :, ::-1]  # BGR to RGB
        results = model(frame, verbose=False)

        boxes = np.array(results[0].boxes.xyxy.cpu())
        conf = np.array(results[0].boxes.conf.cpu())
        label = np.array(results[0].boxes.cls.cpu())

        if len(boxes) == 0:
            return

        arrays = np.concatenate(
            (boxes, conf[:, None], label[:, None]), axis=1
        )
        send_output("bbox", pa.array(arrays.ravel()), dora_event["metadata"])

        # Check for person
        for i in range(len(label)):
            if int(label[i]) == PERSON_CLASS and conf[i] > CONFIDENCE_THRESHOLD:
                name = LABELS[PERSON_CLASS]
                print(f"detector: person detected (conf={conf[i]:.2f})")
                send_output(
                    "person_found",
                    pa.array([name]),
                    dora_event["metadata"],
                )
                break

        # Check for non-person objects (bottle, cup, etc.)
        for i in range(len(label)):
            cls = int(label[i])
            if cls != PERSON_CLASS and conf[i] > CONFIDENCE_THRESHOLD:
                name = LABELS[cls] if cls < len(LABELS) else f"class_{cls}"
                print(f"detector: {name} detected (conf={conf[i]:.2f})")
                send_output(
                    "object_found",
                    pa.array([name]),
                    dora_event["metadata"],
                )
                break

    def _simulate(self, send_output, metadata):
        """Fake detections on a schedule for testing without a camera."""
        n = self.frame_count
        cx, cy = CAMERA_WIDTH // 2, CAMERA_HEIGHT // 2

        if 5 <= n <= 30:
            # Simulate seeing a person
            bbox = np.array(
                [[cx - 60, cy - 80, cx + 60, cy + 80, 0.85, PERSON_CLASS]]
            )
            send_output("bbox", pa.array(bbox.ravel()), metadata)

            if n == 5:
                print("detector: [sim] person detected (conf=0.85)")
            send_output("person_found", pa.array(["person"]), metadata)

        if n >= 25:
            # Simulate seeing a bottle after a delay
            bbox = np.array(
                [[cx + 80, cy - 30, cx + 120, cy + 30, 0.72, BOTTLE_CLASS]]
            )
            send_output("bbox", pa.array(bbox.ravel()), metadata)

            if n == 25:
                print("detector: [sim] bottle detected (conf=0.72)")
            send_output("object_found", pa.array(["bottle"]), metadata)

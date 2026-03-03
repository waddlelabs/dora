# State Machine Example: Two-Phase Object Search

A camera-based state machine that searches for objects in two phases:
first find a person, verify the detection is stable, then search for a
bottle.  The state machine controls which nodes are running at each phase.

## Overview

```
warmup ──> detect_person ──> verify_person ──> search_object ──> done
                ^                  |                  |
                |                  v                  v
                +──── (timeout) ───+          error_recovery
```

| State | Active nodes | What happens |
|-------|-------------|-------------|
| **warmup** | webcam | Camera stabilizes (2 s timer) |
| **detect_person** | webcam, detector | YOLO scans for a person |
| **verify_person** | webcam, detector, verifier | Confirm person in 3 consecutive frames |
| **search_object** | webcam, detector | Now look for a bottle |
| **done** | *(none)* | Both targets found |
| **error_recovery** | *(none)* | Wait 3 s, retry or give up |

The **plot** node is _not_ managed by the state machine — it runs the
entire time and shows the annotated camera feed.

## State machine features used

- **Timer triggers** — camera warm-up, error recovery retry delay
- **Event triggers** — `detector/person_found`, `detector/object_found`
- **Completion triggers** — verifier exits after confirming detection
- **Guards** — error recovery checks `retry_count < 3`
- **`set_variable`** — tracks `target`, `person_confirmed`, `retry_count`
- **`emit_event`** — publishes to `system/status`, `system/task_complete`
- **`log` actions** — state entry/exit messages
- **`on_enter` / `on_exit`** — lifecycle hooks on every state
- **Error policy** — retry with backoff on `detect_person`
- **Entry triggers** — user pressing 'q' jumps to `error_recovery`
- **State timeouts** — 10 s on verify, 30 s on detect/search
- **Machine timeout** — 2 minutes total
- **`on_complete`** — final cleanup action

## Running

### With a camera and YOLO

```bash
cd examples/state-machines
pip install -r requirements.txt
dora up
dora start dataflow.yaml
```

Point your camera at a person, wait for verification, then show a bottle.

### Simulated (no camera, no GPU)

```bash
SIMULATE=1 dora start dataflow.yaml
```

In simulate mode the webcam generates synthetic frames and the detector
produces fake detections on a fixed schedule, so the state machine
progresses automatically.

## Files

| File | Description |
|------|-------------|
| `dataflow.yaml` | Dataflow definition with state machine |
| `webcam.py` | Camera capture operator (or synthetic frames) |
| `detector.py` | YOLOv8 detection + per-class signal outputs |
| `verifier.py` | Confirms detection over consecutive frames |
| `plot.py` | Draws bounding boxes, always running |
| `requirements.txt` | Python dependencies |
| `knot-tying-reference.yaml` | Complex robot example (reference only) |
| `knot_tying.yaml` | Alternative complex example (reference only) |

## Documentation

See [`docs/state-machines.md`](../../docs/state-machines.md) for the full
schema reference.

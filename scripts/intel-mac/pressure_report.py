"""Classify missed scroll deadlines without changing the pass condition."""

import re


def speed_limit(text):
    match = re.search(r"^\s*CPU_Speed_Limit\s*=\s*(\d+)\s*$", text, re.MULTILINE)
    return int(match[1]) if match else None


def phases(run):
    """Compare each missing slot's deadline with the recorded allocation window."""
    delivered = {slot for slot, _ in run["updates"]}
    missed = set(range(run["scheduled_slots"])) - delivered
    if len(missed) != run["skipped_slots"]:
        raise ValueError("Inconsistent scroll accounting")
    if not run["pressure"]:
        return {"control": len(missed)}

    allocation = run["on_stop"][2]
    start, finish = allocation["start"], allocation["finish"]
    if not run["start_epoch_ms"] <= start <= finish:
        raise ValueError("Invalid allocation timestamps")
    counts = {"before": 0, "during": 0, "after": 0}
    for slot in missed:
        deadline = run["start_epoch_ms"] + slot * 1000 / run["target_hz"]
        if deadline < start:
            counts["before"] += 1
        elif deadline < finish:
            counts["during"] += 1
        else:
            counts["after"] += 1
    return counts

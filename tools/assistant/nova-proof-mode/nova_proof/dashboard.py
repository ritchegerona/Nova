"""Turn a receipt into a task for the NOVA dashboard (format: nova-dashboard/README.md)."""
from .speech import say

VERDICTS = {"verified": "proven", "unsure": "not_enough", "failed": "contradicted"}


def to_dashboard(receipt, language="tl"):
    evidence = []
    for check in receipt["checks"]:
        text = f"[{check['status']}] {check['id']}: {check['evidence']}"
        if "after" in check:
            text += f" ({check['before']} -> {check['after']})"
        evidence.append({"t": "note", "n": check["id"], "x": text})
    changes = [f"{kind}: {', '.join(receipt['changes'][kind])}"
               for kind in ("added", "modified", "deleted") if receipt["changes"][kind]]
    if changes:
        evidence.append({"t": "note", "n": "files", "x": "; ".join(changes)[:2000]})
    missing = [f"{c['id']}: {c['evidence']}" for c in receipt["checks"] if c["status"] != "pass"]
    return {
        "kind": "task",
        "n": receipt["task"],
        "d": "",
        "s": "done" if receipt["verdict"] == "verified" else "open",
        "ev": evidence,
        "ver": {"v": VERDICTS[receipt["verdict"]], "why": say(receipt, language),
                "missing": "; ".join(missing), "by": "measured"},
    }

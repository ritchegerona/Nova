"""Lessons start on trial and have to earn trust.

  trial    learned from one checked task; NOVA should treat it as a suggestion
  trusted  helped in enough different checked tasks
  retired  failed too often, no longer used
  owner    taught by the owner; only the owner removes it

Only Proof Mode receipts count. "unsure" results teach nothing.
"""
import json
import os
import re
import tempfile
import uuid
from datetime import datetime
from pathlib import Path

TRUST_WINS = 3        # different successful tasks needed before a lesson is trusted
TRUST_RATE = 0.8      # and at least this share of its tasks must have succeeded
RETIRE_LOSSES = 2     # failures before a lesson can be retired
MAX_TEXT = 500
SECRET = re.compile(r"(?i)(api[_-]?key|token|secret|password)[\"']?\s*[=:]\s*\S+")


class LearningError(Exception):
    pass


def _tags(tags):
    if isinstance(tags, str) or not all(isinstance(t, str) for t in tags):
        raise LearningError("Tags must be a list of words")
    clean = sorted({t.strip().casefold() for t in tags} - {""})
    if not clean:
        raise LearningError("At least one tag is needed, so the lesson isn't used everywhere")
    return clean


def _text(text):
    text = " ".join(str(text).split())
    if not text or len(text) > MAX_TEXT:
        raise LearningError(f"A lesson needs 1 to {MAX_TEXT} characters")
    if SECRET.search(text):
        raise LearningError("This looks like it contains a password or key")
    return text


class Learning:
    def __init__(self, path, now=datetime.now):
        self.path, self.now = Path(path), now
        try:
            self.data = json.loads(self.path.read_text(encoding="utf-8"))
        except FileNotFoundError:
            self.data = {"lessons": {}, "events": []}

    def _save(self):
        self.path.parent.mkdir(parents=True, exist_ok=True)
        handle, temp = tempfile.mkstemp(dir=self.path.parent, prefix=".nova-")
        with os.fdopen(handle, "w", encoding="utf-8") as out:
            json.dump(self.data, out, indent=2, ensure_ascii=False)
        os.replace(temp, self.path)

    def _event(self, what, lesson):
        self.data["events"].append({"day": self.now().date().isoformat(), "what": what,
                                    "lesson": lesson["id"], "text": lesson["text"]})

    def _add(self, text, when, status, wins):
        text, when = _text(text), _tags(when)
        for lesson in self.data["lessons"].values():
            if lesson["text"].casefold() == text.casefold() and lesson["when"] == when:
                return lesson, False
        lesson = {"id": uuid.uuid4().hex, "text": text, "when": when,
                  "status": status, "wins": wins, "losses": []}
        self.data["lessons"][lesson["id"]] = lesson
        return lesson, True

    def _get(self, lesson_id):
        try:
            return self.data["lessons"][lesson_id]
        except KeyError:
            raise LearningError("No such lesson") from None

    def learn(self, text, when, receipt):
        """Add a lesson from a finished task. Its receipt must be "verified"."""
        if receipt["verdict"] != "verified":
            raise LearningError("Only a verified task can teach a lesson")
        lesson, new = self._add(text, when, "trial", [receipt["id"]])
        if new:
            self._event("learned", lesson)
            self._save()
        else:
            self.record(receipt, [lesson["id"]])
        return lesson["id"]

    def teach(self, text, when):
        """Add something the owner said. Call this only for the owner's own words."""
        lesson, new = self._add(text, when, "owner", [])
        if new or lesson["status"] != "owner":
            lesson["status"] = "owner"
            self._event("taught", lesson)
            self._save()
        return lesson["id"]

    def recall(self, tags):
        """Lessons whose every tag matches this situation, most reliable first."""
        tags, order = set(_tags(tags)), ("owner", "trusted", "trial")
        found = [l for l in self.data["lessons"].values()
                 if l["status"] in order and tags.issuperset(l["when"])]
        found.sort(key=lambda l: (order.index(l["status"]), -len(l["wins"]) + len(l["losses"])))
        return [{"id": l["id"], "text": l["text"], "status": l["status"],
                 "wins": len(l["wins"]), "losses": len(l["losses"])} for l in found]

    def record(self, receipt, used):
        """Tell the lessons that were used how the task turned out."""
        side = {"verified": "wins", "failed": "losses"}.get(receipt["verdict"])
        lessons = [self._get(lesson_id) for lesson_id in used]
        if side is None:
            return
        for lesson in lessons:
            if receipt["id"] in lesson["wins"] + lesson["losses"]:
                continue  # each task counts once
            lesson[side].append(receipt["id"])
            self._judge(lesson)
        self._save()

    def _judge(self, lesson):
        wins, losses = len(lesson["wins"]), len(lesson["losses"])
        rate, old = wins / (wins + losses), lesson["status"]
        if old in ("owner", "retired"):
            if old == "owner" and losses >= RETIRE_LOSSES and losses >= wins:
                self._event("doubtful", lesson)
            return
        if losses >= RETIRE_LOSSES and losses >= wins:
            lesson["status"] = "retired"
        elif wins >= TRUST_WINS and rate >= TRUST_RATE:
            lesson["status"] = "trusted"
        else:
            lesson["status"] = "trial"
        if lesson["status"] != old:
            self._event("demoted" if lesson["status"] == "trial" else lesson["status"], lesson)

    def forget(self, lesson_id):
        """Remove a lesson and every mention of it."""
        self._get(lesson_id)
        del self.data["lessons"][lesson_id]
        self.data["events"] = [e for e in self.data["events"] if e["lesson"] != lesson_id]
        self._save()

    def day(self, day=None):
        """What changed on a day (YYYY-MM-DD, today if omitted)."""
        day = day or self.now().date().isoformat()
        report = {"day": day}
        for what in ("learned", "taught", "trusted", "demoted", "retired", "doubtful"):
            texts = [e["text"] for e in self.data["events"] if e["day"] == day and e["what"] == what]
            report[what] = list(dict.fromkeys(texts))
        return report

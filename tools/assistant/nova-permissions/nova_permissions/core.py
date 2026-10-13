"""Every tool NOVA can use goes through one Gate.

  read    runs at once
  change  waits for the owner's OK
  danger  waits for the owner's OK, and then for a typed phrase that names the target

An approved request runs with exactly the arguments the owner saw. NOVA's agent gets the Gate.
Only the interface that the owner touches gets the Owner object.
"""
import copy
import json
import secrets
import time
from datetime import datetime, timezone
from pathlib import Path

LEVELS = ("read", "change", "danger")
WAIT_SECONDS = 600       # an unanswered request expires
CONFIRM_SECONDS = 120    # and so does a danger request after the first OK

SAY = {
    "en": {"change": "I want to do this: {what}. OK?",
           "danger": "Careful: {what}. This can't be undone. OK to continue?",
           "confirm": "To be sure, type: {phrase}"},
    "tl": {"change": "Gusto kong gawin ito: {what}. OK ba?",
           "danger": "Ingat: {what}. Hindi na ito mababawi. Itutuloy ko ba?",
           "confirm": "Para sigurado, i-type ito: {phrase}"},
}


class PermissionProblem(Exception):
    pass


class Gate:
    def __init__(self, log, language="tl", clock=time.monotonic):
        self._log, self._text, self._clock = Path(log), SAY[language], clock
        self._tools, self._waiting, self._always = {}, {}, set()

    def register(self, name, function, level, describe, target=None):
        """level: "read", "change", "danger", or a function of the arguments that returns one.
        describe: function of the arguments that says in plain words what will happen.
        target: for danger tools, a function that names the thing at risk, such as the drive.
        """
        if name in self._tools:
            raise PermissionProblem(f"Already registered: {name}")
        if (level == "danger" or callable(level)) and target is None:
            raise PermissionProblem("A danger tool must name its target")
        if not callable(level) and level not in LEVELS:
            raise PermissionProblem(f"Unknown level: {level}")
        self._tools[name] = (function, level, describe, target)

    def _write(self, what, name, level, detail=""):
        self._log.parent.mkdir(parents=True, exist_ok=True)
        with open(self._log, "a", encoding="utf-8") as out:
            out.write(json.dumps({"time": datetime.now(timezone.utc).isoformat(timespec="seconds"),
                                  "what": what, "tool": name, "level": level,
                                  "detail": str(detail)[:500]}, ensure_ascii=False) + "\n")

    def call(self, name, **arguments):
        """For the agent. Returns {"status": "done", "result"} or {"status": "ask", "id", "say"}."""
        if name not in self._tools:
            self._write("refused", name, None, "unknown tool")
            raise PermissionProblem(f"NOVA has no tool named {name}")
        arguments = copy.deepcopy(arguments)
        _, level, describe, target = self._tools[name]
        if callable(level):
            level = level(**arguments)
            if level not in LEVELS:
                level = "danger"
        what = describe(**arguments)
        if level == "read" or (level == "change" and name in self._always):
            return self._run(name, level, what, arguments)
        request = {"id": secrets.token_hex(8), "name": name, "level": level, "what": what,
                   "arguments": arguments, "until": self._clock() + WAIT_SECONDS, "phrase": None,
                   "target": " ".join(str(target(**arguments)).split()) if level == "danger" else None}
        self._waiting[request["id"]] = request
        self._write("asked", name, level, what)
        return {"status": "ask", "id": request["id"], "level": level,
                "say": self._text[level].format(what=what)}

    def _run(self, name, level, what, arguments):
        self._write("started", name, level, what)
        try:
            result = self._tools[name][0](**arguments)
        except Exception as error:
            self._write("failed", name, level, error)
            raise
        self._write("finished", name, level, what)
        return {"status": "done", "result": result}


class Owner:
    """The owner's side. Never hand this to the agent or let a tool reach it."""

    def __init__(self, gate):
        self._gate = gate

    def _take(self, request_id):
        request = self._gate._waiting.get(request_id)
        if request is None:
            raise PermissionProblem("This request is not waiting any more")
        if self._gate._clock() > request["until"]:
            del self._gate._waiting[request_id]
            self._gate._write("expired", request["name"], request["level"], request["what"])
            raise PermissionProblem("This request expired; NOVA has to ask again")
        return request

    def waiting(self):
        """What the interface shows: requests that still need an answer."""
        now = self._gate._clock()
        return [{"id": r["id"], "level": r["level"], "what": r["what"], "phrase": r["phrase"]}
                for r in self._gate._waiting.values() if r["until"] >= now]

    def approve(self, request_id):
        """Runs a change. For danger, returns {"status": "confirm", "phrase", "say"} instead."""
        gate, request = self._gate, self._take(request_id)
        if request["level"] == "danger":
            if request["phrase"] is None:
                request["phrase"] = f"BURAHIN {request['target']}" if gate._text is SAY["tl"] \
                    else f"ERASE {request['target']}"
                request["until"] = gate._clock() + CONFIRM_SECONDS
                gate._write("first OK", request["name"], "danger", request["what"])
            return {"status": "confirm", "phrase": request["phrase"],
                    "say": gate._text["confirm"].format(phrase=request["phrase"])}
        return self._go(request)

    def confirm(self, request_id, typed):
        """The second OK for danger. A wrong phrase cancels the request."""
        request = self._take(request_id)
        if request["phrase"] is None:
            raise PermissionProblem("The first OK has not been given yet")
        if " ".join(typed.split()).casefold() != request["phrase"].casefold():
            self.deny(request_id)
            raise PermissionProblem("The phrase doesn't match, so nothing was done")
        return self._go(request)

    def _go(self, request):
        del self._gate._waiting[request["id"]]  # one approval, one run
        self._gate._write("approved", request["name"], request["level"], request["what"])
        return self._gate._run(request["name"], request["level"], request["what"], request["arguments"])

    def deny(self, request_id):
        request = self._gate._waiting.pop(request_id, None)
        if request:
            self._gate._write("denied", request["name"], request["level"], request["what"])

    def always(self, name, allow=True):
        """Stop asking for one change tool until NOVA restarts. Danger always asks."""
        if name not in self._gate._tools or self._gate._tools[name][1] == "danger":
            raise PermissionProblem("Only a change tool can be allowed from now on")
        (self._gate._always.add if allow else self._gate._always.discard)(name)
        self._gate._write("always on" if allow else "always off", name, "change")

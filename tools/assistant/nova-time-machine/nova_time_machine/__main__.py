"""JSON in on stdin, JSON out on stdout, so NOVA can call this from any language.

  python -m nova_time_machine <action>

propose {"label","root","edits","store"}   apply {"plan_id","store"}
begin   {"label","root","store"}           done  {"record_id","store"}
latest  {"root","store"}                   history {"store"}
preview_undo / undo / forget {"record_id","store"}
"""
import json
import sys

from . import core
from .speech import TEXT, say

ACTIONS = ("propose", "apply", "begin", "done", "latest", "history", "preview_undo", "undo", "forget")


def main():
    try:
        if len(sys.argv) != 2 or sys.argv[1] not in ACTIONS:
            raise core.TimeMachineError("Use one of: " + ", ".join(ACTIONS))
        request = json.loads(sys.stdin.buffer.read().decode("utf-8"))
        if not isinstance(request, dict):
            raise core.TimeMachineError("The request must be a JSON object")
        language = request.pop("language", "tl")
        if language not in TEXT:
            raise core.TimeMachineError(f"Unknown language: {language}")
        result = getattr(core, sys.argv[1])(**request)
        answer = {"result": result}
        if sys.argv[1] in ("propose", "undo"):
            answer["say"] = say(result, language)
    except (core.TimeMachineError, TypeError, ValueError, OSError) as error:
        print(json.dumps({"error": str(error)}))
        return 2
    print(json.dumps(answer))  # ASCII only, so every console encoding can carry it
    return 0


if __name__ == "__main__":
    sys.exit(main())

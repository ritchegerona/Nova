"""JSON in on stdin, JSON out on stdout, so NOVA can call this from any language.

  python -m nova_learning learn   {"path","text","when","receipt"}
  python -m nova_learning teach   {"path","text","when"}
  python -m nova_learning recall  {"path","tags"}
  python -m nova_learning record  {"path","receipt","used"}
  python -m nova_learning forget  {"path","lesson_id"}
  python -m nova_learning day     {"path","day"?,"language"?}
"""
import json
import sys

from . import Learning, LearningError, say_day
from .speech import TEXT

ACTIONS = ("learn", "teach", "recall", "record", "forget", "day")


def main():
    try:
        if len(sys.argv) != 2 or sys.argv[1] not in ACTIONS:
            raise LearningError("Use one of: " + ", ".join(ACTIONS))
        request = json.loads(sys.stdin.buffer.read().decode("utf-8"))
        if not isinstance(request, dict) or "path" not in request:
            raise LearningError("The request must be a JSON object with a path")
        language = request.pop("language", "tl")
        if language not in TEXT:
            raise LearningError(f"Unknown language: {language}")
        result = getattr(Learning(request.pop("path")), sys.argv[1])(**request)
        answer = {"result": result}
        if sys.argv[1] == "day":
            answer["say"] = say_day(result, language)
    except (LearningError, KeyError, TypeError, ValueError, OSError) as error:
        print(json.dumps({"error": str(error)}))
        return 2
    print(json.dumps(answer))  # ASCII only, so every console encoding can carry it
    return 0


if __name__ == "__main__":
    sys.exit(main())

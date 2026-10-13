"""JSON in on stdin, JSON out on stdout, so NOVA can call this from any language.

  python -m nova_proof start   {"task", "root", "checks", "store", "expected_paths"?}
  python -m nova_proof finish  {"task_id", "store", "allowed_commands"?, "confirmations"?, "language"?}
"""
import json
import sys

from . import ProofError, finish, say, start, to_dashboard
from .speech import TEXT


def main():
    try:
        if len(sys.argv) != 2 or sys.argv[1] not in ("start", "finish"):
            raise ProofError("Use: python -m nova_proof start|finish")
        request = json.loads(sys.stdin.buffer.read().decode("utf-8"))
        if not isinstance(request, dict):
            raise ProofError("The request must be a JSON object")
        if sys.argv[1] == "start":
            answer = {"task_id": start(**request)}
        else:
            language = request.pop("language", "tl")
            if language not in TEXT:
                raise ProofError(f"Unknown language: {language}")
            receipt = finish(**request)
            answer = {"receipt": receipt, "say": say(receipt, language),
                      "dashboard": to_dashboard(receipt, language)}
    except (ProofError, TypeError, ValueError) as error:
        print(json.dumps({"error": str(error)}))
        return 2
    print(json.dumps(answer))  # ASCII only, so every console encoding can carry it
    return 0


if __name__ == "__main__":
    sys.exit(main())

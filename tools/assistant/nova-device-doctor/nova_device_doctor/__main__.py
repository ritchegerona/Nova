"""JSON in on stdin, JSON out on stdout, so NOVA can call this from any language.

  python -m nova_device_doctor scan     {}
  python -m nova_device_doctor examine  {"platform","device_id","save"?}
"""
import json
import sys

from . import DoctorError, examine, say, scan
from .speech import TEXT


def main():
    try:
        if len(sys.argv) != 2 or sys.argv[1] not in ("scan", "examine"):
            raise DoctorError("Use: scan or examine")
        request = json.loads(sys.stdin.buffer.read().decode("utf-8") or "{}")
        if not isinstance(request, dict):
            raise DoctorError("The request must be a JSON object")
        language = request.pop("language", "tl")
        if language not in TEXT:
            raise DoctorError(f"Unknown language: {language}")
        result = {"scan": scan, "examine": examine}[sys.argv[1]](**request)
    except (DoctorError, TypeError, ValueError, OSError) as error:
        print(json.dumps({"error": str(error)}))
        return 2
    print(json.dumps({"result": result, "say": say(result, language)}))
    return 0


if __name__ == "__main__":
    sys.exit(main())

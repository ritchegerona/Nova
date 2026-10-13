"""JSON in on stdin, JSON out on stdout, so NOVA can call this from any language.

  python -m nova_office read|search|overview|combine|compare|mail_merge|plan_moves|apply_moves

"verify" is for Proof Mode, as a "command" check. It exits with 0 only if the file opens and
contains the text:

  python -m nova_office verify FILE TEXT
"""
import json
import sys

import nova_office as office

ACTIONS = ("read", "search", "overview", "combine", "compare", "mail_merge", "plan_moves", "apply_moves")


def verify(path, text):
    try:
        content = office.read(path)
    except office.OfficeError as error:
        print(str(error))
        return 1
    pieces = [p["text"] for p in content["parts"]]
    for table in content["tables"]:
        pieces += [" | ".join(str(v) for v in row if v is not None)
                   for row in [table["columns"]] + table["rows"]]
    found = text.casefold() in "\n".join(pieces).casefold()
    print("text found" if found else "text not found")
    return 0 if found else 1


def main():
    if len(sys.argv) == 4 and sys.argv[1] == "verify":
        return verify(*sys.argv[2:])
    try:
        if len(sys.argv) != 2 or sys.argv[1] not in ACTIONS:
            raise office.OfficeError("Use one of: verify, " + ", ".join(ACTIONS))
        request = json.loads(sys.stdin.buffer.read().decode("utf-8"))
        if not isinstance(request, dict):
            raise office.OfficeError("The request must be a JSON object")
        result = getattr(office, sys.argv[1])(**request)
    except (office.OfficeError, KeyError, TypeError, ValueError, OSError) as error:
        print(json.dumps({"error": str(error)}))
        return 2
    print(json.dumps({"result": result}, default=str))
    return 0


if __name__ == "__main__":
    sys.exit(main())

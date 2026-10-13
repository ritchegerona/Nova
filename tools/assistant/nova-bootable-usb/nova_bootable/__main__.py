"""JSON in on stdin, JSON out on stdout, so NOVA can call this from any language.

  python -m nova_bootable list_drives  {}
  python -m nova_bootable check_image  {"path","sha256"?}
  python -m nova_bootable plan         {"image","device","sha256"?,"language"?}

There is no command that writes to a drive.
"""
import json
import sys

from . import BootableError, check_image, describe, list_drives, plan


def plan_for(image, device, sha256=None, language="tl"):
    drive = next((d for d in list_drives() if d["device"] == device), None)
    if drive is None:
        raise BootableError("That USB drive is not connected")
    job = plan(image, drive, sha256)
    return {**job, "warning": describe(job, language)}


ACTIONS = {"list_drives": lambda: list_drives(), "check_image": check_image, "plan": plan_for}


def main():
    try:
        if len(sys.argv) != 2 or sys.argv[1] not in ACTIONS:
            raise BootableError("Use one of: " + ", ".join(ACTIONS))
        request = json.loads(sys.stdin.buffer.read().decode("utf-8") or "{}")
        if not isinstance(request, dict):
            raise BootableError("The request must be a JSON object")
        result = ACTIONS[sys.argv[1]](**request)
    except (BootableError, KeyError, TypeError, ValueError, OSError) as error:
        print(json.dumps({"error": str(error)}))
        return 2
    print(json.dumps({"result": result}))
    return 0


if __name__ == "__main__":
    sys.exit(main())

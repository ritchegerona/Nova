"""Short sentences for NOVA's voice or chat."""

TEXT = {
    "en": {
        "plan": "I plan to change {n} file(s): {names}. Go ahead?",
        "undone": "Undone. I put {n} file(s) back.",
        "partly": "I put {n} file(s) back, but not everything.",
        "edited": "I left these alone because they were edited afterwards: {names}.",
        "failed": "I couldn't put these back: {names}.",
        "cannot": "I had no copy of these: {names}.",
    },
    "tl": {
        "plan": "Babaguhin ko ang {n} file: {names}. Itutuloy ko ba?",
        "undone": "Naibalik ko na ang {n} file.",
        "partly": "Naibalik ko ang {n} file, pero hindi lahat.",
        "edited": "Hindi ko ginalaw ang mga ito dahil may nag-edit pagkatapos: {names}.",
        "failed": "Hindi ko naibalik ang mga ito: {names}.",
        "cannot": "Wala akong kopya ng mga ito: {names}.",
    },
}


def _names(items):
    return ", ".join(items[:3]) + (f" (+{len(items) - 3})" if len(items) > 3 else "")


def say(result, language="tl"):
    """Accepts what propose() or undo() returned."""
    text = TEXT[language]
    if "plan_id" in result:
        paths = [f["path"] for f in result["files"]]
        return text["plan"].format(n=len(paths), names=_names(paths))
    count = len(result["restored"]) + len(result["removed"])
    whole = result["status"] == "undone" and not result["cannot_undo"]
    parts = [text["undone" if whole else "partly"].format(n=count)]
    for key, field in (("edited", "edited_since"), ("failed", "failed"), ("cannot", "cannot_undo")):
        if result[field]:
            parts.append(text[key].format(names=_names(result[field])))
    return " ".join(parts)

"""Turn a receipt into a short sentence for NOVA's voice or chat."""

TEXT = {
    "en": {
        "verified": "Done, and I checked it: {passed} of {total} checks passed.",
        "failed": "Not done yet. This check failed: {names}.",
        "unsure": "I'm not sure this is done. {why}",
        "open": "I still can't confirm: {names}.",
        "none": "There was nothing to check it against.",
        "extra": "These files also changed and I didn't expect it: {names}.",
        "unread": "I couldn't read some files: {names}.",
    },
    "tl": {
        "verified": "Tapos na, at na-check ko: {passed} sa {total} checks ang pumasa.",
        "failed": "Hindi pa tapos. Bumagsak ang check na ito: {names}.",
        "unsure": "Hindi pa ako sigurado kung tapos na. {why}",
        "open": "Hindi ko pa makumpirma: {names}.",
        "none": "Wala akong mapagbatayan para i-check ito.",
        "extra": "May nabago ring files na hindi ko inaasahan: {names}.",
        "unread": "May files na hindi ko mabasa: {names}.",
    },
}


def _names(items):
    return ", ".join(items[:3]) + (f" (+{len(items) - 3})" if len(items) > 3 else "")


def say(receipt, language="tl"):
    text, checks = TEXT[language], receipt["checks"]

    def having(status):
        return [c["id"] for c in checks if c["status"] == status]

    if receipt["verdict"] == "verified":
        return text["verified"].format(passed=len(having("pass")), total=len(checks))
    if receipt["verdict"] == "failed":
        return text["failed"].format(names=_names(having("fail")))
    why = []
    if not checks:
        why.append(text["none"])
    for key, items in (("open", having("unknown")),
                       ("extra", receipt["unexpected_changes"]),
                       ("unread", receipt["changes"]["unreadable"])):
        if items:
            why.append(text[key].format(names=_names(items)))
    return text["unsure"].format(why=" ".join(why))

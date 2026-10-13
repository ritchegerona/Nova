TEXT = {
    "en": {"clear": "I found nothing that needs attention in {n} projects.",
           "conflict": "In {p}, {fact} is not the same everywhere: {values}.",
           "overdue": "In {p}, \"{task}\" is {days} days late.",
           "same_task": "{p} have nearly the same task: \"{task}\".",
           "unsaved": "{p} has {uncommitted} uncommitted files and {not_pushed} commits that aren't pushed.",
           "stalled": "{p} has been quiet for {days} days.",
           "more": "And {n} more.", "incomplete": "I ran out of time, so I didn't see everything.", "and": " and "},
    "tl": {"clear": "Wala akong nakitang kailangang pansinin sa {n} projects.",
           "conflict": "Sa {p}, hindi pare-pareho ang {fact}: {values}.",
           "overdue": "Sa {p}, {days} araw nang late ang \"{task}\".",
           "same_task": "Halos pareho ang task sa {p}: \"{task}\".",
           "unsaved": "May {uncommitted} files na hindi pa naka-commit at {not_pushed} commits na hindi pa naka-push sa {p}.",
           "stalled": "{days} araw nang walang galaw ang {p}.",
           "more": "May {n} pang iba.", "incomplete": "Naubusan ako ng oras, kaya hindi ko nakita lahat.", "and": " at "},
}


def say(result, language="tl", limit=4, only_new=False):
    text = TEXT[language]
    found = [f for f in result["findings"] if f["new"] or not only_new]
    parts = []
    for f in found[:limit]:
        values = ", ".join(f"{v['value']} ({v['file']})" for v in f.get("values", [])[:3])
        parts.append(text[f["kind"]].format(**{**f, "values": values, "p": text["and"].join(f["projects"])}))
    if len(found) > limit:
        parts.append(text["more"].format(n=len(found) - limit))
    if result["incomplete"]:
        parts.append(text["incomplete"])
    return " ".join(parts) or text["clear"].format(n=result["projects"])

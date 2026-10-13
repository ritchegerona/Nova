TEXT = {
    "en": {"none": "There is no backup yet.",
           "running": "The backup is running, {minutes} minutes so far. Unlock the phone and enter its passcode if it asks.",
           "finished": "The backup is complete, {gigabytes} GB.",
           "failed": "The backup failed, so don't start a risky repair yet.",
           "stopped": "The backup stopped before it finished, so don't rely on it.",
           "cancelled": "The backup was cancelled.",
           "plain": "It is not encrypted, so saved passwords and Health data are not in it.",
           "android": "It holds photos and files, but not apps, messages or settings.",
           "open": "I opened a repair for {label}: {problem}.",
           "fixed": "The repair of {label} is closed as fixed.",
           "not_fixed": "The repair of {label} is closed as not fixed.",
           "unsure": "The repair of {label} is closed, but it is not certain that it's fixed.",
           "changes": "Readings that changed: {n}."},
    "tl": {"none": "Wala pang backup.",
           "running": "Tumatakbo ang backup, {minutes} minuto na. I-unlock ang phone at i-type ang passcode kung hinihingi.",
           "finished": "Kumpleto na ang backup, {gigabytes} GB.",
           "failed": "Pumalya ang backup, kaya huwag munang simulan ang delikadong repair.",
           "stopped": "Huminto ang backup bago natapos, kaya huwag itong asahan.",
           "cancelled": "Kinansela ang backup.",
           "plain": "Hindi ito naka-encrypt, kaya wala rito ang saved passwords at Health data.",
           "android": "Photos at files ang laman nito, hindi kasama ang apps, messages at settings.",
           "open": "Binuksan ko ang repair ng {label}: {problem}.",
           "fixed": "Isinara ang repair ng {label} bilang naayos.",
           "not_fixed": "Isinara ang repair ng {label} bilang hindi naayos.",
           "unsure": "Isinara ang repair ng {label}, pero hindi pa sigurado kung naayos.",
           "changes": "Mga reading na nagbago: {n}."},
}


def say_backup(result, language="tl"):
    text = TEXT[language]
    if result is None:
        return text["none"]
    parts = [text[result["state"]].format(**result)]
    if result["state"] in ("running", "finished"):
        if result["platform"] == "android":
            parts.append(text["android"])
        elif result["encrypted"] is False:
            parts.append(text["plain"])
    return " ".join(parts)


def say_repair(repair, language="tl"):
    text = TEXT[language]
    line = text[repair["outcome"] or "open"].format(**repair)
    return line + (" " + text["changes"].format(n=len(repair["changes"])) if repair["changes"] else "")

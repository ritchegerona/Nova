"""What NOVA says about a scan or a report."""

TEXT = {
    "en": {
        "none": "I don't see a phone. Check the cable and unlock the phone.",
        "tool_missing": "I can't check {} yet because its tool isn't installed.",
        "search_failed": "I couldn't search for {}.",
        "ready": "{} is connected and ready to check.",
        "needs_trust": "{} is connected. Unlock it and allow this computer.",
        "offline": "{} is connected but not answering. Unplug it and plug it in again.",
        "recovery": "{} is in recovery mode, so I can't read it normally.",
        "bootloader": "{} is in bootloader mode, so I can't read it normally.",
        "intro": "I checked the {model} with {system}.",
        "battery_health": {"ok": "Battery health is {percent}%.",
                           "watch": "Battery health is {percent}%, below the 80% design target. A new battery may help.",
                           "unknown": "I couldn't read the battery health."},
        "battery_cycles": {"ok": "It has {cycles} charge cycles.",
                           "watch": "It has {cycles} charge cycles; it was designed for about {design}."},
        "battery_condition": {"ok": "The phone says its battery is good.",
                              "problem": "The phone reports a battery problem: {condition}.",
                              "unknown": "The phone didn't say how its battery is."},
        "battery_hot": {"problem": "The battery is hot, {celsius} degrees. Unplug it and let it cool."},
        "storage": {"ok": "It has {free_gb} GB free.",
                    "watch": "Storage is getting full: {free_gb} GB left.",
                    "problem": "Storage is almost full: {free_gb} GB left. This can make it slow.",
                    "unknown": "I couldn't read the storage."},
        "not_activated": {"problem": "This phone is not activated."},
    },
    "tl": {
        "none": "Wala akong nakikitang phone. I-check ang cable at i-unlock ang phone.",
        "tool_missing": "Hindi ko pa ma-check ang {} dahil hindi pa naka-install ang tool nito.",
        "search_failed": "Hindi ko nahanap kung may nakakabit na {}.",
        "ready": "Nakakabit ang {} at puwede nang i-check.",
        "needs_trust": "Nakakabit ang {}. I-unlock ito at payagan ang computer na ito.",
        "offline": "Nakakabit ang {} pero hindi sumasagot. Tanggalin at isaksak ulit.",
        "recovery": "Nasa recovery mode ang {}, kaya hindi ko ito mabasa nang normal.",
        "bootloader": "Nasa bootloader mode ang {}, kaya hindi ko ito mabasa nang normal.",
        "intro": "Na-check ko ang {model} na may {system}.",
        "battery_health": {"ok": "{percent}% ang battery health.",
                           "watch": "{percent}% ang battery health, mas mababa sa 80% na design target. Baka makatulong ang bagong battery.",
                           "unknown": "Hindi ko mabasa ang battery health."},
        "battery_cycles": {"ok": "{cycles} na ang charge cycles.",
                           "watch": "{cycles} na ang charge cycles; mga {design} ang disenyo nito."},
        "battery_condition": {"ok": "Maayos daw ang battery ayon sa phone.",
                              "problem": "May problema sa battery ayon sa phone: {condition}.",
                              "unknown": "Hindi sinabi ng phone ang lagay ng battery."},
        "battery_hot": {"problem": "Mainit ang battery, {celsius} degrees. Tanggalin sa charger at palamigin."},
        "storage": {"ok": "{free_gb} GB pa ang libreng storage.",
                    "watch": "Papuno na ang storage: {free_gb} GB na lang.",
                    "problem": "Halos puno na ang storage: {free_gb} GB na lang. Puwede itong magpabagal.",
                    "unknown": "Hindi ko mabasa ang storage."},
        "not_activated": {"problem": "Hindi pa activated ang phone na ito."},
    },
}
NAMES = {"iphone": "iPhone", "android": "Android phone"}


def say(result, language="tl"):
    """Accepts what scan() or examine() returned."""
    text = TEXT[language]
    if "devices" in result:
        parts = [text[d["state"]].format(NAMES[d["platform"]]) for d in result["devices"]]
        for platform, why in result["problems"].items():
            key = "tool_missing" if why == "tool_missing" else "search_failed"
            parts.append(text[key].format(NAMES[platform]))
        return " ".join(parts) or text["none"]
    readings = result["readings"]
    parts = [text["intro"].format(model=readings["model"] or "phone", system=readings["system"] or "?")]
    order = {"problem": 0, "watch": 1, "ok": 2, "unknown": 3}
    for finding in sorted(result["findings"], key=lambda f: order[f["level"]]):
        parts.append(text[finding["code"]][finding["level"]].format(**finding))
    return " ".join(parts)

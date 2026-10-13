"""The daily learning report in a few spoken sentences."""

TEXT = {
    "en": {"none": "I learned nothing new that I could prove today.",
           "learned": "Lessons on trial: {}.", "taught": "You taught me: {}.",
           "trusted": "Now proven often enough to trust: {}.",
           "demoted": "Back on trial after a failure: {}.",
           "retired": "I stopped using this because it kept failing: {}.",
           "doubtful": "You taught me this, but it keeps failing: {}. Should I keep it?"},
    "tl": {"none": "Wala akong bagong natutunan ngayon na kaya kong patunayan.",
           "learned": "Natutunan ko, pero susubukan ko pa: {}.", "taught": "Itinuro mo sa akin: {}.",
           "trusted": "Napatunayan na nang ilang beses: {}.",
           "demoted": "Susubukan ko ulit dahil pumalya: {}.",
           "retired": "Itinigil ko na dahil paulit-ulit na pumapalya: {}.",
           "doubtful": "Itinuro mo ito pero pumapalya: {}. Itutuloy ko pa ba?"},
}


def say_day(report, language="tl"):
    text = TEXT[language]
    parts = [text[key].format("; ".join(t.rstrip(".") for t in report[key]))
             for key in text if key != "none" and report[key]]
    return " ".join(parts) or text["none"]

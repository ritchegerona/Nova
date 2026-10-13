"""Four simulated days. The receipts are made up; NOVA would get them from Proof Mode."""
import tempfile
from datetime import datetime
from pathlib import Path

from nova_learning import Learning, say_day

with tempfile.TemporaryDirectory() as temp:
    clock = {"day": 1}
    nova = Learning(Path(temp) / "lessons.json", now=lambda: datetime(2027, 1, clock["day"]))
    good, bad = {}, {}

    def end_of_day():
        print(f"Araw {clock['day']}: {say_day(nova.day())}")
        clock["day"] += 1

    good = nova.learn("Sa P0301, ilipat muna ang ignition coil bago bumili ng piyesa",
                      ["car", "p0301"], {"id": "t1", "verdict": "verified"})
    bad = nova.learn("Burahin ang cache kapag mabagal ang phone", ["phone", "slow"],
                     {"id": "t2", "verdict": "verified"})
    end_of_day()
    nova.record({"id": "t3", "verdict": "verified"}, [good])
    nova.record({"id": "t4", "verdict": "failed"}, [bad])
    end_of_day()
    nova.record({"id": "t5", "verdict": "verified"}, [good])
    nova.record({"id": "t6", "verdict": "failed"}, [bad])
    end_of_day()
    end_of_day()
    print("Payo sa kotseng may P0301:", nova.recall(["car", "p0301"]))
    print("Payo sa mabagal na phone:", nova.recall(["phone", "slow"]))

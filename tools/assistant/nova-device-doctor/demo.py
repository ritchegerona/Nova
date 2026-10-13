"""Pretend phones, so this runs without a cable. Run "python -m nova_device_doctor scan" for real ones."""
import tempfile
from pathlib import Path

from nova_device_doctor import examine, say, scan
from tests.pretend import ANDROID, GB, IPHONE, android, iphone, runner

print("Walang trust: ", say(scan(runner({**iphone(paired=False), "adb devices": b""}), lambda t: True)))
print("\nLumang iPhone:", say(examine("iphone", IPHONE, run=runner(iphone(health=(2400, 3227), free=4 * GB)))))
print("\nAndroid:      ", say(examine("android", ANDROID, run=runner(android()))))

try:
    import nova_proof as proof
except ImportError:
    raise SystemExit
with tempfile.TemporaryDirectory() as temp:
    root = Path(temp) / "repair"
    root.mkdir()
    examine("iphone", IPHONE, root / "phone.json", runner(iphone(health=(2400, 3227))))
    job = proof.start("Palitan ang battery", root, [
        {"id": "battery health", "type": "json_value", "path": "phone.json",
         "key": "readings.battery_health_percent", "op": "gte", "value": 95}], Path(temp) / "store")
    examine("iphone", IPHONE, root / "phone.json", runner(iphone(health=(3220, 3227), cycles=1)))
    print("\nPagkatapos magpalit ng battery:", proof.say(proof.finish(job, Path(temp) / "store")))

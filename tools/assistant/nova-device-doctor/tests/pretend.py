"""Pretend phones. The answers are written by hand in the format the real tools use."""
import plistlib

GB = 10 ** 9
IPHONE, ANDROID = "00008110-000A1B2C3D4E5F60", "R5CT1234567"


def iphone(health=(2700, 3227), cycles=612, free=9 * GB, nested=True, model="iPhone14,5",
           paired=True, activation="Activated"):
    battery = {"NominalChargeCapacity": health[0], "DesignCapacity": health[1], "CycleCount": cycles}
    battery = {"IORegistry": {"BatteryData": battery, "NominalChargeCapacity": 100} if nested else battery}
    answers = {
        "idevice_id -l": f"{IPHONE}\n".encode(),
        "ideviceinfo -u @ -x": plistlib.dumps({
            "ProductType": model, "ProductVersion": "26.1", "ActivationState": activation,
            "SerialNumber": "SECRETSERIAL", "InternationalMobileEquipmentIdentity": "356000000000000",
            "PhoneNumber": "+639170000000", "DeviceName": "iPhone ni Ana"}),
        "ideviceinfo -u @ -q com.apple.mobile.battery -x": plistlib.dumps(
            {"BatteryCurrentCapacity": 64, "BatteryIsCharging": True}),
        "ideviceinfo -u @ -q com.apple.disk_usage -x": plistlib.dumps(
            {"TotalDataCapacity": 110 * GB, "TotalDataAvailable": free}),
        "idevicediagnostics -u @ ioregentry AppleSmartBattery": plistlib.dumps(battery),
    }
    if paired:
        answers["idevicepair -u @ validate"] = b"SUCCESS"
    return answers


def android(state="device", health=2, temperature=310, free_kb=60_000_000):
    return {
        "adb devices": f"List of devices attached\n{ANDROID}\t{state}\n\n".encode(),
        "adb -s @ shell getprop": b"[ro.product.manufacturer]: [samsung]\r\n[ro.product.model]: [SM-A546E]\r\n"
                                  b"[ro.build.version.release]: [16]\r\n[ro.serialno]: [SECRETSERIAL]\r\n",
        "adb -s @ shell dumpsys battery": f"Current Battery Service state:\n  AC powered: false\n  status: 2\n"
                                          f"  health: {health}\n  level: 81\n  temperature: {temperature}\n".encode(),
        "adb -s @ shell df -k /data": f"Filesystem      1K-blocks     Used Available Use% Mounted on\n"
                                      f"/dev/block/dm-49 112000000 52000000 {free_kb} 47% /data\n".encode(),
    }


def runner(answers):
    def run(command, device=None):
        return (True, answers[command], "") if command in answers else (False, b"", "no answer")
    return run

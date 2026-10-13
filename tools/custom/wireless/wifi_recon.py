#!/usr/bin/env python3
"""Passive Wi-Fi recon and encryption audit.

Lists nearby access points and flags weak configurations — open networks,
WEP, WPS enabled, legacy WPA1 — so an authorized assessment can report which
of the in-scope networks are exposed. Entirely passive: it only reads what
APs already broadcast. It never injects frames, deauthenticates clients, or
stands up an AP.

Input is either a live scan on a wireless interface (needs root for `iw`),
or an airodump-ng CSV already captured, which keeps the tool testable and
usable offline:

  sudo python3 wifi_recon.py --scan wlan0
  python3 wifi_recon.py --csv capture-01.csv
  python3 wifi_recon.py --csv capture-01.csv --json

Weakness flags: ``open`` (no encryption), ``wep`` (broken), ``wps`` (PIN is
brute-forceable), ``wpa1`` (deprecated), ``tkip`` (weak cipher).
"""

import argparse
import json
import subprocess
import sys


def audit_privacy(privacy, cipher="", wps=False):
    """Weakness flags for one AP's advertised security, worst-first."""
    p = (privacy or "").upper()
    c = (cipher or "").upper()
    flags = []
    if not p or "OPN" in p or p == "OPEN":
        flags.append("open")
    if "WEP" in p:
        flags.append("wep")
    if "WPA" in p and "WPA2" not in p and "WPA3" not in p:
        flags.append("wpa1")
    if "TKIP" in p or "TKIP" in c:
        flags.append("tkip")
    if wps:
        flags.append("wps")
    return flags


def parse_airodump_csv(text):
    """Parse an airodump-ng CSV dump into a list of AP dicts.

    airodump writes two sections separated by a blank line: APs then clients.
    We read the AP section only (BSSID, channel, privacy, power, ESSID).
    """
    aps = []
    header = None
    for raw in text.splitlines():
        line = raw.strip()
        if not line:
            if header is not None:  # blank line ends the AP section
                break
            continue
        cells = [c.strip() for c in raw.split(",")]
        if cells[0] == "BSSID":
            header = cells
            continue
        if header is None or len(cells) < 14:
            continue
        bssid = cells[0]
        if len(bssid.split(":")) != 6:
            continue
        aps.append(
            {
                "bssid": bssid.lower(),
                "channel": cells[3],
                "privacy": cells[5],
                "cipher": cells[6],
                "auth": cells[7],
                "power": cells[8],
                "essid": cells[13],
            }
        )
    return aps


def scan_iw(iface):
    """Run `iw <iface> scan` and parse APs. Needs root. Returns AP dicts."""
    try:
        out = subprocess.run(
            ["iw", "dev", iface, "scan"],
            capture_output=True, text=True, timeout=60, check=True,
        ).stdout
    except FileNotFoundError:
        sys.exit("error: `iw` not found (install the iw package)")
    except subprocess.CalledProcessError as e:
        sys.exit(f"error: scan failed (root required?): {e.stderr.strip()}")
    except subprocess.TimeoutExpired:
        sys.exit("error: scan timed out")
    aps, cur = [], None
    for raw in out.splitlines():
        line = raw.strip()
        if line.startswith("BSS "):
            if cur:
                aps.append(cur)
            cur = {"bssid": line[4:21].lower(), "essid": "", "channel": "",
                   "privacy": "OPN", "cipher": "", "auth": "", "power": "", "wps": False}
        elif cur is None:
            continue
        elif line.startswith("SSID:"):
            cur["essid"] = line[5:].strip()
        elif line.startswith("DS Parameter set: channel"):
            cur["channel"] = line.rsplit(" ", 1)[-1]
        elif "WPA" in line and "Version" in line:
            cur["privacy"] = "WPA" if "WPA2" not in cur["privacy"] else cur["privacy"]
        elif line.startswith("RSN:"):
            cur["privacy"] = "WPA2"
        elif "Privacy" in line and cur["privacy"] == "OPN":
            cur["privacy"] = "WEP"
        elif line.startswith("WPS:") or "WPS" in line and "Version" in line:
            cur["wps"] = True
    if cur:
        aps.append(cur)
    return aps


def main():
    ap = argparse.ArgumentParser(description="passive Wi-Fi recon and encryption audit")
    src = ap.add_mutually_exclusive_group(required=True)
    src.add_argument("--scan", metavar="IFACE", help="live passive scan (needs root)")
    src.add_argument("--csv", metavar="FILE", help="airodump-ng CSV to audit")
    ap.add_argument("--json", action="store_true", help="JSON output")
    ap.add_argument("--weak-only", action="store_true", help="only APs with a weakness")
    args = ap.parse_args()

    if args.csv:
        with open(args.csv) as fh:
            aps = parse_airodump_csv(fh.read())
    else:
        aps = scan_iw(args.scan)

    for a in aps:
        a["weaknesses"] = audit_privacy(a.get("privacy"), a.get("cipher", ""), a.get("wps", False))
    if args.weak_only:
        aps = [a for a in aps if a["weaknesses"]]

    if args.json:
        print(json.dumps({"access_points": aps, "count": len(aps)}, indent=2))
    else:
        for a in aps:
            flag = ",".join(a["weaknesses"]) or "-"
            print(f"{a['bssid']}  ch{a.get('channel','?'):>3}  {a.get('privacy','?'):<10}  "
                  f"[{flag}]  {a.get('essid','')}")
        print(f"\n{len(aps)} AP(s); "
              f"{sum(1 for a in aps if a['weaknesses'])} with a flagged weakness")


def _selfcheck():
    sample = (
        "BSSID, First time seen, Last time seen, channel, Speed, Privacy, Cipher, "
        "Authentication, Power, # beacons, # IV, LAN IP, ID-length, ESSID, Key\n"
        "AA:BB:CC:DD:EE:FF, t, t, 6, 130, WPA2, CCMP, PSK, -40, 10, 0, 0.0.0.0, 7, SafeNet, \n"
        "11:22:33:44:55:66, t, t, 1, 54, WEP, WEP, , -60, 5, 0, 0.0.0.0, 6, OldNet, \n"
        "99:88:77:66:55:44, t, t, 11, 54, , , , -50, 3, 0, 0.0.0.0, 4, Free, \n"
        "\n"
        "Station MAC, First, Last, Power, # packets, BSSID, Probed ESSIDs\n"
        "DE:AD:BE:EF:00:01, t, t, -30, 2, AA:BB:CC:DD:EE:FF, \n"
    )
    aps = parse_airodump_csv(sample)
    assert [a["essid"] for a in aps] == ["SafeNet", "OldNet", "Free"], aps
    assert audit_privacy("WPA2", "CCMP") == []
    assert audit_privacy("WEP") == ["wep"]
    assert audit_privacy("") == ["open"]
    assert audit_privacy("WPA2", wps=True) == ["wps"]
    assert "wpa1" in audit_privacy("WPA")
    print("wifi_recon self-check: ok")


if __name__ == "__main__":
    if len(sys.argv) == 2 and sys.argv[1] == "--selfcheck":
        _selfcheck()
    else:
        main()

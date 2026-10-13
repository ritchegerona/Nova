#!/usr/bin/env python3
"""Authorized WPA/WPA2 handshake + PMKID capture (passive, no injection).

Captures the material needed to test a network's passphrase strength offline,
for a network that is inside an explicit scope file and only after the local
root password verifies via sudo (monitor mode and capture need root anyway).

It performs NO active attack: no deauthentication, no disassociation, no
packet injection, no rogue/evil-twin AP. It uses the clientless PMKID method
(hcxdumptool) first — which needs neither a connected client nor a forced
disconnect — and otherwise listens passively for a natural 4-way handshake.
Deauth-based capture and evil-twin capture are deliberately not implemented.

  # scope.txt lists the SSIDs and/or BSSIDs you are authorized to test
  sudo -E python3 wifi_capture.py --iface wlan0 --scope scope.txt \\
      --bssid AA:BB:CC:DD:EE:FF --ssid HomeNet --channel 6 --seconds 120

Output: an hc22000 (hashcat 22000) file ready for wifi_crack.py, plus JSON.
Requires hcxdumptool (+hcxpcapngtool) for PMKID, or airodump-ng for passive
handshake capture. Install with scripts/install-deps.sh / your Kali tools.
"""

import argparse
import json
import os
import shutil
import subprocess
import sys

sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "exploitation"))
import authorize  # noqa: E402  (shared sudo gate, same as the exploitation tools)


def load_wifi_scope(path):
    """Read authorized SSIDs and BSSIDs. A line is a BSSID if it looks like a
    MAC (six hex octets), otherwise an SSID. '#' comments and blanks ignored."""
    ssids, bssids = set(), set()
    with open(path) as fh:
        for line in fh:
            line = line.strip()
            if not line or line.startswith("#"):
                continue
            if is_mac(line):
                bssids.add(line.lower())
            else:
                ssids.add(line)
    return ssids, bssids


def is_mac(s):
    parts = s.split(":")
    return len(parts) == 6 and all(len(p) == 2 and _hex(p) for p in parts)


def _hex(p):
    try:
        int(p, 16)
        return True
    except ValueError:
        return False


def in_scope(ssid, bssid, ssids, bssids):
    """Authorized only if the SSID or the BSSID is explicitly listed."""
    if bssid and bssid.lower() in bssids:
        return True
    if ssid and ssid in ssids:
        return True
    return False


def run(cmd, seconds):
    try:
        subprocess.run(cmd, timeout=seconds + 15, check=False)
    except FileNotFoundError:
        return False
    except subprocess.TimeoutExpired:
        pass
    return True


def capture_pmkid(iface, bssid, channel, seconds, out):
    """Clientless PMKID capture via hcxdumptool. No deauth/attack options are
    passed (``--disable_deauthentication`` where the build supports it)."""
    if not shutil.which("hcxdumptool"):
        return None
    pcapng = out + ".pcapng"
    cmd = ["hcxdumptool", "-i", iface, "-o", pcapng,
           "--enable_status=1", "-c", str(channel)]
    # Newer hcxdumptool is passive by default; older builds take this to be sure.
    probe = subprocess.run(["hcxdumptool", "--help"], capture_output=True, text=True, check=False)
    if "disable_deauthentication" in (probe.stdout + probe.stderr):
        cmd.append("--disable_deauthentication")
    if bssid:
        filt = out + ".filter"
        with open(filt, "w") as fh:
            fh.write(bssid.replace(":", "").lower() + "\n")
        cmd += ["--filterlist_ap=" + filt, "--filtermode=2"]
    run(cmd, seconds if seconds else 120)
    if not os.path.exists(pcapng):
        return None
    hc = out + ".hc22000"
    if shutil.which("hcxpcapngtool"):
        subprocess.run(["hcxpcapngtool", "-o", hc, pcapng], check=False)
        if os.path.exists(hc) and os.path.getsize(hc) > 0:
            return hc
    return pcapng


def capture_passive(iface, bssid, channel, seconds, out):
    """Passive 4-way-handshake capture via airodump-ng (no aireplay/deauth)."""
    if not shutil.which("airodump-ng"):
        return None
    cmd = ["airodump-ng", "-c", str(channel), "-w", out, "--output-format", "pcap"]
    if bssid:
        cmd += ["--bssid", bssid]
    cmd.append(iface)
    run(cmd, seconds if seconds else 120)
    cap = out + "-01.cap"
    return cap if os.path.exists(cap) else None


def main():
    ap = argparse.ArgumentParser(description="authorized passive WPA handshake/PMKID capture")
    ap.add_argument("--iface", required=True, help="monitor-mode interface (e.g. wlan0mon)")
    ap.add_argument("--scope", required=True, help="file of authorized SSIDs/BSSIDs")
    ap.add_argument("--bssid", help="target AP BSSID (recommended)")
    ap.add_argument("--ssid", help="target SSID")
    ap.add_argument("--channel", default="", help="channel to lock to")
    ap.add_argument("--seconds", type=int, default=120, help="capture window")
    ap.add_argument("--out", default="wifi-capture", help="output path prefix")
    ap.add_argument("--root-password", help="prefer the prompt or NOVA_ROOT_PASSWORD")
    args = ap.parse_args()

    if not args.bssid and not args.ssid:
        sys.exit("error: give --bssid and/or --ssid")

    ok, msg = authorize.authenticate(args.root_password)
    if not ok:
        sys.exit(f"[!] not authorized: {msg}")

    ssids, bssids = load_wifi_scope(args.scope)
    if not in_scope(args.ssid, args.bssid, ssids, bssids):
        sys.exit(f"[!] refusing: {args.ssid or args.bssid} is outside the provided scope")

    print(f"[*] passive capture on {args.iface} (no deauth/injection) for "
          f"{args.ssid or args.bssid}, {args.seconds}s", file=sys.stderr)
    result = capture_pmkid(args.iface, args.bssid, args.channel or "1", args.seconds, args.out)
    method = "pmkid"
    if not result:
        result = capture_passive(args.iface, args.bssid, args.channel or "1", args.seconds, args.out)
        method = "passive-handshake"
    if not result:
        sys.exit("[!] nothing captured (install hcxdumptool or airodump-ng; "
                 "a handshake needs a client to reconnect on its own)")

    print(json.dumps({
        "method": method, "capture": result, "scope_file": args.scope,
        "ssid": args.ssid, "bssid": args.bssid,
        "note": "passive capture only; no deauthentication or injection performed",
        "next": f"python3 wifi_crack.py --capture {result} --wordlist <list>",
    }, indent=2))


def _selfcheck():
    assert is_mac("AA:BB:CC:DD:EE:FF") and not is_mac("HomeNet")
    ssids, bssids = {"HomeNet"}, {"aa:bb:cc:dd:ee:ff"}
    assert in_scope("HomeNet", None, ssids, bssids)
    assert in_scope(None, "AA:BB:CC:DD:EE:FF", ssids, bssids)
    assert not in_scope("Neighbor", "00:11:22:33:44:55", ssids, bssids)
    print("wifi_capture self-check: ok")


if __name__ == "__main__":
    if len(sys.argv) == 2 and sys.argv[1] == "--selfcheck":
        _selfcheck()
    else:
        main()

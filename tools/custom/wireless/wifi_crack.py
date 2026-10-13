#!/usr/bin/env python3
"""Offline WPA/WPA2 passphrase recovery from a captured handshake or PMKID.

Takes a capture from wifi_capture.py (hc22000, pcapng or cap), converts it to
the hashcat 22000 format if needed, and runs an offline dictionary/rule/mask
attack with hashcat (preferred, GPU-accelerated) or aircrack-ng. Purely
offline against material you already captured on an authorized network — it
touches no network and no AP.

  python3 wifi_crack.py --capture wifi-capture.hc22000 --wordlist rockyou.txt
  python3 wifi_crack.py --capture handshake-01.cap --wordlist words.txt \\
      --rules best64.rule
  python3 wifi_crack.py --capture wifi-capture.hc22000 --mask '?d?d?d?d?d?d?d?d'

hashcat mode 22000 covers both PMKID and the 4-way handshake. Install hashcat
and hcxtools (hcxpcapngtool), or aircrack-ng, via your Kali tools.
"""

import argparse
import json
import os
import shutil
import subprocess
import sys


def needs_conversion(path):
    """True when the capture is a raw pcap that must become hc22000 first."""
    ext = os.path.splitext(path)[1].lower()
    return ext not in (".hc22000", ".22000")


def to_22000(path):
    """Convert a pcap/pcapng/cap to hashcat 22000 via hcxpcapngtool."""
    if not shutil.which("hcxpcapngtool"):
        sys.exit("error: hcxpcapngtool not found; install hcxtools, or pass an .hc22000 file")
    out = os.path.splitext(path)[0] + ".hc22000"
    subprocess.run(["hcxpcapngtool", "-o", out, path], check=False)
    if not (os.path.exists(out) and os.path.getsize(out) > 0):
        sys.exit("error: conversion produced no hashes (no PMKID/handshake in the capture)")
    return out


def crack_hashcat(hc, wordlist, rules, mask):
    cmd = ["hashcat", "-m", "22000", hc]
    if mask:
        cmd += ["-a", "3", mask]
    else:
        cmd += ["-a", "0", wordlist]
        if rules:
            cmd += ["-r", rules]
    print("[*] " + " ".join(cmd), file=sys.stderr)
    subprocess.run(cmd, check=False)
    show = subprocess.run(["hashcat", "-m", "22000", hc, "--show"],
                          capture_output=True, text=True, check=False)
    found = [ln.split(":")[-1] for ln in show.stdout.splitlines() if ":" in ln]
    return found


def crack_aircrack(cap, wordlist):
    if not wordlist:
        sys.exit("error: aircrack-ng needs --wordlist (it has no mask mode)")
    print(f"[*] aircrack-ng -w {wordlist} {cap}", file=sys.stderr)
    out = subprocess.run(["aircrack-ng", "-w", wordlist, cap],
                         capture_output=True, text=True, check=False).stdout
    for ln in out.splitlines():
        if "KEY FOUND" in ln:
            key = ln.split("[", 1)[-1].rsplit("]", 1)[0].strip()
            return [key] if key else []
    return []


def main():
    ap = argparse.ArgumentParser(description="offline WPA/WPA2 passphrase cracker")
    ap.add_argument("--capture", required=True, help="hc22000, pcapng, or cap file")
    ap.add_argument("--wordlist", help="wordlist for a dictionary attack")
    ap.add_argument("--rules", help="hashcat rules file (dictionary attack only)")
    ap.add_argument("--mask", help="hashcat mask for a brute-force attack (e.g. ?d?d?d?d?d?d?d?d)")
    ap.add_argument("--json", action="store_true", help="JSON output")
    args = ap.parse_args()

    if not os.path.exists(args.capture):
        sys.exit(f"error: no such capture: {args.capture}")
    if not args.wordlist and not args.mask:
        sys.exit("error: give --wordlist (dictionary) or --mask (brute force)")

    if shutil.which("hashcat"):
        hc = to_22000(args.capture) if needs_conversion(args.capture) else args.capture
        found = crack_hashcat(hc, args.wordlist, args.rules, args.mask)
        engine = "hashcat"
    elif shutil.which("aircrack-ng") and not args.mask:
        found = crack_aircrack(args.capture, args.wordlist)
        engine = "aircrack-ng"
    else:
        sys.exit("error: install hashcat (recommended) or aircrack-ng")

    result = {"engine": engine, "capture": args.capture,
              "recovered": found, "cracked": bool(found)}
    if args.json:
        print(json.dumps(result, indent=2))
    elif found:
        print("[+] passphrase(s) recovered:")
        for k in found:
            print(f"    {k}")
    else:
        print("[-] not recovered (try a larger wordlist, rules, or a mask)")


def _selfcheck():
    assert needs_conversion("x.pcapng") and needs_conversion("h-01.cap")
    assert not needs_conversion("x.hc22000") and not needs_conversion("x.22000")
    print("wifi_crack self-check: ok")


if __name__ == "__main__":
    if len(sys.argv) == 2 and sys.argv[1] == "--selfcheck":
        _selfcheck()
    else:
        main()

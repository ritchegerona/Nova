# tools/

Standalone operator tools used alongside NOVA. Nothing here is part of the
Rust crate, the `nova` Python package, or the test suite.

Every tool is categorized by function under `tools/custom/<category>/`. Tools
are self-contained and stdlib-only where possible. They are **not** wired into
the agent tool catalog (`src/tools/`) — the agent reaches them through
`run_command`/`ssh_run`, or you run them directly.

> Use these only on systems and networks you own or have explicit written
> authorization to test.

## Categories

| Category | Purpose |
|----------|---------|
| `inventory/` | Host discovery and baseline drift detection |
| `recon/` | Port scanning, DNS enumeration, WHOIS/RDAP, and OSINT harvesting |
| `web/` | Web misconfiguration scanning, content discovery, TLS audit |
| `cracking/` | Hash identification, offline cracking, wordlist generation |
| `exploitation/` | Authorized-only exploitation (runner + planner) and default-cred hygiene |
| `wireless/` | Wi-Fi rogue-AP detection and wifite wrapper |
| `reporting/` | Report rendering (Markdown → PDF/DOCX) |
| `forensics/` | File and image forensics: metadata, ELA, noise and document analysis |
| `office/` | Reusable Python library: documents, reports, image enhancement, file formatting |

## Inventory

### inventory/
| Tool | Origin | Purpose |
|------|--------|---------|
| `passive_network_inventory.py` | built here | Passive ARP inventory of the local subnet (scapy optional; ARP-cache fallback for non-root). |
| `baseline_comparator.py` | built here | Diff a current inventory against a saved baseline; flags new hosts, MAC changes (possible spoofing), and removals. |

### recon/
| Tool | Origin | Purpose |
|------|--------|---------|
| `port_scanner.py` | built here | Concurrent TCP connect scan with optional banner grabbing; CIDR and target-file input, JSON output. |
| `subdomain_enum.py` | built here | DNS brute-force subdomain enumeration with wildcard detection. |
| `whois_rdap.py` | built here | WHOIS (port 43) and RDAP lookup with IANA referral following; JSON output. |
| `theharvester.py` | third-party wrapper | Wrapper for theHarvester email, subdomain, and host harvesting. |
| `spiderfoot.py` | third-party wrapper | Wrapper for SpiderFoot (200+ OSINT modules). |
| `recon_ng.py` | third-party wrapper | Wrapper for Recon-ng modular OSINT framework. |
| `maltego.py` | third-party wrapper | Wrapper for Maltego CE; GraphML export for visual link analysis. |
| `artex_global.py` | third-party wrapper | Wrapper for ARTEX Global (autonomous LLM multi-agent pentest framework): docker compose up/down/status/logs plus read-only host triage. |

### web/
| Tool | Origin | Purpose |
|------|--------|---------|
| `web_vuln_scan.py` | built here | Read-only scan: security headers, cookie flags, CORS, HTTP methods, exposed paths, directory listing, version disclosure, TLS. |
| `dir_buster.py` | built here | Content discovery with wildcard/soft-404 filtering and extension expansion. |
| `tls_audit.py` | built here | Protocol-version support, negotiated cipher, certificate subject/SAN/expiry. |

### cracking/
| Tool | Origin | Purpose |
|------|--------|---------|
| `hash_identifier.py` | built here | Identify hash formats from prefix/shape (bcrypt, crypt, Office, Kerberos, raw digests, …). |
| `hash_cracker.py` | built here | Multiprocessing dictionary cracker (MD5/SHA*/NTLM/crypt) with mutation rules. |
| `wordlist_generator.py` | built here | Case/leet/suffix wordlist mutations bounded by length and count. |

### exploitation/
| Tool | Origin | Purpose |
|------|--------|---------|
| `authorize.py` | built here | Verify the local root (sudo) password via sudo. Nothing is stored or logged. |
| `exploit_runner.py` | built here | **Authorized-only execution.** Curated, non-destructive proof-of-access checks (traversal read, exposed files, default creds, unauthenticated Redis, anonymous FTP) with evidence metadata. Requires scope file + root (sudo) password. |
| `exploit_planner.py` | built here | Planning surface: maps services/findings to techniques, prerequisites, safe detection steps, evidence and references. Requires scope file + root (sudo) password. |
| `default_cred_check.py` | built here | Small fixed default-credential list against HTTP Basic / FTP, rate-limited, masked output. Requires scope file + root (sudo) password. |

### wireless/
| Tool | Origin | Purpose |
|------|--------|---------|
| `rogue_ap_detector.py` | built here | Compare nearby APs against an authorized SSID→BSSID allow-list (unknown APs, evil twins, spoofing). |
| `wifite_py3_minimal.py` | third-party wrapper (stub) | Minimal Python 3 placeholder for `wifite`; points to upstream. |
| `wifi_recon.py` | built here | Passive Wi-Fi recon + encryption audit; flags open/WEP/WPS/WPA1/TKIP. Live scan (root) or airodump CSV. No injection. |
| `wifi_capture.py` | built here | **Authorized-only** (scope file + sudo): PMKID/passive WPA handshake capture. No deauthentication, no injection, no evil-twin. |
| `wifi_crack.py` | built here | **Authorized-only**: offline WPA/WPA2 passphrase recovery (hashcat 22000 / aircrack-ng) from a captured handshake or PMKID. |

`wifi_capture.py` and `wifi_crack.py` are authorized-only like `exploitation/`:
capture needs a scope file listing the SSIDs/BSSIDs you may test and the local
root password (via `exploitation/authorize.py`). They are passive and offline —
NOVA ships no deauthentication, jamming, packet injection, or rogue/evil-twin
AP tooling, by design. PMKID capture needs neither a client nor a forced
disconnect.

External binaries (install on the Linux host with a monitor-mode adapter):
`sudo apt install aircrack-ng hcxdumptool hcxtools hashcat iw` (Kali has them
preinstalled). Capture also needs a wireless card that supports monitor mode.

### reporting/
| Tool | Origin | Purpose |
|------|--------|---------|
| `generate_report.py` | built here | Render a Markdown report to PDF/DOCX (scenario-specific; hardcoded paths, adjust before use). |

## Usage

```bash
# inventory
python3 tools/custom/inventory/passive_network_inventory.py -o inventory.json
python3 tools/custom/inventory/baseline_comparator.py --current inventory.json --baseline baseline.json

# recon
python3 tools/custom/recon/port_scanner.py 192.168.1.0/24 --top --banners
python3 tools/custom/recon/subdomain_enum.py --domain example.com

# web
python3 tools/custom/web/web_vuln_scan.py --url https://app.example.com
python3 tools/custom/web/dir_buster.py --url https://app.example.com --ext php,html,bak
python3 tools/custom/web/tls_audit.py --host app.example.com

# cracking
python3 tools/custom/cracking/hash_identifier.py 5f4dcc3b5aa765d61d8327deb882cf99
python3 tools/custom/cracking/hash_cracker.py --hash <digest> --wordlist words.txt --rules basic
python3 tools/custom/cracking/wordlist_generator.py --base acme,company2026 -o words.txt

# exploitation (authorized-only)
python3 tools/custom/exploitation/authorize.py check      # verify root password
python3 tools/custom/exploitation/exploit_planner.py --target 10.0.0.5 --scope scope.txt \
    --service "http/Apache/2.4.49"
python3 tools/custom/exploitation/exploit_runner.py --url http://10.0.0.5 \
    --scope scope.txt --all --evidence-dir ./evidence
python3 tools/custom/exploitation/default_cred_check.py --url http://10.0.0.5 \
    --scope scope.txt
```

`scope.txt` holds one CIDR or domain per line (comments with `#` allowed).

## Root-password gate

The exploitation tools refuse to run until the machine's root (sudo) password
verifies. There is nothing to set up — sudo does the checking:

```bash
python3 tools/custom/exploitation/authorize.py check      # verify (prompts)
python3 tools/custom/exploitation/authorize.py status
python3 tools/custom/exploitation/authorize.py clear      # clear sudo timestamp
```

- Verification is delegated to `sudo -S -v`; the password is never stored,
  hashed, or logged by these tools — there is no digest file to protect.
- Supply the password for automation with `NOVA_ROOT_PASSWORD`
  (legacy `NOVA_TOOLS_AUTH_PASSWORD` still accepted) or pipe it via
  `--password-stdin`; avoid `--root-password`, which can appear in process
  listings.
- Failed attempts are rate-limited only by sudo's own policy.

Execution is **authorized-only** and non-destructive: the runner and
default-cred check perform reads and proof-of-access checks only — no payload
delivery, shells, persistence, target writes, or destructive actions.

## Adding a tool

1. Put it in the category folder that matches its function (create one only if
   none fits).
2. Keep it self-contained, stdlib-only where possible, with a docstring
   (purpose, authorization note, usage).
3. Add a row to the matching table above and to `tools/manifest.json`.
4. Never commit credentials, captured data, wordlists, or recovered files.

### forensics/
| Tool | Origin | Purpose |
|------|--------|---------|
| `forensic_toolkit.py` | built here | Runs every available forensic check (installed tools plus the scripts here) on one file. |
| `ela_analysis.py` | built here | Error Level Analysis (ELA) for JPEG manipulation detection; writes ela.png. |
| `ela_stats.py` | built here | 8x8 grid statistics over the ELA map from ela_analysis.py. |
| `noise_check.py` | built here | Noise consistency across image quadrants. |
| `osin_deep_forensic.py` | built here | Deep JPEG forensics: segments, EXIF, 8BIM, entropy, embedded strings. |
| `docx_analysis.py` | built here | Word document metadata and structure analysis; JSON output. |
| `pptx_analysis.py` | built here | PowerPoint metadata and structure analysis; JSON output. |
| `xlsx_analysis.py` | built here | Excel workbook metadata and structure analysis; JSON output. |
| `install_forensic_tools.sh` | built here | Installs the external forensic tools and the Python venv the toolkit uses. |

Python dependencies: `pip install -r tools/custom/requirements.txt`. See `custom/forensics/README.md`.

### office/
| Tool | Origin | Purpose |
|------|--------|---------|
| `office.py` | built here | CLI over the `novaoffice` library (below). |
| `novaoffice/` | built here | Importable package: `documents`, `reports`, `images`, `files`. |
| `test_novaoffice.py` | built here | `python3 -m unittest discover -s tools/custom/office` |

```bash
python3 tools/custom/office/office.py convert notes.md notes.pdf --title "Notes"   # also .docx, .pptx
python3 tools/custom/office/office.py convert data.csv data.xlsx                   # bold frozen header, numbers as numbers
python3 tools/custom/office/office.py image enhance scan.jpg --denoise             # -> scan-enhanced.jpg
python3 tools/custom/office/office.py image compress photo.jpg --max-side 1600     # -> photo-small.jpg
python3 tools/custom/office/office.py format data.json README.md [--check]
```

```python
import sys; sys.path.insert(0, "tools/custom/office")
from novaoffice.reports import Report
r = Report("Monthly sales", author="NOVA")
r.heading("Summary").text("Sales rose **12%**.")
r.table([{"Region": "North", "Total": 1250.5}])
r.save("sales.pdf")            # or .docx, .pptx, .md
```

- Markdown subset: headings, paragraphs, `-`/`1.` lists, pipe tables, code fences,
  `![caption](image)`, `---`; inline `**bold**`, `*italic*`, `` `code` ``.
  No nested lists or links.
- PDFs use the built-in fonts, which cover Latin-1 only (no emoji or CJK).
- Saved images carry no metadata (EXIF/GPS stripped); EXIF rotation is applied.
- `format` handles JSON, CSV, Markdown and plain text; Python goes through
  `ruff format` when it is installed. Other types are left alone.
- Needs python-docx, python-pptx, openpyxl, Pillow and reportlab
  (`pip install -r tools/custom/requirements.txt`); `files` is stdlib only.

## Assistant prototypes (tools/assistant/)

Python prototypes (office, phone, repair history, backup, Project Radar, daily
brief, permissions, time machine, proof mode, device doctor, bootable USB,
learning, care). Each folder has its own README.

`tools/assistant/connect.py` connects `nova-tools` to NOVA as external TOML
tools: 16 marked safe and 3 that ask first (see the lists in the script). It has
not been run on the installed app, so none of them is active there.

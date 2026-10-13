# NOVA care: repair history and phone backup

Used through `nova-tools`. Python standard library only.

- **Repair history** (`Repairs`): opens a record with the phone's readings before the repair, keeps notes, and on closing compares a new reading with the first one. It refuses to close with a different phone. Phones are stored under a scrambled id. The label and notes are stored as typed.
- **Backup** (`backup.start`, `status`, `cancel`): copies the phone in the background, because NOVA stops a tool after 120 seconds. Needs `idevicebackup2` (libimobiledevice) for iPhone and `adb` for Android. It never restores, erases or changes a setting on the phone.
  - Starts only if the computer has room for everything on the phone plus 5 GB.
  - An iPhone backup counts as finished only when the backup's own status says so and its file list exists.

## Before you rely on it

- **Never run on a real phone.** The tests use pretend phone tools. Try it on a phone whose data doesn't matter, and restore from that backup once, before trusting it ahead of a risky repair.
- An iPhone backup leaves out saved passwords, Wi-Fi settings, website history, Health and call history unless backup encryption is on. The owner turns that on in Finder ("Encrypt local backup"). `encrypted` in the result says which kind it is.
- Newer iPhones may ask for their passcode on the screen at each backup.
- **Android: only shared storage** (photos, downloads, documents). No apps, messages or settings. A finished copy only means that adb reported no error and copied something.
- Backups hold very private data and stay in the private folder until someone deletes them. Nothing here deletes them.
- If the computer sleeps or restarts, the backup is reported as stopped. Start a new one.

Tests: `python -m unittest discover -s tests`

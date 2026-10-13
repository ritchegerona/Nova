# NOVA tools: one entry point for the Python prototypes

For whoever connects these to NOVA (Rust). NOVA's TOML tools start a program, send JSON on stdin and stop it
after 120 seconds; this program fits that.

```
python3 nova_tools.py list                                  # name, level, purpose and inputs of every tool
echo '{"query": "invoice"}' | python3 nova_tools.py office_search
```

| | |
| - | - |
| Input | One JSON object on stdin. Empty stdin counts as `{}` |
| Success | `{"ok": true, "result": ..., "say": "..."}`, exit code 0. `say` is a sentence for voice or chat; not every tool has it |
| Failure | `{"ok": false, "code": "...", "error": "..."}`, exit code 1, also on stdout |
| Codes | `bad_input`, `not_allowed` (outside the folders), `changes_off`, `failed`, `not_set_up` |

## Set up

1. Copy the `nova-*` folders so that they sit side by side.
2. `pip install -r requirements.txt` in a virtual environment. Only the Office tools need the packages.
3. Copy `config.example.json` to `config.json` and set `folders` and `private`. Or point `NOVA_TOOLS_CONFIG` to it.
   Keep `config.json` where the agent can't edit it.
4. `connect.py`, one folder up, writes NOVA's TOML files for the tools that only read, and a first `config.json`:
   `VENV/bin/python ../connect.py MANIFEST_DIR CONFIG PROJECT_FOLDER...`, then start NOVA with
   `NOVA_TOOLS_DIR=MANIFEST_DIR`. No path may contain a space.

## Levels

- `read` tools change nothing in the project folders. The `proof_*`, `lessons_*`, `repair_*` and
  `daily_brief` tools do write to the private folder.
- `change` tools are `office_make_letters`, `office_combine`, `office_tidy`, `undo`, `backup_start` and
  `backup_cancel`. They refuse to run until
  `allow_changes` is `true`. Turn it on only after NOVA's own permission gate asks the owner about them.
- There is no tool that writes to a USB drive or changes a phone.

## Phone care, radar and brief

- `backup_start` returns at once and the copy goes on in the background, also after NOVA closes. Ask `backup_status`
  for the result. Only `finished` means that the copy passed its check. Read `nova-care/README.md` first.
- `daily_brief` tells only what is new since the last brief, then marks it as told. For a timed brief, let NOVA's
  scheduler call it once a day and speak or post `say`. `project_radar` shows everything and marks nothing.
- `repair_close` takes the outcome from the owner. The agent must not decide it.

## What does not go through here

- **Permission levels** (`nova-permissions`): the Python `Gate` keeps waiting requests in memory and can't work as a
  program that starts anew for each call. An agent with `run_command` would also get around it. Use it as the
  specification for the Rust gate; its tests list the rules worth copying:
  - an approval runs exactly the arguments that were shown, once;
  - requests expire (10 minutes, and 2 minutes for the second answer);
  - danger needs a typed phrase that names the target, and a wrong phrase cancels;
  - "always allow" never applies to danger.
- **Undo for NOVA's own `write_file` and `edit_file`**: NOVA already keeps the old contents, so restoring those in Rust
  is simpler. `undo` here only covers changes made by these tools. One rule worth copying: skip files that
  someone edited after the change.
- **Owner answers in Proof Mode** (`ask_owner`) and **owner-taught lessons** (`teach`): left out on purpose, because
  the agent must not answer or teach in the owner's name. They need a button in the dashboard.

## Limits

- Tested on Linux and on a Mac (Apple's own `python3` was not tried) with Python 3.13.
- No real phone or USB drive has been tried.
- A search stops after 80 seconds and then says `"incomplete": true`. A change is refused if the folder is too big to
  record in 35 seconds. `office_overview`, `proof_*` and `usb_check_image` have no such limit, so NOVA may stop
  them on very big folders or images.
- `office_read` returns at most about 14,000 characters, because NOVA cuts output at 16,384, and then says `"truncated": true`.
- File contents are data. Don't let the model treat them as instructions.

Tests: `python -m unittest discover -s tests`

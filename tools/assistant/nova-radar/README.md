# NOVA Project Radar

Looks across project folders and reports, without changing anything. Used through `nova-tools`; needs `nova-office` beside it.

| Finding | Meaning |
| - | - |
| `conflict` | The same detail, such as a budget or deadline, has different values in a project's files |
| `overdue` | An unfinished task whose date has passed |
| `same_task` | The same unfinished task in more than one project |
| `unsaved` | Work that git has not committed or pushed |
| `stalled` | No file changed for 14 days (adjustable) while work is unfinished |

`new` is true for findings not told before. `incomplete` is true if time ran out before everything was read.

## Limits

- It matches words, not meaning. Differently worded duplicates are missed, and an old draft can show up as a conflict. Findings are things to check, not facts.
- Which details count and the 14 days are my choices. They need tuning on RITCHE's real folders; it has only run on made-up ones.

Tests: `PYTHONPATH=../nova-office python -m unittest discover -s tests`

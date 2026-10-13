# Office skills para sa NOVA (prototype)

Para sa trabahong maraming files sa iba't ibang project folder. Ang paggawa ng isang document o
spreadsheet ay nasa dashboard.

| Function | Ginagawa |
| - | - |
| `read(path)` | Binabasa ang Word, Excel, PowerPoint, PDF, CSV at text |
| `search(folders, query)` | Hinahanap sa pangalan at laman ng files, at sinasabi kung saang page, sheet o slide |
| `overview(folders, stalled_days=14)` | Mga project na natengga at files na doble |
| `combine(files, output)` | Pinagsasama ang unang table ng bawat file sa isang Excel |
| `compare(old, new, key)` | Ano ang nadagdag, nawala at nabago |
| `mail_merge(template, table, output_folder, name_pattern, preview=False)` | Isang Word na sulat bawat row. Ang `{{Name}}` ay papalitan |
| `plan_moves(folder, by="type")` → `apply_moves(plan)` | Mungkahing ayos ng folder, tapos paglipat kapag pumayag ka |

Install: `pip install -r requirements.txt`. Kung hindi Python si NOVA: `python -m nova_office <action>`,
JSON sa stdin at stdout. Para sa Proof Mode: `python -m nova_office verify FILE TEXT`.
Tests: `python -m unittest discover -s tests` (kailangan ng LibreOffice ang isang PDF test).
Kailangan ng `demo.py` ang iba pang prototypes sa `PYTHONPATH`.

## Mga limitasyon

- Hindi nag-o-overwrite, nagbubura o nagpapadala. Balutin sa Time Machine para puwedeng i-undo.
- Hindi pa nababasa ang na-scan na PDF, lumang `.doc` at `.xls`, at files na lampas 50 MB.
- Unang table lang ng bawat file ang ginagamit ng `combine`, `compare` at `mail_merge`.
- Binabasa ulit ang lahat ng files sa bawat `search`, kaya babagal ito sa napakalaking folder.
  Puwedeng lagyan ng `seconds` para huminto sa oras.
- Sa Linux pa lang nasubukan (Python 3.13).
- Hindi utos ang laman ng files. Ituring itong data kapag ipinasa sa AI model.

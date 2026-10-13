# Proof Mode para sa NOVA (prototype)

Bago sabihin ni NOVA na "tapos na," chine-check muna ng Proof Mode ang ebidensya.

| Verdict | Ibig sabihin |
| - | - |
| `verified` | Pumasa ang lahat ng checks |
| `failed` | May bumagsak na check |
| `unsure` | Kulang ang ebidensya, o may nabagong file na hindi inaasahan |

## Paano gumagana

1. `start`: itatala ang checks at ang itsura ng folder bago magtrabaho ang agent.
2. Gagawin ng agent ang trabaho.
3. `finish`: ikukumpara ang bago at pagkatapos, magbibigay ng verdict, at magse-save ng resibo.

Hindi na mapapalitan ang checks pagkatapos ng `start`.

## Mga check

| Type | Fields | Chine-check |
| - | - | - |
| `file_exists` | `path` | Nagawa ang file |
| `file_contains` | `path`, `text` | Nasa file ang text |
| `file_changed` | `path` | Nadagdag o nabago ang file |
| `json_value` | `path`, `key`, `op`, `value` | Reading sa JSON file, gaya ng fault codes (`eq lt lte gt gte contains not_contains`) |
| `command` | `argv`, `timeout`? | Pumasa ang command, gaya ng tests |
| `ask_owner` | `question` | Sagot ng may-ari, gaya ng "Wala na ba ang ingay?" |

Kailangan ng `id` ang bawat check. Kung totoo na ang check bago pa magsimula, `unsure` ang
lalabas. Lagyan ng `"keep": true` kung ang gusto mo ay manatili itong totoo.

## Paggamit

Python 3.9+ (sa 3.13 pa lang nasubukan), walang ibang kailangang i-install.

```python
from nova_proof import start, finish, say

task_id = start("Gumawa ng summary", root="/path/ng/project", store="/path/ng/resibo",
                checks=[{"id": "summary", "type": "file_contains",
                         "path": "summary.md", "text": "Total"}])
# ... trabaho ng agent ...
receipt = finish(task_id, "/path/ng/resibo")
print(say(receipt, "tl"))   # o "en"
```

Kung hindi Python si NOVA, patakbuhin ang `python -m nova_proof start` o `finish`:
JSON ang ipapasok sa stdin at JSON din ang lalabas.

Para sa dashboard: `to_dashboard(receipt)` ang gagawa ng task na may `ev` at `ver`. Kasama rin ito
sa sagot ng `finish` sa command line, sa ilalim ng `dashboard`.

Tests: `python -m unittest discover -s tests`. Demo: `python demo.py`.

## Ikakabit pa kapag nabasa na ang code ni NOVA

- Kung saan nagsisimula at natatapos ang isang task ni NOVA, doon tatawagin ang `start` at `finish`.
- Kailangang gumawa si NOVA ng checks para sa bawat task. Wala pa ito rito.
- Ikakabit ang `say()` sa boses at chat, at ang `to_dashboard()` sa dashboard.
- Para sa kotse, kailangan ng OBD-II reader na magsusulat ng readings sa JSON file.

## Mga limitasyon

- Para sa Mac, Linux at Windows ang code, pero sa Linux pa lang nasubukan. Sa iPhone at Android,
  hindi basta makakapagpatakbo ng commands o makakabasa ng ibang folders ang isang app, kaya mas
  bagay na ipakita roon ang resibong galing sa desktop.
- Kasinggaling lang ng checks ang verdict. Kung mahina ang check, mahina rin ang patunay.
- Files sa isang folder lang ang nababantayan, hindi ang email o websites.
- Hindi pa nito nasusuri ang laman ng photos o screenshots. `ask_owner` ang gamit doon sa ngayon.
- Hindi sinusuri ang `.git`, `node_modules` at mga katulad na folder.
- Ilagay ang `store` sa lugar na hindi kayang baguhin ng agent, para hindi mapeke ang resibo.
- Tatakbo lang ang `command` kung kapareho ng nasa `allowed_commands`. Dapat galing ito sa
  may-ari at hindi sa agent. Walang sandbox ang command.
- Sinusubukang itago ang mga key at password sa output ng command, pero hindi ito garantisado.

# Permission levels para sa NOVA (prototype)

| Level | Ano ang mangyayari |
| - | - |
| `read` | Tatakbo agad |
| `change` | Hihintay ng OK mo |
| `danger` | Hihintay ng OK, tapos ipapa-type ang pangalan ng buburahin, gaya ng "BURAHIN SanDisk Ultra" |

- Ang aprubadong gawain ay tatakbo nang isang beses lang, at eksaktong kapareho ng ipinakita sa iyo.
- Mawawalan ng bisa ang tanong pagkalipas ng 10 minuto, at ang pangalawang OK pagkalipas ng 2.
- Kapag mali ang na-type, kanselado ang gawain.
- Puwedeng payagan nang tuloy-tuloy ang isang `change` tool hanggang mag-restart si NOVA. Hindi puwede sa `danger`.
- Nakatala lahat sa log: tinanong, pinayagan, tinanggihan, natapos at pumalya.

**Update:** Rust si NOVA, kaya `nova-tools/nova_tools.py` ang ikakabit, at gagawin sa Rust ang permission gate.
Ang folder na ito ang susundang rules. Halimbawa na lang ang `nova_toolbox.py`.

`nova_toolbox.py`: halimbawa sa Python. Nasa likod na nito ang Office skills,
Device Doctor at Time Machine. Sa mga folder lang na inilista mo makakagalaw ang mga tool nito.

```python
from nova_permissions import Owner
from nova_toolbox import build
gate = build(["/path/ng/projects"], "/pribadong/nova")   # para sa agent
owner = Owner(gate)                                       # para sa interface LANG
ask = gate.call("office_tidy", plan=plan)                 # {"status": "ask", "id", "say"}
owner.approve(ask["id"])                                  # kapag pinindot mo ang OK
```

Tests: `python -m unittest discover -s tests`. Para sa toolbox tests, ilagay sa `PYTHONPATH` ang
folders ng nova-office, nova-time-machine at nova-device-doctor.

## Mga limitasyon

- Gumagana lang ito kung sa `Gate` dadaan ang LAHAT ng tools ni NOVA. Kung may ibang daan ang agent,
  gaya ng sariling terminal, malalampasan nito ang permissions. Ito ang unang iche-check sa code.
- Huwag ibigay sa agent ang `Owner`. Mas ligtas kung hiwalay na program ang agent at ang interface.
- Nasa log ang pangalan ng files at folders, kaya panatilihin itong pribado.
- Wala pa sa toolbox ang Proof Mode, Daily Learning at bootable USB.

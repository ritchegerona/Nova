# Daily Learning para sa NOVA (prototype)

Natututo si NOVA araw-araw, pero sa napatunayang gawa lang.

| Status | Ibig sabihin |
| - | - |
| `trial` | Galing sa isang `verified` na task. Mungkahi pa lang |
| `trusted` | Nakatulong sa 3 o higit pang magkaibang task, at 80% pataas ang tagumpay |
| `retired` | Dalawang beses o higit pang pumalya at hindi lamang ang tagumpay. Hindi na ginagamit |
| `owner` | Itinuro ng may-ari. Siya lang ang makakapag-alis |

```python
from nova_learning import Learning, say_day

nova = Learning("/path/ng/lessons.json")
tips = nova.recall(["car", "p0301"])                     # bago magsimula ang task
nova.record(receipt, used=[t["id"] for t in tips])       # pagkatapos, gamit ang Proof Mode receipt
nova.learn("Ilipat muna ang coil", ["car", "p0301"], receipt)
print(say_day(nova.day()))                               # ulat sa gabi
```

Lalabas lang ang isang lesson kapag tugma ang lahat ng tags nito sa sitwasyon.
Kung hindi Python si NOVA: `python -m nova_learning <action>`, JSON sa stdin at stdout.
Python 3.9+ (sa 3.13 sa Linux pa lang nasubukan), walang ibang kailangang i-install.
Tests: `python -m unittest discover -s tests`. Demo: `python demo.py`.

## Ikakabit pa

- Si NOVA (ang AI model niya) ang magsusulat ng lesson at tags pagkatapos ng task. Wala pa ito rito.
- Receipt na galing mismo sa Proof Mode ang ibigay, hindi gawa ng agent.
- Ituring na payo ang lesson, hindi utos. Hindi nito nilalampasan ang pagpayag ng may-ari.

## Mga limitasyon

- Nadadagdagan ang alam ni NOVA, pero hindi nagbabago ang AI model mismo.
- Kapag maraming lessons ang ginamit sa isang task, pare-pareho silang tatanggap ng resulta.
- Ang 3 tagumpay, 80% at 2 palya ay panimulang tantiya ko. Aayusin kapag may totoong gamit na.
- Hinaharang ang mukhang password, pero hindi ito garantisado.
- Isang program lang dapat ang sumusulat sa lessons file sa isang oras.

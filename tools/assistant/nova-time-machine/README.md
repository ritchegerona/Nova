# Time Machine para sa NOVA (prototype)

Ipinapakita muna ni NOVA ang babaguhin niya sa files, at puwede mo itong ipabalik.

## Dalawang paraan

- **`propose` → `apply`**: ililista ni NOVA ang edits, makikita mo ang diff, at saka lang isusulat
  kapag pumayag ka. Hindi itutuloy kung may nagbago sa file pagkatapos ng preview.
- **`begin` → `done`**: ibinabalot sa ibang trabahong gumagalaw ng files, gaya ng paglilinis ng folder.

Parehong puwedeng i-`undo`. Ang undo mismo ay puwede ring i-undo (redo).
Kung may in-edit ka pagkatapos ng task, hindi iyon gagalawin ng undo. Sasabihin lang ito ni NOVA.

```python
from nova_time_machine import propose, apply, latest, undo, say

plan = propose("I-update ang budget", "/path/ng/project", {"plan.md": "Budget: 8000\n"}, "/path/ng/store")
print(say(plan))                       # "Babaguhin ko ang 1 file: plan.md. Itutuloy ko ba?"
apply(plan["plan_id"], "/path/ng/store")   # pagkatapos lang pumayag ng may-ari

# "NOVA, ibalik mo"
print(say(undo(latest("/path/ng/project", "/path/ng/store"), "/path/ng/store")))
```

`latest` ay `None` kapag wala nang maibabalik. May `history`, `preview_undo` at `forget` din.
Kung hindi Python si NOVA: `python -m nova_time_machine <action>`, JSON sa stdin at stdout.

Python 3.9+ (sa 3.13 pa lang nasubukan), walang ibang kailangang i-install.
Tests: `python -m unittest discover -s tests`. Demo: `python demo.py`.

## Ikakabit pa kapag nabasa na ang code ni NOVA

- Padaanin sa `propose` at `apply` ang file edits ni NOVA, at sa `begin` at `done` ang iba pa.
- Ikabit ang "ibalik mo" sa boses at chat, at ang diff at history sa dashboard.
- Pagsamahin sa Proof Mode: kapag `failed` ang verdict, puwedeng mag-alok si NOVA ng undo.

## Mga limitasyon

- **May kopya ng files mo ang `store`, pati ng mga sikreto gaya ng `.env`.** Hindi ito naka-encrypt.
  Ilagay ito sa pribadong lugar at huwag i-upload. Burahin ang luma gamit ang `forget`.
- Hindi nababawi ang nasa labas ng folder: email, websites, databases at iba pa.
- Hindi kinokopya ang links, files na lampas 100 MB, `.git`, `node_modules` at mga katulad.
  Iuulat ang nabagong links at malalaking file, pero hindi ang nasa loob ng `.git` at `node_modules`.
- Isang task lang dapat sa bawat folder sa isang oras. Kung may ibang nag-edit habang bukas ang
  `begin`, mabibilang iyon na gawa ng task.
- Kinokopya ang buong folder sa unang gamit, kaya babagal ito sa napakalaking project.
- Mga kumpletong text file ang tinatanggap ng `propose`.
- Para sa Mac, Linux at Windows ang code, pero sa Linux pa lang nasubukan.

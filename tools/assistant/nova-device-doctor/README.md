# Device Doctor para sa NOVA (prototype)

Tinitingnan ni NOVA ang phone sa USB nang walang binabago. iPhone muna, kasama na ang Android.

| | iPhone | Android |
| - | - | - |
| Battery | health %, cycles, charge | kondisyon, init, charge |
| Storage | libre at kabuuan | libre at kabuuan |
| System | model, iOS, activation | model, Android, security patch |
| Kapag hindi makabasa | kulang sa trust, recovery mode | kulang sa pahintulot, offline, bootloader |

```python
from nova_device_doctor import scan, examine, say
found = scan()
print(say(found))
report = examine("iphone", found["devices"][0]["id"], save="phone.json")
print(say(report))
```

O `python -m nova_device_doctor scan` at `examine`, JSON sa stdin at stdout.

## Kailangan sa laptop

- Python 3.9+
- iPhone: [libimobiledevice](https://libimobiledevice.org/). Sa Mac: `brew install libimobiledevice`.
  Para makita ang recovery mode, kailangan din ang `irecovery`.
- Android: `adb` (Android platform-tools), at naka-on ang USB debugging sa phone.
- Sa phone: i-unlock at pindutin ang Trust o Allow.

## Kaligtasan

- Nasa `tools.py` ang listahan ng mga command na puwedeng patakbuhin. Pagbasa lang lahat. Hindi
  tatakbo ang restart, erase, flash o install.
- Hindi isinasama sa report ang serial number, IMEI, phone number at pangalan ng phone.
  Nasa sagot ng `scan` ang id ng phone dahil kailangan ito ng `examine`.

## Mga limitasyon

- **Hindi pa nasusubukan sa totoong phone.** Kunwaring sagot ng phone ang gamit ng tests, na isinulat ko
  ayon sa format ng tools. Baka may kailangang ayusin sa unang totoong subok.
- Ang 80% na battery health at ang 500 o 1000 cycles ay
  [design target ng Apple](https://support.apple.com/en-us/106348), hindi utos na magpalit ng battery.
- Sariling tantiya ko ang mga hangganan ng storage (10% at 5%) at ng init ng battery (45 degrees).
- Code ng model ang lumalabas, gaya ng `iPhone14,5`.
- Hindi nito nakikita ang sira ng screen, camera, speaker o board.

Tests: `python -m unittest discover -s tests -t .`. Demo: `python demo.py`.

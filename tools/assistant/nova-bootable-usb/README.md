# Bootable USB para sa NOVA (prototype)

1. `list_drives()`: USB drives lang ang ililista, sa Mac, Windows at Linux. Hindi kasama ang system disk,
   internal na disk, read-only, at mas malaki sa 2 TB.
2. `check_image(path, sha256)`: tinitingnan kung bootable ang image at kung tugma sa SHA-256 ng gumawa.
3. `plan(...)`: tinitiyak na kasya, tapos ipinapakita kung ano ang mabubura.
4. `write(...)`: isinusulat, binabasa ulit, at ikinukumpara sa image.

**Naka-off ang pagsulat sa totoong drive.** `SimulatedDrive` lang ang tinatanggap ng `write`.
Dapat idaan ang `write` sa permission levels bilang `danger`. Nasa `demo.py` ang halimbawa.

## Anong image ang kaya

- **Linux at iba pang direktang naisusulat:** kaya.
- **Windows:** hindi pa. Kailangan nito ang [Ventoy](https://www.ventoy.net/en/doc_start.html) o katulad na
  tool. Windows at Linux lang ang installer na nasa guide ng Ventoy, walang Mac.

## Tungkol sa bilis

Nakadepende ang bilis sa USB drive at port, hindi lang sa program. Gumamit ng USB 3 na drive at port.
Sa Ventoy, isang beses lang ihahanda ang drive, tapos kokopyahin na lang ang mga ISO.

## Bago i-on ang totoong drive

- Idagdag ang pag-unmount, admin permission, at pagbasang hindi galing sa cache ng computer.
- Sa Mac, walang serial number sa listahan, kaya dapat isang USB lang ang nakasaksak.
- Subukan muna sa USB na walang laman na mahalaga.
- Totoong `lsblk` ng Linux ang nasubukan, pero walang nakasaksak na USB. Gawa-gawang sagot ang ginamit
  para sa Mac at Windows.

Command line: `python -m nova_bootable list_drives|check_image|plan`, JSON sa stdin at stdout. Walang
command na nagsusulat sa drive.

Tests: `python -m unittest discover -s tests -t .`. Kailangan ng `demo.py` ang nova-permissions sa `PYTHONPATH`.

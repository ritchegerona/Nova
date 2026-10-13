#!/usr/bin/env python3
"""Taglish-aware Piper front-end for NOVA's local voice.

Drop-in for the `piper` CLI as NOVA calls it (`-m MODEL [-s ID] -i TEXT -f WAV`),
so it is configured as `[voice] piper_program` with no Rust change.

Piper has no Tagalog voice and its espeak-ng build has no Tagalog rules, so a
Tagalog word read by an English voice comes out anglicised ("ngayon" → "en-gay-on").
This front-end keeps one voice for the whole reply and pronounces each word by
its language:

* English words → the voice's own espeak phonemes (`en-gb-x-rp`).
* Tagalog words → a rule-based G2P: Tagalog spelling is near-phonemic
  (five pure vowels, `ng` = /ŋ/, tapped `r`, penultimate stress by default).
* Taglish affixes are split: `nag-check`, `mag-save`, `i-open` → Tagalog
  prefix + English root.

Word language: a Tagalog lexicon first, then the system English word list
(/usr/share/dict/words), then spelling cues. Short words that exist in both
languages (`may`, `at`, `na`, `pa`, `sa`, …) follow the sentence: Tagalog only
when the sentence has other Tagalog words.

Engines (`--chain`, default `piper`; `nova-piper` passes NOVA_TTS_CHAIN, i.e.
`[voice] tts_chain`, default offline `mms,piper`), tried in order until one produces audio:

* `edge`  Microsoft Edge neural voice fil-PH-AngeloNeural (online, Filipino accent,
          handles Taglish). Sends the reply text to Microsoft. Bounded by a timeout.
* `mms`   Meta MMS-TTS Tagalog (facebook/mms-tts-tgl, CC BY-NC 4.0), offline.
          Tagalog only, so text with no Tagalog words skips to the next engine.
* `piper` the `-m` Piper voice with the Taglish G2P below, offline.

Run with the Piper venv's python. `--selftest` checks classification and G2P.
"""

from __future__ import annotations

import argparse
import re
import sys
import wave
from functools import lru_cache
from pathlib import Path

# Strongly Tagalog words (never English). Function words, pronouns, common
# verbs/adverbs and particles: enough to anchor a sentence as Tagalog.
TAGALOG = set(
    """
    ako ikaw ka siya kami tayo kayo sila ko mo niya namin natin ninyo nila akin
    iyo kanya amin atin inyo kanila ito iyan iyon dito diyan doon ngayon kanina
    mamaya bukas kahapon ang ng mga nang ay si sina kay kina ni nina para pero
    kasi dahil kung kapag habang hanggang tapos saka lang lamang din rin daw raw
    naman nga yata sana pala po opo ho oo hindi huwag wala walang mayroon meron
    may roon gusto ayaw kailangan puwede pwede dapat baka siguro talaga sobra
    medyo konti kaunti marami lahat bawat isa dalawa tatlo apat lima anim pito
    walo siyam sampu ano sino saan kailan bakit paano ilan alin magkano
    salamat maraming paki pakisuyo sige tara teka sandali ba eh kaya kahit
    gawin ginawa gagawin ginagawa sabi sinabi sabihin alam tingnan tignan
    tingin kita kitang nakita makita bigay ibigay binigay kunin kinuha punta
    pumunta pupunta balik bumalik babalik tulong tumulong tulungan magandang
    maganda gabi umaga hapon tanghali araw linggo buwan taon oras ngayong
    trabaho bahay kotse pera pagkain tubig kain kumain inom uminom tulog
    matulog gising gumising sige ayos okay lang mabuti masaya malungkot
    nandito nandiyan nandoon andito andiyan andyan ganito ganyan ganoon
    kaysa mas pinaka sobrang napaka siguradong tama mali bago luma malaki
    maliit mahal mura bilis bagal mabilis mabagal madali mahirap sabay
    """.split()
)

# Words that are also common English: Tagalog only in a Tagalog sentence.
AMBIGUOUS = {"may", "at", "na", "pa", "sa", "ka", "ba", "din", "man", "pang", "nag", "mag", "on", "i", "o"}

PREFIXES = ("ipina", "ipinag", "pina", "pinag", "nag", "mag", "pag", "ma", "na", "ka", "i", "in", "pa")

VOWELS = "aeiou"
G2P_SINGLE = {
    "a": "a", "e": "ɛ", "i": "i", "o": "o", "u": "u",
    "b": "b", "d": "d", "g": "g", "h": "h", "k": "k", "l": "l", "m": "m",
    "n": "n", "p": "p", "r": "ɾ", "s": "s", "t": "t", "w": "w", "y": "j",
    # Loan letters, read the Filipino way.
    "c": "k", "f": "f", "j": "dʒ", "q": "k", "v": "b", "x": "ks", "z": "s", "ñ": "nj",
}


@lru_cache(maxsize=1)
def english_words() -> frozenset[str]:
    try:
        text = Path("/usr/share/dict/words").read_text(errors="ignore")
    except OSError:
        return frozenset()
    return frozenset(w.lower() for w in text.split() if len(w) > 1)


def is_english(word: str) -> bool:
    """In the English word list, directly or after a regular inflection
    (`systems`, `logs`, `checked`, `running`): web2 lists base forms only."""
    eng = english_words()
    if word in eng:
        return True
    for suffix, back in (("ies", "y"), ("es", ""), ("s", ""), ("ed", ""), ("ed", "e"),
                         ("ing", ""), ("ing", "e"), ("ly", ""), ("er", ""), ("ers", "")):
        if word.endswith(suffix) and len(word) - len(suffix) >= 3:
            if word[: len(word) - len(suffix)] + back in eng:
                return True
    return False


def looks_english(word: str) -> bool:
    """Spelling cues for words in neither list."""
    if re.search(r"[cfjqvxz]|th|sh|ph|ck|ee|oo|ght|tion$|[^aeiou]e$", word):
        return True
    return False


def classify(word: str) -> str:
    """'tl', 'en', 'ambiguous', or 'mixed' (Tagalog prefix + English root)."""
    w = word.lower()
    if w in AMBIGUOUS:
        return "ambiguous"
    if w in TAGALOG:
        return "tl"
    if "-" in w:
        return "mixed"
    if is_english(w):
        return "en"
    for p in PREFIXES:
        root = w[len(p):]
        if w.startswith(p) and len(root) >= 3 and is_english(root) and looks_english(root):
            return "mixed"
    return "en" if looks_english(w) else "tl"


def split_affix(word: str) -> tuple[str, str]:
    """`nag-check` / `nagcheck` → ('nag', 'check')."""
    if "-" in word:
        head, _, tail = word.partition("-")
        return head, tail
    w = word.lower()
    for p in PREFIXES:
        if w.startswith(p) and is_english(w[len(p):]):
            return word[: len(p)], word[len(p):]
    return word, ""


# Common words whose stress is not the default penultimate one (or whose
# everyday pronunciation differs from the spelling).
LEXICAL = {
    "mga": "maˈŋa", "ngayon": "ŋaˈjon", "hindi": "hinˈdiʔ", "ako": "aˈko",
    "ikaw": "iˈkaw", "siya": "ʃa", "kayo": "kaˈjo", "tayo": "taˈjo",
    "sila": "siˈla", "dito": "diˈto", "doon": "doˈʔon", "wala": "waˈla",
    "salamat": "saˈlamat", "po": "po", "opo": "ˈʔopo", "oo": "ˈʔoʔo",
    "ng": "naŋ", "lang": "laŋ", "naman": "naˈman", "talaga": "taˈlaga",
}


def tagalog_ipa(word: str) -> str:
    """Rule-based Tagalog G2P with penultimate stress."""
    w = word.lower()
    if w in LEXICAL:
        return LEXICAL[w]
    phones: list[str] = []
    i = 0
    while i < len(w):
        if w.startswith("ng", i):
            phones.append("ŋ")
            i += 2
            continue
        ch = w[i]
        if ch in G2P_SINGLE:
            phones.append(G2P_SINGLE[ch])
        elif ch in "ŋɐɛɾ":
            phones.append(ch)
        i += 1
    # Stress: before the onset of the penultimate syllable (vowel nuclei).
    nuclei = [k for k, p in enumerate(phones) if p in ("a", "ɛ", "i", "o", "u")]
    if len(nuclei) >= 2:
        v = nuclei[-2]
        onset = v - 1 if v > 0 and phones[v - 1] not in ("a", "ɛ", "i", "o", "u") else v
        phones.insert(onset, "ˈ")
    return "".join(phones)


TOKEN = re.compile(r"[A-Za-zÑñ]+(?:-[A-Za-zÑñ]+)*|[0-9]+|[^\sA-Za-zÑñ0-9]+")


def segments(text: str) -> list[tuple[str, str]]:
    """Splits text into ('en'|'tl', chunk) runs, punctuation kept in place."""
    tokens = TOKEN.findall(text)
    kinds = [classify(t) if t[0].isalpha() else "punct" for t in tokens]
    tagalog_sentence = any(k in ("tl", "mixed") for k in kinds)
    runs: list[tuple[str, str]] = []

    def push(lang: str, chunk: str) -> None:
        if runs and runs[-1][0] == lang:
            runs[-1] = (lang, runs[-1][1] + " " + chunk)
        else:
            runs.append((lang, chunk))

    for tok, kind in zip(tokens, kinds):
        if kind == "punct":
            # Punctuation rides with the run before it (keeps espeak pauses).
            if runs:
                runs[-1] = (runs[-1][0], runs[-1][1] + tok)
            continue
        if tok.isdigit():
            push("en", tok)
        elif kind == "ambiguous":
            push("tl" if tagalog_sentence else "en", tok)
        elif kind == "mixed":
            head, tail = split_affix(tok)
            push("tl", head)
            if tail:
                push("en", tail)
        else:
            push(kind, tok)
    return runs


def tagalog_phonemes(chunk: str) -> str:
    out = []
    for tok in TOKEN.findall(chunk):
        out.append(tagalog_ipa(tok) if tok[0].isalpha() else tok)
    # Re-join words with spaces, punctuation attached to the previous word.
    text = ""
    for piece in out:
        text += piece if re.fullmatch(r"[^\w\sˈ]+", piece) else (" " + piece if text else piece)
    return text


def phonemes_for(text: str, espeak_voice: str) -> list[str]:
    from piper_tts.phonemize_espeak import EspeakPhonemizer
    import unicodedata

    phonemizer = EspeakPhonemizer()
    out: list[str] = []
    for lang, chunk in segments(text):
        if out:
            out.append(" ")
        if lang == "tl":
            out.extend(unicodedata.normalize("NFD", tagalog_phonemes(chunk)))
        else:
            for sentence in phonemizer.phonemize(espeak_voice, chunk):
                out.extend(sentence)
    return out


EDGE_VOICE = "fil-PH-AngeloNeural"
EDGE_TIMEOUT_S = 8.0
MMS_DIR = Path.home() / ".local/share/nova/voices/mms-tts-tgl"
FFMPEG = next((p for p in ("/opt/homebrew/bin/ffmpeg", "/usr/local/bin/ffmpeg") if Path(p).exists()), "ffmpeg")


def write_wav(audio, sample_rate: int, wav_path: str) -> None:
    import numpy as np

    pcm = (np.clip(audio, -1.0, 1.0) * 32767).astype("<i2").tobytes()
    with wave.open(wav_path, "wb") as out:
        out.setnchannels(1)
        out.setsampwidth(2)
        out.setframerate(sample_rate)
        out.writeframes(pcm)


def synthesize(model: str, speaker: int | None, text: str, wav_path: str) -> None:
    from piper_tts import PiperVoice, SynthesisConfig

    voice = PiperVoice.load(model)
    phonemes = phonemes_for(text, voice.config.espeak_voice)
    ids = voice.phonemes_to_ids(phonemes)
    audio = voice.phoneme_ids_to_audio(ids, SynthesisConfig(speaker_id=speaker))
    if isinstance(audio, tuple):
        audio = audio[0]
    write_wav(audio, voice.config.sample_rate, wav_path)


def synthesize_edge(text: str, wav_path: str, voice: str = EDGE_VOICE) -> None:
    import asyncio
    import subprocess

    import edge_tts

    mp3 = wav_path + ".mp3"
    try:
        asyncio.run(asyncio.wait_for(edge_tts.Communicate(text, voice).save(mp3), EDGE_TIMEOUT_S))
        # Edge pads ~0.2 s before, ~0.9 s after and ~1 s between sentences:
        # trim the ends and cap inner pauses at 0.3 s, a natural speaking rhythm.
        trim = "silenceremove=start_periods=1:start_threshold=-45dB:start_silence={}"
        inner = "silenceremove=stop_periods=-1:stop_duration=0.3:stop_silence=0.3:stop_threshold=-45dB"
        af = ",".join([trim.format(0.03), inner, "areverse", trim.format(0.15), "areverse"])
        subprocess.run([FFMPEG, "-y", "-loglevel", "error", "-i", mp3, "-af", af, wav_path], check=True, timeout=30)
    finally:
        Path(mp3).unlink(missing_ok=True)


def synthesize_mms(text: str, wav_path: str) -> None:
    import os

    os.environ["HF_HUB_OFFLINE"] = "1"  # never reach for the network: this is the offline engine
    import torch
    from transformers import AutoTokenizer, VitsModel

    tokenizer = AutoTokenizer.from_pretrained(MMS_DIR, local_files_only=True)
    model = VitsModel.from_pretrained(MMS_DIR, local_files_only=True)
    inputs = tokenizer(text.lower(), return_tensors="pt")
    if inputs["input_ids"].shape[-1] < 2:
        raise ValueError("nothing MMS can pronounce")
    with torch.no_grad():
        audio = model(**inputs).waveform[0].numpy()
    write_wav(audio, model.config.sampling_rate, wav_path)


def has_tagalog(text: str) -> bool:
    return any(lang == "tl" for lang, _ in segments(text))


def speak_chain(chain: list[str], model: str | None, speaker: int | None, text: str, wav_path: str) -> str:
    """Runs engines in order; returns the one that produced audio."""
    errors = []
    for i, entry in enumerate(chain):
        engine, _, choice = entry.partition(":")  # `edge:en-US-GuyNeural` picks the Edge voice
        try:
            if engine == "edge":
                synthesize_edge(text, wav_path, choice or EDGE_VOICE)
            elif engine == "mms":
                if not has_tagalog(text) and i + 1 < len(chain):
                    continue  # English-only text: MMS Tagalog would garble it
                synthesize_mms(text, wav_path)
            elif engine == "piper":
                if not model:
                    raise ValueError("no -m model")
                synthesize(model, speaker, text, wav_path)
            else:
                raise ValueError(f"unknown engine {engine!r}")
            if Path(wav_path).stat().st_size > 44:
                Path(wav_path + ".engine").write_text(engine)  # NOVA reads and deletes this
                return engine
            raise ValueError("empty audio")
        except Exception as e:  # noqa: BLE001 - any failure moves to the next engine
            errors.append(f"{engine}: {e}")
    raise RuntimeError("; ".join(errors) or "no engine")


def selftest() -> None:
    assert classify("ngayon") == "tl"
    assert classify("computer") == "en"
    assert classify("nag-check") == "mixed"
    assert split_affix("nag-check") == ("nag", "check")
    assert tagalog_ipa("ngayon") == "ŋaˈjon", tagalog_ipa("ngayon")
    assert tagalog_ipa("salamat") == "saˈlamat", tagalog_ipa("salamat")
    assert tagalog_ipa("mga") == "maˈŋa", tagalog_ipa("mga")
    assert tagalog_ipa("kanina") == "kaˈnina", tagalog_ipa("kanina")
    assert classify("systems") == "en" and classify("logs") == "en"
    runs = segments("Sige po, i-check ko ang server ngayon.")
    assert [lang for lang, _ in runs] == ["tl", "en", "tl", "en", "tl"], runs
    assert [lang for lang, _ in segments("Lahat ng systems ay online na.")] == ["tl", "en", "tl", "en", "tl"]
    # An English sentence keeps ambiguous words English.
    assert [lang for lang, _ in segments("May I check the server at noon?")] == ["en"]
    assert has_tagalog("Salamat po") and not has_tagalog("All systems online.")
    print("selftest ok")


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("-m", "--model")
    ap.add_argument("-s", "--speaker", type=int)
    ap.add_argument("-i", "--input-file")
    ap.add_argument("-f", "--output-file")
    ap.add_argument("--chain", default="piper", help="engines in order: edge,mms,piper")
    ap.add_argument("--selftest", action="store_true")
    ap.add_argument("--explain", metavar="TEXT", help="print the language runs for TEXT")
    args = ap.parse_args()
    if args.selftest:
        selftest()
        return 0
    if args.explain:
        for lang, chunk in segments(args.explain):
            print(f"{lang}: {chunk}")
        return 0
    if not (args.input_file and args.output_file):
        ap.error("-i and -f are required")
    text = Path(args.input_file).read_text(encoding="utf-8").strip()
    if not text:
        return 1
    chain = [e.strip() for e in args.chain.split(",") if e.strip()]
    try:
        engine = speak_chain(chain, args.model, args.speaker, text, args.output_file)
    except RuntimeError as e:
        print(f"nova-voice: all engines failed: {e}", file=sys.stderr)
        return 1
    print(f"nova-voice: {engine}", file=sys.stderr)
    return 0


if __name__ == "__main__":
    sys.exit(main())

# Language support

minipipe ships with the `en-ru-uk` recognizer baked into the exe, so it transcribes English, Russian
and Ukrainian offline the moment you run it. Every other language is a one-click download in
**Settings → Transcription** — the list is fetched live from the
[tinyasr models folder](https://github.com/dkaraush/tinyasr/tree/main/models), so it always matches
what's actually published.

Each recognizer is a single file, 30–40 MB, downloaded once into `<data>/models` and used offline
from then on. Installing one switches to it immediately and sets the language to match.

## European

| Recognizer | Size | Languages |
|---|---:|---|
| `be.tzf` | 36.8 MB | Belarusian |
| `bg-sr-hr-bs-sl-mk.tzf` | 36.8 MB | Bulgarian, Serbian, Croatian, Bosnian, Slovene, Macedonian |
| `en-es-it-pt.tzf` | 32.2 MB | English, Spanish, Italian, Portuguese |
| `fr-de.tzf` | 32.3 MB | French, German |
| `hu-fi-et.tzf` | 37.8 MB | Hungarian, Finnish, Estonian |
| `lt-lv.tzf` | 36.8 MB | Lithuanian, Latvian |
| `nl-sv-no-da-is-af.tzf` | 38.3 MB | Dutch, Swedish, Norwegian, Danish, Icelandic, Afrikaans |
| `pl-cs-sk.tzf` | 31.8 MB | Polish, Czech, Slovak |
| `ro-sq.tzf` | 36.8 MB | Romanian, Albanian |
| `ru`/`uk`/`en` | built in | English, Russian, Ukrainian — no download needed |

## Americas

| Recognizer | Size | Languages |
|---|---:|---|
| `en-es-it-pt.tzf` | 32.2 MB | English, Spanish, Italian, Portuguese |

## Middle East & Africa

| Recognizer | Size | Languages |
|---|---:|---|
| `ar.tzf` | 31.3 MB | Arabic |
| `en-fa.tzf` | 30.1 MB | English, Persian (Farsi) |
| `fa.tzf` | 35.8 MB | Persian (Farsi) |
| `he.tzf` | 37.8 MB | Hebrew |
| `ku.tzf` | 36.8 MB | Kurdish |
| `tr-az.tzf` | 31.3 MB | Turkish, Azerbaijani |

## Caucasus & Central Asia

| Recognizer | Size | Languages |
|---|---:|---|
| `am.tzf` | 36.7 MB | Armenian |
| `ka-hy.tzf` | 36.8 MB | Georgian, Armenian |
| `kk-ky.tzf` | 37.8 MB | Kazakh, Kyrgyz |
| `tt-ba.tzf` | 37.8 MB | Tatar, Bashkir |
| `tk.tzf` | 36.8 MB | Turkmen |
| `uz.tzf` | 34.2 MB | Uzbek |

## South Asia

| Recognizer | Size | Languages |
|---|---:|---|
| `gu-bn-pa-si-or-as.tzf` | 38.3 MB | Gujarati, Bengali, Punjabi, Sinhala, Odia, Assamese |
| `hi-mr-ur.tzf` | 31.8 MB | Hindi, Marathi, Urdu |
| `ta-te-kn-ml.tzf` | 38.7 MB | Tamil, Telugu, Kannada, Malayalam |

## East & Southeast Asia

| Recognizer | Size | Languages |
|---|---:|---|
| `id-ms.tzf` | 31.3 MB | Indonesian, Malay |
| `ja.tzf` | 38.8 MB | Japanese |
| `km` (`en-km.tzf`) | 30.1 MB | Khmer |
| `my.tzf` | 35.8 MB | Burmese |
| `th-lo.tzf` | 36.8 MB | Thai, Lao |
| `vi.tzf` | 36.8 MB | Vietnamese |
| `yue.tzf` | 39.7 MB | Cantonese |
| `zh.tzf` | 37.2 MB | Chinese (Mandarin) |

## Other

| Recognizer | Size | Languages |
|---|---:|---|
| `bn.tzf` | 35.8 MB | Bengali |
| `el.tzf` | 35.8 MB | Greek |
| `mn.tzf` | 36.7 MB | Mongolian |
| `tg.tzf` | 36.7 MB | Tajik |
| `ko.tzf` | 37.8 MB | Korean |

---

**38 recognizers, 1.36 GB if you install all of them.** Most people need one or two.

The filenames carry 73 distinct language codes between them. tinyasr's own README claims 75 languages,
which I have not reconciled — the difference is probably script variants (Chinese simplified vs
traditional, Japanese kanji/hiragana/katakana) that share a recognizer rather than getting their own
code. Treat the filenames as authoritative: the code a `.tzf` actually reports is what you can select.

Two notes:

- Some languages appear in more than one recognizer — Spanish is in `en-es-it-pt`, Bengali in both
  `bn` and `gu-bn-pa-si-or-as`, Armenian in `am` and `ka-hy`. Pick whichever bundle suits the other
  languages you need.
- Installing a recognizer **replaces** the active one; it doesn't merge them. If you install
  `fr-de`, the UI's language dropdown becomes `fr` and `de` and the built-in English goes away until
  you switch back. Recognizers you've downloaded stay on disk, and you can switch between them from
  the same dropdown at any time without re-downloading.

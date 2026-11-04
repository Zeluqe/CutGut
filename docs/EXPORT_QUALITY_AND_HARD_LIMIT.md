# CutGut — Jakość Eksportu i Gwarancja Twardego Limitu Rozmiaru

Dokumentacja techniczna mechanizmu kodowania wideo, budżetowania bajtowego, obsługi nowoczesnych kodeków (AV1, HEVC, H.264), wykrywania enkoderów sprzętowych oraz pętli korekty rozmiaru.

---

## 1. Wybór Kodeka i Wymagania Sprzętowe

Aplikacja CutGut obsługuje trzy główne standardy kompresji wideo:

| Kodek | Opis i Przeznaczenie | Enkoder GPU (NVIDIA) | Enkoder GPU (AMD) | Enkoder CPU (Fallback) | Kompatybilność Odtwarzania |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **H.264 / AVC** | Maksymalna kompatybilność ze wszystkimi urządzeniami | `h264_nvenc` | `h264_amf` | `libx264` (2-pass / 1-pass) | **Pełna (100%)**: Discord, przeglądarki, starsze telefony i konsole |
| **HEVC / H.265** | Wysoka wydajność kompresji (~30–40% lepsza jakość niż H.264) | `hevc_nvenc` | `hevc_amf` | `libx265` (2-pass / 1-pass) | **Częściowa**: Wymaga wsparcia dekodera HEVC w systemie/przeglądarce odbiorcy |
| **AV1** | Następna generacja, najwyższa ostrość i wydajność przy małych limitach | `av1_nvenc` (RTX 40xx+) | `av1_amf` (RDNA 3+) | `libsvtav1` | **Zależna od odbiorcy**: Wymaga nowszego sprzętu lub przeglądarek Chrome/Edge/Firefox |

### Wykrywanie Dostępności i Jawny Fallback
- Dostępność każdego enkodera nie jest ustalana jedynie na podstawie listy tekstowej `ffmpeg -encoders`, lecz poprzez **rzeczywiste kodowanie testowe 1 klatki** (`color=c=black:s=256x256:d=0.04`) do sinka `null`.
- Wymiar min. 256x256 zapobiega fałszywym odrzuceniom ze strony architektury NVENC (która odrzuca klatki mniejsze niż 64–128 px).
- Wyniki testów są **cache'owane w pamięci** (`_ENCODER_SUPPORT_CACHE`), co eliminuje wielokrotne uruchamianie podprocesów.
- W przypadku żądania kodowania sprzętowego AV1 na karcie bez wsparcia NVENC AV1 (np. RTX 20/30 series), następuje **jawny fallback** do enkodera CPU (`libsvtav1`), o czym użytkownik jest natychmiast informowany w logach oraz GUI, a plan kompresji zostaje przeliczony pod faktycznie używany silnik.

---

## 2. Matematyka Budżetu Bajtowego i Twardy Limit

### Definicja MB
Wszystkie limity rozmiaru w CutGut bazują na ścisłej definicji dziesiętnej:
$$\text{Twardy Limit (Hard Limit)} = \text{target\_mb} \times 1\,000\,000\text{ bajtów}$$
Przykłady:
- **20 MB (Discord Free)** = dokładnie $20\,000\,000$ bajtów.
- **10 MB (Legacy / Small)** = dokładnie $10\,000\,000$ bajtów.
- **50 MB (Nitro Basic)** = dokładnie $50\,000\,000$ bajtów.
- **500 MB (Nitro Full)** = dokładnie $500\,000\,000$ bajtów.

### Bezpieczny Cel Planowania (Planning Budget)
Aby wyjściowy plik nie przekroczył twardego limitu przez wariancję multipleksowania kontenera MP4, początkowy plan bitrate wideo celuje w:
$$\text{Cel Budżetowy} = \text{target\_mb} \times 1\,000\,000 \times 0.980\text{ bajtów}$$
Pozostawia to bezpieczny margines 2.0% (~400 KB dla 20 MB) na nagłówki kontenera MP4, tabelę indeksów (`moov atom`) i ewentualne fluktuacje klatek kluczowych.

### Uwzględnianie Audio i Kontenera
1. **Badanie obecności audio**: Jeśli źródło nie zawiera ścieżki dźwiękowej (`video_info.audio_codec is None`), budżet audio wynosi $0\text{ bps}$. Całość dostępnych bajtów trafia do strumienia wideo.
2. **Narzut kontenera**:
   $$\text{Overhead} = 30\,000 + (\text{duration\_s} \times 350)\text{ bajtów}$$
3. **Bitrate wideo**:
   $$\text{net\_video\_bytes} = \text{target\_bytes} - \text{audio\_bytes} - \text{overhead\_bytes}$$
   $$\text{video\_kbps} = \max\left(\left\lfloor \frac{\text{net\_video\_bytes} \times 8}{\text{duration\_s} \times 1000} \right\rfloor, 30\right)$$
4. **Weryfikacja nierealnego limitu**: Jeśli $\text{net\_video\_bytes} \le 0$ lub obliczony bitrate wyniósłby poniżej 30 kbps, operacja zostaje wstrzymana z czytelnym błędem `EncodingError`, proponując skrócenie klipu lub podniesienie limitu MB. Nigdy nie jest zgłaszany sukces dla pliku ponad limitem.

---

## 3. Profile Jakości i Rate Control dla NVENC

Dla enkoderów NVIDIA NVENC (`h264_nvenc`, `hevc_nvenc`, `av1_nvenc`) wdrożono zaawansowane parametry sterowania strumieniem VBR:
- **Preset**: `p6` dla trybu wysokiej jakości (HQ) oraz `p3` dla trybu szybkiego (Fast).
- **Tuning**: `-tune hq`.
- **Multipass**: `-multipass fullres` (sprzętowa analiza makrobloków w pełnej rozdzielczości podczas jednej sesji kodowania na układzie NVENC — nie jest to mylone z dwuprzebiegową pełną analizą pliku CPU).
- **Lookahead**: `-rc-lookahead 32` dla przewidywania trudnych scen (dym, cząsteczki, ogień).
- **Adaptive Quantization**: `-spatial-aq 1` oraz `-temporal-aq 1` (weryfikowane dynamicznie dla danego sterownika za pomocą `get_nvenc_quality_options()`).
- **Ograniczenie pików**: `-maxrate {v_kbps}k -bufsize {v_kbps}k` zapobiegające przestrzeleniom rozmiaru na scenach dynamicznych.

---

## 4. Bezpieczna Pętla Korekty Rozmiaru (Source-Based Retry Loop)

Każdy eksport jest zapisywany do **unikalnego pliku tymczasowego** w katalogu `temp/`.
Po zakończeniu procesu FFmpeg następuje rygorystyczna weryfikacja:

1. **Test rozmiaru**: $\text{actual\_size} \le \text{hard\_limit\_bytes}$.
2. **Jeśli limit został przekroczony**:
   - Plik tymczasowy zostaje usunięty.
   - Bitrate wideo zostaje przeliczony na podstawie zmierzonego stosunku:
     $$\text{corrected\_kbps} = \text{current\_vkbps} \times \left(\frac{\text{hard\_limit\_bytes}}{\text{actual\_size}}\right) \times 0.98$$
   - Kodowanie jest ponawiane **Z ORYGINALNEGO ŹRÓDŁA**, zachowując **dokładnie ten sam kodek, preset, filtry i audio** wybrane przez użytkownika.
   - Dla NVENC w trakcie korekty włączany jest rygorystyczny tryb sprzętowy CBR (`-rc:v cbr`), gwarantujący nienaruszanie zadanego sufitu bitrate.
   - Pętla korekty wykonuje **maksymalnie 3 próby**.
   - Aplikacja **nigdy nie przełącza korekty automatycznie na libx264 veryfast**.
3. **Przeniesienie na ścieżkę docelową**:
   - Dopiero po potwierdzeniu, że plik jest w 100% poprawny i nie przekracza limitu bajtów, następuje atomowe przeniesienie (`shutil.move`) na docelową ścieżkę.
   - W razie anulowania (`CancellationToken`) lub błędu, wszystkie pliki tymczasowe są natychmiast sprzątane, a oryginalny plik wejściowy oraz ewentualny wcześniejszy plik wyjściowy pozostają nietknięte.

---

## 5. Bezstratny Remux (Stream Copy)

Gdy klip mieści się bezpośrednio w limicie rozmiaru:
- Remux jest dozwolony tylko wtedy, gdy kadr nie został przycięty (`crop_box is None` lub `original`), a kodek źródłowy odpowiada żądanemu kodekowi docelowemu.
- Jeśli użytkownik wybrał AV1, a źródło to H.264, remux jest zablokowany, aby zrealizować kompresję do żądanego formatu.
- Rozmiar remuksowanego pliku jest weryfikowany po zakończeniu: jeśli przekracza limit, plik tymczasowy jest usuwany i CutGut płynnie przechodzi do pełnego kodowania.

---

## 6. Próbka Jakości (Quality Preview)

Funkcja podglądu próbki (`create_quality_preview`) współdzieli z głównym eksportem tę samą funkcję budowania parametrów:
`build_encoder_video_args(encoder_name, v_kbps, speed, pass_num=0)` oraz `build_audio_stream_args(has_audio, a_kbps)`.
Dzięki temu 6-sekundowy wycinek testowy dokładnie odzwierciedla ostrość, artefakty i zachowanie wybranego kodeka w finalnym pliku.

---

## 7. Jak Uruchomić Eksport AV1

### W GUI:
1. Uruchom program: `python gui.py`
2. Otwórz plik wideo (`[ Otwórz film ]` lub przeciągnij i upuść).
3. W sekcji **Konfiguracja eksportu** (lewa karta):
   - W liście **Kodek wideo:** wybierz **AV1 (Nowa generacja)**.
   - W liście **Silnik / Preset:** wybierz **NVIDIA NVENC AV1 GPU (Wysoka jakość)** (jeśli posiadasz kartę RTX 40xx+) lub **Procesor CPU (libsvtav1 Jakość)**.
   - Wybierz limit (np. 20 MB dla Discorda).
4. Kliknij **[ Przytnij i kompresuj ]** lub **[ Dodaj do kolejki ]**.

### W CLI:
```bash
# Eksport klipu z kodekiem AV1 i limitem 20 MB:
python cli.py "film.mp4" -s 10.0 -e 30.0 -t 20mb --codec av1 --speed hq

# Analiza planu bitrate i gęstości bitowej AV1 przed kodowaniem:
python cli.py "film.mp4" -t 20mb --codec av1 --explain-plan

# Wygenerowanie 6-sekundowej próbki jakości AV1 wokół 15 sekundy:
python cli.py "film.mp4" -t 20mb --codec av1 --preview-at 15.0
```

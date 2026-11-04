import argparse
import sys
import os
import time
from typing import Optional

if hasattr(sys.stdout, 'reconfigure'):
    try: sys.stdout.reconfigure(encoding='utf-8')
    except Exception: pass
if hasattr(sys.stderr, 'reconfigure'):
    try: sys.stderr.reconfigure(encoding='utf-8')
    except Exception: pass

import encoder

__version__ = "202608240-7-0"

def parse_target_mb(val: str) -> float:
    v = val.lower().replace('mb', '').replace('m', '').strip()
    try:
        return float(v)
    except ValueError:
        return 20.0

def parse_crop_arg(crop_str: str, info: encoder.VideoInfo, align: str = "center") -> Optional[encoder.CropBox]:
    if not crop_str or crop_str.lower() in ('original', 'none', 'auto'):
        return encoder.CropBox(0, 0, info.width, info.height, "original")
        
    c = crop_str.lower().strip()
    if c in ('9:16', 'shorts', 'tiktok', 'reels'):
        return encoder.calculate_default_crop(info.width, info.height, "9:16", align)
    elif c in ('1:1', 'square', 'kwadrat'):
        return encoder.calculate_default_crop(info.width, info.height, "1:1", align)
    elif c in ('16:9', 'landscape', 'poziom'):
        return encoder.calculate_default_crop(info.width, info.height, "16:9", align)
    elif ':' in c:
        parts = [int(p) for p in c.split(':')]
        if len(parts) == 4:
            return encoder.CropBox(x=parts[2], y=parts[3], w=parts[0], h=parts[1], ratio_type="custom")
            
    return encoder.CropBox(0, 0, info.width, info.height, "original")

def main():
    parser = argparse.ArgumentParser(
        description=f'CutGut CLI v{__version__} - Quality & Hard-Limit Export | Smart video trimming & compression tool.'
    )
    parser.add_argument('-v', '--version', action='version', version=f'%(prog)s {__version__}')
    parser.add_argument('inputs', nargs='+', help='Ścieżka lub ścieżki do plików wideo')
    parser.add_argument('-s', '--start', type=float, default=0.0, help='Czas początku w sekundach (domyślnie 0.0)')
    parser.add_argument('-e', '--end', type=float, default=None, help='Czas końca w sekundach (domyślnie całość)')
    parser.add_argument('-t', '--target', default='20mb', help='Docelowy twardy limit rozmiaru: 20mb (domyślnie), 10mb, 50mb, 500mb lub dowolna liczba MB')
    parser.add_argument(
        '--codec',
        choices=['h264', 'hevc', 'av1'],
        default=None,
        help='Wybierz kodek wideo: h264 (szeroka zgodność), hevc (wysoka wydajność), av1 (nowoczesna maksymalna kompresja)'
    )
    parser.add_argument(
        '--speed',
        choices=['hq', 'fast', 'balanced'],
        default='hq',
        help='Profil szybkości / presetu: hq (najwyższa jakość, wolniejszy), fast (szybki), balanced (zrównoważony CPU)'
    )
    parser.add_argument(
        '--encoder',
        choices=['nvenc', 'nvenc_fast', 'amf', 'amf_fast', 'cpu', 'cpu_fast', 'hevc', 'hevc_nvenc', 'av1_nvenc', 'av1_cpu'],
        default=None,
        help='Wybór silnika (kompatybilność wsteczna): nvenc, amf, cpu, hevc, av1_nvenc...'
    )
    parser.add_argument(
        '--preset',
        choices=['discord', 'nitro', 'shorts_hq', 'shorts_20mb', 'tiktok', 'square'],
        default=None,
        help='Szybki profil społecznościowy: discord (16:9/20MB), nitro (16:9/50MB), shorts_hq (9:16/50MB), shorts_20mb (9:16/20MB), square (1:1/20MB)'
    )
    parser.add_argument(
        '--crop',
        default=None,
        help='Kadrowanie wideo: original, 9:16 (Shorts), 1:1 (Kwadrat), 16:9 lub w:h:x:y'
    )
    parser.add_argument(
        '--crop-align',
        choices=['center', 'left', 'right'],
        default='center',
        help='Pozycja kadru: center (domyślnie), left, right'
    )
    parser.add_argument(
        '--screenshot-at',
        type=float,
        default=None,
        help='Zapisz stop-klatkę w podanym momencie (w sekundach) jako bezstratny plik PNG'
    )
    parser.add_argument('-o', '--output', default=None, help='Ścieżka do pliku wyjściowego (dla pojedynczego pliku)')
    parser.add_argument('--output-dir', default=None, help='Docelowy folder dla wygenerowanych plików wideo / PNG')
    parser.add_argument(
        '--cleanup',
        choices=['never', 'ask', 'trash', 'delete'],
        default='never',
        help='Polityka usuwania pliku źródłowego: never (domyślnie), ask, trash (do Kosza), delete (trwale)'
    )
    parser.add_argument(
        '--explain-plan',
        action='store_true',
        help='Wyświetl szczegółową analizę planu bitrate, parametrów enkodera i gęstości bppf przed kodowaniem'
    )
    parser.add_argument(
        '--preview-at',
        type=float,
        default=None,
        help='Wygeneruj 6-sekundową próbkę jakości wokół podanego czasu (w sekundach) z identycznymi parametrami'
    )

    args = parser.parse_args()

    # Rozstrzygnięcie kodeka i szybkości
    if args.codec:
        chosen_codec = encoder.VideoCodec(args.codec)
        speed = args.speed
        prefer_hw = (speed in ('hq', 'fast'))
    elif args.encoder:
        parsed_codec, parsed_speed, prefer_hw = encoder.parse_preset_mode(args.encoder)
        chosen_codec = parsed_codec
        speed = parsed_speed
    else:
        best = encoder.get_best_available_encoder()
        chosen_codec, speed, prefer_hw = encoder.parse_preset_mode(best)

    resolved = encoder.resolve_encoder(chosen_codec, speed=speed, prefer_hardware=prefer_hw)
    if resolved.is_fallback and resolved.fallback_reason:
        print(f"[CutGut INFO] {resolved.fallback_reason}")

    target_mb = parse_target_mb(args.target)
    crop_arg = args.crop

    # Obsługa gotowych presetów społecznościowych
    if args.preset == 'discord':
        target_mb = 20.0
        crop_arg = crop_arg or '16:9'
    elif args.preset == 'nitro':
        target_mb = 50.0
        crop_arg = crop_arg or '16:9'
    elif args.preset == 'shorts_hq':
        target_mb = 50.0
        crop_arg = crop_arg or '9:16'
    elif args.preset == 'shorts_20mb':
        target_mb = 20.0
        crop_arg = crop_arg or '9:16'
    elif args.preset == 'tiktok':
        target_mb = 50.0
        crop_arg = crop_arg or '9:16'
    elif args.preset == 'square':
        target_mb = 20.0
        crop_arg = crop_arg or '1:1'

    out_dir = args.output_dir if args.output_dir else encoder.get_default_output_dir()
    os.makedirs(out_dir, exist_ok=True)

    # 1. Obsługa screenshotów PNG (--screenshot-at)
    if args.screenshot_at is not None:
        for inp in args.inputs:
            if not os.path.exists(inp): continue
            info = encoder.probe_video(inp)
            crop_box = parse_crop_arg(crop_arg, info, args.crop_align)
            base_name = os.path.splitext(os.path.basename(inp))[0]
            png_path = os.path.join(out_dir, f"CutGut_{base_name}_{int(args.screenshot_at*1000)}ms.png")
            print(f"Zapisywanie klatki PNG z {os.path.basename(inp)} w punkcie {args.screenshot_at:.2f}s...")
            saved = encoder.extract_frame_png(inp, args.screenshot_at, png_path, crop_box)
            print(f"  -> Zapisano klatkę: {saved}\n")
        return

    # 2. Obsługa generowania próbki jakości (--preview-at)
    if args.preview_at is not None:
        for inp in args.inputs:
            if not os.path.exists(inp): continue
            info = encoder.probe_video(inp)
            crop_box = parse_crop_arg(crop_arg, info, args.crop_align)
            plan = encoder.calculate_plan(
                info, max(args.start, 0.0), args.end or info.duration, target_mb,
                codec=resolved.codec, speed=speed, input_path=inp, crop_box=crop_box
            )
            print(f"Tworzenie próbki jakości dla {os.path.basename(inp)} w punkcie {args.preview_at:.2f}s (Kodek: {resolved.codec.value.upper()}, Enkoder: {resolved.encoder_name})...")
            sample = encoder.create_quality_preview(inp, args.preview_at, plan, codec=resolved.codec, speed=speed)
            print(f"  -> Gotowa próbka: {sample}\n")
        return

    # 3. Budowanie kolejki EncodeJob
    jobs: list[encoder.EncodeJob] = []
    for idx, inp in enumerate(args.inputs):
        if not os.path.exists(inp):
            print(f'Pominięto (brak pliku): {inp}', file=sys.stderr)
            continue
            
        try:
            info = encoder.probe_video(inp)
        except Exception as e:
            print(f'Błąd odczytu {inp}: {e}', file=sys.stderr)
            continue

        start_s = max(args.start, 0.0)
        end_s = args.end if args.end is not None else info.duration
        
        if end_s <= start_s:
            print(f'Pominięto {inp}: czas końca ({end_s}s) <= początek ({start_s}s)', file=sys.stderr)
            continue

        crop_box = parse_crop_arg(crop_arg, info, args.crop_align)
        crop_tag = f"_{crop_box.ratio_type.replace(':', '_')}" if (crop_box and crop_box.ratio_type != "original") else ""

        if args.output and len(args.inputs) == 1:
            out_file = args.output
        else:
            base_name = os.path.splitext(os.path.basename(inp))[0]
            out_file = encoder.generate_output_filepath(output_dir=out_dir, base_name=f"{base_name}{crop_tag}")

        job = encoder.EncodeJob(
            job_id=str(idx + 1),
            input_path=inp,
            output_path=out_file,
            start_s=start_s,
            end_s=end_s,
            target_mb=target_mb,
            preset_mode=resolved.encoder_name,
            codec=resolved.codec.value,
            preset_speed=speed,
            cleanup_policy=args.cleanup,
            crop_box=crop_box
        )
        jobs.append(job)

    if not jobs:
        print('Brak prawidłowych zadań do przetworzenia.', file=sys.stderr)
        sys.exit(1)

    print(f'=== CutGut CLI v{__version__} | Kolejka zadań: {len(jobs)} ===')
    print(f'Kodek: {resolved.codec.value.upper()} | Enkoder: {resolved.encoder_name} | Profil: {speed.upper()}')
    print(f'Limit twardy: {target_mb:.2f} MB ({encoder.get_hard_limit_bytes(target_mb):,} B) | Czyszczenie: {args.cleanup}\n')

    if args.explain_plan:
        print('--- Analiza planu eksportu i gęstości bitowej ---')
        for j in jobs:
            info = encoder.probe_video(j.input_path)
            plan = encoder.calculate_plan(
                info, j.start_s, j.end_s, j.target_mb,
                codec=resolved.codec, speed=speed, input_path=j.input_path, crop_box=j.crop_box
            )
            q = plan['quality']
            crop_str = f" [Kadr: {j.crop_box.ratio_type}]" if (j.crop_box and j.crop_box.ratio_type != "original") else ""
            print(f"Plik: {os.path.basename(j.input_path)}{crop_str}")
            print(f"  Zakres: {j.start_s:.2f}s - {j.end_s:.2f}s ({plan['duration_s']:.2f}s)")
            print(f"  Wyjście: {plan['out_width']}x{plan['out_height']} @ {plan['out_fps']:.0f} FPS")
            print(f"  Bitrate: wideo ~{plan['video_kbps']} kbps | audio ~{plan['audio_kbps']} kbps (Gęstość: {q.bppf} bppf)")
            print(f"  Twardy limit: {plan['hard_limit_bytes']:,} B | Cel bitrate: {plan['target_bytes']:,} B")
            print(f"  Ocena: [{q.label}] - {q.description}")
            if q.tip:
                print(f"  Wskazówka: {q.tip}")
            print()

    def on_progress(p: encoder.ProgressUpdate):
        bar_len = 25
        filled = int(bar_len * p.percent / 100.0)
        bar = '=' * filled + '-' * (bar_len - filled)
        sys.stdout.write(f'\r  [{p.stage[:25]}] [{bar}] {p.percent:5.1f}% | {p.speed:>5} | ETA: {p.eta_s:4.1f}s ')
        sys.stdout.flush()

    for idx, job in enumerate(jobs, 1):
        crop_desc = f" [Kadr: {job.crop_box.ratio_type}]" if (job.crop_box and job.crop_box.ratio_type != "original") else ""
        print(f'[{idx}/{len(jobs)}] Przetwarzanie: {os.path.basename(job.input_path)}{crop_desc} ({job.start_s:.2f}s - {job.end_s:.2f}s)')
        try:
            res_path = encoder.encode_video(
                input_path=job.input_path,
                output_path=job.output_path,
                start_s=job.start_s,
                end_s=job.end_s,
                target_mb=job.target_mb,
                codec=resolved.codec,
                speed=speed,
                progress_callback=on_progress,
                crop_box=job.crop_box
            )
            print() # Nowa linia po pasku postępu
            actual_size = os.path.getsize(res_path)
            hard_limit = encoder.get_hard_limit_bytes(job.target_mb)
            print(f'  -> Sukces! Zapisano: {res_path}')
            print(f'     Rozmiar: {actual_size:,} B / {actual_size/1_000_000:.2f} MB (Twardy limit: {hard_limit:,} B)')

            # Czyszczenie źródła
            if job.cleanup_policy in (encoder.SourceCleanupPolicy.TRASH.value, encoder.SourceCleanupPolicy.DELETE_PERMANENTLY.value):
                policy = encoder.SourceCleanupPolicy(job.cleanup_policy)
                ok, c_msg = encoder.cleanup_source_file(job.input_path, res_path, policy)
                print(f'     [{c_msg}]')
        except Exception as e:
            print()
            print(f'  -> BŁĄD przetwarzania {job.input_path}: {e}', file=sys.stderr)
        print()

    print('Zakończono przetwarzanie kolejki CutGut.')

if __name__ == '__main__':
    main()

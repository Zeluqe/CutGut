import os
import sys
import subprocess
import time
import json
import re
import shutil
import urllib.request
import zipfile
import functools
import threading
from enum import Enum
from dataclasses import dataclass
from typing import Optional, Callable

if os.name == 'nt':
    import ctypes
    from ctypes import wintypes

__version__ = "202608240-7-0"

CREATE_NO_WINDOW = 0x08000000 if os.name == 'nt' else 0

def parse_version(v: str) -> tuple[int, int, int]:
    clean = re.sub(r'^[^\d]*', '', v.strip())
    parts = clean.split('-')
    try:
        data_part = int(parts[0]) if len(parts) > 0 else 0
        extra_part = int(parts[1]) if len(parts) > 1 else 0
        fixy_part = int(parts[2]) if len(parts) > 2 else 0
        return (data_part, extra_part, fixy_part)
    except Exception:
        return (0, 0, 0)

def is_version_newer(current: str, candidate: str) -> bool:
    return parse_version(candidate) > parse_version(current)

def get_base_dir() -> str:
    if getattr(sys, 'frozen', False):
        return os.path.dirname(sys.executable)
    return os.path.dirname(os.path.abspath(__file__))

def get_default_output_dir() -> str:
    out_dir = os.path.join(get_base_dir(), 'outputs')
    os.makedirs(out_dir, exist_ok=True)
    return out_dir

def get_temp_dir() -> str:
    temp_dir = os.path.join(get_base_dir(), 'temp')
    os.makedirs(temp_dir, exist_ok=True)
    return temp_dir

def validate_output_directory(path: str) -> tuple[bool, str]:
    if not path or not path.strip():
        return False, "Ścieżka folderu nie może być pusta."
    p = os.path.abspath(path.strip())
    try:
        os.makedirs(p, exist_ok=True)
        # Sprawdz uprawnienia do zapisu
        test_file = os.path.join(p, f'.cutgut_test_{int(time.time()*1000)}')
        with open(test_file, 'w') as f:
            f.write('ok')
        os.remove(test_file)
        return True, "Folder jest poprawny i dostępny do zapisu."
    except Exception as e:
        return False, f"Brak możliwości zapisu w wybranym folderze: {e}"

def generate_output_filepath(output_dir: str = '', base_name: str = '') -> str:
    target_dir = output_dir if (output_dir and os.path.exists(output_dir)) else get_default_output_dir()
    os.makedirs(target_dir, exist_ok=True)

    timestamp = time.strftime('%Y%m%d_%H%M%S')
    clean_base = re.sub(r'[^\w\-_\. ]', '_', base_name).strip() if base_name else ''
    
    if clean_base:
        filename = f"CutGut_{clean_base}_{timestamp}.mp4"
    else:
        filename = f"CutGut_{timestamp}.mp4"
        
    candidate = os.path.join(target_dir, filename)
    if not os.path.exists(candidate):
        return candidate
        
    # Obsługa kolizji nazw (_2, _3, ...)
    counter = 2
    root, ext = os.path.splitext(filename)
    while os.path.exists(os.path.join(target_dir, f"{root}_{counter}{ext}")):
        counter += 1
    return os.path.join(target_dir, f"{root}_{counter}{ext}")

@dataclass
class CropBox:
    x: int
    y: int
    w: int
    h: int
    ratio_type: str = "original"  # "original", "16:9", "9:16", "1:1", "custom"

    def to_filter(self) -> str:
        w_even = self.w if self.w % 2 == 0 else self.w - 1
        h_even = self.h if self.h % 2 == 0 else self.h - 1
        x_even = self.x if self.x % 2 == 0 else self.x - 1
        y_even = self.y if self.y % 2 == 0 else self.y - 1
        return f"crop={w_even}:{h_even}:{max(x_even, 0)}:{max(y_even, 0)}"

def calculate_default_crop(src_w: int, src_h: int, ratio_type: str, alignment: str = "center") -> CropBox:
    if ratio_type == "original" or src_w <= 0 or src_h <= 0:
        return CropBox(0, 0, src_w, src_h, "original")
        
    if ratio_type == "16:9":
        target_aspect = 16.0 / 9.0
        src_aspect = src_w / float(src_h)
        if abs(src_aspect - target_aspect) < 0.02:
            return CropBox(0, 0, src_w, src_h, "16:9")
        if src_aspect > target_aspect:
            w = int(src_h * target_aspect)
            h = src_h
        else:
            w = src_w
            h = int(src_w / target_aspect)
    elif ratio_type == "9:16":
        target_aspect = 9.0 / 16.0
        w = int(src_h * target_aspect)
        h = src_h
        if w > src_w:
            w = src_w
            h = int(src_w / target_aspect)
    elif ratio_type == "1:1":
        side = min(src_w, src_h)
        w = side
        h = side
    else:
        return CropBox(0, 0, src_w, src_h, ratio_type)

    w = w if w % 2 == 0 else w - 1
    h = h if h % 2 == 0 else h - 1

    # Wyrównanie poziome
    if alignment == "left":
        x = 0
    elif alignment == "right":
        x = max(src_w - w, 0)
    else: # center
        x = max((src_w - w) // 2, 0)

    y = max((src_h - h) // 2, 0)
    return CropBox(x=x, y=y, w=w, h=h, ratio_type=ratio_type)

def extract_frame_png(
    input_path: str,
    timestamp_s: float,
    output_path: str,
    crop_box: Optional[CropBox] = None
) -> str:
    if not os.path.exists(input_path):
        raise FileNotFoundError(f"Nie znaleziono pliku: {input_path}")
        
    os.makedirs(os.path.dirname(os.path.abspath(output_path)), exist_ok=True)
    ffmpeg_exe = get_ffmpeg_path()
    
    cmd = [
        ffmpeg_exe, '-y',
        '-ss', f"{max(timestamp_s, 0.0):.3f}",
        '-i', input_path
    ]
    
    if crop_box and crop_box.ratio_type != "original":
        cmd.extend(['-vf', crop_box.to_filter()])
        
    cmd.extend([
        '-vframes', '1',
        '-q:v', '1',
        output_path
    ])
    
    res = subprocess.run(cmd, capture_output=True, creationflags=CREATE_NO_WINDOW)
    if res.returncode != 0 or not os.path.exists(output_path):
        err_msg = res.stderr.decode('utf-8', errors='ignore')
        raise RuntimeError(f"Błąd ekstrakcji klatki PNG: {err_msg}")
        
    return output_path

class SourceCleanupPolicy(str, Enum):
    NEVER = "never"
    ASK = "ask"
    TRASH = "trash"
    DELETE_PERMANENTLY = "delete_permanently"

class VideoCodec(str, Enum):
    H264 = "h264"
    HEVC = "hevc"
    AV1 = "av1"

class PresetSpeed(str, Enum):
    HQ = "hq"
    FAST = "fast"
    BALANCED = "balanced"

@dataclass
class ResolvedEncoder:
    encoder_name: str
    codec: VideoCodec
    is_hardware: bool
    is_fallback: bool
    fallback_reason: Optional[str] = None

@dataclass
class QualityAssessment:
    rating: str          # "great", "good", "ok", "low", "very_low"
    label: str           # e.g. "Świetna ostrość", "Dobra ostrość", "OK do wysłania", "Niska ostrość", "Bardzo niska ostrość"
    color: str           # "#22c55e", "#84cc16", "#eab308", "#f97316", "#ef4444"
    bppf: float
    description: str
    tip: str

@dataclass
class VideoInfo:
    duration: float
    width: int
    height: int
    fps: float
    bitrate: int
    codec: str
    audio_codec: Optional[str]

@dataclass
class EncodeJob:
    job_id: str
    input_path: str
    output_path: str
    start_s: float
    end_s: float
    target_mb: float
    preset_mode: str = "NVENC_HQ"
    codec: str = "h264"
    preset_speed: str = "hq"
    status: str = "pending"  # pending, running, finished, error, cancelled
    progress_pct: float = 0.0
    result_size: int = 0
    error_message: str = ""
    cleanup_policy: str = "never"
    crop_box: Optional[CropBox] = None

@dataclass
class ExportResult:
    input_path: str
    output_path: str
    start_s: float
    end_s: float
    duration_s: float
    target_mb: float
    actual_size_bytes: int
    is_remux: bool = False
    is_sample: bool = False
    plan: Optional[dict] = None
    preset_mode: str = ""
    codec: str = "h264"
    preset_speed: str = "hq"
    used_encoder: str = ""
    is_fallback: bool = False
    fallback_reason: Optional[str] = None
    cleanup_policy: str = "never"
    crop_box: Optional[CropBox] = None

@dataclass
class ProgressUpdate:
    stage: str          # e.g. 'Kompresja GPU (av1_nvenc)' lub 'Przebieg 1/2'
    percent: float      # 0.0 - 100.0
    speed: str          # e.g. '3.2x'
    fps: float
    eta_s: float
    elapsed_s: float

class CancellationToken:
    def __init__(self):
        self.cancelled = False
        self.current_process: Optional[subprocess.Popen] = None

    def cancel(self):
        self.cancelled = True
        if self.current_process and self.current_process.poll() is None:
            try:
                self.current_process.terminate()
                time.sleep(0.2)
                if self.current_process.poll() is None:
                    self.current_process.kill()
            except Exception:
                pass

class EncodingError(Exception):
    pass

def get_ffmpeg_path() -> str:
    # 1. Sprawdz PATH
    p = shutil.which('ffmpeg')
    if p:
        return p
    # 2. Sprawdz folder aplikacji
    local = os.path.join(get_base_dir(), 'ffmpeg.exe')
    if os.path.exists(local):
        return local
    return 'ffmpeg'

def get_ffprobe_path() -> str:
    p = shutil.which('ffprobe')
    if p:
        return p
    local = os.path.join(get_base_dir(), 'ffprobe.exe')
    if os.path.exists(local):
        return local
    return 'ffprobe'

def ensure_ffmpeg(status_callback: Optional[Callable[[str], None]] = None) -> bool:
    try:
        cmd = [get_ffmpeg_path(), '-version']
        res = subprocess.run(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, creationflags=CREATE_NO_WINDOW)
        if res.returncode == 0:
            return True
    except Exception:
        pass

    local_ffmpeg = os.path.join(get_base_dir(), 'ffmpeg.exe')
    if os.path.exists(local_ffmpeg):
        os.environ['PATH'] = get_base_dir() + os.pathsep + os.environ.get('PATH', '')
        return True

    if status_callback:
        status_callback('Pobieranie silnika FFmpeg...')

    try:
        url = 'https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-win64-gpl.zip'
        zip_dest = os.path.join(get_base_dir(), 'ffmpeg_dl_temp.zip')
        urllib.request.urlretrieve(url, zip_dest)
        
        with zipfile.ZipFile(zip_dest, 'r') as z:
            for member in z.namelist():
                if member.endswith('ffmpeg.exe'):
                    with z.open(member) as src, open(local_ffmpeg, 'wb') as dst:
                        dst.write(src.read())
                    break
        try: os.remove(zip_dest)
        except Exception: pass
        
        os.environ['PATH'] = get_base_dir() + os.pathsep + os.environ.get('PATH', '')
        return os.path.exists(local_ffmpeg)
    except Exception as e:
        if status_callback:
            status_callback(f'Błąd pobierania FFmpeg: {e}')
        return False

def probe_video(file_path: str) -> VideoInfo:
    if not os.path.exists(file_path):
        raise FileNotFoundError(f'Plik nie istnieje: {file_path}')

    # 1. Proba przez ffprobe (JSON)
    cmd = [
        get_ffprobe_path(), '-v', 'error',
        '-show_entries', 'format=duration,bit_rate:stream=codec_name,codec_type,width,height,r_frame_rate,duration',
        '-of', 'json', file_path
    ]
    try:
        res = subprocess.run(cmd, capture_output=True, text=True, check=True, creationflags=CREATE_NO_WINDOW)
        data = json.loads(res.stdout)
        
        duration = float(data.get('format', {}).get('duration', 0.0))
        bitrate = int(data.get('format', {}).get('bit_rate', 0))
        
        video_stream = None
        audio_stream = None
        for s in data.get('streams', []):
            if s.get('codec_type') == 'video' and not video_stream:
                video_stream = s
            elif s.get('codec_type') == 'audio' and not audio_stream:
                audio_stream = s

        if not video_stream:
            raise EncodingError('Brak strumienia wideo w pliku!')

        width = int(video_stream.get('width', 1920))
        height = int(video_stream.get('height', 1080))
        codec = video_stream.get('codec_name', 'h264')
        
        # Parsowanie FPS
        fps = 60.0
        fps_str = video_stream.get('r_frame_rate', '60/1')
        if '/' in fps_str:
            num, den = fps_str.split('/')
            den_f = float(den)
            if den_f > 0:
                fps = float(num) / den_f
        elif fps_str:
            fps = float(fps_str)

        if duration <= 0 and 'duration' in video_stream:
            duration = float(video_stream['duration'])

        audio_codec = audio_stream.get('codec_name') if audio_stream else None

        return VideoInfo(
            duration=duration,
            width=width,
            height=height,
            fps=round(fps, 2),
            bitrate=bitrate,
            codec=codec,
            audio_codec=audio_codec
        )
    except Exception:
        return _fallback_probe(file_path)

def _fallback_probe(file_path: str) -> VideoInfo:
    cmd = [get_ffmpeg_path(), '-i', file_path]
    res = subprocess.run(cmd, capture_output=True, text=True, creationflags=CREATE_NO_WINDOW)
    duration = 60.0
    width, height = 1920, 1080
    fps = 60.0
    codec = 'h264'
    audio_codec = None

    for line in res.stderr.splitlines():
        if 'Duration:' in line:
            m = re.search(r'Duration:\s*(\d+):(\d+):(\d+\.\d+)', line)
            if m:
                duration = int(m.group(1))*3600 + int(m.group(2))*60 + float(m.group(3))
        if 'Stream #' in line and 'Video:' in line:
            m_res = re.search(r'(\d{3,5})x(\d{3,5})', line)
            if m_res:
                width, height = int(m_res.group(1)), int(m_res.group(2))
            m_fps = re.search(r'(\d+(?:\.\d+)?)\s*fps', line)
            if m_fps:
                fps = float(m_fps.group(1))
            if 'hevc' in line.lower() or 'h265' in line.lower():
                codec = 'hevc'
            elif 'av1' in line.lower():
                codec = 'av1'
            elif 'h264' in line.lower():
                codec = 'h264'
        if 'Stream #' in line and 'Audio:' in line:
            audio_codec = 'aac'

    return VideoInfo(
        duration=duration,
        width=width,
        height=height,
        fps=fps,
        bitrate=0,
        codec=codec,
        audio_codec=audio_codec
    )

_ENCODER_SUPPORT_CACHE: dict[str, bool] = {}
_NVENC_OPTS_CACHE: dict[str, list[str]] = {}

def test_encoder_support(encoder_name: str, force_recheck: bool = False) -> bool:
    """Weryfikuje faktyczne działanie enkodera przez krótkie testowe kodowanie 1 klatki w FFmpeg."""
    if not force_recheck and encoder_name in _ENCODER_SUPPORT_CACHE:
        return _ENCODER_SUPPORT_CACHE[encoder_name]

    ffmpeg_bin = get_ffmpeg_path()
    # Uzywamy min 256x256, gdyz NVENC wymaga minimalnych wymiarow klatki (> 64x64)
    cmd = [
        ffmpeg_bin, '-y', '-hide_banner',
        '-f', 'lavfi', '-i', 'color=c=black:s=256x256:d=0.04',
        '-c:v', encoder_name,
        '-f', 'null', '-'
    ]
    try:
        res = subprocess.run(cmd, capture_output=True, creationflags=CREATE_NO_WINDOW)
        supported = (res.returncode == 0)
    except Exception:
        supported = False

    _ENCODER_SUPPORT_CACHE[encoder_name] = supported
    return supported

def check_nvenc_support() -> bool:
    """Sprawdza sprzętowy enkoder H.264 NVENC."""
    return test_encoder_support('h264_nvenc')

def check_nvenc_hevc_support() -> bool:
    """Sprawdza sprzętowy enkoder HEVC NVENC."""
    return test_encoder_support('hevc_nvenc')

def check_nvenc_av1_support() -> bool:
    """Sprawdza sprzętowy enkoder AV1 NVENC (Ada Lovelace RTX 40+ lub nowsze)."""
    return test_encoder_support('av1_nvenc')

def check_amf_support() -> bool:
    """Sprawdza sprzętowy enkoder AMD AMF."""
    return test_encoder_support('h264_amf')

def get_nvenc_quality_options(encoder_name: str) -> list[str]:
    """
    Sprawdza, które zaawansowane flagi jakości (multipass fullres, spatial-aq, temporal-aq, rc-lookahead)
    są faktycznie wspierane przez sterownik i architekturę GPU dla wybranego enkodera NVENC.
    """
    if encoder_name in _NVENC_OPTS_CACHE:
        return _NVENC_OPTS_CACHE[encoder_name]

    ffmpeg_bin = get_ffmpeg_path()
    candidates = [
        ['-multipass', 'fullres', '-spatial-aq', '1', '-temporal-aq', '1', '-rc-lookahead', '32'],
        ['-multipass', 'fullres', '-spatial-aq', '1', '-rc-lookahead', '32'],
        ['-multipass', 'fullres'],
        []
    ]
    for cand in candidates:
        cmd = [
            ffmpeg_bin, '-y', '-hide_banner',
            '-f', 'lavfi', '-i', 'color=c=black:s=256x256:d=0.04',
            '-c:v', encoder_name
        ] + cand + ['-f', 'null', '-']
        try:
            res = subprocess.run(cmd, capture_output=True, creationflags=CREATE_NO_WINDOW)
            if res.returncode == 0:
                _NVENC_OPTS_CACHE[encoder_name] = cand
                return cand
        except Exception:
            pass

    _NVENC_OPTS_CACHE[encoder_name] = []
    return []

def resolve_encoder(
    codec: VideoCodec = VideoCodec.H264,
    speed: str = "hq",
    prefer_hardware: bool = True
) -> ResolvedEncoder:
    """
    Wybiera najbardziej odpowiedni enkoder dla zadanego kodeka i szybkości.
    W przypadku braku wsparcia sprzętowego realizuje jawny fallback do CPU z informacją zwrotną.
    """
    if codec == VideoCodec.AV1:
        if prefer_hardware and test_encoder_support('av1_nvenc'):
            return ResolvedEncoder('av1_nvenc', VideoCodec.AV1, is_hardware=True, is_fallback=False)
        elif prefer_hardware and test_encoder_support('av1_amf'):
            return ResolvedEncoder('av1_amf', VideoCodec.AV1, is_hardware=True, is_fallback=False)
        elif test_encoder_support('libsvtav1'):
            reason = "Karta GPU nie wspiera sprzętowego enkodera AV1 — użyto enkodera procesora (libsvtav1)." if prefer_hardware else None
            return ResolvedEncoder('libsvtav1', VideoCodec.AV1, is_hardware=False, is_fallback=bool(prefer_hardware), fallback_reason=reason)
        else:
            # Gdy AV1 jest niedostępny w ogóle w bibliotece FFmpeg
            if prefer_hardware and test_encoder_support('hevc_nvenc'):
                return ResolvedEncoder('hevc_nvenc', VideoCodec.HEVC, is_hardware=True, is_fallback=True, fallback_reason="Brak enkodera AV1 w FFmpeg — przełączono na HEVC NVENC.")
            return ResolvedEncoder('libx264', VideoCodec.H264, is_hardware=False, is_fallback=True, fallback_reason="Brak enkodera AV1 — przełączono na H.264 CPU.")

    elif codec == VideoCodec.HEVC:
        if prefer_hardware and test_encoder_support('hevc_nvenc'):
            return ResolvedEncoder('hevc_nvenc', VideoCodec.HEVC, is_hardware=True, is_fallback=False)
        elif prefer_hardware and test_encoder_support('hevc_amf'):
            return ResolvedEncoder('hevc_amf', VideoCodec.HEVC, is_hardware=True, is_fallback=False)
        elif test_encoder_support('libx265'):
            reason = "Karta GPU nie wspiera sprzętowego enkodera HEVC — użyto enkodera procesora (libx265)." if prefer_hardware else None
            return ResolvedEncoder('libx265', VideoCodec.HEVC, is_hardware=False, is_fallback=bool(prefer_hardware), fallback_reason=reason)
        else:
            return ResolvedEncoder('libx264', VideoCodec.H264, is_hardware=False, is_fallback=True, fallback_reason="Brak enkodera HEVC — przełączono na H.264 CPU.")

    else: # VideoCodec.H264
        if prefer_hardware and test_encoder_support('h264_nvenc'):
            return ResolvedEncoder('h264_nvenc', VideoCodec.H264, is_hardware=True, is_fallback=False)
        elif prefer_hardware and test_encoder_support('h264_amf'):
            return ResolvedEncoder('h264_amf', VideoCodec.H264, is_hardware=True, is_fallback=False)
        else:
            reason = "Brak sprzętowego enkodera H.264 (NVENC/AMF) — użyto enkodera procesora (libx264)." if prefer_hardware else None
            return ResolvedEncoder('libx264', VideoCodec.H264, is_hardware=False, is_fallback=bool(prefer_hardware), fallback_reason=reason)

def get_best_available_encoder() -> str:
    """Zwraca domyślny rekomendowany profil enkodera na danym komputerze."""
    if check_nvenc_av1_support():
        return 'AV1_NVENC_HQ'
    if check_nvenc_support():
        return 'NVENC_HQ'
    if check_amf_support():
        return 'AMF_HQ'
    return 'CPU_BALANCED'

def parse_preset_mode(preset_mode: str) -> tuple[VideoCodec, str, bool]:
    """Zachowuje pełną kompatybilność wsteczną dla dawnych nazw preset_mode (np. NVENC_HQ, CPU_HEVC)."""
    m = (preset_mode or '').upper()
    if 'AV1' in m:
        speed = 'fast' if 'FAST' in m else 'hq'
        prefer_hw = ('NVENC' in m or 'AMF' in m or 'CPU' not in m)
        return VideoCodec.AV1, speed, prefer_hw
    elif 'HEVC' in m or 'H265' in m:
        speed = 'fast' if 'FAST' in m else 'hq'
        prefer_hw = ('NVENC' in m or 'AMF' in m or 'CPU' not in m)
        return VideoCodec.HEVC, speed, prefer_hw
    elif 'AMF' in m:
        speed = 'fast' if 'FAST' in m else 'hq'
        return VideoCodec.H264, speed, True
    elif 'NVENC' in m:
        speed = 'fast' if 'FAST' in m else 'hq'
        return VideoCodec.H264, speed, True
    elif 'CPU_FAST' in m:
        return VideoCodec.H264, 'fast', False
    elif 'CPU_BALANCED' in m or 'CPU' in m:
        return VideoCodec.H264, 'balanced', False
    return VideoCodec.H264, 'hq', True

def get_hard_limit_bytes(target_mb: float) -> int:
    """
    Ścisły, nienaruszalny limit rozmiaru całego pliku w bajtach.
    Definicja: 1 MB = 1 000 000 bajtów.
    """
    return int(target_mb * 1_000_000)

def calculate_target_bytes(target_mb: float) -> int:
    """
    Bezpieczny cel budżetowy używany do planowania bitrate wideo (98.0% limitu twardego).
    Pozostawia 2.0% marginesu na nagłówki kontenera MP4 i wariancję multipleksowania.
    """
    return int(target_mb * 1_000_000 * 0.980)

def can_stream_copy(
    video_info: VideoInfo,
    input_path: str,
    start_s: float,
    end_s: float,
    target_mb: float,
    target_codec: Optional[VideoCodec] = None
) -> bool:
    """
    Sprawdza, czy możliwy jest bezstratny Remux (kopiowanie strumieni bez reenkodowania).
    Jeśli użytkownik jawnie zażądał innego kodeka (np. AV1 z pliku H.264), remux jest zablokowany.
    """
    hard_limit = get_hard_limit_bytes(target_mb)
    if not input_path or not os.path.exists(input_path):
        return False
        
    if target_codec is not None:
        src_codec = (video_info.codec or '').lower()
        if target_codec == VideoCodec.AV1 and 'av1' not in src_codec:
            return False
        if target_codec == VideoCodec.HEVC and not ('hevc' in src_codec or 'h265' in src_codec):
            return False
        if target_codec == VideoCodec.H264 and not ('h264' in src_codec or 'avc' in src_codec):
            return False

    total_size = os.path.getsize(input_path)
    dur_s = max(end_s - start_s, 0.1)
    
    # 1. Cały plik
    if start_s <= 0.05 and end_s >= (video_info.duration - 0.05):
        return total_size <= hard_limit
        
    # 2. Wycinek pliku (estymata wagi z marginesem 4%)
    if video_info.duration > 0 and total_size > 0:
        est_bytes = int((dur_s / max(video_info.duration, 0.1)) * total_size * 1.04)
        return est_bytes <= hard_limit
    elif video_info.bitrate > 0:
        est_bytes = int((dur_s * video_info.bitrate / 8.0) * 1.04)
        return est_bytes <= hard_limit
        
    return False

def assess_quality(
    video_kbps: int,
    width: int,
    height: int,
    fps: float,
    is_remux: bool = False,
    dur_s: float = 60.0,
    target_mb: float = 20.0,
    codec: VideoCodec = VideoCodec.H264,
    lang: str = 'pl'
) -> QualityAssessment:
    if is_remux:
        if lang == 'pl':
            return QualityAssessment(
                rating="great",
                label="Błyskawiczny Remux (Oryginalna jakość)",
                color="#22c55e",
                bppf=0.15,
                description="Plik mieści się w limicie bez rekompresji. Zachowano 100% jakości źródłowej.",
                tip="Jakość jest maksymalna — brak konieczności ponownego kodowania."
            )
        else:
            return QualityAssessment(
                rating="great",
                label="Instant Remux (Original Quality)",
                color="#22c55e",
                bppf=0.15,
                description="File fits target size limit directly. 100% original quality preserved.",
                tip="Quality is maximum — no re-encoding required."
            )

    eff_w = max(width, 320)
    eff_h = max(height, 240)
    eff_fps = max(fps, 1.0)
    
    # Heurystyka gęstości bitów na klatkę pikseli (bppf)
    bppf = (video_kbps * 1000.0) / (eff_w * eff_h * eff_fps)
    
    codec_name = codec.value.upper() if isinstance(codec, VideoCodec) else str(codec).upper()
    codec_note_pl = f" (kodek: {codec_name})"
    codec_note_en = f" (codec: {codec_name})"

    if bppf >= 0.075:
        rating = "great"
        color = "#22c55e"  # zielony
        if lang == 'pl':
            label = "Świetna ostrość"
            desc = f"Szacowana gęstość bitów: {bppf:.4f} bppf{codec_note_pl}. Doskonała ostrość i odwzorowanie detali."
            tip = "Bitrate jest optymalny — nie musisz nic zmieniać."
        else:
            label = "Great Clarity"
            desc = f"Estimated bit density: {bppf:.4f} bppf{codec_note_en}. Excellent sharpness and detail retention."
            tip = "Bitrate is optimal — no changes needed."
            
    elif bppf >= 0.038:
        rating = "good"
        color = "#84cc16"  # jasnozielony
        if lang == 'pl':
            label = "Dobra ostrość"
            desc = f"Szacowana gęstość bitów: {bppf:.4f} bppf{codec_note_pl}. Czysty obraz w większości scen."
            tip = "Jakość w zupełności wystarczająca do dzielenia się klipem."
        else:
            label = "Good Clarity"
            desc = f"Estimated bit density: {bppf:.4f} bppf{codec_note_en}. Clean picture across most scenes."
            tip = "Quality is good and ideal for video sharing."
            
    elif bppf >= 0.018:
        rating = "ok"
        color = "#eab308"  # żółty
        if lang == 'pl':
            label = "OK do wysłania"
            desc = f"Szacowana gęstość bitów: {bppf:.4f} bppf{codec_note_pl}. Dobre na telefon/Discord; możliwa lekka miękkość przy szybkim ruchu."
            if dur_s > 30:
                shorten_s = max(int(dur_s * 0.3), 5)
                tip = f"Skróć klip o ~{shorten_s} s lub wybierz 50 MB, aby podnieść ostrość."
            else:
                tip = "Przełącz na 720p lub kodek AV1/HEVC dla czystszego obrazu."
        else:
            label = "OK for Sharing"
            desc = f"Estimated bit density: {bppf:.4f} bppf{codec_note_en}. Suitable for mobile/Discord; slight softness in fast motion."
            if dur_s > 30:
                shorten_s = max(int(dur_s * 0.3), 5)
                tip = f"Shorten clip by ~{shorten_s}s or choose 50 MB to increase sharpness."
            else:
                tip = "Switch downscale to 720p or use AV1/HEVC for a cleaner picture."
                
    elif bppf >= 0.009:
        rating = "low"
        color = "#f97316"  # pomarańczowy
        if lang == 'pl':
            label = "Niska ostrość"
            desc = f"Szacowana gęstość bitów: {bppf:.4f} bppf{codec_note_pl}. Silna kompresja — zalecane obniżenie rozdzielczości lub skrócenie."
            shorten_s = max(int(dur_s * 0.4), 5)
            tip = f"Zalecane: skróć klip o ~{shorten_s} s, wybierz 50 MB lub użyj AV1."
        else:
            label = "Low Clarity"
            desc = f"Estimated bit density: {bppf:.4f} bppf{codec_note_en}. Heavy compression — downscaling or trimming advised."
            shorten_s = max(int(dur_s * 0.4), 5)
            tip = f"Recommended: shorten clip by ~{shorten_s}s, select 50 MB or use AV1."
            
    else:
        rating = "very_low"
        color = "#ef4444"  # czerwony
        if lang == 'pl':
            label = "Bardzo niska ostrość"
            desc = f"Szacowana gęstość bitów: {bppf:.4f} bppf{codec_note_pl}. Klip jest bardzo długi w stosunku do limitu."
            shorten_s = max(int(dur_s * 0.6), 5)
            tip = f"Koniecznie skróć klip (o ~{shorten_s} s) albo wybierz większy limit rozmiaru."
        else:
            label = "Very Low Clarity"
            desc = f"Estimated bit density: {bppf:.4f} bppf{codec_note_en}. Clip is very long for this size limit."
            shorten_s = max(int(dur_s * 0.6), 5)
            tip = f"Strongly advised: shorten clip (by ~{shorten_s}s) or increase target size."
            
    return QualityAssessment(
        rating=rating,
        label=label,
        color=color,
        bppf=round(bppf, 4),
        description=desc,
        tip=tip
    )

def send_to_recycle_bin(path: str) -> bool:
    """Używa Windows Shell API (SHFileOperationW) do bezpiecznego przeniesienia pliku do Kosza."""
    if os.name != 'nt':
        return False
    try:
        class SHFILEOPSTRUCTW(ctypes.Structure):
            _fields_ = [
                ('hwnd', wintypes.HWND),
                ('wFunc', wintypes.UINT),
                ('pFrom', wintypes.LPCWSTR),
                ('pTo', wintypes.LPCWSTR),
                ('fFlags', wintypes.WORD),
                ('fAnyOperationsAborted', wintypes.BOOL),
                ('hNameMappings', wintypes.LPVOID),
                ('lpszProgressTitle', wintypes.LPCWSTR)
            ]

        FO_DELETE = 3
        FOF_ALLOWUNDO = 0x0040
        FOF_NOCONFIRMATION = 0x0010
        FOF_SILENT = 0x0004

        pFrom = os.path.abspath(path) + '\0\0'
        fileop = SHFILEOPSTRUCTW()
        fileop.hwnd = None
        fileop.wFunc = FO_DELETE
        fileop.pFrom = pFrom
        fileop.pTo = None
        fileop.fFlags = FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT
        res = ctypes.windll.shell32.SHFileOperationW(ctypes.byref(fileop))
        return (res == 0 and not fileop.fAnyOperationsAborted and not os.path.exists(path))
    except Exception:
        return False

def cleanup_source_file(input_path: str, output_path: str, policy: SourceCleanupPolicy) -> tuple[bool, str]:
    if policy == SourceCleanupPolicy.NEVER:
        return False, "Oryginał zachowany (polityka: Nigdy nie usuwaj)."

    if not input_path or not output_path:
        return False, "Brak podanej ścieżki pliku."

    if os.path.abspath(input_path).lower() == os.path.abspath(output_path).lower():
        return False, "Ścieżka źródłowa jest identyczna ze ścieżką wyjściową — operacja zablokowana."
        
    if not os.path.exists(input_path):
        return True, "Plik źródłowy nie istnieje lub został już usunięty."
        
    if not os.path.exists(output_path):
        return False, "Plik wyjściowy nie istnieje — anulowano usuwanie źródła."

    max_retries = 4
    for attempt in range(max_retries):
        if policy == SourceCleanupPolicy.TRASH:
            if os.name == 'nt':
                # 1. Native Windows Shell Recycle Bin
                if send_to_recycle_bin(input_path):
                    return True, "Plik źródłowy został bezpiecznie przeniesiony do Kosza."

                # 2. PowerShell fallback z Add-Type Microsoft.VisualBasic
                try:
                    escaped_path = os.path.abspath(input_path).replace("'", "''")
                    ps_cmd = [
                        'powershell', '-NoProfile', '-NonInteractive', '-Command',
                        f"Add-Type -AssemblyName Microsoft.VisualBasic; [Microsoft.VisualBasic.FileIO.FileSystem]::DeleteFile('{escaped_path}', 'OnlyErrorDialogs', 'SendToRecycleBin')"
                    ]
                    res = subprocess.run(ps_cmd, capture_output=True, creationflags=CREATE_NO_WINDOW)
                    if res.returncode == 0 and not os.path.exists(input_path):
                        return True, "Plik źródłowy został bezpiecznie przeniesiony do Kosza."
                except Exception:
                    pass

            # 3. Fallback dla biblioteki send2trash
            try:
                import send2trash
                send2trash.send2trash(input_path)
                if not os.path.exists(input_path):
                    return True, "Plik źródłowy został bezpiecznie przeniesiony do Kosza."
            except Exception:
                pass

        elif policy == SourceCleanupPolicy.DELETE_PERMANENTLY:
            try:
                os.remove(input_path)
                return True, "Plik źródłowy został trwale usunięty."
            except Exception as e:
                if attempt == max_retries - 1:
                    return False, f"Błąd usuwania pliku: {e}"

        time.sleep(0.15)

    if not os.path.exists(input_path):
        return True, "Plik źródłowy został pomyślnie usunięty."

    return False, "Nie udało się usunąć pliku — plik jest nadal zablokowany przez proces w systemie Windows."

def calculate_plan(
    video_info: VideoInfo,
    start_s: float,
    end_s: float,
    target_mb: float,
    is_hevc: bool = False,
    codec: Optional[VideoCodec] = None,
    speed: str = 'hq',
    input_path: str = '',
    lang: str = 'pl',
    crop_box: Optional[CropBox] = None
):
    if codec is None:
        codec = VideoCodec.HEVC if is_hevc else VideoCodec.H264

    dur_s = max(end_s - start_s, 0.1)
    
    # 1. Oblicz maksymalny twardy limit i bezpieczny cel planowania
    target_bytes = calculate_target_bytes(target_mb)
    hard_limit_bytes = get_hard_limit_bytes(target_mb)
    
    # 2. Sprawdz czy mozliwy jest bezstratny Remux
    has_crop = crop_box is not None and crop_box.ratio_type != "original" and (crop_box.w < video_info.width or crop_box.h < video_info.height)
    is_remux = False if has_crop else (can_stream_copy(video_info, input_path, start_s, end_s, target_mb, target_codec=codec) if input_path else False)
    
    # 3. Audio i kontener: nie rezerwuj audio, gdy zrodlo go nie ma
    has_audio = bool(video_info.audio_codec and str(video_info.audio_codec).lower() not in ('none', ''))
    if has_audio:
        audio_bps = 96000 if codec in (VideoCodec.HEVC, VideoCodec.AV1) else 128000
    else:
        audio_bps = 0
    audio_kbps = int(audio_bps / 1000)

    overhead_bytes = 30000 + int(dur_s * 350)
    audio_bytes = int(audio_bps * dur_s / 8) if has_audio else 0
    net_video_bytes = target_bytes - audio_bytes - overhead_bytes

    # Weryfikacja nierealnego limitu
    if net_video_bytes <= 0 or (net_video_bytes * 8 / dur_s) < 30000:
        raise EncodingError(
            f"Docelowy limit rozmiaru ({target_mb:.1f} MB) jest zbyt mały dla klipu o długości {dur_s:.1f} s. "
            f"Obliczony bitrate wideo (< 30 kbps) jest nierealny. Skróć klip lub wybierz wyższy limit (np. 50 MB)."
        )

    video_kbps = max(int((net_video_bytes * 8 / dur_s) / 1000), 30)

    # 4. Inteligentne skalowanie i klatkaż
    filters = []
    if has_crop:
        filters.append(crop_box.to_filter())
        base_w = crop_box.w
        base_h = crop_box.h
    else:
        base_w = video_info.width
        base_h = video_info.height

    out_height = base_h
    out_width = base_w
    out_fps = video_info.fps
    
    if video_kbps < 450:
        if base_h > 480:
            filters.append('scale=-2:480')
            out_height = 480
            out_width = int(base_w * 480 / base_h) if base_h > 0 else 854
            out_width = out_width if out_width % 2 == 0 else out_width + 1
        if video_info.fps > 30:
            filters.append('fps=30')
            out_fps = 30.0
    elif video_kbps < 900:
        if base_h > 720:
            filters.append('scale=-2:720')
            out_height = 720
            out_width = int(base_w * 720 / base_h) if base_h > 0 else 1280
            out_width = out_width if out_width % 2 == 0 else out_width + 1
        if video_info.fps > 45:
            filters.append('fps=30')
            out_fps = 30.0
            
    filter_str = ','.join(filters) if filters else None

    # 5. Ocena jakosci bitrate
    quality = assess_quality(
        video_kbps=video_kbps,
        width=out_width,
        height=out_height,
        fps=out_fps,
        is_remux=is_remux,
        dur_s=dur_s,
        target_mb=target_mb,
        codec=codec,
        lang=lang
    )

    return {
        'duration_s': dur_s,
        'target_bytes': target_bytes,
        'hard_limit_bytes': hard_limit_bytes,
        'video_kbps': video_kbps,
        'audio_kbps': audio_kbps,
        'has_audio': has_audio,
        'codec': codec.value,
        'filter_str': filter_str,
        'is_remux': is_remux,
        'out_width': out_width,
        'out_height': out_height,
        'out_fps': out_fps,
        'quality': quality,
        'crop_box': crop_box
    }

def build_audio_stream_args(has_audio: bool, a_kbps: int) -> list[str]:
    """Zapewnia jawny i bezpieczny dobór strumieni audio (-map 0:v:0 oraz opcjonalnie -map 0:a:0?)."""
    if has_audio and a_kbps > 0:
        return ['-map', '0:v:0', '-map', '0:a:0?', '-c:a', 'aac', '-b:a', f'{a_kbps}k']
    else:
        return ['-map', '0:v:0', '-an']

def build_encoder_video_args(
    encoder_name: str,
    v_kbps: int,
    speed: str = "hq",
    pass_num: int = 0,
    stats_file: Optional[str] = None,
    is_retry: bool = False
) -> list[str]:
    """
    Wspólny generator parametrów kodowania wideo używany zarówno przez pełny eksport,
    jak i podgląd próbki jakości (Sample Preview), gwarantujący identyczność kodeka, presetu i flag.
    """
    enc = encoder_name.lower()
    
    # 1. Enkodery sprzętowe NVIDIA NVENC (H.264, HEVC, AV1)
    if 'nvenc' in enc:
        nv_preset = 'p6' if speed == 'hq' else ('p3' if speed == 'fast' else 'p4')
        if is_retry:
            # W trakcie korekty przekroczenia rozmiaru wymuszamy CBR do rygorystycznego trzymania bitrate
            return [
                '-c:v', encoder_name,
                '-preset', nv_preset,
                '-tune', 'hq',
                '-rc:v', 'cbr',
                '-b:v', f'{v_kbps}k',
                '-maxrate', f'{v_kbps}k',
                '-bufsize', f'{v_kbps}k',
                '-pix_fmt', 'yuv420p'
            ]
        else:
            opts = get_nvenc_quality_options(encoder_name)
            return [
                '-c:v', encoder_name,
                '-preset', nv_preset,
                '-tune', 'hq',
                '-rc:v', 'vbr',
                '-b:v', f'{v_kbps}k',
                '-maxrate', f'{v_kbps}k',
                '-bufsize', f'{v_kbps}k'
            ] + opts + ['-pix_fmt', 'yuv420p']

    # 2. Enkodery sprzętowe AMD AMF
    elif 'amf' in enc:
        quality_mode = 'quality' if speed == 'hq' else 'speed'
        if is_retry:
            return [
                '-c:v', encoder_name,
                '-usage', 'transcoding',
                '-rc', 'cbr',
                '-b:v', f'{v_kbps}k',
                '-maxrate', f'{v_kbps}k',
                '-bufsize', f'{v_kbps}k',
                '-pix_fmt', 'yuv420p'
            ]
        else:
            return [
                '-c:v', encoder_name,
                '-usage', 'transcoding',
                '-quality', quality_mode,
                '-rc', 'vbr_peak',
                '-b:v', f'{v_kbps}k',
                '-maxrate', f'{v_kbps}k',
                '-bufsize', f'{v_kbps}k',
                '-pix_fmt', 'yuv420p'
            ]

    # 3. Enkoder programowy CPU libx264
    elif 'x264' in enc:
        cpu_preset = 'slow' if speed == 'hq' else ('veryfast' if speed == 'fast' else 'medium')
        if pass_num == 1:
            return [
                '-c:v', 'libx264',
                '-b:v', f'{v_kbps}k',
                '-preset', cpu_preset,
                '-pass', '1',
                '-passlogfile', stats_file or 'passlog'
            ]
        elif pass_num == 2:
            maxrate = v_kbps if is_retry else int(v_kbps * 1.05)
            bufsize = v_kbps if is_retry else int(v_kbps * 1.15)
            return [
                '-c:v', 'libx264',
                '-b:v', f'{v_kbps}k',
                '-maxrate', f'{maxrate}k',
                '-bufsize', f'{bufsize}k',
                '-preset', cpu_preset,
                '-pass', '2',
                '-passlogfile', stats_file or 'passlog',
                '-pix_fmt', 'yuv420p'
            ]
        else:
            return [
                '-c:v', 'libx264',
                '-b:v', f'{v_kbps}k',
                '-maxrate', f'{v_kbps}k',
                '-bufsize', f'{v_kbps}k',
                '-preset', cpu_preset,
                '-pix_fmt', 'yuv420p'
            ]

    # 4. Enkoder programowy CPU libx265
    elif 'x265' in enc:
        cpu_preset = 'slow' if speed == 'hq' else ('fast' if speed == 'fast' else 'medium')
        stats_opt = (stats_file or 'stats').replace('\\', '/')
        if pass_num == 1:
            return [
                '-c:v', 'libx265',
                '-b:v', f'{v_kbps}k',
                '-preset', cpu_preset,
                '-x265-params', f'pass=1:stats={stats_opt}'
            ]
        elif pass_num == 2:
            maxrate = v_kbps if is_retry else int(v_kbps * 1.05)
            bufsize = v_kbps if is_retry else int(v_kbps * 1.15)
            return [
                '-c:v', 'libx265',
                '-b:v', f'{v_kbps}k',
                '-maxrate', f'{maxrate}k',
                '-bufsize', f'{bufsize}k',
                '-preset', cpu_preset,
                '-x265-params', f'pass=2:stats={stats_opt}',
                '-pix_fmt', 'yuv420p'
            ]
        else:
            return [
                '-c:v', 'libx265',
                '-b:v', f'{v_kbps}k',
                '-preset', cpu_preset,
                '-pix_fmt', 'yuv420p'
            ]

    # 5. Enkoder programowy CPU libsvtav1
    elif 'svtav1' in enc:
        svt_preset = '5' if speed == 'hq' else ('8' if speed == 'fast' else '6')
        return [
            '-c:v', 'libsvtav1',
            '-b:v', f'{v_kbps}k',
            '-preset', svt_preset,
            '-pix_fmt', 'yuv420p'
        ]

    # Domyślny fallback
    return [
        '-c:v', 'libx264',
        '-b:v', f'{v_kbps}k',
        '-preset', 'medium',
        '-pix_fmt', 'yuv420p'
    ]

def encode_video(
    input_path: str,
    output_path: str,
    start_s: float,
    end_s: float,
    target_mb: float = 20.0,
    preset_mode: str = 'NVENC_HQ',
    codec: Optional[VideoCodec] = None,
    speed: str = 'hq',
    progress_callback: Optional[Callable[[ProgressUpdate], None]] = None,
    cancel_token: Optional[CancellationToken] = None,
    crop_box: Optional[CropBox] = None
) -> str:
    if not os.path.exists(input_path):
        raise FileNotFoundError(f'Nie znaleziono pliku wejściowego: {input_path}')

    if end_s <= start_s:
        raise ValueError('Czas końca musi być większy niż czas początku!')

    os.makedirs(os.path.dirname(os.path.abspath(output_path)), exist_ok=True)
    video_info = probe_video(input_path)

    # Rozstrzygnięcie parametrów kodeka i szybkości
    if codec is None:
        parsed_codec, parsed_speed, prefer_hw = parse_preset_mode(preset_mode)
        codec = parsed_codec
        speed = parsed_speed
    else:
        prefer_hw = (speed in ('hq', 'fast')) and ('CPU' not in preset_mode.upper())

    # Rozwiązanie enkodera sprzętowego z automatycznym, jawnym fallbackiem
    resolved = resolve_encoder(codec, speed, prefer_hardware=prefer_hw)
    encoder_name = resolved.encoder_name
    actual_codec = resolved.codec

    # Obliczenie planu dla faktycznie wybranego kodeka
    plan = calculate_plan(video_info, start_s, end_s, target_mb, codec=actual_codec, speed=speed, input_path=input_path, crop_box=crop_box)
    dur_s = plan['duration_s']
    v_kbps = plan['video_kbps']
    a_kbps = plan['audio_kbps']
    has_audio = plan['has_audio']
    filter_str = plan['filter_str']
    hard_limit_bytes = plan['hard_limit_bytes']
    ffmpeg_bin = get_ffmpeg_path()

    temp_dir = get_temp_dir()
    unique_tag = f"{int(time.time() * 1000)}_{os.getpid()}"
    temp_output = os.path.join(temp_dir, f"cg_export_{unique_tag}_{os.path.basename(output_path)}")
    stats_file = os.path.join(temp_dir, f"cg_stats_{unique_tag}")

    # Szybka ścieżka: bezstratny Remux (Stream Copy), jeśli spełnia wszystkie warunki
    if plan['is_remux']:
        try:
            if progress_callback:
                progress_callback(ProgressUpdate(
                    stage='Błyskawiczny Remux (Kopiowanie strumieni)',
                    percent=30.0,
                    speed='Direct',
                    fps=0.0,
                    eta_s=0.5,
                    elapsed_s=0.1
                ))
            
            cmd_remux = [
                ffmpeg_bin, '-y', '-hide_banner',
                '-ss', str(start_s),
                '-to', str(end_s),
                '-i', input_path,
                '-c', 'copy',
                '-movflags', '+faststart',
                temp_output
            ]
            res = subprocess.run(cmd_remux, capture_output=True, creationflags=CREATE_NO_WINDOW)
            
            if res.returncode == 0 and os.path.exists(temp_output):
                remux_size = os.path.getsize(temp_output)
                if 1000 < remux_size <= hard_limit_bytes:
                    if progress_callback:
                        progress_callback(ProgressUpdate(
                            stage='Ukończono',
                            percent=100.0,
                            speed='Direct',
                            fps=0.0,
                            eta_s=0.0,
                            elapsed_s=0.2
                        ))
                    if os.path.exists(output_path):
                        try: os.remove(output_path)
                        except Exception: pass
                    shutil.move(temp_output, output_path)
                    return output_path

            # W razie niespełnienia limitu rozmiaru przez remux, usuwamy plik i przechodzimy do ponownego kodowania
            if os.path.exists(temp_output):
                try: os.remove(temp_output)
                except Exception: pass
        except Exception:
            if os.path.exists(temp_output):
                try: os.remove(temp_output)
                except Exception: pass

    common_args = ['-i', input_path, '-ss', str(start_s), '-to', str(end_s)]
    vf_args = ['-vf', filter_str] if filter_str else []
    audio_args = build_audio_stream_args(has_audio, a_kbps)

    current_vkbps = v_kbps
    max_attempts = 3
    attempt = 1

    try:
        while attempt <= max_attempts:
            if cancel_token and cancel_token.cancelled:
                raise EncodingError('Operacja anulowana przez użytkownika.')

            is_retry = (attempt > 1)
            if is_retry:
                stage_prefix = f"Korekta rozmiaru (próba {attempt}/{max_attempts}) - {encoder_name}"
            else:
                hw_desc = f"NVIDIA NVENC {actual_codec.value.upper()}" if 'nvenc' in encoder_name else (
                    f"AMD AMF {actual_codec.value.upper()}" if 'amf' in encoder_name else f"CPU {actual_codec.value.upper()}"
                )
                stage_prefix = f"Kompresja {hw_desc}"

            # Czy kodowanie CPU w 2 przebiegach?
            is_cpu_2pass = ('x264' in encoder_name or 'x265' in encoder_name) and speed == 'hq'

            if is_cpu_2pass:
                # Pass 1
                pass1_video_args = build_encoder_video_args(encoder_name, current_vkbps, speed=speed, pass_num=1, stats_file=stats_file, is_retry=is_retry)
                cmd_pass1 = [
                    ffmpeg_bin, '-y', '-hide_banner',
                    '-progress', 'pipe:1'
                ] + common_args + vf_args + pass1_video_args + ['-an', '-f', 'null', '-']
                
                _run_ffmpeg_with_progress(
                    cmd_pass1, dur_s,
                    f"{stage_prefix} [Przebieg 1/2]",
                    progress_callback, cancel_token,
                    stage_weight=0.35, stage_offset=0.0
                )

                if cancel_token and cancel_token.cancelled:
                    raise EncodingError('Operacja anulowana przez użytkownika.')

                # Pass 2
                pass2_video_args = build_encoder_video_args(encoder_name, current_vkbps, speed=speed, pass_num=2, stats_file=stats_file, is_retry=is_retry)
                cmd_pass2 = [
                    ffmpeg_bin, '-y', '-hide_banner',
                    '-progress', 'pipe:1'
                ] + common_args + vf_args + pass2_video_args + audio_args + [
                    '-movflags', '+faststart',
                    temp_output
                ]
                _run_ffmpeg_with_progress(
                    cmd_pass2, dur_s,
                    f"{stage_prefix} [Przebieg 2/2]",
                    progress_callback, cancel_token,
                    stage_weight=0.65, stage_offset=35.0
                )
            else:
                # 1 przebieg (NVENC / AMF / SVT-AV1 / Fast CPU)
                single_video_args = build_encoder_video_args(encoder_name, current_vkbps, speed=speed, pass_num=0, is_retry=is_retry)
                cmd_encode = [
                    ffmpeg_bin, '-y', '-hide_banner',
                    '-progress', 'pipe:1'
                ] + common_args + vf_args + single_video_args + audio_args + [
                    '-movflags', '+faststart',
                    temp_output
                ]
                _run_ffmpeg_with_progress(
                    cmd_encode, dur_s,
                    stage_prefix,
                    progress_callback, cancel_token,
                    stage_weight=1.0, stage_offset=0.0
                )

            # Weryfikacja pliku po zakończeniu kodowania
            if not os.path.exists(temp_output):
                raise EncodingError("Błąd kodowania: plik wyjściowy nie został utworzony.")

            actual_size = os.path.getsize(temp_output)
            if actual_size <= hard_limit_bytes:
                # Gwarancja spełniona: rzeczywisty rozmiar <= twardego limitu w bajtach!
                if actual_size < 1000:
                    raise EncodingError("Błąd kodowania: wygenerowany plik jest uszkodzony lub pusty.")
                
                # Bezpieczne przeniesienie na docelową ścieżkę
                if os.path.exists(output_path):
                    try: os.remove(output_path)
                    except Exception: pass
                shutil.move(temp_output, output_path)
                return output_path
            else:
                # Rozmiar przekroczył limit: ponowienie Z ORYGINALNEGO ŹRÓDŁA z zachowaniem kodeka i filtrów
                if attempt < max_attempts:
                    ratio = hard_limit_bytes / float(actual_size)
                    safety = 0.98 if attempt == 1 else 0.96
                    current_vkbps = max(int(current_vkbps * ratio * safety), 25)
                    try: os.remove(temp_output)
                    except Exception: pass
                    attempt += 1
                else:
                    try: os.remove(temp_output)
                    except Exception: pass
                    raise EncodingError(
                        f"Plik wyjściowy ({actual_size / 1_000_000:.2f} MB) przekracza dopuszczalny limit {target_mb:.2f} MB "
                        f"(maksimum: {hard_limit_bytes / 1_000_000:.2f} MB) po {max_attempts} próbach z kodekiem {actual_codec.value.upper()}. "
                        f"Zalecane: skróć klip o kilka sekund lub wybierz wyższy limit (np. 50 MB)."
                    )

        return output_path

    finally:
        # Sprzątanie plików tymczasowych
        if temp_output and os.path.exists(temp_output):
            try: os.remove(temp_output)
            except Exception: pass

        for d in (temp_dir, get_base_dir()):
            try:
                for f in os.listdir(d):
                    if unique_tag in f:
                        try: os.remove(os.path.join(d, f))
                        except Exception: pass
            except Exception:
                pass

def create_quality_preview(
    input_path: str,
    center_s: float,
    plan: dict,
    preset_mode: str = 'NVENC_HQ',
    codec: Optional[VideoCodec] = None,
    speed: str = 'hq',
    sample_dur_s: float = 6.0,
    progress_callback: Optional[Callable[[ProgressUpdate], None]] = None,
    cancel_token: Optional[CancellationToken] = None
) -> str:
    """
    Tworzy krótki wycinek wideo (5-6s) w folderze temp z DOKŁADNIE IDENTYCZNYMI parametrami jakości,
    kodekiem, presetem i filtrami, jakie zostaną użyte w pełnym eksporcie.
    """
    if not input_path or not os.path.exists(input_path):
        raise EncodingError("Brak pliku źródłowego do utworzenia próbki jakości.")

    ffmpeg_bin = get_ffmpeg_path()
    temp_dir = get_temp_dir()
    
    half_dur = sample_dur_s / 2.0
    start_s = max(center_s - half_dur, 0.0)
    end_s = start_s + sample_dur_s
    dur_s = sample_dur_s
    
    unique_tag = f"{int(time.time() * 1000)}_{os.getpid()}"
    sample_output = os.path.join(temp_dir, f"CutGut_sample_{unique_tag}.mp4")
    
    if codec is None:
        parsed_codec, parsed_speed, prefer_hw = parse_preset_mode(preset_mode)
        codec = parsed_codec
        speed = parsed_speed
    else:
        prefer_hw = (speed in ('hq', 'fast')) and ('CPU' not in preset_mode.upper())

    resolved = resolve_encoder(codec, speed, prefer_hardware=prefer_hw)
    encoder_name = resolved.encoder_name

    v_kbps = plan['video_kbps']
    a_kbps = plan['audio_kbps']
    has_audio = plan.get('has_audio', True)
    vf_filter = plan.get('filter_str')
    
    common_args = ['-ss', f"{start_s:.2f}", '-to', f"{end_s:.2f}", '-i', input_path]
    vf_args = ['-vf', vf_filter] if vf_filter else []

    if plan.get('is_remux'):
        cmd = [
            ffmpeg_bin, '-y', '-hide_banner',
            '-ss', f"{start_s:.2f}", '-to', f"{end_s:.2f}",
            '-i', input_path,
            '-c', 'copy',
            '-movflags', '+faststart',
            sample_output
        ]
        res = subprocess.run(cmd, capture_output=True, creationflags=CREATE_NO_WINDOW)
        if res.returncode == 0 and os.path.exists(sample_output):
            return sample_output

    # Użycie dokładnie tej samej funkcji budującej argumenty co w eksporcie
    video_args = build_encoder_video_args(encoder_name, v_kbps, speed=speed, pass_num=0)
    audio_args = build_audio_stream_args(has_audio, a_kbps)

    cmd = [
        ffmpeg_bin, '-y', '-hide_banner',
        '-progress', 'pipe:1'
    ] + common_args + vf_args + video_args + audio_args + [
        '-movflags', '+faststart',
        sample_output
    ]

    _run_ffmpeg_with_progress(cmd, dur_s, f'Generowanie próbki jakości ({encoder_name})', progress_callback, cancel_token)
    if os.path.exists(sample_output):
        return sample_output
    raise EncodingError("Nie udało się wygenerować próbki jakości.")

def _run_ffmpeg_with_progress(
    cmd: list,
    total_duration_s: float,
    stage_name: str,
    progress_callback: Optional[Callable[[ProgressUpdate], None]],
    cancel_token: Optional[CancellationToken],
    stage_weight: float = 1.0,
    stage_offset: float = 0.0
):
    start_time = time.time()
    proc = subprocess.Popen(
        cmd,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        bufsize=1,
        universal_newlines=True,
        creationflags=CREATE_NO_WINDOW
    )

    if cancel_token:
        cancel_token.current_process = proc

    stderr_lines = []
    def drain_stderr():
        try:
            for l in proc.stderr:
                if len(stderr_lines) < 100:
                    stderr_lines.append(l)
                else:
                    stderr_lines.pop(0)
                    stderr_lines.append(l)
        except Exception:
            pass

    t_err = threading.Thread(target=drain_stderr, daemon=True)
    t_err.start()

    out_time_us = 0
    speed_str = '1.0x'
    fps_val = 0.0

    try:
        while True:
            if cancel_token and cancel_token.cancelled:
                proc.terminate()
                raise EncodingError('Operacja anulowana przez użytkownika.')

            line = proc.stdout.readline()
            if not line and proc.poll() is not None:
                break
            
            line = line.strip()
            if not line:
                continue

            if '=' in line:
                key, _, val = line.partition('=')
                key, val = key.strip(), val.strip()
                
                if key == 'out_time_us':
                    try: out_time_us = int(val)
                    except ValueError: pass
                elif key == 'speed':
                    speed_str = val
                elif key == 'fps':
                    try: fps_val = float(val)
                    except ValueError: pass
                elif key == 'progress' and val == 'continue':
                    cur_time_s = out_time_us / 1000000.0
                    sub_pct = min(max(cur_time_s / max(total_duration_s, 0.1), 0.0), 1.0)
                    overall_pct = stage_offset + (sub_pct * stage_weight * 100.0)
                    
                    elapsed = time.time() - start_time
                    if sub_pct > 0.01 and elapsed > 0.5:
                        total_est = elapsed / sub_pct
                        eta = max(total_est - elapsed, 0.0)
                    else:
                        eta = 0.0

                    if progress_callback:
                        progress_callback(ProgressUpdate(
                            stage=stage_name,
                            percent=min(overall_pct, 100.0),
                            speed=speed_str,
                            fps=fps_val,
                            eta_s=eta,
                            elapsed_s=elapsed
                        ))

        ret = proc.wait()
        t_err.join(timeout=0.5)

        if ret != 0:
            err_msg = "".join(stderr_lines)
            if cancel_token and cancel_token.cancelled:
                raise EncodingError('Operacja anulowana.')
            raise EncodingError(f'Błąd FFmpeg (kod {ret}): {err_msg[-300:]}')

    finally:
        if cancel_token and cancel_token.current_process == proc:
            cancel_token.current_process = None

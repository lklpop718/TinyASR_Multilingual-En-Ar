import gzip
import io
import shutil
import tarfile
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
MODELS_DIR = ROOT / "models"
CRATE_DIR = ROOT / "vendor" / "tinyasr_crate"

HF_BASE = "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models"
MODELS = [
    ("ar.tzf.gz", "ar.tzf"),
    ("en-es-it-pt.tzf.gz", "en-es-it-pt.tzf"),
    ("silero_vad.onnx.gz", "silero_vad.onnx"),
    ("tinylid.bin.gz", "tinylid.bin"),
    ("tinypar.tpar.gz", "tinypar.tpar"),
]

def fetch_tinyasr_crate():
    if (CRATE_DIR / "Cargo.toml").exists():
        print(f"[SKIP] tinyasr crate already at {CRATE_DIR}", flush=True)
        return
    CRATE_DIR.parent.mkdir(parents=True, exist_ok=True)
    url = "https://static.crates.io/crates/tinyasr/tinyasr-0.1.0.crate"
    print(f"[GET] {url}", flush=True)
    req = urllib.request.Request(url, headers={"User-Agent": "tinyasr-en-ar-setup"})
    with urllib.request.urlopen(req, timeout=60) as resp:
        data = resp.read()
    print(f"[OK] Downloaded crate: {len(data)/1024:.1f} KB", flush=True)
    tmp_dir = CRATE_DIR.parent / "_crate_tmp"
    if tmp_dir.exists():
        shutil.rmtree(tmp_dir, ignore_errors=True)
    tmp_dir.mkdir(parents=True, exist_ok=True)
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as tf:
        tf.extractall(tmp_dir)
    extracted = next(tmp_dir.iterdir())
    if CRATE_DIR.exists():
        shutil.rmtree(CRATE_DIR, ignore_errors=True)
    shutil.move(str(extracted), str(CRATE_DIR))
    shutil.rmtree(tmp_dir, ignore_errors=True)
    print(f"[OK] Extracted to {CRATE_DIR}", flush=True)

def fetch_models():
    MODELS_DIR.mkdir(parents=True, exist_ok=True)
    for remote_gz, local_name in MODELS:
        dest = MODELS_DIR / local_name
        if dest.exists() and dest.stat().st_size > 100_000:
            print(f"[SKIP] {dest.name} ({dest.stat().st_size/1048576:.2f} MB)", flush=True)
            continue
        url = f"{HF_BASE}/{remote_gz}"
        print(f"[GET] {remote_gz} -> {local_name} ...", flush=True)
        req = urllib.request.Request(url, headers={"User-Agent": "tinyasr-en-ar-setup"})
        tmp = MODELS_DIR / f"{local_name}.tmp"
        with urllib.request.urlopen(req, timeout=300) as resp:
            total = int(resp.headers.get("Content-Length") or 0)
            gz_path = MODELS_DIR / f"{remote_gz}.part"
            got = 0
            last_pct = -10
            with open(gz_path, "wb") as gf:
                while True:
                    chunk = resp.read(256 * 1024)
                    if not chunk:
                        break
                    gf.write(chunk)
                    got += len(chunk)
                    if total > 0:
                        pct = int(got * 100 / total)
                        if pct >= last_pct + 20:
                            print(f"  ... {remote_gz}: {pct}% ({got/1048576:.1f}/{total/1048576:.1f} MB)", flush=True)
                            last_pct = pct
            with gzip.open(gz_path, "rb") as gz, open(tmp, "wb") as out:
                shutil.copyfileobj(gz, out, length=1024 * 1024)
            gz_path.unlink(missing_ok=True)
        tmp.replace(dest)
        print(f"[OK] {dest.name} ({dest.stat().st_size/1048576:.2f} MB)", flush=True)

if __name__ == "__main__":
    fetch_tinyasr_crate()
    fetch_models()
    print("[DONE] tinyasr crate + all 5 models ready.", flush=True)

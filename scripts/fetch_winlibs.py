import os
import shutil
import urllib.request
import zipfile
from pathlib import Path

URL = "https://github.com/brechtsanders/winlibs_mingw/releases/download/16.2.0posix-23.1.3-14.0.0-ucrt-r3/winlibs-x86_64-posix-seh-gcc-16.2.0-mingw-w64ucrt-14.0.0-r3.zip"
BASE = Path(os.environ["LOCALAPPDATA"]) / "TinyASR_BuildTools"
DEST = BASE / "mingw64"
ZIP_PATH = BASE / "winlibs.zip"

def main():
    if (DEST / "bin" / "gcc.exe").exists():
        print(f"[SKIP] WinLibs already installed at {DEST}", flush=True)
        return
    BASE.mkdir(parents=True, exist_ok=True)
    print(f"[GET] Downloading portable WinLibs MinGW-w64 (263.6 MB)...", flush=True)
    req = urllib.request.Request(URL, headers={"User-Agent": "tinyasr-setup"})
    with urllib.request.urlopen(req, timeout=600) as resp:
        total = int(resp.headers.get("Content-Length") or 0)
        got = 0
        last_pct = -10
        with open(ZIP_PATH, "wb") as f:
            while True:
                chunk = resp.read(512 * 1024)
                if not chunk:
                    break
                f.write(chunk)
                got += len(chunk)
                if total > 0:
                    pct = int(got * 100 / total)
                    if pct >= last_pct + 10:
                        print(f"  ... winlibs: {pct}% ({got/1048576:.1f}/{total/1048576:.1f} MB)", flush=True)
                        last_pct = pct
    print("[EXTRACT] Extracting mingw64...", flush=True)
    with zipfile.ZipFile(ZIP_PATH, "r") as zf:
        zf.extractall(BASE)
    ZIP_PATH.unlink(missing_ok=True)
    if (DEST / "bin" / "gcc.exe").exists():
        print(f"[OK] Ready: {DEST / 'bin' / 'gcc.exe'}", flush=True)
    else:
        raise RuntimeError(f"Extraction finished but gcc.exe not found under {DEST}")

if __name__ == "__main__":
    main()

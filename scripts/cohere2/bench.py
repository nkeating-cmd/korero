"""Run Kōrero's own --eval-transcribe over the corpus for each model and score it.

    python bench.py <korero.exe> <models_dir> <out_dir> --models a,b,c --sets nz,fleurs,cohere
                    [--accelerator cpu|directml] [--limit N]

Writes <out_dir>/<model>/<set>/<clip>.json (Kōrero's eval JSON) and prints a summary.
Already-written results are reused, so a run can be resumed.
"""
import argparse
import json
import re
import subprocess
import sys
import unicodedata
from pathlib import Path

import jiwer

ROOT = Path(__file__).parent
ap = argparse.ArgumentParser()
ap.add_argument("exe"); ap.add_argument("models_dir"); ap.add_argument("out")
ap.add_argument("--models", required=True); ap.add_argument("--sets", default="nz,fleurs")
ap.add_argument("--accelerator", default=None); ap.add_argument("--limit", type=int, default=0)
a = ap.parse_args()


def corpus(name):
    if name == "nz":
        refs = json.loads((ROOT / "corpus/nz/refs.json").read_text(encoding="utf-8-sig"))
        return [(r["id"], ROOT / f"corpus/nz/{r['id']}.wav", r["text"]) for r in refs]
    if name == "fleurs":
        refs = json.loads((ROOT / "corpus/fleurs/refs.json").read_text(encoding="utf-8"))
        return [(r["id"][:-4], ROOT / f"corpus/fleurs/wav/{r['id']}", r["text"]) for r in refs]
    if name in ("nz-all", "fleurs-all"):  # one long file per set: one model load
        return [(name, ROOT / f"corpus/{name}.wav", (ROOT / f"corpus/{name}.txt").read_text(encoding="utf-8"))]
    if name == "latency":  # 12 short dictation-sized clips, one load each
        refs = json.loads((ROOT / "corpus/nz/refs.json").read_text(encoding="utf-8-sig"))[::8]
        return [(r["id"], ROOT / f"corpus/nz/{r['id']}.wav", r["text"]) for r in refs]
    if name == "nic":  # Nic's own dictations: no reference, compared by eye only
        return [(p.stem, p, None) for p in sorted((ROOT / "corpus/nic").glob("*.wav"))]
    raise SystemExit(f"unknown set {name}")


def norm(t):
    t = unicodedata.normalize("NFD", t.lower())
    t = "".join(c for c in t if unicodedata.category(c) != "Mn")  # macrons off: Taupo = Taupō
    t = t.replace("&", " and ")
    t = re.sub(r"[^\w\s']", " ", t)
    return re.sub(r"\s+", " ", t).strip()


for model in a.models.split(","):
    for s in a.sets.split(","):
        clips = corpus(s)[: a.limit or None]
        outdir = Path(a.out) / model / s
        outdir.mkdir(parents=True, exist_ok=True)
        refs, hyps, audio_s, trans_ms, load_ms = [], [], 0.0, 0, []
        todo = [str(w) for cid, w, _ in clips if not (outdir / f"{Path(w).stem}.json").exists()]
        if todo:  # one process, one model load, for the whole set
            lst = outdir / "_list.txt"
            lst.write_text(chr(10).join(todo), encoding="utf-8")
            cmd = [a.exe, "--eval-transcribe", str(lst), "--model", model, "--out", str(outdir),
                   "--models-dir", a.models_dir, "--language", "en"]
            if a.accelerator:
                cmd += ["--accelerator", a.accelerator]
            r = subprocess.run(cmd, capture_output=True, timeout=7200)
            if r.returncode:
                print(f"  {model} {s}: exit {r.returncode}", file=sys.stderr)
        for cid, wav, ref in clips:
            out = outdir / f"{Path(wav).stem}.json"
            if not out.exists():
                print(f"  {model} {cid}: no result", file=sys.stderr)
                continue
            j = json.loads(out.read_text(encoding="utf-8"))
            if j.get("error"):
                print(f"  {model} {cid}: {j['error']}", file=sys.stderr)
            audio_s += j["audio_seconds"]; trans_ms += j["transcribe_ms"]; load_ms.append(j["load_ms"])
            if ref is not None:
                refs.append(norm(ref)); hyps.append(norm(j["text"]))
        if refs:
            wer = jiwer.wer(refs, hyps) * 100
        rtf = audio_s / (trans_ms / 1000) if trans_ms else 0
        load = max(load_ms) if load_ms else 0
        print(f"{model:32s} {s:7s} n={len(clips):3d} "
              + (f"WER {wer:5.2f}% " if refs else "")
              + f"speed {rtf:6.1f}x real time, load {load/1000:.1f}s", flush=True)

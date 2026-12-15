"""WER of ONNX dirs on a fixed 40-clip subset (20 FLEURS, 20 NZ), CPU. python qeval.py dir [dir...]"""
import json, sys, re, unicodedata, time
from pathlib import Path
import numpy as np, onnxruntime as ort, soundfile as sf, jiwer
R = Path(__file__).parent
fl = json.loads((R/"corpus/fleurs/refs.json").read_text(encoding="utf-8"))[:20]
nz = json.loads((R/"corpus/nz/refs.json").read_text(encoding="utf-8"))[::4][:20]
clips = [(R/f"corpus/fleurs/wav/{r['id']}", r["text"]) for r in fl] + [(R/f"corpus/nz/{r['id']}.wav", r["text"]) for r in nz]
def norm(t):
    t = unicodedata.normalize("NFD", t.lower()); t = "".join(c for c in t if unicodedata.category(c) != "Mn")
    return re.sub(r"\s+", " ", re.sub(r"[^\w\s']", " ", t)).strip()
for d in map(Path, sys.argv[1:]):
    meta = json.loads((d/"meta.json").read_text(encoding="utf-8"))
    vocab = {}
    for line in (d/"tokens.txt").read_text(encoding="utf-8").splitlines():
        p, i = line.rsplit(" ", 1); vocab[p] = int(i)
    inv = {v: k for k, v in vocab.items()}
    so = ort.SessionOptions(); so.intra_op_num_threads = 8
    enc = ort.InferenceSession(str(d/"encoder.onnx"), so); dec = ort.InferenceSession(str(d/"decoder.onnx"), so)
    prompt = [vocab[t.replace("{transcript_mode}", "clean").replace("{language}", "en")] for t in meta["prompt_template"]]
    hyps, refs, t0, secs = [], [], time.time(), 0
    for wav, ref in clips:
        a, _ = sf.read(wav, dtype="float32"); secs += len(a) / 16000
        ck, cv = enc.run(None, {"audio": a[None]})
        pk = np.zeros((meta["layers"], 1, meta["kv_heads"], 0, meta["head_dim"]), np.float32); pv = pk.copy()
        feed, out = np.array([prompt], np.int64), []
        for _ in range(300):
            lg, pk, pv = dec.run(None, {"input_ids": feed, "past_k": pk, "past_v": pv, "cross_k": ck, "cross_v": cv})
            t = int(lg[0].argmax())
            if t == meta["eos_id"]: break
            out.append(t); feed = np.array([[t]], np.int64)
        txt = "".join(inv[i] for i in out if not inv[i].startswith("<|")).replace("▁", " ")
        hyps.append(norm(txt)); refs.append(norm(ref))
    dt = time.time() - t0
    print(f"{d.name:24s} WER {jiwer.wer(refs, hyps)*100:5.2f}%  ({secs/dt:.1f}x real time, CPU 8 threads)", flush=True)

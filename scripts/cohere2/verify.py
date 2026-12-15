"""Check exported graphs against transformers' generate() on the same clips.

    python verify.py <weights_dir> <onnx_dir> <wav> [<wav> ...] [--no-ref] [--mode clean|verbatim]

Prints one line per clip: same/DIFF, then both transcripts when they differ.
"""
import json
import sys
import time
from pathlib import Path

import numpy as np
import onnxruntime as ort
import soundfile as sf

args = [a for a in sys.argv[1:]]
mode = "verbatim"
if "--mode" in args:
    i = args.index("--mode"); mode = args[i + 1]; del args[i : i + 2]
no_ref = "--no-ref" in args
args = [a for a in args if a != "--no-ref"]
SRC, ONNX, wavs = Path(args[0]), Path(args[1]), args[2:]

meta = json.loads((ONNX / "meta.json").read_text(encoding="utf-8"))
vocab = {}
for line in (ONNX / "tokens.txt").read_text(encoding="utf-8").splitlines():
    piece, idx = line.rsplit(" ", 1)
    vocab[piece] = int(idx)
inv = {v: k for k, v in vocab.items()}
so = ort.SessionOptions()
so.intra_op_num_threads = 8
enc = ort.InferenceSession(str(ONNX / "encoder.onnx"), so, providers=["CPUExecutionProvider"])
dec = ort.InferenceSession(str(ONNX / "decoder.onnx"), so, providers=["CPUExecutionProvider"])


def prompt(lang):
    out = []
    for t in meta["prompt_template"]:
        t = t.replace("{transcript_mode}", mode).replace("{language}", lang or "unklang")
        out.append(vocab[t])
    return out


def detok(ids):
    pieces = [inv[i] for i in ids if not inv[i].startswith("<|")]
    buf = bytearray()
    for p in pieces:
        if len(p) == 6 and p.startswith("<0x") and p.endswith(">"):
            buf.append(int(p[3:5], 16))
        else:
            buf += p.replace("▁", " ").encode("utf-8")
    return buf.decode("utf-8", "replace").strip()


def onnx_transcribe(audio, lang):
    ck, cv = enc.run(None, {"audio": audio[None].astype(np.float32)})
    L, KVH, D = meta["layers"], meta["kv_heads"], meta["head_dim"]
    pk = np.zeros((L, 1, KVH, 0, D), np.float32); pv = pk.copy()
    feed = np.array([prompt(lang)], np.int64)
    out = []
    for _ in range(512):
        logits, pk, pv = dec.run(None, {"input_ids": feed, "past_k": pk, "past_v": pv, "cross_k": ck, "cross_v": cv})
        t = int(logits[0].argmax())
        if t == meta["eos_id"]:
            break
        out.append(t)
        feed = np.array([[t]], np.int64)
    return detok(out)


if not no_ref:
    import torch
    from transformers import AutoModelForSpeechSeq2Seq, AutoProcessor
    proc = AutoProcessor.from_pretrained(SRC)
    model = AutoModelForSpeechSeq2Seq.from_pretrained(SRC, dtype=torch.float32, attn_implementation="eager").eval()
    proc.feature_extractor.dither = 0.0


def lang_of(path):
    name = Path(path).name.lower()
    for code, lang in (("cmn", "zh"), ("ja_", "ja"), ("ko_", "ko"), ("ar_", "ar"), ("de_", "de"), ("el_", "el"),
                       ("es_", "es"), ("fr_", "fr"), ("it_", "it"), ("nl_", "nl"), ("pl_", "pl"), ("pt_", "pt"), ("vi_", "vi")):
        if name.startswith(code):
            return lang
    return "en"


same = 0
for w in wavs:
    audio, sr = sf.read(w, dtype="float32")
    if audio.ndim > 1:
        audio = audio.mean(1)
    assert sr == 16000, (w, sr)
    lang = lang_of(w)
    t0 = time.time(); hyp = onnx_transcribe(audio, lang); dt = time.time() - t0
    if no_ref:
        print(f"{Path(w).name}\t{dt:.2f}s\t{hyp}")
        continue
    inputs = proc.apply_transcription_request(audio, language=lang, transcript_mode=mode, return_tensors="pt")
    inputs = {k: v for k, v in inputs.items() if k != "audio_chunk_index"}
    with torch.no_grad():
        gen = model.generate(**inputs, max_new_tokens=512, do_sample=False, num_beams=1)
    plen = inputs["decoder_input_ids"].shape[1]
    ref = proc.tokenizer.decode(gen[0][plen:], skip_special_tokens=True).strip()
    ok = ref == hyp
    same += ok
    print(f"{'same' if ok else 'DIFF'}\t{Path(w).name}\t{dt:.2f}s\t{hyp if ok else ''}")
    if not ok:
        print(f"   ref: {ref}\n   onx: {hyp}")
if not no_ref:
    print(f"identical: {same}/{len(wavs)}")

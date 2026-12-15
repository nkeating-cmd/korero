"""Export Cohere Transcribe 2 (2B or Nano) to the two ONNX graphs Kōrero loads.

    python export_onnx.py <weights_dir> <out_dir>

encoder.onnx  audio f32 [1, samples] (16 kHz mono)
              -> cross_k, cross_v f32 [layers, 1, heads, frames, head_dim]
              The processor's front end is inside the graph (pre-emphasis, centred STFT as a
              convolution, Slaney mel, log, per-mel normalisation), without its 1e-5 dither.
decoder.onnx  input_ids i64 [1, n], past_k / past_v f32 [layers, 1, kv_heads, past, head_dim],
              cross_k, cross_v
              -> logits f32 [1, vocab] (last position), present_k / present_v (past + n)
              Positions and the causal mask come from the past length, so the prompt goes in
              one call and each new token in the next.
tokens.txt    "<piece> <id>" per line, for transcribe-rs's load_vocab.
meta.json     dims, prompt template, eos, for Kōrero's loader.

Written from the transformers implementation (cohere_asr_v2, main branch, Dec 2026); the graphs
are checked against transformers' own generate() by verify.py.
"""
import json
import math
import sys
from pathlib import Path

import numpy as np
import shutil
import onnx
import torch
from torch import nn
from transformers import AutoModelForSpeechSeq2Seq, AutoProcessor

torch.manual_seed(0)
SRC, OUT = Path(sys.argv[1]), Path(sys.argv[2])
OUT.mkdir(parents=True, exist_ok=True)
TMP = OUT / "_tmp"
TMP.mkdir(exist_ok=True)

processor = AutoProcessor.from_pretrained(SRC)
model = AutoModelForSpeechSeq2Seq.from_pretrained(
    SRC, dtype=torch.float32, attn_implementation="eager"
).eval()
model.requires_grad_(False)
fe = processor.feature_extractor
cfg = model.config
dcfg = cfg.decoder_config
dec = model.model.decoder
enc = model.model.encoder
proj = model.model.multi_modal_projector
L = dcfg.num_hidden_layers
H = dcfg.num_attention_heads
KVH = dcfg.num_key_value_heads
D = dcfg.head_dim


def _conv_module_forward(self, hidden_states, attention_mask=None):
    """The encoder's convolution module with its 1x1 convolutions as matrix products, so
    int8 quantisation reaches them (about a third of the encoder). Same maths; one clip,
    so no padding mask."""
    w1 = self.pointwise_conv1.weight[:, :, 0]
    h = nn.functional.linear(hidden_states, w1, self.pointwise_conv1.bias)  # [B, T, 2C]
    h = nn.functional.glu(h, dim=-1).transpose(1, 2)  # [B, C, T]
    h = self.activation(self.norm(self.depthwise_conv(h))).transpose(1, 2)
    w2 = self.pointwise_conv2.weight[:, :, 0]
    return nn.functional.linear(h, w2, self.pointwise_conv2.bias)


for _m in model.modules():
    if type(_m).__name__ == "CohereAsrV2EncoderConvolutionModule":
        _m.forward = _conv_module_forward.__get__(_m)


def rms(norm: nn.Module, x: torch.Tensor) -> torch.Tensor:
    var = x.pow(2).mean(-1, keepdim=True)
    return norm.weight * (x * torch.rsqrt(var + norm.variance_epsilon))


class FrontEnd(nn.Module):
    """CohereAsrFeatureExtractor for one clip, dither off."""

    def __init__(self):
        super().__init__()
        n_fft, win, hop = fe.n_fft, fe.win_length, fe.hop_length
        self.n_fft, self.hop = n_fft, hop
        self.pre = float(fe.preemphasis)
        window = torch.hann_window(win, periodic=False, dtype=torch.float64)
        lpad = (n_fft - win) // 2
        window = nn.functional.pad(window, (lpad, n_fft - win - lpad))
        k = torch.arange(n_fft // 2 + 1, dtype=torch.float64)[:, None]
        n = torch.arange(n_fft, dtype=torch.float64)[None, :]
        ang = 2 * math.pi * k * n / n_fft
        basis = torch.cat([torch.cos(ang) * window, -torch.sin(ang) * window], 0)
        self.register_buffer("basis", basis.float()[:, None, :])  # [2F, 1, n_fft]
        self.register_buffer("mel", fe.mel_filters.float().T.contiguous())  # [F, mels]
        self.F = n_fft // 2 + 1

    def forward(self, audio: torch.Tensor) -> torch.Tensor:
        n = audio.shape[1]
        x = torch.cat([audio[:, :1], audio[:, 1:] - self.pre * audio[:, :-1]], dim=1)
        x = nn.functional.pad(x[:, None, :], (self.n_fft // 2, self.n_fft // 2))
        spec = nn.functional.conv1d(x, self.basis, stride=self.hop)  # [1, 2F, frames]
        frames = n // self.hop  # the processor's valid frames
        spec = spec[:, :, :frames]
        re, im = spec[:, : self.F], spec[:, self.F :]
        power = re * re + im * im  # [1, F, T]
        mel = torch.matmul(power.transpose(1, 2), self.mel)  # [1, T, mels]
        mel = torch.log(mel + 2.0**-24)
        mean = mel.mean(dim=1, keepdim=True)
        t = mel.shape[1]
        var = ((mel - mean) ** 2).sum(dim=1, keepdim=True) / (t - 1)
        return (mel - mean) / (torch.sqrt(var) + 1e-5)


class Encoder(nn.Module):
    def __init__(self):
        super().__init__()
        self.front = FrontEnd()
        self.enc, self.proj, self.layers = enc, proj, dec.layers

    def forward(self, audio):
        feats = self.front(audio)
        hidden = self.enc(feats).last_hidden_state
        hidden = self.proj(hidden)  # [1, S, dec_hidden]
        b, s, _ = hidden.shape
        ks, vs = [], []
        for layer in self.layers:
            ca = layer.encoder_attn
            k = rms(ca.k_norm, ca.k_proj(hidden).view(b, s, -1, D)).transpose(1, 2)
            v = ca.v_proj(hidden).view(b, s, -1, D).transpose(1, 2)
            ks.append(k)
            vs.append(v)
        return torch.stack(ks), torch.stack(vs)


def rotate_half(x):
    h = x.shape[-1] // 2
    return torch.cat((-x[..., h:], x[..., :h]), dim=-1)


class Decoder(nn.Module):
    def __init__(self):
        super().__init__()
        self.register_buffer("inv_freq", dec.rotary_emb.inv_freq.float().clone())
        self.dec, self.proj_out = dec, model.proj_out

    def forward(self, input_ids, past_k, past_v, cross_k, cross_v):
        b, n = input_ids.shape
        past = past_k.shape[3]
        h = self.dec.embed_tokens(input_ids)
        pos = (torch.arange(n, device=h.device) + past).float()
        freqs = pos[:, None] * self.inv_freq[None, :]
        emb = torch.cat((freqs, freqs), dim=-1)
        cos, sin = emb.cos()[None, None], emb.sin()[None, None]
        # causal mask over [past + n] keys for the n queries
        q_idx = torch.arange(n)[:, None] + past
        k_idx = torch.arange(past + n)[None, :]
        mask = torch.where(k_idx <= q_idx, 0.0, float("-inf"))[None, None]
        rep = H // KVH
        new_k, new_v = [], []
        for i, layer in enumerate(self.dec.layers):
            sa = layer.self_attn
            r = h
            x = rms(layer.input_layernorm, h)
            q = rms(sa.q_norm, sa.q_proj(x).view(b, n, -1, D)).transpose(1, 2)
            k = rms(sa.k_norm, sa.k_proj(x).view(b, n, -1, D)).transpose(1, 2)
            v = sa.v_proj(x).view(b, n, -1, D).transpose(1, 2)
            q = q * cos + rotate_half(q) * sin
            k = k * cos + rotate_half(k) * sin
            k = torch.cat([past_k[i], k], dim=2)
            v = torch.cat([past_v[i], v], dim=2)
            new_k.append(k)
            new_v.append(v)
            kk = k.repeat_interleave(rep, dim=1)
            vv = v.repeat_interleave(rep, dim=1)
            w = torch.matmul(q, kk.transpose(2, 3)) * sa.scaling + mask
            w = torch.softmax(w, dim=-1)
            a = torch.matmul(w, vv).transpose(1, 2).reshape(b, n, -1)
            h = r + sa.o_proj(a)

            ca = layer.encoder_attn
            r = h
            x = rms(layer.post_attention_layernorm, h)
            q = rms(ca.q_norm, ca.q_proj(x).view(b, n, -1, D)).transpose(1, 2)
            w = torch.softmax(torch.matmul(q, cross_k[i].transpose(2, 3)) * ca.scaling, dim=-1)
            a = torch.matmul(w, cross_v[i]).transpose(1, 2).reshape(b, n, -1)
            h = r + ca.o_proj(a)

            r = h
            h = r + layer.mlp(rms(layer.final_layernorm, h))
        h = rms(self.dec.norm, h)
        logits = self.proj_out(h[:, -1, :])
        return logits, torch.stack(new_k), torch.stack(new_v)


@torch.no_grad()
def main():
    if "--meta-only" in sys.argv:
        return write_meta()
    encoder, decoder = Encoder().eval(), Decoder().eval()
    audio = torch.randn(1, 16000 * 7) * 0.05
    ck, cv = encoder(audio)
    print("encoder out", tuple(ck.shape))
    torch.onnx.export(
        encoder,
        (audio,),
        str(TMP / "encoder.onnx"),
        input_names=["audio"],
        output_names=["cross_k", "cross_v"],
        dynamic_axes={"audio": {1: "samples"}, "cross_k": {3: "frames"}, "cross_v": {3: "frames"}},
        opset_version=17,
        dynamo=False,
    )
    ids = torch.tensor([[13764, 7, 4, 16, 62, 62]], dtype=torch.long)
    pk = torch.zeros(L, 1, KVH, 0, D)
    torch.onnx.export(
        decoder,
        (ids, pk, pk.clone(), ck, cv),
        str(TMP / "decoder.onnx"),
        input_names=["input_ids", "past_k", "past_v", "cross_k", "cross_v"],
        output_names=["logits", "present_k", "present_v"],
        dynamic_axes={
            "input_ids": {1: "n"},
            "past_k": {3: "past"},
            "past_v": {3: "past"},
            "cross_k": {3: "frames"},
            "cross_v": {3: "frames"},
            "present_k": {3: "total"},
            "present_v": {3: "total"},
        },
        opset_version=17,
        dynamo=False,
    )

    for name in ("encoder", "decoder"):
        m = onnx.load(str(TMP / f"{name}.onnx"))
        onnx.save(m, str(OUT / f"{name}.onnx"), save_as_external_data=True,
                  all_tensors_to_one_file=True, location=f"{name}.onnx.data", size_threshold=1024)
    shutil.rmtree(TMP)
    write_meta()


def write_meta():
    tok = processor.tokenizer
    vocab = tok.get_vocab()
    with open(OUT / "tokens.txt", "w", encoding="utf-8") as f:
        for piece, idx in sorted(vocab.items(), key=lambda kv: kv[1]):
            if " " in piece or "\n" in piece:
                piece = piece.replace(" ", "▁")
            f.write(f"{piece} {idx}\n")
    template = processor.prompt_template if hasattr(processor, "prompt_template") else None
    if template is None:
        template = json.loads((SRC / "processor_config.json").read_text(encoding="utf-8"))["prompt_template"]
    meta = {
        "model": SRC.name,
        "layers": L,
        "heads": H,
        "kv_heads": KVH,
        "head_dim": D,
        "vocab": int(dcfg.vocab_size),
        "eos_id": int(cfg.eos_token_id),
        "max_positions": int(dcfg.max_position_embeddings),
        "prompt_template": template,
        "languages": json.loads((SRC / "processor_config.json").read_text(encoding="utf-8"))["prompt_slots"]["language"]["values"],
        "sample_rate": 16000,
        "max_chunk_s": float(fe.max_audio_clip_s),
        "boundary_search_s": float(fe.overlap_chunk_second),
    }
    (OUT / "meta.json").write_text(json.dumps(meta, indent=2, ensure_ascii=False), encoding="utf-8")
    print("wrote", OUT)


main()

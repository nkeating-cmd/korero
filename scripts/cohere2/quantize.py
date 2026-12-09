"""Dynamic int8 quantisation of the exported graphs: MatMul weights int8 per channel; the
front end (mel filterbank), depthwise convolutions, norms and softmax stay float32.

    python quantize.py <fp32_dir> <int8_dir> [--weight u8|s8]
"""
import re
import shutil
import sys
from pathlib import Path

import onnx
from onnxruntime.quantization import QuantType, quantize_dynamic

src, dst = Path(sys.argv[1]), Path(sys.argv[2])
wt = QuantType.QUInt8 if "--weight" in sys.argv and sys.argv[sys.argv.index("--weight") + 1] == "u8" else QuantType.QInt8
# The front end's mel filterbank is a MatMul with a constant matrix: int8 there wrecks the
# features (Nano went from 7.8% to 11.9% WER on the 40-clip check). Always keep it float.
exclude = "front/"
if "--exclude" in sys.argv:
    exclude += "|" + sys.argv[sys.argv.index("--exclude") + 1]
dst.mkdir(parents=True, exist_ok=True)
for name in ("encoder", "decoder"):
    g = onnx.load(str(src / f"{name}.onnx"), load_external_data=False).graph
    nodes_to_exclude = [n.name for n in g.node if n.op_type == "MatMul" and re.search(exclude, n.name)]
    print(name, "kept float:", nodes_to_exclude)
    quantize_dynamic(
        nodes_to_exclude=nodes_to_exclude,
        model_input=str(src / f"{name}.onnx"),
        model_output=str(dst / f"{name}.onnx"),
        op_types_to_quantize=["MatMul"],
        per_channel=True,
        weight_type=wt,
        use_external_data_format=True,
        extra_options={"MatMulConstBOnly": True},
    )
for f in ("tokens.txt", "meta.json"):
    shutil.copy(src / f, dst / f)
print("quantised", wt, "->", dst)

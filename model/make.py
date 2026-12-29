"""Makes the files of the AI model for `crates/ashlar-app/src/describer.rs`.

The model is TIPSv2-B/14 of Google, with the Apache License 2.0:
https://huggingface.co/google/tipsv2-b14 has `model.safetensors` and
`tokenizer.model`. This script changes them: it writes the model again in a
simple form, gives the numbers 8 bits, and puts it into the format of Core ML.
Only macOS can run it.

    python3 -m venv env
    env/bin/pip install torch==2.7.0 'numpy<2.4' coremltools==9.0 safetensors sentencepiece
    env/bin/python make.py <folder with the two files> <new folder>

The new folder gets the files for the server, and the script prints the lines
for `FILES`. After a change, `VERSION` in `describer.rs` needs a new number.
"""

import hashlib
import math
import shutil
import sys
import tempfile
from pathlib import Path

import coremltools as ct
import coremltools.optimize.coreml as cto
import numpy as np
import sentencepiece
import torch
import torch.nn as nn
import torch.nn.functional as F
from safetensors.torch import load_file

WIDTH = 768
LAYERS = 12
HEADS = 12
SIDE = 448
WORDS = 64
LIST = 32000


class Attention(nn.Module):
    def __init__(self):
        super().__init__()
        self.qkv = nn.Linear(WIDTH, 3 * WIDTH)
        self.proj = nn.Linear(WIDTH, WIDTH)

    def forward(self, x, mask=None):
        batch, count, _ = x.shape
        size = WIDTH // HEADS
        parts = self.qkv(x).reshape(batch, count, 3, HEADS, size)
        q, k, v = parts.permute(2, 0, 3, 1, 4).unbind(0)
        weights = (q @ k.transpose(-2, -1)) * size**-0.5
        if mask is not None:
            weights = weights + mask
        x = (weights.softmax(-1) @ v).transpose(1, 2)
        return self.proj(x.reshape(batch, count, WIDTH))


class Block(nn.Module):
    def __init__(self, eps, act, scale):
        super().__init__()
        self.n1 = nn.LayerNorm(WIDTH, eps=eps)
        self.attn = Attention()
        self.n2 = nn.LayerNorm(WIDTH, eps=eps)
        self.f1 = nn.Linear(WIDTH, 4 * WIDTH)
        self.f2 = nn.Linear(4 * WIDTH, WIDTH)
        self.act = act
        self.g1 = nn.Parameter(torch.ones(WIDTH)) if scale else None
        self.g2 = nn.Parameter(torch.ones(WIDTH)) if scale else None

    def forward(self, x, mask=None):
        a = self.attn(self.n1(x), mask)
        x = x + (a * self.g1 if self.g1 is not None else a)
        m = self.f2(self.act(self.f1(self.n2(x))))
        return x + (m * self.g2 if self.g2 is not None else m)


class Image(nn.Module):
    """The pixels from 0 to 1, as (1, 3, 448, 448), to 768 numbers."""

    def __init__(self, weights):
        super().__init__()
        old = "vision_encoder."
        self.patch = nn.Conv2d(3, WIDTH, 14, 14)
        self.blocks = nn.ModuleList(Block(1e-6, nn.GELU(), True) for _ in range(LAYERS))
        self.norm = nn.LayerNorm(WIDTH, eps=1e-6)
        pos = weights[old + "pos_embed"]
        first = weights[old + "cls_token"] + pos[:, :1]
        first = torch.cat([first, weights[old + "register_tokens"]], 1)
        names = {}
        for end in ("weight", "bias"):
            names[f"patch.{end}"] = f"patch_embed.proj.{end}"
            names[f"norm.{end}"] = f"norm.{end}"
            for i in range(LAYERS):
                for new, name in (
                    ("n1", "norm1"),
                    ("n2", "norm2"),
                    ("attn.qkv", "attn.qkv"),
                    ("attn.proj", "attn.proj"),
                    ("f1", "mlp.fc1"),
                    ("f2", "mlp.fc2"),
                ):
                    names[f"blocks.{i}.{new}.{end}"] = f"blocks.{i}.{name}.{end}"
        for i in range(LAYERS):
            names[f"blocks.{i}.g1"] = f"blocks.{i}.ls1.gamma"
            names[f"blocks.{i}.g2"] = f"blocks.{i}.ls2.gamma"
        self.load_state_dict({new: weights[old + name] for new, name in names.items()})
        self.first = nn.Parameter(first)
        self.pos = nn.Parameter(pos[:, 1:])

    def forward(self, image):
        x = self.patch(image).flatten(2).transpose(1, 2) + self.pos
        x = torch.cat([self.first, x], 1)
        for block in self.blocks:
            x = block(x)
        return F.normalize(self.norm(x)[:, 0], dim=-1)


class Text(nn.Module):
    """The numbers of 64 pieces of a text, with 0 at the end, to 768 numbers."""

    def __init__(self, weights):
        super().__init__()
        old = "text_encoder."
        self.token = nn.Embedding(LIST, WIDTH)
        self.blocks = nn.ModuleList(Block(1e-5, nn.ReLU(), False) for _ in range(LAYERS))
        self.norm = nn.LayerNorm(WIDTH)
        half = WIDTH // 2
        speed = torch.exp(torch.arange(half).float() * -(math.log(10000.0) / (half - 1)))
        angle = torch.arange(WORDS).float()[:, None] * speed[None]
        names = {"token.weight": "token_embedding.weight"}
        for end in ("weight", "bias"):
            names[f"norm.{end}"] = f"ln_final.{end}"
            for i in range(LAYERS):
                block = f"transformer.resblocks.{i}"
                names[f"blocks.{i}.attn.qkv.{end}"] = f"{block}.attn.in_proj_{end}"
                for new, name in (
                    ("n1", "ln_1"),
                    ("n2", "ln_2"),
                    ("attn.proj", "attn.out_proj"),
                    ("f1", "mlp.c_fc"),
                    ("f2", "mlp.c_proj"),
                ):
                    names[f"blocks.{i}.{new}.{end}"] = f"{block}.{name}.{end}"
        self.load_state_dict({new: weights[old + name] for new, name in names.items()})
        self.register_buffer("pos", torch.cat([angle.sin(), angle.cos()], 1)[None])

    def forward(self, words):
        there = (words != 0).float()
        x = self.token(words) * WIDTH**0.5 + self.pos
        mask = (1 - there)[:, None, None, :] * -1e4
        for block in self.blocks:
            x = block(x, mask)
        x = self.norm(x) * there[..., None]
        return F.normalize(x.sum(1), dim=-1)


def convert(network, example, kind, name, to):
    """Writes the files of one network to `to`, without a folder."""
    with torch.no_grad():
        traced = torch.jit.trace(network.eval(), example)
    package = ct.convert(
        traced,
        inputs=[ct.TensorType(name="input", shape=example.shape, dtype=kind)],
        outputs=[ct.TensorType(name="output", dtype=np.float32)],
        minimum_deployment_target=ct.target.macOS13,
        compute_precision=ct.precision.FLOAT16,
        compute_units=ct.ComputeUnit.CPU_ONLY,
    )
    small = cto.OpLinearQuantizerConfig(
        mode="linear_symmetric",
        dtype="int8",
        granularity="per_channel",
        weight_threshold=2048,
    )
    package = cto.linear_quantize_weights(package, cto.OptimizationConfig(global_config=small))
    # The license asks for a note about the change.
    package.short_description = f"The {name} part of TIPSv2-B/14, with 8 bits"
    package.author = "Google. Changed for Ashlar"
    package.license = "Apache License 2.0"
    with tempfile.TemporaryDirectory() as folder:
        saved, ready = f"{folder}/{name}.mlpackage", Path(folder) / f"{name}.mlmodelc"
        package.save(saved)
        ct.models.utils.compile_model(saved, str(ready))
        # Core ML does not need the other files.
        for file in ("coremldata.bin", "model.mil", "weights/weight.bin"):
            shutil.copyfile(ready / file, to / f"{name}.mlmodelc-{file.replace('/', '-')}")


def words(model, to):
    """One piece in each line. The first ones are signs and single bytes."""
    pieces = sentencepiece.SentencePieceProcessor(model_file=str(model))
    assert pieces.get_piece_size() == LIST
    lines = [
        "" if pieces.is_control(i) or pieces.is_unknown(i) or pieces.is_byte(i) else pieces.id_to_piece(i)
        for i in range(LIST)
    ]
    assert not any("\n" in line for line in lines)
    to.write_text("\n".join(lines) + "\n", encoding="utf-8")


def main():
    source, to = Path(sys.argv[1]), Path(sys.argv[2])
    to.mkdir(parents=True)
    torch.manual_seed(0)
    weights = load_file(source / "model.safetensors")
    words(source / "tokenizer.model", to / "words.txt")
    text = torch.randint(1, LIST, (1, WORDS)).int()
    convert(Text(weights), text, np.int32, "text", to)
    convert(Image(weights), torch.rand(1, 3, SIDE, SIDE), np.float32, "image", to)
    for file in sorted(to.iterdir()):
        data = file.read_bytes()
        print(f"{file.name}: {len(data):_} bytes, {hashlib.sha256(data).hexdigest()}")


main()

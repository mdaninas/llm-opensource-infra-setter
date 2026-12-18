"""Single-request, offline Transformers worker behind the VM's IAP proxy."""
import base64
import io
import json
import sys
from http.server import BaseHTTPRequestHandler, HTTPServer

import torch
from PIL import Image
from transformers import (AutoImageProcessor, AutoModel, AutoModelForImageClassification,
                          AutoModelForSeq2SeqLM, AutoModelForSequenceClassification, AutoTokenizer)

name, task = sys.argv[1:]
loader = {"seq2seq": AutoModelForSeq2SeqLM, "classification": AutoModelForSequenceClassification,
          "image-classification": AutoModelForImageClassification, "embedding": AutoModel}[task]
options = dict(local_files_only=True, trust_remote_code=False)
processor = (AutoImageProcessor if task == "image-classification" else AutoTokenizer).from_pretrained(
    "/weights", **options)
model = loader.from_pretrained("/weights", use_safetensors=True, dtype="auto", **options).to("cuda").eval()


@torch.inference_mode()
def predict(request):
    message = next(m for m in reversed(request["messages"]) if m["role"] == "user")
    parts = message["content"]
    if isinstance(parts, str):
        parts = [{"type": "text", "text": parts}]
    if task == "image-classification":
        images = [p["image_url"]["url"] for p in parts if p["type"] == "image_url"]
        if len(images) != 1 or not images[0].startswith("data:image/"):
            raise ValueError("Lampirkan tepat satu gambar.")
        raw = base64.b64decode(images[0].split(",", 1)[1], validate=True)
        with Image.open(io.BytesIO(raw), formats=["JPEG", "PNG", "GIF", "WEBP"]) as image:
            if image.width * image.height > 25000000:
                raise ValueError("Resolusi gambar terlalu besar.")
            inputs = processor(images=image.convert("RGB"), return_tensors="pt").to("cuda", model.dtype)
    else:
        text = " ".join(p["text"] for p in parts if p["type"] == "text").strip()
        if not text:
            raise ValueError("Masukkan teks.")
        limit = min(512, processor.model_max_length, getattr(model.config, "max_position_embeddings", 512))
        inputs = processor(text, return_tensors="pt", truncation=True, max_length=limit).to("cuda")
    if task == "seq2seq":
        length = max(1, min(int(request.get("max_tokens") or 256), 512))
        tokens = model.generate(**inputs, max_new_tokens=length)
        return processor.decode(tokens[0], skip_special_tokens=True)
    output = model(**inputs)
    if task == "embedding":
        hidden = output.last_hidden_state.float()
        mask = inputs["attention_mask"].unsqueeze(-1)
        pooled = (hidden * mask).sum(1) / mask.sum(1).clamp_min(1)
        return json.dumps(torch.nn.functional.normalize(pooled)[0].tolist())
    logits = output.logits[0].float()
    if logits.numel() == 1:
        return str(logits.item())
    scores = logits.sigmoid() if model.config.problem_type == "multi_label_classification" else logits.softmax(0)
    values, indices = scores.topk(min(5, len(scores)))
    return "\n".join(f"{model.config.id2label.get(i, i)} · {v:.2%}"
                     for v, i in zip(values.tolist(), indices.tolist()))


class Handler(BaseHTTPRequestHandler):
    def reply(self, data, status=200):
        body = json.dumps(data).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        if self.path == "/health":
            return self.reply({"status": "ok"})
        if self.path == "/v1/models":
            return self.reply({"data": [{"id": name}]})
        self.send_error(404)

    def do_POST(self):
        if self.path != "/v1/chat/completions":
            return self.send_error(404)
        try:
            length = int(self.headers.get("Content-Length", 0))
            if not 0 < length <= 32 * 1024**2:
                return self.send_error(413)
            request = json.loads(self.rfile.read(length))
            if request["model"] != name:
                return self.send_error(400)
            content = predict(request)
        except Exception:
            return self.reply({"error": {"message": "Input tidak dapat diproses oleh model ini."}}, 400)
        self.reply({"choices": [{"message": {"role": "assistant", "content": content}, "finish_reason": "stop"}]})


HTTPServer(("127.0.0.1", 11434), Handler).serve_forever()

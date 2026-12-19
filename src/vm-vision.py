"""Verify the local llama.cpp projector and the chat image path before publishing the VM."""
import json
import sys
from urllib.request import ProxyHandler, build_opener

# A synthetic 128x128 red PNG. No user content is sent during startup.
PNG = (
    "iVBORw0KGgoAAAANSUhEUgAAAIAAAACACAYAAADDPmHLAAAAAXNSR0IArs4c6QAAAARnQU1BAACxjwv8YQUAAAAJcEhZcw"
    "AADsMAAA7DAcdvqGQAAAFLSURBVHhe7dKhAQAwEISw23/pr+8KQcSg2W0X1/4QSwPgGgDXALgGwDUArgFwDYBrAFwD4BoA"
    "1wC4BsA1AK4BcA2AawBcA+AaANcAuAbANQCuAXANgGsAXAPgGgDXALgGwDUArgFwDYBrAFwD4BoA1wC4BsA1AK4BcA2Aaw"
    "BcA+AaANcAuAbANQCuAXANgGsAXAPgGgDXALgGwDUArgFwDYBrAFwD4BoA1wC4BsA1AK4BcA2AawBcA+AaANcAuAbANQCu"
    "AXANgGsAXAPgGgDXALgGwDUArgFwDYBrAFwD4BoA1wC4BsA1AK4BcA2AawBcA+AaANcAuAbANQCuAXANgGsAXAPgGgDXAL"
    "gGwDUArgFwDYBrAFwD4BoA1wC4BsA1AK4BcA2AawBcA+AaANcAuAbANQCuAXANgGsAXAPgGgDXALgGwDUArgFwD1bRh3L8"
    "NV8mAAAAAElFTkSuQmCC"
)


def check(model, base="http://127.0.0.1:11434"):
    client = build_opener(ProxyHandler({}))
    client.addheaders = [("Content-Type", "application/json")]
    with client.open(base + "/props", timeout=10) as res:
        if json.load(res).get("modalities", {}).get("vision") is not True:
            raise RuntimeError("Image encoder unavailable")
    body = {"model": model, "max_tokens": 1, "stream": False, "messages": [
        {"role": "user", "content": [
            {"type": "text", "text": "What color is this image?"},
            {"type": "image_url", "image_url": {"url": "data:image/png;base64," + PNG}},
        ]},
    ]}
    with client.open(base + "/v1/chat/completions", json.dumps(body).encode(), timeout=300) as res:
        if not json.load(res).get("choices"):
            raise RuntimeError("Image inference failed")


if __name__ == "__main__":
    check(sys.argv[1])

"""Inline media previews never add a file or a knowledge document to the vault."""
import base64
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase29_api_smoke import call


def b64(data):
    return base64.b64encode(data).decode()


def preview(base, name, mime, data, mode, **options):
    return call(base, "/api/nodes/media/test", method="POST", payload={
        "filename": name, "mime_type": mime, "content_base64": b64(data),
        "mode": mode, **options,
    })


def main():
    with TemporaryDirectory() as directory:
        root = Path(directory)
        with launch(test_binary(), root / "p93.sqlite") as base:
            text = preview(base, "note.txt", "text/plain", b"unique inline preview marker",
                           "ingest_knowledge", auto_ingest=True, knowledge_collection="preview")
            assert text["ok"], text
            output = text["output"]
            assert output["preview_only"] and output["planned"], output
            assert output["file_id"] is None and output["ingested_doc_id"] is None, output
            assert "unique inline preview marker" in output["text"], output
            hits = call(base, "/api/knowledge/search", method="POST",
                        payload={"query": "unique inline preview marker", "top_k": 5})
            assert hits["count"] == 0, hits
            csv = preview(base, "rows.csv", "text/csv", b"name,age\nAda,36\nLinus,54\n", "parse_table")
            assert csv["ok"] and csv["output"]["records"][0]["name"] == "Ada", csv
            png = b"\x89PNG\r\n\x1a\n" + bytes([0, 0, 0, 13]) + b"IHDR"
            png += (2).to_bytes(4, "big") + (3).to_bytes(4, "big") + bytes([8, 2, 0, 0, 0])
            image = preview(base, "preview.png", "image/png", png, "vision_payload")
            assert image["ok"], image
            output = image["output"]
            assert output["file_id"] is None and "attachments" not in output, output
            block = output["vision_block"]
            assert block["type"] == "image_preview" and block["width"] == 2 and block["height"] == 3, block
            assert "image_url" not in block and "file_id" not in block, block
            invalid = preview(base, "wrong.png", "image/png", b"not an image", "vision_payload")
            assert not invalid["ok"] and "image" in invalid["error"], invalid
            assert call(base, "/api/files") == []
            assert not any(p.is_file() for p in (root / "workspace-files").rglob("*"))

            # Explicit upload is still the way to obtain a reusable file id.
            uploaded = call(base, "/api/files/upload", method="POST", status=200,
                            payload={"filename": "saved.txt", "mime_type": "text/plain",
                                     "content_base64": b64(b"saved content")})["file"]
            saved = call(base, "/api/nodes/media/test", method="POST",
                         payload={"file_id": uploaded["id"], "mode": "extract_text"})
            assert saved["ok"] and saved["output"]["file_id"] == uploaded["id"], saved
            assert len(call(base, "/api/files")) == 1
    print("phase 93 inline media preview smoke passed")


if __name__ == "__main__":
    main()

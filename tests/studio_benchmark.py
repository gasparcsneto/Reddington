"""Measure load and layout for persisted workflows in an installed Chromium."""
import json
import os
from pathlib import Path
from statistics import median
from tempfile import TemporaryDirectory
from time import perf_counter

from playwright.sync_api import expect, sync_playwright

from process_smoke import api
from runtime_benchmark import workflow
from server_harness import launch, test_binary


def main():
    results = []
    with TemporaryDirectory(prefix="reddington-studio-bench-") as tmp, sync_playwright() as playwright:
        browser = playwright.chromium.launch(
            executable_path=os.environ.get("REDDINGTON_TEST_CHROMIUM", "/usr/bin/chromium"),
            args=["--no-sandbox"],
        )
        version = browser.version
        for count in (20, 100):
            graph = workflow(count)
            for index, node in enumerate(graph["nodes"]):
                node["position"] = {"x": 20 + (index % 6) * 205, "y": 20 + (index // 6) * 42}
            with launch(test_binary(), Path(tmp) / f"graph-{count}.sqlite") as base:
                api(base, "/api/workflows", {"workflow": graph})
                for width, height in ((1440, 900), (390, 844)):
                    page = browser.new_page(viewport={"width": width, "height": height})
                    samples = []
                    for _ in range(5):
                        start = perf_counter()
                        page.goto(base, wait_until="domcontentloaded")
                        expect(page.locator("#nodes > button")).to_have_count(count)
                        expect(page.locator("#wires > path")).to_have_count(count - 1)
                        page.evaluate("new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done)))")
                        samples.append(round((perf_counter() - start) * 1000, 2))
                    page.close()
                    results.append({"nodes": count, "viewport": [width, height], "samples_ms": samples,
                                    "median_ms": median(samples)})
        browser.close()
    print(json.dumps({"chromium": version, "metric": "navigation through two frames after graph layout",
                      "server_binary": test_binary().parent.name, "results": results}, indent=2))


if __name__ == "__main__":
    main()

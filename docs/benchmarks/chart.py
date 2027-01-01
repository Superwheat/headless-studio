"""Render benchmark PNGs from numbers.json into .github/assets/benchmarks/.

Usage:
    python docs/benchmarks/chart.py [NUMBERS_JSON] [OUT_DIR]
"""
import html
import json
import subprocess
import sys
from pathlib import Path

if sys.platform == "win32":
    _orig_popen = subprocess.Popen

    class _HiddenPopen(_orig_popen):
        def __init__(self, *args, **kwargs):
            kwargs["creationflags"] = kwargs.get("creationflags", 0) | subprocess.CREATE_NO_WINDOW
            super().__init__(*args, **kwargs)

    subprocess.Popen = _HiddenPopen

from playwright.sync_api import sync_playwright  # noqa: E402

ROOT = Path(__file__).resolve().parent
DATA_PATH = Path(sys.argv[1]).resolve() if len(sys.argv) > 1 else ROOT / "numbers.json"
OUT_DIR = Path(sys.argv[2]).resolve() if len(sys.argv) > 2 else ROOT.parents[1] / ".github/assets/benchmarks"
STYLE = (ROOT / "chart.css").read_text(encoding="utf-8")


def upper(value: float | list[float]) -> float:
    return value[-1] if isinstance(value, list) else value


def bar_html(value: float | list[float] | None, scale: float, name: str, unit: str) -> str:
    if value is None:
        return '<div class="bar-row"><div class="trk missing"></div><div class="val missing">Not recorded</div></div>'
    pct = upper(value) / scale * 100
    text = f"{value[0]:,} to {value[1]:,}" if isinstance(value, list) else f"{value:,}"
    return (
        f'<div class="bar-row">'
        f'<div class="trk"><div class="fill {name}" style="width:{pct:.2f}%"></div></div>'
        f'<div class="val {name}">{text} {unit}</div>'
        f'</div>'
    )


def build_page(title: str, data: dict, key: str, val_col: str, unit: str) -> str:
    series = data["series"]
    scale = max(
        upper(row[name])
        for place in data["places"]
        for row in place[key]
        for name in series
        if row[name] is not None
    )
    legend = "".join(
        f'<span class="lg-item"><span class="swatch {name}"></span>{html.escape(label)}</span>'
        for name, label in series.items()
    )
    panels = []
    for place in data["places"]:
        metrics = []
        for row in place[key]:
            bars = "".join(bar_html(row[name], scale, name, unit) for name in series)
            metrics.append(
                f'<div class="metric">'
                f'<div class="metric-name">{html.escape(row["label"])}</div>'
                f'<div class="bars">{bars}</div>'
                f'</div>'
            )
        panels.append(
            f'<div class="panel">'
            f'<div class="panel-title">{html.escape(place["label"])}</div>'
            f'{"".join(metrics)}'
            f'</div>'
        )

    return f"""<!doctype html>
<html>
<head><meta charset="utf-8"><style>{STYLE}</style></head>
<body>
<div class="card" id="chart" style="--val-col:{val_col}">
  <div class="hdr">
    <div class="title">{html.escape(title)}</div>
    <div class="legend">{legend}</div>
  </div>
  <div class="panels">{"".join(panels)}</div>
</div>
</body>
</html>
"""


def main() -> None:
    data = json.loads(DATA_PATH.read_text(encoding="utf-8"))
    OUT_DIR.mkdir(parents=True, exist_ok=True)
    pages = {
        "memory": build_page("Memory", data, "memory_mib", "138px", "MiB"),
        "speed-and-cpu": build_page("Speed & idle CPU", data, "time_s", "106px", "s"),
    }

    with sync_playwright() as p:
        try:
            browser = p.chromium.launch(channel="chrome", headless=True)
        except Exception:
            browser = p.chromium.launch(headless=True)
        try:
            page = browser.new_page(viewport={"width": 1060, "height": 1100}, device_scale_factor=2)
            for name, markup in pages.items():
                page.set_content(markup)
                page.locator("#chart").screenshot(path=str(OUT_DIR / f"{name}.png"), omit_background=True)
        finally:
            browser.close()


if __name__ == "__main__":
    main()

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


def fmt_mib(v: float) -> str:
    return f"{round(v):,} MiB"


def fmt_sec(v: float, decimals: int) -> str:
    return f"{v:.{decimals}f} s"


def fmt_ratio(r: float) -> str:
    return f"{int(r)}&times;" if r >= 20 else f"{r:.1f}&times;"


def badge_html(ours: float | None, roblox: float | None) -> str:
    if ours is None or roblox is None or ours <= 0 or roblox <= 0:
        return ""
    if roblox / ours >= 1.1:
        return f'<span class="badge ours">{fmt_ratio(roblox / ours)}</span>'
    if ours / roblox >= 1.1:
        return f'<span class="badge roblox">{fmt_ratio(ours / roblox)}</span>'
    return ""


def bar_html(val: float | None, scale: float, cls: str, text: str) -> str:
    if val is None:
        return '<div class="bar-row"><div class="trk missing"></div><div class="val missing">&mdash;</div></div>'
    pct = max(val / scale * 100.0, 1.8)
    return (
        f'<div class="bar-row">'
        f'<div class="trk"><div class="fill {cls}" style="width:{pct:.2f}%"></div></div>'
        f'<div class="val {cls}">{html.escape(text)}</div>'
        f'</div>'
    )


def build_page(title: str, series: dict, places: list[dict], key: str, val_col: str, formatter) -> str:
    all_vals = [
        v
        for p in places
        for row in p[key]
        for v in (row["ours"], row["roblox"])
        if v is not None
    ]
    scale = max(all_vals) * 1.04

    panels = []
    for place in places:
        metrics = []
        for row in place[key]:
            ours_txt = formatter(row["ours"], row) if row["ours"] is not None else ""
            roblox_txt = formatter(row["roblox"], row) if row["roblox"] is not None else ""
            metrics.append(
                f'<div class="metric">'
                f'<div class="metric-head">'
                f'<span class="metric-name">{html.escape(row["label"])}</span>'
                f'{badge_html(row["ours"], row["roblox"])}'
                f'</div>'
                f'<div class="bars">'
                f'{bar_html(row["ours"], scale, "ours", ours_txt)}'
                f'{bar_html(row["roblox"], scale, "roblox", roblox_txt)}'
                f'</div>'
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
    <div class="legend">
      <span class="lg-item"><span class="swatch sw-ours"></span>{html.escape(series["ours"])}</span>
      <span class="lg-item"><span class="swatch sw-roblox"></span>{html.escape(series["roblox"])}</span>
    </div>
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
        "memory": build_page(
            "Memory",
            data["series"],
            data["places"],
            "memory_mib",
            "88px",
            lambda v, _row: fmt_mib(v),
        ),
        "speed-and-cpu": build_page(
            "Speed & idle CPU",
            data["series"],
            data["places"],
            "time_s",
            "62px",
            lambda v, row: fmt_sec(v, row.get("decimals", 2)),
        ),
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

"""Browser smoke test for the web UI.

Starts the real daemon with virtual devices on a free port, opens the UI in headless Chrome and
drives it the way a person would: selecting, dragging, nudging and resizing devices, switching
effects, moving faders, typing colours, adding and removing connections. Every step is checked
against the daemon's own state over the API, not against what the page shows.

    pip install playwright            # and a Chrome or Chromium; see CHROME below
    cargo build -p lumen-daemon       # or --release
    (cd web && npm run build)         # the daemon serves web/dist
    python3 web/e2e/ui_smoke.py

Environment:
    OPENLUMEN_BIN   the daemon binary (default: target/release/openlumen, else target/debug/openlumen)
    CHROME          path to Chrome/Chromium (default: google-chrome, chromium or chrome on PATH,
                    else the browser Playwright installed itself)
    SHOTS           a folder to save screenshots to (default: none)

Exit status is 1 if any check fails. The daemon is always stopped at the end.
"""

import json
import os
import pathlib
import shutil
import socket
import subprocess
import sys
import time
import urllib.request

from playwright.sync_api import sync_playwright

ROOT = pathlib.Path(__file__).resolve().parents[2]
SHOTS = os.environ.get("SHOTS")
BASE = ""
fails = []


def find_daemon():
    explicit = os.environ.get("OPENLUMEN_BIN")
    candidates = [pathlib.Path(explicit)] if explicit else [ROOT / "target/release/openlumen", ROOT / "target/debug/openlumen"]
    for c in candidates:
        if c.is_file():
            return c
    sys.exit("no daemon binary found: run `cargo build -p lumen-daemon` or set OPENLUMEN_BIN")


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def api_state():
    with urllib.request.urlopen(BASE + "/api/state") as r:
        return json.load(r)


def check(name, cond, detail=""):
    print(("PASS " if cond else "FAIL ") + name + (f"  [{detail}]" if detail and not cond else ""))
    if not cond:
        fails.append(name)


def shot(page, name):
    if SHOTS:
        pathlib.Path(SHOTS).mkdir(parents=True, exist_ok=True)
        page.screenshot(path=str(pathlib.Path(SHOTS) / f"{name}.png"))


def device(st, id_):
    return next(d for d in st["devices"] if d["id"] == id_)


def wait_until(fn, timeout=3.0, step=0.05):
    end = time.time() + timeout
    while time.time() < end:
        v = fn()
        if v:
            return v
        time.sleep(step)
    return fn()


def launch_options():
    path = os.environ.get("CHROME") or next(filter(None, (shutil.which(n) for n in ("google-chrome", "chromium", "chrome"))), None)
    opts = {"args": ["--no-sandbox", "--disable-gpu"]}
    if path:
        opts["executable_path"] = path
    return opts


def run(pw):
    b = pw.chromium.launch(**launch_options())
    page = b.new_page(viewport={"width": 1440, "height": 900})
    logs = []
    page.on("console", lambda m: logs.append(f"[{m.type}] {m.text}") if m.type in ("error", "warning") else None)
    page.on("pageerror", lambda e: logs.append(f"[pageerror] {e}"))
    page.goto(BASE)
    page.wait_for_selector("canvas")
    page.wait_for_timeout(1500)

    canvas = page.locator("canvas").first
    box = canvas.bounding_box()
    ML, MT, MR = 38, 26, 12  # the plot's rulers (MARGINS in plotRender.ts)
    view_w = box["width"] - ML - MR
    ppu = view_w / 320.0

    def to_page(ux, uy):
        return (box["x"] + ML + ux * ppu, box["y"] + MT + uy * ppu)

    # 1. select from the list
    page.get_by_role("button", name="Virtual Keyboard").first.click()
    check("list selection shows the device panel", page.get_by_role("heading", name="Virtual Keyboard").count() >= 1)
    check("list row is pressed", page.get_by_role("button", name="Virtual Keyboard").first.get_attribute("aria-pressed") == "true")
    shot(page, "selected")

    # 2. drag the keyboard by its body
    st = api_state(); kb = device(st, "sim:virtual-keyboard")["placement"]
    sx, sy = to_page(kb["x"] + 20, kb["y"] + 10)
    page.mouse.move(sx, sy); page.mouse.down()
    steps = 12
    for i in range(1, steps + 1):
        page.mouse.move(sx - 100 * ppu * i / steps, sy + 60 * ppu * i / steps)
        page.wait_for_timeout(15)
    shot(page, "dragging")
    page.mouse.up()
    page.wait_for_timeout(400)
    kb2 = device(api_state(), "sim:virtual-keyboard")["placement"]
    check("drag moves the device by the pointer delta", abs(kb2["x"] - (kb["x"] - 100)) <= 2 and abs(kb2["y"] - (kb["y"] + 60)) <= 2, f"{kb} -> {kb2}")
    check("scale unchanged by a move", kb2["scale"] == kb["scale"])
    check("X field follows", page.get_by_label("X", exact=True).input_value() == str(int(round(kb2["x"]))), page.get_by_label("X", exact=True).input_value())

    # 3. keyboard nudges (canvas focused after the drag)
    canvas.focus()
    for _ in range(3):
        page.keyboard.press("ArrowRight")
    page.keyboard.press("Shift+ArrowDown")
    page.wait_for_timeout(400)
    kb3 = device(api_state(), "sim:virtual-keyboard")["placement"]
    check("arrow keys nudge x by 1 and Shift+arrow y by 10", kb3["x"] == kb2["x"] + 3 and kb3["y"] == kb2["y"] + 10, f"{kb2} -> {kb3}")

    # 4. resize via the corner handle
    w_units = 18 * kb3["scale"]; h_units = 6 * kb3["scale"]
    hx, hy = to_page(kb3["x"] + w_units, kb3["y"] + h_units)
    page.mouse.move(hx, hy); page.mouse.down()
    for i in range(1, 9):
        page.mouse.move(hx + 4 * i, hy + 1 * i); page.wait_for_timeout(15)
    page.mouse.up(); page.wait_for_timeout(400)
    kb4 = device(api_state(), "sim:virtual-keyboard")["placement"]
    check("corner handle scales and keeps the top-left", kb4["scale"] > kb3["scale"] + 0.3 and kb4["x"] == kb3["x"] and kb4["y"] == kb3["y"], f"{kb3} -> {kb4}")

    # 5. click empty canvas deselects
    ex, ey = to_page(10, 190)
    page.mouse.click(ex, ey); page.wait_for_timeout(200)
    check("clicking empty plot deselects", page.get_by_text("Select a device on the plot").count() == 1)

    # 6. effects
    page.get_by_text("Plasma", exact=True).click()
    wait_until(lambda: api_state()["effect"]["id"] == "plasma")
    check("choosing an effect switches it", api_state()["effect"]["id"] == "plasma")
    # The page learns about the new effect over the WebSocket a moment after the API answers.
    page.get_by_label("Hue A", exact=True).wait_for(timeout=3000)
    check("hue controls render", page.get_by_label("Hue A", exact=True).count() == 1 and page.get_by_label("Hue B", exact=True).count() == 1)
    speed = page.get_by_label("Speed")
    speed.focus(); 
    before = api_state()["effect"]["values"]["speed"]
    for _ in range(5):
        page.keyboard.press("ArrowRight")
    page.wait_for_timeout(500)
    after = api_state()["effect"]["values"]["speed"]
    check("fader changes an effect parameter", after > before + 0.3, f"{before} -> {after}")
    shot(page, "plasma")

    page.get_by_text("Solid Color", exact=True).click()
    wait_until(lambda: api_state()["effect"]["id"] == "solid")
    hexbox = page.get_by_label("Color, hex value")
    hexbox.fill("#22cc88"); page.wait_for_timeout(500)
    check("hex field sets a colour", api_state()["effect"]["values"]["color"] == "#22cc88", str(api_state()["effect"]["values"]))
    hexbox.fill("#22cc8"); page.wait_for_timeout(300)
    check("an invalid hex is flagged and not sent", hexbox.get_attribute("aria-invalid") == "true" and api_state()["effect"]["values"]["color"] == "#22cc88")
    shot(page, "solid")

    # 7. brightness
    br = page.get_by_label("Brightness").first
    br.focus()
    for _ in range(10):
        page.keyboard.press("ArrowLeft")
    page.wait_for_timeout(500)
    check("master brightness fader", abs(api_state()["brightness"] - 0.9) < 0.02, str(api_state()["brightness"]))

    # 8. device switch in the list
    sw = page.get_by_role("switch", name="Virtual Mouse on")
    sw.click(); page.wait_for_timeout(500)
    check("switch turns a device off", device(api_state(), "sim:virtual-mouse")["enabled"] is False)
    shot(page, "mouse-off")
    sw.click(); page.wait_for_timeout(300)
    check("and on again", device(api_state(), "sim:virtual-mouse")["enabled"] is True)

    # 9. settings popover
    page.get_by_role("button", name="Engine settings").click()
    page.wait_for_timeout(200)
    shot(page, "settings")
    page.get_by_label("Effect frame rate").select_option("30")
    page.wait_for_timeout(400)
    check("engine fps select", api_state()["fps"] == 30)
    page.get_by_label("Effect frame rate").select_option("60"); page.wait_for_timeout(300)
    page.keyboard.press("Escape")

    # 10. connection dialog
    page.get_by_role("button", name="Add connection").click()
    page.wait_for_timeout(200)
    shot(page, "dialog")
    page.get_by_text("Virtual devices", exact=True).last.click()
    page.get_by_role("button", name="Add connection").last.click()
    wait_until(lambda: len(api_state()["backends"]) == 3 and len(api_state()["devices"]) == 10)
    check("adding virtual devices creates a connection", len(api_state()["backends"]) == 3 and len(api_state()["devices"]) == 10, str([b["id"] for b in api_state()["backends"]]) + str(len(api_state()["devices"])))
    # duplicate id error is shown in the dialog
    page.get_by_role("button", name="Add connection").first.click()
    page.get_by_text("Virtual devices", exact=True).last.click()
    page.get_by_label("Name (optional)").fill("sim")
    page.get_by_role("button", name="Add connection").last.click()
    page.wait_for_timeout(400)
    check("daemon error is shown in the dialog", page.get_by_role("alert").count() == 1, page.get_by_role("alert").all_inner_texts().__str__())
    shot(page, "dialog-error")
    page.get_by_role("button", name="Cancel").click()
    # remove with confirmation
    rm = page.get_by_role("button", name="Remove connection sim-2")
    rm.click(); check("first click asks to confirm", "Confirm" in rm.inner_text())
    rm.click(); wait_until(lambda: len(api_state()["backends"]) == 2 and len(api_state()["devices"]) == 5)
    check("confirmed removal drops the connection", len(api_state()["backends"]) == 2 and len(api_state()["devices"]) == 5)


    page.wait_for_timeout(300)
    # The only console error expected is the 409 the daemon answers to the duplicate connection name above.
    unexpected = [m for m in logs if "409" not in m]
    check("no unexpected console errors", not unexpected, str(unexpected[:5]))
    b.close()


def main():
    global BASE
    port = free_port()
    BASE = f"http://127.0.0.1:{port}"
    daemon = subprocess.Popen(
        [str(find_daemon()), "--sim", "--no-save", "--listen", f"127.0.0.1:{port}"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL
    )
    try:
        if not wait_until(lambda: _alive(), timeout=10):
            sys.exit("the daemon did not start")
        with sync_playwright() as pw:
            run(pw)
    finally:
        daemon.terminate()
        try:
            daemon.wait(timeout=5)
        except subprocess.TimeoutExpired:
            daemon.kill()
    print("FAILED:", fails if fails else "none")
    sys.exit(1 if fails else 0)


def _alive():
    try:
        return len(api_state()["devices"]) == 5
    except OSError:
        return False


if __name__ == "__main__":
    main()

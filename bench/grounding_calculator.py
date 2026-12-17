"""Grounding accuracy of local vision models on the Calculator window.

Ground truth: the key rectangles Windows UI Automation reports. The picture is
the Calculator window's own content (PrintWindow), nothing else on screen.

usage: ground_bench.py OUT_DIR MODEL [MODEL ...]
"""
import base64
import ctypes
import io
import json
import re
import subprocess
import sys
import time
import urllib.request
from ctypes import wintypes

ctypes.windll.shcore.SetProcessDpiAwareness(2)
import uiautomation as auto  # noqa: E402
from PIL import Image  # noqa: E402

user32, gdi32 = ctypes.windll.user32, ctypes.windll.gdi32
out_dir = sys.argv[1]

KEYS = {f"num{i}Button": f"the digit {i} key" for i in range(10)}
KEYS.update({
    "plusButton": "the plus (+) key", "minusButton": "the minus (-) key",
    "multiplyButton": "the multiply (x) key", "divideButton": "the divide key",
    "equalButton": "the equals (=) key", "clearButton": "the C (clear) key",
    "backSpaceButton": "the backspace key", "decimalSeparatorButton": "the decimal point key",
    "percentButton": "the percent (%) key", "squareRootButton": "the square root key",
})


def find_calc():
    for w in auto.GetRootControl().GetChildren():
        if w.ClassName == "ApplicationFrameWindow" and any(
            c.ClassName == "Windows.UI.Core.CoreWindow" and "alc" in (c.Name or "") or "算" in (c.Name or "")
            for c in w.GetChildren()
        ):
            return w
    return None


win = find_calc()
if win is None:
    subprocess.Popen(["calc.exe"])
    for _ in range(20):
        time.sleep(0.5)
        win = find_calc()
        if win:
            break
if win is None:
    sys.exit("no Calculator window")
hwnd = win.NativeWindowHandle
if user32.IsIconic(hwnd):
    user32.ShowWindow(hwnd, 9)
    time.sleep(1)
rc = wintypes.RECT()
user32.GetWindowRect(hwnd, ctypes.byref(rc))
W, H = rc.right - rc.left, rc.bottom - rc.top

targets = []


def walk(c, depth=0):
    if depth > 12:
        return
    for ch in c.GetChildren():
        aid = ch.AutomationId
        if aid in KEYS:
            r = ch.BoundingRectangle
            if r.width() > 4 and r.height() > 4:
                targets.append((KEYS[aid], r.left - rc.left, r.top - rc.top, r.right - rc.left, r.bottom - rc.top))
        walk(ch, depth + 1)


walk(win)
print(f"window {W}x{H}, {len(targets)} keys with known rectangles")

P = ctypes.c_void_p
user32.GetWindowDC.restype = P; user32.GetWindowDC.argtypes = [P]
gdi32.CreateCompatibleDC.restype = P; gdi32.CreateCompatibleDC.argtypes = [P]
gdi32.CreateCompatibleBitmap.restype = P; gdi32.CreateCompatibleBitmap.argtypes = [P, ctypes.c_int, ctypes.c_int]
gdi32.SelectObject.restype = P; gdi32.SelectObject.argtypes = [P, P]
user32.PrintWindow.argtypes = [P, P, ctypes.c_uint]
gdi32.GetDIBits.argtypes = [P, P, ctypes.c_uint, ctypes.c_uint, P, P, ctypes.c_uint]
gdi32.DeleteObject.argtypes = [P]; gdi32.DeleteDC.argtypes = [P]; user32.ReleaseDC.argtypes = [P, P]
hdc = user32.GetWindowDC(hwnd)
mem = gdi32.CreateCompatibleDC(hdc)
bmp = gdi32.CreateCompatibleBitmap(hdc, W, H)
gdi32.SelectObject(mem, bmp)
user32.PrintWindow(hwnd, mem, 2)


class BMI(ctypes.Structure):
    _fields_ = [("biSize", wintypes.DWORD), ("biWidth", wintypes.LONG), ("biHeight", wintypes.LONG),
                ("biPlanes", wintypes.WORD), ("biBitCount", wintypes.WORD), ("biCompression", wintypes.DWORD),
                ("biSizeImage", wintypes.DWORD), ("a", wintypes.LONG), ("b", wintypes.LONG),
                ("c", wintypes.DWORD), ("d", wintypes.DWORD)]


bi = BMI(ctypes.sizeof(BMI), W, -H, 1, 32, 0, 0, 0, 0, 0, 0)
buf = ctypes.create_string_buffer(W * H * 4)
gdi32.GetDIBits(mem, bmp, 0, H, buf, ctypes.byref(bi), 0)
gdi32.DeleteObject(bmp); gdi32.DeleteDC(mem); user32.ReleaseDC(hwnd, hdc)
shot = Image.frombuffer("RGBA", (W, H), buf, "raw", "BGRA", 0, 1).convert("RGB")
shot.save(f"{out_dir}\\calc.png")

# Second condition: the same window as it appears in a 1280x720 screenshot of
# a 1920x1080 screen (what the planner is sent): scaled by 2/3 on a plain desk.
S = 2 / 3
small = shot.resize((round(W * S), round(H * S)), Image.LANCZOS)
OX, OY = 520, 90
screen = Image.new("RGB", (1280, 720), (32, 58, 92))
screen.paste(small, (OX, OY))
screen.save(f"{out_dir}\\calc-screen.png")


def b64(img):
    b = io.BytesIO()
    img.save(b, "JPEG", quality=80)
    return base64.b64encode(b.getvalue()).decode()


CONDS = [
    ("window only", b64(shot), W, H, lambda r: r),
    ("in a 1280x720 screen", b64(screen), 1280, 720,
     lambda r: (r[0] * S + OX, r[1] * S + OY, r[2] * S + OX, r[3] * S + OY)),
]


def ask(model, image, what):
    prompt = ("This is a screenshot. Find " + what + " of the Calculator. Answer with exactly one line: click X Y\n"
              "X and Y are whole numbers from 0 to 1000: X is the position across the image width, Y down its height.")
    body = json.dumps({"model": model, "prompt": prompt, "images": [image], "stream": False,
                       "options": {"num_ctx": 8192, "temperature": 0}, "keep_alive": "10m"}).encode()
    req = urllib.request.Request("http://127.0.0.1:11434/api/generate", data=body,
                                 headers={"Content-Type": "application/json"})
    t0 = time.perf_counter()
    with urllib.request.urlopen(req, timeout=600) as r:
        text = json.loads(r.read()).get("response", "")
    return time.perf_counter() - t0, text.strip()


for model in sys.argv[2:]:
    for name, image, iw, ih, place in CONDS:
        ask(model, image, "the digit 5 key")  # load the model and the picture
        hits, times, misses = 0, [], []
        for what, *rect in targets:
            l, t, r, b = place(rect)
            dt, text = ask(model, image, what)
            times.append(dt)
            m = re.search(r"(\d+)[ ,]+(\d+)", text)
            if m:
                x, y = int(m.group(1)) * iw / 1000, int(m.group(2)) * ih / 1000
                if l <= x <= r and t <= y <= b:
                    hits += 1
                    continue
                misses.append(f"{what}: off by {round(x - (l + r) / 2)},{round(y - (t + b) / 2)} px (key {round(r - l)}x{round(b - t)})")
            else:
                misses.append(f"{what}: no coordinates in {text[:40]!r}")
        times.sort()
        print(f"{model} | {name} | {hits}/{len(targets)} inside the key | median {times[len(times) // 2]:.2f}s, slowest {times[-1]:.2f}s")
        for m_ in misses[:6]:
            print("     miss:", m_)

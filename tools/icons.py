"""Draws Tutti's icon (four level bars on brown steel) for Windows:
app/icon.ico, app/icon-64.rgba (window icon) and a preview PNG.
The Android icon is the same drawing as a vector: android/res/drawable/ic_fg.xml."""
from PIL import Image, ImageDraw
import os, sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
AMBER, TEAL = (255, 180, 84), (58, 208, 196)
# x, top, bottom of each bar on a 108 grid (the Android foreground uses the same numbers).
BARS = [(23, 47, 77, AMBER), (40, 31, 77, AMBER), (57, 39, 77, AMBER), (74, 55, 77, TEAL)]
BAR_W = 11

def draw(size):
    k = 4                                   # supersampling
    s = size * k
    img = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)
    r = s * 0.2
    # Brown steel plate: a vertical gradient under a rounded mask.
    plate = Image.new("RGBA", (s, s))
    pd = ImageDraw.Draw(plate)
    for y in range(s):
        t = y / (s - 1)
        pd.line([(0, y), (s, y)], fill=(int(46 - 24 * t), int(39 - 21 * t), int(31 - 17 * t), 255))
    mask = Image.new("L", (s, s), 0)
    ImageDraw.Draw(mask).rounded_rectangle([0, 0, s - 1, s - 1], radius=r, fill=255)
    img.paste(plate, (0, 0), mask)
    d.rounded_rectangle([k * .5, k * .5, s - 1 - k * .5, s - 1 - k * .5], radius=r, outline=(8, 6, 5, 255), width=max(1, int(s * 0.012)))
    # The bars fill the plate more than the Android safe zone allows: scale the 108 grid from 14..94.
    f = lambda v: (v - 14) / 80 * s
    for x, top, bottom, colour in BARS:
        d.rounded_rectangle([f(x), f(top), f(x + BAR_W), f(bottom)], radius=s * 0.035, fill=colour + (255,))
    return img.resize((size, size), Image.LANCZOS)

sizes = [256, 128, 64, 48, 32, 24, 16]
big = draw(256)
big.save(os.path.join(ROOT, "app", "icon.ico"), sizes=[(n, n) for n in sizes], append_images=[draw(n) for n in sizes[1:]], bitmap_format="bmp")
open(os.path.join(ROOT, "app", "icon-64.rgba"), "wb").write(draw(64).tobytes())
# For the macOS bundle (turned into an .icns on the Mac by macos/build.sh).
draw(1024).save(os.path.join(ROOT, "app", "icon-1024.png"))
# For the Linux package (hicolor icon theme).
os.makedirs(os.path.join(ROOT, "linux", "icons"), exist_ok=True)
for n in (512, 256, 128, 64, 48, 32):
    draw(n).save(os.path.join(ROOT, "linux", "icons", f"{n}.png"))
preview = Image.new("RGBA", (256 + 64 + 48 + 32 + 16 + 60, 256), (240, 240, 240, 255))
x = 0
for n in [256, 64, 48, 32, 16]:
    preview.paste(draw(n), (x, 256 - n), draw(n))
    x += n + 12
preview.save(sys.argv[1] if len(sys.argv) > 1 else os.path.join(ROOT, "target-dev", "icon-preview.png"))

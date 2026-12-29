"""Shapes shared by the proofs and the firmware assets: the Ferrite logo and small UI icons.

Every shape is a function draw(d, n) that draws white on an n x n Pillow "L" image. mask() renders it
at 8x and scales down, then quantises to 4 bits, which is what the firmware stores.
"""
import math

from PIL import Image, ImageDraw


def mask(size, draw_fn):
    big = Image.new("L", (size * 8, size * 8), 0)
    draw_fn(ImageDraw.Draw(big), size * 8)
    small = big.resize((size, size), Image.LANCZOS)
    return bytes((v * 15 + 127) // 255 for v in small.getdata())


# Orjux logo: the uploaded orange fruit mark, kept as one transparent PNG so the owner can replace it
# (`assets/logo/orjux-boot.png`, fitted to the 112 px boot box). Three masks, three colours: the fruit's
# orange (ring), the leaf's green (wind), and the grey outline/stem (edge).
def _fit_logo(path, size):
    im = Image.open(path).convert("RGBA")
    box = im.getchannel("A").point(lambda v: 255 if v > 32 else 0).getbbox() or (0, 0, im.width, im.height)
    im = im.crop(box)
    k = min((size - 2) / im.width, (size - 2) / im.height)
    im = im.resize((max(1, round(im.width * k)), max(1, round(im.height * k))), Image.LANCZOS)
    out = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    out.alpha_composite(im, ((size - im.width) // 2, (size - im.height) // 2))
    return out


def logo_masks(size=112):
    """The transparent boot mark's three 4-bit masks: fruit, leaf, outline/stem."""
    path = __file__.replace("art.py", "../assets/logo/orjux-boot.png")
    im = _fit_logo(path, size)
    ring, wind, edge = bytearray(), bytearray(), bytearray()
    for r, g, b, a in im.getdata():
        rr = gg = ee = 0
        if a > 16:
            mx, mn = max(r, g, b), min(r, g, b)
            if mx - mn < 38 and mx < 210:  # the grey outline and stem
                ee = a
            elif g > r and g > b * 1.2:  # the green leaf
                gg = a
            elif r > g and r > b * 1.3:  # the orange fruit
                rr = a
            elif r > 150 and g > 90:
                rr = a
            elif g > 120:
                gg = a
            else:
                ee = a
        ring.append((rr * 15 + 127) // 255)
        wind.append((gg * 15 + 127) // 255)
        edge.append((ee * 15 + 127) // 255)
    return bytes(ring), bytes(wind), bytes(edge)


# Kept for any proof that still asks for the old two-mask shape: the fruit circle and its leaf.
def toroid_ring(d, n):
    k = n / 120
    d.ellipse([18 * k, 31 * k, 102 * k, 115 * k], fill=255)


def toroid_wind(d, n):
    k = n / 120
    cx, cy, rx, ry, a = 78 * k, 19 * k, 31 * k, 12 * k, math.radians(-18)
    pts = []
    for i in range(40):
        t = 2 * math.pi * i / 40
        x, y = rx * math.cos(t), ry * math.sin(t)
        pts.append((cx + x * math.cos(a) - y * math.sin(a), cy + x * math.sin(a) + y * math.cos(a)))
    d.polygon(pts, fill=255)
    d.line([(52 * k, 26 * k), (62 * k, 62 * k)], fill=255, width=max(1, int(7 * k)))

def check(d, n):
    d.line([(n * .15, n * .52), (n * .40, n * .76), (n * .86, n * .26)], fill=255, width=int(n * .14), joint="curve")


def star(d, n):
    """A five-pointed star (★), point up: the text fonts' drawn glyph for the priority channel (decision 157)."""
    c, ro, ri = n / 2, n / 2, n / 2 * 0.42
    pts = [(c + (ro if i % 2 == 0 else ri) * math.sin(math.radians(i * 36)),
            c + 0.06 * n - (ro if i % 2 == 0 else ri) * math.cos(math.radians(i * 36))) for i in range(10)]
    d.polygon(pts, fill=255)


def dot(d, n):
    d.ellipse([n * .25, n * .25, n * .75, n * .75], outline=255, width=int(n * .1))


def cross(d, n):
    w = int(n * .14)
    d.line([(n * .22, n * .22), (n * .78, n * .78)], fill=255, width=w)
    d.line([(n * .78, n * .22), (n * .22, n * .78)], fill=255, width=w)


def lock(d, n):
    d.rounded_rectangle([n * .2, n * .45, n * .8, n * .9], radius=n * .08, outline=255, width=int(n * .1))
    d.arc([n * .32, n * .12, n * .68, n * .62], 180, 360, fill=255, width=int(n * .1))


def gps(d, n):
    d.ellipse([n * .22, n * .22, n * .78, n * .78], outline=255, width=int(n * .11))
    for a, b in (((.5, 0), (.5, .2)), ((.5, .8), (.5, 1)), ((0, .5), (.2, .5)), ((.8, .5), (1, .5))):
        d.line([(a[0] * n, a[1] * n), (b[0] * n, b[1] * n)], fill=255, width=int(n * .11))


def bt(d, n):
    pts = [(.25, .3), (.75, .7), (.5, .92), (.5, .08), (.75, .3), (.25, .7)]
    d.line([(x * n, y * n) for x, y in pts], fill=255, width=int(n * .1), joint="curve")

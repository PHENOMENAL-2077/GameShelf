"""Draws app.ico: a vector fit of the original 48 px icon, rendered per size. Needs: pip install cairosvg pillow"""
import io, struct
import cairosvg
from PIL import Image, ImageChops

SIZES = [16, 20, 24, 28, 30, 32, 36, 40, 42, 48, 60, 64, 72, 80, 96, 128, 256]

PATH = 'M0 -5.397 C2.881 -5.397 2.411 -7.395 5.086 -7.395 C7.939 -7.395 9.699 -5.683 10.370 -3.138 C11.626 1.619 11.354 3.033 11.354 4.532 C11.354 6.202 9.801 7.389 8.401 7.389 C6.319 7.389 5.860 6.184 4.633 4.889 C3.449 3.913 1.549 3.350 0.000 3.350 C-1.549 3.350 -3.449 3.913 -4.633 4.889 C-5.860 6.184 -6.319 7.389 -8.401 7.389 C-9.801 7.389 -11.354 6.202 -11.354 4.532 C-11.354 3.033 -11.626 1.619 -10.370 -3.138 C-9.699 -5.683 -7.939 -7.395 -5.086 -7.395 C-2.411 -7.395 -2.881 -5.397 0.000 -5.397 Z'
STOPS = '<stop offset="0" stop-color="#75c5ff"/><stop offset="0.2" stop-color="#65b8ff"/><stop offset="0.4" stop-color="#53aaff"/><stop offset="0.6" stop-color="#429dff"/><stop offset="0.8" stop-color="#318fff"/><stop offset="1" stop-color="#2182ff"/>'

def svg(n):
    # Art is 24 units wide, centred on 0. Small sizes snap the buttons to whole pixels.
    k = n / 24
    small = n < 48
    snap = (lambda v: round(v * k) / k) if small else (lambda v: v)
    t = max(snap(1.626), 2 / k if n >= 24 else 1 / k)            # thickness of the plus
    if small and round(t * k) % 2: at = lambda v: (round(v * k - .5) + .5) / k
    else: at = snap
    cx, cy = at(-5.249), at(-1.136)
    a = t / 2 + max(snap(2), 1 / k)                             # length of its arms
    r = 0 if small else t / 2
    plus = (f'<rect x="{cx-a}" y="{cy-t/2}" width="{2*a}" height="{t}" rx="{r}"/>'
            f'<rect x="{cx-t/2}" y="{cy-a}" width="{t}" height="{2*a}" rx="{r}"/>')
    bx, by, o, q = -cx if small else 5.554, cy, 1.902, .964
    if n <= 32:                                                  # square dots, one gap pixel in the middle
        s = max(round(1.7 * k), 1) / k
        o = t / 2 + s / 2
        dots = ''.join(f'<rect x="{bx+x*o-s/2 if x else bx-t/2}" y="{by+y*o-s/2 if y else by-t/2}" width="{s if x else t}" height="{s if y else t}"/>'
                       for x, y in ((0, -1), (0, 1), (-1, 0), (1, 0)))
    else:
        dots = ''.join(f'<circle cx="{bx+x*o}" cy="{by+y*o}" r="{q}"/>' for x, y in ((0, -1), (0, 1), (-1, 0), (1, 0)))
    def wrap(body):
        return f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="-12 -12 24 24" width="{n}" height="{n}">{body}</svg>'
    body = wrap('<defs><linearGradient id="g" gradientUnits="userSpaceOnUse" x1="-6.634" y1="-7.269" x2="7.564" y2="8.288">'
                f'{STOPS}</linearGradient></defs><path d="{PATH}" fill="url(#g)"/>')
    return body, wrap(plus + dots)

def png(n):
    """The buttons are holes, so the taskbar shows through them."""
    body, holes = (Image.open(io.BytesIO(cairosvg.svg2png(x.encode(), output_width=n, output_height=n))).convert('RGBA') for x in svg(n))
    body.putalpha(ImageChops.multiply(body.getchannel('A'), ImageChops.invert(holes.getchannel('A'))))
    out = io.BytesIO()
    body.save(out, 'PNG')
    return out.getvalue()

if __name__ == '__main__':
    data = [png(n) for n in SIZES]
    out, at = struct.pack('<HHH', 0, 1, len(SIZES)), 6 + 16 * len(SIZES)
    for n, p in zip(SIZES, data):
        out += struct.pack('<BBBBHHII', n & 255, n & 255, 0, 0, 1, 32, len(p), at); at += len(p)
    open('app.ico', 'wb').write(out + b''.join(data))

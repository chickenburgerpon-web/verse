from PIL import Image, ImageDraw, ImageFilter, ImageFont, ImageChops
import sys

def v_polys(x, y, w, h, t):
    """Bold V as two quads. Left arm full height, right arm with a sharp
    angled cut on top; a diagonal gap splits the left arm (two devices, one link)."""
    mid = x + w/2
    left = [(x, y), (x+t, y), (mid + t*0.22, y+h), (mid - t*0.38, y+h)]
    right = [(x+w-t, y), (x+w, y), (mid + t*0.38, y+h), (mid - t*0.22, y+h)]
    return left, right

def draw_v(d, x, y, w, h, t, fill):
    l, r = v_polys(x, y, w, h, t)
    d.polygon(l, fill=fill)
    d.polygon(r, fill=fill)

def mark(size=1024, bg=(0,0,0,255), radius=0.22, sheen=True):
    S = size*4
    img = Image.new("RGBA", (S, S), (0,0,0,0))
    d = ImageDraw.Draw(img)
    d.rounded_rectangle([0,0,S-1,S-1], radius=int(S*radius), fill=bg)
    # V mask
    m = Image.new("L", (S, S), 0)
    md = ImageDraw.Draw(m)
    w, h, t = S*0.60, S*0.54, S*0.20
    x, y = (S-w)/2, S*0.23
    draw_v(md, x, y, w, h, t, 255)
    # signature cut: a slanted slit across the right arm
    slit = Image.new("L", (S, S), 0)
    sd = ImageDraw.Draw(slit)
    cy = y + h*0.30
    sd.polygon([(S*0.5, cy+S*0.035), (S, cy-S*0.12), (S, cy-S*0.12+S*0.032), (S*0.5, cy+S*0.035+S*0.032)], fill=255)
    m = ImageChops.subtract(m, slit)
    # monochrome sheen: white -> light grey -> white diagonal
    grad = Image.new("RGBA", (S, S))
    gd = ImageDraw.Draw(grad)
    for i in range(2*S):
        f = i / (2*S)
        v = 255 - int(70 * (1 - abs(f - 0.55) * 2.2)) if sheen else 255
        v = max(170, min(255, v))
        gd.line([(i, 0), (i - S, S)], fill=(v, v, v, 255), width=3)
    img.paste(grad, (0,0), m)
    return img.resize((size, size), Image.LANCZOS)

if __name__ == "__main__":
    mark(1024).save("icon_1024.png")
    mark(1024, radius=0).save("icon_square_1024.png")

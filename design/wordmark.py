from PIL import Image, ImageDraw, ImageFont, ImageChops
from mark import draw_v

def wordmark_alpha(height=300):
    """White wordmark on a transparent background (the app recolours it)."""
    S = 4
    m = _mask(height*S)
    pad = int(m.size[1]*0.1)
    a = Image.new("L", (m.size[0]+2*pad, m.size[1]+2*pad), 0)
    a.paste(m, (pad, pad))
    out = Image.new("RGBA", a.size, (255, 255, 255, 0))
    out.putalpha(a)
    return out.resize((out.size[0]//S, out.size[1]//S), Image.LANCZOS)

def _mask(H):
    font = ImageFont.truetype("/usr/share/fonts/opentype/inter/InterDisplay-Black.otf", int(H*0.98))
    text = "ERSE"
    tmp = ImageDraw.Draw(Image.new("L", (10, 10)))
    bbox = tmp.textbbox((0, 0), text, font=font)
    cap_top = bbox[1]
    cap_h = bbox[3]-bbox[1]
    vw = cap_h*1.05
    gap = cap_h*0.02
    W = int(vw + gap + (bbox[2]-bbox[0]) + cap_h*0.05)
    m = Image.new("L", (W, int(cap_h*1.0)+2), 0)
    d = ImageDraw.Draw(m)
    draw_v(d, 0, 0, vw, cap_h, cap_h*0.36, 255)
    cy = cap_h*0.30
    slit = Image.new("L", m.size, 0)
    sd = ImageDraw.Draw(slit)
    sd.polygon([(vw*0.5, cy+cap_h*0.06), (vw*1.05, cy-cap_h*0.12), (vw*1.05, cy-cap_h*0.12+cap_h*0.055), (vw*0.5, cy+cap_h*0.115)], fill=255)
    m = ImageChops.subtract(m, slit)
    d = ImageDraw.Draw(m)
    d.text((vw + gap - bbox[0], -cap_top), text, font=font, fill=255)
    return m

def wordmark(height=300, fg=255, bg=0, sheen=True):
    S = 4
    H = height*S
    font = ImageFont.truetype("/usr/share/fonts/opentype/inter/InterDisplay-Black.otf", int(H*0.98))
    text = "ERSE"
    # measure
    tmp = ImageDraw.Draw(Image.new("L", (10, 10)))
    bbox = tmp.textbbox((0, 0), text, font=font)
    cap_top = bbox[1]
    cap_h = bbox[3]-bbox[1]
    vw = cap_h*1.05
    gap = cap_h*0.02
    W = int(vw + gap + (bbox[2]-bbox[0]) + cap_h*0.3)
    m = Image.new("L", (W, int(cap_h*1.25)), 0)
    d = ImageDraw.Draw(m)
    top = int(cap_h*0.12)
    draw_v(d, 0, top, vw, cap_h, cap_h*0.36, 255)
    # same slit as the icon
    from PIL import ImageDraw as D
    cy = top + cap_h*0.30
    slit = Image.new("L", m.size, 0)
    sd = D.Draw(slit)
    sd.polygon([(vw*0.5, cy+cap_h*0.06), (vw*1.05, cy-cap_h*0.12), (vw*1.05, cy-cap_h*0.12+cap_h*0.055), (vw*0.5, cy+cap_h*0.115)], fill=255)
    m = ImageChops.subtract(m, slit)
    d = ImageDraw.Draw(m)
    d.text((vw + gap - bbox[0], top - cap_top), text, font=font, fill=255)
    img = Image.new("RGB", m.size, (bg,)*3)
    grad = Image.new("RGB", m.size)
    gd = ImageDraw.Draw(grad)
    Wm = m.size[0]
    for i in range(Wm + m.size[1]):
        f = i / (Wm + m.size[1])
        v = 255 - int(90 * max(0, 1 - abs(f - 0.5) * 3)) if sheen else fg
        if fg == 0:
            v = 255 - v
        gd.line([(i, 0), (i - m.size[1], m.size[1])], fill=(v, v, v), width=2)
    img.paste(grad, (0, 0), m)
    pad = int(cap_h*0.25)
    out = Image.new("RGB", (img.size[0]+2*pad, img.size[1]+2*pad), (bg,)*3)
    out.paste(img, (pad, pad))
    return out.resize((out.size[0]//S, out.size[1]//S), Image.LANCZOS)

if __name__ == "__main__":
    wordmark(300).save("wordmark_dark.png")
    wordmark(300, fg=0, bg=255).save("wordmark_light.png")

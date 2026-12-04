"""Regenerate every platform icon and the in-app artwork. Run from this folder:
    python3 generate.py
Needs Pillow and the Inter Display font (Inter-Black)."""
import json
from PIL import Image
from mark import mark
from wordmark import wordmark, wordmark_alpha

app = '../app'
for d, s in {'mdpi': 48, 'hdpi': 72, 'xhdpi': 96, 'xxhdpi': 144, 'xxxhdpi': 192}.items():
    mark(s).save(f'{app}/android/app/src/main/res/mipmap-{d}/ic_launcher.png')
sq = mark(1024, radius=0).convert('RGB')  # iOS rounds corners itself
iosdir = f'{app}/ios/Runner/Assets.xcassets/AppIcon.appiconset'
for i in json.load(open(f'{iosdir}/Contents.json'))['images']:
    px = round(float(i['size'].split('x')[0]) * int(i['scale'][0]))
    sq.resize((px, px), Image.LANCZOS).save(f"{iosdir}/{i['filename']}")
mark(256).save(f'{app}/windows/runner/resources/app_icon.ico',
               sizes=[(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)])
mark(512).save(f'{app}/assets/brand/mark.png')
wordmark_alpha(200).save(f'{app}/assets/brand/wordmark.png')
wordmark(240).save('wordmark_dark.png')
wordmark(240, fg=0, bg=255).save('wordmark_light.png')
mark(1024).save('icon_1024.png')

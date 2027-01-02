# Eva's logo

The mark is an open "e" drawn with one stroke, and a dot for the answer.

## Files

| File | What it is | Use it for |
|---|---|---|
| `eva-mark.svg` | The mark alone, dark ink, no background | Light pages |
| `eva-mark-light.svg` | The mark alone, light ink, no background | Dark pages |
| `eva-app-dark.svg` | Square icon, dark background | App icons, favicon |
| `eva-app-light.svg` | Square icon, light background | App icons on a dark surface |
| `eva-tile-dark.svg` | Square icon with rounded corners | Places that do not round the corners themselves |
| `png/eva-180.png`, `png/eva-192.png`, `png/eva-512.png` | The dark square icon as pictures | Phone home screens and the web app manifest |
| `png/eva.ico` | The dark square icon in the sizes Windows uses, made from `png/eva-512.png` | The Windows setup file and its menu entry |
| `mac/Eva.icon`, `mac/Assets.car`, `mac/Eva.icns` | The icon of the Mac app, light and dark: the Icon Composer source and what `actool --app-icon Eva --platform macosx --minimum-deployment-target 13.0` makes of it | The Eva app. Run `actool` again after a change of the source |
| `social-preview.png` | “Choose access for one session.” A 1280×640 card showing the [Work access settings](../docs/images/work-start.png) with “Allow everything for this session” unchecked | The picture shown when a link to Eva is shared |

## Shape

On a 1024 by 1024 grid:

```
<path d="M 292 512 H 732 A 220 220 0 1 0 608.4 709.7" fill="none" stroke-width="96" stroke-linecap="round" stroke-linejoin="round"/>
<circle cx="700.6" cy="625.3" r="46"/>
```

In the square icons the mark is scaled by 1.1 around the centre. In the mark-only files it is
scaled by 1.45 so it fills the picture.

## Colours

| Name | Code | Where |
|---|---|---|
| Night | `#0B0F14` | Dark background, ink on light |
| Paper | `#F4F6F8` | Light background, ink on dark |
| Sky | `#38BDF8` | The dot on dark |
| Blue | `#0068CC` | The dot on light |

## Rules

- Keep clear space of half the mark's width around it.
- Do not stretch, rotate, outline or recolour it.
- Do not put it on a busy picture.
- The dot is always the accent colour.
- Smallest size: 16 pixels.

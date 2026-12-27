---
name: sculta-modeling
description: "Build and verify a local 3D model from a .sculta scene with GLB, OBJ and PNG outputs. Use for procedural objects and CAD without a viewport."
license: MIT
compatibility: Eva with the optional Sculta battery.
metadata:
  source: eva
  version: "0.4.0"
---

Run `eva sculta spec` to see the language. If the battery is missing, tell the user that `eva batteries install sculta` downloads it. Ask before installing. Keep Blender for an existing Blender scene or when the user requests it.

1. Choose units, the up axis and the intended dimensions. Write a short, editable source file in the working folder. Start with the base and a few large parts.
2. Run `eva sculta build tower.sculta`. This checks the scene, exports GLB and OBJ, renders a PNG and reads the two exports back. Check the dimensions, triangle counts and warnings. Check that the base meets the ground and supports each part.
3. Inspect the PNG if image input is available. Look for floating parts, intersections and the silhouette at the requested angle. Correct the source and build again with a fresh name. Use `--replace` only for your own trial exports or when the user authorized replacing files.
4. Give the user the source, both exports and the preview. State which checks passed and what you could not inspect.

## Small scene

Save these three parts as `tower.sculta`.

```text
plinth = box(3,2,0.2,z0=0) | color(0.13,0.26,0.23)
tower = cyl(0.64,1.8,z0=0.2) | color(0.91,0.76,0.38)
roof = cone(0.83,0.08,1.06,z0=2) | color(0.67,0.12,0.06)
```

The base ends at 0.2. The tower ends at 2, where the roof starts. The complete model should measure 3 by 2 by 3.06.

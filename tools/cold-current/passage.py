"""Join the two procedural sets with a tracked camera and a two-door transfer lock."""

import runpy
from math import tau
from pathlib import Path

import bpy

base = Path(__file__).resolve().parent
hall = base.parents[1] / "target" / "cold-current" / "Induction Hall 02.blend"
if not hall.is_file():
    raise FileNotFoundError("Run hall.py before the connected shot")
assets = runpy.run_path(str(base / "glacier.py"), init_globals={"join_hall": True})
s = bpy.context.scene
camera = s.camera
camera.animation_data_clear()
s.frame_end = 480
s["cold_current_shot"] = "passage"
s.render.filepath = str(hall.parent / "passage-")
box, tube, add, aim, label = (assets[k] for k in ("box", "tube", "add", "aim", "label"))
slate, steel, white, gold, cyan, ink, yellow = (
    assets[k] for k in ("slate", "steel", "ceramic", "gold", "cyan", "ink", "yellow")
)
exterior = assets["exterior"]


def slide(obj, distance, start, end):
    for frame, offset in [(start, 0), (end, distance)]:
        obj.location.x = offset
        obj.keyframe_insert(data_path="location", frame=frame)


for x, panel in assets["panels"].items():
    exterior.children.unlink(panel)
    s.collection.children.link(panel)
    pivot = add("Outer drive", None)
    for leaf in panel.objects:
        leaf.parent = pivot
    slide(pivot, -2.14 if x < -6 else 2.14, 155, 204)
    pivot.keyframe_insert(data_path="location", frame=231)
    pivot.location.x = 0
    pivot.keyframe_insert(data_path="location", frame=246)

# A self-contained corridor spans the exterior deck and the first indoor span.
# Both doors are closed to the camera at the visibility handoff.
box((-6, 2.75, 0.48), (4.45, 11.55, 0.29), slate)
box((-6, 2.75, 4.82), (4.7, 11.65, 0.42), slate)
for side in (-1, 1):
    x = -6 + side * 2.15
    box((x, 2.75, 2.54), (0.24, 11.65, 4.3), slate)
    for z in (1.24, 3.54):
        tube((x - side * 0.19, -2.8, z), (x - side * 0.19, 8.35, z), 0.041, steel)
    for z in (1.52, 1.71, 1.9):
        tube((x - side * 0.13, -2.81, z), (x - side * 0.13, 8.41, z), 0.077, steel)
    for j in range(10):
        y = -2.38 + 1.14 * j
        for z, h in [(1, 0.56), (2.77, 1.42), (4.18, 0.64)]:
            box((x - side * 0.13, y, z), (0.095, 1.09, h), white if z > 2 else steel, 0.032)
        box((x - side * 0.2, y, 2.74), (0.072, 0.91, 0.93), slate, 0.028)
        for k in range(6):
            box((x - side * 0.245, y, 2.46 + k * 0.106), (0.028, 0.73, 0.041), steel, 0.005)
        box((x - side * 0.204, y, 4.22), (0.059, 0.74, 0.075), gold if j < 5 else cyan)
        box((x - side * 0.21, y - 0.55, 2.6), (0.2, 0.076, 4.1), steel)
        box((-6 + side * 1.72, y, 0.651), (0.058, 1.08, 0.023), cyan, 0.003)
        box((-6 + side * 1.82, y, 4.46), (0.73, 0.97, 0.22), steel).rotation_euler.y = side * 0.72
        box((-6 + side * 1.03, y, 0.63), (1.96, 1.116, 0.056), steel)
        for k in range(5):
            box((-6 + side * 1.01, y - 0.45 + k * 0.22, 0.664), (1.18, 0.025, 0.009), slate, 0)

for i in range(6):
    y = -2.55 + i * 2.03
    box((-6, y, 4.55), (3.36, 0.42, 0.13), steel)
    box((-6, y, 4.47), (2.18, 0.23, 0.068), gold if i < 3 else cyan)
    lamp = bpy.data.lights.new("Transfer light", "AREA")
    lamp.energy = 95
    lamp.size = 1.6
    lamp.color = (1, 0.53, 0.27) if i < 3 else (0.18, 0.64, 1)
    add("Transfer light", lamp, (-6, y, 4.31))

for side in (-1, 1):
    x = -6 + side * 0.99
    drive = add("Inner drive", None)

    def plate(p, d, m, b=0.018, parent=drive):
        obj = box(p, d, m, b)
        obj.parent = parent

    plate((x, 8.16, 2.62), (1.985, 0.25, 4.23), steel)
    plate((x, 8, 2.63), (1.74, 0.092, 3.72), slate)
    plate((x - side * 0.81, 7.94, 2.69), (0.047, 0.036, 3.4), cyan)
    for j in range(8):
        plate((x, 7.93, 1.12 + j * 0.405), (1.3, 0.07, 0.364), steel)
    for j in range(7):
        plate((x - 0.59 + j * 0.19, 7.884, 1.09), (0.092, 0.014, 0.134), yellow)
    slide(drive, side * 2.22, 254, 298)
box((-6, 7.88, 4.14), (4.18, 0.34, 0.62), slate)
label("INDUCTION   /   07", -6, 7.69, 4.13, 0.282, ink)
for side in (-1, 1):
    box((-6 + side * 2.13, -2.71, 2.61), (0.27, 0.31, 4.1), slate)
    box((-6 + side * 1.98, 7.78, 2.59), (0.16, 0.42, 4.15), slate)

# Load actual editable objects, with no external library dependency.
with bpy.data.libraries.load(str(hall), link=False) as (available, loaded):
    loaded.objects = [name for name in available.objects if name != "Bridge approach"]
inside = bpy.data.collections.new("Induction Hall")
for obj in loaded.objects:
    if obj is None or obj.type == "CAMERA":
        continue
    inside.objects.link(obj)
    if obj.name == "Rotor drive":
        obj.animation_data_clear()
        obj.driver_add("rotation_euler", 1).driver.expression = f"-frame*{tau / 120}"
    if obj.name.startswith("Drift"):
        obj.animation_data_clear()
        obj.driver_add("location", 2).driver.expression = "(frame-360)*0.003"

s.collection.children.unlink(exterior)
for name, collection, pos, indoor in [
    ("Outside", exterior, (0, 0, 0), False),
    ("Inside", inside, (0, 23, -0.59), True),
]:
    obj = add(name, None, pos)
    obj.instance_type = "COLLECTION"
    obj.instance_collection = collection
    for frame, hidden in [(246, indoor), (247, not indoor)]:
        obj.hide_render = hidden
        obj.keyframe_insert(data_path="hide_render", frame=frame)
        obj.hide_viewport = hidden
        obj.keyframe_insert(data_path="hide_viewport", frame=frame)

strength = s.world.node_tree.nodes.get("Background").inputs[1]
for frame, value in [(217, 0.30), (246, 0.004)]:
    strength.default_value = value
    strength.keyframe_insert(data_path="default_value", frame=frame)

# Position and focus progress independently so the lens can lead the turn.
for frame, pos, focus in [
    (1, (9.2, -33, 6.1), (-0.47, 0, 5.28)),
    (88, (-1.3, -20.4, 3.56), (-4.3, 0, 3.7)),
    (157, (-5.71, -11, 2.48), (-5.95, 0, 2.62)),
    (204, (-6, -5.7, 2.43), (-6, 4, 2.44)),
    (242, (-6, -0.84, 2.46), (-6, 8, 2.55)),
    (276, (-6, 3.34, 2.45), (-6, 10, 2.57)),
    (309, (-6, 7.47, 2.48), (-5.56, 13, 2.89)),
    (358, (-5.56, 11.39, 3.15), (-0.42, 23, 4.88)),
    (428, (-4.96, 14.7, 3.75), (1.39, 23, 5.19)),
    (481, (-4.52, 17.1, 4.22), (2, 23, 5.26)),
]:
    camera.location = pos
    aim(camera, focus)
    camera.keyframe_insert(data_path="location", frame=frame)
    camera.keyframe_insert(data_path="rotation_euler", frame=frame)
for frame, name in [
    (1, "Glacier Station"),
    (155, "Unlock"),
    (225, "Transfer"),
    (254, "Inner gate"),
    (314, "Induction Hall"),
]:
    s.timeline_markers.new(name, frame=frame)
# Appending data leaves optional Blender source paths. Copy each datablock
# only once and remap every instance to keep the portable shot path-free.
for blocks in (bpy.data.materials, bpy.data.meshes, bpy.data.lights, bpy.data.curves):
    for block in list(blocks):
        if block.library_weak_reference:
            name = block.name
            local = block.copy()
            block.user_remap(local)
            blocks.remove(block)
            local.name = name
# Both signs use Blender's built-in font. Reuse the station's copy.
for font in list(bpy.data.fonts):
    if font.library_weak_reference:
        font.user_remap(bpy.data.curves["GLACIER   /   07"].font)
        bpy.data.fonts.remove(font)
s.frame_set(1)
bpy.ops.wm.save_as_mainfile(filepath=str(hall.parent / "Cold Current 01.blend"), compress=True)

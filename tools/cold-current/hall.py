"""Build the Cold Current induction hall. Run in Blender with factory startup."""

from collections import defaultdict
from itertools import pairwise
from math import cos, pi, sin, tau
from pathlib import Path
from random import Random

import bmesh
import bpy
from mathutils import Vector

if not bpy.app.background:
    raise RuntimeError("Run as a background job so an open scene cannot be discarded.")

OUT = Path(__file__).resolve().parents[2] / "target" / "cold-current"
OUT.mkdir(parents=True, exist_ok=True)
bpy.ops.wm.read_factory_settings(use_empty=True)
# This is a regenerable build product. Don't accumulate numbered .blend backups.
bpy.context.preferences.filepaths.save_version = 0
scene = bpy.context.scene
scene.render.engine = "CYCLES"
scene.cycles.device = "CPU"
scene.cycles.samples = 32
scene.cycles.max_bounces = 5
scene.cycles.use_denoising = True
scene.render.resolution_x = 1600
scene.render.resolution_y = 900
scene.render.resolution_percentage = 100
scene.view_settings.exposure = -1.32
scene.render.fps = 30
scene.frame_end = 240
scene.render.filepath = str(OUT / "induction-")
scene.world = bpy.data.worlds.new("Polar twilight")
scene.world.color = (0.042, 0.07, 0.12)
scene.view_settings.look = "AgX - Medium High Contrast"


def material(name, color, metal=0, rough=0.35, glow=0, relief=0):
    mat = bpy.data.materials.new(name)
    mat.diffuse_color = (*color, 1)
    mat.use_nodes = True
    tree = mat.node_tree
    bs = tree.nodes.get("Principled BSDF")
    bs.inputs["Base Color"].default_value = (*color, 1)
    bs.inputs["Metallic"].default_value = metal
    bs.inputs["Roughness"].default_value = rough
    if glow:
        bs.inputs["Emission Color"].default_value = (*color, 1)
        bs.inputs["Emission Strength"].default_value = glow
    if relief:
        noise = tree.nodes.new("ShaderNodeTexNoise")
        coords = tree.nodes.new("ShaderNodeTexCoord")
        tree.links.new(coords.outputs["Object"], noise.inputs["Vector"])
        noise.inputs["Scale"].default_value = 2 if name == "Coolant" else 18
        noise.inputs["Detail"].default_value = 5
        bump = tree.nodes.new("ShaderNodeBump")
        bump.inputs["Distance"].default_value = relief
        tree.links.new(noise.outputs["Fac"], bump.inputs["Height"])
        tree.links.new(bump.outputs["Normal"], bs.inputs["Normal"])
    if metal and name != "Coolant":
        # Separate large patches of tarnish from the fine machining marks.
        coords = tree.nodes.new("ShaderNodeTexCoord")
        stains = tree.nodes.new("ShaderNodeTexNoise")
        stains.inputs["Scale"].default_value = 3.8
        stains.inputs["Detail"].default_value = 7
        stains.inputs["Roughness"].default_value = 0.72
        tree.links.new(coords.outputs["Object"], stains.inputs["Vector"])
        patina = tree.nodes.new("ShaderNodeValToRGB")
        low, high = patina.color_ramp.elements
        low.position, high.position = 0.32, 0.62
        low.color = (
            (0.042, 0.089, 0.073, 1)
            if name == "Enamelled copper"
            else (*[c * 0.22 for c in color], 1)
        )
        high.color = (*color, 1)
        tree.links.new(stains.outputs["Fac"], patina.inputs["Fac"])
        tree.links.new(patina.outputs[0], bs.inputs["Base Color"])
        wear = tree.nodes.new("ShaderNodeMapRange")
        wear.inputs["From Min"].default_value = 0.32
        wear.inputs["From Max"].default_value = 0.65
        wear.inputs["To Min"].default_value = rough + 0.32
        wear.inputs["To Max"].default_value = rough - 0.12
        tree.links.new(stains.outputs["Fac"], wear.inputs["Value"])
        tree.links.new(wear.outputs[0], bs.inputs["Roughness"])
        if relief:
            grain = tree.nodes.new("ShaderNodeVectorMath")
            grain.operation = "MULTIPLY"
            grain.inputs[1].default_value = (1.3, 0.19, 9)
            tree.links.new(coords.outputs["Object"], grain.inputs[0])
            tree.links.new(grain.outputs[0], noise.inputs["Vector"])
    if name == "Coolant":
        noise.noise_dimensions = "4D"
        noise.inputs["W"].driver_add("default_value").driver.expression = "frame / 96"
        noise.inputs["Scale"].default_value = 1.65
        noise.inputs["Distortion"].default_value = 0.33
    return mat


iron = material("Blued iron", (0.065, 0.092, 0.124), 0.76, 0.32, relief=0.002)
silver = material("Machined alloy", (0.3, 0.35, 0.4), 0.86, 0.26, relief=0.001)
black = material("Ceramic", (0.011, 0.018, 0.027), 0.36)
copper = material("Enamelled copper", (0.86, 0.255, 0.072), 0.83, 0.23)
amber = material("Safety ochre", (0.95, 0.34, 0.028), 0.49)
wall = material("Cast concrete", (0.115, 0.145, 0.17), 0.08, 0.68, relief=0.018)
blue = material("Arc", (0.018, 0.72, 1), glow=6)
warm = material("Filament", (1, 0.47, 0.135), glow=9)
day = material("Skylight", (0.54, 0.77, 1), glow=4)
water = material("Coolant", (0.007, 0.057, 0.065), 0.61, 0.095, relief=0.026)
# Batch disconnected parts by assembly, finish and edge radius.
placements = {}
parts = defaultdict(lambda: ([], []))
group = "Stator"
center = Vector((2, 0, 5.9))


def solid(loops, mat, bevel=0):
    verts, faces = parts[group, mat, bevel]
    start = len(verts)
    n = len(loops[0])
    faces.append(tuple(range(start, start + n)))
    for k, loop in enumerate(loops):
        base = len(verts)
        verts.extend(loop)
        if k:
            for i in range(n):
                a, b = base + i, base + (i + 1) % n
                faces.append((a - n, b - n, b, a))
    faces.append(tuple(reversed(range(base, base + n))))


def box(p, size, mat, bevel=0):
    x, y, z = p
    a, b, c = (i / 2 for i in size)
    solid(
        [
            [(x + i * a, y + j * b, z + h) for i, j in [(-1, -1), (1, -1), (1, 1), (-1, 1)]]
            for h in (-c, c)
        ],
        mat,
        bevel,
    )


def pipe(p, q, radius, mat, sides=24, bevel=0):
    axis = (Vector(q) - Vector(p)).normalized()
    u = axis.orthogonal().normalized() * radius
    v = axis.cross(u)
    circle = [u * cos(i * tau / sides) + v * sin(i * tau / sides) for i in range(sides)]
    solid([[Vector(end) + d for d in circle] for end in (p, q)], mat, bevel)


def radial(r, angle, y):
    return center + Vector((r * cos(angle), y, r * sin(angle)))


def ring(inner, outer, front, back, mat, count=1, gap=0, bevel=0.012, twist=0):
    # Radial sections also form the swept vanes and insulated coil packs.
    steps = max(2, 192 // count)
    # Store only one sector, with a few parts per sector to limit draw calls.
    global group
    original = group
    copies = 8 if count % 8 == 0 else 6 if count % 6 == 0 else 1
    if copies > 1:
        group = f"{original} | {copies} sectors"
        placements[group] = [(center, (0, -tau * i / copies, 0)) for i in range(copies)]
    origin = center if copies > 1 else Vector()
    for k in range(count // copies):
        loops = []
        for i in range(steps + 1):
            t = (k + gap / 2 + i * (1 - gap) / steps) * tau / count
            loops.append(
                [
                    radial(r, t + offset, y) - origin
                    for r, offset in [(inner, 0), (outer, twist)]
                    for y in (front, back)
                ]
            )
            loops[-1][2:] = reversed(loops[-1][2:])
        solid(loops, mat, bevel)
    group = original


def bolts(radius, depth, count, size):
    global group
    original = group
    group = f"{original} | Studs {count}"
    placements[group] = [(center, (0, -tau * (i + 0.5) / count, 0)) for i in range(count)]
    pipe((radius, depth, 0), (radius, depth - 0.09, 0), size, silver, 6, 0.008)
    group = original


ring(4.24, 6, 0, 4, black)
ring(5.66, 6.05, -0.68, 3.8, iron, 24, 0.012, 0.045)
ring(5.62, 5.78, -0.74, -0.66, silver, 24, 0.025)
ring(4.39, 4.65, -0.81, 3, silver, 24, 0.02, 0.03)
ring(4.14, 4.39, -0.78, 3, iron)
ring(4.19, 4.28, -0.8, -0.78, blue, 48, 0.045, 0.004)
for i in range(10):
    r = 4.68 + i * 0.092
    ring(r, r + 0.082, -0.44, 0.12, copper, 24, 0.175, 0.025)
ring(4.48, 5.89, -0.86, -0.03, iron, 24, 0.84, 0.04)
bolts(5.9, -0.68, 96, 0.049)
bolts(4.52, -0.81, 72, 0.04)
for j in range(5):
    ring(4.03, 4.16, 0.15 + j * 0.76, 0.33 + j * 0.76, blue)
ring(1, 4.23, 3.82, 4, iron, 48, 0.22, twist=-0.42)
ring(0.9, 4.1, 4, 4.2, blue)
group = "Rotor"
ring(1.05, 3.98, -0.22, 0.42, iron, 18, 0.38, 0.035, twist=0.54)
ring(1.22, 3.95, -0.25, -0.215, silver, 18, 0.68, 0.01, twist=0.54)
ring(3.91, 4.01, -0.33, 0.61, iron)
for r, y, mat in [
    (1.48, -0.52, iron),
    (1.32, -0.69, silver),
    (1.13, -0.78, black),
    (1.04, -0.82, copper),
    (0.88, -1.15, iron),
    (0.71, -2.14, silver),
    (0.5, -2.22, black),
]:
    pipe(radial(0, 0, y), radial(0, 0, 1), r, mat, 96, 0.035)
bolts(1.21, -0.69, 18, 0.065)
ring(0.36, 0.4, -2.23, -2.22, blue, 3, 0.12, 0.002)


# Small radial features use a single mesh per repeated part.
def repeat(name, transforms):
    global group
    group = name
    placements[name] = transforms


def radial_array(name, count, phase=0):
    repeat(name, [(center, (0, -tau * (i + phase) / count, 0)) for i in range(count)])


def screw(x, y, z, r):
    pipe((x, y, z), (x, y - 0.025, z), r * 1.35, black, 16)
    pipe((x, y - 0.025, z), (x, y - 0.081, z), r, silver, 6, 0.006)
    pipe((x, y - 0.082, z), (x, y - 0.083, z), r * 0.48, black, 6)


radial_array("Coil clamp", 24, 0.5)
box((5.15, -0.88, 0), (0.86, 0.06, 0.142), silver, 0.016)
for r in (4.82, 5.48):
    screw(r, -0.91, 0, 0.062)
box((5.15, -0.917, 0), (0.29, 0.012, 0.065), amber, 0.002)
radial_array("Stator rim", 48)
box((5.98, -0.25, 0), (0.21, 0.98, 0.18), iron, 0.018)
screw(5.98, -0.74, 0, 0.047)
for y in (0.39, 0.55, 2.1, 2.26, 3.54):
    box((6.03, y, 0), (0.17, 0.098, 0.81), silver, 0.014)
for z in (-0.18, 0, 0.18):
    box((6.047, 1.31, z), (0.075, 1.35, 0.122), black, 0.015)
    box((6.09, 1.31, z), (0.025, 0.75, 0.03), copper)
radial_array("Rotor | Lock studs", 18)
screw(0.79, -1.15, 0, 0.043)
radial_array("Rotor | Blade foot", 18, 0.31)
box((1.68, -0.238, 0), (0.36, 0.085, 0.19), silver, 0.018)
screw(1.69, -0.28, 0, 0.056)

group = "Rotor"
for i in range(7):
    y = -1.32 - i * 0.106
    ring(0.708, 0.74, y, y + 0.036, iron, bevel=0.004)
ring(0.52, 0.63, -2.16, -2.13, iron)
ring(0.58, 0.6, -2.165, -2.16, copper, bevel=0.001)
group = "Stator"
for r in (4.33, 5.71):
    ring(r, r + 0.027, -0.825, -0.74, black, 24, 0.12, 0.004)
ring(5.51, 5.63, -0.52, -0.4, copper, 24, 0.18, 0.018)
group = "Penstock"
box((0, 3, -0.03), (26, 48, 0.06), water)
for x in (-2.95, 6.95):
    box((x, 1.95, 0.76), (1.6, 4.35, 1.7), wall, 0.1)
    box((x, 1.95, 1.65), (1.87, 4.56, 0.36), iron, 0.06)
for x in (-11, 11):
    box((x, 4, 7), (1, 44, 19), wall)
    for y in range(-14, 24, 4):
        box((x * 0.92, y, 7), (0.83, 0.56, 17), iron, 0.05)
        box((x * 0.86, y, 6), (0.6, 0.75, 1.45), silver, 0.06)
        box((x * 0.827, y, 6), (0.08, 0.38, 1.14), warm, 0.02)
        pipe((x * 0.91, y, 10), (x * 0.54, y, 14.4), 0.25, iron)
    for i in range(6):
        z = 2.4 + i * 1.05
        pipe((x * 0.83, -19, z), (x * 0.83, 24, z), 0.39, iron if i % 3 else copper, 48)

    for i in range(9):
        pipe((x * 0.87, -19, 8.9 + i * 0.19), (x * 0.87, 24, 8.9 + i * 0.19), 0.08, copper)
box((0, 22, 7), (24, 1, 18), wall)
for i in range(28):
    box((-10 + i * 0.74, 21.3, 7), (0.24, 0.34, 15), iron, 0.03)
for i in range(5):
    box((-7 + i * 3.5, 21, 6), (0.12, 0.12, 7), day)
for y in range(-16, 23, 4):
    box((0, y, 14.5), (22, 0.45, 0.8), iron, 0.04)
    for x in (-8, 0, 8):
        box((x, y + 2, 15), (4, 4, 0.4), black)
    for x in (-4, 4):
        box((x, y + 2, 15), (4, 4, 0.1), day)
        for i in range(5):
            box((x - 2 + i * 0.8, y + 2, 14.9), (0.065, 4, 0.16), iron)

repeat(
    "Pipe flanges",
    [
        ((x, y, 2.4 + i * 1.05), (0, 0, 0))
        for x in (-9.13, 9.13)
        for y in range(-14, 22, 4)
        for i in range(6)
    ],
)
pipe((0, 0, 0), (0, 0.17, 0), 0.46, silver, 32, 0.015)
for y in (-0.064, 0.16):
    pipe((0, y, 0), (0, y + 0.078, 0), 0.49, iron, 36, 0.009)
for i in range(12):
    a = tau * i / 12
    screw(0.445 * cos(a), -0.064, 0.445 * sin(a), 0.029)

repeat("Service valves", [((-8.46, y, 3.45), (0, 0, 0)) for y in range(-12, 19, 6)])
pipe((-0.4, 0, 0), (0.12, 0, 0), 0.16, iron)
pipe((0.12, 0, 0), (0.38, 0, 0), 0.052, silver)
for j in range(24):
    a, b = tau * j / 24, tau * (j + 1) / 24
    edge = (0.38, 0.28 * cos(a), 0.28 * sin(a))
    pipe(edge, (0.38, 0.28 * cos(b), 0.28 * sin(b)), 0.024, amber, 10)
    if not j % 6:
        pipe((0.38, 0, 0), edge, 0.019, amber, 10)
pipe((0.34, 0, 0), (0.43, 0, 0), 0.057, silver, 6)

repeat("Lamp cage", [((x, y, 1.85), (0, 0, 0)) for x in (-7.54, -4.46) for y in range(-14, 22, 4)])
for z in (-0.155, 0, 0.155):
    box((0, 0, z), (0.202, 0.208, 0.016), iron, 0.003)
for x in (-0.09, 0.09):
    for y in (-0.094, 0.094):
        pipe((x, y, -0.235), (x, y, 0.235), 0.009, black, 8)

repeat("Cable tray", [((-8.42, y, 7.99), (0, 0, 0)) for y in range(-16, 21, 4)])
for z in (0, 0.8):
    box((0, 2, z), (0.42, 4, 0.065), iron, 0.012)
for i in range(10):
    box((0.21, i * 0.4, 0.39), (0.065, 0.067, 0.83), silver, 0.008)


def cord(i, t):
    return (0.04, t, 0.22 + i * 0.119 - 0.138 * sin(pi * t / 4))


for i in range(5):
    for j in range(12):
        pipe(cord(i, j / 3), cord(i, (j + 1) / 3), 0.048, copper if i % 2 else black, 10)

group = "Access lock"
box((-6, 20, 5.65), (7, 0.5, 11.4), iron, 0.08)
for x in (-7.15, -4.85):
    box((x, 19.65, 3.35), (2.24, 0.3, 4.4), black, 0.06)
    for i in range(7):
        box((x, 19.48, 1.6 + i * 0.57), (2.17, 0.1, 0.51), iron, 0.02)
for x in (-8.55, -3.45):
    box((x, 19.4, 3.48), (0.27, 0.58, 4.76), amber, 0.02)
    box((x, 19.07, 3.55), (0.09, 0.1, 3.9), warm)
box((-6, 19.4, 6), (5.4, 0.75, 0.32), black, 0.04)
box((-6, 19, 6), (3.8, 0.12, 0.1), day)
for body, z, size in [("INDUCTION", 6.83, 0.56)]:
    font = bpy.data.curves.new(body, "FONT")
    font.body = body
    font.align_x = "CENTER"
    font.align_y = "CENTER"
    font.size = size
    font.space_character = 1.15
    font.extrude = 0.01
    font.materials.append(material(body, (0.7, 0.76, 0.82), glow=0.52))
    sign = bpy.data.objects.new(body, font)
    scene.collection.objects.link(sign)
    sign.location = (-6, 19.7, z)
    sign.rotation_euler.x = pi / 2
for y in (8, 14):
    for x in (-8.5, -3.5):
        box((x, y, 5), (0.27, 0.48, 11), iron, 0.03)
        pipe((x, y, 8.35), (-6, y, 10.85), 0.16, iron)
    box((-6, y, 10.35), (5, 0.5, 0.5), iron, 0.04)
    box((-6, y, 10.09), (2, 0.25, 0.04), day)

# Extruded centre lines from apps/desktop/icons/src/app-icon.svg.
# The fascia sits proud of the lock and stays stationary as the rotor turns.
group = "Millivolt enamel"
box((-6, 19.61, 8.62), (5.14, 0.12, 2.52), black, 0.05)
mark = material("Porcelain inlay", (0.05, 0.71, 1), glow=3)


def fascia(p):
    u, v = p
    return (-6 + (u - 130) * 0.022, 19.53, 8.62 + (129 - v) * 0.022)


def stroke(points):
    for p, q in pairwise(points):
        pipe(fascia(p), fascia(q), 0.17, mark, 16)


def arch(x, end):
    return [
        (x + 25.5 * cos(pi + end * i / 28), 117 + 25.5 * sin(pi + end * i / 28)) for i in range(29)
    ]


stroke([(48, 176), *arch(73.5, pi), (99, 176)])
stroke([*arch(124.5, pi - 0.44), (155.5, 124.5)])
stroke([(159.5, 134), (175.5, 171), (212, 83)])
pipe(fascia((175.5, 171)), fascia((175.5, 178)), 0.16, mark, 16)

group = "Service bridge"
repeat("Bridge span", [((0, y, 0), (0, 0, 0)) for y in range(-14, 22, 4)])
for j in range(4):
    y = j
    box((-6, y, 1.15), (3.36, 0.98, 0.17), iron, 0.024)
    for i in range(19):
        box((-7.35 + i * 0.15, y, 1.255), (0.015, 0.96, 0.012), iron)
    for i in range(12):
        box((-6, y - 0.44 + i * 0.08, 1.24), (2.77, 0.028, 0.023), iron, 0.004)
    for x in (-7.54, -4.46):
        box((x, y, 1.27), (0.1, 0.94, 0.06), amber, 0.008)
        if j % 2 == 0:
            box((x, y, 1.86), (0.095, 0.095, 1.25), iron, 0.014)
            box((x, y, 1.36), (0.19, 0.19, 0.23), silver, 0.014)
        if j % 4 == 0:
            box((x, y, 1.85), (0.16, 0.18, 0.46), warm, 0.025)
            for h in (1.59, 2.11):
                box((x, y, h), (0.22, 0.24, 0.085), black, 0.01)
            box((x, y, 0.45), (0.36, 0.44, 1.3), wall, 0.03)
group = "Handrails"
for x in (-7.54, -4.46):
    for h in (1.64, 2, 2.46):
        pipe((x, -15, h), (x, 22, h), 0.055 if h == 2.46 else 0.025, amber if h == 2.46 else silver)
    box((x, 3, 0.97), (0.27, 37, 0.23), black, 0.03)
    box((x, 3, 0.85), (0.23, 37, 0.034), blue)


def add(name, data, pos):
    obj = bpy.data.objects.new(name, data)
    scene.collection.objects.link(obj)
    obj.location = pos
    return obj


# No volume grids or image sequences. A moving noise field fades to zero
# inside each steam domain so its bounding box stays invisible.
def atmosphere(steam):
    mat = bpy.data.materials.new("Condensation" if steam else "Air")
    mat.use_nodes = True
    tree = mat.node_tree
    tree.nodes.remove(tree.nodes.get("Principled BSDF"))
    fog = tree.nodes.new("ShaderNodeVolumeScatter")
    fog.inputs["Color"].default_value = (0.73, 0.85, 1, 1)
    fog.inputs["Anisotropy"].default_value = 0.38
    fog.inputs["Density"].default_value = 0.006
    tree.links.new(fog.outputs[0], tree.nodes.get("Material Output").inputs["Volume"])
    if steam:
        coords = tree.nodes.new("ShaderNodeTexCoord")
        sphere = tree.nodes.new("ShaderNodeVectorMath")
        sphere.operation = "DISTANCE"
        sphere.inputs[1].default_value = (0.5, 0.5, 0.5)
        tree.links.new(coords.outputs["Generated"], sphere.inputs[0])
        fade = tree.nodes.new("ShaderNodeMapRange")
        fade.inputs[1].default_value = 0.13
        fade.inputs[2].default_value = 0.48
        fade.inputs[3].default_value = 1
        fade.inputs[4].default_value = 0
        tree.links.new(sphere.outputs["Value"], fade.inputs[0])
        drift = tree.nodes.new("ShaderNodeVectorMath")
        drift.operation = "ADD"
        drift.inputs[1].driver_add("default_value", 2).driver.expression = "-frame / 205"
        tree.links.new(coords.outputs["Generated"], drift.inputs[0])
        clouds = tree.nodes.new("ShaderNodeTexNoise")
        clouds.inputs["Scale"].default_value = 3.2
        clouds.inputs["Detail"].default_value = 4
        clouds.inputs["Distortion"].default_value = 0.46
        tree.links.new(drift.outputs[0], clouds.inputs[0])
        peaks = tree.nodes.new("ShaderNodeMapRange")
        peaks.inputs[1].default_value = 0.43
        peaks.inputs[2].default_value = 0.68
        peaks.inputs[4].default_value = 0.63
        tree.links.new(clouds.outputs["Fac"], peaks.inputs[0])
        density = tree.nodes.new("ShaderNodeMath")
        density.operation = "MULTIPLY"
        tree.links.new(peaks.outputs[0], density.inputs[0])
        tree.links.new(fade.outputs[0], density.inputs[1])
        tree.links.new(density.outputs[0], fog.inputs["Density"])
    return mat


# Sparse condensation droplets catch the light. Four shared drift speeds.
rng = Random(107)
mist = material("Spray", (0.62, 0.85, 0.98), glow=1.1)
for layer in range(4):
    group = f"Drift {layer}"
    for i in range(85):
        p = Vector((rng.uniform(-7, 7), rng.uniform(-7, 2), rng.uniform(0.5, 11)))
        size = rng.uniform(0.002, 0.011)
        pipe(p, p + Vector((0, 0, size * 1.25)), size, mist, 4)

group = "Air"
box((0, 2, 7.5), (21, 38, 15), atmosphere(False))
repeat(
    "Steam",
    [
        ((x, y, z), (0, 0, 0))
        for x, y, z in [(-7.96, -1, 4.7), (-7.96, 9, 4.7), (-2.58, -1.7, 0.67), (5, -1.7, 0.6)]
    ],
)
box((0, 0, 0), (2.3, 3.8, 3.05), atmosphere(True))

rotor = add("Rotor drive", None, center)
collections = {}

for (assembly, mat, radius), (vertices, polygons) in parts.items():
    mesh = bpy.data.meshes.new(assembly)
    mesh.from_pydata(vertices, [], polygons)
    bm = bmesh.new()
    bm.from_mesh(mesh)
    bmesh.ops.recalc_face_normals(bm, faces=list(bm.faces))
    bm.to_mesh(mesh)
    bm.free()
    mesh.materials.append(mat)
    for index, (pos, rotation) in enumerate(placements.get(assembly, [((0, 0, 0), (0, 0, 0))])):
        if index == 0:
            master = add(assembly + " | " + mat.name, mesh, pos)
            if radius:
                edge = master.modifiers.new("Edge highlights", "BEVEL")
                edge.width = radius
                edge.segments = 2 if radius < 0.02 else 3
                edge.harden_normals = True
            obj = master
        else:
            obj = master.copy()
            scene.collection.objects.link(obj)
        # Keep linked duplicates editable as named assemblies in the Outliner.
        family = assembly.split(" | ")[0]
        if family.startswith("Drift") or family in {"Steam", "Air"}:
            family = "Atmosphere"
        if family not in collections:
            collections[family] = bpy.data.collections.new(family)
            scene.collection.children.link(collections[family])
        collections[family].objects.link(obj)
        scene.collection.objects.unlink(obj)
        if assembly in {"Air", "Steam"}:
            obj.display_type = "WIRE"
        obj.rotation_euler = rotation
        obj.location = pos
        if assembly.startswith("Drift"):
            speed = 0.001 + int(assembly[-1]) * 0.0008
            obj.location.z = -0.4
            obj.keyframe_insert(data_path="location", frame=1)
            obj.location.z += 240 * speed
            obj.keyframe_insert(data_path="location", frame=241)
        if assembly.startswith("Rotor"):
            obj.parent = rotor
            obj.location -= center


def light(pos, target, power, color, size):
    lamp = bpy.data.lights.new("Softbox", "AREA")
    lamp.energy, lamp.color, lamp.size = power, color, size
    obj = add("Light", lamp, pos)
    obj.rotation_euler = (Vector(target) - obj.location).to_track_quat("-Z", "Y").to_euler()


for y in (-7, 4, 15):
    light((-4, y, 14), (0, y, 1), 1450, (0.59, 0.78, 1), 5)
light((8, -6, 9), center, 1050, (0.98, 0.63, 0.36), 4)
light((-6, -6, 5), center, 1950, (1, 0.55, 0.31), 3)
light((1, 2, 6), (1, -4, 6), 670, (0.02, 0.68, 1), 5)
light((-1, -2, 2), (1, 0, 7), 520, (0.03, 0.69, 1), 3)
for y in (-9, -1, 7, 15):
    light((-8, y, 5), (-10, y, 3), 340, (1, 0.39, 0.12), 2)
    light((-6, y, 2.3), (-6, y, 1), 22, (1, 0.45, 0.21), 1)

for y in (-7, -2, 4, 9):
    lamp = bpy.data.lights.new("Polar sun", "SPOT")
    lamp.energy = 36000
    lamp.color = (0.65, 0.81, 1)
    lamp.spot_size = 0.41
    lamp.spot_blend = 0.38
    lamp.shadow_soft_size = 0.17
    sun = add("Light shaft", lamp, (-4.3, y, 14.86))
    sun.rotation_euler = Vector((0.48, 0.07, -1)).to_track_quat("-Z", "Y").to_euler()
light((-7, -3, 6), (-7, 1, 3), 220, (0.3, 0.68, 1), 2)
light((1, -3, 3), (2, 0, 1), 220, (0.07, 0.75, 1), 2)

camera = add("Bridge approach", bpy.data.cameras.new("Cinema"), (0, 0, 0))
scene.camera = camera
camera.data.lens = 26
for f in range(1, 242, 5):
    t = (f - 1) / 240
    rotor.rotation_euler.y = -tau * 2 * t
    rotor.keyframe_insert(data_path="rotation_euler", frame=f)
    camera.location = (-5.31 + 0.64 * t, -17.35 + 10.35 * t, 3.45 + 1.13 * t)
    camera.rotation_euler = (
        (Vector((-0.34 + 2.5 * t, 0, 5.09)) - camera.location).to_track_quat("-Z", "Y").to_euler()
    )
    camera.keyframe_insert(data_path="location", frame=f)
    camera.keyframe_insert(data_path="rotation_euler", frame=f)
scene.frame_set(1)
for screen in bpy.data.screens:
    for area in screen.areas:
        if area.type == "VIEW_3D":
            area.spaces.active.region_3d.view_perspective = "CAMERA"
            area.spaces.active.overlay.show_overlays = False
            area.spaces.active.shading.color_type = "MATERIAL"
            area.spaces.active.shading.show_cavity = True
bpy.ops.wm.save_as_mainfile(filepath=str(OUT / "Induction Hall 02.blend"), compress=True)

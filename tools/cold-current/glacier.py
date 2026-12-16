"""Cold Current opening shot. Generate from factory startup in background Blender."""

from math import cos, exp, pi, sin, tau
from pathlib import Path
from random import Random

import bpy
from mathutils import Vector, noise

if not bpy.app.background:
    raise RuntimeError("Run as a background job to preserve your open scene.")
out = Path(__file__).resolve().parents[2] / "target" / "cold-current"
out.mkdir(exist_ok=True, parents=True)
bpy.ops.wm.read_factory_settings(use_empty=True)
bpy.context.preferences.filepaths.save_version = 0
s = bpy.context.scene
s.render.engine = "CYCLES"
s.cycles.device = "CPU"
s.cycles.samples = 32
s.cycles.max_bounces = 5
s.cycles.use_denoising = True
s.render.resolution_x, s.render.resolution_y = 1600, 900
s.render.resolution_percentage = 100
s.render.fps = 30
s.frame_end = 240
s.render.filepath = str(out / "glacier-")
s.view_settings.look = "AgX - Medium High Contrast"
s.view_settings.exposure = -0.46
rng = Random(107)
joining = globals().get("join_hall", False)
exterior = bpy.data.collections.new("Glacier Station")
s.collection.children.link(exterior)
destination = exterior


def add(name, data, pos=(0, 0, 0), parent=None):
    obj = bpy.data.objects.new(name, data)
    destination.objects.link(obj)
    obj.parent = parent
    obj.location = pos
    return obj


def aim(obj, target):
    obj.rotation_euler = (Vector(target) - obj.location).to_track_quat("-Z", "Y").to_euler()


def material(name, color, metal=0, rough=0.4, light=0, bump=0):
    m = bpy.data.materials.new(name)
    m.diffuse_color = (*color, 1)
    m.use_nodes = True
    t = m.node_tree
    bs = t.nodes.get("Principled BSDF")
    bs.inputs["Base Color"].default_value = (*color, 1)
    bs.inputs["Metallic"].default_value = metal
    bs.inputs["Roughness"].default_value = rough
    if light:
        bs.inputs["Emission Color"].default_value = (*color, 1)
        bs.inputs["Emission Strength"].default_value = light
    if bump:
        n = t.nodes.new("ShaderNodeTexNoise")
        n.inputs["Scale"].default_value = 2.3
        n.inputs["Detail"].default_value = 7
        n.inputs["Roughness"].default_value = 0.73
        tex = t.nodes.new("ShaderNodeTexCoord")
        t.links.new(tex.outputs["Object"], n.inputs[0])
        b = t.nodes.new("ShaderNodeBump")
        b.inputs["Distance"].default_value = bump
        t.links.new(n.outputs[0], b.inputs["Height"])
        t.links.new(b.outputs[0], bs.inputs["Normal"])
    return m


snow = material("Wind pack", (0.72, 0.82, 1), rough=0.7, bump=0.07)
rock = material("Basalt", (0.075, 0.088, 0.12), bump=0.27)
ice = material("Glacial blue", (0.14, 0.41, 0.61), rough=0.35, bump=0.36)
ceramic = material("Porcelain panels", (0.78, 0.83, 0.94), 0.28, 0.29, bump=0.013)
steel = material("Brushed trusses", (0.24, 0.29, 0.35), 0.81, 0.27, bump=0.01)
slate = material("Graphite", (0.026, 0.043, 0.074), 0.54, 0.34, bump=0.012)
glass = material("Solar glass", (0.018, 0.083, 0.15), 0.79, 0.185)
gold = material("Guide lights", (1, 0.4, 0.085), light=9)
cyan = material("Transfer", (0.018, 0.73, 1), light=7)
yellow = material("Safety paint", (0.95, 0.29, 0.04), 0.26)

# Mesh templates share data across repeating bays, railings and turbines.
templates = {}


def mesh(name, verts, faces, mat, p=(0, 0, 0), bevel=0, parent=None):
    if name not in templates:
        data = bpy.data.meshes.new(name)
        data.from_pydata(verts, [], faces)
        data.materials.append(mat)
        templates[name] = data
    obj = add(name, templates[name], p, parent)
    if bevel:
        edge = obj.modifiers.new("Edge highlights", "BEVEL")
        edge.width = bevel
        edge.segments = 2
        edge.harden_normals = True
    return obj


def prism(points):
    n = len(points) // 2
    return [tuple(reversed(range(n))), tuple(range(n, 2 * n))] + [
        (i, (i + 1) % n, (i + 1) % n + n, i + n) for i in range(n)
    ]


def box(p, d, mat, bevel=0.015):
    x, y, z = (v / 2 for v in d)
    verts = [(i * x, j * y, h) for h in (-z, z) for i, j in [(-1, -1), (1, -1), (1, 1), (-1, 1)]]
    return mesh(f"{mat.name} {d}", verts, prism(verts), mat, p, bevel)


def split_box(p, d, mat, bevel=0.015):
    """Leave a real opening through the station wall for the pressure lock."""
    x, y, z = p
    if not joining:
        box(p, d, mat, bevel)
        return
    for left, right in [(x - d[0] / 2, -8.14), (-3.86, x + d[0] / 2)]:
        box(((left + right) / 2, y, z), (right - left, d[1], d[2]), mat, bevel)


def tube(a, b, r, mat, end=None, parent=None):
    axis = Vector(b) - Vector(a)
    n = 24 if r > 0.1 else 10
    verts = [
        (rad * cos(i * tau / n), rad * sin(i * tau / n), h)
        for h, rad in [(0, r), (axis.length, end or r)]
        for i in range(n)
    ]
    obj = mesh(
        f"{mat.name} D{r} {end} L{axis.length:.3f}", verts, prism(verts), mat, a, parent=parent
    )
    obj.rotation_euler = axis.to_track_quat("Z", "Y").to_euler()
    return obj


# Blend snow across slopes in the shader. Break up the snowline with two
# noise scales so the pattern is independent of the triangulation.
def alpine_finish(name, dark, bright, threshold):
    mat = material(name, dark, rough=0.63, bump=0.19)
    t = mat.node_tree
    bs = t.nodes.get("Principled BSDF")
    slopes = t.nodes.new("ShaderNodeSeparateXYZ")
    geo = t.nodes.new("ShaderNodeNewGeometry")
    t.links.new(geo.outputs["Normal"], slopes.inputs[0])
    factor = slopes.outputs[2]
    for scale, amplitude in [(0.5, 0.8), (3, 0.43)]:
        n = t.nodes.new("ShaderNodeTexNoise")
        n.inputs["Scale"].default_value = scale
        n.inputs["Detail"].default_value = 6
        n.inputs["Roughness"].default_value = 0.77
        t.links.new(geo.outputs["Position"], n.inputs[0])
        weighted = t.nodes.new("ShaderNodeMath")
        weighted.operation = "MULTIPLY_ADD"
        weighted.inputs[1].default_value = amplitude
        t.links.new(n.outputs[0], weighted.inputs[0])
        t.links.new(factor, weighted.inputs[2])
        factor = weighted.outputs[0]
    shift = t.nodes.new("ShaderNodeMath")
    shift.operation = "SUBTRACT"
    shift.inputs[1].default_value = 0.315
    t.links.new(factor, shift.inputs[0])
    factor = shift.outputs[0]
    ramp = t.nodes.new("ShaderNodeValToRGB")
    low, high = ramp.color_ramp.elements
    low.position, high.position = threshold - 0.07, threshold + 0.07
    low.color = (*dark, 1)
    high.color = (*bright, 1)
    t.links.new(factor, ramp.inputs[0])
    t.links.new(ramp.outputs[0], bs.inputs["Base Color"])
    return mat


mountain = alpine_finish("Scree", (0.043, 0.069, 0.125), (0.69, 0.78, 0.96), 0.815)
glacier_mat = alpine_finish("Fissures", (0.045, 0.25, 0.43), (0.63, 0.82, 1), 0.92)


# Alpine skyline. Height and slope decide which faces hold snow.
def relief(name, nx, ny, sample, base):
    verts = [sample(i / nx, j / ny) for j in range(ny + 1) for i in range(nx + 1)]
    faces = []
    for j in range(ny):
        for i in range(nx):
            k = j * (nx + 1) + i
            faces.append((k, k + 1, k + nx + 2, k + nx + 1))
    obj = mesh(name, verts, faces, base)
    for face in obj.data.polygons:
        face.use_smooth = True


def ridges(u, v):
    x, y = u * 410 - 175, v * 176 + 32
    h = noise.ridged_multi_fractal((x / 59, y / 68, 4.7), 0.91, 2.1, 7, 1, 2.1)
    valley = exp(-(((x - 0.51 * y) / 45) ** 2))
    spurs = noise.ridged_multi_fractal((x / 13, y / 19, 1.72), 0.87, 2, 5, 1, 1.8)
    return (x, y, -30 + min(v * 4, 1) * (16 + 34 * h * (1 - 0.89 * valley) + v * 10 + 4.8 * spurs))


def glacier(u, v):
    x, y = 240 * u - 50, 155 * v - 58
    a = noise.fractal((x / 11, y / 14, 0.7), 0.78, 2, 6)
    return (
        x,
        y,
        -17 + 1.9 * a + 1.5 * sin(0.07 * x + 0.056 * y) + 0.45 * sin(x * 2 + y * 0.68 + 3 * a),
    )


def cliff(u, v):
    y = v * 85 - 47
    t = u * 1.65
    a = noise.fractal((u * 4, y / 7, 0.2), 0.73, 2, 6)
    return (2.5 + 6 * sin(t) + a * 1.38, y, -2.2 - 26 * (1 - cos(t)) + a * 1.6)


relief("North face", 320, 132, ridges, mountain)
relief("Icefall", 120, 70, glacier, glacier_mat)
relief("Promontory", 26, 96, cliff, mountain)


# Glacial tongue at the bottom of the gorge. Repeated, pitched seracs
# split off along a curved front. A little snow remains on each cap.
def serac(index):
    vertices = []
    faces = []
    sides = 9
    for ring in range(7):
        t = ring / 6
        for k in range(sides):
            a = tau * k / sides
            r = (1 - 0.42 * t * t) * rng.uniform(0.8, 1.3)
            vertices.append((r * cos(a) + 0.21 * t, r * sin(a), t + rng.uniform(-0.045, 0.045)))
            if ring:
                i = ring * sides + k
                j = ring * sides + (k + 1) % sides
                faces.extend([(i - sides, j - sides, j), (i - sides, j, i)])
    vertices.append((0, 0, 1.04))
    for k in range(sides):
        faces.append((6 * sides + k, 6 * sides + (k + 1) % sides, len(vertices) - 1))
    obj = mesh(f"Rift {index}", vertices, faces, ice)
    obj.data.materials.append(snow)
    for face in obj.data.polygons[-sides:]:
        face.material_index = 1
    return obj


shards = [serac(i) for i in range(8)]
for i in range(300):
    obj = shards[i] if i < len(shards) else add("Ice shelf", rng.choice(shards).data)
    x = rng.uniform(8, 52)
    y = rng.uniform(-6, 19) + 4 * sin(0.2 * x)
    obj.location = (x, y, -19)
    obj.scale = (rng.uniform(0.6, 2.1), rng.uniform(1, 2.8), rng.uniform(6, 10.7) + 0.21 * y)
    obj.rotation_euler = (rng.uniform(-0.24, 0.24), rng.uniform(-0.28, 0.28), rng.uniform(0, tau))

# Powerhouse shell and terraced observation gallery.
box((-10, 15, -11), (31, 31, 20), rock, 0.6)
box((-7, 12, -2), (28, 26, 4), slate, 0.24)
split_box((-6, 12, 4), (23, 22, 8), slate, 0.2)
for z in (0.45, 4.3, 8.2):
    (split_box if z < 5 else box)((-5, 11, z), (25, 23, 0.66), ceramic, 0.13)
    (split_box if z < 5 else box)((-5, 11, z + 0.37), (24.8, 22.9, 0.09), snow)
    (split_box if z < 5 else box)((-5, 11, z - 0.38), (24.4, 22.5, 0.15), steel)
for z in (2.35, 6.21):
    for i in range(14):
        x = -16.6 + i * 1.72
        if joining and z < 4 and -9 < x < -3:
            continue
        box((x, 0.75, z), (1.67, 0.18, 3.21), glass)
        box((x - 0.849, 0.58, z), (0.095, 0.36, 3.38), steel)
        if i % 3 != 1:
            box((x, 0.63, z + 1.23), (1.13, 0.14, 0.044), gold)
    for i in range(12):
        box((6.66, 1.52 + i * 1.78, z), (0.26, 1.74, 3.24), glass)
        box((6.82, 0.64 + i * 1.78, z), (0.33, 0.096, 3.32), steel)

# Cantilevered white fins flank the glazed corner.
for x in (-16, -10, -1, 6.4):
    outline = [
        (0.5, 0.2),
        (-0.38, 0.2),
        (-0.38, 4.1),
        (-3.7, 8.85),
        (-3.7, 9.3),
        (8, 9.3),
        (8, 8.18),
        (-1.86, 8.18),
        (0.5, 4.53),
    ]
    verts = [(dx, y, z) for dx in (-0.43, 0.43) for y, z in reversed(outline)]
    mesh("Buttress", verts, prism(verts), ceramic, (x, 0, 0), 0.078)
    tube((x, -0.44, 4.15), (x, -3.69, 8.83), 0.041, steel)
box((-4.8, 1, 9.17), (22.55, 9.57, 0.26), ceramic, 0.086)
box((-4.8, 1, 9.35), (22.46, 9.49, 0.12), snow, 0.056)
for i in range(18):
    box((-15.5 + i * 1.25, -2, 9), (0.093, 3.32, 0.19), steel)
box((-4.8, -3.68, 8.974), (22.33, 0.06, 0.073), gold)

# Lock and insulated bus lines.
split_box((-6, -0.93, 2.87), (6, 3.5, 5.6), steel, 0.14)
split_box((-6, -2.64, 2.84), (5.63, 0.43, 5.08), slate, 0.09)
panels = {x: bpy.data.collections.new("Outer panel") for x in (-7.03, -4.97)}
for panel in panels.values():
    exterior.children.link(panel)
for x in (-7.03, -4.97):
    destination = panels[x]
    box((x, -2.89, 2.61), (2.01, 0.22, 3.95), steel, 0.045)
    for i in range(6):
        box((x, -3, 1.15 + 0.52 * i), (1.86, 0.09, 0.43), slate, 0.017)
destination = exterior
for x in (-8.23, -3.77):
    box((x, -2.98, 2.72), (0.083, 0.1, 3.89), cyan)
box((-6, -2.96, 4.78), (4.5, 0.12, 0.068), gold)
for i in range(3):
    x = -1.87 - 0.48 * i
    z = 5.03 + 0.54 * i
    for a, b in [
        ((x, -0.37, 0.59), (x, -0.37, z - 0.4)),
        ((x, -0.37, z - 0.4), (x + 0.4, -0.37, z)),
        ((x + 0.4, -0.37, z), (4 + i * 0.52, -0.37, z)),
    ]:
        tube(a, b, 0.204, steel)
        tube(Vector(a) + Vector((0, -0.197, 0)), Vector(b) + Vector((0, -0.197, 0)), 0.033, cyan)
    for j in range(5):
        tube((x, -0.37, 0.86 + j * 0.83), (x, -0.37, 0.98 + j * 0.83), 0.23, slate)
    tube((4 + i * 0.52, -0.37, z), (4 + i * 0.52, 0.88, z), 0.204, steel)


# An inset at the lift, roof radio array, service grilles and a second
# gallery around the cliff give the viewer familiar scale references.
def label(body, x, y, z, size, mat):
    data = bpy.data.curves.new(body, "FONT")
    data.body = body
    data.align_x = data.align_y = "CENTER"
    data.size = size
    data.space_character = 1.14
    data.extrude = 0.008
    data.materials.append(mat)
    obj = add(body, data, (x, y, z))
    obj.rotation_euler.x = pi / 2


ink = material("Enamel lettering", (0.75, 0.86, 0.98), light=0.72)
box((-6, -3.02, 5.18), (5.4, 0.22, 0.59), slate, 0.06)
label("GLACIER   /   07", -6, -3.14, 5.19, 0.315, ink)
for x in (-7.03, -4.97):
    destination = panels[x]
    box((x, -3.07, 3.54), (1.54, 0.085, 0.38), steel, 0.05)
    box((x, -3.118, 3.54), (1.43, 0.05, 0.273), glass, 0.035)
    box((x, -3.048, 1.04), (1.8, 0.052, 0.09), yellow)
    for k in range(8):
        box(
            (x - 0.69 + 0.19 * k, -3.085, 1.04), (0.082, 0.023, 0.124), slate, 0.002
        ).rotation_euler.y = 0.52
    for side in (-1, 1):
        for z in (1.4, 2.1, 2.8, 4.12):
            tube((x + side * 0.87, -3.05, z), (x + side * 0.87, -3.091, z), 0.034, steel)
destination = exterior
for x in (-8.58, -3.42):
    box((x, -3, 2.68), (0.3, 0.28, 4.46), slate)
    for i in range(19):
        box((x, -3.155, 1 + i * 0.192), (0.22, 0.04, 0.05), steel)
    box((x, -3.165, 4.51), (0.193, 0.057, 0.14), gold)
box((-4, -3.11, 2.26), (0.264, 0.2, 0.48), slate, 0.035)
box((-4, -3.213, 2.3), (0.174, 0.012, 0.21), cyan)
for x in (-14, -11, -4):
    tube((x, 2, 9.33), (x, 2, 12.7), 0.12, steel, 0.067)
    tube((x, 2, 12.7), (x, 2, 13.7), 0.031, slate)
    for z in (10, 11.38, 12.32):
        tube((x - 0.48, 2, z), (x + 0.48, 2, z), 0.04, steel)
    tube((x, 2, 13.7), (x, 2, 13.84), 0.063, gold)
for x in (2, 4, 5.7):
    box((x, 3.4, 9.93), (1.38, 2, 1.06), steel, 0.064)
    box((x, 3.4, 10.48), (1.46, 2.11, 0.127), snow, 0.046)
    for j in range(7):
        box((x, 2.393, 9.57 + j * 0.117), (1.16, 0.024, 0.062), slate, 0.003)
for i in range(21):
    box((-15 + i, 0, 9.94), (0.041, 0.041, 1.05), steel, 0)
for z in (9.94, 10.45):
    tube((-15, 0, z), (5, 0, z), 0.029, steel)
for i in range(11):
    x = -15.3 + i * 2.08
    box((x, -1.06, -2.14), (1.97, 0.31, 3.35), steel, 0.046)
    box((x, -1.24, -2.14), (1.74, 0.19, 2.98), slate)
    for j in range(11):
        box((x, -1.38, -3.4 + j * 0.253), (1.67, 0.27, 0.078), steel, 0.008).rotation_euler.x = -0.3
    box((x, -1.45, -0.66), (0.87, 0.093, 0.069), gold)
for i in range(8):
    y = 0.47 + i * 2.8
    box((7, y, -1.84), (0.36, 2.68, 3.19), steel, 0.052)
    tube((7.25, y - 1.21, -0.37), (7.25, y + 1.21, -3.4), 0.123, slate)
    tube((7.25, y + 1.21, -0.37), (7.25, y - 1.21, -3.4), 0.123, slate)
    box((7.21, y, -0.47), (0.14, 1.3, 0.063), gold)
for z in (0.09, 0.28):
    tube((-16, -1.28, z), (6.8, -1.28, z), 0.092, steel)
for i in range(6):
    x = 1.54 + i * 0.74
    box((x, 0.28, 2.25), (0.054, 0.39, 3.17), steel)
    box((x, 0.076, 2.65), (0.022, 0.032, 1.6), gold)
box((3.13, -0.65, 4.24), (5.65, 0.45, 0.65), slate, 0.04)
label("C O L D    C U R R E N T", 3.13, -0.89, 4.23, 0.32, ink)


# Maintenance walk along the glass facade, with a snow lip, downlights
# and triangular brackets. The small repeats reuse the same mesh data.
for i in range(10):
    x = 7.6
    y = 0.42 + i * 2.15
    box((x, y, 0.61), (1.72, 2.14, 0.23), steel)
    box((8.32, y, 0.754), (0.28, 2.13, 0.084), snow)
    box((8.27, y, 1.3), (0.064, 0.064, 1.26), slate)
    tube((6.95, y, -0.97), (8.27, y, 0.51), 0.091, steel)
    box((8.46, y, 0.56), (0.048, 0.64, 0.04), gold)
for z in (1.13, 1.53, 1.91):
    tube((8.27, -0.63, z), (8.27, 20.87, z), 0.033, steel)
for x in (-15.4, -12.1, -2.81, 2.3, 5.63):
    for z in (6.6, 7.49):
        box((x, 0.39, z), (0.082, 0.42, 0.08), steel)
    box((x, 0.18, 7.03), (0.05, 0.074, 1.15), cyan)
for x in (-9.95, 6.38):
    for level in range(9):
        z = 0.57 + level * 0.38
        box((x, -0.4, z), (0.58, 0.062, 0.28), slate)
        box((x, -0.44, z), (0.39, 0.012, 0.048), gold if level % 4 == 0 else steel)
for j in range(2):
    x = -12.65 + j * 4.8
    for level in range(13):
        box((x, -0.21, 6 + level * 0.18), (1.84, 0.49, 0.082), steel).rotation_euler.x = -0.38
# Low sidelight brings out the snow on the bridge without flattening the windows.
rim = bpy.data.lights.new("Ice bounce", "AREA")
rim.energy = 1850
rim.color = (0.39, 0.62, 1)
rim.size = 9
aim(add("Ice bounce", rim, (10, -9, 4)), (1, 1, 3))


# Turbines with swept aerofoil sections and a shared mesh.
def blade():
    verts = []
    faces = []
    for i in range(41):
        u = i / 40
        a = 1.48 * (u - 0.5)
        radius = 0.25 + 1.93 * sin(pi * u) ** 0.52
        for j in range(12):
            b = tau * j / 12
            x = radius + 0.103 * sin(b)
            y = 0.39 * cos(b)
            verts.append((x * cos(a) - y * sin(a), x * sin(a) + y * cos(a), u * 6.9))
            if i:
                k = i * 12 + j
                h = i * 12 + (j + 1) % 12
                faces.append((k - 12, h - 12, h, k))
    faces.extend([tuple(reversed(range(12))), tuple(range(480, 492))])
    return verts, faces


foil = blade()
for i in range(6):
    x, y = -12.6 - i * 5.7, -5 - i * 0.55
    box((x, y, -10.62), (5.72, 6, 22), slate, 0.06)
    box((x, y, 0.38), (5.72, 6, 0.2), snow)
    for j in range(5):
        box((x - 2.28 + 1.14 * j, y - 3, -1.62), (1.04, 0.26, 3.55), steel, 0.04)
        box((x - 2.28 + 1.14 * j, y - 3.15, -1.62), (0.94, 0.07, 3.45), slate, 0.02)
    tube((x, y, 0.42), (x, y, 6.85), 1.25, steel, 0.57)
    for z, r, mat in [
        (1, 1.34, slate),
        (1.2, 1.33, cyan),
        (1.38, 1.31, slate),
        (6.4, 0.74, slate),
        (6.6, 0.72, cyan),
    ]:
        tube((x, y, z), (x, y, z + 0.155), r, mat)
    rotor = add("Wind rotor", None, (x, y, 6.95))
    tube((0, 0, -0.17), (0, 0, 7.26), 0.246, steel, 0.14, rotor)
    tube((0, 0, 7.25), (0, 0, 7.4), 0.089, gold, parent=rotor)
    for j in range(3):
        part = mesh("Helical blade", *foil, ceramic, parent=rotor)
        part.rotation_euler.z = tau * j / 3
        for face in part.data.polygons:
            face.use_smooth = True
    for frame in range(1, 242, 10):
        rotor.rotation_euler.z = tau * ((frame - 1) / 120 + i / 7)
        rotor.keyframe_insert(data_path="rotation_euler", frame=frame)

# Heated bridge deck with grated side strips, snow banks and lamps.
for j in range(19):
    y = -4 - j * 2
    box((-6, y, 0.38), (4.5, 1.987, 0.44), slate, 0.044)
    box((-6, y, 0.614), (2.7, 1.978, 0.03), steel, 0.008)
    for k in range(8):
        box((-6, y - 0.9 + 0.25 * k, 0.633), (2.68, 0.016, 0.009), slate, 0)
    for x in (-7.16, -4.84):
        for dy in (-0.81, 0.81):
            tube((x, y + dy, 0.63), (x, y + dy, 0.64), 0.034, slate)
    for sign in (-1, 1):
        x = -6 + sign * 2.08
        box((x, y, 0.635), (0.29, 1.96, 0.122), snow, 0.044)
        box((x - 0.61 * sign, y, 0.626), (0.057, 1.984, 0.025), yellow)
        for k in range(17):
            box((x - 0.39 * sign, y - 0.94 + k * 0.116, 0.61), (0.43, 0.043, 0.037), steel, 0)
        box((x, y, 1.15), (0.105, 0.105, 1.25), steel)
        if j % 2 == 0:
            box((x, y, 1.25), (0.16, 0.18, 0.49), gold)
            for z in (1.13, 1.25, 1.37):
                box((x, y, z), (0.202, 0.208, 0.016), steel)
            for z in (0.98, 1.52):
                box((x, y, z), (0.23, 0.24, 0.057), slate)
        if j % 3 == 0:
            tube((x, y, 0.28), (x, y, -21), 0.34, slate)
            tube((x, y, -3), (x, y - 2.8, 0.22), 0.165, steel)
for x in (-8.08, -3.92):
    for z in (1, 1.43, 1.77):
        tube((x, -41, z), (x, -2.7, z), 0.052, steel)
    tube((x, -41, 1.82), (x, -2.7, 1.82), 0.037, snow)

# Dawn lighting and aerial perspective.
s.world = bpy.data.worlds.new("Polar dawn")
s.world.use_nodes = True
tree = s.world.node_tree
sky = tree.nodes.new("ShaderNodeTexSky")
sky.sky_type = "SINGLE_SCATTERING"
sky.sun_elevation = 0.121
sky.sun_rotation = 0.24
sky.sun_size = 0.025
# Tint camera rays separately so the sunset retains colour behind the
# peaks without tinting the diffuse light on the snow.
direction = tree.nodes.new("ShaderNodeTexCoord")
split = tree.nodes.new("ShaderNodeSeparateXYZ")
tree.links.new(direction.outputs["Generated"], split.inputs[0])
ramp = tree.nodes.new("ShaderNodeValToRGB")
ramp.color_ramp.elements[0].color = (1, 0.29, 0.12, 1)
ramp.color_ramp.elements[1].color = (0.055, 0.16, 0.4, 1)
for level, color in [
    (0.11, (1, 0.32, 0.19, 1)),
    (0.2, (0.54, 0.19, 0.36, 1)),
    (0.32, (0.048, 0.19, 0.6, 1)),
]:
    ramp.color_ramp.elements.new(level).color = color
tree.links.new(split.outputs[2], ramp.inputs[0])
tint = tree.nodes.new("ShaderNodeMixRGB")
tint.blend_type = "MULTIPLY"
tint.inputs[0].default_value = 1
tree.links.new(sky.outputs[0], tint.inputs[1])
tree.links.new(ramp.outputs[0], tint.inputs[2])
visible = tree.nodes.new("ShaderNodeMixRGB")
rays = tree.nodes.new("ShaderNodeLightPath")
tree.links.new(rays.outputs["Is Camera Ray"], visible.inputs[0])
tree.links.new(sky.outputs[0], visible.inputs[1])
# Thin, streaked high clouds above the mountain crest.
scale = tree.nodes.new("ShaderNodeVectorMath")
scale.operation = "MULTIPLY"
scale.inputs[1].default_value = (2, 2, 16)
tree.links.new(direction.outputs["Generated"], scale.inputs[0])
wisps = tree.nodes.new("ShaderNodeTexNoise")
wisps.inputs["Scale"].default_value = 1.85
wisps.inputs["Detail"].default_value = 8
wisps.inputs["Distortion"].default_value = 0.32
tree.links.new(scale.outputs[0], wisps.inputs[0])
contrast = tree.nodes.new("ShaderNodeMapRange")
contrast.inputs[1].default_value = 0.42
contrast.inputs[2].default_value = 0.74
contrast.inputs[4].default_value = 0.84
tree.links.new(wisps.outputs[0], contrast.inputs[0])
cloud = tree.nodes.new("ShaderNodeMixRGB")
cloud.inputs[2].default_value = (3.8, 1.3, 1.08, 1)
tree.links.new(contrast.outputs[0], cloud.inputs[0])
tree.links.new(tint.outputs[0], cloud.inputs[1])
tree.links.new(cloud.outputs[0], visible.inputs[2])
tree.links.new(visible.outputs[0], tree.nodes.get("Background").inputs[0])
tree.nodes.get("Background").inputs[1].default_value = 0.3
sky.altitude = 1750
sky.air_density = 1.2

sun = bpy.data.lights.new("Morning", "SUN")
sun.energy = 5.2
sun.angle = 0.025
sun.color = (1, 0.55, 0.3)
aim(add("Morning", sun, (60, 120, 21)), (0, 0, 0))
for x, y, z in [(-6, -4, 4.7), (-8, -11, 2), (-4, -15, 2), (4, -1, 7)]:
    lt = bpy.data.lights.new("Sconce", "AREA")
    lt.energy = 120
    lt.color = (1, 0.45, 0.16)
    lt.size = 2
    add("Sconce", lt, (x, y, z))

mist = bpy.data.materials.new("Distance haze")
mist.use_nodes = True
tree = mist.node_tree
tree.nodes.remove(tree.nodes.get("Principled BSDF"))
scatter = tree.nodes.new("ShaderNodeVolumeScatter")
scatter.inputs["Density"].default_value = 0.002
scatter.inputs["Color"].default_value = (0.33, 0.51, 0.92, 1)
scatter.inputs["Anisotropy"].default_value = 0.29
tree.links.new(scatter.outputs[0], tree.nodes.get("Material Output").inputs["Volume"])
box((30, 104, 15), (500, 290, 240), mist, 0).display_type = "WIRE"

# Crosswind carries crystalline grains across the bridge. Each layer has
# a different phase and speed. There is no simulation cache to distribute.
flake = material("Spindrift", (0.78, 0.89, 1), light=1.35)
for layer in range(5):
    verts = []
    faces = []
    for i in range(220):
        x, y, z = rng.uniform(-25, 13), rng.uniform(-28, 3), rng.uniform(0.8, 14)
        r = rng.uniform(0.004, 0.019)
        k = len(verts)
        verts.extend([(x - r, y, z), (x + r, y, z), (x, y + r, z + r), (x, y - r, z + r)])
        faces.extend(
            [(k, k + 1, k + 2), (k, k + 3, k + 1), (k, k + 2, k + 3), (k + 1, k + 3, k + 2)]
        )
    obj = mesh(f"Flurry {layer}", verts, faces, flake)
    for frame in range(1, 242, 10):
        u = (frame - 1) / 240
        obj.location = (
            u * (6 + layer * 2),
            sin(tau * u + layer),
            0.47 * sin(tau * u + layer) - u * 2,
        )
        obj.keyframe_insert(data_path="location", frame=frame)

destination = s.collection
camera = add("Approach", bpy.data.cameras.new("Survey"))
s.camera = camera
camera.data.lens = 24
camera.data.clip_end = 800
for frame in range(1, 242, 5):
    u = (frame - 1) / 240
    camera.location = (9.2 - 15.2 * (1 - (1 - u) ** 1.65), -33 + 21 * u, 6.1 - 3.65 * u)
    aim(camera, (-0.47 - 5.53 * u, 0, 5.28 - 2.4 * u))
    camera.keyframe_insert(data_path="location", frame=frame)
    camera.keyframe_insert(data_path="rotation_euler", frame=frame)
s.frame_set(1)
for screen in bpy.data.screens:
    for area in screen.areas:
        if area.type == "VIEW_3D":
            area.spaces.active.region_3d.view_perspective = "CAMERA"
            area.spaces.active.overlay.show_overlays = False
            area.spaces.active.shading.color_type = "MATERIAL"
if not joining:
    bpy.ops.wm.save_as_mainfile(filepath=str(out / "Glacier Station 02.blend"), compress=True)

"""Bake Cold Current 01 for the wgpu renderer.

The compressed stream contains four counts, 16-byte draw records, 24-byte
vertices, u32 indices, 64-byte instances, then 960 camera and motion palettes.
Matrices are column-major. No external files or Blender code are loaded by Rust.
"""

import zlib
from collections import defaultdict
from pathlib import Path
from struct import pack

import bpy
from mathutils import Matrix

scene = bpy.context.scene
if scene.get("cold_current_shot") != "passage" or scene.frame_end != 480:
    raise ValueError("Open Cold Current 01.blend")
out = Path(__file__).resolve().parents[2] / "target" / "cold-current" / "passage.ccz"
vertices = bytearray()
indices = bytearray()
batches = defaultdict(list)
geometry = {}
motions = {}
identity = Matrix.Identity(4)


def mat4(m):
    return pack("<16f", *(v for col in m.col for v in col))


def surface(mat):
    bs = mat.node_tree.nodes.get("Principled BSDF")
    if not bs:
        return None  # Volume domains are handled separately by the shader.

    def byte(value):
        return min(255, max(0, round(value * 255)))

    kind = {"Scree": 1, "Fissures": 2, "Coolant": 3, "Solar glass": 4, "Enamelled copper": 5}.get(
        mat.name, 0
    )
    return bytes(
        [
            *(byte(v) for v in mat.diffuse_color[:3]),
            255,
            byte(bs.inputs["Metallic"].default_value),
            byte(bs.inputs["Roughness"].default_value),
            byte(bs.inputs["Emission Strength"].default_value / 10),
            kind,
        ]
    )


def bake(obj):
    mesh = obj.to_mesh()
    try:
        surfaces = [surface(m) for m in mesh.materials]
        if not any(surfaces):
            return None
        mesh.calc_loop_triangles()
        coords = [tuple(v.co) for v in mesh.vertices]
        normals = [tuple(n.vector) for n in mesh.corner_normals]
        loops = [l.vertex_index for l in mesh.loops]
        lookup = {}
        first = len(indices) // 4
        for tri in mesh.loop_triangles:
            params = surfaces[tri.material_index]
            if params is None:
                continue
            for k in tri.loops:
                v = (
                    pack("<3f4b", *coords[loops[k]], *(round(c * 127) for c in normals[k]), 0)
                    + params
                )
                if v not in lookup:
                    lookup[v] = len(vertices) // 24
                    vertices.extend(v)
                indices.extend(pack("<I", lookup[v]))
        return first, len(indices) // 4 - first
    finally:
        obj.to_mesh_clear()


def instance_data(obj, world):
    root = obj
    while root.parent:
        root = root.parent
    slot = 0
    if root.animation_data:
        # Keep the animated parent's pivot in world space, even for nested
        # instances whose collection has been moved into the combined shot.
        name = root.name
        if name not in motions:
            offset = world @ obj.matrix_world.inverted()
            motions[name] = (
                len(motions) + 1,
                root.original,
                offset,
                (offset @ root.matrix_world).inverted(),
            )
        slot = motions[name][0]
    transform = world.copy()
    transform[3][3] = slot
    return mat4(transform)


for frame, region in [(1, "Outside"), (300, "Inside")]:
    scene.frame_set(frame)
    deps = bpy.context.evaluated_depsgraph_get()
    for item in deps.object_instances:
        obj = item.object
        if obj.type not in {"MESH", "FONT"} or obj.hide_render:
            continue
        owner = item.parent.name if item.parent else None
        if owner not in (None, region) or (owner is None and frame != 1):
            continue
        # Repeated objects share a template unless their bevel differs.
        bevels = tuple((m.width, m.segments) for m in obj.modifiers if m.type == "BEVEL")
        key = (obj.original.data.as_pointer(), bevels)
        if key not in geometry:
            geometry[key] = bake(obj)
        draw = geometry[key]
        if draw:
            # The lock is visible throughout. Room selection is sampled below.
            layer = {None: 0, "Outside": 1, "Inside": 2}[owner]
            batches[layer, draw].append(instance_data(obj, item.matrix_world))

if len(motions) >= 32:
    raise ValueError("Motion palette overflow")
draws = bytearray()
instances = bytearray()
for (layer, (first, count)), group in batches.items():
    draws.extend(pack("<4I", first, count, len(group), layer))
    instances.extend(b"".join(group))

poses = bytearray()
# Sample the original 30 Hz animation twice per frame, including rigid motion.
for sample in range(960):
    f = 1 + sample / 2
    scene.frame_set(int(f), subframe=f % 1)
    camera = scene.camera
    poses.extend(mat4(camera.matrix_world))
    room = 1 if scene.objects["Inside"].hide_render else 2
    assert room == (1 if f < 247 else 2)
    poses.extend(pack("<4f", camera.data.lens / camera.data.sensor_width * 2, f / 30, room, 0))
    poses.extend(mat4(identity))
    for _, root, offset, inverse in motions.values():
        poses.extend(mat4(offset @ root.matrix_world @ inverse))
    poses.extend(bytes((31 - len(motions)) * 64))

header = pack(
    "<4s4I", b"CC02", len(batches), len(vertices) // 24, len(indices) // 4, len(instances) // 64
)
raw = b"".join([header, draws, vertices, indices, instances, poses])
out.parent.mkdir(parents=True, exist_ok=True)
out.write_bytes(zlib.compress(raw, 6))
print(
    len(batches),
    "draws",
    len(vertices) // 24,
    "vertices",
    len(indices) // 12,
    "triangles",
    len(instances) // 64,
    "instances",
    len(motions),
    "motions",
    out.stat().st_size,
    "bytes",
)

"""Check an authored Cold Current scene after reopening it without rendering."""

from math import isclose, tau
from pathlib import Path

import bpy

scene = bpy.context.scene
connected = scene.get("cold_current_shot") == "passage"
assert (scene.frame_start, scene.frame_end, scene.render.fps) == (1, 480 if connected else 240, 30)
assert not bpy.data.images and not bpy.data.libraries and not bpy.utils.blend_paths(absolute=True)


def check_hall():
    rotor = bpy.data.objects["Rotor drive"]
    clamp = bpy.data.collections["Coil clamp"].objects[0]
    original = clamp.matrix_world.copy()
    assert rotor.children and clamp.data.users > 1

    for frame in (1, 31, 61, 121, 181, 240):
        scene.frame_set(frame)
        assert isclose(rotor.rotation_euler.y, -tau * (frame - 1) / 120, abs_tol=0.05)
        assert clamp.matrix_world == original
        # Linked rotor parts need the axle as their pivot, not the world origin.
        for child in rotor.children:
            point = child.matrix_world @ child.data.vertices[0].co
            assert (point - rotor.location).length < 6
        for name in ("Coolant", "Condensation"):
            drivers = bpy.data.materials[name].node_tree.animation_data.drivers
            assert drivers and all(driver.is_valid for driver in drivers)


def check_station():
    rotors = [obj for obj in scene.objects if obj.name.startswith("Wind rotor")]
    assert len(rotors) == 6 and bpy.data.meshes["Helical blade"].users == 18
    assert bpy.data.objects["North face"].data.polygons
    scene.frame_set(1)
    original = [obj.rotation_euler.z for obj in rotors]
    start = scene.objects["Flurry 0"].location.copy()
    previous_y = scene.camera.location.y
    for frame in (31, 61, 121, 181, 240):
        scene.frame_set(frame)
        assert scene.camera.location.y > previous_y
        previous_y = scene.camera.location.y
        for rotor, angle in zip(rotors, original, strict=True):
            assert isclose(rotor.rotation_euler.z - angle, tau * (frame - 1) / 120, abs_tol=0.06)
    assert scene.objects["Flurry 0"].location.x > start.x


def check_passage():
    outer = [o for o in scene.objects if o.name.startswith("Outer drive")]
    inner = [o for o in scene.objects if o.name.startswith("Inner drive")]
    assert len(outer) == len(inner) == 2
    inside, outside = scene.objects["Inside"], scene.objects["Outside"]
    assert inside.instance_collection and outside.instance_collection
    rotor = bpy.data.objects["Rotor drive"]
    scene.frame_set(1)
    previous = scene.camera.location.copy()
    for frame in range(2, 481):
        scene.frame_set(frame)
        camera = scene.camera.location
        assert previous.y < camera.y and (camera - previous).length < 0.5
        previous = camera.copy()
        assert inside.hide_render != outside.hide_render
        assert inside.hide_render == (frame < 247)
        assert inside.hide_viewport == inside.hide_render
        assert outside.hide_viewport == outside.hide_render
        if frame in (246, 247):
            assert all(abs(g.location.x) < 0.001 for g in outer + inner)
        for y, doors in [(-3, outer), (8.16, inner)]:
            if abs(camera.y - y) < 0.38:
                assert all(abs(g.location.x) > 2 for g in doors)
                assert abs(camera.x + 6) < 0.12 and 1 < camera.z < 3.6
        if frame > 260:
            assert isclose(rotor.rotation_euler.y, -frame * tau / 120, abs_tol=0.001)


if connected:
    check_passage()
elif "Rotor drive" in scene.objects:
    check_hall()
else:
    check_station()
unique = sum(len(mesh.polygons) for mesh in bpy.data.meshes)
expanded = sum(len(obj.data.polygons) for obj in bpy.data.objects if obj.type == "MESH")
assert unique < expanded
print(
    f"{Path(bpy.data.filepath).stat().st_size:,} bytes, {unique:,} unique base faces, {expanded:,} with instances"
)

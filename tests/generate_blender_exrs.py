"""Generate small render-pass and stereo fixtures using Blender in background mode.

blender --background --factory-startup --threads 2 --python tests/generate_blender_exrs.py -- OUTPUT_DIRECTORY
"""
import sys
from pathlib import Path

import bpy


def emission_material(name, rgb):
    material = bpy.data.materials.new(name)
    material.use_nodes = True
    tree = material.node_tree
    emission = tree.nodes.new("ShaderNodeEmission")
    emission.inputs["Color"].default_value = (*rgb, 1)
    tree.links.new(emission.outputs[0], tree.nodes.get("Material Output").inputs["Surface"])
    return material


out = Path(sys.argv[sys.argv.index("--") + 1]).resolve()
out.mkdir(parents=True, exist_ok=True)
scene = bpy.context.scene
scene.render.engine = "CYCLES"
scene.cycles.device = "CPU"
scene.cycles.samples = 2
scene.cycles.use_denoising = False
scene.render.resolution_x = 96
scene.render.resolution_y = 64
scene.render.resolution_percentage = 100
scene.render.film_transparent = True
fmt = scene.render.image_settings
if hasattr(fmt, "media_type"):
    fmt.media_type = "MULTI_LAYER_IMAGE"
fmt.file_format = "OPEN_EXR_MULTILAYER"
scene.render.image_settings.color_mode = "RGBA"
scene.render.image_settings.color_depth = "32"
scene.render.image_settings.exr_codec = "ZIP"
main = scene.view_layers[0]
main.name = "ViewLayer"
red = emission_material("Red beauty", (0.8, 0.02, 0.02))
bpy.data.objects["Cube"].data.materials.clear()
bpy.data.objects["Cube"].data.materials.append(red)
alternate = scene.view_layers.new("Alternate")
alternate.material_override = emission_material("Green alternate", (0.02, 0.8, 0.02))
for layer in scene.view_layers:
    layer.use_pass_z = True
    layer.use_pass_normal = True
    layer.use_pass_diffuse_color = True
for version, interleaved, stereo in ((1, True, False), (2, False, False), (3, False, True), (4, True, True)):
    if hasattr(fmt, "use_exr_interleave"):
        fmt.use_exr_interleave = interleaved
    elif not interleaved:
        continue
    scene.render.use_multiview = stereo
    if stereo:
        fmt.views_format = "MULTIVIEW"
    for frame in (1001, 1002):
        scene.frame_set(frame)
        bpy.data.objects["Cube"].location.x = 0.3 * (frame - 1001)
        scene.render.filepath = str(out / f"bl010_comp_v{version:03}.{frame}.exr")
        bpy.ops.render.render(write_still=True)

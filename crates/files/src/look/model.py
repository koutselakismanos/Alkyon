"""Draws a 3D or CAD file for Files. Runs inside the sandbox model.rs sets up.

model.py FILE               draws a view for each line on stdin, as raw pixels on stdout
model.py FILE OUT.png SIZE  writes one picture

Files says "more" when it's idle: one byte answers "D", all of it shows, "W", more is being read,
or "R", there's more to draw now.
A view is "width height yaw pitch zoom x y fine": degrees, and x and y how far the middle is from
the file's own, in heights of the picture at zoom 1. A drawing is a byte "F", the width and the
height (4 bytes each, little endian) and premultiplied RGBA rows from the top.
Exit status: 3 when what reads this file isn't installed, 4 when the file can't be read.
"""
import glob
import json
import math
import os
import re
import shutil
import struct
import subprocess
import sys

CAD = ("step", "stp", "iges", "igs", "brep", "xbf")
# CAD and 3D printing have Z up, everything else Y.
Z_UP = CAD + ("stl", "3mf", "off", "3ds")
PAPER = "#1c1c1e"


def kicad(*args):
    """Starts KiCad's own command line, which draws a board or a schematic without its windows."""
    if not shutil.which("kicad-cli"):
        sys.exit(3)
    return subprocess.Popen(["kicad-cli", *args], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL)


class Solid:
    """Anything F3D reads."""

    def __init__(self, path, kind):
        try:
            import f3d
        except ImportError:
            sys.exit(3)
        f3d.Log.set_verbose_level(f3d.Log.VerboseLevel.QUIET)
        for plugin in glob.glob("/usr/lib*/f3d/plugins/*.so") + glob.glob("/usr/lib/*/f3d/plugins/*.so"):
            try:
                f3d.Engine.load_plugin(plugin, [])
            except RuntimeError:
                pass
        self.engine = f3d.Engine.create(True)
        self.z_up = kind in Z_UP
        options = self.engine.options
        options["scene.up_direction"] = (0, 0, 1) if self.z_up else (0, 1, 0)
        options["render.hdri.ambient"] = True
        options["render.light.intensity"] = 1.4
        options["render.effect.tone_mapping"] = True
        options["render.effect.antialiasing.enable"] = True
        if kind in CAD + ("stl", "ply", "drc"):
            # The colours the file gives its faces, or its points.
            options["model.scivis.enable"] = True
            options["model.scivis.component"] = -2
            options["model.scivis.cells"] = kind in CAD + ("stl",)
        try:
            self.engine.scene.add(path)
        except RuntimeError:
            sys.exit(4)
        self.middle = None

    def turn(self, yaw, pitch):
        """Towards the camera, right and up, seen from `yaw` and `pitch`."""
        a, b = math.radians(yaw), math.radians(pitch)
        out = (math.cos(b) * math.sin(a), -math.cos(b) * math.cos(a), math.sin(b))
        right = (math.cos(a), math.sin(a), 0.0)
        up = (-math.sin(b) * math.sin(a), math.sin(b) * math.cos(a), math.cos(b))
        if self.z_up:
            return out, right, up
        return tuple((x, z, -y) for x, y, z in (out, right, up))

    def draw(self, width, height, yaw, pitch, zoom, x, y, fine):
        window, camera = self.engine.window, self.engine.window.camera
        window.size = (width, height)
        out, right, up = self.turn(yaw, pitch)
        if self.middle is None:
            # How far away all of it fits, from where it's first seen.
            far = camera.position
            camera.position = tuple(f + o for f, o in zip(camera.focal_point, out))
            camera.view_up = up
            camera.reset_to_bounds(1.15)
            self.middle = camera.focal_point
            self.away = math.dist(camera.position, self.middle) or math.dist(far, self.middle) or 1.0
            self.angle = camera.view_angle
            # That's guessed from its bounds: a long one reaches past the edges, so a little further.
            window.size = (width // 4, height // 4)
            for _ in range(8):
                camera.position = tuple(m + o * self.away for m, o in zip(self.middle, out))
                image = window.render_to_image(True)
                row = image.width * 4
                edges = image.content[3:row:4], image.content[-row + 3::4], image.content[3::row], image.content[row - 1::row]
                if not any(any(edge) for edge in edges):
                    break
                self.away *= 1.15
            window.size = (width, height)
            self.tall = 2 * self.away * math.tan(math.radians(self.angle) / 2)
        at = tuple(m + (r * x + u * y) * self.tall for m, r, u in zip(self.middle, right, up))
        camera.focal_point = at
        camera.position = tuple(a + o * self.away / zoom for a, o in zip(at, out))
        camera.view_up = up
        # Another scene, when all of a board is in, comes with a view of its own.
        camera.view_angle = self.angle
        self.engine.options["render.effect.ambient_occlusion"] = fine
        image = window.render_to_image(True)
        data, row = image.content, image.width * 4
        return image.width, image.height, b"".join(data[i:i + row] for i in range(len(data) - row, -1, -row))


    def more(self):
        return b"D"


def merged(path, out):
    """Writes the GLB at `path` to `out` with one mesh for each material.

    KiCad makes thousands, one for each pad and letter, which take F3D a minute to open.
    """
    import numpy as np
    data = open(path, "rb").read()
    size = struct.unpack_from("<I", data, 12)[0]
    doc, raw = json.loads(data[20:20 + size]), data[28 + size:]
    numbers = {5121: "u1", 5123: "<u2", 5125: "<u4", 5126: "<f4"}

    def read(index):
        a = doc["accessors"][index]
        view = doc["bufferViews"][a["bufferView"]]
        kind, wide = np.dtype(numbers[a["componentType"]]), {"SCALAR": 1, "VEC3": 3}[a["type"]]
        step = view.get("byteStride") or kind.itemsize * wide
        at = view.get("byteOffset", 0) + a.get("byteOffset", 0)
        return np.ndarray((a["count"], wide), kind, raw, at, (step, kind.itemsize))

    parts = {}

    def walk(index, place):
        node = doc["nodes"][index]
        if "matrix" in node:
            place = place @ np.array(node["matrix"]).reshape(4, 4).T
        else:
            own = np.eye(4)
            x, y, z, w = node.get("rotation", (0, 0, 0, 1))
            own[:3, :3] = np.array([
                [1 - 2 * (y * y + z * z), 2 * (x * y - z * w), 2 * (x * z + y * w)],
                [2 * (x * y + z * w), 1 - 2 * (x * x + z * z), 2 * (y * z - x * w)],
                [2 * (x * z - y * w), 2 * (y * z + x * w), 1 - 2 * (x * x + y * y)],
            ]) * np.array(node.get("scale", (1, 1, 1)))
            own[:3, 3] = node.get("translation", (0, 0, 0))
            place = place @ own
        for part in doc["meshes"][node["mesh"]]["primitives"] if "mesh" in node else ():
            if part.get("mode", 4) != 4 or "NORMAL" not in part["attributes"] or "indices" not in part:
                continue
            points = read(part["attributes"]["POSITION"]) @ place[:3, :3].T + place[:3, 3]
            normals = read(part["attributes"]["NORMAL"]) @ place[:3, :3].T
            parts.setdefault(part.get("material"), []).append((points, normals, read(part["indices"]).ravel()))
        for child in node.get("children", ()):
            walk(child, place)

    for index in doc["scenes"][doc.get("scene", 0)]["nodes"]:
        walk(index, np.eye(4))
    accessors, views, meshes, blob = [], [], [], bytearray()

    def put(values, kind, number, **more):
        views.append({"buffer": 0, "byteOffset": len(blob), "byteLength": values.nbytes})
        blob.extend(values.tobytes())
        accessors.append({"bufferView": len(views) - 1, "componentType": number, "count": len(values), "type": kind, **more})
        return len(accessors) - 1

    for material, group in parts.items():
        first = np.cumsum([0] + [len(points) for points, _, _ in group[:-1]])
        points = np.concatenate([g[0] for g in group]).astype("<f4")
        normals = np.concatenate([g[1] for g in group]).astype("<f4")
        corners = np.concatenate([g[2].astype("<u4") + f for g, f in zip(group, first)]).astype("<u4")
        mesh = {"attributes": {
            "POSITION": put(points, "VEC3", 5126, min=points.min(0).tolist(), max=points.max(0).tolist()),
            "NORMAL": put(normals, "VEC3", 5126),
        }, "indices": put(corners, "SCALAR", 5125)}
        if material is not None:
            mesh["material"] = material
        meshes.append(mesh)
    if not meshes:
        raise ValueError("nothing to show")
    head = json.dumps({
        "asset": {"version": "2.0"}, "scene": 0, "scenes": [{"nodes": [0]}], "nodes": [{"mesh": 0}],
        "meshes": [{"primitives": meshes}], "materials": doc.get("materials", []),
        "accessors": accessors, "bufferViews": views, "buffers": [{"byteLength": len(blob)}],
    }).encode()
    head += b" " * (-len(head) % 4)
    with open(out, "wb") as f:
        f.write(struct.pack("<4sII", b"glTF", 2, 28 + len(head) + len(blob)))
        f.write(struct.pack("<I4s", len(head), b"JSON") + head + struct.pack("<I4s", len(blob), b"BIN\0") + blob)


class Board(Solid):
    """A KiCad board: bare with its parts at first, which is quick, then with all that's on it."""

    def __init__(self, path, whole):
        self.path = path
        self.full = None
        first = None if whole else self.read(self.export("quick"), "quick")
        full = self.export("full", *("--include-" + w for w in ("tracks", "pads", "zones", "silkscreen", "soldermask")))
        if first is None:
            first = self.read(full, "full")
            if first is None:
                sys.exit(4)
        else:
            self.full = full
        super().__init__(first, "glb")

    def export(self, name, *what):
        return kicad("pcb", "export", "glb", "--subst-models", "-f", *what, "-o", f"/tmp/{name}-parts.glb", self.path)

    @staticmethod
    def read(export, name):
        try:
            if export.wait() == 0:
                merged(f"/tmp/{name}-parts.glb", f"/tmp/{name}.glb")
                return f"/tmp/{name}.glb"
        except (OSError, ValueError, KeyError, IndexError, struct.error):
            pass
        return None

    def more(self):
        if self.full is None:
            return b"D"
        if self.full.poll() is None:
            return b"W"
        path, self.full = self.read(self.full, "full"), None
        if path is None:
            return b"D"
        self.engine.scene.clear()
        self.engine.scene.add(path)
        return b"R"


class Flat:
    """What's drawn on paper. A kind of it sets `middle` and `size`, and draws with `mark`."""

    down = False

    def more(self):
        return b"D"

    def draw(self, width, height, yaw, pitch, zoom, x, y, fine):
        surface = self.cairo.ImageSurface(self.cairo.FORMAT_ARGB32, width, height)
        pen = self.cairo.Context(surface)
        # Its white lines stay readable on anything.
        pen.set_source_rgb(*ink(PAPER)[:3])
        pen.paint()
        fit = 0.9 * min(width / (self.size[0] or 1e-9), height / (self.size[1] or 1e-9))
        if not math.isfinite(fit) or fit > 1e9:
            fit = 1.0
        k, side = fit * zoom, 1 if self.down else -1
        pen.translate(width / 2, height / 2)
        pen.scale(k, side * k)
        pen.translate(-self.middle[0] - x * height / fit, -self.middle[1] + side * y * height / fit)
        self.mark(pen, height / 600 / k)
        surface.flush()
        # Cairo's pixels are BGRA on the little endian machines this runs on.
        data = bytearray(surface.get_data())
        data[0::4], data[2::4] = data[2::4], data[0::4]
        return width, height, bytes(data)


def ink(color):
    return tuple(int(color[i:i + 2] or "ff", 16) / 255 for i in (1, 3, 5, 7))


class Sheets(Flat):
    """A KiCad schematic, all its sheets side by side."""

    down = True

    def __init__(self, path, whole):
        try:
            import cairo
            import gi
            gi.require_version("Rsvg", "2.0")
            from gi.repository import GLib, Rsvg
        except (ImportError, ValueError, AttributeError):
            sys.exit(3)
        self.cairo, self.rsvg, self.failed = cairo, Rsvg, GLib.Error
        if kicad("sch", "export", "svg", "-o", "/tmp/sheets", path).wait() != 0:
            sys.exit(4)
        name = os.path.basename(path).rsplit(".", 1)[0]
        files = sorted(glob.glob("/tmp/sheets/*.svg"), key=lambda f: (os.path.basename(f) != name + ".svg", f))
        sizes = []
        for f in files:
            with open(f, encoding="utf-8", errors="replace") as text:
                box = re.search(r'viewBox="[\d.eE+-]+ [\d.eE+-]+ ([\d.eE+-]+) ([\d.eE+-]+)"', text.read(4096))
            sizes.append((float(box[1]), float(box[2])) if box else (297.0, 210.0))
        if not files:
            sys.exit(4)
        across = math.ceil(math.sqrt(len(files)))
        gap = 12
        wide, tall = max(w for w, _ in sizes) + gap, max(h for _, h in sizes) + gap
        self.left = [(f, i % across * wide, i // across * tall, w, h) for i, (f, (w, h)) in enumerate(zip(files, sizes))]
        self.size = (across * wide - gap, math.ceil(len(files) / across) * tall - gap)
        self.middle = (self.size[0] / 2, self.size[1] / 2)
        self.empty, self.shown = [s[1:] for s in self.left], []
        self.more()
        while whole and self.left:
            self.more()

    def more(self):
        """Reads the next sheet: a large one takes a second."""
        if not self.left:
            return b"D"
        f, x, y, w, h = self.left.pop(0)
        sheet = self.cairo.RecordingSurface(self.cairo.CONTENT_COLOR_ALPHA, (0, 0, w, h))
        room = self.rsvg.Rectangle()
        room.x, room.y, room.width, room.height = 0, 0, w, h
        try:
            self.rsvg.Handle.new_from_file(f).render_document(self.cairo.Context(sheet), room)
        except self.failed:
            return b"R"
        self.shown.append((sheet, x, y))
        return b"R"

    def mark(self, pen, point):
        pen.set_source_rgb(0.96, 0.96, 0.94)
        for x, y, w, h in self.empty:
            pen.rectangle(x, y, w, h)
        pen.fill()
        for sheet, x, y in self.shown:
            pen.set_source_surface(sheet, x, y)
            pen.paint()


class Drawing(Flat):
    """A flat DXF drawing."""

    def __init__(self, path):
        try:
            import cairo
            import ezdxf
            from ezdxf import recover
            from ezdxf.addons.drawing import Frontend, RenderContext, config, recorder
        except ImportError:
            sys.exit(3)
        self.cairo = cairo
        try:
            doc, _ = recover.readfile(path)
            look = config.Configuration(background_policy=config.BackgroundPolicy.CUSTOM, custom_bg_color=PAPER)
            out = recorder.Recorder()
            Frontend(RenderContext(doc), out, config=look).draw_layout(doc.modelspace())
            player = out.player()
            box = player.bbox()
            if not box.has_data:
                sys.exit(4)
        except (OSError, ezdxf.DXFError):
            sys.exit(4)
        self.middle, self.size = (box.center.x, box.center.y), (box.size.x, box.size.y)
        self.steps = []
        for record, look in player.recordings():
            paths, filled = self.paths(record, recorder)
            self.steps.append((paths, filled, ink(look.color), look.lineweight))

    @staticmethod
    def flat(path):
        # One path can hold several: a letter's outline and the holes in it.
        return [[(p.x, p.y) for p in sub.flattening(0.01)] for sub in path.to_path().sub_paths()]

    @staticmethod
    def paths(record, recorder):
        if isinstance(record, recorder.SolidLinesRecord):
            ends = list(record.lines.vertices())
            return [([a, b], False) for a, b in zip(ends[::2], ends[1::2])], False
        if isinstance(record, recorder.FilledPathsRecord):
            return [(flat, True) for path in record.paths for flat in Drawing.flat(path)], True
        if isinstance(record, recorder.PathRecord):
            return [(flat, False) for flat in Drawing.flat(record.path)], False
        points = list(record.points.vertices())
        return [(points, len(points) > 2)], len(points) > 2

    def mark(self, pen, point):
        pen.set_line_cap(self.cairo.LINE_CAP_ROUND)
        pen.set_line_join(self.cairo.LINE_JOIN_ROUND)
        for paths, filled, color, weight in self.steps:
            pen.set_source_rgba(*color)
            pen.set_line_width(max(1.2, weight * 4) * point)
            for points, closed in paths:
                if not points:
                    continue
                pen.move_to(points[0][0], points[0][1])
                for p in points[1:] or points:
                    pen.line_to(p[0], p[1])
                if closed:
                    pen.close_path()
            if filled:
                pen.fill()
            else:
                pen.stroke()


def main():
    path = sys.argv[1]
    # Libraries print what they think of a file: only drawings go out.
    out = os.fdopen(os.dup(1), "wb")
    os.dup2(os.open(os.devnull, os.O_WRONLY), 1)
    kind = path.rsplit(".", 1)[-1].lower()
    whole = len(sys.argv) > 3
    if kind == "dxf":
        shown = Drawing(path)
    elif kind == "kicad_sch":
        shown = Sheets(path, whole)
    elif kind == "kicad_pcb":
        shown = Board(path, whole)
    else:
        shown = Solid(path, kind)
    if whole:
        size = int(sys.argv[3])
        width, height, data = shown.draw(size * 2, size * 2, *((20, 55) if kind == "kicad_pcb" else (40, 25)), 1, 0, 0, True)
        import cairo
        data = bytearray(data)
        data[0::4], data[2::4] = data[2::4], data[0::4]
        cairo.ImageSurface.create_for_data(data, cairo.FORMAT_ARGB32, width, height).write_to_png(sys.argv[2])
        return
    for line in iter(sys.stdin.readline, ""):
        if line == "more\n":
            out.write(shown.more())
            out.flush()
            continue
        width, height, yaw, pitch, zoom, x, y, fine = line.split()
        width, height, data = shown.draw(int(width), int(height), float(yaw), float(pitch), float(zoom), float(x), float(y), fine == "1")
        out.write(b"F" + struct.pack("<II", width, height) + data)
        out.flush()


main()

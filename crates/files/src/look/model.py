"""Draws a 3D or CAD file for Files. Runs inside the sandbox model.rs sets up.

model.py FILE               draws a view for each line on stdin, as raw pixels on stdout
model.py FILE OUT.png SIZE  writes one picture

A view is "width height yaw pitch zoom x y fine": degrees, and x and y how far the middle is from
the file's own, in heights of the picture at zoom 1. A drawing is a byte "F", the width and the
height (4 bytes each, little endian) and premultiplied RGBA rows from the top.
Exit status: 3 when what reads this file isn't installed, 4 when the file can't be read.
"""
import glob
import math
import os
import struct
import sys

CAD = ("step", "stp", "iges", "igs", "brep", "xbf")
# CAD and 3D printing have Z up, everything else Y.
Z_UP = CAD + ("stl", "3mf", "off", "3ds")
PAPER = "#1c1c1e"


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
            self.tall = 2 * self.away * math.tan(math.radians(camera.view_angle) / 2)
        at = tuple(m + (r * x + u * y) * self.tall for m, r, u in zip(self.middle, right, up))
        camera.focal_point = at
        camera.position = tuple(a + o * self.away / zoom for a, o in zip(at, out))
        camera.view_up = up
        self.engine.options["render.effect.ambient_occlusion"] = fine
        image = window.render_to_image(True)
        data, row = image.content, image.width * 4
        return image.width, image.height, b"".join(data[i:i + row] for i in range(len(data) - row, -1, -row))


class Drawing:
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
        self.middle, self.size = box.center, box.size
        self.steps = []
        for record, look in player.recordings():
            paths, filled = self.paths(record, recorder)
            self.steps.append((paths, filled, self.ink(look.color), look.lineweight))

    @staticmethod
    def ink(color):
        return tuple(int(color[i:i + 2] or "ff", 16) / 255 for i in (1, 3, 5, 7))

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

    def draw(self, width, height, yaw, pitch, zoom, x, y, fine):
        surface = self.cairo.ImageSurface(self.cairo.FORMAT_ARGB32, width, height)
        pen = self.cairo.Context(surface)
        # Its white lines stay readable on anything.
        pen.set_source_rgb(*self.ink(PAPER)[:3])
        pen.paint()
        fit = 0.9 * min(width / (self.size.x or 1e-9), height / (self.size.y or 1e-9))
        if not math.isfinite(fit) or fit > 1e9:
            fit = 1.0
        k = fit * zoom
        pen.translate(width / 2, height / 2)
        pen.scale(k, -k)
        pen.translate(-self.middle.x - x * height / fit, -self.middle.y - y * height / fit)
        pen.set_line_cap(self.cairo.LINE_CAP_ROUND)
        pen.set_line_join(self.cairo.LINE_JOIN_ROUND)
        for paths, filled, ink, weight in self.steps:
            pen.set_source_rgba(*ink)
            pen.set_line_width(max(1.2, weight * 4) * height / 600 / k)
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
        surface.flush()
        # Cairo's pixels are BGRA on the little endian machines this runs on.
        data = bytearray(surface.get_data())
        data[0::4], data[2::4] = data[2::4], data[0::4]
        return width, height, bytes(data)


def main():
    path = sys.argv[1]
    # Libraries print what they think of a file: only drawings go out.
    out = os.fdopen(os.dup(1), "wb")
    os.dup2(os.open(os.devnull, os.O_WRONLY), 1)
    kind = path.rsplit(".", 1)[-1].lower()
    shown = Drawing(path) if kind == "dxf" else Solid(path, kind)
    if len(sys.argv) > 3:
        size = int(sys.argv[3])
        width, height, data = shown.draw(size * 2, size * 2, 40, 25, 1, 0, 0, True)
        import cairo
        data = bytearray(data)
        data[0::4], data[2::4] = data[2::4], data[0::4]
        cairo.ImageSurface.create_for_data(data, cairo.FORMAT_ARGB32, width, height).write_to_png(sys.argv[2])
        return
    for line in iter(sys.stdin.readline, ""):
        width, height, yaw, pitch, zoom, x, y, fine = line.split()
        width, height, data = shown.draw(int(width), int(height), float(yaw), float(pitch), float(zoom), float(x), float(y), fine == "1")
        out.write(b"F" + struct.pack("<II", width, height) + data)
        out.flush()


main()

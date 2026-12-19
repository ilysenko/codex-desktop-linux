"""The window the desktop test aims at: fullscreen, four coloured squares
in an arrangement no turn or mirror maps onto itself, two text fields, and
a small square that changes 30 times a second so that frames keep flowing. It says
what reaches it on stdout, a line each:

    square RED 0.140 0.200      a square's centre, in fractions of the window
    place field1 0.500 0.450    a field's centre, likewise
    ready 1280x800              it fills its monitor, this size in points
    active yes|no               it has the keyboard focus, or lost it
    press 1 RED 180,160         a button went down, in a square (or field1,
    release 1 BLUE 260,500        field2, none), at a point of the window
    motion 200,170 buttons=1 frame=812
    scroll down|up
    field1 "Hello"              a field's text changed (JSON string)

field1 takes text from input methods; field2 does not (keys only).
"""

import json
import sys

import gi

gi.require_version("Gdk", "4.0")
gi.require_version("Gtk", "4.0")
from gi.repository import Gdk, GLib, Gtk  # noqa: E402

# Centres, as fractions of the window, and colours.
SQUARES = {
    "RED": (0.14, 0.20, (0.9, 0.1, 0.1)),
    "GREEN": (0.80, 0.16, (0.1, 0.8, 0.1)),
    "BLUE": (0.26, 0.76, (0.1, 0.1, 0.9)),
    "YELLOW": (0.86, 0.80, (0.9, 0.9, 0.1)),
}
# A square's side, as a fraction of the window's height.
SIDE = 0.16
BUTTONS = Gdk.ModifierType.BUTTON1_MASK | Gdk.ModifierType.BUTTON2_MASK | Gdk.ModifierType.BUTTON3_MASK


def say(line):
    print(line, flush=True)


class Probe(Gtk.Window):
    def __init__(self, app):
        super().__init__(application=app, title="Skydive probe")
        self.ready = False
        self.fields = []
        overlay = Gtk.Overlay()
        canvas = Gtk.DrawingArea(hexpand=True, vexpand=True)
        canvas.set_draw_func(self.draw)
        overlay.set_child(canvas)
        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=24,
                      halign=Gtk.Align.CENTER, valign=Gtk.Align.CENTER)
        for name, im_module in (("field1", None), ("field2", "gtk-im-context-simple")):
            field = Gtk.Entry(width_chars=28)
            if im_module:
                field.set_property("im-module", im_module)
            field.connect("changed", lambda f, name=name: say(f"{name} {json.dumps(f.get_text(), ensure_ascii=False)}"))
            box.append(field)
            self.fields.append((name, field))
        overlay.add_overlay(box)
        # The changing square: redrawn 30 times a second, a small damage.
        mover = Gtk.DrawingArea(content_width=48, content_height=48,
                                halign=Gtk.Align.CENTER, valign=Gtk.Align.END, margin_bottom=24)
        mover.set_draw_func(self.draw_mover)
        GLib.timeout_add(33, lambda: mover.queue_draw() or True)
        overlay.add_overlay(mover)
        self.set_child(overlay)

        events = Gtk.EventControllerLegacy(propagation_phase=Gtk.PropagationPhase.CAPTURE)
        events.connect("event", self.event)
        self.add_controller(events)
        self.connect("notify::is-active", lambda *_: say(f"active {'yes' if self.is_active() else 'no'}"))
        self.fullscreen()

    def draw(self, area, cr, width, height):
        cr.set_source_rgb(0.2, 0.2, 0.2)
        cr.paint()
        side = SIDE * height
        for x, y, colour in SQUARES.values():
            cr.set_source_rgb(*colour)
            cr.rectangle(x * width - side / 2, y * height - side / 2, side, side)
            cr.fill()
        if not self.ready and self.fills_its_monitor():
            self.ready = True
            for name, (x, y, _) in SQUARES.items():
                say(f"square {name} {x:.3f} {y:.3f}")
            for name, field in self.fields:
                _, bounds = field.compute_bounds(self)
                say(f"place {name} {(bounds.get_x() + bounds.get_width() / 2) / width:.3f} "
                    f"{(bounds.get_y() + bounds.get_height() / 2) / height:.3f}")
            say(f"ready {width}x{height}")

    def fills_its_monitor(self):
        surface = self.get_surface()
        monitor = surface and self.get_display().get_monitor_at_surface(surface)
        if not (monitor and self.is_fullscreen()):
            return False
        geometry = monitor.get_geometry()
        return (self.get_width(), self.get_height()) == (geometry.width, geometry.height)

    def draw_mover(self, area, cr, width, height):
        shade = 0.4 + 0.4 * (GLib.get_monotonic_time() // 33000 % 30) / 30
        cr.set_source_rgb(shade, shade, shade)
        cr.paint()

    def where(self, x, y):
        for name, field in self.fields:
            ok, bounds = field.compute_bounds(self)
            if ok and 0 <= x - bounds.get_x() <= bounds.get_width() \
                    and 0 <= y - bounds.get_y() <= bounds.get_height():
                return name
        width, height = self.get_width(), self.get_height()
        half = SIDE * height / 2
        for name, (cx, cy, _) in SQUARES.items():
            if abs(x - cx * width) <= half and abs(y - cy * height) <= half:
                return name
        return "none"

    def event(self, controller, _):
        # PyGObject hands the signal's event over as None.
        event = controller.get_current_event()
        kind = event.get_event_type()
        _, x, y = event.get_position()
        if kind in (Gdk.EventType.BUTTON_PRESS, Gdk.EventType.BUTTON_RELEASE):
            verb = "press" if kind == Gdk.EventType.BUTTON_PRESS else "release"
            say(f"{verb} {event.get_button()} {self.where(x, y)} {x:.0f},{y:.0f}")
        elif kind == Gdk.EventType.MOTION_NOTIFY:
            buttons = event.get_modifier_state() & BUTTONS
            down = int(buttons & Gdk.ModifierType.BUTTON1_MASK != 0) \
                + 2 * int(buttons & Gdk.ModifierType.BUTTON2_MASK != 0) \
                + 4 * int(buttons & Gdk.ModifierType.BUTTON3_MASK != 0)
            frame = self.get_frame_clock().get_frame_counter()
            say(f"motion {x:.0f},{y:.0f} buttons={down} frame={frame}")
        elif kind == Gdk.EventType.SCROLL:
            direction = event.get_direction()
            if direction == Gdk.ScrollDirection.SMOOTH:
                dy = event.get_deltas()[1]
            else:
                dy = {Gdk.ScrollDirection.DOWN: 1, Gdk.ScrollDirection.UP: -1}.get(direction, 0)
            if dy:
                say(f"scroll {'down' if dy > 0 else 'up'}")
        return False


app = Gtk.Application(application_id="io.github.volandevovan.SkydiveProbe")
app.connect("activate", lambda app: Probe(app).present())
sys.exit(app.run([]))

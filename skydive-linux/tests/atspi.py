"""Answer a desktop's share dialog as assistive technology does: find a
control by its accessible name over AT-SPI and invoke its first action.
No coordinates and no input devices.

    atspi press NAME    click a button
    atspi check NAME    turn a switch or a check box on

Only the portal's windows are searched; the control is waited for up to
30 seconds. Runs inside the desktop session (its accessibility bus).
"""

import sys
import time

import gi

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi, Gio, GLib  # noqa: E402

# A label often has its control's name, and actions (copy) of its own.
LABELS = {Atspi.Role.LABEL, Atspi.Role.TEXT, Atspi.Role.STATIC, Atspi.Role.HEADING, Atspi.Role.PARAGRAPH}


def walk(node):
    yield node
    for index in range(node.get_child_count()):
        child = node.get_child_at_index(index)
        if child is not None:
            yield from walk(child)


def control(node, name):
    try:
        return (node.get_name() == name and node.get_role() not in LABELS
                and node.get_state_set().contains(Atspi.StateType.SHOWING)
                and node.get_action_iface() is not None and Atspi.Action.get_n_actions(node) > 0)
    except GLib.Error:  # gone while the tree was walked
        return False


def portals(desktop):
    for index in range(desktop.get_child_count()):
        app = desktop.get_child_at_index(index)
        if app is not None and "portal" in (app.get_name() or ""):
            yield app


def find(name):
    desktop = Atspi.get_desktop(0)
    deadline = time.monotonic() + 30
    while time.monotonic() < deadline:
        for app in portals(desktop):
            found = next((node for node in walk(app) if control(node, name)), None)
            if found is not None:
                return found
        time.sleep(0.25)
    shown = sorted({node.get_name() for app in portals(desktop) for node in walk(app)
                    if control(node, node.get_name())})
    sys.exit(f"atspi: no control named {name!r} shows; the portal shows {shown}")


verb, name = sys.argv[1:]
# Qt builds its accessible tree only once the bus says a client wants it.
Gio.bus_get_sync(Gio.BusType.SESSION).call_sync(
    "org.a11y.Bus", "/org/a11y/bus", "org.freedesktop.DBus.Properties", "Set",
    GLib.Variant("(ssv)", ("org.a11y.Status", "IsEnabled", GLib.Variant("b", True))),
    None, Gio.DBusCallFlags.NONE, 5000, None)
node = find(name)
if verb == "check" and node.get_state_set().contains(Atspi.StateType.CHECKED):
    sys.exit(0)
if not Atspi.Action.do_action(node, 0):
    sys.exit(f"atspi: {name!r} refused its action")

// SPDX-License-Identifier: MIT
//
// Serves the GNOME Shell extension's WindowControl interface on the session
// bus named by DBUS_SESSION_BUS_ADDRESS, outside GNOME Shell. It runs the
// extension's own D-Bus section, caller check included, from the
// extension.js given as the only argument. The window methods answer with
// fixed values. It also owns org.gnome.Shell, as GNOME Shell owns both names.
// With "failing-check" as a second argument the caller check throws, to see
// that a call is answered then too.
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import System from 'system';

const [extensionPath, mode] = ARGV;
const source = new TextDecoder().decode(GLib.file_get_contents(extensionPath)[1]);
const begin = source.indexOf('// dbus-surface:begin');
const end = source.indexOf('// dbus-surface:end');
if (begin < 0 || end < begin) {
    printerr(`no D-Bus surface section in ${extensionPath}`);
    System.exit(2);
}
// eslint-disable-next-line no-new-func
const surface = new Function('Gio', 'GLib', `${source.slice(begin, end)}
return {SERVICE_NAME, OBJECT_PATH, WINDOW_CONTROL_XML, guardedHandlers};`)(Gio, GLib);

const ANSWERS = {s: '[]', b: true, u: 0, i: 0, t: 0};
const target = {};
for (const method of Gio.DBusNodeInfo.new_for_xml(surface.WINDOW_CONTROL_XML)
    .interfaces[0].methods) {
    const signature = method.out_args.map(arg => arg.signature).join('');
    const values = method.out_args.map(arg => ANSWERS[arg.signature]);
    target[`${method.name}Async`] = (_params, invocation) =>
        invocation.return_value(new GLib.Variant(`(${signature})`, values));
}

const exported = Gio.DBusExportedObject.wrapJSObject(surface.WINDOW_CONTROL_XML,
    surface.guardedHandlers(surface.WINDOW_CONTROL_XML, target,
        mode === 'failing-check' ? () => Promise.reject(new Error('no check')) : undefined));
exported.export(Gio.DBus.session, surface.OBJECT_PATH);
for (const name of ['org.gnome.Shell', surface.SERVICE_NAME]) {
    Gio.DBus.session.own_name(name, Gio.BusNameOwnerFlags.NONE, null, () => {
        printerr(`lost ${name}`);
        System.exit(3);
    });
}
new GLib.MainLoop(null, false).run();

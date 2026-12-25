#!/usr/bin/python3
"""Real MCP check that get_app_state reads only the app or window it was asked for.

Runs GTK 4 apps on a private Xvfb display with a private session bus, runtime
directory and home. The owner's display and settings are never used. Requires
Xvfb, openbox, wmctrl, dbus-run-session, at-spi2-core and GTK 4 PyGObject.
"""
import json
import os
from pathlib import Path
import subprocess
import sys
import time

from socket_fixture import INDICATOR_SOCKET, private_bus_config, socket_tempdir

START_TIMEOUT = 30
MARKS = ('MARK_A', 'MARK_B', 'MARK_TERM_1', 'MARK_TERM_2', 'MARK_SILENT')


def gtk_app(app_id, name, windows):
    import gi

    gi.require_version('Gtk', '4.0')
    from gi.repository import GLib, Gtk

    GLib.set_prgname(name)

    def activate(app):
        for window in windows:
            title, mark = window.split('=')
            shown = Gtk.ApplicationWindow(application=app, title=title)
            shown.set_child(Gtk.Label(label=mark))
            shown.present()

    app = Gtk.Application(application_id=app_id)
    app.connect('activate', activate)
    app.run(None)


class Server:
    def __init__(self, binary):
        self.process = subprocess.Popen(
            [binary, 'mcp'], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL, text=True,
        )
        self.id = 0
        self.request('initialize', {
            'protocolVersion': '2025-06-18', 'capabilities': {},
            'clientInfo': {'name': 'tree-scope-test', 'version': '0'},
        })
        self.send({'method': 'notifications/initialized', 'params': {}})

    def send(self, message):
        self.process.stdin.write(json.dumps({'jsonrpc': '2.0', **message}) + '\n')
        self.process.stdin.flush()

    def request(self, method, params):
        self.id += 1
        self.send({'id': self.id, 'method': method, 'params': params})
        while line := self.process.stdout.readline():
            response = json.loads(line)
            if response.get('id') == self.id:
                return response['result']
        raise RuntimeError(f'the server exited during {method}')

    def call(self, tool, **arguments):
        result = self.request('tools/call', {'name': tool, 'arguments': arguments})
        return result.get('structuredContent') or json.loads(result['content'][0]['text'])

    def state(self, **target):
        state = self.call('get_app_state', include_screenshot=False, **target)
        tree = json.dumps(state.get('accessibility_tree'))
        return state, [mark for mark in MARKS if mark in tree]


def check(server):
    expected = {'Window A', 'Window B', 'dev: ~/myapp', 'dev: ~/other', 'MyApp',
                'Window A - Something'}
    deadline = time.monotonic() + START_TIMEOUT
    while True:
        listing = server.call('list_windows')
        windows = {w['title']: w['window_id'] for w in listing.get('windows', [])}
        # The label is read last, so every app is on the accessibility bus.
        ready = expected <= windows.keys() and all(
            mark in server.state(app_name_or_bundle_identifier=name)[1]
            for name, mark in [('fixture-vault', 'MARK_B'), ('fixture-term', 'MARK_TERM_2')]
        )
        if ready:
            break
        if time.monotonic() > deadline:
            raise TimeoutError(f'the fixture windows did not appear: {json.dumps(listing)}')
        time.sleep(.2)

    # A window target of a GTK 4 app leaves out the app's other window.
    state, marks = server.state(window_id=windows['Window A'])
    assert marks == ['MARK_A'], (marks, state['message'])
    assert state['tree_scoped'] is True

    # No app has this name: only the window that shows it, and a note.
    state, marks = server.state(app_name_or_bundle_identifier='myapp')
    assert marks == ['MARK_TERM_1'], (marks, state['message'])
    assert 'No AT-SPI application is named "myapp"' in state['message'], state['message']
    assert 'fixture-term' in state['message'], state['message']

    # A window whose app is not on the accessibility bus gets no other app's tree.
    for title in ('MyApp', 'Window A - Something'):
        state, marks = server.state(window_id=windows[title])
        assert marks == [], (title, marks, state['message'])
        assert not state.get('accessibility_tree'), state['accessibility_tree']


def session(binary):
    subprocess.run(['gsettings', 'set', 'org.gnome.desktop.interface',
                    'toolkit-accessibility', 'true'], check=True)
    subprocess.run(['dbus-send', '--session', '--print-reply', '--dest=org.a11y.Bus',
                    '/org/a11y/bus', 'org.freedesktop.DBus.Properties.Set',
                    'string:org.a11y.Status', 'string:IsEnabled', 'variant:boolean:true'],
                   check=True, stdout=subprocess.DEVNULL)
    running = [subprocess.Popen(['openbox'], stderr=subprocess.DEVNULL)]
    server = None
    try:
        for app_id, name, windows, env in [
            ('dev.fixture.Vault', 'fixture-vault', ['Window A=MARK_A', 'Window B=MARK_B'], {}),
            ('dev.fixture.Term', 'fixture-term',
             ['dev: ~/myapp=MARK_TERM_1', 'dev: ~/other=MARK_TERM_2'], {}),
            ('dev.fixture.Silent', 'fixture-silent',
             ['MyApp=MARK_SILENT', 'Window A - Something=MARK_SILENT'], {'GTK_A11Y': 'none'}),
        ]:
            running.append(subprocess.Popen(
                [sys.executable, __file__, '--app', app_id, name, *windows],
                env={**os.environ, **env},
            ))
        server = Server(binary)
        running.append(server.process)
        check(server)
    finally:
        for process in reversed(running):
            process.terminate()
        for process in running:
            process.wait(timeout=5)


def main():
    if sys.argv[1] == '--app':
        return gtk_app(sys.argv[2], sys.argv[3], sys.argv[4:])
    if sys.argv[1] == '--session':
        return session(sys.argv[2])
    binary = str(Path(sys.argv[1]).resolve())
    with socket_tempdir('cul-tree-', [f'run/{INDICATOR_SOCKET}'], bus_dir='run') as directory:
        root = Path(directory)
        for name in ('run', 'config', 'home'):
            (root / name).mkdir(mode=0o700, exist_ok=True)
        config = private_bus_config(root / 'bus.conf', root / 'run', services=['org.a11y.Bus'])
        env = {
            'PATH': os.environ['PATH'], 'HOME': str(root / 'home'),
            'XDG_RUNTIME_DIR': str(root / 'run'), 'XDG_CONFIG_HOME': str(root / 'config'),
            'XDG_SESSION_TYPE': 'x11', 'GDK_BACKEND': 'x11', 'GSK_RENDERER': 'cairo',
            'GSETTINGS_BACKEND': 'keyfile', 'LANG': 'C.UTF-8',
        }
        subprocess.run(['xvfb-run', '-a', 'dbus-run-session', '--config-file', str(config), '--',
                        sys.executable, str(Path(__file__).resolve()), '--session', binary],
                       env=env, check=True, timeout=90)
    print('tree scope: ok')


if __name__ == '__main__':
    main()

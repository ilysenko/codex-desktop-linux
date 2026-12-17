# The desktop tests: skydive-desktop-test and the probe window on real
# desktops, each a NixOS VM that boots its compositor's own session
# (tests/README.md). One check per desktop:
#
#   nix build ./skydive-linux#checks.x86_64-linux.kwin -L
{ pkgs, tools, probe, niri }:
let
  lib = pkgs.lib;
  # One monitor, at a fractional scale: 1280x800 points.
  monitor = { name = "Virtual-1"; width = 1600; height = 1000; scale = 1.25; };
  mode = "${toString monitor.width}x${toString monitor.height}";

  # QEMU with a 3D virtio GPU, drawn on the host's llvmpipe in SDL's
  # offscreen windows: a GPU to the guest, no GPU or display on the host.
  # For niri, which renders on no software EGL of its own. The driver asks
  # for no display (-nographic) when it has none itself; GL needs SDL's.
  qemu = "qemu-system-${pkgs.stdenv.hostPlatform.qemuArch}";
  qemuVirgl = pkgs.symlinkJoin {
    name = "qemu-virgl-llvmpipe";
    paths = [ pkgs.qemu_kvm ];
    postBuild = ''
      rm $out/bin/${qemu}
      ln -s ${pkgs.writeShellScript qemu ''
        export SDL_VIDEODRIVER=offscreen GALLIUM_DRIVER=llvmpipe \
          __EGL_VENDOR_LIBRARY_FILENAMES=${pkgs.mesa}/share/glvnd/egl_vendor.d/50_mesa.json \
          LIBGL_DRIVERS_PATH=${pkgs.mesa}/lib/dri
        unset LD_LIBRARY_PATH
        args=()
        for arg in "$@"; do [ "$arg" = -nographic ] || args+=("$arg"); done
        exec ${pkgs.qemu_kvm}/bin/${qemu} "''${args[@]}" -display sdl,gl=on
      ''} $out/bin/${qemu}
    '';
  };

  # Each desktop: its NixOS module; what the test expects of it (`route`,
  # `cursor`: the stream reports the pointer, as cursor metadata); Python lines run once its
  # session is up (`prepare`) and to answer its share dialog (`grant`; the
  # second start restores the share without one).
  desktops = {
    sway = {
      route = "wlr";
      cursor = false;
      module = {
        programs.sway.enable = true;
        environment.etc."sway/config".text = ''
          output ${monitor.name} mode ${mode} scale ${toString monitor.scale} bg #2f7a96 solid_color
          default_border none
          include /etc/sway/config.d/*
        '';
        services.greetd = {
          enable = true;
          # greetd needs a default session even when it starts the initial one.
          settings = rec {
            initial_session = { user = "alice"; command = "sway"; };
            default_session = initial_session;
          };
        };
        # The monitor is chosen by name: no dialog.
        xdg.portal.wlr = {
          enable = true;
          settings.screencast = { chooser_type = "none"; output_name = monitor.name; };
        };
      };
    };

    kwin = {
      route = "portal";
      cursor = true;
      prepare = ''in_session("kscreen-doctor output.${monitor.name}.scale.${toString monitor.scale}")'';
      grant = ''
        in_session("atspi check 'Allow the application to do this without asking next time'")
        in_session("atspi press Allow")
      '';
      module = { pkgs, ... }: {
        virtualisation.memorySize = 6144;
        services.desktopManager.plasma6.enable = true;
        services.displayManager = {
          sddm = { enable = true; wayland.enable = true; };
          defaultSession = "plasma";
          autoLogin = { enable = true; user = "alice"; };
        };
        environment.plasma6.excludePackages = [ pkgs.kdePackages.plasma-welcome ];
      };
    };

    gnome = {
      route = "portal";
      cursor = true;
      # The shell logs this once its startup animation is over; until then
      # an invisible pane takes all input. It then shows its overview,
      # which takes the pointer and keyboard: it is closed, as Escape would.
      prepare = ''
        machine.wait_until_succeeds("journalctl -b -q MESSAGE_ID=f3ea493c22934e26811cd62abe8e203a | grep -q .", timeout=120)
        shell = f"{AS_USER} gdbus call --session --dest org.gnome.Shell --object-path /org/gnome/Shell --method org.freedesktop.DBus.Properties"
        machine.succeed(f"{shell}.Set org.gnome.Shell OverviewActive '<false>'")
        machine.wait_until_succeeds(f"{shell}.Get org.gnome.Shell OverviewActive | grep -q false", timeout=10)
      '';
      grant = ''
        in_session("atspi check 'Allow Remote Interaction'")
        in_session("atspi press Share")
      '';
      module = { pkgs, ... }: {
        virtualisation.memorySize = 6144;
        services.desktopManager.gnome.enable = true;
        services.displayManager = {
          gdm.enable = true;
          autoLogin = { enable = true; user = "alice"; };
        };
        # Autologin races the console on tty1.
        systemd.services."getty@tty1".enable = false;
        systemd.services."autovt@tty1".enable = false;
        services.gnome.gnome-initial-setup.enable = false;
        environment.gnome.excludePackages = [ pkgs.gnome-tour ];
        programs.dconf.profiles.user.databases = [{
          settings."org/gnome/mutter".experimental-features = [ "scale-monitor-framebuffer" ];
        }];
        # The scale as GNOME keeps a user's choice, there from login: a
        # change while the shell starts hangs its startup (gnome-shell
        # LP #2174851), and the pane that blocks input stays.
        environment.etc."xdg/monitors.xml".text = ''
          <monitors version="2">
            <configuration>
              <layoutmode>logical</layoutmode>
              <logicalmonitor>
                <x>0</x>
                <y>0</y>
                <scale>${toString monitor.scale}</scale>
                <primary>yes</primary>
                <monitor>
                  <monitorspec>
                    <connector>${monitor.name}</connector>
                    <vendor>RHT</vendor>
                    <product>QEMU Monitor</product>
                    <serial>0x00000000</serial>
                  </monitorspec>
                  <mode>
                    <width>${toString monitor.width}</width>
                    <height>${toString monitor.height}</height>
                    <rate>75.000</rate>
                  </mode>
                </monitor>
              </logicalmonitor>
            </configuration>
          </monitors>
        '';
      };
    };

    niri = {
      route = "wlr";
      cursor = true;
      grant = ''in_session("atspi press Share")'';
      # QEMU cannot photograph a GL console.
      shot = ''
        in_session("grim /tmp/screen.png")
        machine.copy_from_machine("/tmp/screen.png")
      '';
      virgl = true;
      module = {
        programs.niri = { enable = true; package = niri; };
        environment.etc."niri/config.kdl".text = ''
          output "${monitor.name}" {
              mode "${mode}"
              scale ${toString monitor.scale}
          }
          prefer-no-csd
          hotkey-overlay { skip-at-startup; }
          animations { off; }
        '';
        services.greetd = {
          enable = true;
          # greetd needs a default session even when it starts the initial one.
          settings = rec {
            initial_session = { user = "alice"; command = "niri-session"; };
            default_session = initial_session;
          };
        };
        environment.systemPackages = [ pkgs.grim ];
      };
    };
  };

  # Python lines as a function's body.
  body = lines: lib.concatMapStringsSep "\n" (line: "    " + line) (lib.splitString "\n" lines);

  test = name: desktop: pkgs.testers.runNixOSTest {
    name = "skydive-${name}";
    nodes.machine = { lib, ... }: {
      imports = [ desktop.module ];
      virtualisation = {
        memorySize = lib.mkDefault 4096;
        cores = 4;
        qemu.options = [
          # The PS/2 mouse stays relative (no VMware absolute mode), so that
          # `mouse_move` moves it: the user's hand in `hand`.
          "-machine vmport=off"
          "-vga none"
          "-device ${if desktop.virgl or false then "virtio-gpu-gl-pci" else "virtio-gpu-pci"},edid=on,xres=${toString monitor.width},yres=${toString monitor.height}"
        ];
        qemu.package = lib.mkIf (desktop.virgl or false) (lib.mkForce qemuVirgl);
      };
      hardware.graphics.enable = true;
      users.users.alice = { isNormalUser = true; uid = 1000; password = "alice"; };
      services.pipewire.enable = true;
      security.rtkit.enable = true;
      xdg.portal.enable = true;
      programs.dconf.enable = true;
      # atspi answers the dialogs; Qt shows its tree from the start.
      services.gnome.at-spi2-core.enable = true;
      environment.sessionVariables.QT_LINUX_ACCESSIBILITY_ALWAYS_ON = "1";
      environment.systemPackages = [
        tools
        probe
        (pkgs.writeShellScriptBin "atspi" ''
          export GI_TYPELIB_PATH=${lib.makeSearchPath "lib/girepository-1.0" [ pkgs.at-spi2-core pkgs.glib.out pkgs.gobject-introspection ]}
          exec ${pkgs.python3.withPackages (p: [ p.pygobject3 ])}/bin/python3 ${./atspi.py} "$@"
        '')
      ];
      documentation.enable = false;
    };
    testScript = ''
      import shlex
      import time

      AS_USER = ("runuser -u alice -- env XDG_RUNTIME_DIR=/run/user/1000 "
                 "DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/1000/bus")
      UNITS = f"{AS_USER} systemctl --user"
      # The unit's name is how the portal knows the helper's application ID.
      APP = "app-io.github.volandevovan.CodexSkydiveLinux"


      def in_session(command):
          """A shell command in the session, as an application runs."""
          return machine.succeed(f"{AS_USER} systemd-run --user --quiet --wait --pipe -- sh -c {shlex.quote(command)}")


      def start(unit, command, env=""):
          """A program in the session as the unit `unit`; its output in /tmp/<unit>.log and .err."""
          machine.succeed(f"{AS_USER} systemd-run --user --quiet --unit={unit} --remain-after-exit "
                          f"-p StandardOutput=truncate:/tmp/{unit}.log -p StandardError=truncate:/tmp/{unit}.err "
                          f"{env} -- {command}")


      def prepare():
      ${body (desktop.prepare or "pass")}


      def grant():
      ${body (desktop.grant or "pass")}


      def shot():
      ${body (desktop.shot or ''machine.screenshot("screen")'')}


      start_all()
      machine.wait_until_succeeds(f"{UNITS} show-environment | grep -q ^WAYLAND_DISPLAY=", timeout=300)
      prepare()
      start("probe", "skydive-desktop-test-probe", "-E GSK_RENDERER=cairo")
      machine.wait_until_succeeds("grep -q ^ready /tmp/probe.log", timeout=60)
      for run in ("work", "hand"):
          start(APP, f"skydive-desktop-test {run} /tmp/probe.log --route ${desktop.route} --cursor ${lib.boolToString desktop.cursor}",
                "-E SKYDIVE_SCALER=cpu -E SKYDIVE_ENCODER=x264enc")
          ended = f"{UNITS} show {APP} -p SubState --value | grep -qxE 'exited|failed'"
          try:
              if run == "work":
                  grant()
              if run == "hand":
                  # The VM's own mouse: a user's hand to the compositor, moved
                  # as a hand moves it, a little at a time, there and back.
                  machine.wait_until_succeeds(f"grep -q '^WAIT hand' /tmp/{APP}.log || {ended}", timeout=120)
                  for dx in [8] * 20 + [-8] * 20:
                      machine.send_monitor_command(f"mouse_move {dx} 0")
                      time.sleep(0.05)
              machine.wait_until_succeeds(ended, timeout=120)
              status = machine.succeed(f"{UNITS} show {APP} -p ExecMainStatus --value").strip()
              if status != "0":
                  raise Exception(f"{run}: skydive-desktop-test exited {status}")
          except Exception:
              shot()
              raise
          finally:
              print(machine.execute(f"cat /tmp/{APP}.err /tmp/{APP}.log")[1])
              machine.execute(f"{UNITS} stop {APP}")
    '';
  };
in
lib.mapAttrs test desktops

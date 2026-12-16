{ pkgs, desktopPackage }:
# Exposes the official package's bundled Codex CLI without copying it. The
# links resolve into the Desktop payload, so the CLI keeps finding its sibling
# tools (code-mode host, rg) next to the real executable, and the output shares
# the Desktop closure instead of duplicating it.
pkgs.runCommand "codex-desktop-bundled-cli" {
  meta = {
    description = "Codex CLI bundled with OpenAI's official Linux package";
    mainProgram = "codex";
    platforms = [ "x86_64-linux" "aarch64-linux" ];
  };
} ''
  resources=${desktopPackage}/opt/codex-desktop/resources
  mkdir -p "$out/bin"
  for tool in codex codex-code-mode-host; do
    if [ ! -x "$resources/$tool" ]; then
      echo "The selected codex-desktop package does not provide an executable bundled $tool at $resources/$tool" >&2
      exit 1
    fi
    ln -s "$resources/$tool" "$out/bin/$tool"
  done
''

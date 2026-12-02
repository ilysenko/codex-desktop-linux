#!/bin/bash
# Apply enabled feature descriptors to the official Linux app.asar and
# webview.asar. A build with no active descriptor never extracts or repacks.
# Sourced by install.sh. Do not run directly.
# shellcheck shell=bash

print_patch_report_summary() {
    local patch_report="$1"
    [ -f "$patch_report" ] || return 0
    node - "$patch_report" <<'NODE'
const fs = require("node:fs");
const report = JSON.parse(fs.readFileSync(process.argv[2], "utf8"));
const counts = {};
for (const patch of report.patches ?? []) counts[patch.status] = (counts[patch.status] ?? 0) + 1;
const summary = Object.entries(counts).map(([key, value]) => `${key}=${value}`).join(", ") || "none";
console.error(`[INFO] feature patch summary: ${summary}`);
NODE
}

patch_report_has_changes() {
    local patch_report="$1"
    node - "$patch_report" "$SCRIPT_DIR/scripts/lib/patch-report.js" <<'NODE'
const fs = require("node:fs");
const [reportPath, helperPath] = process.argv.slice(2);
const { reportHasPatchChanges } = require(helperPath);
const report = JSON.parse(fs.readFileSync(reportPath, "utf8"));
process.exit(reportHasPatchChanges(report) ? 0 : 1);
NODE
}

patch_report_has_only_required_core_changes() {
    local patch_report="$1"
    node - "$patch_report" <<'NODE'
const fs = require("node:fs");
const report = JSON.parse(fs.readFileSync(process.argv[2], "utf8"));
const changed = (report.patches ?? []).filter((patch) => patch.status === "applied");
const valid = changed.length > 0 && changed.every((patch) =>
  patch.sourceKind === "core" && patch.ciPolicy === "required-upstream");
process.exit(valid ? 0 : 1);
NODE
}

# Hash an extracted archive tree by relative path, entry type, mode and content.
# Timestamps are intentionally excluded: archive classification must remain
# correct on filesystems with coarse mtimes and when clocks move backwards.
asar_tree_content_digest() {
    local root="$1"
    local excluded_root="${2:-}"
    node - "$root" "$excluded_root" <<'NODE'
const crypto = require("node:crypto");
const fs = require("node:fs");
const path = require("node:path");
const [root, excludedRoot] = process.argv.slice(2);
const digest = crypto.createHash("sha256");
const visit = (directory, relativeDirectory = "") => {
  const entries = fs.readdirSync(directory, { withFileTypes: true })
    .sort((left, right) => left.name.localeCompare(right.name, "en"));
  for (const entry of entries) {
    const relative = path.join(relativeDirectory, entry.name);
    if (excludedRoot && (relative === excludedRoot || relative.startsWith(`${excludedRoot}${path.sep}`))) {
      continue;
    }
    const absolute = path.join(directory, entry.name);
    const stat = fs.lstatSync(absolute);
    const type = stat.isDirectory() ? "directory" : stat.isFile() ? "file" :
      stat.isSymbolicLink() ? "symlink" : "unsupported";
    if (type === "unsupported") throw new Error(`Unsupported extracted ASAR entry: ${absolute}`);
    digest.update(`${type}\0${relative}\0${stat.mode & 0o777}\0`);
    if (type === "directory") visit(absolute, relative);
    else if (type === "file") digest.update(fs.readFileSync(absolute));
    else digest.update(fs.readlinkSync(absolute));
    digest.update("\0");
  }
};
visit(path.resolve(root));
process.stdout.write(digest.digest("hex"));
NODE
}

record_patch_report_asar_hashes() {
    local patch_report="$1"
    local upstream_sha="$2"
    local output_sha="$3"
    local preserved_byte_for_byte="$4"
    node - "$patch_report" "$upstream_sha" "$output_sha" "$preserved_byte_for_byte" <<'NODE'
const fs = require("node:fs");
const [reportPath, upstreamSha, outputSha, preserved] = process.argv.slice(2);
const report = JSON.parse(fs.readFileSync(reportPath, "utf8"));
report.upstreamAppAsar = { sha256: upstreamSha, preservedByteForByte: preserved === "true" };
report.outputAppAsar = { sha256: outputSha };
fs.writeFileSync(reportPath, `${JSON.stringify(report, null, 2)}\n`);
NODE
}

write_empty_feature_patch_report() {
    local report_path="$1"
    local app_asar="$2"
    local webview_asar="$3"
    mkdir -p "$(dirname "$report_path")"
    node - "$report_path" "$app_asar" "$webview_asar" "$SCRIPT_DIR/scripts/lib/patch-report.js" <<'NODE'
const crypto = require("node:crypto");
const fs = require("node:fs");
const [reportPath, asarPath, webviewPath, helperPath] = process.argv.slice(2);
const { createPatchReport } = require(helperPath);
const sha256 = (file) => crypto.createHash("sha256").update(fs.readFileSync(file)).digest("hex");
const report = createPatchReport();
report.upstreamAppAsar = {
  sha256: sha256(asarPath),
  preservedByteForByte: true,
};
report.outputAppAsar = { sha256: sha256(asarPath) };
report.upstreamWebviewAsar = { sha256: sha256(webviewPath), preservedByteForByte: true };
report.outputWebviewAsar = { sha256: sha256(webviewPath) };
fs.writeFileSync(reportPath, `${JSON.stringify(report, null, 2)}\n`);
NODE
}

record_patch_report_webview_hashes() {
    local patch_report="$1"
    local upstream_sha="$2"
    local output_sha="$3"
    local preserved_byte_for_byte="$4"
    node - "$patch_report" "$upstream_sha" "$output_sha" "$preserved_byte_for_byte" <<'NODE'
const fs = require("node:fs");
const [reportPath, upstreamSha, outputSha, preserved] = process.argv.slice(2);
const report = JSON.parse(fs.readFileSync(reportPath, "utf8"));
report.upstreamWebviewAsar = { sha256: upstreamSha, preservedByteForByte: preserved === "true" };
report.outputWebviewAsar = { sha256: outputSha };
fs.writeFileSync(reportPath, `${JSON.stringify(report, null, 2)}\n`);
NODE
}

# Resolve the ASAR CLI to a real executable path and invoke it directly.
#
# `npx --yes @electron/asar` re-parses its arguments through a shell on POSIX,
# and that shell performs brace expansion: the `{*.node,*.so,*.dylib}` unpack
# glob and multi-directory `--unpack-dir "{a,b}"` patterns reach asar as
# separate words, so asar silently honors only the first alternative. Calling
# the resolved CLI keeps glob arguments intact.
resolve_asar_command() {
    if [ -n "${CODEX_ASAR_BIN:-}" ]; then
        [ -x "$CODEX_ASAR_BIN" ] || error "Configured ASAR tool is not executable: $CODEX_ASAR_BIN"
        printf '%s\n' "$CODEX_ASAR_BIN"
        return 0
    fi

    # The Ubuntu/Debian nodejs package ships node without npm/npx, and
    # check_deps() can only warn. Fail with actionable guidance here.
    command -v npx >/dev/null 2>&1 || error \
        "npx is required to patch app.asar with enabled feature descriptors, but was not found on PATH." \
        "Install npm (Debian/Ubuntu: sudo apt install npm) or make the version-manager Node bin directory" \
        "visible to this shell, then retry."

    local asar_cli
    asar_cli="$(npx --yes --package=@electron/asar -- sh -c 'command -v asar' 2>/dev/null | tail -n 1)"
    [ -n "$asar_cli" ] && [ -x "$asar_cli" ] || error \
        "Could not resolve the @electron/asar CLI through npx." \
        "Set CODEX_ASAR_BIN to an existing asar executable, then retry." \
        "Resolved path: ${asar_cli:-<none>}"
    printf '%s\n' "$asar_cli"
}

stage_repacked_asar() {
    local packed="$1"
    local destination="$2"
    mv "$packed" "$destination"
    remove_tree_safely "$destination.unpacked"
    if [ -d "$packed.unpacked" ]; then
        mv "$packed.unpacked" "$destination.unpacked"
    fi
}

patch_asar() {
    local app_dir="$1"
    local resources_dir="$app_dir/resources"
    local app_asar="$resources_dir/app.asar"
    local webview_asar="$resources_dir/webview.asar"
    local patch_report_json="${CODEX_PATCH_REPORT_JSON:-$WORK_DIR/patch-report.json}"
    local descriptor_count
    local core_descriptor_count
    local unpack_dir_pattern
    local upstream_sha
    local patched_sha
    local upstream_webview_sha
    local patched_webview_sha
    local app_changed
    local webview_changed
    local app_tree_before
    local webview_tree_before
    local -a asar_command
    local -a asar_pack_command

    [ -f "$app_asar" ] || error "app.asar not found in $resources_dir"
    [ -f "$webview_asar" ] || error "webview.asar not found in $resources_dir"
    core_descriptor_count="$(node - "$SCRIPT_DIR/scripts/patches/runner.js" <<'NODE'
const { corePatchDescriptors } = require(process.argv[2]);
process.stdout.write(String(corePatchDescriptors().length));
NODE
)"
    descriptor_count="$(node "$SCRIPT_DIR/scripts/lib/linux-features.js" --patch-descriptor-count)"
    descriptor_count="$((descriptor_count + core_descriptor_count))"
    if [ "$descriptor_count" -eq 0 ]; then
        info "No ASAR feature descriptors enabled; preserving official ASARs byte-for-byte"
        write_empty_feature_patch_report "$patch_report_json" "$app_asar" "$webview_asar"
        CODEX_PATCH_REPORT_RESOLVED="$patch_report_json"
        return 0
    fi

    asar_command=("$(resolve_asar_command)")

    upstream_sha="$(sha256sum "$app_asar" | awk '{print $1}')"
    upstream_webview_sha="$(sha256sum "$webview_asar" | awk '{print $1}')"
    info "Extracting temporary app.asar and webview.asar copies for $descriptor_count active descriptor(s)"
    "${asar_command[@]}" list --is-pack "$app_asar" > "$WORK_DIR/app.asar.upstream-layout"
    "${asar_command[@]}" list --is-pack "$webview_asar" > "$WORK_DIR/webview.asar.upstream-layout"
    "${asar_command[@]}" extract "$app_asar" "$WORK_DIR/app-extracted"
    "${asar_command[@]}" extract "$webview_asar" "$WORK_DIR/webview-extracted"
    [ -d "$WORK_DIR/webview-extracted/webview" ] || error "webview.asar is missing its webview root"
    mv "$WORK_DIR/webview-extracted/webview" "$WORK_DIR/app-extracted/webview"
    if [ -d "$resources_dir/app.asar.unpacked" ]; then
        cp -a "$resources_dir/app.asar.unpacked/." "$WORK_DIR/app-extracted/"
    fi

    app_tree_before="$(asar_tree_content_digest "$WORK_DIR/app-extracted" webview)"
    webview_tree_before="$(asar_tree_content_digest "$WORK_DIR/app-extracted/webview")"
    mkdir -p "$(dirname "$patch_report_json")"
    node "$SCRIPT_DIR/scripts/patch-linux-window-ui.js" \
        --report-json "$patch_report_json" \
        --enforce-critical \
        "$WORK_DIR/app-extracted"
    print_patch_report_summary "$patch_report_json"

    app_changed=false
    webview_changed=false
    if [ "$(asar_tree_content_digest "$WORK_DIR/app-extracted" webview)" != "$app_tree_before" ]; then
        app_changed=true
    fi
    if [ "$(asar_tree_content_digest "$WORK_DIR/app-extracted/webview")" != "$webview_tree_before" ]; then
        webview_changed=true
    fi

    if ! patch_report_has_changes "$patch_report_json"; then
        if [ "$app_changed" = true ] || [ "$webview_changed" = true ]; then
            error "ASAR contents changed without an applied patch-report entry"
        fi
        info "No ASAR descriptor changed the current bundle; preserving official app.asar byte-for-byte"
        record_patch_report_asar_hashes "$patch_report_json" "$upstream_sha" "$upstream_sha" true
        record_patch_report_webview_hashes "$patch_report_json" "$upstream_webview_sha" "$upstream_webview_sha" true
        CODEX_PATCH_REPORT_RESOLVED="$patch_report_json"
        return 0
    fi
    if [ "$app_changed" = false ] && [ "$webview_changed" = false ]; then
        error "Patch report recorded applied descriptors without an ASAR content change"
    fi

    mv "$WORK_DIR/app-extracted/webview" "$WORK_DIR/webview-extracted/webview"
    if [ "$app_changed" = true ]; then
        node "$SCRIPT_DIR/scripts/patches/lib/asar-layout.js" \
            "$WORK_DIR/app.asar.upstream-layout" "$WORK_DIR/app-extracted" \
            "$WORK_DIR/app.asar.ordering" "$WORK_DIR/app.asar.unpack-dir-pattern"
        unpack_dir_pattern="$(<"$WORK_DIR/app.asar.unpack-dir-pattern")"
        asar_pack_command=("${asar_command[@]}" pack "$WORK_DIR/app-extracted" "$WORK_DIR/app.asar" \
            --ordering "$WORK_DIR/app.asar.ordering" --unpack "{*.node,*.so,*.dylib}")
        if [ -n "$unpack_dir_pattern" ]; then asar_pack_command+=(--unpack-dir "$unpack_dir_pattern"); fi
        "${asar_pack_command[@]}"
        "${asar_command[@]}" list --is-pack "$WORK_DIR/app.asar" > "$WORK_DIR/app.asar.output-layout"
        node "$SCRIPT_DIR/scripts/patches/lib/asar-layout.js" verify "$WORK_DIR/app.asar.upstream-layout" "$WORK_DIR/app.asar.output-layout"
        stage_repacked_asar "$WORK_DIR/app.asar" "$app_asar"
    fi
    if [ "$webview_changed" = true ]; then
        node "$SCRIPT_DIR/scripts/patches/lib/asar-layout.js" \
            "$WORK_DIR/webview.asar.upstream-layout" "$WORK_DIR/webview-extracted" \
            "$WORK_DIR/webview.asar.ordering" "$WORK_DIR/webview.asar.unpack-dir-pattern"
        unpack_dir_pattern="$(<"$WORK_DIR/webview.asar.unpack-dir-pattern")"
        asar_pack_command=("${asar_command[@]}" pack "$WORK_DIR/webview-extracted" "$WORK_DIR/webview.asar" \
            --ordering "$WORK_DIR/webview.asar.ordering" --unpack "{*.node,*.so,*.dylib}")
        if [ -n "$unpack_dir_pattern" ]; then asar_pack_command+=(--unpack-dir "$unpack_dir_pattern"); fi
        "${asar_pack_command[@]}"
        "${asar_command[@]}" list --is-pack "$WORK_DIR/webview.asar" > "$WORK_DIR/webview.asar.output-layout"
        node "$SCRIPT_DIR/scripts/patches/lib/asar-layout.js" verify "$WORK_DIR/webview.asar.upstream-layout" "$WORK_DIR/webview.asar.output-layout"
        stage_repacked_asar "$WORK_DIR/webview.asar" "$webview_asar"
    fi
    patched_sha="$(sha256sum "$app_asar" | awk '{print $1}')"
    patched_webview_sha="$(sha256sum "$webview_asar" | awk '{print $1}')"
    record_patch_report_asar_hashes "$patch_report_json" "$upstream_sha" "$patched_sha" "$([ "$app_changed" = false ] && echo true || echo false)"
    record_patch_report_webview_hashes "$patch_report_json" "$upstream_webview_sha" "$patched_webview_sha" "$([ "$webview_changed" = false ] && echo true || echo false)"
    CODEX_PATCH_REPORT_RESOLVED="$patch_report_json"
}

inspect_upstream_linux_package() {
    local app_dir="$1"
    local report_dir="${REPORT_DIR:-${REBUILD_REPORT_DIR:-$SCRIPT_DIR/dist-next/rebuild}}"
    local app_asar="$app_dir/resources/app.asar"
    local webview_asar="$app_dir/resources/webview.asar"
    local patch_report="$report_dir/patch-report.json"
    mkdir -p "$report_dir"
    write_empty_feature_patch_report "$patch_report" "$app_asar" "$webview_asar"
    info "Inspection report: $patch_report"
}

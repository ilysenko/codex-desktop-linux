#!/usr/bin/env node
"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");

const flake = fs.readFileSync(path.resolve(__dirname, "../../flake.nix"), "utf8");

test("directory installer retains the selected Mini helper in its runtime closure", () => {
  const closure = flake.slice(flake.indexOf("installerRuntimeClosure ="), flake.indexOf("installerPreviousRuntimeClosure ="));
  assert.match(closure, /globalDictationHelper\s+petKwinHelper\s+mcpReaperHelper/);
});

test("Nix Rust dependencies use the checksum-verified static crates.io endpoint", () => {
  assert.match(flake, /staticCratesFetchurl\s*=\s*args:\s*pkgs\.fetchurl/);
  assert.match(flake, /"https:\/\/crates\.io\/api\/v1\/crates"/);
  assert.match(flake, /"https:\/\/static\.crates\.io\/crates"/);
  assert.match(
    flake,
    /staticCratesImportCargoLock\s*=\s*pkgs\.rustPlatform\.importCargoLock\.override/,
  );
  assert.match(
    flake,
    /staticCratesBuildRustPackage\s*=\s*pkgs\.rustPlatform\.buildRustPackage\.override/,
  );

  for (const lockFile of [
    "./Cargo.lock",
    "./global-dictation-linux/Cargo.lock",
    "./linux-features/pet-overlay/kwin-helper/Cargo.lock",
    "./linux-features/mcp-helper-reaper/reaper/Cargo.lock",
    "./nix/watchbound-Cargo.lock",
  ]) {
    assert.ok(
      flake.includes(`cargoLock.lockFile = ${lockFile};`),
      `${lockFile} must use the static crates.io registry mapping`,
    );
  }

  assert.equal((flake.match(/staticCratesBuildRustPackage \{/g) ?? []).length, 5);
  // The Skydive helper builds with a newer toolchain and the same vendoring;
  // its derivation lives in skydive-linux/nix/package.nix.
  assert.match(
    flake,
    /skydiveHelper = import \.\/skydive-linux\/nix\/package\.nix \{[\s\S]*?\}\)\.buildRustPackage\.override \{\s*importCargoLock = staticCratesImportCargoLock;/,
  );
  const skydivePackage = fs.readFileSync(
    path.resolve(__dirname, "../../skydive-linux/nix/package.nix"),
    "utf8",
  );
  assert.ok(skydivePackage.includes("cargoLock.lockFile = ../Cargo.lock;"));
  assert.doesNotMatch(flake, /pkgs\.rustPlatform\.buildRustPackage \{/);
});

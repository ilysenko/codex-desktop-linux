"use strict";

const MARKER = "codexLinuxRemoteControlLoadGateEnabled";
// Both feature descriptors must discover the resolver by its own rollout gate.
const REMOTE_CONNECTIONS_LOADER_ASSET_NEEDLES = Object.freeze(['"4114442250"', '"features.remote_connections"']);

// The configuration resolver owns the Connections loading state. Match its
// local rollout getter rather than rewriting similarly named checks elsewhere.
const OWNER = /(?<prefix>(?<rollout>[A-Za-z_$][\w$]*)=[A-Za-z_$][\w$]*\([A-Za-z_$][\w$]*\.[A-Za-z_$][\w$]*,"4114442250"\);return!function\((?<config>[A-Za-z_$][\w$]*),(?<fallback>[A-Za-z_$][\w$]*)\)\{)(?<patched>\/\*codexLinuxRemoteControlLoadGateEnabled\*\/if\(typeof navigator!="undefined"&&navigator\.userAgent\.includes\("Linux"\)\)return!0;)?if\(!0===\k<config>\?\.\["features\.remote_connections"\]\)return!0;let (?<features>[A-Za-z_$][\w$]*)=\k<config>\?\.features;return null==\k<features>\|\|"object"!=typeof \k<features>\|\|Array\.isArray\(\k<features>\)\?\k<fallback>:Object\.getOwnPropertyDescriptor\(\k<features>,"remote_connections"\)\?\.value===!0\|\|\k<fallback>\}\([A-Za-z_$][\w$]*\?\.config,\k<rollout>\)\?[A-Za-z_$][\w$]*\?"loading":"disabled":"enabled"/gu;

function patchRemoteConnectionsLoader(source) {
  const matches = [...source.matchAll(OWNER)];
  if (matches.length !== 1) return null;
  const [match] = matches;
  const markers = source.split(MARKER).length - 1;
  if (markers !== Number(Boolean(match.groups.patched))) return null;
  if (match.groups.patched) return source;
  const start = match.index + match.groups.prefix.length;
  return source.slice(0, start) +
    `/*${MARKER}*/if(typeof navigator!="undefined"&&navigator.userAgent.includes("Linux"))return!0;` +
    source.slice(start);
}

module.exports = { REMOTE_CONNECTIONS_LOADER_ASSET_NEEDLES, patchRemoteConnectionsLoader };

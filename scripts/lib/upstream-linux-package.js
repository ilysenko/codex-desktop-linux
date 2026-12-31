#!/usr/bin/env node
"use strict";

const childProcess = require("node:child_process");
const crypto = require("node:crypto");
const fs = require("node:fs");
const http = require("node:http");
const https = require("node:https");
const os = require("node:os");
const path = require("node:path");
const { pipeline } = require("node:stream/promises");

const DEFAULT_REPOSITORY = "https://persistent.oaistatic.com/codex-app-prod/linux/deb";
const EXPECTED_FINGERPRINT = "3BFA0E4AE8B8CC16A2D9BA684A3B4A566C4660E4";

function mapMachineArch(machine = os.arch()) {
  const normalized = String(machine).trim().toLowerCase();
  if (["x64", "x86_64", "amd64"].includes(normalized)) return "amd64";
  if (["arm64", "aarch64"].includes(normalized)) return "arm64";
  throw new Error(`Unsupported architecture '${machine}'; official packages support amd64 and arm64 only`);
}

function sha256File(filePath) {
  const hash = crypto.createHash("sha256");
  const fd = fs.openSync(filePath, "r");
  try {
    const buffer = Buffer.alloc(1024 * 1024);
    let bytesRead;
    while ((bytesRead = fs.readSync(fd, buffer, 0, buffer.length)) > 0) {
      hash.update(buffer.subarray(0, bytesRead));
    }
  } finally {
    fs.closeSync(fd);
  }
  return hash.digest("hex");
}

function extractClearSignedPayload(source) {
  const lines = String(source).replace(/\r\n/g, "\n").split("\n");
  if (lines.shift() !== "-----BEGIN PGP SIGNED MESSAGE-----") {
    throw new Error("InRelease is not an OpenPGP clear-signed message");
  }
  while (lines.length > 0 && lines.shift() !== "") {}
  const payload = [];
  for (const line of lines) {
    if (line === "-----BEGIN PGP SIGNATURE-----") break;
    payload.push(line.startsWith("- ") ? line.slice(2) : line);
  }
  if (payload.length === 0) throw new Error("InRelease signed payload is empty");
  return payload.join("\n");
}

function parseReleaseSha256(payload) {
  const entries = new Map();
  let inSha256 = false;
  for (const line of String(payload).split(/\r?\n/)) {
    if (/^[A-Za-z0-9]+:/.test(line)) {
      inSha256 = line === "SHA256:";
      continue;
    }
    if (!inSha256) continue;
    const match = line.match(/^\s*([0-9a-f]{64})\s+(\d+)\s+(\S+)\s*$/i);
    if (match) entries.set(match[3], { sha256: match[1].toLowerCase(), size: Number(match[2]) });
  }
  return entries;
}

function parseDeb822(source) {
  return String(source).trim().split(/\n\s*\n/).filter(Boolean).map((paragraph) => {
    const fields = {};
    let current = null;
    for (const line of paragraph.split(/\r?\n/)) {
      if (/^[ \t]/.test(line) && current) {
        fields[current] += `\n${line.slice(1)}`;
        continue;
      }
      const separator = line.indexOf(":");
      if (separator < 1) throw new Error(`Malformed Packages line: ${line}`);
      current = line.slice(0, separator);
      fields[current] = line.slice(separator + 1).trim();
    }
    return fields;
  });
}

function selectChatgptPackage(source, architecture) {
  const matches = parseDeb822(source).filter(
    (entry) => entry.Package === "chatgpt" && entry.Architecture === architecture,
  );
  if (matches.length !== 1) {
    throw new Error(`Expected exactly one chatgpt/${architecture} entry, found ${matches.length}`);
  }
  const entry = matches[0];
  if (!/^\d[0-9A-Za-z.+:~-]*$/.test(entry.Version ?? "")) throw new Error("Invalid chatgpt version in Packages");
  if (!/^pool\/[A-Za-z0-9._+\/-]+\.deb$/.test(entry.Filename ?? "")) throw new Error("Unsafe chatgpt Filename in Packages");
  if (!/^[0-9a-f]{64}$/i.test(entry.SHA256 ?? "")) throw new Error("Invalid chatgpt SHA256 in Packages");
  if (!/^\d+$/.test(entry.Size ?? "")) throw new Error("Invalid chatgpt Size in Packages");
  return {
    package: entry.Package,
    version: entry.Version,
    architecture: entry.Architecture,
    repositoryPath: entry.Filename,
    sha256: entry.SHA256.toLowerCase(),
    size: Number(entry.Size),
    depends: entry.Depends ?? "",
  };
}

function verifyIndexedFile(filePath, expected, label) {
  const stat = fs.statSync(filePath);
  if (stat.size !== expected.size) {
    throw new Error(`${label} size mismatch: expected ${expected.size}, got ${stat.size}`);
  }
  const actual = sha256File(filePath);
  if (actual !== expected.sha256) {
    throw new Error(`${label} SHA256 mismatch: expected ${expected.sha256}, got ${actual}`);
  }
}

function verifyPackageControl(filePath, expected) {
  const result = childProcess.spawnSync("dpkg-deb", ["--field", filePath], { encoding: "utf8" });
  if (result.status !== 0) {
    throw new Error(`Could not read package control metadata for ${filePath}: ${result.stderr?.trim()}`);
  }
  const [control] = parseDeb822(result.stdout);
  for (const [field, key] of [["Package", "package"], ["Version", "version"], ["Architecture", "architecture"]]) {
    if (control?.[field] !== expected[key]) {
      throw new Error(`Package ${field} mismatch: signed index expects ${expected[key]}, got ${control?.[field] ?? "missing"}`);
    }
  }
}

const MAX_DOWNLOAD_REDIRECTS = 20;
const DOWNLOAD_IDLE_TIMEOUT_MS = 300_000;

// Download over node:http(s) (HTTP/1.1), not fetch(): since Node 26, fetch()
// negotiates HTTP/2, whose small flow-control window throttles the ~500 MB
// package to ~1 MB/s on higher-latency links (#1717).
function openDownload(url, idleTimeoutMs, redirectsLeft = MAX_DOWNLOAD_REDIRECTS) {
  return new Promise((resolve, reject) => {
    const target = new URL(url);
    const client = { "http:": http, "https:": https }[target.protocol];
    if (client == null) {
      reject(new Error(`Unsupported download protocol for ${url}`));
      return;
    }
    const request = client.get(target, (response) => {
      const status = response.statusCode;
      if (status >= 300 && status < 400 && response.headers.location != null) {
        response.resume();
        if (redirectsLeft <= 0) {
          reject(new Error(`Too many redirects for ${url}`));
          return;
        }
        let redirect;
        try {
          redirect = new URL(response.headers.location, target);
        } catch {
          reject(new Error(`Invalid redirect URL for ${url}`));
          return;
        }
        openDownload(redirect.href, idleTimeoutMs, redirectsLeft - 1).then(resolve, reject);
        return;
      }
      if (status < 200 || status >= 300) {
        response.resume();
        reject(new Error(`Download failed (${status}) for ${url}`));
        return;
      }
      resolve(response);
    });
    request.setTimeout(idleTimeoutMs, () => {
      const error = new Error(`Download stalled for ${idleTimeoutMs / 1000}s: ${url}`);
      request.res?.destroy(error);
      request.destroy(error);
    });
    request.on("error", reject);
  });
}

async function download(url, destination, options = {}) {
  const log = options.log ?? console.error;
  const started = Date.now();
  let received = 0;
  let total = options.size;
  let waiting = true;
  const label = path.basename(new URL(url).pathname);
  const tty = options.log == null && process.stderr.isTTY && process.env.TERM !== "dumb";
  const clearLine = "\r\x1b[2K";
  const progress = (final = false) => {
    const elapsed = (Date.now() - started) / 1000;
    const mib = bytes => (bytes / 1048576).toFixed(1);
    const percent = total ? `${Math.min(100, received / total * 100).toFixed(1)}%` : "";
    const speed = `${mib(received / Math.max(elapsed, 0.001))} MiB/s`;
    const detail = waiting
      ? `waiting for response (${elapsed.toFixed(0)}s)`
      : `${mib(received)}${total ? ` / ${mib(total)}` : ""} MiB${percent ? ` (${percent})` : ""}, ${speed}`;
    if (!tty) return log(`[INFO] ${label}: ${detail}`);

    // Leave the last column empty to avoid wrapping; shorten the name first.
    const width = (process.stderr.columns || 80) - 1;
    const nameWidth = width - "[INFO] : ".length - detail.length;
    const compact = waiting ? detail : [percent, speed].filter(Boolean).join(", ");
    const line = nameWidth > 0
      ? `[INFO] ${label.length > nameWidth ? `${label.slice(0, nameWidth - 1)}…` : label}: ${detail}`
      : `[INFO] ${detail.length + "[INFO] ".length <= width ? detail : compact}`;
    process.stderr.write(`${clearLine}${line.slice(0, width)}${final ? "\n" : ""}`);
  };
  let ticker;
  if (options.progress) {
    progress();
    ticker = setInterval(progress, options.progressIntervalMs ?? (tty ? 1000 : 10_000));
  }
  let response;
  try {
    response = await openDownload(url, options.idleTimeoutMs ?? DOWNLOAD_IDLE_TIMEOUT_MS);
    waiting = false;
    total ??= Number(response.headers["content-length"]) || undefined;
    fs.mkdirSync(path.dirname(destination), { recursive: true });
    // Open synchronously: createWriteStream(path) opens in the background, so a
    // download that fails early could create the file after the cleanup below.
    const fd = fs.openSync(destination, "w", 0o600);
    await pipeline(response, async function* (source) {
      for await (const chunk of source) {
        received += chunk.length;
        yield chunk;
      }
    }, fs.createWriteStream(destination, { fd }));
    if (options.progress) progress(true);
  } catch (error) {
    if (options.progress && tty) process.stderr.write(clearLine);
    if (response) {
      response.destroy();
      try {
        fs.unlinkSync(destination);
      } catch {}
    }
    throw error;
  } finally {
    clearInterval(ticker);
  }
}

async function resolvePackageBody(metadata, repository, packagePath, options) {
  const log = options.log ?? console.error;
  const cachedPath = options.cacheDir == null
    ? null : path.resolve(options.cacheDir, `${metadata.sha256}.deb`);
  if (cachedPath && fs.existsSync(cachedPath)) {
    if (options.progress) log(`[INFO] Checking cached chatgpt ${metadata.version} (${metadata.architecture})`);
    try {
      if (!fs.lstatSync(cachedPath).isFile()) throw new Error("Cache entry is not a regular file");
      fs.copyFileSync(cachedPath, packagePath, fs.constants.COPYFILE_FICLONE);
      verifyIndexedFile(packagePath, metadata, "Cached package");
      verifyPackageControl(packagePath, metadata);
      if (options.progress) log(`[INFO] Cache hit: ${cachedPath}`);
      return;
    } catch (error) {
      fs.rmSync(packagePath, { force: true });
      if (options.progress) log(`[INFO] Cache invalid; downloading a replacement: ${error.message}`);
    }
  }

  await download(`${repository}/${metadata.repositoryPath}`, packagePath, { ...options, size: metadata.size });
  if (options.progress) log(`[INFO] Verifying downloaded chatgpt ${metadata.version} (${metadata.architecture})`);
  verifyIndexedFile(packagePath, metadata, "Downloaded package");
  verifyPackageControl(packagePath, metadata);
  if (cachedPath) {
    const cacheDir = path.dirname(cachedPath);
    const partialPath = `${cachedPath}.${crypto.randomUUID()}.part`;
    try {
      fs.mkdirSync(cacheDir, { recursive: true });
      // Don't prune entries published by other builds during this write.
      const previousEntries = fs.readdirSync(cacheDir, { withFileTypes: true });
      try {
        fs.copyFileSync(packagePath, partialPath, fs.constants.COPYFILE_FICLONE);
        const existing = fs.lstatSync(cachedPath, { throwIfNoEntry: false });
        if (existing && !existing.isFile()) throw new Error("Cache entry is not a regular file");
        fs.renameSync(partialPath, cachedPath);
      } finally {
        fs.rmSync(partialPath, { force: true });
      }
      if (options.progress) log(`[INFO] Cached package: ${cachedPath}`);
      for (const entry of previousEntries) {
        if (entry.isFile() && /^[a-f0-9]{64}\.deb$/.test(entry.name) && entry.name !== path.basename(cachedPath)) {
          const stalePath = path.join(cacheDir, entry.name);
          if (fs.lstatSync(stalePath, { throwIfNoEntry: false })?.isFile()) {
            fs.rmSync(stalePath, { force: true });
          }
        }
      }
    } catch (error) {
      log(`[WARN] Could not update package cache at ${cacheDir}: ${error.message}`);
    }
  }
}

function verifySigningKey(keyPath, expectedFingerprint = EXPECTED_FINGERPRINT) {
  const result = childProcess.spawnSync(
    "gpg", ["--batch", "--show-keys", "--with-colons", keyPath],
    { encoding: "utf8" },
  );
  if (result.status !== 0) throw new Error(`Could not inspect pinned signing key: ${result.stderr.trim()}`);
  const fingerprints = result.stdout.split(/\r?\n/)
    .filter((line) => line.startsWith("fpr:"))
    .map((line) => line.split(":")[9]);
  if (!fingerprints.includes(expectedFingerprint)) {
    throw new Error(`Pinned signing key does not contain expected fingerprint ${expectedFingerprint}`);
  }
}

function verifyInRelease(inReleasePath, keyPath, expectedFingerprint = EXPECTED_FINGERPRINT) {
  verifySigningKey(keyPath, expectedFingerprint);
  const result = childProcess.spawnSync(
    "gpgv", ["--keyring", keyPath, inReleasePath],
    { encoding: "utf8" },
  );
  if (result.status !== 0) throw new Error(`InRelease signature verification failed: ${result.stderr.trim()}`);
  return extractClearSignedPayload(fs.readFileSync(inReleasePath, "utf8"));
}

function localPackageVerificationFailure(error, context) {
  return new Error(
    `${context}\n` +
    "For an intentional unverified local build, pass --skip-oai-official-sig-verification to install.sh; structural checks still apply.\n" +
    `Cause: ${error instanceof Error ? error.message : String(error)}`,
    { cause: error },
  );
}

async function resolveOfficialPackage(options, expectedFingerprint = EXPECTED_FINGERPRINT) {
  const architecture = mapMachineArch(options.architecture);
  if (options.localPackagePath != null && options.metadataOnly) {
    throw new Error("--local-package cannot be combined with --metadata-only");
  }
  const localPackagePath = options.localPackagePath == null ? null : path.resolve(options.localPackagePath);
  if (localPackagePath != null && !fs.statSync(localPackagePath).isFile()) {
    throw new Error(`Local package must be a file: ${localPackagePath}`);
  }
  const repository = (options.repository ?? DEFAULT_REPOSITORY).replace(/\/+$/, "");
  const outputDir = path.resolve(options.outputDir);
  fs.mkdirSync(outputDir, { recursive: true });

  let metadata;
  try {
    const keyPath = path.join(outputDir, "codex-linux-repository-key.gpg");
    const keyBase64 = fs.readFileSync(options.keyBase64Path, "utf8").replace(/\s+/g, "");
    fs.writeFileSync(keyPath, Buffer.from(keyBase64, "base64"), { mode: 0o600 });

    const inReleasePath = path.join(outputDir, "InRelease");
    await download(`${repository}/dists/stable/InRelease`, inReleasePath, options);
    if (options.progress) (options.log ?? console.error)("[INFO] Verifying stable InRelease signature");
    const releasePayload = verifyInRelease(inReleasePath, keyPath, expectedFingerprint);
    const releaseEntries = parseReleaseSha256(releasePayload);
    const packagesRelative = `main/binary-${architecture}/Packages`;
    const indexedPackages = releaseEntries.get(packagesRelative);
    if (!indexedPackages) throw new Error(`Signed InRelease does not index ${packagesRelative}`);

    const packagesPath = path.join(outputDir, `Packages.${architecture}`);
    await download(`${repository}/dists/stable/${packagesRelative}`, packagesPath, options);
    verifyIndexedFile(packagesPath, indexedPackages, packagesRelative);
    metadata = selectChatgptPackage(fs.readFileSync(packagesPath, "utf8"), architecture);
  } catch (error) {
    if (localPackagePath == null) throw error;
    throw localPackageVerificationFailure(error,
      "Could not fetch or verify the signed stable index for the local package.");
  }

  let packagePath = null;
  if (!options.metadataOnly) {
    packagePath = localPackagePath;
    if (packagePath == null) {
      packagePath = path.join(outputDir, `chatgpt_${metadata.version}_${architecture}.deb`);
      await resolvePackageBody(metadata, repository, packagePath, options);
    }
    if (localPackagePath != null) {
      try {
        if (options.progress) (options.log ?? console.error)("[INFO] Verifying local package against signed stable index");
        verifyIndexedFile(packagePath, metadata, path.basename(packagePath));
        verifyPackageControl(packagePath, metadata);
      } catch (error) {
        const context = typeof error.code === "string"
          ? "Could not read the local package for verification against the current signed stable release."
          : `Local package does not match the current signed stable release (${metadata.version}, ${architecture}).`;
        throw localPackageVerificationFailure(error, context);
      }
    }
  }
  const result = {
    ...metadata, repository, path: packagePath,
    ...(localPackagePath != null ? { explicitlyProvided: true } : {}),
    signatureVerification: "verified",
  };
  fs.writeFileSync(options.metadataPath, `${JSON.stringify(result, null, 2)}\n`);
  return result;
}

async function main() {
  const args = process.argv.slice(2);
  const values = {};
  let progress = false;
  let metadataOnly = false;
  for (let i = 0; i < args.length;) {
    if (args[i] === "--progress") {
      progress = true;
      i += 1;
      continue;
    }
    if (args[i] === "--metadata-only") {
      metadataOnly = true;
      i += 1;
      continue;
    }
    if (!args[i].startsWith("--") || i + 1 >= args.length) {
      throw new Error(`Invalid argument: ${args[i]}`);
    }
    values[args[i]] = args[i + 1];
    i += 2;
  }
  if (!values["--output-dir"] || !values["--metadata"] || !values["--key-base64"]) {
    throw new Error("Usage: upstream-linux-package.js --output-dir DIR --metadata FILE --key-base64 FILE [--arch ARCH] [--repository URL] [--cache-dir DIR] [--progress] [--metadata-only | --local-package FILE]");
  }
  const result = await resolveOfficialPackage({
    outputDir: values["--output-dir"],
    metadataPath: values["--metadata"],
    keyBase64Path: values["--key-base64"],
    architecture: values["--arch"] ?? os.arch(),
    repository: values["--repository"],
    metadataOnly,
    progress,
    cacheDir: values["--cache-dir"],
    localPackagePath: values["--local-package"],
  });
  process.stdout.write(`${result.path ?? values["--metadata"]}\n`);
}

if (require.main === module) {
  main().catch((error) => {
    console.error(`ERROR: ${error.message}`);
    process.exit(1);
  });
}

module.exports = {
  download,
  EXPECTED_FINGERPRINT,
  extractClearSignedPayload,
  mapMachineArch,
  parseDeb822,
  parseReleaseSha256,
  resolveOfficialPackage,
  selectChatgptPackage,
  sha256File,
  verifyIndexedFile,
  verifyPackageControl,
  verifyInRelease,
  verifySigningKey,
};

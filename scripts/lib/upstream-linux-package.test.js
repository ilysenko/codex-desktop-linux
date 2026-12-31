"use strict";

const assert = require("node:assert/strict");
const childProcess = require("node:child_process");
const { once } = require("node:events");
const fs = require("node:fs");
const http = require("node:http");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");

const {
  download,
  extractClearSignedPayload,
  mapMachineArch,
  parseReleaseSha256,
  selectChatgptPackage,
  resolveOfficialPackage,
  sha256File,
  verifyIndexedFile,
  verifyInRelease,
} = require("./upstream-linux-package.js");
const { makeDeb } = require("../../tests/lib/upstream-package-fixture.js");

function run(command, args, options = {}) {
  return childProcess.execFileSync(command, args, { encoding: "utf8", ...options });
}

function createSigningFixture(root, identity) {
  const home = path.join(root, identity.replace(/\W/g, "-"));
  fs.mkdirSync(home, { mode: 0o700 });
  run("gpg", [
    "--homedir", home,
    "--batch", "--pinentry-mode", "loopback", "--passphrase", "",
    "--quick-generate-key", identity, "rsa2048", "sign", "0",
  ]);
  const listing = run("gpg", ["--homedir", home, "--batch", "--with-colons", "--list-keys"]);
  const fingerprint = listing.split(/\r?\n/).find((line) => line.startsWith("fpr:"))?.split(":")[9];
  assert.match(fingerprint, /^[0-9A-F]{40}$/);
  const keyPath = path.join(root, `${identity.replace(/\W/g, "-")}.gpg`);
  childProcess.execFileSync("gpg", ["--homedir", home, "--batch", "--output", keyPath, "--export", fingerprint]);
  return { fingerprint, home, keyPath };
}

test("architecture mapping supports only official architectures", () => {
  assert.equal(mapMachineArch("x86_64"), "amd64");
  assert.equal(mapMachineArch("aarch64"), "arm64");
  assert.throws(() => mapMachineArch("armv7l"), /Unsupported architecture/);
});

test("signed Release SHA256 and Packages metadata are parsed strictly", () => {
  const payload = [
    "Codename: stable",
    "SHA256:",
    ` ${"a".repeat(64)} 123 main/binary-amd64/Packages`,
    "SHA512:",
    ` ${"b".repeat(128)} 123 main/binary-amd64/Packages`,
  ].join("\n");
  assert.deepEqual(parseReleaseSha256(payload).get("main/binary-amd64/Packages"), {
    sha256: "a".repeat(64), size: 123,
  });

  const packages = [
    "Package: chatgpt",
    "Version: 26.803.81509",
    "Architecture: amd64",
    "Filename: pool/main/c/chatgpt/chatgpt_26.803.81509_amd64.deb",
    "Size: 42",
    `SHA256: ${"c".repeat(64)}`,
    "Depends: libgtk-3-0, libnss3",
  ].join("\n");
  assert.equal(selectChatgptPackage(packages, "amd64").version, "26.803.81509");
  assert.throws(() => selectChatgptPackage(packages, "arm64"), /found 0/);
  assert.throws(() => selectChatgptPackage(packages.replace("Package: chatgpt", "Package: other"), "amd64"), /found 0/);
  assert.throws(() => selectChatgptPackage(packages.replace("pool/main", "../escape"), "amd64"), /Unsafe/);
});

test("indexed file verification rejects size and SHA256 mismatches", (t) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "codex-index-test-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const filePath = path.join(root, "Packages");
  fs.writeFileSync(filePath, "trusted bytes");
  assert.throws(() => verifyIndexedFile(filePath, { size: 1, sha256: "0".repeat(64) }, "Packages"), /size mismatch/);
  assert.throws(() => verifyIndexedFile(filePath, { size: 13, sha256: "0".repeat(64) }, "Packages"), /SHA256 mismatch/);
});

test("InRelease verification accepts the signing key and rejects tampering or a wrong key", { timeout: 30000 }, (t) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "codex-inrelease-test-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const signer = createSigningFixture(root, "Codex Fixture Signer");
  const wrong = createSigningFixture(root, "Wrong Fixture Signer");
  const releasePath = path.join(root, "Release");
  const inReleasePath = path.join(root, "InRelease");
  fs.writeFileSync(releasePath, `Codename: stable\nSHA256:\n ${"d".repeat(64)} 1 main/binary-amd64/Packages\n`);
  childProcess.execFileSync("gpg", [
    "--homedir", signer.home,
    "--batch", "--yes", "--pinentry-mode", "loopback", "--passphrase", "",
    "--output", inReleasePath, "--clearsign", releasePath,
  ]);

  const payload = verifyInRelease(inReleasePath, signer.keyPath, signer.fingerprint);
  assert.equal(parseReleaseSha256(payload).size, 1);
  assert.throws(() => verifyInRelease(inReleasePath, wrong.keyPath, signer.fingerprint), /expected fingerprint/);
  assert.throws(() => verifyInRelease(inReleasePath, wrong.keyPath, wrong.fingerprint), /signature verification failed/);

  const tamperedPath = path.join(root, "tampered-InRelease");
  fs.writeFileSync(tamperedPath, fs.readFileSync(inReleasePath, "utf8").replace("Codename: stable", "Codename: testing"));
  assert.throws(() => verifyInRelease(tamperedPath, signer.keyPath, signer.fingerprint), /signature verification failed/);
  assert.match(extractClearSignedPayload(fs.readFileSync(inReleasePath, "utf8")), /Codename: stable/);
});

test("signed resolution verifies local packages without downloading their bodies and fails closed", { timeout: 30000 }, async (t) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "codex-local-signed-package-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const signer = createSigningFixture(root, "Local Package Signer");
  const wrong = createSigningFixture(root, "Other Package Signer");
  const keyBase64Path = path.join(root, "key.base64");
  fs.writeFileSync(keyBase64Path, fs.readFileSync(signer.keyPath).toString("base64"));
  let handleRequest = null;
  const server = http.createServer((request, response) => handleRequest(request, response));
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => new Promise(resolve => server.close(resolve)));
  const repository = `http://127.0.0.1:${server.address().port}`;
  // Downloads must not go through fetch(): Node 26 negotiates HTTP/2 there,
  // which throttles the large package body (#1717).
  t.mock.method(globalThis, "fetch", async () => {
    throw new Error("download() must not use fetch()");
  });
  const cases = [
    { name: "local amd64" },
    { name: "local arm64", architecture: "arm64" },
    { name: "downloaded amd64", download: true },
    { name: "downloaded without persistent cache", download: true, noCache: true },
    { name: "invalid cache directory still returns verified output", download: true, invalidCacheDir: true },
    { name: "failed cache publish preserves old entries", download: true, failCachePublish: true },
    { name: "current digest symlink is left untouched", download: true, cacheSymlink: true },
    { name: "downloaded through redirect", download: true, redirect: true },
    { name: "downloaded arm64", architecture: "arm64", download: true },
    { name: "tampered signature", tamperSignature: true, error: /signature verification failed/ },
    { name: "wrong signer", wrongSigner: true, error: /signature verification failed/ },
    { name: "wrong pinned key", wrongKey: true, error: /expected fingerprint/ },
    { name: "unsigned index", unsigned: true, error: /signature verification failed/ },
    { name: "index hash mismatch", tamperIndex: true, error: /Packages.*SHA256 mismatch/ },
    { name: "local hash mismatch", tamperPackage: true, mismatch: true, error: /SHA256 mismatch/ },
    { name: "local size mismatch", tamperSize: true, mismatch: true, error: /size mismatch/ },
    { name: "wrong control package", packageName: "other", mismatch: true, error: /Package Package mismatch/ },
    { name: "wrong control version", version: "26.1020.1", mismatch: true, error: /Package Version mismatch/ },
    { name: "wrong control architecture", controlArchitecture: "arm64", mismatch: true, error: /Package Architecture mismatch/ },
    { name: "missing index architecture", missingArchitecture: true, error: /does not index/ },
    { name: "unsupported architecture", architecture: "armv7l", error: /Unsupported architecture/ },
    { name: "unavailable signed index", unavailable: true, error: /Download failed \(503\)/ },
    { name: "index network failure", networkFailure: true, error: /socket hang up|ECONNRESET/ },
    { name: "remote package hash mismatch", download: true, tamperDownload: true, error: /SHA256 mismatch/ },
    { name: "truncated package download", download: true, truncateDownload: true, error: /aborted|ECONNRESET|Premature close/ },
    { name: "redirect loop", download: true, redirectLoop: true, error: /Too many redirects/ },
  ];
  for (const scenario of cases) {
    await t.test(scenario.name, async (t) => {
      const current = fs.mkdtempSync(path.join(root, "case-"));
      const architecture = scenario.architecture ?? "amd64";
      const file = makeDeb(current, {
        packageName: scenario.packageName,
        version: scenario.version,
        architecture: scenario.controlArchitecture ?? architecture,
      });
      const body = fs.readFileSync(file);
      const packageRelative = "pool/main/c/chatgpt/input.deb";
      const packagesRelative = `main/binary-${architecture}/Packages`;
      const packages = Buffer.from([
        "Package: chatgpt", "Version: 26.1021.22027", `Architecture: ${architecture}`,
        `Filename: ${packageRelative}`, `Size: ${body.length}`, `SHA256: ${sha256File(file)}`, "",
      ].join("\n"));
      const packagesPath = path.join(current, "Packages");
      fs.writeFileSync(packagesPath, packages);
      const releasePath = path.join(current, "Release");
      fs.writeFileSync(releasePath, `Codename: stable\nSHA256:\n ${sha256File(packagesPath)} ${packages.length} ${scenario.missingArchitecture ? "other/Packages" : packagesRelative}\n`);
      const inReleasePath = path.join(current, "InRelease");
      childProcess.execFileSync("gpg", [
        "--homedir", scenario.wrongSigner ? wrong.home : signer.home,
        "--batch", "--yes", "--pinentry-mode", "loopback", "--passphrase", "",
        "--output", inReleasePath, "--clearsign", releasePath,
      ]);
      let inRelease = fs.readFileSync(inReleasePath, "utf8");
      if (scenario.tamperSignature) inRelease = inRelease.replace("Codename: stable", "Codename: changed");
      if (scenario.unsigned) inRelease = fs.readFileSync(releasePath, "utf8");
      if (scenario.tamperPackage) {
        const changed = Buffer.from(body); changed[changed.length - 1] ^= 1;
        fs.writeFileSync(file, changed);
      }
      if (scenario.tamperSize) fs.appendFileSync(file, "extra");
      const fixtureKey = scenario.wrongKey ? path.join(current, "wrong.base64") : keyBase64Path;
      if (scenario.wrongKey) fs.writeFileSync(fixtureKey, fs.readFileSync(wrong.keyPath).toString("base64"));
      const requested = [];
      const unexpected = [];
      handleRequest = (request, response) => {
        const url = request.url;
        requested.push(url);
        if (scenario.unavailable) {
          response.writeHead(503); response.end("unavailable");
        } else if (scenario.networkFailure) {
          request.socket.destroy();
        } else if (url === "/dists/stable/InRelease") {
          response.end(inRelease);
        } else if (url === `/dists/stable/${packagesRelative}`) {
          response.end(scenario.tamperIndex ? packages.toString().replace("26.1021", "26.1022") : packages);
        } else if (url === `/${packageRelative}` && (scenario.redirect || scenario.redirectLoop)) {
          response.writeHead(302, { location: scenario.redirectLoop ? url : "/pool/redirected/input.deb" });
          response.end();
        } else if (url === `/${packageRelative}` || url === "/pool/redirected/input.deb") {
          if (scenario.tamperDownload) {
            const changed = Buffer.from(body); changed[changed.length - 1] ^= 1;
            response.end(changed);
          } else if (scenario.truncateDownload) {
            response.writeHead(200, { "content-length": body.length });
            response.write(body.subarray(0, body.length >> 1), () => request.socket.destroy());
          } else {
            response.end(body);
          }
        } else {
          unexpected.push(url);
          response.writeHead(404); response.end();
        }
      };
      const options = {
        architecture, repository, keyBase64Path: fixtureKey,
        ...(!scenario.noCache ? { cacheDir: path.join(current, "cache") } : {}),
        outputDir: path.join(current, "verified"), metadataPath: path.join(current, "metadata.json"),
        ...(scenario.download ? {} : { localPackagePath: file }),
      };
      const cacheMessages = [];
      const staleName = `${"a".repeat(64)}.deb`;
      const unusedNames = ["notes.deb", `${"b".repeat(64)}.deb`, `${"c".repeat(64)}.deb`, `${"d".repeat(64)}.part`];
      if (scenario.invalidCacheDir || scenario.failCachePublish || scenario.cacheSymlink) {
        options.log = message => cacheMessages.push(message);
      }
      if (scenario.invalidCacheDir) fs.writeFileSync(options.cacheDir, "not a directory");
      if (scenario.download && !scenario.error && !scenario.noCache && !scenario.invalidCacheDir) {
        fs.mkdirSync(options.cacheDir);
        fs.writeFileSync(path.join(options.cacheDir, staleName), "previous package");
        fs.writeFileSync(path.join(options.cacheDir, unusedNames[0]), "unrelated");
        fs.mkdirSync(path.join(options.cacheDir, unusedNames[1]));
        fs.symlinkSync(unusedNames[0], path.join(options.cacheDir, unusedNames[2]));
        fs.writeFileSync(path.join(options.cacheDir, unusedNames[3]), "in progress");
      }
      const linkedCache = scenario.cacheSymlink
        ? path.join(options.cacheDir, `${sha256File(file)}.deb`) : null;
      if (linkedCache) fs.symlinkSync(file, linkedCache);
      if (scenario.failCachePublish) {
        t.mock.method(fs, "renameSync", () => { throw new Error("cache publication denied"); });
      }
      if (scenario.error) {
        await assert.rejects(resolveOfficialPackage(options, signer.fingerprint), (error) => {
          assert.match(error.message, scenario.error);
          if (scenario.download || architecture === "armv7l") {
            assert.doesNotMatch(error.message, /--skip-oai-official-sig-verification/);
          } else {
            assert.match(error.message, scenario.mismatch
              ? /Local package does not match the current signed stable release/
              : /Could not fetch or verify the signed stable index/);
            assert.match(error.message, /intentional unverified local build/);
            assert.match(error.message, /--skip-oai-official-sig-verification/);
            assert.ok(error.cause instanceof Error);
            assert.match(error.cause.message, scenario.error);
          }
          return true;
        });
        assert.equal(fs.existsSync(options.metadataPath), false);
        if (scenario.download && fs.existsSync(options.cacheDir)) {
          assert.deepEqual(fs.readdirSync(options.cacheDir), [], "failed downloads never enter cache");
        }
      } else {
        const result = await resolveOfficialPackage(options, signer.fingerprint);
        assert.equal(result.signatureVerification, "verified");
        assert.equal(result.version, "26.1021.22027");
        assert.equal(result.architecture, architecture);
        assert.equal(result.sha256, sha256File(file));
        if (!scenario.download) {
          assert.equal(result.path, file);
          assert.equal(result.explicitlyProvided, true);
        }
        if (scenario.download) assert.equal(path.dirname(result.path), options.outputDir);
        if (scenario.invalidCacheDir || scenario.failCachePublish || scenario.cacheSymlink) {
          assert.deepEqual(fs.readFileSync(result.path), body);
          assert.equal(JSON.parse(fs.readFileSync(options.metadataPath)).path, result.path);
          assert.equal(cacheMessages.length, 1);
          assert.match(cacheMessages[0], /^\[WARN\] /);
          if (linkedCache) assert.equal(fs.readlinkSync(linkedCache), file);
          if (scenario.failCachePublish || linkedCache) {
            assert.deepEqual(fs.readdirSync(options.cacheDir).sort(), [staleName, ...unusedNames, ...(linkedCache ? [path.basename(linkedCache)] : [])].sort());
          }
        } else if (scenario.download && !scenario.noCache) {
          const cachePath = path.join(options.cacheDir, `${result.sha256}.deb`);
          assert.deepEqual(fs.readFileSync(cachePath), body);
          assert.deepEqual(fs.readdirSync(options.cacheDir).sort(), [path.basename(cachePath), ...unusedNames].sort());
          options.progress = true;
          const messages = [];
          options.log = message => messages.push(message);
          requested.length = 0;
          const cached = await resolveOfficialPackage(options, signer.fingerprint);
          assert.equal(cached.path, result.path);
          assert.equal(requested.length, 2, "cache hits still fetch both signed metadata files");
          assert.equal(requested.some(url => url.includes("/pool/")), false);
          assert.ok(messages.some(message => /^\[INFO\] Cache hit:/.test(message)));
          fs.unlinkSync(cached.path);
          assert.ok(fs.existsSync(cachePath), "callers can move or delete their output without consuming the cache");
          const copyFileSync = fs.copyFileSync;
          const copy = t.mock.method(fs, "copyFileSync", (source, ...args) => {
            if (source === cachePath) fs.appendFileSync(cachePath, "corrupt");
            return copyFileSync(source, ...args);
          });
          requested.length = 0;
          await resolveOfficialPackage(options, signer.fingerprint);
          copy.mock.restore();
          assert.equal(requested.some(url => url.includes("/pool/")), true, "a corrupt cache snapshot is replaced");
          assert.deepEqual(fs.readFileSync(cachePath), body);
          inRelease = inRelease.replace("Codename: stable", "Codename: changed");
          await assert.rejects(resolveOfficialPackage(options, signer.fingerprint), /signature verification failed/);
          assert.deepEqual(fs.readdirSync(options.cacheDir).sort(), [path.basename(cachePath), ...unusedNames].sort());
        }
      }
      assert.equal(requested.some(url => url.includes("/pool/")), scenario.download === true);
      assert.deepEqual(unexpected, []);
      if (scenario.redirect) assert.ok(requested.includes("/pool/redirected/input.deb"));
      if (scenario.truncateDownload || scenario.redirectLoop) {
        assert.deepEqual(fs.readdirSync(options.outputDir).filter(name => name.endsWith(".deb")), []);
      }
    });
  }
});

test("local-package CLI explains unavailable signed metadata and the explicit unverified option", async (t) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "codex-local-verification-message-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const file = makeDeb(path.join(root, "package"));
  const requested = [];
  const server = http.createServer((request, response) => {
    requested.push(request.url);
    response.writeHead(503); response.end("fixture index unavailable");
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => new Promise(resolve => server.close(resolve)));
  const metadataPath = path.join(root, "metadata.json");
  const child = childProcess.spawn(process.execPath, [
    path.join(__dirname, "upstream-linux-package.js"),
    "--output-dir", path.join(root, "verified"), "--metadata", metadataPath,
    "--key-base64", path.resolve(__dirname, "../../assets/openai-codex-linux-repository-key.gpg.base64"),
    "--arch", "amd64", "--repository", `http://127.0.0.1:${server.address().port}`,
    "--local-package", file,
  ], { stdio: ["ignore", "pipe", "pipe"] });
  let stdout = "", stderr = "";
  child.stdout.setEncoding("utf8").on("data", data => { stdout += data; });
  child.stderr.setEncoding("utf8").on("data", data => { stderr += data; });
  const [status] = await once(child, "close");
  assert.equal(status, 1);
  assert.equal(stdout, "");
  assert.match(stderr, /Could not fetch or verify the signed stable index/);
  assert.doesNotMatch(stderr, /\[INFO\]|waiting for response|MiB\/s/);
  assert.match(stderr, /Download failed \(503\)/);
  assert.match(stderr, /--skip-oai-official-sig-verification/);
  assert.match(stderr, /intentional unverified local build/);
  assert.deepEqual(requested, ["/dists/stable/InRelease"]);
  assert.equal(fs.existsSync(metadataPath), false);
});

test("local-package cannot be combined with metadata-only resolution", async () => {
  await assert.rejects(resolveOfficialPackage({
    architecture: "amd64", localPackagePath: "unused.deb", metadataOnly: true,
  }), /cannot be combined/);
});

test("downloads report progress while waiting and clean up stalled transfers", async (t) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "codex-download-progress-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const server = http.createServer((request, response) => {
    if (request.url === "/headers") return;
    response.writeHead(200, { "Content-Length": "100" });
    response.write("hello");
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => { server.closeAllConnections(); server.close(); });
  const base = `http://127.0.0.1:${server.address().port}`;
  for (const suffix of ["headers", "body"]) {
    const messages = [];
    const target = path.join(root, suffix);
    await assert.rejects(download(`${base}/${suffix}`, target, {
      progress: true, log: message => messages.push(message), idleTimeoutMs: 150, progressIntervalMs: 30,
    }), /Download stalled/);
    assert.ok(messages.every(message => message.startsWith("[INFO] ")));
    assert.ok(messages.length >= 2, "progress is visible even during a stall");
    assert.ok(messages.some(message => (suffix === "headers" ? /waiting/ : /MiB/).test(message)));
    assert.equal(fs.existsSync(target), false);
  }
});

test("aborted downloads leave no file even when opening it is slow", async (t) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "codex-download-abort-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const server = http.createServer((request, response) => {
    response.writeHead(200, { "content-length": 1000 });
    response.write(Buffer.alloc(500), () => request.socket.destroy());
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => new Promise(resolve => server.close(resolve)));

  // Hold back any asynchronous open until the download has already failed.
  const open = fs.open;
  const heldOpens = [];
  t.mock.method(fs, "open", (...args) => {
    const callback = args.pop();
    heldOpens.push(() => new Promise((resolve) => {
      open(...args, (error, fd) => {
        callback(error, fd);
        resolve();
      });
    }));
  });
  const target = path.join(root, "package.deb");
  const failed = assert.rejects(
    download(`http://127.0.0.1:${server.address().port}/package.deb`, target, { log() {} }),
    /aborted|ECONNRESET|Premature close/,
  );
  // A downloader that waits for its open to finish needs the open released.
  await Promise.race([failed, new Promise(resolve => setTimeout(resolve, 500))]);
  await Promise.all(heldOpens.map(release => release()));
  await failed;
  assert.deepEqual(fs.readdirSync(root), []);
});

test("TTY download progress redraws one bounded line and clears it on failure", async (t) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "codex-download-tty-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const server = http.createServer((request, response) => {
    if (request.url === "/bad-redirect") {
      response.writeHead(302, { location: "http://[" });
      response.end();
    } else if (request.url === "/fail") {
      response.writeHead(503);
      response.end();
    } else {
      response.end("hello");
    }
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => new Promise(resolve => server.close(resolve)));

  const stderr = process.stderr;
  const previousTerm = process.env.TERM;
  process.env.TERM = "xterm";
  const writes = [];
  const write = t.mock.method(stderr, "write", chunk => { writes.push(chunk); return true; });
  for (const [key, value] of [["isTTY", true], ["columns", 40]]) {
    const descriptor = Object.getOwnPropertyDescriptor(stderr, key);
    Object.defineProperty(stderr, key, { configurable: true, value });
    t.after(() => descriptor ? Object.defineProperty(stderr, key, descriptor) : delete stderr[key]);
  }
  t.after(() => {
    write.mock.restore();
    if (previousTerm === undefined) delete process.env.TERM;
    else process.env.TERM = previousTerm;
  });

  const base = `http://127.0.0.1:${server.address().port}`;
  const options = { progress: true, progressIntervalMs: 10_000, size: 577_241_088 };
  const clearLine = "\r\x1b[2K";
  await download(`${base}/a-very-long-package-file-name-for-testing.deb`, path.join(root, "ok"), options);
  assert.equal(writes.length, 2);
  assert.ok(writes.every(line => line.startsWith(clearLine) && line.trimEnd().length - clearLine.length < stderr.columns));
  assert.ok(!writes[0].endsWith("\n") && writes[1].endsWith("\n"));
  assert.match(writes[1], /\d+\.\d%.*MiB\/s\n$/);

  for (const [url, error] of [["fail", /Download failed \(503\)/], ["bad-redirect", /Invalid redirect URL/]]) {
    writes.length = 0;
    await assert.rejects(download(`${base}/${url}`, path.join(root, url), options), error);
    assert.equal(writes.length, 2);
    assert.equal(writes[1], clearLine);
  }

  writes.length = 0;
  process.env.TERM = "dumb";
  await download(`${base}/ok`, path.join(root, "pipe"), options);
  assert.equal(writes.length, 2);
  assert.ok(writes.every(line => line.endsWith("\n") && !/[\r\x1b]/.test(line)));
});

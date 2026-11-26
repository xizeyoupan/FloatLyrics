#!/usr/bin/env node
import { execSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const rootDir = path.resolve(__dirname, "..");

const args = process.argv.slice(2);
const flags = new Set(args.filter((a) => a.startsWith("--")));
const positional = args.filter((a) => !a.startsWith("--"));
const targetArg = positional[0] || "patch";

const versionFile = path.join(rootDir, "VERSION");
const currentVersion = fs.readFileSync(versionFile, "utf8").trim();

function parseSemver(ver) {
  const m = /^(\d+)\.(\d+)\.(\d+)$/.exec(ver.trim());
  if (!m) {
    throw new Error(`Invalid semver "${ver}". Expected X.Y.Z`);
  }
  return [Number(m[1]), Number(m[2]), Number(m[3])];
}

function computeNextVersion(current, spec) {
  const [maj, min, pat] = parseSemver(current);
  if (spec === "major") return `${maj + 1}.0.0`;
  if (spec === "minor") return `${maj}.${min + 1}.0`;
  if (spec === "patch") return `${maj}.${min}.${pat + 1}`;
  if (spec === "none" || spec === "current") return `${maj}.${min}.${pat}`;
  parseSemver(spec);
  return spec.trim();
}

const nextVersion = computeNextVersion(currentVersion, targetArg);

function updateJsonVersion(relPath, updater) {
  const full = path.join(rootDir, relPath);
  const data = JSON.parse(fs.readFileSync(full, "utf8"));
  updater(data);
  fs.writeFileSync(full, JSON.stringify(data, null, 2) + "\n", "utf8");
}

function replaceOnceOrThrow(relPath, regex, replacement) {
  const full = path.join(rootDir, relPath);
  const content = fs.readFileSync(full, "utf8");
  if (!regex.test(content)) {
    throw new Error(`Could not find target pattern in ${relPath}`);
  }
  const updated = content.replace(regex, replacement);
  fs.writeFileSync(full, updated, "utf8");
}

// 1. VERSION
fs.writeFileSync(versionFile, `${nextVersion}\n`, "utf8");

// 2. desktop/package.json & desktop/package-lock.json
updateJsonVersion("desktop/package.json", (pkg) => {
  pkg.version = nextVersion;
});
updateJsonVersion("desktop/package-lock.json", (lock) => {
  lock.version = nextVersion;
  if (lock.packages && lock.packages[""]) {
    lock.packages[""].version = nextVersion;
  }
});

// 3. desktop/src-tauri/tauri.conf.json
updateJsonVersion("desktop/src-tauri/tauri.conf.json", (conf) => {
  conf.version = nextVersion;
});

// 4. desktop/src-tauri/Cargo.toml & Cargo.lock
replaceOnceOrThrow(
  "desktop/src-tauri/Cargo.toml",
  /(\[package\]\r?\nname = "float-lyrics"\r?\nversion = ")[^"]+(")/,
  `$1${nextVersion}$2`
);
replaceOnceOrThrow(
  "desktop/src-tauri/Cargo.lock",
  /(\[\[package\]\]\r?\nname = "float-lyrics"\r?\nversion = ")[^"]+(")/,
  `$1${nextVersion}$2`
);

// 5. android/app/build.gradle.kts (increment versionCode only when version changes)
const gradleRel = "android/app/build.gradle.kts";
const gradleFull = path.join(rootDir, gradleRel);
let gradleText = fs.readFileSync(gradleFull, "utf8");
const vcMatch = /versionCode\s*=\s*(\d+)/.exec(gradleText);
if (!vcMatch) {
  throw new Error("Could not find versionCode in android/app/build.gradle.kts");
}
const currentCode = Number(vcMatch[1]);
const nextCode = nextVersion !== currentVersion ? currentCode + 1 : currentCode;
gradleText = gradleText
  .replace(/versionCode\s*=\s*\d+/, `versionCode = ${nextCode}`)
  .replace(/versionName\s*=\s*"[^"]+"/, `versionName = "${nextVersion}"`);
fs.writeFileSync(gradleFull, gradleText, "utf8");

// 6. android ProtocolModels.kt default appVersion
replaceOnceOrThrow(
  "android/app/src/main/java/com/floatlyrics/android/protocol/ProtocolModels.kt",
  /(appVersion:\s*String\s*=\s*")[^"]+(")/,
  `$1${nextVersion}$2`
);

console.log(
  `Version updated: ${currentVersion} -> ${nextVersion} (Android versionCode: ${nextCode})`
);

if (flags.has("--commit") || flags.has("--tag")) {
  execSync("git add VERSION desktop/package.json desktop/package-lock.json desktop/src-tauri/tauri.conf.json desktop/src-tauri/Cargo.toml desktop/src-tauri/Cargo.lock android/app/build.gradle.kts android/app/src/main/java/com/floatlyrics/android/protocol/ProtocolModels.kt", {
    cwd: rootDir,
    stdio: "inherit",
  });
  execSync(`git commit -m "chore(release): v${nextVersion}"`, {
    cwd: rootDir,
    stdio: "inherit",
  });
}

if (flags.has("--tag")) {
  execSync(`git tag -a "v${nextVersion}" -m "Release v${nextVersion}"`, {
    cwd: rootDir,
    stdio: "inherit",
  });
  console.log(`Created annotated tag v${nextVersion}`);
}

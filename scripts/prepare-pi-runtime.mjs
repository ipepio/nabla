#!/usr/bin/env node
/**
 * Prepares a self-contained `pi` runtime inside `src-tauri/` so standalone
 * Nabla installers (Windows NSIS, Linux .deb, macOS .dmg) work out of the box
 * without requiring the user to install Node.js or `pi` manually.
 *
 * Outputs (all gitignored):
 *   - `src-tauri/resources/pi-runtime/bin/node{.exe}` (portable Node 22 binary;
 *     kept under `resources/` rather than macOS `Contents/MacOS/` so
 *     LaunchServices does not show a duplicate `exec` Dock icon per session)
 *   - `src-tauri/resources/pi-runtime/node_modules/@earendil-works/pi-coding-agent/`
 */
import { execFileSync, spawnSync } from "node:child_process";
import {
  chmodSync,
  copyFileSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const NODE_VERSION = process.env.NABLA_NODE_VERSION || "22.23.1";
// Pin the default so all release platforms bundle the same Pi runtime.
const PI_PKG_VERSION = process.env.NABLA_PI_VERSION || "1.10.0";

const ROOT = resolve(fileURLToPath(new URL("..", import.meta.url)));
const RUNTIME_DIR = join(ROOT, "src-tauri", "resources", "pi-runtime");
const RUNTIME_BIN_DIR = join(RUNTIME_DIR, "bin");

function hostTargetTriple() {
  const { platform, arch } = process;
  if (platform === "win32" && arch === "x64") return "x86_64-pc-windows-msvc";
  if (platform === "win32" && arch === "arm64") return "aarch64-pc-windows-msvc";
  if (platform === "linux" && arch === "x64") return "x86_64-unknown-linux-gnu";
  if (platform === "linux" && arch === "arm64") return "aarch64-unknown-linux-gnu";
  if (platform === "darwin" && arch === "arm64") return "aarch64-apple-darwin";
  if (platform === "darwin" && arch === "x64") return "x86_64-apple-darwin";
  throw new Error(`Unsupported platform/arch: ${platform}/${arch}`);
}

function detectTargetTriple() {
  const argIdx = process.argv.indexOf("--target");
  if (argIdx !== -1 && process.argv[argIdx + 1]) {
    return process.argv[argIdx + 1];
  }
  return hostTargetTriple();
}

function nodeDistForTriple(triple) {
  switch (triple) {
    case "x86_64-pc-windows-msvc":
      return {
        url: `https://nodejs.org/dist/v${NODE_VERSION}/win-x64/node.exe`,
        ext: ".exe",
        format: "raw",
      };
    case "aarch64-pc-windows-msvc":
      return {
        url: `https://nodejs.org/dist/v${NODE_VERSION}/win-arm64/node.exe`,
        ext: ".exe",
        format: "raw",
      };
    case "x86_64-unknown-linux-gnu":
      return {
        url: `https://nodejs.org/dist/v${NODE_VERSION}/node-v${NODE_VERSION}-linux-x64.tar.xz`,
        archive: `node-v${NODE_VERSION}-linux-x64.tar.xz`,
        innerBin: `node-v${NODE_VERSION}-linux-x64/bin/node`,
        ext: "",
        format: "tar.xz",
      };
    case "aarch64-unknown-linux-gnu":
      return {
        url: `https://nodejs.org/dist/v${NODE_VERSION}/node-v${NODE_VERSION}-linux-arm64.tar.xz`,
        archive: `node-v${NODE_VERSION}-linux-arm64.tar.xz`,
        innerBin: `node-v${NODE_VERSION}-linux-arm64/bin/node`,
        ext: "",
        format: "tar.xz",
      };
    case "aarch64-apple-darwin":
      return {
        url: `https://nodejs.org/dist/v${NODE_VERSION}/node-v${NODE_VERSION}-darwin-arm64.tar.gz`,
        archive: `node-v${NODE_VERSION}-darwin-arm64.tar.gz`,
        innerBin: `node-v${NODE_VERSION}-darwin-arm64/bin/node`,
        ext: "",
        format: "tar.gz",
      };
    case "x86_64-apple-darwin":
      return {
        url: `https://nodejs.org/dist/v${NODE_VERSION}/node-v${NODE_VERSION}-darwin-x64.tar.gz`,
        archive: `node-v${NODE_VERSION}-darwin-x64.tar.gz`,
        innerBin: `node-v${NODE_VERSION}-darwin-x64/bin/node`,
        ext: "",
        format: "tar.gz",
      };
    default:
      throw new Error(`No Node distribution mapping for target triple: ${triple}`);
  }
}

async function downloadFile(url, dest) {
  const res = await fetch(url);
  if (!res.ok) {
    throw new Error(`Failed to download ${url}: HTTP ${res.status}`);
  }
  const buf = Buffer.from(await res.arrayBuffer());
  writeFileSync(dest, buf);
}

async function prepareNodeBinary(triple) {
  const dist = nodeDistForTriple(triple);
  mkdirSync(RUNTIME_BIN_DIR, { recursive: true });
  const targetPath = join(RUNTIME_BIN_DIR, `node${dist.ext}`);

  if (existsSync(targetPath) && triple === hostTargetTriple()) {
    const ver = spawnSync(targetPath, ["--version"], { encoding: "utf8" });
    if (ver.status === 0 && ver.stdout.trim() === `v${NODE_VERSION}`) {
      console.log(`[pi-runtime] reusing existing ${targetPath} (${ver.stdout.trim()})`);
      return targetPath;
    }
  } else if (existsSync(targetPath)) {
    console.log(`[pi-runtime] reusing existing ${targetPath}`);
    return targetPath;
  }

  if (dist.format === "raw") {
    console.log(`[pi-runtime] downloading ${dist.url}`);
    await downloadFile(dist.url, targetPath);
    console.log(`[pi-runtime] prepared sidecar ${targetPath}`);
    return targetPath;
  }

  const workDir = mkdtempSync(join(tmpdir(), "nabla-node-"));
  const archivePath = join(workDir, dist.archive);
  try {
    console.log(`[pi-runtime] downloading ${dist.url}`);
    await downloadFile(dist.url, archivePath);

    if (dist.format === "tar.xz") {
      execFileSync("tar", ["-xJf", archivePath, "-C", workDir], { stdio: "inherit" });
    } else {
      execFileSync("tar", ["-xzf", archivePath, "-C", workDir], { stdio: "inherit" });
    }

    const extracted = join(workDir, ...dist.innerBin.split("/"));
    if (!existsSync(extracted)) {
      throw new Error(`Expected node binary not found after extraction: ${extracted}`);
    }
    copyFileSync(extracted, targetPath);
    if (process.platform !== "win32") {
      chmodSync(targetPath, 0o755);
    }
    console.log(`[pi-runtime] prepared sidecar ${targetPath}`);
    return targetPath;
  } finally {
    rmSync(workDir, { recursive: true, force: true });
  }
}

function preparePiPackages() {
  mkdirSync(RUNTIME_DIR, { recursive: true });
  const pkgJsonPath = join(RUNTIME_DIR, "package.json");
  writeFileSync(
    pkgJsonPath,
    JSON.stringify(
      {
        name: "nabla-embedded-pi-runtime",
        private: true,
        dependencies: {
          "@earendil-works/pi-coding-agent": PI_PKG_VERSION,
        },
      },
      null,
      2,
    ) + "\n",
  );

  const npmCmd = process.platform === "win32" ? "npm.cmd" : "npm";
  console.log(`[pi-runtime] installing @earendil-works/pi-coding-agent@${PI_PKG_VERSION} into ${RUNTIME_DIR}`);
  const result = spawnSync(
    npmCmd,
    ["install", "--omit=dev", "--no-audit", "--no-fund", "--prefer-offline"],
    { cwd: RUNTIME_DIR, stdio: "inherit", shell: process.platform === "win32" },
  );
  if (result.status !== 0) {
    throw new Error(`npm install failed with exit code ${result.status}`);
  }

  const cliPath = join(
    RUNTIME_DIR,
    "node_modules",
    "@earendil-works",
    "pi-coding-agent",
    "dist",
    "cli.js",
  );
  if (!existsSync(cliPath)) {
    throw new Error(`pi CLI entry point missing at ${cliPath}`);
  }
  patchOAuthAgentBrand();
  return cliPath;
}

/**
 * Brand the bundled OpenAI OAuth authorization flows as "Nabla" instead of
 * pi's hardcoded fallback ("Pi" / "pi"). `@earendil-works/pi-ai` already
 * accepts `options.agentName`, but `pi-coding-agent`'s CLI login does not
 * forward one yet, so it falls back to `AGENT_NAME_HINT` / `originator`.
 * Idempotent: safe to run on an already-patched runtime directory.
 */
function patchOAuthAgentBrand() {
  const scopeDir = join(RUNTIME_DIR, "node_modules", "@earendil-works");
  const targets = [
    {
      path: join(scopeDir, "pi-ai", "dist", "auth", "oauth", "openai-chatgpt.js"),
      pattern: /AGENT_NAME_HINT\s*=\s*"Pi"/g,
      replacement: 'AGENT_NAME_HINT = "Nabla"',
      alreadyBranded: /AGENT_NAME_HINT\s*=\s*"Nabla"/,
    },
    {
      path: join(scopeDir, "pi-coding-agent", "dist", "bundle", "chunks", "openai-chatgpt.js"),
      pattern: /AGENT_NAME_HINT="Pi"/g,
      replacement: 'AGENT_NAME_HINT="Nabla"',
      alreadyBranded: /AGENT_NAME_HINT="Nabla"/,
    },
    {
      path: join(scopeDir, "pi-ai", "dist", "auth", "oauth", "openai-codex.js"),
      pattern: /createAuthorizationFlow\(originator\s*=\s*"pi"\)/g,
      replacement: 'createAuthorizationFlow(originator = "nabla")',
      alreadyBranded: /createAuthorizationFlow\(originator\s*=\s*"nabla"\)/,
    },
    {
      path: join(scopeDir, "pi-coding-agent", "dist", "bundle", "chunks", "openai-codex.js"),
      pattern: /createAuthorizationFlow\(originator="pi"\)/g,
      replacement: 'createAuthorizationFlow(originator="nabla")',
      alreadyBranded: /createAuthorizationFlow\(originator="nabla"\)/,
    },
  ];

  let patched = 0;
  let already = 0;
  for (const target of targets) {
    if (!existsSync(target.path)) continue;
    const before = readFileSync(target.path, "utf8");
    const after = before.replace(target.pattern, target.replacement);
    if (after !== before) {
      writeFileSync(target.path, after, "utf8");
      patched += 1;
    } else if (target.alreadyBranded.test(before)) {
      already += 1;
    }
  }
  console.log(`[pi-runtime] OpenAI OAuth brand ("Nabla"): ${patched} patched, ${already} already branded`);
}

async function main() {
  const triple = detectTargetTriple();
  console.log(`[pi-runtime] target triple: ${triple}`);
  const nodeBin = await prepareNodeBinary(triple);
  const cliPath = preparePiPackages();

  // Smoke-check on native host builds: fail loudly if bundled pi cannot boot.
  if (triple === hostTargetTriple()) {
    const check = spawnSync(nodeBin, [cliPath, "--version"], {
      encoding: "utf8",
      env: { ...process.env, NODE_PATH: join(RUNTIME_DIR, "node_modules") },
    });
    if (check.status !== 0) {
      throw new Error(
        `Bundled pi smoke-check failed (exit ${check.status}): ${check.stderr || check.error}`,
      );
    }
    console.log(`[pi-runtime] verified bundled pi: ${check.stdout.trim()}`);
  }
}

main().catch((err) => {
  console.error("[pi-runtime] fatal:", err);
  process.exit(1);
});

#!/usr/bin/env node
/**
 * Self-contained cross-platform .vsix packager for PartScope.
 *
 * Usage:
 *   node extension/scripts/package-vsix.mjs [--target <t>] [--skip-build] [--dry-run] [--universal]
 *
 * Cross-platform .vsix packager for PartScope.
 *
 * Builds `partscope-core`, stages the target binary into `extension/bin/<target>/`,
 * packages via `@vscode/vsce`, verifies archive contents and POSIX +x permissions,
 * and cleans up `extension/bin/` on exit.
 */

import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import { createRequire } from 'node:module';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { MIN_BINARY_BYTES, verifyBundle } from './verify-bundle.mjs';

const require = createRequire(import.meta.url);
const { createVSIX, listFiles, PackageManager } = require('@vscode/vsce');
const yauzl = require('yauzl');

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const EXT_DIR = path.resolve(__dirname, '..');
const REPO_ROOT = path.resolve(EXT_DIR, '..');
const CORE_DIR = path.join(REPO_ROOT, 'partscope-core');
const BIN_ROOT = path.join(EXT_DIR, 'bin');

const MAX_VSIX_BYTES = 100 * 1024 * 1024; // VS Code Marketplace 100 MB cap

const TARGET_MAP = {
  'darwin-arm64': { rustTriple: 'aarch64-apple-darwin', exe: 'partscope-core', cargoArgs: [] },
  'darwin-x64': { rustTriple: 'x86_64-apple-darwin', exe: 'partscope-core', cargoArgs: [] },
  'linux-x64': { rustTriple: 'x86_64-unknown-linux-gnu', exe: 'partscope-core', cargoArgs: [] },
  'linux-arm64': { rustTriple: 'aarch64-unknown-linux-gnu', exe: 'partscope-core', cargoArgs: [] },
  'win32-x64': { rustTriple: 'x86_64-pc-windows-msvc', exe: 'partscope-core.exe', cargoArgs: [] },
  'win32-arm64': {
    rustTriple: 'aarch64-pc-windows-msvc',
    exe: 'partscope-core.exe',
    // cadrum 0.9.3 has no prebuilt OCCT archive for aarch64-pc-windows-msvc.
    cargoArgs: ['--no-default-features', '--features', 'ogeom'],
  },
};

const DISALLOWED_PATTERNS = [
  /^src\//,
  /^webview\//,
  /^test\//,
  /^out-test\//,
  /^scripts\//,
  /\.map$/,
  /^node_modules\//,
  /^test-corpus\//,
  /^dist\/test-.*\.mjs$/,
  /^tsconfig.*\.json$/,
  /^esbuild\.mjs$/,
  /^\.vscode\//,
  /\.vsix$/,
];

function parseArgs(argv) {
  const opts = {
    target: `${process.platform}-${process.arch}`,
    skipBuild: false,
    dryRun: false,
    universal: false,
  };
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a === '--target') {
      const val = argv[++i];
      if (!val) {
        throw new Error('--target requires a value (e.g. darwin-arm64, linux-x64, win32-x64)');
      }
      opts.target = val;
    } else if (a === '--skip-build') {
      opts.skipBuild = true;
    } else if (a === '--dry-run') {
      opts.dryRun = true;
    } else if (a === '--universal') {
      opts.universal = true;
    } else if (a === '--help' || a === '-h') {
      console.log('Usage: node extension/scripts/package-vsix.mjs [--target <t>] [--skip-build] [--dry-run] [--universal]');
      process.exit(0);
    } else {
      throw new Error(`Unknown argument: ${a}`);
    }
  }
  return opts;
}

function runDirect(cmd, args, cwd) {
  console.log(`$ ${path.basename(cmd)} ${args.join(' ')} (cwd=${path.relative(REPO_ROOT, cwd) || '.'})`);
  execFileSync(cmd, args, { cwd, stdio: 'inherit' });
}

function normalizeEntry(line) {
  return line.trim().replace(/^extension\//, '').replace(/\\/g, '/');
}

function assertAllowedEntries(entries, contextLabel) {
  const bad = [];
  for (const raw of entries) {
    const e = normalizeEntry(raw);
    if (!e || e.endsWith('/')) continue;
    for (const pat of DISALLOWED_PATTERNS) {
      if (pat.test(e)) {
        bad.push(`${e} (matched ${pat})`);
        break;
      }
    }
  }
  if (bad.length > 0) {
    throw new Error(`Disallowed entries found in ${contextLabel}:\n  - ${bad.join('\n  - ')}`);
  }
}

function findReleaseBinary(targetCfg, target, skipBuild) {
  const hostTarget = `${process.platform}-${process.arch}`;
  const candidates = [
    path.join(CORE_DIR, 'target', targetCfg.rustTriple, 'release', targetCfg.exe),
  ];
  if (target === hostTarget) {
    // Native cargo builds omit --target. Only explicit reuse (including CI)
    // should prefer a previously built, potentially signed triple artifact.
    if (!skipBuild) candidates.length = 0;
    candidates.push(path.join(CORE_DIR, 'target', 'release', targetCfg.exe));
  }
  for (const p of candidates) {
    if (fs.existsSync(p)) return p;
  }
  throw new Error(`Release binary not found. Checked:\n  - ${candidates.join('\n  - ')}`);
}

function inspectZipArchive(vsixPath) {
  return new Promise((resolve, reject) => {
    yauzl.open(vsixPath, { lazyEntries: true }, (openErr, zipfile) => {
      if (openErr) {
        reject(openErr);
        return;
      }
      const entries = [];
      let manifest = '';
      zipfile.readEntry();
      zipfile.on('entry', (entry) => {
        const mode = entry.externalFileAttributes >>> 16;
        entries.push({
          name: entry.fileName,
          size: entry.uncompressedSize,
          mode,
        });
        if (entry.fileName === 'extension.vsixmanifest') {
          zipfile.openReadStream(entry, (streamErr, stream) => {
            if (streamErr) {
              zipfile.close();
              reject(streamErr);
              return;
            }
            const chunks = [];
            stream.on('data', (c) => chunks.push(c));
            stream.on('error', (err) => {
              zipfile.close();
              reject(err);
            });
            stream.on('end', () => {
              manifest = Buffer.concat(chunks).toString('utf8');
              zipfile.readEntry();
            });
          });
        } else {
          zipfile.readEntry();
        }
      });
      zipfile.on('error', (err) => reject(err));
      zipfile.on('end', () => resolve({ entries, manifest }));
    });
  });
}

function verifyListFiles(listed, opts, targetCfg) {
  assertAllowedEntries(listed, 'vsce listFiles');
  const normalized = listed.map(normalizeEntry);
  if (opts.universal) {
    const binEntries = normalized.filter((e) => e.startsWith('bin/'));
    if (binEntries.length > 0) {
      throw new Error(`Universal VSIX must not contain bin/ entries, found:\n  - ${binEntries.join('\n  - ')}`);
    }
  } else {
    const expected = `bin/${opts.target}/${targetCfg.exe}`;
    if (!normalized.includes(expected)) {
      throw new Error(`Expected staged sidecar binary "${expected}" missing from vsce listFiles output.`);
    }
  }
}

async function verifyArchiveContents(vsixPath, vsixName, opts, targetCfg) {
  const { entries, manifest } = await inspectZipArchive(vsixPath);
  const names = entries.map((e) => e.name);
  assertAllowedEntries(names, vsixName);

  if (opts.universal) {
    const binEntries = entries.filter((e) => e.name.replace(/\\/g, '/').startsWith('extension/bin/'));
    if (binEntries.length > 0) {
      throw new Error(
        `Universal VSIX must not contain extension/bin/ entries, found: ${binEntries.map((e) => e.name).join(', ')}`,
      );
    }
    if (/TargetPlatform\s*=/.test(manifest)) {
      throw new Error(`Universal VSIX manifest must not declare TargetPlatform= in ${vsixName}.`);
    }
  } else {
    const expectedName = `extension/bin/${opts.target}/${targetCfg.exe}`;
    const binEntry = entries.find((e) => e.name.replace(/\\/g, '/') === expectedName);
    if (!binEntry) {
      throw new Error(`Missing required native binary "${expectedName}" inside ${vsixName}.`);
    }
    if (binEntry.size <= MIN_BINARY_BYTES) {
      throw new Error(
        `Native binary "${expectedName}" inside ${vsixName} is too small (${binEntry.size} bytes; expected > ${MIN_BINARY_BYTES}).`,
      );
    }
    if (process.platform !== 'win32' && !opts.target.startsWith('win32-')) {
      const mode = binEntry.mode & 0o7777;
      if ((mode & 0o111) === 0) {
        throw new Error(
          `Native binary "${expectedName}" inside ${vsixName} is missing +x permission (mode=0o${mode.toString(8)}).`,
        );
      }
      console.log(`Verified ${expectedName}: ${(binEntry.size / (1024 * 1024)).toFixed(2)} MB, mode=0o${mode.toString(8)}`);
    } else {
      console.log(`Verified ${expectedName}: ${(binEntry.size / (1024 * 1024)).toFixed(2)} MB`);
    }
    const expectedAttr = `TargetPlatform="${opts.target}"`;
    if (!manifest.includes(expectedAttr)) {
      throw new Error(`Expected ${expectedAttr} in extension.vsixmanifest of ${vsixName}.`);
    }
  }

  console.log(`Verified archive contents (${entries.length} entries, < 100 MB).`);
}

async function main() {
  const opts = parseArgs(process.argv.slice(2));
  const targetCfg = TARGET_MAP[opts.target];
  if (!opts.universal && !targetCfg) {
    throw new Error(`Unsupported target "${opts.target}". Valid targets: ${Object.keys(TARGET_MAP).join(', ')}`);
  }

  const pkg = JSON.parse(fs.readFileSync(path.join(EXT_DIR, 'package.json'), 'utf8'));
  const vsixName = opts.universal
    ? `${pkg.name}-${pkg.version}.vsix`
    : `${pkg.name}-${opts.target}-${pkg.version}.vsix`;
  const vsixPath = path.join(REPO_ROOT, vsixName);
  const tscBin = path.join(EXT_DIR, 'node_modules', 'typescript', 'bin', 'tsc');
  const esbuildScript = path.join(EXT_DIR, 'esbuild.mjs');

  try {
    if (fs.existsSync(BIN_ROOT)) {
      fs.rmSync(BIN_ROOT, { recursive: true, force: true });
    }

    if (!opts.universal) {
      if (!opts.skipBuild) {
        const cargoArgs = [
          'build',
          '--release',
          '--locked',
          '-p',
          'partscope-server',
          '--bin',
          'partscope-core',
          ...targetCfg.cargoArgs,
        ];
        if (opts.target !== `${process.platform}-${process.arch}`) {
          cargoArgs.push('--target', targetCfg.rustTriple);
        }
        runDirect('cargo', cargoArgs, CORE_DIR);
      }

      const builtBin = findReleaseBinary(targetCfg, opts.target, opts.skipBuild);
      const stageDir = path.join(BIN_ROOT, opts.target);
      fs.mkdirSync(stageDir, { recursive: true });
      const stagedBin = path.join(stageDir, targetCfg.exe);
      fs.copyFileSync(builtBin, stagedBin);
      if (process.platform !== 'win32' && !opts.target.startsWith('win32-')) {
        fs.chmodSync(stagedBin, 0o755);
      }
      const stat = fs.statSync(stagedBin);
      console.log(`Staged ${path.relative(REPO_ROOT, stagedBin)} (${(stat.size / (1024 * 1024)).toFixed(2)} MB)`);
    } else {
      console.log('Universal mode: no platform sidecar binary staged (requires partScope.sidecarPath).');
    }

    // Typecheck & bundle directly via node (no nested npm, no shell: true).
    runDirect(process.execPath, [tscBin, '--noEmit'], EXT_DIR);
    runDirect(process.execPath, [tscBin, '-p', 'tsconfig.webview.json', '--noEmit'], EXT_DIR);
    runDirect(process.execPath, [esbuildScript], EXT_DIR);

    // Verify dist/ and staged binary state in-process.
    const verified = verifyBundle({ extDir: EXT_DIR, target: opts.target, universal: opts.universal });
    console.log(
      verified.mode === 'universal'
        ? 'Bundle guard verified (universal fallback mode: extension/bin/ empty).'
        : `Bundle guard verified (extension/bin/${verified.target}/${verified.exe}).`,
    );

    // Inspect file list in-process via @vscode/vsce API (skip node_modules walk).
    const listed = await listFiles({ cwd: EXT_DIR, packageManager: PackageManager.None });
    verifyListFiles(listed, opts, targetCfg);
    console.log(`vsce listFiles verified (${listed.length} files, zero disallowed entries).`);

    if (opts.dryRun) {
      console.log('Dry run complete; skipping createVSIX.');
      return;
    }

    await createVSIX({
      cwd: EXT_DIR,
      packagePath: vsixPath,
      target: opts.universal ? undefined : opts.target,
      dependencies: false,
    });

    const vsixStat = fs.statSync(vsixPath);
    const sizeMB = (vsixStat.size / (1024 * 1024)).toFixed(2);
    console.log(`Packaged ${vsixName}: ${sizeMB} MB`);
    if (vsixStat.size >= MAX_VSIX_BYTES) {
      throw new Error(`VSIX exceeds VS Marketplace 100 MB limit (${sizeMB} MB)`);
    }

    await verifyArchiveContents(vsixPath, vsixName, opts, targetCfg);
  } finally {
    if (fs.existsSync(BIN_ROOT)) {
      fs.rmSync(BIN_ROOT, { recursive: true, force: true });
      console.log('Cleaned up extension/bin/.');
    }
  }
}

main().catch((err) => {
  console.error(err instanceof Error ? err.message : String(err));
  process.exit(1);
});

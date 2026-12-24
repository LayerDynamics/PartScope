#!/usr/bin/env node
/**
 * Bundle & sidecar verification guard for PartScope.
 *
 * Ensures compiled extension bundles exist and verifies that either:
 *   - `universal === false`: exactly 1 staged Rust sidecar binary exists in
 *     `extension/bin/<target>/partscope-core(.exe)` (> 100 KB, +x on Unix), OR
 *   - `universal === true`: `extension/bin/` does not exist or is empty.
 *
 * CLI usage:
 *   node extension/scripts/verify-bundle.mjs --target <target>
 *   node extension/scripts/verify-bundle.mjs --universal
 */

import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const DEFAULT_EXT_DIR = path.resolve(__dirname, '..');

export const MIN_BINARY_BYTES = 100 * 1024;

function listFilesRecursive(dir) {
  if (!fs.existsSync(dir)) {
    return [];
  }
  const results = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      results.push(...listFilesRecursive(full));
    } else if (entry.isFile() || entry.isSymbolicLink()) {
      results.push(full);
    }
  }
  return results;
}

/**
 * Verify built extension bundles and staged sidecar binary state.
 * Throws an Error with an actionable message on any violation.
 */
export function verifyBundle({ extDir = DEFAULT_EXT_DIR, target = null, universal = false } = {}) {
  const distDir = path.join(extDir, 'dist');
  const binRoot = path.join(extDir, 'bin');

  for (const rel of ['extension.js', 'webview.js']) {
    const bundlePath = path.join(distDir, rel);
    if (!fs.existsSync(bundlePath)) {
      throw new Error(`Missing compiled bundle: extension/dist/${rel}. Run "node esbuild.mjs" first.`);
    }
    const stat = fs.statSync(bundlePath);
    if (!stat.isFile() || stat.size === 0) {
      throw new Error(`Compiled bundle is empty or invalid: extension/dist/${rel}.`);
    }
  }

  if (universal) {
    const stray = listFilesRecursive(binRoot);
    if (stray.length > 0) {
      const names = stray.map((p) => path.relative(extDir, p).replace(/\\/g, '/'));
      throw new Error(`Universal fallback mode must not include binaries in extension/bin/: ${names.join(', ')}`);
    }
    return { mode: 'universal', binary: null, sizeBytes: 0 };
  }

  if (!target || typeof target !== 'string') {
    throw new Error(
      'Missing --target <target>. Run "node extension/scripts/package-vsix.mjs --target <target>" (or "--universal" for a fallback VSIX).',
    );
  }

  const expectedExe = target.startsWith('win32-') ? 'partscope-core.exe' : 'partscope-core';
  const expectedPath = path.join(binRoot, target, expectedExe);
  const allFiles = listFilesRecursive(binRoot);

  if (allFiles.length === 0 || !fs.existsSync(expectedPath)) {
    throw new Error(
      `Refusing to package PartScope without staged Rust sidecar binary extension/bin/${target}/${expectedExe}. ` +
      'Run "node extension/scripts/package-vsix.mjs --target <target>" (or "--universal" for a fallback VSIX).',
    );
  }

  if (allFiles.length !== 1 || path.resolve(allFiles[0]) !== path.resolve(expectedPath)) {
    const extras = allFiles
      .filter((p) => path.resolve(p) !== path.resolve(expectedPath))
      .map((p) => path.relative(extDir, p).replace(/\\/g, '/'));
    throw new Error(
      `Expected exactly 1 staged sidecar binary (extension/bin/${target}/${expectedExe}); found unexpected extra files: ${extras.join(', ')}.`,
    );
  }

  const stat = fs.statSync(expectedPath);
  if (!stat.isFile() || stat.size <= MIN_BINARY_BYTES) {
    throw new Error(
      `Staged sidecar binary extension/bin/${target}/${expectedExe} is too small (${stat.size} bytes; expected > ${MIN_BINARY_BYTES}).`,
    );
  }

  if (process.platform !== 'win32' && !target.startsWith('win32-')) {
    if ((stat.mode & 0o111) === 0) {
      throw new Error(
        `Staged sidecar binary extension/bin/${target}/${expectedExe} is missing executable permission (+x).`,
      );
    }
  }

  return { mode: 'platform', target, exe: expectedExe, binary: expectedPath, sizeBytes: stat.size };
}

function parseCliArgs(argv) {
  const opts = { target: null, universal: false };
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a === '--target') {
      const val = argv[++i];
      if (!val) {
        throw new Error('--target requires a value (e.g. darwin-arm64, linux-x64, win32-x64)');
      }
      opts.target = val;
    } else if (a === '--universal') {
      opts.universal = true;
    } else if (a === '--help' || a === '-h') {
      console.log('Usage: node extension/scripts/verify-bundle.mjs (--target <t> | --universal)');
      process.exit(0);
    } else {
      throw new Error(`Unknown argument: ${a}`);
    }
  }
  return opts;
}

if (process.argv[1] && path.resolve(process.argv[1]) === __filename) {
  try {
    const opts = parseCliArgs(process.argv.slice(2));
    const res = verifyBundle(opts);
    if (res.mode === 'universal') {
      console.log('[verify-bundle] OK (universal fallback mode: dist/ ready, extension/bin/ empty).');
    } else {
      const sizeMB = (res.sizeBytes / (1024 * 1024)).toFixed(2);
      console.log(`[verify-bundle] OK (staged extension/bin/${res.target}/${res.exe}, ${sizeMB} MB).`);
    }
  } catch (err) {
    console.error(`[verify-bundle] ERROR: ${err instanceof Error ? err.message : String(err)}`);
    process.exit(1);
  }
}

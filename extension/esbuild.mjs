import * as esbuild from 'esbuild';

await esbuild.build({
  entryPoints: ['src/extension.ts'],
  bundle: true,
  platform: 'node',
  format: 'cjs',
  target: 'node20',
  external: ['vscode'],
  outfile: 'dist/extension.js',
  sourcemap: true,
});

// Separate ESM bundles of pure helpers for Node `node --test` E2E verification.
// Emitted into out-test/ so production dist/ only contains extension.js and webview.js.
await esbuild.build({
  entryPoints: ['src/protocol.ts'],
  bundle: true,
  platform: 'node',
  format: 'esm',
  target: 'node20',
  outfile: 'out-test/test-protocol.mjs',
});

await esbuild.build({
  entryPoints: ['src/remoteCache.ts'],
  bundle: true,
  platform: 'node',
  format: 'esm',
  target: 'node20',
  outfile: 'out-test/test-remote-cache.mjs',
});

await esbuild.build({
  entryPoints: ['webview/main.ts'],
  bundle: true,
  platform: 'browser',
  format: 'iife',
  target: 'es2022',
  outfile: 'dist/webview.js',
  sourcemap: true,
});

console.log('esbuild complete.');

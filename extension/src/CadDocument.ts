import * as crypto from 'crypto';
import * as fs from 'fs';
import * as path from 'path';
import * as vscode from 'vscode';
import {
  decodeRelativeUriSegments,
  extractExternalGltfUris,
  globEscape,
  pruneCacheDir,
  resolveConfinedDest,
  writeFileAtomic,
} from './remoteCache';
import { readConfig } from './settings';

const CACHE_MAX_BYTES = 512 * 1024 * 1024;
const MANIFEST_NAME = '.partscope-manifest.json';

interface CacheManifest {
  root: { mtime: number; size: number };
  siblings: Record<string, { mtime: number; size: number }>;
}

async function isCachedGltfFresh(
  uri: vscode.Uri,
  entryDir: string,
  rootStat: vscode.FileStat,
): Promise<boolean> {
  const manifestPath = path.join(entryDir, MANIFEST_NAME);
  if (!fs.existsSync(manifestPath)) {
    return false;
  }
  try {
    const raw = fs.readFileSync(manifestPath, 'utf8');
    const manifest = JSON.parse(raw) as CacheManifest;
    if (
      !manifest?.root ||
      manifest.root.mtime !== rootStat.mtime ||
      manifest.root.size !== rootStat.size ||
      typeof manifest.siblings !== 'object' ||
      manifest.siblings === null
    ) {
      return false;
    }
    const remoteDir = vscode.Uri.joinPath(uri, '..');
    for (const [rel, expected] of Object.entries(manifest.siblings)) {
      const dest = resolveConfinedDest(entryDir, rel);
      if (!fs.existsSync(dest)) {
        return false;
      }
      const segs = decodeRelativeUriSegments(rel);
      const sibUri = vscode.Uri.joinPath(remoteDir, ...segs);
      const sibStat = await vscode.workspace.fs.stat(sibUri);
      if (sibStat.mtime !== expected.mtime || sibStat.size !== expected.size) {
        return false;
      }
    }
    return true;
  } catch {
    return false;
  }
}

async function confirmLargeDownload(totalBytes: number, maxMB: number): Promise<void> {
  const maxBytes = maxMB * 1024 * 1024;
  if (totalBytes <= maxBytes) {
    return;
  }
  const choice = await vscode.window.showWarningMessage(
    `Remote file(s) total ${(totalBytes / (1024 * 1024)).toFixed(1)} MB (limit: ${maxMB} MB). Download to local cache?`,
    'Download',
    'Cancel',
  );
  if (choice !== 'Download') {
    throw new Error('Remote file download cancelled by user');
  }
}

/**
 * Resolves a local `file:` URI directly, or stages a remote URI (Remote-SSH / Dev Container)
 * into the bounded local LRU cache with path confinement and `maxRemoteFileMB` guards.
 * Shared by `CadDocument` and multi-file `AddFile`.
 */
export async function stageUriToLocalPath(
  uri: vscode.Uri,
  context: vscode.ExtensionContext,
  token?: vscode.CancellationToken,
): Promise<string> {
  if (uri.scheme === 'file') {
    return uri.fsPath;
  }

  const cfg = readConfig();
  const stat = await vscode.workspace.fs.stat(uri);
  const isGltf = uri.path.toLowerCase().endsWith('.gltf');

  const cacheRoot = path.join(context.globalStorageUri.fsPath, 'remote-cache');
  fs.mkdirSync(cacheRoot, { recursive: true });
  const key = crypto
    .createHash('sha256')
    .update(`${uri.toString()}|${stat.mtime}|${stat.size}`)
    .digest('hex')
    .slice(0, 16);
  const entryDir = path.join(cacheRoot, key);
  const baseName = path.basename(uri.path);
  const targetFile = path.join(entryDir, baseName);

  let cacheValid = fs.existsSync(targetFile);
  if (cacheValid && isGltf) {
    cacheValid = await isCachedGltfFresh(uri, entryDir, stat);
  }

  if (!cacheValid) {
    await confirmLargeDownload(stat.size, cfg.maxRemoteFileMB);

    const stageDir = path.join(
      cacheRoot,
      `.staging-${key}-${crypto.randomBytes(4).toString('hex')}`,
    );
    try {
      fs.mkdirSync(stageDir, { recursive: true });

      const bytes = await vscode.window.withProgress(
        {
          location: vscode.ProgressLocation.Notification,
          title: `PartScope: caching ${baseName}`,
          cancellable: true,
        },
        async (progress, progToken) => {
          const checkCancelled = () => {
            if (token?.isCancellationRequested || progToken.isCancellationRequested) {
              throw new Error('Remote file download cancelled');
            }
          };
          checkCancelled();
          progress.report({ message: baseName });
          const rootBytes = await vscode.workspace.fs.readFile(uri);
          checkCancelled();

          const siblingMeta: Record<string, { mtime: number; size: number }> = {};

          if (isGltf) {
            // Validate JSON and ALL external buffers[] + images[] URIs BEFORE writing anything.
            const gltfText = Buffer.from(rootBytes).toString('utf8');
            const { allowed, rejected } = extractExternalGltfUris(gltfText);
            if (rejected.length > 0) {
              throw new Error(`Rejected external glTF URI(s): ${rejected.join(', ')}`);
            }

            const remoteDir = vscode.Uri.joinPath(uri, '..');
            const siblingPlan: Array<{
              rel: string;
              uri: vscode.Uri;
              dest: string;
              stat: vscode.FileStat;
            }> = [];
            let cumulativeBytes = rootBytes.byteLength;

            for (const rel of allowed) {
              checkCancelled();
              const segs = decodeRelativeUriSegments(rel);
              const siblingUri = vscode.Uri.joinPath(remoteDir, ...segs);
              const dest = resolveConfinedDest(stageDir, rel);
              const sibStat = await vscode.workspace.fs.stat(siblingUri);
              cumulativeBytes += sibStat.size;
              siblingPlan.push({ rel, uri: siblingUri, dest, stat: sibStat });
            }

            if (cumulativeBytes > stat.size) {
              await confirmLargeDownload(cumulativeBytes, cfg.maxRemoteFileMB);
            }

            let actualTotal = rootBytes.byteLength;
            const maxBytes = cfg.maxRemoteFileMB * 1024 * 1024;
            for (const item of siblingPlan) {
              checkCancelled();
              progress.report({ message: item.rel });
              const sibBytes = await vscode.workspace.fs.readFile(item.uri);
              actualTotal += sibBytes.byteLength;
              if (actualTotal > maxBytes && cumulativeBytes <= maxBytes) {
                await confirmLargeDownload(actualTotal, cfg.maxRemoteFileMB);
              }
              const safeDest = resolveConfinedDest(stageDir, item.rel);
              writeFileAtomic(safeDest, sibBytes);
              siblingMeta[item.rel] = { mtime: item.stat.mtime, size: item.stat.size };
            }

            const manifest: CacheManifest = {
              root: { mtime: stat.mtime, size: stat.size },
              siblings: siblingMeta,
            };
            writeFileAtomic(
              path.join(stageDir, MANIFEST_NAME),
              Buffer.from(JSON.stringify(manifest), 'utf8'),
            );
          }

          writeFileAtomic(path.join(stageDir, baseName), rootBytes);
          return rootBytes;
        },
      );
      void bytes;

      // Atomically swap staging directory into final entryDir.
      let backupDir: string | null = null;
      if (fs.existsSync(entryDir)) {
        backupDir = path.join(
          cacheRoot,
          `.staging-old-${key}-${crypto.randomBytes(4).toString('hex')}`,
        );
        fs.renameSync(entryDir, backupDir);
      }
      try {
        fs.renameSync(stageDir, entryDir);
      } catch (err) {
        if (backupDir && fs.existsSync(backupDir) && !fs.existsSync(entryDir)) {
          fs.renameSync(backupDir, entryDir);
        }
        throw err;
      }
      if (backupDir && fs.existsSync(backupDir)) {
        fs.rmSync(backupDir, { recursive: true, force: true });
      }
    } catch (err) {
      if (fs.existsSync(stageDir)) {
        fs.rmSync(stageDir, { recursive: true, force: true });
      }
      throw err;
    }

    pruneCacheDir(cacheRoot, CACHE_MAX_BYTES, 64, 48, key);
  }

  return targetFile;
}

export class CadDocument implements vscode.CustomDocument {
  readonly uri: vscode.Uri;
  private readonly context: vscode.ExtensionContext;
  private localPath: string | null = null;
  private watcher: vscode.FileSystemWatcher | undefined;
  private debounceTimer: NodeJS.Timeout | undefined;
  private disposed = false;
  private readonly _onDidChangeOnDisk = new vscode.EventEmitter<void>();
  readonly onDidChangeOnDisk = this._onDidChangeOnDisk.event;

  constructor(uri: vscode.Uri, context: vscode.ExtensionContext) {
    this.uri = uri;
    this.context = context;
    this.setupWatcher();
  }

  private setupWatcher(): void {
    const escapedName = globEscape(path.basename(this.uri.path));
    const pattern = new vscode.RelativePattern(
      vscode.Uri.joinPath(this.uri, '..'),
      escapedName,
    );
    this.watcher = vscode.workspace.createFileSystemWatcher(pattern, true, false, true);
    this.watcher.onDidChange(() => {
      if (this.disposed) {
        return;
      }
      if (this.debounceTimer) {
        clearTimeout(this.debounceTimer);
      }
      this.debounceTimer = setTimeout(() => {
        if (!this.disposed) {
          this.localPath = null;
          this._onDidChangeOnDisk.fire();
        }
      }, 250);
    });
  }

  async resolveLocalPath(token?: vscode.CancellationToken): Promise<string> {
    if (this.uri.scheme === 'file') {
      return this.uri.fsPath;
    }
    if (this.localPath && fs.existsSync(this.localPath)) {
      return this.localPath;
    }
    const targetFile = await stageUriToLocalPath(this.uri, this.context, token);
    this.localPath = targetFile;
    return targetFile;
  }

  dispose(): void {
    this.disposed = true;
    if (this.debounceTimer) {
      clearTimeout(this.debounceTimer);
      this.debounceTimer = undefined;
    }
    this.watcher?.dispose();
    this._onDidChangeOnDisk.dispose();
  }
}

import * as crypto from 'crypto';
import * as fs from 'fs';
import * as path from 'path';

const SCHEME_PREFIX_RE = /^[a-zA-Z][a-zA-Z0-9+.-]*:/;

/** Escapes glob metacharacters for VS Code RelativePattern file matching. */
export function globEscape(literal: string): string {
  return literal.replace(/[\\*?[\]{},]/g, (ch) => `\\${ch}`);
}

/**
 * Pure helper validating that a relative external `.gltf` URI stays strictly
 * within the `.gltf` file's parent directory (rejects `..`, absolute paths,
 * Windows drive-relative paths, URL schemes including single-slash `file:/`,
 * percent-encoded traversal, `?query`/`#fragment`, and null/control bytes).
 */
export function isConfinedRelativeUri(uri: string): boolean {
  if (!uri || uri.length === 0) {
    return false;
  }
  if (/^data:/i.test(uri)) {
    return false;
  }
  const checkSingle = (candidate: string): boolean => {
    if (!candidate || /[\x00-\x1f\x7f]/.test(candidate)) {
      return false;
    }
    if (candidate.includes('?') || candidate.includes('#')) {
      return false;
    }
    if (candidate.startsWith('/') || candidate.startsWith('\\')) {
      return false;
    }
    if (SCHEME_PREFIX_RE.test(candidate)) {
      return false;
    }
    if (path.isAbsolute(candidate) || path.win32.isAbsolute(candidate)) {
      return false;
    }
    const slashed = candidate.replace(/\\/g, '/');
    const segments = slashed.split('/');
    if (segments.some((seg) => seg === '..')) {
      return false;
    }
    const normalized = path.posix.normalize(slashed);
    if (
      !normalized ||
      normalized === '.' ||
      normalized === '..' ||
      normalized.startsWith('../') ||
      path.posix.isAbsolute(normalized)
    ) {
      return false;
    }
    return true;
  };

  if (!checkSingle(uri)) {
    return false;
  }

  // Iteratively percent-decode to block `%2e%2e`, `%2f`, `%5c`, double-encoding, etc.
  let current = uri;
  for (let i = 0; i < 3; i++) {
    let decoded: string;
    try {
      decoded = decodeURIComponent(current);
    } catch {
      return false;
    }
    if (decoded === current) {
      break;
    }
    if (!checkSingle(decoded)) {
      return false;
    }
    current = decoded;
  }
  // If still changing after 3 decode passes, reject suspicious multi-encoding.
  try {
    if (decodeURIComponent(current) !== current) {
      return false;
    }
  } catch {
    return false;
  }
  return true;
}

/** Extracts and validates confined external `buffers[]` and `images[]` URIs from a `.gltf` JSON document. */
export function extractExternalGltfUris(gltfJson: string): {
  allowed: string[];
  rejected: string[];
} {
  const parsed: unknown = JSON.parse(gltfJson);
  if (typeof parsed !== 'object' || parsed === null || Array.isArray(parsed)) {
    throw new Error('Invalid glTF JSON: root must be an object');
  }
  const doc = parsed as { buffers?: unknown; images?: unknown };
  const allowedSet = new Set<string>();
  const rejectedSet = new Set<string>();

  const inspectArray = (field: unknown, name: string) => {
    if (field === undefined) {
      return;
    }
    if (!Array.isArray(field)) {
      throw new Error(`Invalid glTF JSON: "${name}" must be an array`);
    }
    for (const item of field) {
      if (typeof item !== 'object' || item === null || Array.isArray(item)) {
        continue;
      }
      const uri = (item as { uri?: unknown }).uri;
      if (uri === undefined) {
        continue;
      }
      if (typeof uri !== 'string') {
        rejectedSet.add(String(uri));
        continue;
      }
      if (!uri || /^data:/i.test(uri)) {
        continue;
      }
      if (isConfinedRelativeUri(uri)) {
        allowedSet.add(uri);
      } else {
        rejectedSet.add(uri);
      }
    }
  };

  inspectArray(doc.buffers, 'buffers');
  inspectArray(doc.images, 'images');

  return {
    allowed: [...allowedSet],
    rejected: [...rejectedSet],
  };
}

/** Backwards-compatible alias covering both `buffers[]` and `images[]`. */
export const extractExternalGltfBufferUris = extractExternalGltfUris;

/** Decodes a confined relative glTF URI into path segments. */
export function decodeRelativeUriSegments(relUri: string): string[] {
  if (!isConfinedRelativeUri(relUri)) {
    throw new Error(`Unsafe relative glTF URI: ${relUri}`);
  }
  const decoded = decodeURIComponent(relUri).replace(/\\/g, '/');
  return decoded.split('/').filter((s) => s.length > 0 && s !== '.');
}

/**
 * Resolves a confined relative URI under `entryDir`, verifying the resolved path
 * stays strictly inside `entryDir` and no existing path component is a symlink.
 */
export function resolveConfinedDest(entryDir: string, relUri: string): string {
  const segments = decodeRelativeUriSegments(relUri);
  if (segments.length === 0) {
    throw new Error(`Empty relative glTF URI: ${relUri}`);
  }
  const root = path.resolve(entryDir);
  const dest = path.resolve(root, ...segments);
  const prefix = root.endsWith(path.sep) ? root : root + path.sep;
  if (!dest.startsWith(prefix)) {
    throw new Error(`glTF URI escapes cache directory: ${relUri}`);
  }
  // Check existing path components for symlinks.
  let cur = root;
  for (const seg of segments) {
    cur = path.join(cur, seg);
    if (fs.existsSync(cur)) {
      const st = fs.lstatSync(cur);
      if (st.isSymbolicLink()) {
        throw new Error(`Refusing symlink in cache path: ${relUri}`);
      }
    }
  }
  return dest;
}

/** Writes bytes atomically via sibling temp file + rename. */
export function writeFileAtomic(destPath: string, data: Uint8Array): void {
  fs.mkdirSync(path.dirname(destPath), { recursive: true });
  const tmpPath = `${destPath}.tmp-${process.pid}-${crypto.randomBytes(4).toString('hex')}`;
  try {
    fs.writeFileSync(tmpPath, data);
    fs.renameSync(tmpPath, destPath);
  } catch (err) {
    try {
      if (fs.existsSync(tmpPath)) {
        fs.unlinkSync(tmpPath);
      }
    } catch {
      // Ignore cleanup failure.
    }
    throw err;
  }
}

/** Computes recursive byte size of a directory or file without following symlinks. */
export function computeDirSize(targetPath: string): number {
  let st: fs.Stats;
  try {
    st = fs.lstatSync(targetPath);
  } catch {
    return 0;
  }
  if (st.isSymbolicLink()) {
    return 0;
  }
  if (st.isFile()) {
    return st.size;
  }
  if (!st.isDirectory()) {
    return 0;
  }
  let total = 0;
  let entries: fs.Dirent[];
  try {
    entries = fs.readdirSync(targetPath, { withFileTypes: true });
  } catch {
    return 0;
  }
  for (const entry of entries) {
    const child = path.join(targetPath, entry.name);
    if (entry.isSymbolicLink()) {
      continue;
    }
    if (entry.isDirectory()) {
      total += computeDirSize(child);
    } else if (entry.isFile()) {
      try {
        total += fs.lstatSync(child).size;
      } catch {
        // Ignore vanished files.
      }
    }
  }
  return total;
}

/** Simple bounded LRU cache entry tracker (used for remote-cached CAD files). */
export interface CacheRecord {
  key: string;
  localPath: string;
  size: number;
  mtime: number;
  lastUsed: number;
}

export interface EvictionOptions {
  maxEntries?: number;
  targetEntries?: number;
  protectKeys?: Set<string>;
}

export function selectEvictions(
  records: CacheRecord[],
  maxBytes: number,
  opts?: EvictionOptions,
): CacheRecord[] {
  const maxEntries = opts?.maxEntries ?? Infinity;
  const targetEntries = opts?.targetEntries ?? maxEntries;
  const protectKeys = opts?.protectKeys;

  const total = records.reduce((s, r) => s + r.size, 0);
  let remainingCount = records.length;
  if (total <= maxBytes && remainingCount <= maxEntries) {
    return [];
  }
  const sorted = [...records].sort((a, b) => a.lastUsed - b.lastUsed || a.mtime - b.mtime);
  let remainingBytes = total;
  const evict: CacheRecord[] = [];
  for (const r of sorted) {
    if (remainingBytes <= maxBytes && remainingCount <= targetEntries) {
      break;
    }
    if (protectKeys?.has(r.key)) {
      continue;
    }
    evict.push(r);
    remainingBytes -= r.size;
    remainingCount -= 1;
  }
  return evict;
}

/**
 * Prunes `cacheRoot` using recursive directory byte sizes and LRU entry counts,
 * wired through `selectEvictions`. Never deletes `protectKey`.
 */
export function pruneCacheDir(
  cacheRoot: string,
  maxBytes: number,
  maxEntries = 64,
  targetEntries = 48,
  protectKey?: string,
): string[] {
  if (!fs.existsSync(cacheRoot)) {
    return [];
  }
  const records: CacheRecord[] = [];
  const staleStaging: string[] = [];
  const now = Date.now();

  for (const name of fs.readdirSync(cacheRoot)) {
    const full = path.join(cacheRoot, name);
    let st: fs.Stats;
    try {
      st = fs.lstatSync(full);
    } catch {
      continue;
    }
    if (name.startsWith('.staging-')) {
      if (now - st.mtimeMs > 60 * 60 * 1000) {
        staleStaging.push(full);
      }
      continue;
    }
    if (!st.isDirectory()) {
      continue;
    }
    const size = computeDirSize(full);
    records.push({
      key: name,
      localPath: full,
      size,
      mtime: st.mtimeMs,
      lastUsed: st.mtimeMs,
    });
  }

  for (const dir of staleStaging) {
    try {
      fs.rmSync(dir, { recursive: true, force: true });
    } catch {
      // Best effort.
    }
  }

  const protectKeys = protectKey ? new Set([protectKey]) : undefined;
  const evictions = selectEvictions(records, maxBytes, {
    maxEntries,
    targetEntries,
    protectKeys,
  });
  const evictedKeys: string[] = [];
  for (const rec of evictions) {
    try {
      fs.rmSync(rec.localPath, { recursive: true, force: true });
      evictedKeys.push(rec.key);
    } catch {
      // Best effort.
    }
  }
  return evictedKeys;
}

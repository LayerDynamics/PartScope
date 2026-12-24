import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

import {
  decodeBinaryFrame,
  encodeJson,
  encodePacket,
  FLAG_BINARY_FRAME,
  FrameDecoder,
  MAX_FRAME_BYTES,
  MsgType,
  PROTOCOL_VERSION,
  validateWebviewMessage,
} from '../out-test/test-protocol.mjs';
import {
  computeDirSize,
  extractExternalGltfBufferUris,
  extractExternalGltfUris,
  globEscape,
  isConfinedRelativeUri,
  pruneCacheDir,
  resolveConfinedDest,
  selectEvictions,
  writeFileAtomic,
} from '../out-test/test-remote-cache.mjs';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(__dirname, '..', '..');

function locateSidecarBinary() {
  const exe = process.platform === 'win32' ? 'partscope-core.exe' : 'partscope-core';
  const candidates = [
    path.join(repoRoot, 'partscope-core', 'target', 'release', exe),
    path.join(repoRoot, 'partscope-core', 'target', 'debug', exe),
  ];
  return candidates.find((p) => fs.existsSync(p)) ?? null;
}

test('protocol FrameDecoder round-trips fragmented control and binary Frame packets', () => {
  const meta = {
    viewport_id: 3,
    frame_seq: 7,
    width: 640,
    height: 400,
    quality: 'settled',
    format: 'png',
    render_ms: 1.5,
    overlay_labels: [],
  };
  const metaBuf = Buffer.from(JSON.stringify(meta), 'utf8');
  const fakePng = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 1, 2, 3]);
  const payload = Buffer.alloc(4 + metaBuf.length + fakePng.length);
  payload.writeUInt32LE(metaBuf.length, 0);
  metaBuf.copy(payload, 4);
  fakePng.copy(payload, 4 + metaBuf.length);

  const full = encodePacket(MsgType.Frame, 42, payload, FLAG_BINARY_FRAME);

  const dec = new FrameDecoder();
  assert.equal(dec.push(full.subarray(0, 5)).length, 0);
  assert.equal(dec.push(full.subarray(5, 19)).length, 0);
  const packets = dec.push(full.subarray(19));
  assert.equal(packets.length, 1);
  const decoded = decodeBinaryFrame(packets[0].payload);
  assert.deepEqual(decoded.meta, meta);
  assert.deepEqual(Buffer.from(decoded.imageBytes), fakePng);
});

test('protocol FrameDecoder handles byte-by-byte splits, multi-chunk frames, and resets after oversized frame error', () => {
  const dec = new FrameDecoder();

  // Poison with oversized header length, verify it throws AND resets cleanly.
  const badHdr = Buffer.alloc(10);
  badHdr.writeUInt32LE(MAX_FRAME_BYTES + 1, 0);
  badHdr.writeUInt8(MsgType.Ack, 4);
  assert.throws(() => dec.push(badHdr), /Oversized incoming frame/);

  // Next valid frame must decode cleanly (no permanently poisoned state).
  const valid = encodeJson(MsgType.Ack, 99, { ok: true });
  const recovered = [];
  for (let i = 0; i < valid.length; i++) {
    recovered.push(...dec.push(valid.subarray(i, i + 1)));
  }
  assert.equal(recovered.length, 1);
  assert.equal(recovered[0].msgType, MsgType.Ack);
  assert.equal(recovered[0].requestId, 99);
  assert.deepEqual(JSON.parse(recovered[0].payload.toString('utf8')), { ok: true });

  // Multi-chunk 2 MiB payload without quadratic stalls.
  const big = Buffer.alloc(2 * 1024 * 1024, 0x5a);
  const pkt = encodePacket(MsgType.Frame, 7, big, FLAG_BINARY_FRAME);
  const chunkSize = 16 * 1024;
  const out = [];
  for (let off = 0; off < pkt.length; off += chunkSize) {
    out.push(...dec.push(pkt.subarray(off, Math.min(pkt.length, off + chunkSize))));
  }
  assert.equal(out.length, 1);
  assert.equal(out[0].payload.length, big.length);
  assert.equal(out[0].payload[0], 0x5a);
  assert.equal(out[0].payload[big.length - 1], 0x5a);
});

test('decodeBinaryFrame rejects truncated and invalid meta JSON safely', () => {
  assert.throws(() => decodeBinaryFrame(Buffer.alloc(2)));
  const hugeMeta = Buffer.alloc(8);
  hugeMeta.writeUInt32LE(0xffffffff, 0);
  assert.throws(() => decodeBinaryFrame(hugeMeta));
  const badMeta = Buffer.from(JSON.stringify({ viewport_id: 'nope' }), 'utf8');
  const buf = Buffer.alloc(4 + badMeta.length);
  buf.writeUInt32LE(badMeta.length, 0);
  badMeta.copy(buf, 4);
  assert.throws(() => decodeBinaryFrame(buf));
});

test('validateWebviewMessage sanitizes dimensions, rejects null/malformed messages and invalid camera actions', () => {
  assert.equal(validateWebviewMessage(null), null);
  assert.equal(validateWebviewMessage('hello'), null);
  assert.equal(validateWebviewMessage({ type: 'unknown' }), null);

  assert.equal(validateWebviewMessage({ type: 'resize', width: 0, height: 100, dpr: 1 }), null);
  assert.equal(validateWebviewMessage({ type: 'resize', width: NaN, height: 100, dpr: 1 }), null);
  assert.deepEqual(validateWebviewMessage({ type: 'resize', width: 99999, height: 50.4, dpr: Infinity }), {
    type: 'resize',
    width: 8192,
    height: 50,
    dpr: 1,
  });

  assert.deepEqual(validateWebviewMessage({ type: 'render_state', mode: 'wireframe', show_grid: false }), {
    type: 'render_state',
    mode: 'wireframe',
    show_grid: false,
  });
  assert.equal(validateWebviewMessage({ type: 'render_state', mode: 'bogus' }), null);

  assert.equal(validateWebviewMessage({ type: 'camera', action: { kind: 'orbit', d_yaw: NaN, d_pitch: 0 } }), null);
  assert.equal(validateWebviewMessage({ type: 'camera', action: { kind: 'preset', view: 'diagonal' } }), null);
  assert.deepEqual(validateWebviewMessage({ type: 'camera', action: { kind: 'set_up_axis', axis: 'y' } }), {
    type: 'camera',
    action: { kind: 'set_up_axis', axis: 'y' },
  });
  assert.equal(validateWebviewMessage({ type: 'frame_ack', frame_seq: -1 }), null);
  assert.deepEqual(validateWebviewMessage({ type: 'frame_ack', frame_seq: 12 }), {
    type: 'frame_ack',
    frame_seq: 12,
  });

  // Phase 2a messages
  assert.deepEqual(validateWebviewMessage({ type: 'add_file' }), { type: 'add_file' });
  assert.deepEqual(validateWebviewMessage({ type: 'remove_file', file_id: 2 }), {
    type: 'remove_file',
    file_id: 2,
  });
  assert.equal(validateWebviewMessage({ type: 'remove_file', file_id: 0 }), null);
  assert.equal(validateWebviewMessage({ type: 'remove_file', file_id: 1.5 }), null);
  assert.deepEqual(
    validateWebviewMessage({
      type: 'render_state',
      mode: 'shaded',
      show_construction: false,
      hidden_nodes: [2, 3],
      node_opacity: [{ node_id: 4, opacity: 0.01 }],
      isolated_nodes: [4],
    }),
    {
      type: 'render_state',
      mode: 'shaded',
      show_construction: false,
      hidden_nodes: [2, 3],
      node_opacity: [{ node_id: 4, opacity: 0.05 }],
      isolated_nodes: [4],
    },
  );
  assert.equal(
    validateWebviewMessage({ type: 'render_state', mode: 'shaded', hidden_nodes: [-1] }),
    null,
  );
  assert.equal(
    validateWebviewMessage({
      type: 'render_state',
      mode: 'shaded',
      node_opacity: [{ node_id: 1, opacity: NaN }],
    }),
    null,
  );
  assert.deepEqual(
    validateWebviewMessage({ type: 'render_state', mode: 'shaded', isolated_nodes: null }),
    { type: 'render_state', mode: 'shaded', isolated_nodes: null },
  );
});

test('remote glTF path confinement rejects traversal, schemes, drive-relative, encoded traversal, query/fragment, null bytes', () => {
  assert.equal(isConfinedRelativeUri('geom.bin'), true);
  assert.equal(isConfinedRelativeUri('sub/geom.bin'), true);
  assert.equal(isConfinedRelativeUri('textures/my%20tex.png'), true);
  assert.equal(isConfinedRelativeUri('../secret.bin'), false);
  assert.equal(isConfinedRelativeUri('sub/../../secret.bin'), false);
  assert.equal(isConfinedRelativeUri('/etc/passwd'), false);
  assert.equal(isConfinedRelativeUri('\\windows\\system32\\config'), false);
  assert.equal(isConfinedRelativeUri('file:///etc/passwd'), false);
  assert.equal(isConfinedRelativeUri('file:/etc/passwd'), false);
  assert.equal(isConfinedRelativeUri('http:foo.bin'), false);
  assert.equal(isConfinedRelativeUri('https://example.com/a.bin'), false);
  assert.equal(isConfinedRelativeUri('C:foo.bin'), false);
  assert.equal(isConfinedRelativeUri('C:\\foo.bin'), false);
  assert.equal(isConfinedRelativeUri('%2e%2e/secret.bin'), false);
  assert.equal(isConfinedRelativeUri('sub/%2e%2e%2f%2e%2e/secret.bin'), false);
  assert.equal(isConfinedRelativeUri('sub%5c..%5csecret.bin'), false);
  assert.equal(isConfinedRelativeUri('%252e%252e/secret.bin'), false);
  assert.equal(isConfinedRelativeUri('geom.bin?token=1'), false);
  assert.equal(isConfinedRelativeUri('geom.bin#frag'), false);
  assert.equal(isConfinedRelativeUri('geom.bin\0.png'), false);

  const sample = JSON.stringify({
    buffers: [
      { uri: 'ok.bin', byteLength: 10 },
      { uri: 'data:application/octet-stream;base64,AAAA', byteLength: 3 },
      { uri: '../evil.bin', byteLength: 10 },
      { uri: 'file:/abs/evil.bin', byteLength: 10 },
    ],
    images: [
      { uri: 'tex/albedo.png' },
      { uri: 'data:image/png;base64,AAAA' },
      { uri: '%2e%2e/secret.png' },
      { uri: 'C:drive.png' },
    ],
  });
  const res = extractExternalGltfUris(sample);
  assert.deepEqual(res.allowed, ['ok.bin', 'tex/albedo.png']);
  assert.deepEqual(res.rejected, ['../evil.bin', 'file:/abs/evil.bin', '%2e%2e/secret.png', 'C:drive.png']);
  assert.deepEqual(extractExternalGltfBufferUris(sample), res);
});

test('globEscape escapes pattern metacharacters', () => {
  assert.equal(globEscape('part[1].step'), 'part\\[1\\].step');
  assert.equal(globEscape('a*b?{c,d}.stl'), 'a\\*b\\?\\{c\\,d\\}.stl');
});

test('pruneCacheDir measures recursive directory sizes and never evicts protected newest entry', () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'partscope-cache-test-'));
  try {
    const mkEntry = (name, size, ageMs) => {
      const dir = path.join(root, name);
      const nested = path.join(dir, 'nested');
      fs.mkdirSync(nested, { recursive: true });
      const file = path.join(nested, 'data.bin');
      writeFileAtomic(file, Buffer.alloc(size, 1));
      const ts = new Date(Date.now() - ageMs);
      fs.utimesSync(file, ts, ts);
      fs.utimesSync(nested, ts, ts);
      fs.utimesSync(dir, ts, ts);
    };

    mkEntry('old-a', 2000, 10_000);
    mkEntry('mid-b', 2000, 5_000);
    mkEntry('new-c', 2000, 100);

    assert.equal(computeDirSize(path.join(root, 'old-a')), 2000);

    const evicted = pruneCacheDir(root, 4000, 64, 48, 'new-c');
    assert.deepEqual(evicted, ['old-a']);
    assert.equal(fs.existsSync(path.join(root, 'old-a')), false);
    assert.equal(fs.existsSync(path.join(root, 'mid-b')), true);
    assert.equal(fs.existsSync(path.join(root, 'new-c')), true);

    // Count-based eviction stops cleanly at targetEntries and keeps protected entry.
    for (let i = 0; i < 6; i++) {
      mkEntry(`extra-${i}`, 10, 20_000 - i * 1000);
    }
    const evictedCount = pruneCacheDir(root, 1_000_000, 5, 3, 'new-c');
    assert.ok(evictedCount.length > 0);
    assert.equal(evictedCount.includes('new-c'), false);
    assert.equal(fs.existsSync(path.join(root, 'new-c')), true);
    assert.ok(fs.readdirSync(root).length <= 3);

    // Symlink rejection in resolveConfinedDest.
    const linkTarget = path.join(root, 'outside.bin');
    fs.writeFileSync(linkTarget, 'secret');
    const entryDir = path.join(root, 'new-c');
    fs.symlinkSync(linkTarget, path.join(entryDir, 'evil-link.bin'));
    assert.throws(() => resolveConfinedDest(entryDir, 'evil-link.bin'), /symlink/);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test('selectEvictions drops oldest entries until under maxBytes', () => {
  const evict = selectEvictions(
    [
      { key: 'a', localPath: '/a', size: 100, mtime: 1, lastUsed: 10 },
      { key: 'b', localPath: '/b', size: 100, mtime: 2, lastUsed: 30 },
      { key: 'c', localPath: '/c', size: 100, mtime: 3, lastUsed: 20 },
    ],
    200,
  );
  assert.deepEqual(evict.map((e) => e.key), ['a']);
});

test('live Node <-> Rust partscope-core E2E covers render, resize, render state, malformed JSON recovery, and snapshot', async () => {
  const bin = locateSidecarBinary();
  assert.ok(bin, 'missing compiled partscope-core binary (checked target/release and target/debug)');

  const stepPath = path.join(repoRoot, 'test-corpus', 'step', 'box_with_hole.step');
  assert.equal(fs.existsSync(stepPath), true, `missing STEP fixture at ${stepPath}`);

  const tempDir = fs.mkdtempSync(path.join(os.tmpdir(), 'partscope-node-e2e-'));
  fs.chmodSync(tempDir, 0o700);
  const sock =
    process.platform === 'win32'
      ? `\\\\.\\pipe\\partscope-node-e2e-${process.pid}-${Date.now()}`
      : path.join(tempDir, 'ipc.sock');

  const proc = spawn(bin, ['--socket', sock], { stdio: ['ignore', 'pipe', 'pipe'] });
  let stderr = '';
  proc.stderr?.on('data', (d) => {
    stderr += d.toString();
  });

  let socket = null;
  try {
    const start = Date.now();
    while (!socket && Date.now() - start < 10_000) {
      if (proc.exitCode !== null) {
        throw new Error(`partscope-core exited early (code=${proc.exitCode}): ${stderr}`);
      }
      try {
        socket = await new Promise((resolve, reject) => {
          const s = net.createConnection(sock);
          const onErr = (err) => {
            s.destroy();
            reject(err);
          };
          s.once('connect', () => {
            s.removeListener('error', onErr);
            resolve(s);
          });
          s.once('error', onErr);
        });
      } catch {
        await new Promise((r) => setTimeout(r, 60));
      }
    }
    assert.ok(socket, `failed to connect to partscope-core socket: ${stderr}`);

    const dec = new FrameDecoder();
    const queue = [];
    const waiters = [];
    let closedError = null;
    const drainWaiters = () => {
      while (waiters.length > 0 && (queue.length > 0 || closedError)) {
        const w = waiters.shift();
        clearTimeout(w.timer);
        if (queue.length > 0) {
          w.resolve(queue.shift());
        } else {
          w.reject(closedError);
        }
      }
    };
    socket.on('data', (chunk) => {
      for (const pkt of dec.push(chunk)) {
        queue.push(pkt);
      }
      drainWaiters();
    });
    socket.on('close', () => {
      closedError = new Error('Socket closed unexpectedly');
      drainWaiters();
    });
    const nextPkt = (timeoutMs = 15_000) => {
      if (queue.length > 0) {
        return Promise.resolve(queue.shift());
      }
      if (closedError) {
        return Promise.reject(closedError);
      }
      return new Promise((resolve, reject) => {
        const timer = setTimeout(() => {
          const idx = waiters.findIndex((w) => w.timer === timer);
          if (idx >= 0) {
            waiters.splice(idx, 1);
          }
          reject(new Error(`Timed out waiting for packet after ${timeoutMs}ms`));
        }, timeoutMs);
        waiters.push({ resolve, reject, timer });
      });
    };

    const nextOfTypes = async (types, timeoutMs = 15_000) => {
      const deadline = Date.now() + timeoutMs;
      while (true) {
        const rem = Math.max(100, deadline - Date.now());
        const p = await nextPkt(rem);
        if (types.includes(p.msgType)) {
          return p;
        }
      }
    };

    // 1. Hello
    socket.write(encodeJson(MsgType.Hello, 1, { protocol_version: PROTOCOL_VERSION, client_capabilities: [] }));
    const helloAckPkt = await nextPkt();
    assert.equal(helloAckPkt.msgType, MsgType.HelloAck);
    const helloAck = JSON.parse(helloAckPkt.payload.toString('utf8'));
    assert.equal(helloAck.protocol_version, PROTOCOL_VERSION);
    assert.ok(helloAck.gpu_adapter.length > 0);

    // 2. Open box_with_hole.step
    socket.write(encodeJson(MsgType.Open, 2, { path: stepPath, linear_deflection: 0.1, angular_deflection: 0.35 }));
    let opened = null;
    while (true) {
      const p = await nextPkt();
      if (p.msgType === MsgType.SceneOpened) {
        opened = JSON.parse(p.payload.toString('utf8'));
      } else if (p.msgType === MsgType.StreamEnd) {
        break;
      } else if (p.msgType === MsgType.Error) {
        throw new Error(p.payload.toString('utf8'));
      }
    }
    assert.ok(opened && opened.triangle_count > 0 && opened.face_count === 7);

    // 3. CreateViewport -> verify settled PNG frame bytes + FrameAck
    socket.write(encodeJson(MsgType.CreateViewport, 3, { scene_id: opened.scene_id, width: 640, height: 400, dpr: 1.0 }));
    const vpPkt = await nextPkt();
    assert.equal(vpPkt.msgType, MsgType.ViewportCreated);
    const vpCreated = JSON.parse(vpPkt.payload.toString('utf8'));
    const framePkt = await nextOfTypes([MsgType.Frame, MsgType.Error]);
    assert.equal(framePkt.msgType, MsgType.Frame);
    const { meta, imageBytes } = decodeBinaryFrame(framePkt.payload);
    assert.equal(meta.format, 'png');
    assert.equal(meta.quality, 'settled');
    assert.deepEqual([...imageBytes.slice(0, 8)], [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
    socket.write(encodeJson(MsgType.FrameAck, 4, { viewport_id: vpCreated.viewport_id, frame_seq: meta.frame_seq }));

    // 4. ResizeViewport + SetRenderState
    socket.write(encodeJson(MsgType.ResizeViewport, 5, { viewport_id: vpCreated.viewport_id, width: 320, height: 240, dpr: 1.0 }));
    const resizedFrame = await nextOfTypes([MsgType.Frame, MsgType.Error]);
    assert.equal(resizedFrame.msgType, MsgType.Frame);
    const rf = decodeBinaryFrame(resizedFrame.payload);
    assert.equal(rf.meta.width, 320);
    assert.equal(rf.meta.height, 240);
    socket.write(encodeJson(MsgType.FrameAck, 6, { viewport_id: vpCreated.viewport_id, frame_seq: rf.meta.frame_seq }));

    socket.write(encodeJson(MsgType.SetRenderState, 7, { viewport_id: vpCreated.viewport_id, mode: 'wireframe', show_grid: false, interactive_scale: 0.75 }));
    const wireFrame = await nextOfTypes([MsgType.Frame, MsgType.Error]);
    assert.equal(wireFrame.msgType, MsgType.Frame);
    const wf = decodeBinaryFrame(wireFrame.payload);
    socket.write(encodeJson(MsgType.FrameAck, 8, { viewport_id: vpCreated.viewport_id, frame_seq: wf.meta.frame_seq }));

    // 5. SaveSnapshot success + error path (if server validates malformed JSON / invalid viewport)
    const snapPath = path.join(tempDir, 'snapshot.png');
    socket.write(encodeJson(MsgType.SaveSnapshot, 9, { viewport_id: vpCreated.viewport_id, width: 320, height: 240, path: snapPath }));
    const snapAck = await nextOfTypes([MsgType.Ack, MsgType.Error]);
    assert.equal(snapAck.msgType, MsgType.Ack);
    assert.equal(fs.existsSync(snapPath), true);
    const snapBytes = fs.readFileSync(snapPath);
    assert.deepEqual([...snapBytes.subarray(0, 8)], [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);

    // Invalid viewport snapshot returns Error, not Ack.
    socket.write(encodeJson(MsgType.SaveSnapshot, 10, { viewport_id: 99999, width: 320, height: 240, path: snapPath }));
    const badSnap = await nextOfTypes([MsgType.Ack, MsgType.Error]);
    assert.equal(badSnap.msgType, MsgType.Error);

    // 6. Phase 2a: AddFile -> SetRenderState (hide/opacity/isolate) -> RemoveFile
    const asmPath = path.join(repoRoot, 'test-corpus', 'step', 'multi_part_colored_assembly.step');
    assert.equal(fs.existsSync(asmPath), true, `missing assembly fixture at ${asmPath}`);
    socket.write(encodeJson(MsgType.AddFile, 20, { scene_id: opened.scene_id, path: asmPath, linear_deflection: 0.2, angular_deflection: 0.4 }));
    let updated = null;
    while (true) {
      const p = await nextPkt();
      if (p.msgType === MsgType.SceneUpdated) {
        updated = JSON.parse(p.payload.toString('utf8'));
      } else if (p.msgType === MsgType.StreamEnd) {
        break;
      } else if (p.msgType === MsgType.Error) {
        throw new Error(p.payload.toString('utf8'));
      }
    }
    assert.ok(updated && updated.file_id === 2 && updated.added_nodes.length >= 2);
    const addFramePkt = await nextOfTypes([MsgType.Frame, MsgType.Error]);
    assert.equal(addFramePkt.msgType, MsgType.Frame);
    const addFrame = decodeBinaryFrame(addFramePkt.payload);
    socket.write(encodeJson(MsgType.FrameAck, 21, { viewport_id: vpCreated.viewport_id, frame_seq: addFrame.meta.frame_seq }));

    const addedChild = updated.added_nodes.find((n) => n.parent_id !== null)?.node_id ?? updated.added_nodes[0].node_id;
    socket.write(encodeJson(MsgType.SetRenderState, 22, {
      viewport_id: vpCreated.viewport_id,
      mode: 'shaded',
      show_grid: false,
      interactive_scale: 0.75,
      hidden_nodes: [addedChild],
      node_opacity: [{ node_id: opened.nodes[0].node_id, opacity: 0.4 }],
      isolated_nodes: null,
    }));
    const stateFramePkt = await nextOfTypes([MsgType.Frame, MsgType.Error]);
    assert.equal(stateFramePkt.msgType, MsgType.Frame);
    const stateFrame = decodeBinaryFrame(stateFramePkt.payload);
    assert.deepEqual([...stateFrame.imageBytes.slice(0, 8)], [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
    socket.write(encodeJson(MsgType.FrameAck, 23, { viewport_id: vpCreated.viewport_id, frame_seq: stateFrame.meta.frame_seq }));

    socket.write(encodeJson(MsgType.RemoveFile, 24, { scene_id: opened.scene_id, file_id: 2 }));
    const rmAck = await nextOfTypes([MsgType.Ack, MsgType.Error]);
    assert.equal(rmAck.msgType, MsgType.Ack);
    const rmFramePkt = await nextOfTypes([MsgType.Frame, MsgType.Error]);
    assert.equal(rmFramePkt.msgType, MsgType.Frame);
    const rmFrame = decodeBinaryFrame(rmFramePkt.payload);
    socket.write(encodeJson(MsgType.FrameAck, 25, { viewport_id: vpCreated.viewport_id, frame_seq: rmFrame.meta.frame_seq }));

    // 7. Malformed JSON recovery
    socket.write(encodePacket(MsgType.ResizeViewport, 11, Buffer.from('{bad json', 'utf8')));
    const badRes = await nextOfTypes([MsgType.Error]);
    assert.equal(badRes.msgType, MsgType.Error);

    // 7. Close and verify clean exit
    socket.write(encodeJson(MsgType.Close, 12, { scene_id: opened.scene_id }));
    const closeAck = await nextOfTypes([MsgType.Ack, MsgType.Error]);
    assert.equal(closeAck.msgType, MsgType.Ack);
    socket.end();

    const code = await new Promise((resolve) => {
      if (proc.exitCode !== null) {
        resolve(proc.exitCode);
      } else {
        proc.once('exit', resolve);
      }
    });
    assert.equal(code, 0);
  } finally {
    socket?.destroy();
    if (proc.exitCode === null && proc.signalCode === null) {
      proc.kill();
      await new Promise((resolve) => {
        const t = setTimeout(() => {
          try {
            proc.kill('SIGKILL');
          } catch {
            // Ignore.
          }
          resolve();
        }, 2000);
        t.unref();
        proc.once('exit', () => {
          clearTimeout(t);
          resolve();
        });
      });
    }
    fs.rmSync(tempDir, { recursive: true, force: true });
  }
});

test('assembly properties convert lengths, areas and volumes independently and preserve unavailable volume', async () => {
  const { build } = await import('esbuild');
  const result = await build({
    entryPoints: ['webview/ui.ts'], write: false, bundle: true, format: 'esm',
  });
  const { formatProperties } = await import('data:text/javascript;base64,' +
    Buffer.from(result.outputFiles[0].contents).toString('base64'));
  const part = { area_mm2: 22 * 25.4 ** 2, volume_mm3: 6 * 25.4 ** 3, center_mm: [12.7, 25.4, 38.1] };
  assert.deepEqual(formatProperties(part, 'inch'), [
    'Surface ≈ 22 in²', 'Volume ≈ 6 in³', 'Center of mass ≈ (0.5, 1, 1.5) in',
  ]);
  assert.deepEqual(formatProperties({ area_mm2: 1200, volume_mm3: null, center_mm: null }, 'mm'),
    ['Surface ≈ 1200 mm²', 'Solid volume unavailable']);
});

test('Explorer routes all supported formats directly to one default PartScope editor', () => {
  const editors = JSON.parse(fs.readFileSync('package.json')).contributes.customEditors;
  for (const ext of 'step stp iges igs brep brp stl obj ply glb gltf 3mf'.split(' ')) {
    for (const suffix of [ext, ext.toUpperCase()]) {
      assert.equal(editors.filter(e => e.priority === 'default' && e.selector.some(s =>
        new RegExp('^' + s.filenamePattern.slice(2) + '$').test(suffix))).length, 1, suffix);
    }
  }
});

test('reload maps duplicate parts within reattached files after ID compaction', async () => {
  const { build } = await import('esbuild');
  const result = await build({entryPoints:['src/remap.ts'],write:false,bundle:true,format:'esm'});
  const { remapNodes } = await import('data:text/javascript;base64,' +
    Buffer.from(result.outputFiles[0].contents).toString('base64'));
  const part = (file_id,node_id) => ({file_id,node_id,name:'Pin',parent_id:1,is_construction:false});
  assert.deepEqual([...remapNodes([part(2,4),part(3,6),part(3,7)], [part(2,4),part(2,5)],
    new Map([[3,2]]))], [[6,4],[7,5]]);
});

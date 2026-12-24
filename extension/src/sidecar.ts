import { ChildProcess, spawn } from 'child_process';
import * as crypto from 'crypto';
import * as fs from 'fs';
import * as net from 'net';
import * as os from 'os';
import * as path from 'path';
import * as vscode from 'vscode';
import {
  decodeBinaryFrame,
  encodeJson,
  FrameDecoder,
  FrameMeta,
  HelloAck,
  isPlainObject,
  MsgType,
  PROTOCOL_VERSION,
  RawPacket,
} from './protocol';
import { readConfig } from './settings';

type FrameListener = (meta: FrameMeta, imageBytes: Uint8Array) => void;
type PendingWaiter = {
  resolve: (pkt: RawPacket) => void;
  reject: (err: Error) => void;
  timer: NodeJS.Timeout;
};

export interface ProgressEvent {
  requestId: number;
  done: number;
  total: number;
  stage: string;
}

export interface SidecarErrorEvent {
  requestId: number;
  code: string;
  message: string;
}

const DEFAULT_REQUEST_TIMEOUT_MS = 30_000;
const CONNECT_TIMEOUT_MS = 10_000;
const HELLO_TIMEOUT_MS = 10_000;
const SIGKILL_FALLBACK_MS = 2_000;
const MAX_PENDING_FRAMES = 16;
const RESTART_WINDOW_MS = 60_000;
const MAX_RESTARTS_IN_WINDOW = 5;
const BASE_RESTART_BACKOFF_MS = 500;
const MAX_RESTART_BACKOFF_MS = 8_000;
const STABILITY_RESET_MS = 30_000;

function isExecutable(filePath: string): boolean {
  try {
    const st = fs.statSync(filePath);
    if (!st.isFile()) {
      return false;
    }
    const mode = process.platform === 'win32' ? fs.constants.R_OK : fs.constants.X_OK;
    fs.accessSync(filePath, mode);
    return true;
  } catch {
    return false;
  }
}

export class SidecarClient {
  private readonly context: vscode.ExtensionContext;
  private readonly output: vscode.OutputChannel;
  private proc: ChildProcess | null = null;
  private socket: net.Socket | null = null;
  private socketPath: string | null = null;
  private socketDir: string | null = null;
  private decoder = new FrameDecoder();
  private nextReqId = 1;
  private pending = new Map<number, PendingWaiter>();
  private frameListeners = new Map<number, FrameListener>();
  private pendingFrames = new Map<number, { meta: FrameMeta; imageBytes: Uint8Array }>();
  private crashCounts = new Map<string, number>();
  private activeFileCounts = new Map<string, number>();
  private helloAck: HelloAck | null = null;
  private starting: Promise<HelloAck> | null = null;
  private disposed = false;
  private ready = false;
  private serverEpoch = 0;
  private restartTimestamps: number[] = [];
  private restartTimer: NodeJS.Timeout | null = null;
  private stabilityTimer: NodeJS.Timeout | null = null;
  private restartAttempts = 0;

  readonly onDidRestart = new vscode.EventEmitter<void>();
  readonly onProgress = new vscode.EventEmitter<ProgressEvent>();
  readonly onSidecarError = new vscode.EventEmitter<SidecarErrorEvent>();

  constructor(context: vscode.ExtensionContext, output: vscode.OutputChannel) {
    this.context = context;
    this.output = output;
  }

  getAdapterInfo(): HelloAck | null {
    return this.helloAck;
  }

  getServerEpoch(): number {
    return this.serverEpoch;
  }

  private locateBinary(): string {
    const override = readConfig().sidecarPath;
    if (override) {
      if (!fs.existsSync(override)) {
        throw new Error(`Configured partScope.sidecarPath does not exist: ${override}`);
      }
      if (!isExecutable(override)) {
        throw new Error(`Configured partScope.sidecarPath is not executable: ${override}`);
      }
      return override;
    }
    const exe = process.platform === 'win32' ? 'partscope-core.exe' : 'partscope-core';
    const candidates = [
      path.join(this.context.extensionPath, 'bin', `${process.platform}-${process.arch}`, exe),
      path.join(this.context.extensionPath, '..', 'partscope-core', 'target', 'release', exe),
      path.join(this.context.extensionPath, '..', 'partscope-core', 'target', 'debug', exe),
    ];
    for (const c of candidates) {
      if (isExecutable(c)) {
        return c;
      }
    }
    throw new Error(
      `Could not locate executable partscope-core binary. Checked:\n${candidates.join('\n')}\nSet partScope.sidecarPath to override.`,
    );
  }

  private createSocketLocation(): { sockPath: string; sockDir: string | null } {
    if (process.platform === 'win32') {
      const id = crypto.randomBytes(6).toString('hex');
      return {
        sockPath: `\\\\.\\pipe\\partscope-${process.pid}-${Date.now()}-${id}`,
        sockDir: null,
      };
    }
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'partscope-'));
    fs.chmodSync(dir, 0o700);
    return {
      sockPath: path.join(dir, 'ipc.sock'),
      sockDir: dir,
    };
  }

  private cleanupSocketDir(dir: string | null): void {
    if (!dir) {
      return;
    }
    try {
      fs.rmSync(dir, { recursive: true, force: true });
    } catch {
      // Best-effort cleanup.
    }
  }

  private killProcessWithFallback(proc: ChildProcess | null): void {
    if (!proc || proc.exitCode !== null || proc.signalCode !== null) {
      return;
    }
    try {
      proc.kill();
    } catch {
      return;
    }
    const timer = setTimeout(() => {
      if (proc.exitCode === null && proc.signalCode === null) {
        try {
          proc.kill('SIGKILL');
        } catch {
          // Already exited.
        }
      }
    }, SIGKILL_FALLBACK_MS);
    timer.unref();
    proc.once('exit', () => clearTimeout(timer));
  }

  async ensureStarted(): Promise<HelloAck> {
    if (this.disposed) {
      throw new Error('Sidecar client has been disposed');
    }
    if (this.helloAck && this.socket && !this.socket.destroyed) {
      return this.helloAck;
    }
    if (this.starting) {
      return this.starting;
    }
    this.starting = this.startInternal().finally(() => {
      this.starting = null;
    });
    return this.starting;
  }

  private async startInternal(): Promise<HelloAck> {
    const bin = this.locateBinary();
    const { sockPath, sockDir } = this.createSocketLocation();
    this.socketPath = sockPath;
    this.socketDir = sockDir;
    this.ready = false;
    this.pendingFrames.clear();

    let startupExited = false;
    let startupExitReason: string | null = null;
    let proc: ChildProcess | null = null;
    let socket: net.Socket | null = null;

    const cleanupStartupFailure = () => {
      if (this.socket === socket) {
        this.socket = null;
      }
      socket?.destroy();
      if (this.proc === proc) {
        this.proc = null;
      }
      this.killProcessWithFallback(proc);
      if (this.socketDir === sockDir) {
        this.socketDir = null;
      }
      this.socketPath = null;
      this.cleanupSocketDir(sockDir);
      this.helloAck = null;
      this.ready = false;
    };

    try {
      this.output.appendLine(`[sidecar] spawning ${bin} --socket ${sockPath}`);
      proc = spawn(bin, ['--socket', sockPath], {
        stdio: ['ignore', 'pipe', 'pipe'],
      });
      this.proc = proc;

      proc.stdout?.on('data', (d) => this.output.append(d.toString()));
      proc.stderr?.on('data', (d) => this.output.append(d.toString()));

      proc.on('error', (err) => {
        this.output.appendLine(`[sidecar] spawn error: ${err.message}`);
        startupExited = true;
        startupExitReason = `Failed to spawn sidecar: ${err.message}`;
        if (this.ready && this.proc === proc) {
          this.handleUnexpectedExit(sockDir);
        } else {
          this.rejectAllPending(new Error(startupExitReason));
        }
      });

      proc.on('exit', (code, signal) => {
        this.output.appendLine(`[sidecar] exited code=${code} signal=${signal}`);
        startupExited = true;
        startupExitReason = `Sidecar exited during startup (code=${code}, signal=${signal})`;
        if (this.proc === proc) {
          if (this.ready) {
            this.handleUnexpectedExit(sockDir);
          } else {
            this.rejectAllPending(new Error(startupExitReason));
            this.cleanupSocketDir(sockDir);
            if (this.socketDir === sockDir) {
              this.socketDir = null;
            }
          }
        }
      });

      socket = await this.connectWithRetry(
        sockPath,
        CONNECT_TIMEOUT_MS,
        () => startupExited || this.disposed,
        () => startupExitReason ?? (this.disposed ? 'Sidecar client disposed' : null),
      );
      if (this.disposed) {
        throw new Error('Sidecar client disposed');
      }

      this.socket = socket;
      this.decoder = new FrameDecoder();

      const activeSocket = socket;
      activeSocket.on('data', (chunk: Buffer) => {
        try {
          const packets = this.decoder.push(chunk);
          for (const pkt of packets) {
            this.handlePacket(pkt);
          }
        } catch (err) {
          this.output.appendLine(`[sidecar] decode error: ${String(err)}`);
          this.decoder.reset();
          this.rejectAllPending(
            err instanceof Error ? err : new Error(`Sidecar protocol error: ${String(err)}`),
          );
          activeSocket.destroy();
        }
      });

      activeSocket.on('error', (err) => {
        this.output.appendLine(`[sidecar] socket error: ${err.message}`);
      });

      activeSocket.on('close', () => {
        if (this.socket !== activeSocket) {
          return;
        }
        this.socket = null;
        this.rejectAllPending(new Error('Sidecar socket closed'));
        if (this.ready && !this.disposed) {
          this.handleUnexpectedExit(sockDir);
        }
      });

      const ackPkt = await this.request(
        MsgType.Hello,
        {
          protocol_version: PROTOCOL_VERSION,
          client_capabilities: ['binary_frame'],
        },
        HELLO_TIMEOUT_MS,
      );
      if (ackPkt.msgType === MsgType.Error) {
        throw new Error(`Handshake failed: ${ackPkt.payload.toString('utf8')}`);
      }
      const ack = JSON.parse(ackPkt.payload.toString('utf8')) as HelloAck;
      if (ack.protocol_version !== PROTOCOL_VERSION) {
        throw new Error(
          `Protocol version mismatch: expected ${PROTOCOL_VERSION}, got ${ack.protocol_version}`,
        );
      }

      this.helloAck = ack;
      this.serverEpoch += 1;
      this.ready = true;
      if (this.stabilityTimer) {
        clearTimeout(this.stabilityTimer);
      }
      this.stabilityTimer = setTimeout(() => {
        this.restartAttempts = 0;
      }, STABILITY_RESET_MS);
      this.stabilityTimer.unref();

      this.output.appendLine(`[sidecar] ready adapter=${ack.gpu_adapter} sw=${ack.is_software}`);
      return ack;
    } catch (err) {
      cleanupStartupFailure();
      throw err;
    }
  }

  private async connectWithRetry(
    sockPath: string,
    timeoutMs: number,
    shouldAbort: () => boolean,
    abortReason: () => string | null,
  ): Promise<net.Socket> {
    const start = Date.now();
    while (Date.now() - start < timeoutMs) {
      if (shouldAbort()) {
        throw new Error(abortReason() ?? 'Sidecar connection aborted');
      }
      try {
        return await new Promise<net.Socket>((resolve, reject) => {
          const s = net.createConnection(sockPath);
          const onError = (err: Error) => {
            s.removeListener('connect', onConnect);
            s.destroy();
            reject(err);
          };
          const onConnect = () => {
            s.removeListener('error', onError);
            resolve(s);
          };
          s.once('connect', onConnect);
          s.once('error', onError);
        });
      } catch {
        if (shouldAbort()) {
          throw new Error(abortReason() ?? 'Sidecar connection aborted');
        }
        await new Promise((r) => setTimeout(r, 80));
      }
    }
    throw new Error(`Timed out connecting to sidecar socket ${sockPath}`);
  }

  private handlePacket(pkt: RawPacket): void {
    if (pkt.msgType === MsgType.Frame) {
      try {
        const { meta, imageBytes } = decodeBinaryFrame(pkt.payload);
        const listener = this.frameListeners.get(meta.viewport_id);
        if (listener) {
          listener(meta, imageBytes);
        } else {
          // Buffer initial frame so it isn't lost if it arrives right after ViewportCreated
          // before the caller registers onFrame(viewportId, ...).
          if (this.pendingFrames.size >= MAX_PENDING_FRAMES && !this.pendingFrames.has(meta.viewport_id)) {
            const oldestKey = this.pendingFrames.keys().next().value;
            if (oldestKey !== undefined) {
              this.pendingFrames.delete(oldestKey);
            }
          }
          this.pendingFrames.set(meta.viewport_id, { meta, imageBytes });
        }
      } catch (err) {
        this.output.appendLine(`[sidecar] bad Frame: ${String(err)}`);
      }
      return;
    }

    if (pkt.msgType === MsgType.Progress) {
      try {
        const parsed: unknown = JSON.parse(pkt.payload.toString('utf8'));
        if (isPlainObject(parsed)) {
          this.onProgress.fire({
            requestId: pkt.requestId,
            done: typeof parsed.done === 'number' ? parsed.done : 0,
            total: typeof parsed.total === 'number' ? parsed.total : 0,
            stage: typeof parsed.stage === 'string' ? parsed.stage : '',
          });
        }
      } catch {
        // Ignore malformed progress payload.
      }
      return;
    }

    if (pkt.msgType === MsgType.StreamEnd) {
      return;
    }

    const waiter = this.pending.get(pkt.requestId);
    if (waiter) {
      this.pending.delete(pkt.requestId);
      clearTimeout(waiter.timer);
      waiter.resolve(pkt);
      return;
    }

    if (pkt.msgType === MsgType.Error) {
      let code = 'sidecar_error';
      let message = pkt.payload.toString('utf8');
      try {
        const parsed: unknown = JSON.parse(message);
        if (isPlainObject(parsed)) {
          if (typeof parsed.code === 'string') {
            code = parsed.code;
          }
          if (typeof parsed.message === 'string') {
            message = parsed.message;
          }
        }
      } catch {
        // Keep raw UTF-8 text.
      }
      this.output.appendLine(`[sidecar] unsolicited error req=${pkt.requestId} code=${code}: ${message}`);
      this.onSidecarError.fire({ requestId: pkt.requestId, code, message });
    }
  }

  private rejectAllPending(err: Error): void {
    for (const [, waiter] of this.pending) {
      clearTimeout(waiter.timer);
      waiter.reject(err);
    }
    this.pending.clear();
  }

  private handleUnexpectedExit(sockDir: string | null): void {
    if (this.disposed || !this.ready) {
      return;
    }
    this.ready = false;
    this.helloAck = null;
    if (this.stabilityTimer) {
      clearTimeout(this.stabilityTimer);
      this.stabilityTimer = null;
    }
    const oldSocket = this.socket;
    this.socket = null;
    oldSocket?.destroy();
    const oldProc = this.proc;
    this.proc = null;
    this.killProcessWithFallback(oldProc);
    this.pendingFrames.clear();
    if (this.socketDir === sockDir) {
      this.socketDir = null;
    }
    this.socketPath = null;
    this.cleanupSocketDir(sockDir);

    // Poison-file circuit breaker: increment crash counter for active files.
    for (const fp of this.activeFileCounts.keys()) {
      this.crashCounts.set(fp, (this.crashCounts.get(fp) ?? 0) + 1);
    }
    this.rejectAllPending(new Error('Sidecar exited unexpectedly'));

    // Restart backoff + cap to prevent infinite crash loops.
    const now = Date.now();
    this.restartTimestamps = this.restartTimestamps.filter((t) => now - t < RESTART_WINDOW_MS);
    if (this.restartTimestamps.length >= MAX_RESTARTS_IN_WINDOW) {
      const msg = `PartScope sidecar crashed ${this.restartTimestamps.length} times within ${RESTART_WINDOW_MS / 1000}s. Automatic restart halted; check the PartScope Output channel.`;
      this.output.appendLine(`[sidecar] ${msg}`);
      this.onSidecarError.fire({ requestId: 0, code: 'restart_limit', message: msg });
      return;
    }
    this.restartTimestamps.push(now);
    const delayMs = Math.min(
      MAX_RESTART_BACKOFF_MS,
      BASE_RESTART_BACKOFF_MS * Math.pow(2, this.restartAttempts),
    );
    this.restartAttempts += 1;
    this.output.appendLine(`[sidecar] scheduling restart in ${delayMs}ms`);
    if (this.restartTimer) {
      clearTimeout(this.restartTimer);
    }
    this.restartTimer = setTimeout(() => {
      this.restartTimer = null;
      if (!this.disposed) {
        this.onDidRestart.fire();
      }
    }, delayMs);
    this.restartTimer.unref();
  }

  isQuarantined(filePath: string): boolean {
    return (this.crashCounts.get(filePath) ?? 0) >= 2;
  }

  trackActiveFile(filePath: string, active: boolean): void {
    const cur = this.activeFileCounts.get(filePath) ?? 0;
    if (active) {
      this.activeFileCounts.set(filePath, cur + 1);
    } else if (cur <= 1) {
      this.activeFileCounts.delete(filePath);
    } else {
      this.activeFileCounts.set(filePath, cur - 1);
    }
  }

  onFrame(viewportId: number, listener: FrameListener): vscode.Disposable {
    this.frameListeners.set(viewportId, listener);
    const buffered = this.pendingFrames.get(viewportId);
    if (buffered) {
      this.pendingFrames.delete(viewportId);
      queueMicrotask(() => {
        if (!this.disposed && this.frameListeners.get(viewportId) === listener) {
          listener(buffered.meta, buffered.imageBytes);
        }
      });
    }
    return new vscode.Disposable(() => {
      if (this.frameListeners.get(viewportId) === listener) {
        this.frameListeners.delete(viewportId);
      }
    });
  }

  send(msgType: number, body: unknown): void {
    if (this.disposed || !this.socket || this.socket.destroyed) {
      return;
    }
    if (msgType === MsgType.DestroyViewport && isPlainObject(body) && typeof body.viewport_id === 'number') {
      this.pendingFrames.delete(body.viewport_id);
    }
    const reqId = this.nextReqId++;
    this.socket.write(encodeJson(msgType, reqId, body));
  }

  async request(
    msgType: number,
    body: unknown,
    timeoutMs = DEFAULT_REQUEST_TIMEOUT_MS,
  ): Promise<RawPacket> {
    if (this.disposed || !this.socket || this.socket.destroyed) {
      throw new Error('Sidecar is not connected');
    }
    const reqId = this.nextReqId++;
    return new Promise<RawPacket>((resolve, reject) => {
      const timer = setTimeout(() => {
        if (this.pending.delete(reqId)) {
          reject(new Error(`Sidecar request timed out after ${timeoutMs}ms (msgType=${msgType})`));
        }
      }, timeoutMs);
      timer.unref();
      this.pending.set(reqId, { resolve, reject, timer });
      try {
        this.socket!.write(encodeJson(msgType, reqId, body), (err) => {
          if (err && this.pending.delete(reqId)) {
            clearTimeout(timer);
            reject(err);
          }
        });
      } catch (err) {
        if (this.pending.delete(reqId)) {
          clearTimeout(timer);
        }
        reject(err instanceof Error ? err : new Error(String(err)));
      }
    });
  }

  dispose(): void {
    if (this.disposed) {
      return;
    }
    this.disposed = true;
    this.ready = false;
    if (this.restartTimer) {
      clearTimeout(this.restartTimer);
      this.restartTimer = null;
    }
    if (this.stabilityTimer) {
      clearTimeout(this.stabilityTimer);
      this.stabilityTimer = null;
    }
    this.rejectAllPending(new Error('Sidecar client disposed'));
    this.frameListeners.clear();
    this.pendingFrames.clear();
    this.socket?.destroy();
    this.socket = null;
    this.killProcessWithFallback(this.proc);
    this.proc = null;
    this.cleanupSocketDir(this.socketDir);
    this.socketDir = null;
    this.socketPath = null;
    this.onDidRestart.dispose();
    this.onProgress.dispose();
    this.onSidecarError.dispose();
  }
}

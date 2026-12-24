export const PROTOCOL_VERSION = 1;
export const HEADER_LEN = 10;
export const MAX_FRAME_BYTES = 64 * 1024 * 1024;
export const FLAG_BINARY_FRAME = 0x01;

export const MIN_VIEWPORT_DIM = 16;
export const MAX_VIEWPORT_DIM = 8192;
export const MIN_DPR = 0.5;
export const MAX_DPR = 4.0;

export const MsgType = {
  Hello: 1,
  Open: 2,
  Close: 3,
  CreateViewport: 4,
  ResizeViewport: 5,
  CameraInput: 6,
  SetRenderState: 7,
  SaveSnapshot: 8,
  DestroyViewport: 9,
  FrameAck: 10,
  Cancel: 11,
  AddFile: 12,
  RemoveFile: 13,

  HelloAck: 128,
  SceneOpened: 129,
  ViewportCreated: 130,
  Frame: 131,
  Progress: 132,
  StreamEnd: 133,
  Ack: 134,
  Error: 135,
  SceneUpdated: 136,
} as const;

export type MsgTypeValue = (typeof MsgType)[keyof typeof MsgType];

export type RenderMode = 'shaded' | 'edges' | 'wireframe' | 'xray';
export type UpAxis = 'z' | 'y';
export type ViewPreset = 'iso' | 'front' | 'back' | 'left' | 'right' | 'top' | 'bottom';

export type CameraAction =
  | { kind: 'orbit'; d_yaw: number; d_pitch: number }
  | { kind: 'pan'; dx: number; dy: number }
  | { kind: 'zoom'; delta: number }
  | { kind: 'preset'; view: ViewPreset }
  | { kind: 'set_projection'; ortho: boolean }
  | { kind: 'set_up_axis'; axis: UpAxis }
  | { kind: 'fit' };

export interface NodeOpacity {
  node_id: number;
  opacity: number;
}

export interface SceneNodeMeta {
  node_id: number;
  parent_id: number | null;
  file_id?: number;
  name: string;
  color?: [number, number, number, number] | null;
  is_construction: boolean;
  properties?: {
    area_mm2: number;
    volume_mm3: number | null;
    center_mm: [number, number, number] | null;
  };
}

export interface SceneUpdated {
  scene_id: number;
  file_id: number;
  added_nodes: SceneNodeMeta[];
  total_triangle_count: number;
  total_face_count: number;
  bbox_min: [number, number, number] | null;
  bbox_max: [number, number, number] | null;
  warnings: string[];
}

export type ValidatedWebviewMessage =
  | {
      type: 'ready';
      width: number;
      height: number;
      dpr: number;
      mode?: RenderMode;
      show_grid?: boolean;
      up_axis?: UpAxis;
    }
  | { type: 'resize'; width: number; height: number; dpr: number }
  | { type: 'camera'; action: CameraAction }
  | {
      type: 'render_state';
      mode: RenderMode;
      show_grid?: boolean;
      show_construction?: boolean;
      hidden_nodes?: number[];
      node_opacity?: NodeOpacity[];
      isolated_nodes?: number[] | null;
    }
  | { type: 'frame_ack'; frame_seq: number }
  | { type: 'save_snapshot' }
  | { type: 'add_file' }
  | { type: 'remove_file'; file_id: number };

const RENDER_MODES = new Set<string>(['shaded', 'edges', 'wireframe', 'xray']);
const UP_AXES = new Set<string>(['z', 'y']);
const VIEW_PRESETS = new Set<string>(['iso', 'front', 'back', 'left', 'right', 'top', 'bottom']);

export function isPlainObject(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

export function clampViewportDim(value: unknown, fallback = 800): number {
  const n = typeof value === 'number' ? value : Number(value);
  if (!Number.isFinite(n)) {
    return fallback;
  }
  return Math.min(MAX_VIEWPORT_DIM, Math.max(MIN_VIEWPORT_DIM, Math.round(n)));
}

export function clampDpr(value: unknown, fallback = 1): number {
  const n = typeof value === 'number' ? value : Number(value);
  if (!Number.isFinite(n)) {
    return fallback;
  }
  return Math.min(MAX_DPR, Math.max(MIN_DPR, n));
}

export function clampSeq(value: unknown): number | null {
  const n = typeof value === 'number' ? value : Number(value);
  if (!Number.isFinite(n) || n < 0 || !Number.isSafeInteger(Math.floor(n))) {
    return null;
  }
  return Math.floor(n);
}

export function validateRenderMode(value: unknown): RenderMode | null {
  return typeof value === 'string' && RENDER_MODES.has(value) ? (value as RenderMode) : null;
}

export function validateUpAxis(value: unknown): UpAxis | null {
  return typeof value === 'string' && UP_AXES.has(value) ? (value as UpAxis) : null;
}

export function validateCameraAction(value: unknown): CameraAction | null {
  if (!isPlainObject(value) || typeof value.kind !== 'string') {
    return null;
  }
  switch (value.kind) {
    case 'orbit': {
      const { d_yaw, d_pitch } = value;
      if (
        typeof d_yaw !== 'number' ||
        typeof d_pitch !== 'number' ||
        !Number.isFinite(d_yaw) ||
        !Number.isFinite(d_pitch)
      ) {
        return null;
      }
      return { kind: 'orbit', d_yaw, d_pitch };
    }
    case 'pan': {
      const { dx, dy } = value;
      if (
        typeof dx !== 'number' ||
        typeof dy !== 'number' ||
        !Number.isFinite(dx) ||
        !Number.isFinite(dy)
      ) {
        return null;
      }
      return { kind: 'pan', dx, dy };
    }
    case 'zoom': {
      const { delta } = value;
      if (typeof delta !== 'number' || !Number.isFinite(delta)) {
        return null;
      }
      return { kind: 'zoom', delta };
    }
    case 'preset': {
      if (typeof value.view !== 'string' || !VIEW_PRESETS.has(value.view)) {
        return null;
      }
      return { kind: 'preset', view: value.view as ViewPreset };
    }
    case 'set_projection': {
      if (typeof value.ortho !== 'boolean') {
        return null;
      }
      return { kind: 'set_projection', ortho: value.ortho };
    }
    case 'set_up_axis': {
      const axis = validateUpAxis(value.axis);
      if (!axis) {
        return null;
      }
      return { kind: 'set_up_axis', axis };
    }
    case 'fit':
      return { kind: 'fit' };
    default:
      return null;
  }
}

function validateNodeIdArray(raw: unknown): number[] | null {
  if (!Array.isArray(raw)) {
    return null;
  }
  const out: number[] = [];
  for (const item of raw) {
    if (typeof item !== 'number' || !Number.isInteger(item) || item <= 0 || item > 0xffffffff) {
      return null;
    }
    out.push(item);
  }
  return out;
}

function validateNodeOpacityArray(raw: unknown): NodeOpacity[] | null {
  if (!Array.isArray(raw)) {
    return null;
  }
  const out: NodeOpacity[] = [];
  for (const item of raw) {
    if (
      !isPlainObject(item) ||
      typeof item.node_id !== 'number' ||
      !Number.isInteger(item.node_id) ||
      item.node_id <= 0 ||
      item.node_id > 0xffffffff ||
      typeof item.opacity !== 'number' ||
      !Number.isFinite(item.opacity)
    ) {
      return null;
    }
    out.push({
      node_id: item.node_id,
      opacity: Math.min(1, Math.max(0.05, item.opacity)),
    });
  }
  return out;
}

export function validateWebviewMessage(raw: unknown): ValidatedWebviewMessage | null {
  if (!isPlainObject(raw) || typeof raw.type !== 'string') {
    return null;
  }
  switch (raw.type) {
    case 'ready': {
      const out: ValidatedWebviewMessage = {
        type: 'ready',
        width: clampViewportDim(raw.width, 800),
        height: clampViewportDim(raw.height, 600),
        dpr: clampDpr(raw.dpr, 1),
      };
      const mode = validateRenderMode(raw.mode);
      if (mode) {
        out.mode = mode;
      }
      if (typeof raw.show_grid === 'boolean') {
        out.show_grid = raw.show_grid;
      }
      const upAxis = validateUpAxis(raw.up_axis);
      if (upAxis) {
        out.up_axis = upAxis;
      }
      return out;
    }
    case 'resize': {
      const w = typeof raw.width === 'number' ? raw.width : Number(raw.width);
      const h = typeof raw.height === 'number' ? raw.height : Number(raw.height);
      if (!Number.isFinite(w) || !Number.isFinite(h) || w <= 0 || h <= 0) {
        return null;
      }
      return {
        type: 'resize',
        width: clampViewportDim(w, 800),
        height: clampViewportDim(h, 600),
        dpr: clampDpr(raw.dpr, 1),
      };
    }
    case 'camera': {
      const action = validateCameraAction(raw.action);
      if (!action) {
        return null;
      }
      return { type: 'camera', action };
    }
    case 'render_state': {
      const mode = validateRenderMode(raw.mode);
      if (!mode) {
        return null;
      }
      const out: ValidatedWebviewMessage = { type: 'render_state', mode };
      if (typeof raw.show_grid === 'boolean') {
        out.show_grid = raw.show_grid;
      }
      if (typeof raw.show_construction === 'boolean') {
        out.show_construction = raw.show_construction;
      }
      if (raw.hidden_nodes !== undefined) {
        const hidden = validateNodeIdArray(raw.hidden_nodes);
        if (!hidden) {
          return null;
        }
        out.hidden_nodes = hidden;
      }
      if (raw.node_opacity !== undefined) {
        const opacities = validateNodeOpacityArray(raw.node_opacity);
        if (!opacities) {
          return null;
        }
        out.node_opacity = opacities;
      }
      if (raw.isolated_nodes !== undefined) {
        if (raw.isolated_nodes === null) {
          out.isolated_nodes = null;
        } else {
          const iso = validateNodeIdArray(raw.isolated_nodes);
          if (!iso) {
            return null;
          }
          out.isolated_nodes = iso;
        }
      }
      return out;
    }
    case 'frame_ack': {
      const frame_seq = clampSeq(raw.frame_seq);
      if (frame_seq === null) {
        return null;
      }
      return { type: 'frame_ack', frame_seq };
    }
    case 'save_snapshot':
      return { type: 'save_snapshot' };
    case 'add_file':
      return { type: 'add_file' };
    case 'remove_file': {
      const fid = raw.file_id;
      if (typeof fid !== 'number' || !Number.isInteger(fid) || fid <= 0 || fid > 0xffffffff) {
        return null;
      }
      return { type: 'remove_file', file_id: fid };
    }
    default:
      return null;
  }
}

export interface RawPacket {
  msgType: number;
  flags: number;
  requestId: number;
  payload: Buffer;
}

export interface FrameMeta {
  viewport_id: number;
  frame_seq: number;
  width: number;
  height: number;
  quality: 'interactive' | 'settled';
  format: 'jpeg' | 'png';
  render_ms: number;
  overlay_labels: Array<{ id: number; x_px: number; y_px: number; text: string; kind: string }>;
}

export interface HelloAck {
  protocol_version: number;
  server_version: string;
  backends: string[];
  capabilities: string[];
  gpu_adapter: string;
  is_software: boolean;
}

export interface SceneOpened {
  scene_id: number;
  backend: string;
  unit_reported: string | null;
  solid_count: number;
  shell_count: number;
  face_count: number;
  edge_count: number;
  triangle_count: number;
  point_count: number;
  bbox_min: [number, number, number] | null;
  bbox_max: [number, number, number] | null;
  warnings: string[];
  nodes: SceneNodeMeta[];
}

export interface ViewportCreated {
  viewport_id: number;
}

export function encodePacket(msgType: number, requestId: number, payload: Buffer, flags = 0): Buffer {
  if (payload.length > MAX_FRAME_BYTES) {
    throw new Error(`Frame payload too large: ${payload.length}`);
  }
  const buf = Buffer.allocUnsafe(HEADER_LEN + payload.length);
  buf.writeUInt32LE(payload.length, 0);
  buf.writeUInt8(msgType, 4);
  buf.writeUInt8(flags, 5);
  buf.writeUInt32LE(requestId >>> 0, 6);
  payload.copy(buf, HEADER_LEN);
  return buf;
}

export function encodeJson(msgType: number, requestId: number, body: unknown): Buffer {
  return encodePacket(msgType, requestId, Buffer.from(JSON.stringify(body), 'utf8'), 0);
}

export function decodeBinaryFrame(payload: Buffer): { meta: FrameMeta; imageBytes: Uint8Array } {
  if (payload.length < 4) {
    throw new Error('Malformed binary Frame: missing meta length');
  }
  const metaLen = payload.readUInt32LE(0);
  // Overflow-safe check (avoids 4 + metaLen wrapping on 32-bit math).
  if (metaLen > payload.length - 4) {
    throw new Error('Malformed binary Frame: truncated meta JSON');
  }
  const parsed: unknown = JSON.parse(payload.subarray(4, 4 + metaLen).toString('utf8'));
  if (
    !isPlainObject(parsed) ||
    typeof parsed.viewport_id !== 'number' ||
    typeof parsed.frame_seq !== 'number' ||
    typeof parsed.width !== 'number' ||
    typeof parsed.height !== 'number' ||
    (parsed.format !== 'png' && parsed.format !== 'jpeg')
  ) {
    throw new Error('Malformed binary Frame: invalid meta JSON');
  }
  const slice = payload.subarray(4 + metaLen);
  const imageBytes = new Uint8Array(slice.byteLength);
  imageBytes.set(slice);
  return { meta: parsed as unknown as FrameMeta, imageBytes };
}

/**
 * Incremental O(n) stream parser for 10-byte LE length-prefixed PartScope frames.
 * Stores incoming chunks in a queue to avoid O(n^2) concatenation and releases
 * consumed backing slabs immediately. Resets state automatically on protocol error.
 */
export class FrameDecoder {
  private chunks: Buffer[] = [];
  private readOffset = 0;
  private totalLen = 0;
  private readonly headerScratch = Buffer.allocUnsafe(HEADER_LEN);

  reset(): void {
    this.chunks = [];
    this.readOffset = 0;
    this.totalLen = 0;
  }

  private peekBytes(count: number, target: Buffer): void {
    let copied = 0;
    let ci = 0;
    let off = this.readOffset;
    while (copied < count) {
      const chunk = this.chunks[ci];
      const avail = chunk.length - off;
      const take = Math.min(avail, count - copied);
      chunk.copy(target, copied, off, off + take);
      copied += take;
      off += take;
      if (off >= chunk.length) {
        ci += 1;
        off = 0;
      }
    }
  }

  private consumeInto(out: Buffer): void {
    let copied = 0;
    const count = out.length;
    while (copied < count) {
      const head = this.chunks[0];
      const avail = head.length - this.readOffset;
      const take = Math.min(avail, count - copied);
      head.copy(out, copied, this.readOffset, this.readOffset + take);
      copied += take;
      this.readOffset += take;
      this.totalLen -= take;
      if (this.readOffset >= head.length) {
        this.chunks.shift();
        this.readOffset = 0;
      }
    }
  }

  private skipBytes(count: number): void {
    let remaining = count;
    while (remaining > 0) {
      const head = this.chunks[0];
      const avail = head.length - this.readOffset;
      const drop = Math.min(avail, remaining);
      this.readOffset += drop;
      this.totalLen -= drop;
      remaining -= drop;
      if (this.readOffset >= head.length) {
        this.chunks.shift();
        this.readOffset = 0;
      }
    }
  }

  push(chunk: Buffer): RawPacket[] {
    if (chunk.length > 0) {
      // Copy small or full chunks so caller-owned pooled slabs cannot be mutated later.
      this.chunks.push(chunk);
      this.totalLen += chunk.length;
    }
    const out: RawPacket[] = [];
    while (this.totalLen >= HEADER_LEN) {
      let hdr: Buffer;
      if (this.chunks[0].length - this.readOffset >= HEADER_LEN) {
        hdr = this.chunks[0].subarray(this.readOffset, this.readOffset + HEADER_LEN);
      } else {
        this.peekBytes(HEADER_LEN, this.headerScratch);
        hdr = this.headerScratch;
      }
      const len = hdr.readUInt32LE(0);
      if (len > MAX_FRAME_BYTES) {
        this.reset();
        throw new Error(`Oversized incoming frame: ${len}`);
      }
      if (this.totalLen - HEADER_LEN < len) {
        break;
      }
      const msgType = hdr.readUInt8(4);
      const flags = hdr.readUInt8(5);
      const requestId = hdr.readUInt32LE(6);
      this.skipBytes(HEADER_LEN);
      const payload = len === 0 ? Buffer.alloc(0) : Buffer.allocUnsafe(len);
      if (len > 0) {
        this.consumeInto(payload);
      }
      out.push({ msgType, flags, requestId, payload });
    }
    return out;
  }
}

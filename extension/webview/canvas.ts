export interface FrameMeta {
  viewport_id: number;
  frame_seq: number;
  width: number;
  height: number;
  quality: 'interactive' | 'settled';
  format: 'jpeg' | 'png';
  render_ms: number;
}

interface QueuedFrame {
  epoch: number;
  meta: FrameMeta;
  bytes: ArrayBuffer;
}

export class CanvasView {
  private readonly canvas: HTMLCanvasElement;
  private readonly ctx: CanvasRenderingContext2D;
  private readonly onAck: (seq: number) => void;
  private readonly onResize: (w: number, h: number, dpr: number) => void;
  private readonly ro: ResizeObserver;
  private resizeTimer: number | undefined;
  private dprQuery: MediaQueryList | null = null;
  private readonly onDprChange = () => {
    this.watchDpr();
    this.scheduleResize();
  };
  private lastW = 0;
  private lastH = 0;
  private lastDpr = 0;

  private epoch = 0;
  private latestSeq = 0;
  private drawing = false;
  private queued: QueuedFrame | null = null;

  constructor(
    canvas: HTMLCanvasElement,
    onAck: (seq: number) => void,
    onResize: (w: number, h: number, dpr: number) => void,
  ) {
    this.canvas = canvas;
    const ctx = canvas.getContext('2d');
    if (!ctx) {
      throw new Error('Could not acquire 2D canvas context');
    }
    this.ctx = ctx;
    this.onAck = onAck;
    this.onResize = onResize;

    this.ro = new ResizeObserver(() => {
      this.scheduleResize();
    });
    this.ro.observe(canvas);
    this.watchDpr();
  }

  private watchDpr(): void {
    if (this.dprQuery) {
      this.dprQuery.removeEventListener('change', this.onDprChange);
    }
    if (typeof window.matchMedia !== 'function') {
      this.dprQuery = null;
      return;
    }
    const dpr = window.devicePixelRatio || 1;
    this.dprQuery = window.matchMedia(`(resolution: ${dpr}dppx)`);
    this.dprQuery.addEventListener('change', this.onDprChange);
  }

  private scheduleResize(): void {
    if (this.resizeTimer !== undefined) {
      window.clearTimeout(this.resizeTimer);
    }
    this.resizeTimer = window.setTimeout(() => {
      this.resizeTimer = undefined;
      const w = this.canvas.clientWidth;
      const h = this.canvas.clientHeight;
      if (w <= 0 || h <= 0) {
        return;
      }
      const dpr = window.devicePixelRatio || 1;
      if (w === this.lastW && h === this.lastH && dpr === this.lastDpr) {
        return;
      }
      this.lastW = w;
      this.lastH = h;
      this.lastDpr = dpr;
      this.onResize(w, h, dpr);
    }, 60);
  }

  /** Resets frame sequence tracking when a new viewport epoch begins (reload or restart). */
  resetEpoch(): void {
    this.epoch += 1;
    this.latestSeq = 0;
    this.queued = null;
  }

  async drawFrame(meta: FrameMeta, buffer: ArrayBuffer): Promise<void> {
    const frameEpoch = this.epoch;
    if (meta.frame_seq < this.latestSeq) {
      this.onAck(meta.frame_seq);
      return;
    }
    this.latestSeq = meta.frame_seq;

    if (this.drawing) {
      // Drop superseded queued frame and ACK it so server backpressure never stalls.
      if (this.queued && this.queued.epoch === this.epoch) {
        this.onAck(this.queued.meta.frame_seq);
      }
      this.queued = { epoch: frameEpoch, meta, bytes: buffer };
      return;
    }

    this.drawing = true;
    let next: QueuedFrame | null = { epoch: frameEpoch, meta, bytes: buffer };
    try {
      while (next) {
        const current = next;
        next = null;
        await this.paintOne(current);
        if (this.queued) {
          next = this.queued;
          this.queued = null;
        }
      }
    } finally {
      this.drawing = false;
    }
  }

  private async paintOne(frame: QueuedFrame): Promise<void> {
    const { epoch, meta, bytes } = frame;
    let bitmap: ImageBitmap | null = null;
    try {
      if (epoch !== this.epoch || meta.frame_seq < this.latestSeq) {
        return;
      }
      const mime = meta.format === 'png' ? 'image/png' : 'image/jpeg';
      const blob = new Blob([bytes], { type: mime });
      bitmap = await createImageBitmap(blob);
      // Re-check epoch and sequence after async decode so stale frames never overwrite newer ones.
      if (epoch !== this.epoch || meta.frame_seq < this.latestSeq) {
        return;
      }
      const dpr = window.devicePixelRatio || 1;
      const targetW = Math.max(16, Math.round(this.canvas.clientWidth * dpr));
      const targetH = Math.max(16, Math.round(this.canvas.clientHeight * dpr));
      if (this.canvas.width !== targetW || this.canvas.height !== targetH) {
        this.canvas.width = targetW;
        this.canvas.height = targetH;
      }
      this.ctx.drawImage(bitmap, 0, 0, targetW, targetH);
    } catch (err) {
      // Never let a corrupt image stall backpressure; log for debugging.
      console.error('PartScope: failed to decode/draw frame', err);
    } finally {
      bitmap?.close();
      if (epoch === this.epoch) {
        this.onAck(meta.frame_seq);
      }
    }
  }

  dispose(): void {
    this.ro.disconnect();
    if (this.resizeTimer !== undefined) {
      window.clearTimeout(this.resizeTimer);
      this.resizeTimer = undefined;
    }
    if (this.dprQuery) {
      this.dprQuery.removeEventListener('change', this.onDprChange);
      this.dprQuery = null;
    }
    this.queued = null;
  }
}

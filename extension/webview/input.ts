export function attachInput(
  canvas: HTMLCanvasElement,
  sendCamera: (action: Record<string, unknown>) => void,
): () => void {
  let activePointerId: number | null = null;
  let button = 0;
  let lastX = 0;
  let lastY = 0;
  let pendingYaw = 0;
  let pendingPitch = 0;
  let pendingPanX = 0;
  let pendingPanY = 0;
  let pendingZoom = 0;
  let rafId = 0;

  const flush = () => {
    rafId = 0;
    if (pendingYaw !== 0 || pendingPitch !== 0) {
      sendCamera({ kind: 'orbit', d_yaw: pendingYaw, d_pitch: pendingPitch });
      pendingYaw = 0;
      pendingPitch = 0;
    }
    if (pendingPanX !== 0 || pendingPanY !== 0) {
      sendCamera({ kind: 'pan', dx: pendingPanX, dy: pendingPanY });
      pendingPanX = 0;
      pendingPanY = 0;
    }
    if (pendingZoom !== 0) {
      sendCamera({ kind: 'zoom', delta: pendingZoom });
      pendingZoom = 0;
    }
  };

  const schedule = () => {
    if (!rafId) {
      rafId = window.requestAnimationFrame(flush);
    }
  };

  const resetDrag = (pointerId?: number) => {
    const idToRelease = pointerId ?? activePointerId;
    activePointerId = null;
    if (idToRelease !== null) {
      try {
        if (canvas.hasPointerCapture(idToRelease)) {
          canvas.releasePointerCapture(idToRelease);
        }
      } catch {
        // Ignore if not captured.
      }
    }
  };

  const onContextMenu = (e: Event) => e.preventDefault();

  const onPointerDown = (e: PointerEvent) => {
    if (activePointerId !== null) {
      // Ignore secondary pointers while dragging to avoid multi-touch jumps.
      return;
    }
    activePointerId = e.pointerId;
    button = e.button;
    lastX = e.clientX;
    lastY = e.clientY;
    try {
      canvas.setPointerCapture(e.pointerId);
    } catch {
      // Ignore environments/synthetic events that reject pointer capture.
    }
  };

  const onPointerMove = (e: PointerEvent) => {
    if (activePointerId === null || e.pointerId !== activePointerId) {
      return;
    }
    const dx = e.clientX - lastX;
    const dy = e.clientY - lastY;
    lastX = e.clientX;
    lastY = e.clientY;
    if (button === 2 || button === 1 || e.shiftKey) {
      pendingPanX += dx;
      pendingPanY += dy;
    } else {
      pendingYaw -= dx * 0.008;
      pendingPitch += dy * 0.008;
    }
    schedule();
  };

  const onPointerEnd = (e: PointerEvent) => {
    if (e.pointerId === activePointerId) {
      resetDrag(e.pointerId);
    }
  };

  const onWheel = (e: WheelEvent) => {
    e.preventDefault();
    let delta = e.deltaY;
    if (e.deltaMode === WheelEvent.DOM_DELTA_LINE) {
      delta *= 16;
    } else if (e.deltaMode === WheelEvent.DOM_DELTA_PAGE) {
      delta *= canvas.clientHeight || 600;
    }
    if (Number.isFinite(delta) && delta !== 0) {
      pendingZoom += delta;
      schedule();
    }
  };

  const onBlur = () => resetDrag();
  const onVisibilityChange = () => {
    if (document.hidden) {
      resetDrag();
    }
  };

  const onKeyDown = (e: KeyboardEvent) => {
    const target = e.target as HTMLElement | null;
    if (
      target &&
      (target.tagName === 'INPUT' ||
        target.tagName === 'TEXTAREA' ||
        target.tagName === 'SELECT' ||
        target.isContentEditable)
    ) {
      return;
    }
    if (e.ctrlKey || e.metaKey || e.altKey) {
      return;
    }
    switch (e.key.toLowerCase()) {
      case 'f':
        e.preventDefault();
        sendCamera({ kind: 'fit' });
        break;
      case '1':
        e.preventDefault();
        sendCamera({ kind: 'preset', view: 'iso' });
        break;
      case '2':
        e.preventDefault();
        sendCamera({ kind: 'preset', view: 'front' });
        break;
      case '3':
        e.preventDefault();
        sendCamera({ kind: 'preset', view: 'right' });
        break;
      case '4':
        e.preventDefault();
        sendCamera({ kind: 'preset', view: 'top' });
        break;
    }
  };

  canvas.addEventListener('contextmenu', onContextMenu);
  canvas.addEventListener('pointerdown', onPointerDown);
  canvas.addEventListener('pointermove', onPointerMove);
  canvas.addEventListener('pointerup', onPointerEnd);
  canvas.addEventListener('pointercancel', onPointerEnd);
  canvas.addEventListener('lostpointercapture', onPointerEnd);
  canvas.addEventListener('wheel', onWheel, { passive: false });
  canvas.addEventListener('keydown', onKeyDown);
  window.addEventListener('blur', onBlur);
  document.addEventListener('visibilitychange', onVisibilityChange);

  return () => {
    if (rafId) {
      window.cancelAnimationFrame(rafId);
      rafId = 0;
    }
    resetDrag();
    canvas.removeEventListener('contextmenu', onContextMenu);
    canvas.removeEventListener('pointerdown', onPointerDown);
    canvas.removeEventListener('pointermove', onPointerMove);
    canvas.removeEventListener('pointerup', onPointerEnd);
    canvas.removeEventListener('pointercancel', onPointerEnd);
    canvas.removeEventListener('lostpointercapture', onPointerEnd);
    canvas.removeEventListener('wheel', onWheel);
    canvas.removeEventListener('keydown', onKeyDown);
    window.removeEventListener('blur', onBlur);
    document.removeEventListener('visibilitychange', onVisibilityChange);
  };
}

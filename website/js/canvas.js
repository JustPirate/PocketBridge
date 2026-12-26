// Pure vanilla JS ProtocolCanvas 2D renderer & interactive controller
import { TRANSPORT_MODES } from './data.js';
import { prefersReducedMotion } from './dom.js';

const STAGE_NODE_LABELS = [
  'u32 BE <= 4 MB',
  'HMAC-SHA256 v2',
  'StreamMux',
  'RPC_CONTROL / TUNNEL',
];

function normalizeModeId(mode) {
  if (mode === 'usb' || mode === 'aoa') return 'aoa';
  if (mode === 'mdns' || mode === 'lan') return 'lan';
  if (mode === 'rpc') return 'rpc';
  return 'aoa';
}

function getModeSpec(modeId) {
  const normalized = normalizeModeId(modeId);
  return TRANSPORT_MODES.find((m) => m.id === normalized) || TRANSPORT_MODES[0];
}

function createPacketsForMode(modeSpec) {
  if (modeSpec.id === 'rpc') {
    return [
      {
        id: 0,
        label: 'u32 BE + JSON',
        sublabel: '<= 4 MB Envelope',
        phase: 0.06,
        speed: 0.0024,
        lane: -1,
        color: '#4DA3FF',
      },
      {
        id: 1,
        label: 'HMAC v2 Proof',
        sublabel: 'protocol_version = 2',
        phase: 0.31,
        speed: 0.0024,
        lane: 0,
        color: '#34D399',
      },
      {
        id: 2,
        label: 'RPC_CONTROL',
        sublabel: 'StreamMux init',
        phase: 0.56,
        speed: 0.0024,
        lane: 1,
        color: '#FBBF24',
      },
      {
        id: 3,
        label: 'RPC_TUNNEL_*',
        sublabel: 'SET_TENSOR / COMPUTE',
        phase: 0.81,
        speed: 0.0024,
        lane: 0,
        color: '#FBBF24',
      },
    ];
  }

  return [
    {
      id: 0,
      label: '4B u32 BE Len',
      sublabel: '<= 4 MB Frame',
      phase: 0.08,
      speed: 0.0022,
      lane: -1,
      color: modeSpec.accentHex,
    },
    {
      id: 1,
      label: 'HMAC-SHA256',
      sublabel: 'protocol_version = 2',
      phase: 0.35,
      speed: 0.0022,
      lane: 0,
      color: '#34D399',
    },
    {
      id: 2,
      label: 'StreamMux',
      sublabel: modeSpec.id === 'aoa' ? 'USB Bulk EP' : 'TCP :9876',
      phase: 0.62,
      speed: 0.0022,
      lane: 1,
      color: modeSpec.accentHex,
    },
    {
      id: 3,
      label: 'RPC_CONTROL',
      sublabel: 'SHA-256 Manifest',
      phase: 0.88,
      speed: 0.0022,
      lane: 0,
      color: '#A78BFA',
    },
  ];
}

function drawRoundedRect(ctx, x, y, w, h, r, fill, stroke, lineWidth = 1) {
  const radius = Math.min(r, w / 2, h / 2);
  ctx.beginPath();
  ctx.moveTo(x + radius, y);
  ctx.arcTo(x + w, y, x + w, y + h, radius);
  ctx.arcTo(x + w, y + h, x, y + h, radius);
  ctx.arcTo(x, y + h, x, y, radius);
  ctx.arcTo(x, y, x + w, y, radius);
  ctx.closePath();
  ctx.fillStyle = fill;
  ctx.fill();
  ctx.lineWidth = lineWidth;
  ctx.strokeStyle = stroke;
  ctx.stroke();
}

export function mountProtocolCanvas(canvasEl, options = {}) {
  if (!canvasEl) {
    return {
      updateState() {},
      destroy() {},
    };
  }

  const ctx = canvasEl.getContext('2d');
  if (!ctx) {
    return {
      updateState() {},
      destroy() {},
    };
  }

  const wrap = options.wrapEl || canvasEl.parentElement || canvasEl;
  const observeTarget = options.observeEl || canvasEl.closest('section') || canvasEl;

  let activeMode = getModeSpec(options.mode || 'aoa');
  let activeStageIdx = Number.isInteger(options.activeStageIdx) ? options.activeStageIdx : 0;
  let hoveredStageIdx = null;
  let packets = createPacketsForMode(activeMode);
  let reducedMotion = prefersReducedMotion();
  let isVisible = true;
  let animFrameId = null;
  let destroyed = false;

  let width = 640;
  let height = 320;
  let dpr = Math.min(window.devicePixelRatio || 1, 2);

  const busMetrics = {
    busStartX: 160,
    busLen: 320,
    centerY: 140,
    compact: false,
  };

  const pointer = {
    x: 0,
    y: 0,
    active: false,
  };

  const resize = () => {
    const rect = wrap.getBoundingClientRect();
    width = Math.max(160, Math.floor(rect.width || canvasEl.clientWidth || 320));
    const ultraCompact = width < 360;
    height = ultraCompact ? 240 : width < 480 ? 260 : 320;
    dpr = Math.min(window.devicePixelRatio || 1, 2);

    canvasEl.width = Math.floor(width * dpr);
    canvasEl.height = Math.floor(height * dpr);
    canvasEl.style.width = `${width}px`;
    canvasEl.style.height = `${height}px`;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  };

  const renderFrame = (timestamp, advancePackets) => {
    if (destroyed) return;
    ctx.clearRect(0, 0, width, height);

    // Subtle architectural grid
    ctx.strokeStyle = 'rgba(255, 255, 255, 0.04)';
    ctx.lineWidth = 1;
    const gridStep = width < 480 ? 28 : 36;
    for (let gx = gridStep; gx < width; gx += gridStep) {
      ctx.beginPath();
      ctx.moveTo(gx, 0);
      ctx.lineTo(gx, height);
      ctx.stroke();
    }
    for (let gy = gridStep; gy < height; gy += gridStep) {
      ctx.beginPath();
      ctx.moveTo(0, gy);
      ctx.lineTo(width, gy);
      ctx.stroke();
    }

    const ultraCompact = width < 360;
    const compact = width < 520;
    const padX = ultraCompact ? 8 : compact ? 14 : 26;
    const nodeW = ultraCompact ? Math.max(76, Math.floor(width * 0.29)) : compact ? 90 : 124;
    const nodeH = ultraCompact ? 78 : compact ? 88 : 104;
    const centerY = Math.round(height * 0.44);
    const leftX = padX;
    const rightX = width - padX - nodeW;
    const gapX = ultraCompact ? 6 : 10;
    const busStartX = leftX + nodeW + gapX;
    const busEndX = rightX - gapX;
    const busLen = Math.max(24, busEndX - busStartX);

    busMetrics.busStartX = busStartX;
    busMetrics.busLen = busLen;
    busMetrics.centerY = centerY;
    busMetrics.compact = compact;

    // Three parallel StreamMux lanes
    const laneOffsets = ultraCompact ? [-16, 0, 16] : compact ? [-22, 0, 22] : [-28, 0, 28];
    for (let idx = 0; idx < laneOffsets.length; idx++) {
      const ly = centerY + laneOffsets[idx];
      ctx.beginPath();
      ctx.moveTo(busStartX, ly);
      ctx.lineTo(busEndX, ly);
      ctx.strokeStyle =
        idx === 1 ? `${activeMode.accentHex}66` : 'rgba(255, 255, 255, 0.14)';
      ctx.lineWidth = idx === 1 ? 2 : 1.25;
      if (idx !== 1) {
        ctx.setLineDash([5, 5]);
      }
      ctx.stroke();
      ctx.setLineDash([]);
    }

    // Stage checkpoints along central bus
    const stageCount = 4;
    const highlightedStage = hoveredStageIdx !== null ? hoveredStageIdx : activeStageIdx;
    const checkpointY = centerY + (ultraCompact ? 46 : compact ? 58 : 70);

    for (let i = 0; i < stageCount; i++) {
      const ratio = (i + 0.5) / stageCount;
      const sx = busStartX + busLen * ratio;
      const isCurrent = i === highlightedStage;

      ctx.beginPath();
      ctx.moveTo(sx, centerY + (ultraCompact ? 18 : compact ? 24 : 30));
      ctx.lineTo(sx, checkpointY - 10);
      ctx.strokeStyle = isCurrent
        ? activeMode.accentHex
        : 'rgba(255, 255, 255, 0.16)';
      ctx.lineWidth = isCurrent ? 1.5 : 1;
      ctx.stroke();

      ctx.beginPath();
      ctx.arc(sx, centerY, isCurrent ? 6 : 4, 0, Math.PI * 2);
      ctx.fillStyle = isCurrent ? activeMode.accentHex : '#1E2534';
      ctx.fill();
      ctx.lineWidth = 1.5;
      ctx.strokeStyle = isCurrent ? '#FFFFFF' : 'rgba(255, 255, 255, 0.35)';
      ctx.stroke();

      if (!compact || isCurrent) {
        const label = STAGE_NODE_LABELS[i] || '';
        ctx.font = `600 ${ultraCompact ? 9 : compact ? 10 : 11}px "JetBrains Mono", monospace`;
        ctx.textAlign = 'center';
        ctx.fillStyle = isCurrent ? '#F5F5F7' : '#8B93A7';
        const minLabelX = padX + (ultraCompact ? 46 : 50);
        const maxLabelX = width - padX - (ultraCompact ? 46 : 50);
        const clampedX = Math.max(minLabelX, Math.min(maxLabelX, sx));
        ctx.fillText(label, clampedX, checkpointY + 6);
      }
    }

    // Framed packets
    const pillW = ultraCompact ? 62 : compact ? 86 : 114;
    const pillH = ultraCompact ? 18 : compact ? 22 : 26;
    const laneStep = ultraCompact ? 16 : compact ? 22 : 28;

    for (let idx = 0; idx < packets.length; idx++) {
      const pkt = packets[idx];
      if (advancePackets) {
        pkt.phase = (pkt.phase + pkt.speed) % 1;
      }
      const rawPx = busStartX + busLen * pkt.phase;
      const px = Math.max(
        padX + pillW / 2,
        Math.min(width - padX - pillW / 2, rawPx),
      );
      const py = centerY + pkt.lane * laneStep;

      const hoveredNearPkt =
        pointer.active && Math.hypot(pointer.x - px, pointer.y - py) < 54;
      const pulse = advancePackets ? 0.5 + 0.5 * Math.sin(timestamp * 0.004 + idx) : 0.7;

      drawRoundedRect(
        ctx,
        px - pillW / 2,
        py - pillH / 2,
        pillW,
        pillH,
        pillH / 2,
        hoveredNearPkt ? 'rgba(24, 32, 48, 0.98)' : 'rgba(14, 18, 28, 0.94)',
        hoveredNearPkt ? '#FFFFFF' : pkt.color,
        hoveredNearPkt ? 1.8 : 1.2,
      );

      ctx.beginPath();
      ctx.arc(
        px - pillW / 2 + (ultraCompact ? 7 : 10),
        py,
        ultraCompact ? 2.5 : 3,
        0,
        Math.PI * 2,
      );
      ctx.fillStyle = pkt.color;
      ctx.globalAlpha = 0.55 + 0.45 * pulse;
      ctx.fill();
      ctx.globalAlpha = 1;

      ctx.save();
      ctx.beginPath();
      ctx.rect(px - pillW / 2 + 2, py - pillH / 2, pillW - 4, pillH);
      ctx.clip();
      ctx.font = `600 ${ultraCompact ? 8 : compact ? 9.5 : 10.5}px "JetBrains Mono", monospace`;
      ctx.textAlign = 'left';
      ctx.fillStyle = '#F5F5F7';
      const shortLabel = ultraCompact ? pkt.label.slice(0, 8) : pkt.label;
      ctx.fillText(shortLabel, px - pillW / 2 + (ultraCompact ? 12 : 17), py + 3);
      ctx.restore();
    }

    const nodePad = ultraCompact ? 7 : 12;
    const nodeTop = centerY - nodeH / 2;
    const titleFont = `700 ${ultraCompact ? 9.5 : compact ? 11 : 12.5}px "Figtree", sans-serif`;
    const metaFont = `500 ${ultraCompact ? 8 : compact ? 9.5 : 10.5}px "JetBrains Mono", monospace`;
    const lineStart = ultraCompact ? 20 : 22;
    const lineGap = ultraCompact ? 15 : 17;

    // Left Node: Linux Host (with ctx.clip containment)
    drawRoundedRect(
      ctx,
      leftX,
      nodeTop,
      nodeW,
      nodeH,
      ultraCompact ? 11 : 14,
      '#141A26',
      'rgba(77, 163, 255, 0.45)',
      1.5,
    );
    ctx.save();
    ctx.beginPath();
    ctx.rect(leftX + 2, nodeTop + 2, nodeW - 4, nodeH - 4);
    ctx.clip();
    ctx.font = titleFont;
    ctx.textAlign = 'left';
    ctx.fillStyle = '#F5F5F7';
    ctx.fillText('Linux Host', leftX + nodePad, nodeTop + lineStart);
    ctx.font = metaFont;
    ctx.fillStyle = '#4DA3FF';
    ctx.fillText('pocketbridge', leftX + nodePad, nodeTop + lineStart + lineGap);
    ctx.fillStyle = '#9CA3AF';
    ctx.fillText(
      activeMode.id === 'rpc'
        ? ultraCompact
          ? 'llama-cli'
          : 'llama-cli --rpc'
        : ultraCompact
          ? 'Transport'
          : 'UnifiedTransport',
      leftX + nodePad,
      nodeTop + lineStart + lineGap * 2,
    );
    ctx.fillStyle = '#34D399';
    ctx.fillText(
      activeMode.id === 'lan' ? 'TCP :9876' : 'StreamMux',
      leftX + nodePad,
      nodeTop + lineStart + lineGap * 3,
    );
    ctx.restore();

    // Right Node: Android Worker (with ctx.clip containment)
    drawRoundedRect(
      ctx,
      rightX,
      nodeTop,
      nodeW,
      nodeH,
      ultraCompact ? 11 : 14,
      '#141A26',
      `${activeMode.accentHex}88`,
      1.5,
    );
    ctx.save();
    ctx.beginPath();
    ctx.rect(rightX + 2, nodeTop + 2, nodeW - 4, nodeH - 4);
    ctx.clip();
    ctx.font = titleFont;
    ctx.textAlign = 'left';
    ctx.fillStyle = '#F5F5F7';
    ctx.fillText(
      ultraCompact ? 'Android' : 'Android Worker',
      rightX + nodePad,
      nodeTop + lineStart,
    );
    ctx.font = metaFont;
    ctx.fillStyle = activeMode.accentHex;
    ctx.fillText(
      ultraCompact ? 'WorkerSvc' : 'WorkerService',
      rightX + nodePad,
      nodeTop + lineStart + lineGap,
    );
    ctx.fillStyle = '#9CA3AF';
    ctx.fillText(
      activeMode.id === 'rpc'
        ? ultraCompact
          ? 'ggml_rpc'
          : 'libggml_rpc_server'
        : ultraCompact
          ? 'exported=0'
          : 'exported=false',
      rightX + nodePad,
      nodeTop + lineStart + lineGap * 2,
    );
    ctx.fillStyle = '#34D399';
    ctx.fillText(
      ultraCompact ? 'KeyStore' : 'AndroidKeyStore',
      rightX + nodePad,
      nodeTop + lineStart + lineGap * 3,
    );
    ctx.restore();

    // Top protocol summary bar inside canvas
    ctx.font = `500 ${ultraCompact ? 8.5 : compact ? 10 : 11}px "JetBrains Mono", monospace`;
    ctx.textAlign = 'left';
    ctx.fillStyle = '#8B93A7';
    ctx.fillText(
      ultraCompact ? activeMode.label : activeMode.packetLabel,
      padX,
      20,
    );

    ctx.textAlign = 'right';
    ctx.fillStyle = activeMode.accentHex;
    ctx.fillText(
      reducedMotion
        ? ultraCompact
          ? 'STATIC'
          : 'STATIC PIPELINE (REDUCED MOTION)'
        : ultraCompact
          ? '4 MB MAX'
          : 'LIVE WIRE STREAM · 4 MB MAX',
      width - padX,
      20,
    );
  };

  const stopLoop = () => {
    if (animFrameId !== null) {
      window.cancelAnimationFrame(animFrameId);
      animFrameId = null;
    }
  };

  const step = (ts) => {
    animFrameId = null;
    if (destroyed || reducedMotion || document.hidden || !isVisible) {
      return;
    }
    renderFrame(ts, true);
    animFrameId = window.requestAnimationFrame(step);
  };

  const startLoop = () => {
    if (destroyed || animFrameId !== null) return;
    if (reducedMotion || document.hidden || !isVisible) return;
    animFrameId = window.requestAnimationFrame(step);
  };

  const redrawStatic = () => {
    if (animFrameId === null) {
      renderFrame(performance.now(), false);
    }
  };

  const hitTestStage = (x, y) => {
    const { busStartX, busLen, centerY, compact } = busMetrics;
    const stageCount = 4;
    const hitRadius = compact ? 38 : 48;
    let nearest = null;
    let nearestDist = Infinity;

    for (let i = 0; i < stageCount; i++) {
      const sx = busStartX + busLen * ((i + 0.5) / stageCount);
      const dist = Math.hypot(x - sx, y - centerY);
      if (dist < hitRadius && dist < nearestDist) {
        nearestDist = dist;
        nearest = i;
      }
    }
    return nearest;
  };

  const onPointerMove = (e) => {
    const rect = canvasEl.getBoundingClientRect();
    const x = e.clientX - rect.left;
    const y = e.clientY - rect.top;
    pointer.x = x;
    pointer.y = y;
    pointer.active = true;

    const nearestHover = hitTestStage(x, y);
    if (hoveredStageIdx !== nearestHover) {
      hoveredStageIdx = nearestHover;
      if (typeof options.onHoverStage === 'function') {
        options.onHoverStage(hoveredStageIdx);
      }
      redrawStatic();
    }
  };

  const onPointerLeave = () => {
    pointer.active = false;
    if (hoveredStageIdx !== null) {
      hoveredStageIdx = null;
      if (typeof options.onHoverStage === 'function') {
        options.onHoverStage(null);
      }
      redrawStatic();
    }
  };

  const onClick = (e) => {
    const rect = canvasEl.getBoundingClientRect();
    const x = e.clientX - rect.left;
    const y = e.clientY - rect.top;
    const hit = hitTestStage(x, y);
    const chosen = hit !== null ? hit : hoveredStageIdx;
    if (chosen !== null && chosen !== undefined) {
      activeStageIdx = chosen;
      if (typeof options.onSelectStage === 'function') {
        options.onSelectStage(chosen);
      }
      redrawStatic();
    }
  };

  canvasEl.addEventListener('pointermove', onPointerMove);
  canvasEl.addEventListener('pointerleave', onPointerLeave);
  canvasEl.addEventListener('click', onClick);

  let resizeObserver = null;
  if (typeof ResizeObserver !== 'undefined') {
    resizeObserver = new ResizeObserver(() => {
      resize();
      renderFrame(performance.now(), false);
    });
    resizeObserver.observe(wrap);
  }

  let intersectionObserver = null;
  if (typeof IntersectionObserver !== 'undefined') {
    intersectionObserver = new IntersectionObserver(
      (entries) => {
        const entry = entries[0];
        isVisible = Boolean(entry && entry.isIntersecting);
        if (isVisible && !document.hidden && !reducedMotion) {
          startLoop();
        } else {
          stopLoop();
        }
      },
      { threshold: 0.08 },
    );
    intersectionObserver.observe(observeTarget);
  }

  const onVisibilityChange = () => {
    if (document.hidden) {
      stopLoop();
    } else {
      renderFrame(performance.now(), false);
      if (!reducedMotion && isVisible) {
        startLoop();
      }
    }
  };
  document.addEventListener('visibilitychange', onVisibilityChange);

  const mq = window.matchMedia ? window.matchMedia('(prefers-reduced-motion: reduce)') : null;
  const onMotionChange = () => {
    reducedMotion = Boolean(mq && mq.matches);
    if (reducedMotion) {
      stopLoop();
      renderFrame(performance.now(), false);
    } else {
      renderFrame(performance.now(), false);
      if (isVisible && !document.hidden) {
        startLoop();
      }
    }
  };
  mq?.addEventListener?.('change', onMotionChange);

  resize();
  renderFrame(0, false);
  if (!reducedMotion && !document.hidden && isVisible) {
    startLoop();
  }

  return {
    updateState(next = {}) {
      if (destroyed) return;
      let modeChanged = false;
      if (next.mode !== undefined) {
        const nextMode = getModeSpec(next.mode);
        if (nextMode.id !== activeMode.id) {
          activeMode = nextMode;
          packets = createPacketsForMode(activeMode);
          hoveredStageIdx = null;
          modeChanged = true;
        }
      }
      if (typeof next.activeStageIdx === 'number') {
        activeStageIdx = Math.max(0, Math.min(3, next.activeStageIdx));
      } else if (modeChanged) {
        activeStageIdx = 0;
      }

      renderFrame(performance.now(), false);
      if (!reducedMotion && !document.hidden && isVisible) {
        startLoop();
      }
    },
    destroy() {
      if (destroyed) return;
      destroyed = true;
      stopLoop();
      resizeObserver?.disconnect();
      intersectionObserver?.disconnect();
      document.removeEventListener('visibilitychange', onVisibilityChange);
      mq?.removeEventListener?.('change', onMotionChange);
      canvasEl.removeEventListener('pointermove', onPointerMove);
      canvasEl.removeEventListener('pointerleave', onPointerLeave);
      canvasEl.removeEventListener('click', onClick);
    },
  };
}

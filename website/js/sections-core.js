// Core sections: CapabilityShelves, CapabilityDrawer, ProtocolCanvas
import { mountProtocolCanvas } from './canvas.js';
import {
  CAPABILITIES,
  SAFETY_CARDS,
  SECTION_IDS,
  TRANSPORT_MODES,
} from './data.js';
import {
  copyTextToClipboard,
  createEl,
  htmlToFragment,
  prefersReducedMotion,
} from './dom.js';
import { icon } from './icons.js';

function svgIconEl(name, options) {
  const frag = htmlToFragment(icon(name, options));
  return frag.firstElementChild;
}

function getCapabilityIconName(id) {
  switch (id) {
    case 'cap-usb-aoa':
      return 'usb';
    case 'cap-mdns-lan':
      return 'wifi';
    case 'cap-hmac-auth':
      return 'lock';
    case 'cap-ggml-rpc':
      return 'cpu';
    case 'cap-ollama-gateway':
      return 'server';
    case 'cap-render-sock':
      return 'layers';
    case 'safe-cost-model':
      return 'gauge';
    case 'safe-thermal-battery':
      return 'thermometer';
    case 'safe-no-shell':
      return 'shieldCheck';
    case 'safe-fleet':
      return 'network';
    default:
      return 'shieldAlert';
  }
}

export function mountCapabilityShelves({ audience = 'all', onInspectCapability } = {}) {
  const sectionEl = document.getElementById(SECTION_IDS.capabilities);
  if (!sectionEl) {
    return { setAudience() {}, destroy() {} };
  }

  let currentAudience = audience;
  const noteRefs = [];

  function buildShelfGroup({
    title,
    subtitleAccent,
    items,
    leftAriaLabel,
    rightAriaLabel,
    cardWidthPx,
  }) {
    const trackEl = createEl(
      'div',
      { className: 'pb-shelf-track' },
      items.map((item) => {
        const contextLabel =
          currentAudience === 'developer' ? 'Developer note' : 'End-user workflow';
        const contextText =
          currentAudience === 'developer' ? item.developerNote : item.endUserNote;
        const isSafety = item.id.startsWith('safe-');

        const noteLabelEl = createEl('span', {
          className: 'pb-cap-note-label',
          textContent: contextLabel,
        });
        const noteTextEl = createEl('span', {
          className: 'pb-cap-note-text',
          textContent: contextText,
        });
        noteRefs.push({ item, noteLabelEl, noteTextEl });

        return createEl(
          'button',
          {
            type: 'button',
            className: 'card pb-shelf-item pb-cap-card-btn',
            style: { '--pb-cap-w': `${cardWidthPx}px` },
            onClick: () => {
              if (typeof onInspectCapability === 'function') {
                onInspectCapability(item);
              }
            },
          },
          [
            createEl('span', { className: 'card-surface pb-card pb-cap-surface' }, [
              createEl('span', { className: 'pb-cap-top' }, [
                createEl('span', { className: 'pb-cap-meta' }, [
                  createEl('span', { className: 'pb-cap-icon' }, [
                    svgIconEl(getCapabilityIconName(item.id), {
                      size: 20,
                      strokeWidth: 1.85,
                    }),
                  ]),
                  createEl('span', {
                    className: 'pb-cap-category',
                    textContent: item.category,
                  }),
                ]),
                createEl('span', {
                  className: `pb-badge ${isSafety ? 'pb-badge-emerald' : 'pb-badge-accent'}`,
                  textContent: item.badge,
                }),
              ]),
              createEl('span', { className: 'pb-cap-body' }, [
                createEl('span', {
                  className: 'pb-cap-title',
                  textContent: item.title,
                }),
                createEl('span', {
                  className: 'pb-cap-subtitle',
                  textContent: item.subtitle,
                }),
                createEl('span', { className: 'pb-cap-note-wrap' }, [
                  noteLabelEl,
                  noteTextEl,
                ]),
              ]),
              createEl('span', { className: 'pb-cap-footer' }, [
                createEl('span', {
                  className: 'pb-cap-spec-pill',
                  textContent: item.specs[0]?.value ?? item.category,
                }),
                createEl('span', { className: 'pb-cap-inspect' }, [
                  createEl('span', { textContent: 'Inspect' }),
                  svgIconEl('arrowUpRight', { size: 15, strokeWidth: 2 }),
                ]),
              ]),
            ]),
          ],
        );
      }),
    );

    const scrollTrack = (direction) => {
      const gap = parseFloat(window.getComputedStyle(trackEl).columnGap || window.getComputedStyle(trackEl).gap || '20') || 20;
      const firstCard = trackEl.querySelector('.pb-shelf-item');
      const cardStep = firstCard
        ? Math.round(firstCard.getBoundingClientRect().width + gap)
        : Math.max(280, Math.round(cardWidthPx * 0.95));
      trackEl.scrollBy({
        left: direction * cardStep,
        behavior: prefersReducedMotion() ? 'auto' : 'smooth',
      });
    };

    const shelfContainer = createEl('div', { className: 'pb-container' }, [
      createEl('div', { className: 'pb-shelf-header' }, [
        createEl('h3', { className: 'pb-shelf-heading' }, [
          `${title} `,
          createEl('span', {
            className: 'pb-section-title-accent',
            textContent: subtitleAccent,
          }),
        ]),
        createEl('div', { className: 'pb-shelf-nav' }, [
          createEl(
            'button',
            {
              type: 'button',
              className: 'pb-shelf-arrow',
              'aria-label': leftAriaLabel,
              onClick: () => scrollTrack(-1),
            },
            [svgIconEl('chevronLeft', { size: 18, strokeWidth: 2 })],
          ),
          createEl(
            'button',
            {
              type: 'button',
              className: 'pb-shelf-arrow',
              'aria-label': rightAriaLabel,
              onClick: () => scrollTrack(1),
            },
            [svgIconEl('chevronRight', { size: 18, strokeWidth: 2 })],
          ),
        ]),
      ]),
      trackEl,
    ]);

    return createEl('div', { className: 'pb-shelf-block' }, [
      shelfContainer,
    ]);
  }

  const engineShelf = buildShelfGroup({
    title: 'The engine room.',
    subtitleAccent: 'Direct wire, crypto auth, and inference.',
    items: CAPABILITIES,
    leftAriaLabel: 'Scroll core capabilities left',
    rightAriaLabel: 'Scroll core capabilities right',
    cardWidthPx: 392,
  });

  const safetyShelf = buildShelfGroup({
    title: 'Built for safety first.',
    subtitleAccent: 'Bounded thermals, costs, and isolation.',
    items: SAFETY_CARDS,
    leftAriaLabel: 'Scroll safety capabilities left',
    rightAriaLabel: 'Scroll safety capabilities right',
    cardWidthPx: 410,
  });

  sectionEl.replaceChildren(engineShelf, safetyShelf);

  return {
    setAudience(nextAudience) {
      currentAudience = nextAudience || 'all';
      const contextLabel =
        currentAudience === 'developer' ? 'Developer note' : 'End-user workflow';
      for (const entry of noteRefs) {
        entry.noteLabelEl.textContent = contextLabel;
        entry.noteTextEl.textContent =
          currentAudience === 'developer'
            ? entry.item.developerNote
            : entry.item.endUserNote;
      }
    },
    destroy() {},
  };
}

export function mountCapabilityDrawer({ onClose } = {}) {
  const rootEl = document.getElementById('pb-drawer-root');
  if (!rootEl) {
    return { setItem() {}, destroy() {} };
  }

  let currentItem = null;
  let previousFocus = null;
  let prevBodyOverflow = '';
  let focusTimerId = null;
  let copyTimerId = null;
  let isKeyListenerBound = false;

  let backdropEl = null;
  let dialogEl = null;
  let closeBtnEl = null;

  function getFocusableElements() {
    if (!dialogEl) return [];
    const selector =
      'button:not([disabled]), [href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';
    return Array.from(dialogEl.querySelectorAll(selector)).filter(
      (el) => el.getClientRects().length > 0,
    );
  }

  function handleKeyDown(event) {
    if (!currentItem || !dialogEl) return;

    if (event.key === 'Escape') {
      event.preventDefault();
      requestClose();
      return;
    }

    if (event.key === 'Tab') {
      const focusables = getFocusableElements();
      if (focusables.length === 0) {
        event.preventDefault();
        dialogEl.focus();
        return;
      }
      const first = focusables[0];
      const last = focusables[focusables.length - 1];
      const active = document.activeElement;
      const inside = active ? dialogEl.contains(active) : false;

      if (event.shiftKey) {
        if (!inside || active === first || active === dialogEl) {
          event.preventDefault();
          last.focus();
        }
      } else if (!inside || active === last) {
        event.preventDefault();
        first.focus();
      }
    }
  }

  function requestClose() {
    if (typeof onClose === 'function') {
      onClose();
    } else {
      setItem(null);
    }
  }

  function cleanupOpenState() {
    if (focusTimerId !== null) {
      window.clearTimeout(focusTimerId);
      focusTimerId = null;
    }
    if (copyTimerId !== null) {
      window.clearTimeout(copyTimerId);
      copyTimerId = null;
    }
    if (isKeyListenerBound) {
      window.removeEventListener('keydown', handleKeyDown);
      isKeyListenerBound = false;
    }
    document.body.style.overflow = prevBodyOverflow;
    rootEl.replaceChildren();
    backdropEl = null;
    dialogEl = null;
    closeBtnEl = null;

    if (previousFocus && typeof previousFocus.focus === 'function') {
      previousFocus.focus();
    }
    previousFocus = null;
  }

  function setItem(item) {
    if (!item) {
      if (!currentItem) return;
      currentItem = null;
      cleanupOpenState();
      return;
    }

    const wasOpen = Boolean(currentItem);
    currentItem = item;

    if (!wasOpen) {
      previousFocus = document.activeElement;
      prevBodyOverflow = document.body.style.overflow;
      document.body.style.overflow = 'hidden';
      if (!isKeyListenerBound) {
        window.addEventListener('keydown', handleKeyDown);
        isKeyListenerBound = true;
      }
    }

    if (copyTimerId !== null) {
      window.clearTimeout(copyTimerId);
      copyTimerId = null;
    }

    closeBtnEl = createEl(
      'button',
      {
        type: 'button',
        className: 'pb-drawer-close',
        'aria-label': 'Close',
        onClick: requestClose,
      },
      [svgIconEl('x', { size: 18, strokeWidth: 2 })],
    );

    const bodyChildren = [
      createEl('div', {}, [
        createEl('p', {
          className: 'pb-drawer-subtitle',
          textContent: item.subtitle,
        }),
        createEl('p', {
          className: 'pb-drawer-summary',
          style: { marginTop: '8px' },
          textContent: item.summary,
        }),
      ]),
      createEl(
        'div',
        {
          className: 'pb-drawer-specs',
          'aria-label': 'Technical specifications',
        },
        (item.specs || []).map((spec) =>
          createEl('div', { className: 'pb-drawer-spec-box' }, [
            createEl('span', {
              className: 'pb-drawer-spec-label',
              textContent: spec.label,
            }),
            createEl('span', {
              className: 'pb-drawer-spec-value',
              textContent: spec.value,
            }),
          ]),
        ),
      ),
      createEl('div', { className: 'pb-drawer-notes' }, [
        createEl('div', { className: 'pb-drawer-note' }, [
          createEl('span', { className: 'pb-drawer-note-title' }, [
            svgIconEl('user', {
              size: 15,
              strokeWidth: 2,
              style: 'color: var(--pb-emerald)',
            }),
            createEl('span', { textContent: 'End-User Workflow' }),
          ]),
          createEl('p', {
            className: 'pb-drawer-note-body',
            textContent: item.endUserNote,
          }),
        ]),
        createEl('div', { className: 'pb-drawer-note' }, [
          createEl('span', { className: 'pb-drawer-note-title' }, [
            svgIconEl('code2', {
              size: 15,
              strokeWidth: 2,
              style: 'color: var(--pb-accent)',
            }),
            createEl('span', { textContent: 'Developer & Architecture' }),
          ]),
          createEl('p', {
            className: 'pb-drawer-note-body',
            textContent: item.developerNote,
          }),
        ]),
      ]),
    ];

    if (item.command) {
      const liveRegionEl = createEl('span', {
        className: 'pb-sr-only',
        'aria-live': 'polite',
        textContent: '',
      });
      const copyBtn = createEl(
        'button',
        {
          type: 'button',
          className: 'pb-drawer-copy-btn',
        },
        [
          svgIconEl('copy', { size: 13, strokeWidth: 2 }),
          createEl('span', { textContent: 'Copy' }),
        ],
      );

      copyBtn.addEventListener('click', async () => {
        await copyTextToClipboard(item.command);
        copyBtn.replaceChildren(
          svgIconEl('check', { size: 13, strokeWidth: 2.2 }),
          createEl('span', { textContent: 'Copied' }),
        );
        liveRegionEl.textContent = 'Command copied to clipboard';
        if (copyTimerId !== null) {
          window.clearTimeout(copyTimerId);
        }
        copyTimerId = window.setTimeout(() => {
          copyBtn.replaceChildren(
            svgIconEl('copy', { size: 13, strokeWidth: 2 }),
            createEl('span', { textContent: 'Copy' }),
          );
          liveRegionEl.textContent = '';
        }, 1800);
      });

      bodyChildren.push(
        createEl('div', { className: 'pb-drawer-cmd-panel' }, [
          createEl('div', { className: 'pb-drawer-cmd-head' }, [
            createEl('span', { className: 'pb-drawer-cmd-label' }, [
              svgIconEl('terminal', { size: 13, strokeWidth: 2 }),
              createEl('span', { textContent: 'CLI Command' }),
            ]),
            copyBtn,
          ]),
          createEl('pre', { className: 'pb-code-block', style: { margin: '0' } }, [
            createEl('code', { textContent: item.command }),
          ]),
          liveRegionEl,
        ]),
      );
    }

    if (item.sha256) {
      bodyChildren.push(
        createEl('div', { className: 'pb-drawer-sha-box' }, [
          createEl('span', { className: 'pb-drawer-sha-head' }, [
            svgIconEl('shieldCheck', { size: 14, strokeWidth: 2 }),
            createEl('span', { textContent: 'SHA-256 Payload Digest' }),
          ]),
          createEl('code', {
            className: 'pb-drawer-sha-value pb-wrap-anywhere',
            textContent: item.sha256,
          }),
        ]),
      );
    }

    dialogEl = createEl(
      'div',
      {
        className: 'pb-drawer-shell pb-drawer-panel',
        role: 'dialog',
        'aria-modal': 'true',
        'aria-labelledby': 'pb-drawer-title',
        tabindex: '-1',
      },
      [
        createEl('div', { className: 'pb-drawer-head' }, [
          createEl('div', { style: { minWidth: '0' } }, [
            createEl('div', { className: 'pb-drawer-head-meta' }, [
              createEl('span', {
                className: 'pb-badge pb-badge-accent',
                textContent: item.badge,
              }),
              createEl('span', {
                className: 'pb-drawer-category',
                textContent: item.category,
              }),
            ]),
            createEl('h2', {
              id: 'pb-drawer-title',
              className: 'pb-drawer-title',
              textContent: item.title,
            }),
          ]),
          closeBtnEl,
        ]),
        createEl('div', { className: 'pb-drawer-body' }, bodyChildren),
      ],
    );

    backdropEl = createEl(
      'div',
      {
        className: 'pb-drawer-backdrop',
        onClick: (e) => {
          if (e.target === backdropEl) {
            requestClose();
          }
        },
      },
      [dialogEl],
    );

    rootEl.replaceChildren(backdropEl);

    if (focusTimerId !== null) {
      window.clearTimeout(focusTimerId);
    }
    focusTimerId = window.setTimeout(() => {
      if (closeBtnEl) {
        closeBtnEl.focus();
      } else {
        dialogEl?.focus();
      }
    }, 20);
  }

  return {
    setItem,
    destroy() {
      if (currentItem) {
        currentItem = null;
        cleanupOpenState();
      }
    },
  };
}

function getModeIconName(modeId) {
  if (modeId === 'aoa') return 'usb';
  if (modeId === 'lan') return 'wifi';
  return 'cpu';
}

function getStageIconName(idx) {
  if (idx === 0) return 'radio';
  if (idx === 1) return 'keyRound';
  if (idx === 2) return 'layers';
  return 'shieldCheck';
}

export function mountProtocolCanvasSection() {
  const sectionEl = document.getElementById(SECTION_IDS.architecture);
  if (!sectionEl) {
    return { destroy() {} };
  }

  let activeModeId = 'aoa';
  let activeStageIdx = 0;
  let hoveredStageIdx = null;

  const getActiveMode = () =>
    TRANSPORT_MODES.find((m) => m.id === activeModeId) || TRANSPORT_MODES[0];

  const headerEl = createEl('div', { className: 'pb-section-header' }, [
    createEl('div', { style: { minWidth: '0' } }, [
      createEl(
        'h2',
        {
          id: 'protocol-canvas-heading',
          className: 'pb-section-title',
          'data-reveal': 'mask',
        },
        [
          'Authenticated transport & wire framing. ',
          createEl('span', {
            className: 'pb-section-title-accent',
            textContent: 'Zero ADB required.',
          }),
        ],
      ),
    ]),
    createEl(
      'p',
      {
        className: 'pb-section-subtitle',
        'data-reveal': 'item',
      },
      [
        'Inspect how PocketBridge negotiates USB AOA 2.0, mDNS LAN discovery, and in-band GGML RPC tensor multiplexing over length-prefixed 4-byte ',
        createEl('code', { className: 'mono', textContent: 'u32 BE' }),
        ' frames up to 4 MB.',
      ],
    ),
  ]);

  const tabButtons = new Map();
  const tabsEl = createEl(
    'div',
    {
      className: 'pb-proto-tabs',
      role: 'tablist',
      'aria-label': 'Transport protocol modes',
    },
    TRANSPORT_MODES.map((mode) => {
      const selected = mode.id === activeModeId;
      const badgeEl = createEl('span', {
        className: 'mono pb-proto-tab-badge',
        style: {
          background: selected
            ? 'rgba(255,255,255,0.14)'
            : 'rgba(255,255,255,0.06)',
          color: selected ? '#FFFFFF' : 'var(--pb-studio-ink-muted)',
        },
        textContent: mode.badge,
      });
      const btn = createEl(
        'button',
        {
          type: 'button',
          role: 'tab',
          'aria-selected': selected ? 'true' : 'false',
          className: 'pb-proto-tab',
          onClick: () => selectMode(mode.id),
        },
        [
          svgIconEl(getModeIconName(mode.id), { size: 16 }),
          createEl('span', { textContent: mode.label }),
          badgeEl,
        ],
      );
      tabButtons.set(mode.id, { btn, badgeEl });
      return btn;
    }),
  );

  // Canvas panel (created once; canvas NEVER destroyed/recreated)
  const headlineEl = createEl('h3', {
    style: { fontSize: '1.15rem', lineHeight: '1.25' },
  });
  const summaryEl = createEl('p', {
    style: {
      marginTop: '4px',
      fontSize: '0.88rem',
      color: 'var(--pb-studio-ink-secondary)',
    },
  });

  const canvasEl = createEl('canvas', {
    style: {
      display: 'block',
      width: '100%',
      maxWidth: '100%',
      cursor: 'crosshair',
    },
  });
  const canvasWrapEl = createEl(
    'div',
    { className: 'pb-proto-canvas-wrap' },
    [canvasEl],
  );

  const wireFormatEl = createEl('div', {
    className: 'pb-code-block pb-wrap-anywhere',
    style: { color: 'var(--pb-studio-ink)', fontSize: '0.8rem' },
  });
  const endpointEl = createEl('div', {
    className: 'pb-code-block pb-wrap-anywhere',
    style: { fontSize: '0.8rem' },
  });
  const inspectingStrongEl = createEl('strong', { style: { color: '#FFFFFF' } });

  const canvasPanelEl = createEl(
    'div',
    { className: 'pb-proto-canvas-panel', 'data-reveal': 'item' },
    [
      createEl('div', { className: 'pb-proto-panel-head' }, [
        createEl('div', { style: { minWidth: '0' } }, [headlineEl, summaryEl]),
        createEl(
          'span',
          {
            className: 'pb-badge mono',
            style: {
              background: 'rgba(52, 211, 153, 0.12)',
              color: 'var(--pb-emerald-on-dark)',
              border: '1px solid rgba(52, 211, 153, 0.28)',
            },
          },
          [
            svgIconEl('smartphone', { size: 13 }),
            'protocol_version = 2',
          ],
        ),
      ]),
      canvasWrapEl,
      createEl('div', { className: 'pb-proto-wire-grid' }, [
        createEl('div', { className: 'pb-proto-meta-cell' }, [
          createEl('div', {
            style: {
              fontSize: '0.72rem',
              fontWeight: '600',
              textTransform: 'uppercase',
              letterSpacing: '0.04em',
              color: 'var(--pb-studio-ink-muted)',
              marginBottom: '6px',
            },
            textContent: 'Wire Framing (No Magic Prefix)',
          }),
          wireFormatEl,
        ]),
        createEl('div', { className: 'pb-proto-meta-cell' }, [
          createEl('div', {
            style: {
              fontSize: '0.72rem',
              fontWeight: '600',
              textTransform: 'uppercase',
              letterSpacing: '0.04em',
              color: 'var(--pb-studio-ink-muted)',
              marginBottom: '6px',
            },
            textContent: 'Transport Endpoint & Active Stage',
          }),
          endpointEl,
          createEl(
            'div',
            {
              style: {
                marginTop: '6px',
                fontSize: '0.78rem',
                color: 'var(--pb-studio-ink-secondary)',
              },
            },
            ['Inspecting: ', inspectingStrongEl],
          ),
        ]),
      ]),
    ],
  );

  // 4 persistent stage buttons (updated in place)
  const stageRefs = [0, 1, 2, 3].map((idx) => {
    const iconSpanEl = createEl('span');
    const titleSpanEl = createEl('span');
    const metricSpanEl = createEl('span', {
      className: 'mono tabular',
      style: {
        fontSize: '0.74rem',
        padding: '2px 8px',
        borderRadius: '9999px',
        background: 'rgba(255, 255, 255, 0.07)',
        color: 'var(--pb-emerald-on-dark)',
      },
    });
    const detailPEl = createEl('p', {
      className: 'pb-wrap-anywhere',
      style: {
        fontSize: '0.84rem',
        lineHeight: '1.48',
        color: 'var(--pb-studio-ink-secondary)',
      },
    });

    const btn = createEl(
      'button',
      {
        type: 'button',
        'aria-pressed': idx === activeStageIdx ? 'true' : 'false',
        className: 'pb-proto-stage-btn',
        onClick: () => selectStage(idx),
      },
      [
        createEl(
          'div',
          {
            style: {
              display: 'flex',
              alignItems: 'center',
              justifyContent: 'space-between',
              gap: '10px',
              flexWrap: 'wrap',
              marginBottom: '6px',
            },
          },
          [
            createEl(
              'span',
              {
                style: {
                  display: 'inline-flex',
                  alignItems: 'center',
                  gap: '8px',
                  fontWeight: '600',
                  fontSize: '0.92rem',
                },
              },
              [iconSpanEl, titleSpanEl],
            ),
            metricSpanEl,
          ],
        ),
        detailPEl,
      ],
    );

    const iconSvg = svgIconEl(getStageIconName(idx), { size: 15 });
    if (iconSvg) iconSpanEl.appendChild(iconSvg);

    return { btn, iconSpanEl, titleSpanEl, metricSpanEl, detailPEl };
  });

  const stagesPanelEl = createEl(
    'div',
    { className: 'pb-proto-stages-panel', 'data-reveal': 'item' },
    [
      createEl(
        'div',
        {
          style: {
            display: 'flex',
            alignItems: 'center',
            justifyContent: 'space-between',
            gap: '12px',
          },
        },
        [
          createEl('h3', { style: { fontSize: '1.05rem' }, textContent: 'Pipeline Stages' }),
          createEl('span', {
            className: 'mono tabular',
            style: { fontSize: '0.76rem', color: 'var(--pb-studio-ink-muted)' },
            textContent: 'MAX_ENVELOPE_SIZE = 4 MB',
          }),
        ],
      ),
      createEl(
        'div',
        {
          style: {
            display: 'flex',
            flexDirection: 'column',
            gap: '10px',
            minWidth: '0',
          },
        },
        stageRefs.map((s) => s.btn),
      ),
      createEl(
        'div',
        {
          className: 'pb-proto-meta-cell',
          style: {
            marginTop: 'auto',
            background: 'rgba(7, 9, 13, 0.8)',
          },
        },
        [
          createEl('div', {
            style: {
              fontSize: '0.75rem',
              fontWeight: '600',
              color: 'var(--pb-studio-ink-muted)',
              marginBottom: '4px',
            },
            textContent: 'Envelope Schema (framing.rs & FrameCodec.kt)',
          }),
          createEl('div', {
            className: 'pb-code-block pb-wrap-anywhere',
            style: { fontSize: '0.76rem', color: 'var(--pb-studio-ink-secondary)' },
            textContent:
              '[u32 BE len] + { protocol_version, message_id, session_id, kind, sent_at_unix_ms, priority?, payload }',
          }),
        ],
      ),
    ],
  );

  const shellEl = createEl('div', { className: 'pb-proto-shell' }, [
    canvasPanelEl,
    stagesPanelEl,
  ]);

  const containerEl = createEl('div', { className: 'pb-container' }, [
    headerEl,
    tabsEl,
    shellEl,
  ]);

  sectionEl.replaceChildren(containerEl);

  function syncUI() {
    const mode = getActiveMode();
    const highlighted = hoveredStageIdx !== null ? hoveredStageIdx : activeStageIdx;
    const activeStage = mode.stages[highlighted] || mode.stages[0];

    for (const [modeId, ref] of tabButtons.entries()) {
      const selected = modeId === mode.id;
      ref.btn.setAttribute('aria-selected', selected ? 'true' : 'false');
      ref.badgeEl.style.background = selected
        ? 'rgba(255,255,255,0.14)'
        : 'rgba(255,255,255,0.06)';
      ref.badgeEl.style.color = selected ? '#FFFFFF' : 'var(--pb-studio-ink-muted)';
    }

    headlineEl.textContent = mode.headline;
    summaryEl.textContent = mode.summary;
    canvasEl.setAttribute(
      'aria-label',
      `Interactive ${mode.label} packet stream diagram showing 4-byte u32 BE length-prefixed framing up to 4 MB, protocol_version = 2 HMAC-SHA256 authentication, StreamMux, and RPC_CONTROL / RPC_TUNNEL_* multiplexing`,
    );
    wireFormatEl.textContent = mode.wireFormat;
    endpointEl.textContent = mode.endpoint;
    endpointEl.style.color = mode.accentHex;
    inspectingStrongEl.textContent = activeStage ? activeStage.label : '';

    stageRefs.forEach((ref, idx) => {
      const stage = mode.stages[idx];
      if (!stage) return;
      const isPressed = idx === activeStageIdx;
      const isSelected = idx === highlighted;
      ref.btn.setAttribute('aria-pressed', isPressed ? 'true' : 'false');
      ref.btn.style.borderColor = isSelected ? mode.accentHex : '';
      ref.btn.style.background = isSelected ? 'rgba(77, 163, 255, 0.12)' : '';
      ref.iconSpanEl.style.color = mode.accentHex;
      ref.titleSpanEl.textContent = `${idx + 1}. ${stage.label}`;
      ref.metricSpanEl.textContent = stage.metric;
      ref.detailPEl.textContent = stage.detail;
    });
  }

  const canvasController = mountProtocolCanvas(canvasEl, {
    wrapEl: canvasWrapEl,
    observeEl: sectionEl,
    mode: activeModeId,
    activeStageIdx,
    onHoverStage(stageIdx) {
      hoveredStageIdx = stageIdx;
      syncUI();
    },
    onSelectStage(stageIdx) {
      activeStageIdx = stageIdx;
      syncUI();
    },
  });

  function selectMode(nextModeId) {
    if (activeModeId === nextModeId) return;
    activeModeId = nextModeId;
    activeStageIdx = 0;
    hoveredStageIdx = null;
    syncUI();
    canvasController.updateState({ mode: activeModeId, activeStageIdx });
  }

  function selectStage(idx) {
    activeStageIdx = idx;
    syncUI();
    canvasController.updateState({ mode: activeModeId, activeStageIdx });
  }

  syncUI();

  return {
    destroy() {
      canvasController.destroy();
    },
  };
}

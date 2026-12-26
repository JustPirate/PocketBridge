// Top sections: Navbar (+ mobile drawer), HeroStage (+ marquee), CategoryShelf, AudienceSwitcher
import {
  AUDIENCE_JOURNEYS,
  CAPABILITIES,
  CATEGORY_TILES,
  MARQUEE_SPECS,
  NAV_LINKS,
  SECTION_IDS,
  findInspectableById,
} from './data.js';
import {
  copyTextToClipboard,
  createEl,
  htmlToFragment,
  prefersReducedMotion,
} from './dom.js';
import { bridgeEmblem, icon } from './icons.js';
import { applyTheme, getTheme, toggleTheme } from './theme.js';

const AUDIENCE_OPTIONS = [
  { value: 'all', label: 'All' },
  { value: 'end-user', label: 'End Users' },
  { value: 'developer', label: 'Developers' },
];

const THEME_OPTIONS = [
  { value: 'dark', label: 'Dark' },
  { value: 'light', label: 'Light' },
];

const AUDIENCE_SUBTITLES = {
  all: 'Zero-ADB wired USB AOA 2.0 and authenticated mDNS LAN compute offloading. Pair an Android 8.0+ smartphone with your Linux laptop for split LLM inference, parallel plugins, and tile rendering.',
  'end-user':
    'No Rust, Cargo, Android Studio, Android SDK, or ADB required. Install the Linux package and signed Android APK, enter a 6-digit pairing code, and toggle LLM Auto-Split from the TUI.',
  developer:
    'Built on pocketbridge-core (Rust), Kotlin WorkerService (exported=false), native C++20 NEON kernels (arm64-v8a), mutual HMAC-SHA256 v2 framing, and in-band GGML RPC tunnels.',
};

const QUICK_SPECS = [
  { label: 'Auth Frame', value: 'protocol_version = 2' },
  { label: 'Transports', value: 'USB AOA 2.0 + mDNS LAN' },
  { label: 'Targets', value: 'Android 8.0+ / Linux x86_64 & arm64' },
];

const FRAME_SAMPLES = [
  { kind: 'AuthChallenge', bytes: '00 00 00 B8', size: '184 B' },
  { kind: 'RPC_TUNNEL_DATA', bytes: '00 3A 98 00', size: '3.66 MB <= 4 MB' },
  { kind: 'RESULT_MANIFEST', bytes: '00 00 01 44', size: '324 B' },
];

const SWITCHER_TABS = [
  { mode: 'all', label: 'All Tracks' },
  { mode: 'end-user', label: 'End User Journey' },
  { mode: 'developer', label: 'Developer Journey' },
];

function svgIconEl(name, options) {
  const frag = htmlToFragment(icon(name, options));
  return frag.firstElementChild;
}

function createEmblemEl() {
  const frag = htmlToFragment(bridgeEmblem());
  return frag.firstElementChild;
}

export function mountNavbar({
  audience = 'all',
  theme,
  onAudienceChange,
  onThemeToggle,
  onThemeChange,
  onNavigate,
} = {}) {
  const headerEl = document.getElementById('pb-navbar');
  const mobileRootEl = document.getElementById('pb-mobile-nav-root');
  if (!headerEl) {
    return { setAudience() {}, setTheme() {}, destroy() {} };
  }

  let currentAudience = audience;
  let currentTheme =
    theme === 'light' || theme === 'dark' ? theme : getTheme();
  let mobileOpen = false;

  const desktopAudButtons = new Map();
  const mobileAudButtons = new Map();
  const mobileThemeButtons = new Map();

  const handleLinkClick = (event, sectionId) => {
    setMobileOpen(false, false);
    if (typeof onNavigate === 'function') {
      event.preventDefault();
      onNavigate(sectionId);
    }
  };

  const handleBrandClick = (event) => {
    setMobileOpen(false, false);
    if (typeof onNavigate === 'function') {
      event.preventDefault();
      window.scrollTo({
        top: 0,
        behavior: prefersReducedMotion() ? 'auto' : 'smooth',
      });
    }
  };

  // Build desktop navbar DOM once
  const brandLink = createEl(
    'a',
    {
      href: '#top',
      className: 'pb-nav-brand',
      onClick: handleBrandClick,
    },
    [
      createEmblemEl(),
      createEl('span', { textContent: 'PocketBridge' }),
      createEl('span', { className: 'pb-nav-version', textContent: 'v1.0.0' }),
    ],
  );

  const navList = createEl(
    'ul',
    { className: 'pb-nav-links' },
    NAV_LINKS.map((link) =>
      createEl('li', {}, [
        createEl('a', {
          href: link.href,
          className: 'pb-nav-link',
          textContent: link.label,
          onClick: (e) => handleLinkClick(e, link.id),
        }),
      ]),
    ),
  );

  const desktopAudPill = createEl(
    'div',
    {
      className: 'pb-audience-pill',
      role: 'group',
      'aria-label': 'Audience mode',
    },
    AUDIENCE_OPTIONS.map((opt) => {
      const btn = createEl('button', {
        type: 'button',
        className: 'pb-audience-btn',
        'aria-pressed': currentAudience === opt.value ? 'true' : 'false',
        textContent: opt.label,
        onClick: () => {
          if (typeof onAudienceChange === 'function') {
            onAudienceChange(opt.value);
          }
        },
      });
      desktopAudButtons.set(opt.value, btn);
      return btn;
    }),
  );

  const themeToggleLabelEl = createEl('span', {
    className: 'pb-theme-toggle-label',
  });

  const themeToggleBtn = createEl('button', {
    type: 'button',
    id: 'pb-theme-toggle',
    className: 'pb-theme-toggle',
    'data-theme-toggle': 'true',
    'data-theme-state': currentTheme,
    onClick: () => {
      const nextTheme =
        typeof onThemeToggle === 'function' ? onThemeToggle() : toggleTheme();
      syncThemeControls(nextTheme || getTheme());
    },
  });

  const toggleBtn = createEl(
    'button',
    {
      type: 'button',
      className: 'pb-mobile-toggle',
      'aria-expanded': 'false',
      'aria-controls': 'pb-mobile-nav-drawer',
      'aria-label': 'Open navigation menu',
      onClick: () => setMobileOpen(!mobileOpen, true),
    },
    [svgIconEl('menu', { size: 18, strokeWidth: 2 })],
  );

  const navInner = createEl(
    'nav',
    {
      className: 'pb-container pb-navbar-inner',
      'aria-label': 'Primary navigation',
    },
    [
      brandLink,
      navList,
      createEl('div', { className: 'pb-nav-actions' }, [
        desktopAudPill,
        themeToggleBtn,
        toggleBtn,
      ]),
    ],
  );

  headerEl.replaceChildren(navInner);

  // Build mobile drawer elements inside #pb-mobile-nav-root (mounted while open so closed drawer does not add a second [role="dialog"])
  const backdropEl = createEl('div', {
    className: 'pb-mobile-backdrop',
    'aria-hidden': 'true',
    onClick: () => setMobileOpen(false, true),
  });

  const mobileCloseBtn = createEl(
    'button',
    {
      type: 'button',
      className: 'pb-mobile-close',
      'aria-label': 'Close navigation menu',
      onClick: () => setMobileOpen(false, true),
    },
    [svgIconEl('x', { size: 16, strokeWidth: 2 })],
  );

  const mobileAudPill = createEl(
    'div',
    {
      className: 'pb-audience-pill',
      role: 'group',
      'aria-label': 'Mobile audience mode',
      style: { width: '100%', justifyContent: 'space-between' },
    },
    AUDIENCE_OPTIONS.map((opt) => {
      const btn = createEl('button', {
        type: 'button',
        className: 'pb-audience-btn',
        style: { flex: '1' },
        'aria-pressed': currentAudience === opt.value ? 'true' : 'false',
        textContent: opt.label,
        onClick: () => {
          if (typeof onAudienceChange === 'function') {
            onAudienceChange(opt.value);
          }
        },
      });
      mobileAudButtons.set(opt.value, btn);
      return btn;
    }),
  );

  const mobileLinksList = createEl(
    'ul',
    { className: 'pb-mobile-links' },
    NAV_LINKS.map((link) =>
      createEl('li', {}, [
        createEl(
          'a',
          {
            href: link.href,
            className: 'pb-mobile-link',
            onClick: (e) => handleLinkClick(e, link.id),
          },
          [
            createEl('span', { textContent: link.label }),
            createEl('span', {
              className: 'pb-mobile-link-hash',
              textContent: link.href,
            }),
          ],
        ),
      ]),
    ),
  );

  const mobileThemeRow = createEl('div', { className: 'pb-mobile-theme-row' }, [
    createEl('span', {
      className: 'pb-mobile-drawer-label',
      textContent: 'Appearance',
    }),
    createEl(
      'div',
      {
        className: 'pb-audience-pill',
        role: 'group',
        'aria-label': 'Theme mode',
      },
      THEME_OPTIONS.map((opt) => {
        const btn = createEl('button', {
          type: 'button',
          className: 'pb-audience-btn',
          'aria-pressed': currentTheme === opt.value ? 'true' : 'false',
          textContent: opt.label,
          onClick: () => {
            const nextTheme =
              typeof onThemeChange === 'function'
                ? onThemeChange(opt.value)
                : applyTheme(opt.value);
            syncThemeControls(nextTheme || opt.value);
          },
        });
        mobileThemeButtons.set(opt.value, btn);
        return btn;
      }),
    ),
  ]);

  const drawerEl = createEl(
    'div',
    {
      id: 'pb-mobile-nav-drawer',
      className: 'pb-mobile-drawer',
      role: 'dialog',
      'aria-modal': 'true',
      'aria-label': 'Navigation menu',
      tabindex: '-1',
    },
    [
      createEl('div', { className: 'pb-mobile-drawer-head' }, [
        createEl('span', {
          className: 'pb-mobile-drawer-label',
          textContent: 'Audience Focus',
        }),
        mobileCloseBtn,
      ]),
      mobileAudPill,
      mobileThemeRow,
      mobileLinksList,
    ],
  );

  function syncThemeControls(nextTheme) {
    const resolved = nextTheme === 'light' ? 'light' : 'dark';
    currentTheme = resolved;

    const isDark = resolved === 'dark';
    const nextActionLabel = isDark
      ? 'Switch to light theme'
      : 'Switch to dark theme';
    const iconSvg = svgIconEl(isDark ? 'sun' : 'moon', {
      size: 16,
      strokeWidth: 2,
    });

    themeToggleLabelEl.textContent = isDark ? 'Light' : 'Dark';
    themeToggleBtn.setAttribute('data-theme-state', resolved);
    themeToggleBtn.setAttribute('aria-label', nextActionLabel);
    themeToggleBtn.setAttribute('title', nextActionLabel);
    themeToggleBtn.replaceChildren(
      ...(iconSvg ? [iconSvg] : []),
      themeToggleLabelEl,
    );

    for (const [val, btn] of mobileThemeButtons.entries()) {
      btn.setAttribute('aria-pressed', resolved === val ? 'true' : 'false');
    }
  }

  syncThemeControls(currentTheme);

  function getDrawerFocusables() {
    const selector =
      'button:not([disabled]), [href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';
    return Array.from(drawerEl.querySelectorAll(selector)).filter(
      (el) =>
        el.getClientRects().length > 0 &&
        window.getComputedStyle(el).visibility !== 'hidden',
    );
  }

  function updateToggleIcon(open) {
    const iconSvg = svgIconEl(open ? 'x' : 'menu', { size: 18, strokeWidth: 2 });
    if (iconSvg) {
      toggleBtn.replaceChildren(iconSvg);
    }
    toggleBtn.setAttribute('aria-expanded', open ? 'true' : 'false');
    toggleBtn.setAttribute(
      'aria-label',
      open ? 'Close navigation menu' : 'Open navigation menu',
    );
  }

  function setMobileOpen(nextOpen, restoreFocusOnClose) {
    const open = Boolean(nextOpen);
    if (mobileOpen === open) return;
    mobileOpen = open;

    if (mobileRootEl) {
      if (open) {
        mobileRootEl.replaceChildren(backdropEl, drawerEl);
      } else {
        mobileRootEl.replaceChildren();
      }
    }
    updateToggleIcon(open);

    if (open) {
      window.requestAnimationFrame(() => {
        mobileCloseBtn.focus();
      });
    } else if (restoreFocusOnClose) {
      toggleBtn.focus();
    }
  }

  const onKeyDown = (event) => {
    if (!mobileOpen) return;

    if (event.key === 'Escape') {
      event.preventDefault();
      setMobileOpen(false, true);
      return;
    }

    if (event.key === 'Tab') {
      const focusables = getDrawerFocusables();
      if (focusables.length === 0) {
        event.preventDefault();
        drawerEl.focus();
        return;
      }
      const first = focusables[0];
      const last = focusables[focusables.length - 1];
      const active = document.activeElement;
      const inside = active ? drawerEl.contains(active) : false;

      if (!inside) {
        event.preventDefault();
        first.focus();
        return;
      }

      if (event.shiftKey) {
        if (active === first || active === drawerEl) {
          event.preventDefault();
          last.focus();
        }
      } else if (active === last) {
        event.preventDefault();
        first.focus();
      }
    }
  };
  window.addEventListener('keydown', onKeyDown);

  return {
    setAudience(nextAudience) {
      currentAudience = nextAudience || 'all';
      for (const [val, btn] of desktopAudButtons.entries()) {
        btn.setAttribute('aria-pressed', currentAudience === val ? 'true' : 'false');
      }
      for (const [val, btn] of mobileAudButtons.entries()) {
        btn.setAttribute('aria-pressed', currentAudience === val ? 'true' : 'false');
      }
    },
    setTheme(nextTheme) {
      syncThemeControls(nextTheme);
    },
    destroy() {
      window.removeEventListener('keydown', onKeyDown);
    },
  };
}

export function mountHeroStage({ audience = 'all', onQuickLook, onNavigate } = {}) {
  const sectionEl = document.getElementById('top');
  if (!sectionEl) {
    return { setAudience() {}, destroy() {} };
  }

  let currentAudience = audience;
  let splitPreset = '7b';
  let frameIndex = 0;

  const inspectById = (id) => {
    const found = findInspectableById(id) || CAPABILITIES[0];
    if (found && typeof onQuickLook === 'function') {
      onQuickLook(found);
    }
  };

  const handleAnchor = (event, sectionId) => {
    if (typeof onNavigate === 'function') {
      event.preventDefault();
      onNavigate(sectionId);
    }
  };

  const subtitleEl = createEl('p', {
    className: 'pb-hero-subtitle pb-reveal-item',
    'data-reveal': 'item',
    textContent: AUDIENCE_SUBTITLES[currentAudience] || AUDIENCE_SUBTITLES.all,
  });

  const primaryCta = createEl(
    'a',
    {
      href: `#${SECTION_IDS.install}`,
      className: 'pb-btn pb-btn-primary',
      'data-magnetic': '',
      onClick: (e) => handleAnchor(e, SECTION_IDS.install),
    },
    [
      createEl('span', { textContent: 'Get Started — Zero ADB' }),
      svgIconEl('arrowRight', { size: 16, strokeWidth: 2 }),
    ],
  );

  const secondaryCta = createEl(
    'a',
    {
      href: `#${SECTION_IDS.architecture}`,
      className: 'pb-btn pb-btn-secondary',
      onClick: (e) => handleAnchor(e, SECTION_IDS.architecture),
    },
    [createEl('span', { textContent: 'Explore Architecture' })],
  );

  const heroCopy = createEl('div', { className: 'pb-hero-copy' }, [
    createEl(
      'h1',
      {
        className: 'pb-hero-title pb-reveal-mask',
        'data-reveal': 'mask',
      },
      [
        'PocketBridge.',
        createEl('span', {
          className: 'pb-hero-title-muted',
          textContent: "Turn your phone into your laptop's co-processor.",
        }),
      ],
    ),
    subtitleEl,
    createEl(
      'div',
      { className: 'pb-hero-ctas pb-reveal-item', 'data-reveal': 'item' },
      [primaryCta, secondaryCta],
    ),
    createEl(
      'div',
      {
        className: 'pb-hero-specs',
        'aria-label': 'Core platform specifications',
      },
      QUICK_SPECS.map((spec) =>
        createEl('div', { className: 'pb-hero-spec-cell' }, [
          createEl('span', {
            className: 'pb-hero-spec-label',
            textContent: spec.label,
          }),
          createEl('span', {
            className: 'pb-hero-spec-value',
            textContent: spec.value,
          }),
        ]),
      ),
    ),
  ]);

  // Dual-Device Rig Card
  const bridgeSvgFrag = htmlToFragment(
    `<svg class="pb-rig-bridge-svg" viewBox="0 0 72 36" fill="none">
      <line x1="4" y1="12" x2="68" y2="12" stroke="rgba(77,163,255,0.28)" stroke-width="2" stroke-linecap="round" />
      <line x1="4" y1="12" x2="68" y2="12" stroke="#4DA3FF" stroke-width="2" stroke-linecap="round" class="pb-packet-stream" />
      <line x1="68" y1="24" x2="4" y2="24" stroke="rgba(52,211,153,0.28)" stroke-width="2" stroke-linecap="round" />
      <line x1="68" y1="24" x2="4" y2="24" stroke="#34D399" stroke-width="2" stroke-linecap="round" class="pb-packet-stream" />
    </svg>`,
  );

  const frameSizeEl = createEl('span', {
    style: { color: 'var(--pb-studio-ink)' },
    textContent: FRAME_SAMPLES[0].size,
  });
  const frameBytesEl = createEl('span', {
    className: 'pb-rig-byte-chip',
    textContent: `u32 BE: [${FRAME_SAMPLES[0].bytes}]`,
  });
  const frameKindEl = createEl('span', {
    className: 'pb-rig-json-chip',
    textContent: `JSON Envelope: ${FRAME_SAMPLES[0].kind}`,
  });

  const btn7b = createEl('button', {
    type: 'button',
    className: 'pb-rig-split-btn',
    'aria-pressed': 'true',
    textContent: 'Mistral-7B',
    onClick: () => updateSplitPreset('7b'),
  });
  const btn3b = createEl('button', {
    type: 'button',
    className: 'pb-rig-split-btn',
    'aria-pressed': 'false',
    textContent: 'Llama-3.2-3B',
    onClick: () => updateSplitPreset('3b'),
  });

  const splitHostEl = createEl('div', {
    className: 'pb-rig-split-host',
    textContent: '0..15 Host',
  });
  const splitPhoneEl = createEl('div', {
    className: 'pb-rig-split-phone',
    textContent: '16..31 Phone',
  });
  const splitBarEl = createEl(
    'div',
    {
      className: 'pb-rig-split-bar',
      'aria-label': 'Mistral-7B (32L · 720 MiB Host / 2,331 MiB Phone)',
    },
    [splitHostEl, splitPhoneEl],
  );
  const splitModelEl = createEl('div', {
    className: 'pb-rig-split-model',
    textContent: 'Mistral-7B (32L · 720 MiB Host / 2,331 MiB Phone)',
  });

  function updateSplitPreset(preset) {
    splitPreset = preset;
    btn7b.setAttribute('aria-pressed', preset === '7b' ? 'true' : 'false');
    btn3b.setAttribute('aria-pressed', preset === '3b' ? 'true' : 'false');
    const hostLabel = preset === '7b' ? '0..15 Host' : '0..13 Host';
    const phoneLabel = preset === '7b' ? '16..31 Phone' : '14..27 Phone';
    const modelLabel =
      preset === '7b'
        ? 'Mistral-7B (32L · 720 MiB Host / 2,331 MiB Phone)'
        : 'Llama-3.2-3B (28L · 643 MiB Host / 1,231 MiB Phone)';
    splitHostEl.textContent = hostLabel;
    splitPhoneEl.textContent = phoneLabel;
    splitBarEl.setAttribute('aria-label', modelLabel);
    splitModelEl.textContent = modelLabel;
  }

  const rigCard = createEl(
    'div',
    {
      className: 'pb-rig-card pb-reveal-item',
      'data-reveal': 'item',
      'aria-label': 'Interactive dual-device co-processing rig',
    },
    [
      createEl('div', { className: 'pb-rig-topbar' }, [
        createEl('span', { className: 'pb-rig-status' }, [
          createEl('span', {
            className: 'pb-rig-dot pb-live-dot',
            'aria-hidden': 'true',
          }),
          createEl('span', { textContent: 'USB AOA 2.0 · Zero ADB' }),
        ]),
        createEl('span', { className: 'pb-rig-auth-badge' }, [
          svgIconEl('lock', { size: 12, strokeWidth: 2.2 }),
          createEl('span', { textContent: 'protocol_version = 2 · HMAC-SHA256' }),
        ]),
      ]),
      createEl('div', { className: 'pb-rig-devices' }, [
        createEl('div', { className: 'pb-rig-node' }, [
          createEl('div', { className: 'pb-rig-node-head' }, [
            createEl('span', { className: 'pb-rig-node-title' }, [
              svgIconEl('laptop', { size: 16, strokeWidth: 2 }),
              createEl('span', { textContent: 'Linux Host' }),
            ]),
            createEl('span', { className: 'pb-rig-node-tag', textContent: 'x86_64' }),
          ]),
          createEl('div', { className: 'pb-rig-node-meta' }, [
            'pocketbridge-host · llama-cli --rpc',
            createEl('br'),
            'Ollama :11434 · render.sock',
          ]),
        ]),
        createEl('div', { className: 'pb-rig-bridge', 'aria-hidden': 'true' }, [
          bridgeSvgFrag.firstElementChild,
          createEl('span', { className: 'pb-rig-node-tag', textContent: 'StreamMux' }),
        ]),
        createEl('div', { className: 'pb-rig-node' }, [
          createEl('div', { className: 'pb-rig-node-head' }, [
            createEl('span', { className: 'pb-rig-node-title' }, [
              svgIconEl('smartphone', { size: 16, strokeWidth: 2 }),
              createEl('span', { textContent: 'Android Worker' }),
            ]),
            createEl('span', { className: 'pb-rig-node-tag', textContent: 'arm64-v8a' }),
          ]),
          createEl('div', { className: 'pb-rig-node-meta' }, [
            'WorkerService (exported=false)',
            createEl('br'),
            'libggml_rpc_server.so · NEON',
          ]),
        ]),
      ]),
      createEl('div', { className: 'pb-rig-frame-box' }, [
        createEl('div', { className: 'pb-rig-frame-row' }, [
          createEl('span', {
            style: { color: 'var(--pb-studio-ink-muted)' },
            textContent: 'Wire Frame (no magic prefix · max 4 MB)',
          }),
          frameSizeEl,
        ]),
        createEl('div', { className: 'pb-rig-frame-bytes' }, [
          frameBytesEl,
          frameKindEl,
        ]),
      ]),
      createEl('div', { className: 'pb-rig-split-box' }, [
        createEl('div', { className: 'pb-rig-split-head' }, [
          createEl('span', { textContent: 'Layer Split Preview' }),
          createEl(
            'div',
            {
              className: 'pb-rig-split-toggle',
              role: 'group',
              'aria-label': 'Layer split model preset',
            },
            [btn7b, btn3b],
          ),
        ]),
        splitBarEl,
        splitModelEl,
      ]),
      createEl('div', { className: 'pb-rig-inspect-row' }, [
        createEl(
          'button',
          {
            type: 'button',
            className: 'pb-rig-inspect-btn',
            onClick: () => inspectById('cap-usb-aoa'),
          },
          [
            svgIconEl('usb', { size: 13, strokeWidth: 2 }),
            createEl('span', { textContent: 'Inspect AOA 2.0' }),
          ],
        ),
        createEl(
          'button',
          {
            type: 'button',
            className: 'pb-rig-inspect-btn',
            onClick: () => inspectById('cap-hmac-auth'),
          },
          [
            svgIconEl('shieldCheck', { size: 13, strokeWidth: 2 }),
            createEl('span', { textContent: 'Inspect HMAC Auth' }),
          ],
        ),
        createEl(
          'button',
          {
            type: 'button',
            className: 'pb-rig-inspect-btn',
            onClick: () => inspectById('cap-ggml-rpc'),
          },
          [
            svgIconEl('cpu', { size: 13, strokeWidth: 2 }),
            createEl('span', { textContent: 'Inspect GGML RPC' }),
          ],
        ),
      ]),
    ],
  );

  const containerEl = createEl('div', { className: 'pb-container' }, [
    createEl('div', { className: 'pb-hero-grid' }, [heroCopy, rigCard]),
  ]);

  const marqueeTrack = createEl('div', { className: 'pb-marquee-track' }, [
    ...MARQUEE_SPECS.map((item) =>
      createEl('span', { className: 'pb-marquee-item' }, [
        createEl('span', { className: 'pb-marquee-sep', 'aria-hidden': 'true' }),
        createEl('span', { textContent: item }),
      ]),
    ),
    ...MARQUEE_SPECS.map((item) =>
      createEl('span', { className: 'pb-marquee-item', 'aria-hidden': 'true' }, [
        createEl('span', { className: 'pb-marquee-sep' }),
        createEl('span', { textContent: item }),
      ]),
    ),
  ]);

  const marqueeEl = createEl(
    'div',
    {
      className: 'pb-marquee',
      'aria-label': 'Hardware and protocol highlights',
    },
    [marqueeTrack],
  );

  sectionEl.replaceChildren(containerEl, marqueeEl);

  let timerId = null;
  const startCycler = () => {
    if (timerId !== null || prefersReducedMotion()) return;
    timerId = window.setInterval(() => {
      frameIndex = (frameIndex + 1) % FRAME_SAMPLES.length;
      const sample = FRAME_SAMPLES[frameIndex] || FRAME_SAMPLES[0];
      frameSizeEl.textContent = sample.size;
      frameBytesEl.textContent = `u32 BE: [${sample.bytes}]`;
      frameKindEl.textContent = `JSON Envelope: ${sample.kind}`;
    }, 2200);
  };

  const stopCycler = () => {
    if (timerId !== null) {
      window.clearInterval(timerId);
      timerId = null;
    }
  };

  const mq = window.matchMedia ? window.matchMedia('(prefers-reduced-motion: reduce)') : null;
  const onMotionChange = () => {
    if (prefersReducedMotion()) {
      stopCycler();
    } else {
      startCycler();
    }
  };
  mq?.addEventListener?.('change', onMotionChange);
  startCycler();

  return {
    setAudience(nextAudience) {
      currentAudience = nextAudience || 'all';
      subtitleEl.textContent =
        AUDIENCE_SUBTITLES[currentAudience] || AUDIENCE_SUBTITLES.all;
    },
    destroy() {
      stopCycler();
      mq?.removeEventListener?.('change', onMotionChange);
    },
  };
}

export function mountCategoryShelf({ onSelectCategory } = {}) {
  const sectionEl = document.getElementById('pb-category-shelf');
  if (!sectionEl) return;

  const track = createEl(
    'div',
    { className: 'pb-cat-track' },
    CATEGORY_TILES.map((tile) =>
      createEl(
        'button',
        {
          type: 'button',
          className: 'card pb-cat-tile-btn',
          onClick: () => {
            if (typeof onSelectCategory === 'function') {
              onSelectCategory(tile.targetSection, tile.inspectId);
            }
          },
        },
        [
          createEl('span', { className: 'card-surface pb-cat-surface' }, [
            createEl('span', { className: 'pb-cat-icon-box' }, [
              svgIconEl(tile.icon, { size: 24, strokeWidth: 1.75 }),
            ]),
            createEl('span', { className: 'pb-cat-label', textContent: tile.label }),
            createEl('span', {
              className: 'pb-cat-sublabel',
              textContent: tile.sublabel,
            }),
          ]),
        ],
      ),
    ),
  );

  sectionEl.replaceChildren(track);
}

export function mountAudienceSwitcher({ audience = 'all', onAudienceChange } = {}) {
  const sectionEl = document.getElementById(SECTION_IDS.audience);
  if (!sectionEl) {
    return { setAudience() {}, destroy() {} };
  }

  let currentAudience = audience;
  let copiedCmd = null;
  let copyTimerId = null;

  const tabButtons = new Map();
  const copyButtonsByCmd = new Map();

  function updateCopyButtonUI(btn, isCopied) {
    const iconEl = svgIconEl(isCopied ? 'check' : 'copy', {
      size: 12,
      strokeWidth: isCopied ? 2.2 : 2,
    });
    const labelEl = createEl('span', {
      textContent: isCopied ? 'Copied' : 'Copy',
    });
    btn.replaceChildren(iconEl, labelEl);
  }

  async function handleCopy(command) {
    await copyTextToClipboard(command);
    copiedCmd = command;
    for (const [cmd, btn] of copyButtonsByCmd.entries()) {
      updateCopyButtonUI(btn, cmd === copiedCmd);
    }
    if (copyTimerId !== null) {
      window.clearTimeout(copyTimerId);
    }
    copyTimerId = window.setTimeout(() => {
      if (copiedCmd === command) {
        copiedCmd = null;
        for (const btn of copyButtonsByCmd.values()) {
          updateCopyButtonUI(btn, false);
        }
      }
    }, 1800);
  }

  function buildJourneyPanel(journey) {
    const isEndUser = journey.mode === 'end-user';
    const badgeIcon = svgIconEl(isEndUser ? 'user' : 'terminal', {
      size: 12,
      strokeWidth: 2.2,
    });

    const highlightsList = createEl(
      'ul',
      { className: 'pb-aud-highlights' },
      journey.highlights.map((item) => {
        const checkSvg = svgIconEl('checkCircle', {
          size: 16,
          strokeWidth: 2,
          style: `color: ${isEndUser ? 'var(--pb-emerald)' : 'var(--pb-accent)'}; flex-shrink: 0; margin-top: 2px;`,
        });
        return createEl('li', { className: 'pb-aud-highlight' }, [
          checkSvg,
          createEl('span', { textContent: item }),
        ]);
      }),
    );

    const stepsEl = createEl(
      'div',
      { className: 'pb-aud-steps' },
      journey.steps.map((step) => {
        const children = [
          createEl('div', { className: 'pb-aud-step-top' }, [
            createEl('span', {
              className: 'pb-aud-step-num',
              textContent: `Step ${step.step}`,
            }),
            createEl('h4', {
              className: 'pb-aud-step-title',
              textContent: step.title,
            }),
            createEl('p', {
              className: 'pb-aud-step-detail',
              textContent: step.detail,
            }),
          ]),
        ];

        if (step.command) {
          const copyBtn = createEl('button', {
            type: 'button',
            className: 'pb-aud-copy-btn',
            'aria-label': `Copy command ${step.command}`,
            onClick: () => handleCopy(step.command),
          });
          updateCopyButtonUI(copyBtn, copiedCmd === step.command);
          copyButtonsByCmd.set(step.command, copyBtn);

          children.push(
            createEl('div', { className: 'pb-aud-cmd-row' }, [
              createEl('code', {
                className: 'pb-aud-cmd-text',
                textContent: step.command,
              }),
              copyBtn,
            ]),
          );
        }

        return createEl('div', { className: 'pb-aud-step' }, children);
      }),
    );

    return createEl('article', { className: 'pb-card pb-aud-panel' }, [
      createEl('div', { className: 'pb-aud-panel-head' }, [
        createEl('div', { className: 'pb-aud-panel-title-row' }, [
          createEl(
            'span',
            {
              className: `pb-badge ${isEndUser ? 'pb-badge-emerald' : 'pb-badge-accent'}`,
            },
            [badgeIcon, createEl('span', { textContent: journey.label })],
          ),
        ]),
        createEl('h3', {
          className: 'pb-aud-headline',
          textContent: journey.headline,
        }),
        createEl('p', {
          className: 'pb-aud-summary',
          textContent: journey.summary,
        }),
      ]),
      highlightsList,
      stepsEl,
    ]);
  }

  const controlsEl = createEl(
    'div',
    {
      className: 'pb-aud-controls',
      role: 'group',
      'aria-label': 'Audience journey switcher',
    },
    SWITCHER_TABS.map((tab) => {
      const children = [];
      if (tab.mode === 'end-user') {
        children.push(svgIconEl('user', { size: 14, strokeWidth: 2 }));
      } else if (tab.mode === 'developer') {
        children.push(svgIconEl('code2', { size: 14, strokeWidth: 2 }));
      }
      children.push(createEl('span', { textContent: tab.label }));

      const btn = createEl(
        'button',
        {
          type: 'button',
          className: 'pb-aud-tab',
          'aria-pressed': currentAudience === tab.mode ? 'true' : 'false',
          onClick: () => {
            if (typeof onAudienceChange === 'function') {
              onAudienceChange(tab.mode);
            }
          },
        },
        children,
      );
      tabButtons.set(tab.mode, btn);
      return btn;
    }),
  );

  const headerEl = createEl('div', { className: 'pb-section-header' }, [
    createEl('div', {}, [
      createEl(
        'h2',
        { className: 'pb-section-title pb-reveal-mask', 'data-reveal': 'mask' },
        [
          'Two audiences. ',
          createEl('span', {
            className: 'pb-section-title-accent',
            textContent: 'One paired compute engine.',
          }),
        ],
      ),
      createEl('p', {
        className: 'pb-section-subtitle',
        style: { marginTop: '10px' },
        textContent:
          'Choose a plug-and-play workflow with zero developer tooling, or dive straight into the Rust host workspace, Android NDK worker, and wire protocol.',
      }),
    ]),
    controlsEl,
  ]);

  const gridEl = createEl('div', { className: 'pb-aud-grid' });

  function renderPanels() {
    copyButtonsByCmd.clear();
    const visibleJourneys =
      currentAudience === 'all'
        ? [AUDIENCE_JOURNEYS['end-user'], AUDIENCE_JOURNEYS.developer]
        : [AUDIENCE_JOURNEYS[currentAudience] || AUDIENCE_JOURNEYS['end-user']];

    gridEl.className = `pb-aud-grid ${visibleJourneys.length === 1 ? 'is-single' : ''}`;
    gridEl.replaceChildren(...visibleJourneys.map(buildJourneyPanel));
  }

  renderPanels();

  const containerEl = createEl('div', { className: 'pb-container' }, [
    headerEl,
    gridEl,
  ]);
  sectionEl.replaceChildren(containerEl);

  return {
    setAudience(nextAudience) {
      const normalized = nextAudience || 'all';
      if (currentAudience === normalized) return;
      currentAudience = normalized;
      for (const [mode, btn] of tabButtons.entries()) {
        btn.setAttribute('aria-pressed', currentAudience === mode ? 'true' : 'false');
      }
      renderPanels();
    },
    destroy() {
      if (copyTimerId !== null) {
        window.clearTimeout(copyTimerId);
      }
    },
  };
}

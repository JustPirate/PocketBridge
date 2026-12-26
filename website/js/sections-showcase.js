// Showcase & footer sections: TuiConsoleShowcase, PluginHubSection, BenchmarkCompare, InstallStrip, SpecsFooter
import {
  BENCHMARK_MODELS,
  BENCHMARK_TESTBED,
  BOUNDARIES,
  CLI_COMMANDS,
  CORE_ENGINES,
  FOOTER_COLUMNS,
  INSTALL_METHODS,
  PLUGINS,
  SECTION_IDS,
  TUI_SCREENS,
  TUI_THEMES,
} from './data.js';
import { copyTextToClipboard, createEl, htmlToFragment } from './dom.js';
import { icon } from './icons.js';

function svgIconEl(name, options) {
  const frag = htmlToFragment(icon(name, options));
  return frag.firstElementChild;
}

const CLI_CATEGORIES = [
  'All',
  'Setup & Link',
  'Compute & Fleet',
  'LLM & Render',
  'Plugins & Health',
];

export function mountTuiConsoleShowcase() {
  const sectionEl = document.getElementById(SECTION_IDS.tuiCli);
  if (!sectionEl) {
    return { destroy() {} };
  }

  let activeViewKey = '1';
  let activeThemeId = 'tokyo-night';
  let llmAutoSplit = true;
  let renderDispatcher = false;
  let cliCategory = 'All';
  let activeCliId = CLI_COMMANDS[0]?.id || 'cli-tui';
  let copiedId = null;
  let copyTimerId = null;

  const getActiveScreen = () =>
    TUI_SCREENS.find((s) => s.key === activeViewKey) || TUI_SCREENS[0];
  const getActiveTheme = () =>
    TUI_THEMES.find((t) => t.id === activeThemeId) || TUI_THEMES[0];
  const getFilteredCommands = () =>
    cliCategory === 'All'
      ? CLI_COMMANDS
      : CLI_COMMANDS.filter((c) => c.category === cliCategory);
  const getActiveCommand = () => {
    const list = getFilteredCommands();
    return list.find((c) => c.id === activeCliId) || list[0] || CLI_COMMANDS[0];
  };

  const resolveToneColor = (tone, theme) => {
    if (tone === 'accent') return theme.accent;
    if (tone === 'emerald') return theme.success;
    if (tone === 'amber') return theme.warning;
    if (tone === 'muted') return theme.muted;
    return theme.foreground;
  };

  const headerEl = createEl('div', { className: 'pb-section-header' }, [
    createEl('div', { style: { minWidth: '0' } }, [
      createEl(
        'h2',
        {
          id: 'tui-cli-heading',
          className: 'pb-section-title',
          'data-reveal': 'mask',
        },
        [
          '9-View TUI & 13-command CLI. ',
          createEl('span', {
            className: 'pb-section-title-accent',
            textContent: 'One-click split control.',
          }),
        ],
      ),
    ]),
    createEl(
      'p',
      { className: 'pb-section-subtitle', 'data-reveal': 'item' },
      [
        'Navigate every ',
        createEl('code', { className: 'mono', textContent: 'ratatui' }),
        ' workspace screen from ',
        createEl('code', { className: 'mono', textContent: '1 Dashboard' }),
        ' to ',
        createEl('code', { className: 'mono', textContent: '9 Logs' }),
        ', preview all 6 built-in themes, toggle LLM Auto-Split and Render Dispatcher, and copy verified CLI invocations.',
      ],
    ),
  ]);

  // Left: Interactive 9-View TUI Simulator
  const themeDescEl = createEl('span', {
    className: 'mono',
    style: { fontSize: '0.76rem', color: 'var(--pb-studio-ink-muted)' },
  });

  const themePills = new Map();
  const themeBarEl = createEl(
    'div',
    {
      className: 'pb-tui-theme-bar',
      role: 'group',
      'aria-label': 'TUI theme presets',
    },
    TUI_THEMES.map((theme) => {
      const btn = createEl(
        'button',
        {
          type: 'button',
          'aria-pressed': theme.id === activeThemeId ? 'true' : 'false',
          className: 'pb-tui-theme-pill',
          onClick: () => {
            activeThemeId = theme.id;
            syncTuiUI();
          },
        },
        [
          createEl('span', {
            'aria-hidden': 'true',
            style: {
              width: '10px',
              height: '10px',
              borderRadius: '9999px',
              background: theme.accent,
              border: `1px solid ${theme.foreground}`,
              flexShrink: '0',
            },
          }),
          createEl('span', { textContent: theme.name }),
        ],
      );
      themePills.set(theme.id, btn);
      return btn;
    }),
  );

  const topbarTitleEl = createEl('div', {
    className: 'mono pb-tui-topbar-title',
    style: { fontSize: '0.82rem', fontWeight: '700' },
  });
  const topbarStatusEl = createEl('div', {
    className: 'mono tabular pb-tui-topbar-status',
    style: { fontSize: '0.75rem' },
  });
  const topbarEl = createEl('div', { className: 'pb-tui-topbar' }, [
    topbarTitleEl,
    topbarStatusEl,
  ]);

  const viewTabs = new Map();
  const viewTabsEl = createEl(
    'div',
    {
      className: 'pb-tui-view-tabs',
      role: 'tablist',
      'aria-label': 'TUI views 1 through 9',
    },
    TUI_SCREENS.map((screen) => {
      const btn = createEl(
        'button',
        {
          type: 'button',
          role: 'tab',
          'aria-selected': screen.key === activeViewKey ? 'true' : 'false',
          className: 'pb-tui-view-tab',
          onClick: () => {
            activeViewKey = screen.key;
            syncTuiUI();
          },
        },
        [
          createEl('span', { textContent: `[${screen.key}]` }),
          createEl('span', { textContent: screen.name }),
        ],
      );
      viewTabs.set(screen.key, btn);
      return btn;
    }),
  );

  // Switch 1: LLM Auto-Split
  const llmSwitchTitleRow = createEl(
    'div',
    {
      style: {
        display: 'flex',
        alignItems: 'center',
        gap: '6px',
        fontWeight: '700',
        fontSize: '0.84rem',
      },
    },
    [
      svgIconEl('zap', { size: 14 }),
      createEl('span', { textContent: 'LLM Auto-Split' }),
    ],
  );
  const llmSwitchSubEl = createEl('div', {
    className: 'mono pb-wrap-anywhere',
    style: { fontSize: '0.73rem', marginTop: '2px' },
  });
  const llmKnobEl = createEl('span', { className: 'pb-tui-toggle-knob' });
  const llmBtnEl = createEl(
    'button',
    {
      type: 'button',
      role: 'switch',
      'aria-checked': 'true',
      'aria-label': 'Toggle LLM Auto-Split on 127.0.0.1:11434',
      className: 'pb-tui-toggle-btn',
      onClick: () => {
        llmAutoSplit = !llmAutoSplit;
        syncTuiUI();
      },
    },
    [llmKnobEl],
  );
  const llmCardEl = createEl('div', { className: 'pb-tui-switch-card' }, [
    createEl('div', { style: { minWidth: '0' } }, [
      llmSwitchTitleRow,
      llmSwitchSubEl,
    ]),
    llmBtnEl,
  ]);

  // Switch 2: Rendering Dispatcher
  const renderSwitchTitleRow = createEl(
    'div',
    {
      style: {
        display: 'flex',
        alignItems: 'center',
        gap: '6px',
        fontWeight: '700',
        fontSize: '0.84rem',
      },
    },
    [
      svgIconEl('layers', { size: 14 }),
      createEl('span', { textContent: 'Rendering Dispatcher' }),
    ],
  );
  const renderSwitchSubEl = createEl('div', {
    className: 'mono pb-wrap-anywhere',
    style: { fontSize: '0.73rem', marginTop: '2px' },
  });
  const renderKnobEl = createEl('span', { className: 'pb-tui-toggle-knob' });
  const renderBtnEl = createEl(
    'button',
    {
      type: 'button',
      role: 'switch',
      'aria-checked': 'false',
      'aria-label': 'Toggle Rendering Dispatcher on ~/.pocketbridge/render.sock',
      className: 'pb-tui-toggle-btn',
      onClick: () => {
        renderDispatcher = !renderDispatcher;
        syncTuiUI();
      },
    },
    [renderKnobEl],
  );
  const renderCardEl = createEl('div', { className: 'pb-tui-switch-card' }, [
    createEl('div', { style: { minWidth: '0' } }, [
      renderSwitchTitleRow,
      renderSwitchSubEl,
    ]),
    renderBtnEl,
  ]);

  const switchesEl = createEl(
    'div',
    { className: 'pb-tui-switches', style: { marginTop: '14px' } },
    [llmCardEl, renderCardEl],
  );

  // Active View Pane
  const panePurposeEl = createEl('p', {
    style: { fontSize: '0.84rem', lineHeight: '1.5', marginBottom: '12px' },
  });
  const paneLinesEl = createEl('div', {
    style: {
      display: 'flex',
      flexDirection: 'column',
      gap: '8px',
      minWidth: '0',
    },
  });
  const paneShortcutsEl = createEl('div', {
    style: {
      display: 'flex',
      flexWrap: 'wrap',
      gap: '8px',
      marginTop: '12px',
      paddingTop: '10px',
    },
  });
  const paneEl = createEl(
    'div',
    {
      style: {
        marginTop: '14px',
        padding: '14px',
        borderRadius: '10px',
        minWidth: '0',
      },
    },
    [panePurposeEl, paneLinesEl, paneShortcutsEl],
  );

  const terminalEl = createEl('div', { className: 'pb-tui-terminal' }, [
    topbarEl,
    viewTabsEl,
    switchesEl,
    paneEl,
  ]);

  const tuiCardEl = createEl(
    'div',
    { className: 'pb-tui-card', 'data-reveal': 'item' },
    [
      createEl(
        'div',
        {
          style: {
            display: 'flex',
            flexWrap: 'wrap',
            alignItems: 'center',
            justifyContent: 'space-between',
            gap: '10px',
            minWidth: '0',
          },
        },
        [
          createEl(
            'div',
            {
              style: {
                display: 'inline-flex',
                alignItems: 'center',
                gap: '8px',
              },
            },
            [
              svgIconEl('palette', {
                size: 16,
                style: 'color: var(--pb-accent-on-dark)',
              }),
              createEl('span', {
                style: { fontWeight: '600', fontSize: '0.92rem' },
                textContent: '6 Theme Presets',
              }),
            ],
          ),
          themeDescEl,
        ],
      ),
      themeBarEl,
      terminalEl,
    ],
  );

  // Right: Synchronized CLI Command Deck
  const cliCatButtons = new Map();
  const cliCatRowEl = createEl(
    'div',
    {
      className: 'pb-cli-cat-row',
      role: 'group',
      'aria-label': 'CLI command categories',
    },
    CLI_CATEGORIES.map((cat) => {
      const btn = createEl('button', {
        type: 'button',
        'aria-pressed': cliCategory === cat ? 'true' : 'false',
        className: 'pb-cli-cat-btn',
        textContent: cat,
        onClick: () => {
          cliCategory = cat;
          const firstInCat =
            cat === 'All'
              ? CLI_COMMANDS[0]
              : CLI_COMMANDS.find((c) => c.category === cat);
          if (firstInCat) {
            activeCliId = firstInCat.id;
          }
          syncCliUI(true);
        },
      });
      cliCatButtons.set(cat, btn);
      return btn;
    }),
  );

  const cliGridEl = createEl('div', {
    className: 'pb-cli-grid',
    role: 'group',
    'aria-label': 'CLI subcommands',
  });
  const cliPillButtons = new Map();
  for (const cmd of CLI_COMMANDS) {
    const btn = createEl('button', {
      type: 'button',
      'aria-pressed': cmd.id === activeCliId ? 'true' : 'false',
      className: 'pb-cli-cmd-pill',
      textContent: cmd.name,
      onClick: () => {
        activeCliId = cmd.id;
        syncCliUI(false);
      },
    });
    cliPillButtons.set(cmd.id, btn);
    cliGridEl.appendChild(btn);
  }

  const cliTitleEl = createEl('span', {
    className: 'mono',
    style: { fontSize: '0.95rem', fontWeight: '700', color: '#FFFFFF' },
  });
  const cliCatBadgeEl = createEl('span', {
    className: 'pb-badge',
    style: {
      background: 'rgba(77, 163, 255, 0.14)',
      color: 'var(--pb-accent-on-dark)',
    },
  });
  const cliSummaryEl = createEl('p', {
    style: {
      fontSize: '0.88rem',
      lineHeight: '1.5',
      color: 'var(--pb-studio-ink-secondary)',
    },
  });

  const cliCopyBtnEl = createEl('button', {
    type: 'button',
    style: {
      display: 'inline-flex',
      alignItems: 'center',
      gap: '6px',
      padding: '5px 11px',
      borderRadius: '9999px',
      border: '1px solid rgba(255, 255, 255, 0.18)',
      fontSize: '0.76rem',
      fontWeight: '600',
    },
  });

  const cliCodeEl = createEl('code');
  const cliLiveEl = createEl('div', {
    'aria-live': 'polite',
    style: { minHeight: '20px', marginTop: '8px' },
  });

  cliCopyBtnEl.addEventListener('click', async () => {
    const cmd = getActiveCommand();
    await copyTextToClipboard(cmd.command);
    copiedId = cmd.id;
    syncCliCopyState();
    if (copyTimerId !== null) {
      window.clearTimeout(copyTimerId);
    }
    copyTimerId = window.setTimeout(() => {
      copiedId = null;
      syncCliCopyState();
    }, 2200);
  });

  const cliCardEl = createEl(
    'div',
    { className: 'pb-tui-card', 'data-reveal': 'item' },
    [
      createEl(
        'div',
        {
          style: {
            display: 'flex',
            alignItems: 'center',
            justifyContent: 'space-between',
            gap: '10px',
          },
        },
        [
          createEl(
            'div',
            {
              style: {
                display: 'inline-flex',
                alignItems: 'center',
                gap: '8px',
              },
            },
            [
              svgIconEl('terminal', {
                size: 17,
                style: 'color: var(--pb-emerald-on-dark)',
              }),
              createEl('h3', {
                style: { fontSize: '1.08rem' },
                textContent: 'CLI Command Deck',
              }),
            ],
          ),
          createEl('span', {
            className: 'mono tabular',
            style: { fontSize: '0.76rem', color: 'var(--pb-studio-ink-muted)' },
            textContent: `${CLI_COMMANDS.length} commands`,
          }),
        ],
      ),
      cliCatRowEl,
      cliGridEl,
      createEl(
        'div',
        {
          style: {
            padding: '16px',
            borderRadius: '14px',
            background: 'rgba(255, 255, 255, 0.03)',
            border: '1px solid rgba(255, 255, 255, 0.09)',
            display: 'flex',
            flexDirection: 'column',
            gap: '12px',
            minWidth: '0',
          },
        },
        [
          createEl(
            'div',
            {
              style: {
                display: 'flex',
                flexWrap: 'wrap',
                alignItems: 'center',
                justifyContent: 'space-between',
                gap: '8px',
              },
            },
            [cliTitleEl, cliCatBadgeEl],
          ),
          cliSummaryEl,
          createEl('div', { className: 'pb-cli-code-box' }, [
            createEl(
              'div',
              {
                style: {
                  display: 'flex',
                  alignItems: 'center',
                  justifyContent: 'space-between',
                  gap: '10px',
                  marginBottom: '8px',
                },
              },
              [
                createEl('span', {
                  className: 'mono',
                  style: {
                    fontSize: '0.72rem',
                    color: 'var(--pb-studio-ink-muted)',
                  },
                  textContent: 'SHELL INVOCATION',
                }),
                cliCopyBtnEl,
              ],
            ),
            createEl(
              'pre',
              {
                className: 'pb-code-block pb-wrap-anywhere',
                style: {
                  margin: '0',
                  color: '#E2E8F0',
                  whiteSpace: 'pre-wrap',
                },
              },
              [cliCodeEl],
            ),
            cliLiveEl,
          ]),
        ],
      ),
      createEl(
        'div',
        {
          style: {
            marginTop: 'auto',
            padding: '12px 14px',
            borderRadius: '12px',
            background: 'rgba(255, 255, 255, 0.03)',
            border: '1px solid rgba(255, 255, 255, 0.08)',
            display: 'flex',
            alignItems: 'center',
            gap: '10px',
            minWidth: '0',
          },
        },
        [
          svgIconEl('power', {
            size: 15,
            style: 'color: var(--pb-amber-on-dark); flex-shrink: 0;',
          }),
          createEl(
            'p',
            {
              className: 'pb-wrap-anywhere',
              style: {
                fontSize: '0.8rem',
                color: 'var(--pb-studio-ink-secondary)',
              },
            },
            [
              'Global TUI shortcuts: ',
              createEl('code', { className: 'mono', textContent: 'c' }),
              ' Connect · ',
              createEl('code', { className: 'mono', textContent: 'p' }),
              ' Pair Modal · ',
              createEl('code', { className: 'mono', textContent: 'Ctrl+P' }),
              ' Palette · ',
              createEl('code', { className: 'mono', textContent: 'Tab' }),
              ' Cycle Views',
            ],
          ),
        ],
      ),
    ],
  );

  const layoutEl = createEl('div', { className: 'pb-tui-layout' }, [
    tuiCardEl,
    cliCardEl,
  ]);
  const containerEl = createEl('div', { className: 'pb-container' }, [
    headerEl,
    layoutEl,
  ]);
  sectionEl.replaceChildren(containerEl);

  function syncTuiUI() {
    const theme = getActiveTheme();
    const screen = getActiveScreen();

    themeDescEl.textContent = theme.description;
    for (const [id, btn] of themePills.entries()) {
      btn.setAttribute('aria-pressed', id === theme.id ? 'true' : 'false');
    }

    terminalEl.style.backgroundColor = theme.background;
    terminalEl.style.color = theme.foreground;
    terminalEl.style.border = `1px solid ${theme.accent}55`;

    topbarEl.style.borderBottom = `1px solid ${theme.muted}55`;
    topbarTitleEl.style.color = theme.accent;
    topbarTitleEl.textContent = `pocketbridge v1.0.0 · [${screen.key}] ${screen.name}`;
    topbarStatusEl.style.color = theme.success;
    topbarStatusEl.textContent = `USB AOA 2.0 · 2,780 MiB safe · ${theme.name}`;

    for (const [key, btn] of viewTabs.entries()) {
      const selected = key === screen.key;
      btn.setAttribute('aria-selected', selected ? 'true' : 'false');
      btn.style.backgroundColor = selected ? theme.accent : theme.panel;
      btn.style.color = selected ? theme.background : theme.secondary;
      btn.style.borderColor = selected ? theme.accent : `${theme.muted}55`;
    }

    // Switches
    llmCardEl.style.backgroundColor = theme.panel;
    llmCardEl.style.border = `1px solid ${llmAutoSplit ? theme.success : `${theme.muted}55`}`;
    llmSwitchTitleRow.style.color = theme.foreground;
    const llmZap = llmSwitchTitleRow.querySelector('svg');
    if (llmZap) llmZap.style.color = theme.accent;
    llmSwitchSubEl.style.color = theme.secondary;
    llmSwitchSubEl.textContent = `127.0.0.1:11434 · ${llmAutoSplit ? 'ACTIVE (14+14)' : 'STANDBY'}`;
    llmBtnEl.setAttribute('aria-checked', llmAutoSplit ? 'true' : 'false');
    llmBtnEl.style.backgroundColor = llmAutoSplit ? theme.success : theme.background;
    llmKnobEl.style.transform = llmAutoSplit ? 'translateX(20px)' : 'translateX(0px)';

    renderCardEl.style.backgroundColor = theme.panel;
    renderCardEl.style.border = `1px solid ${renderDispatcher ? theme.accent : `${theme.muted}55`}`;
    renderSwitchTitleRow.style.color = theme.foreground;
    const renderLayers = renderSwitchTitleRow.querySelector('svg');
    if (renderLayers) renderLayers.style.color = theme.warning;
    renderSwitchSubEl.style.color = theme.secondary;
    renderSwitchSubEl.textContent = `~/.pocketbridge/render.sock · ${renderDispatcher ? 'LISTENING' : 'STOPPED'}`;
    renderBtnEl.setAttribute('aria-checked', renderDispatcher ? 'true' : 'false');
    renderBtnEl.style.backgroundColor = renderDispatcher
      ? theme.accent
      : theme.background;
    renderKnobEl.style.transform = renderDispatcher
      ? 'translateX(20px)'
      : 'translateX(0px)';

    // Active View Pane
    paneEl.style.backgroundColor = theme.panel;
    paneEl.style.border = `1px solid ${theme.muted}44`;
    panePurposeEl.style.color = theme.secondary;
    panePurposeEl.textContent = screen.purpose;

    const lineNodes = screen.lines.map((line) =>
      createEl(
        'div',
        {
          className: 'mono',
          style: {
            display: 'flex',
            flexWrap: 'wrap',
            justifyContent: 'space-between',
            gap: '6px 12px',
            padding: '7px 10px',
            borderRadius: '8px',
            backgroundColor: theme.background,
            fontSize: '0.77rem',
            minWidth: '0',
          },
        },
        [
          createEl('span', {
            style: { color: theme.muted, fontWeight: '600' },
            textContent: line.label,
          }),
          createEl('span', {
            className: 'pb-wrap-anywhere',
            style: { color: resolveToneColor(line.tone, theme) },
            textContent: line.value,
          }),
        ],
      ),
    );

    if (screen.key === '1') {
      lineNodes.push(
        createEl(
          'div',
          {
            className: 'mono',
            style: {
              display: 'flex',
              flexWrap: 'wrap',
              justifyContent: 'space-between',
              gap: '6px 12px',
              padding: '7px 10px',
              borderRadius: '8px',
              backgroundColor: theme.background,
              fontSize: '0.77rem',
              minWidth: '0',
            },
          },
          [
            createEl('span', {
              style: { color: theme.muted, fontWeight: '600' },
              textContent: 'LIVE DISPATCH STATE',
            }),
            createEl('span', {
              className: 'pb-wrap-anywhere',
              style: { color: theme.accent },
              textContent: `Ollama :11434 ${llmAutoSplit ? 'ON' : 'OFF'} · render.sock ${renderDispatcher ? 'ACTIVE (0600)' : 'IDLE'}`,
            }),
          ],
        ),
      );
    }

    paneLinesEl.replaceChildren(...lineNodes);

    paneShortcutsEl.style.borderTop = `1px solid ${theme.muted}40`;
    paneShortcutsEl.replaceChildren(
      ...screen.shortcuts.map((sc) =>
        createEl('span', {
          className: 'mono',
          style: {
            fontSize: '0.72rem',
            padding: '3px 8px',
            borderRadius: '6px',
            backgroundColor: theme.background,
            color: theme.secondary,
            border: `1px solid ${theme.muted}44`,
          },
          textContent: sc,
        }),
      ),
    );
  }

  function syncCliCopyState() {
    const cmd = getActiveCommand();
    const isCopied = copiedId === cmd.id;
    cliCopyBtnEl.style.background = isCopied
      ? 'rgba(52, 211, 153, 0.2)'
      : 'rgba(255, 255, 255, 0.08)';
    cliCopyBtnEl.style.color = isCopied ? 'var(--pb-emerald-on-dark)' : '#FFFFFF';
    cliCopyBtnEl.replaceChildren(
      svgIconEl(isCopied ? 'check' : 'copy', { size: 13 }),
      createEl('span', { textContent: isCopied ? 'Copied' : 'Copy' }),
    );
    cliLiveEl.replaceChildren(
      isCopied
        ? createEl('span', {
            className: 'mono',
            style: { fontSize: '0.74rem', color: 'var(--pb-emerald-on-dark)' },
            textContent: 'Copied command to clipboard.',
          })
        : createEl('span', {
            className: 'mono pb-wrap-anywhere',
            style: { fontSize: '0.74rem', color: 'var(--pb-studio-ink-muted)' },
            textContent: `Flags: ${cmd.flags}`,
          }),
    );
  }

  function syncCliUI(updateVisibility) {
    const filtered = getFilteredCommands();
    const activeCmd = getActiveCommand();

    for (const [cat, btn] of cliCatButtons.entries()) {
      btn.setAttribute('aria-pressed', cliCategory === cat ? 'true' : 'false');
    }

    for (const cmd of CLI_COMMANDS) {
      const btn = cliPillButtons.get(cmd.id);
      if (!btn) continue;
      if (updateVisibility) {
        const visible = filtered.some((f) => f.id === cmd.id);
        btn.hidden = !visible;
        btn.style.display = visible ? '' : 'none';
      }
      btn.setAttribute('aria-pressed', cmd.id === activeCmd.id ? 'true' : 'false');
    }

    cliTitleEl.textContent = `pocketbridge ${activeCmd.name}`;
    cliCatBadgeEl.textContent = activeCmd.category;
    cliSummaryEl.textContent = activeCmd.summary;
    cliCodeEl.textContent = activeCmd.command;
    syncCliCopyState();
  }

  syncTuiUI();
  syncCliUI(true);

  return {
    destroy() {
      if (copyTimerId !== null) {
        window.clearTimeout(copyTimerId);
      }
    },
  };
}

function getPluginIconName(itemId) {
  switch (itemId) {
    case 'chunk-transform':
      return 'cpu';
    case 'distributed-rendering':
      return 'layers';
    case 'image-batch':
      return 'image';
    case 'data-analytics':
      return 'table2';
    case 'llm-llama':
      return 'brainCircuit';
    case 'ai-whisper':
      return 'audioWaveform';
    case 'browser-cdp':
      return 'globe';
    case 'media-ffmpeg':
      return 'film';
    case 'phone-cluster':
      return 'network';
    default:
      return 'cpu';
  }
}

export function mountPluginHubSection({ onInspectPlugin } = {}) {
  const sectionEl = document.getElementById(SECTION_IDS.plugins);
  if (!sectionEl) {
    return { destroy() {} };
  }

  let filter = 'all';

  const allEntries = [
    ...CORE_ENGINES.map((item) => ({ kind: 'core', item })),
    ...PLUGINS.map((item) => ({ kind: 'plugin', item })),
  ];

  const counts = {
    all: allEntries.length,
    core: CORE_ENGINES.length,
    tested: PLUGINS.filter((p) => p.status === 'HardwareTested').length,
    implemented: PLUGINS.filter((p) => p.status === 'Implemented').length,
  };

  const statusBadgeClass = (entry) => {
    if (entry.kind === 'core') return 'pb-badge pb-badge-accent';
    if (entry.item.status === 'HardwareTested') return 'pb-badge pb-badge-emerald';
    return 'pb-badge pb-badge-neutral';
  };

  const statusLabel = (entry) => {
    if (entry.kind === 'core') return 'Core Built-in';
    if (entry.item.status === 'HardwareTested') return 'Hardware Tested';
    return 'Implemented';
  };

  const filterTabs = [
    { key: 'all', label: `All (${counts.all})` },
    { key: 'core', label: `Core Built-in (${counts.core})` },
    { key: 'tested', label: `Hardware Tested (${counts.tested})` },
    { key: 'implemented', label: `Implemented (${counts.implemented})` },
  ];

  const filterButtons = new Map();
  const filtersEl = createEl(
    'div',
    {
      className: 'pb-plugins-filters',
      role: 'group',
      'aria-label': 'Filter engines and plugins',
    },
    filterTabs.map((tab) => {
      const btn = createEl('button', {
        type: 'button',
        'aria-pressed': filter === tab.key ? 'true' : 'false',
        className: 'pb-plugins-filter-btn',
        textContent: tab.label,
        onClick: () => {
          filter = tab.key;
          syncFilters();
        },
      });
      filterButtons.set(tab.key, btn);
      return btn;
    }),
  );

  const cardRefs = allEntries.map((entry) => {
    const item = entry.item;
    const versionText = `v${item.version}`;
    const licenseText = entry.kind === 'core' ? 'MIT · Core' : item.license;
    const hostTarget =
      entry.kind === 'core' ? item.hostBackend : item.hostEntrypoint;
    const workerTarget =
      entry.kind === 'core' ? item.workerBackend : item.workerEntrypoint;
    const ramFloor =
      entry.kind === 'core'
        ? 'Built-in binary'
        : `${item.minHostRamMb} MB / ${item.minWorkerRamMb} MB`;

    const btn = createEl(
      'button',
      {
        type: 'button',
        className: 'card pb-plugins-card-btn',
        'aria-label': `Inspect ${item.title} (${statusLabel(entry)})`,
        onClick: () => {
          if (typeof onInspectPlugin === 'function') {
            onInspectPlugin(item);
          }
        },
      },
      [
        createEl('div', { className: 'pb-card card-surface pb-plugins-surface' }, [
          createEl(
            'div',
            {
              style: {
                display: 'flex',
                flexDirection: 'column',
                gap: '14px',
                minWidth: '0',
              },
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
                  },
                },
                [
                  createEl('span', { className: 'pb-plugins-icon-wrap' }, [
                    svgIconEl(getPluginIconName(item.id), {
                      size: 20,
                      strokeWidth: 1.9,
                    }),
                  ]),
                  createEl(
                    'div',
                    {
                      style: {
                        display: 'flex',
                        alignItems: 'center',
                        gap: '6px',
                        flexWrap: 'wrap',
                      },
                    },
                    [
                      createEl('span', {
                        className: statusBadgeClass(entry),
                        textContent: statusLabel(entry),
                      }),
                      createEl('span', {
                        className: 'pb-badge pb-badge-neutral mono tabular',
                        textContent: versionText,
                      }),
                    ],
                  ),
                ],
              ),
              createEl('div', { style: { minWidth: '0' } }, [
                createEl(
                  'div',
                  {
                    style: {
                      display: 'flex',
                      alignItems: 'baseline',
                      justifyContent: 'space-between',
                      gap: '8px',
                      flexWrap: 'wrap',
                    },
                  },
                  [
                    createEl('h3', {
                      style: { fontSize: '1.16rem', lineHeight: '1.25' },
                      textContent: item.title,
                    }),
                    createEl('span', {
                      className: 'mono',
                      style: { fontSize: '0.75rem', color: 'var(--pb-ink-muted)' },
                      textContent: licenseText,
                    }),
                  ],
                ),
                createEl('p', {
                  style: {
                    marginTop: '6px',
                    fontSize: '0.9rem',
                    lineHeight: '1.5',
                    color: 'var(--pb-ink-secondary)',
                  },
                  textContent: item.subtitle,
                }),
              ]),
            ],
          ),
          createEl(
            'div',
            {
              style: {
                display: 'flex',
                flexDirection: 'column',
                gap: '12px',
                minWidth: '0',
              },
            },
            [
              createEl('div', { className: 'pb-plugins-meta' }, [
                createEl('div', { style: { minWidth: '0' } }, [
                  createEl('div', {
                    style: {
                      fontSize: '0.7rem',
                      fontWeight: '600',
                      textTransform: 'uppercase',
                      letterSpacing: '0.04em',
                      color: 'var(--pb-ink-muted)',
                    },
                    textContent: 'Host -> Worker',
                  }),
                  createEl('div', {
                    className: 'mono pb-wrap-anywhere',
                    style: {
                      marginTop: '3px',
                      fontSize: '0.76rem',
                      color: 'var(--pb-ink)',
                    },
                    textContent: `${hostTarget} -> ${workerTarget}`,
                  }),
                ]),
                createEl('div', { style: { minWidth: '0' } }, [
                  createEl('div', {
                    style: {
                      fontSize: '0.7rem',
                      fontWeight: '600',
                      textTransform: 'uppercase',
                      letterSpacing: '0.04em',
                      color: 'var(--pb-ink-muted)',
                    },
                    textContent: 'RAM Minimums',
                  }),
                  createEl('div', {
                    className: 'mono tabular pb-wrap-anywhere',
                    style: {
                      marginTop: '3px',
                      fontSize: '0.76rem',
                      color: 'var(--pb-ink)',
                    },
                    textContent: ramFloor,
                  }),
                ]),
              ]),
              createEl(
                'div',
                {
                  style: {
                    display: 'flex',
                    alignItems: 'center',
                    justifyContent: 'space-between',
                    gap: '8px',
                  },
                },
                [
                  createEl('span', {
                    className: 'mono pb-wrap-anywhere',
                    style: { fontSize: '0.75rem', color: 'var(--pb-ink-muted)' },
                    textContent: item.adapterId,
                  }),
                  createEl(
                    'span',
                    {
                      style: {
                        display: 'inline-flex',
                        alignItems: 'center',
                        gap: '4px',
                        fontSize: '0.84rem',
                        fontWeight: '600',
                        color: 'var(--pb-accent)',
                        flexShrink: '0',
                      },
                    },
                    [
                      createEl('span', { textContent: 'Inspect' }),
                      svgIconEl('arrowUpRight', { size: 15 }),
                    ],
                  ),
                ],
              ),
            ],
          ),
        ]),
      ],
    );

    return { entry, btn };
  });

  const bentoEl = createEl(
    'div',
    { className: 'pb-plugins-bento' },
    cardRefs.map((r) => r.btn),
  );

  const headerEl = createEl('div', { className: 'pb-section-header' }, [
    createEl('div', { style: { minWidth: '0' } }, [
      createEl(
        'h2',
        {
          id: 'plugin-hub-heading',
          className: 'pb-section-title',
          'data-reveal': 'mask',
        },
        [
          'Core engines & plugin hub. ',
          createEl('span', {
            className: 'pb-section-title-accent',
            textContent: 'SHA-256 synced over the link.',
          }),
        ],
      ),
    ]),
    createEl(
      'p',
      { className: 'pb-section-subtitle', 'data-reveal': 'item' },
      [
        'Two built-in execution engines and seven bundled ',
        createEl('code', { className: 'mono', textContent: '1.0.0' }),
        ' catalog plugins with explicit RAM floors, sanitized adapter IDs, and verified ',
        createEl('code', { className: 'mono', textContent: 'payload.bin' }),
        ' manifests. Click any card to inspect full manifest specs.',
      ],
    ),
  ]);

  sectionEl.replaceChildren(
    createEl('div', { className: 'pb-container' }, [
      headerEl,
      filtersEl,
      bentoEl,
    ]),
  );

  function matchesFilter(entry) {
    if (filter === 'all') return true;
    if (filter === 'core') return entry.kind === 'core';
    if (filter === 'tested') {
      return entry.kind === 'plugin' && entry.item.status === 'HardwareTested';
    }
    return entry.kind === 'plugin' && entry.item.status === 'Implemented';
  }

  function syncFilters() {
    for (const [key, btn] of filterButtons.entries()) {
      btn.setAttribute('aria-pressed', filter === key ? 'true' : 'false');
    }
    for (const { entry, btn } of cardRefs) {
      const visible = matchesFilter(entry);
      btn.hidden = !visible;
      btn.style.display = visible ? 'flex' : 'none';
    }
  }

  syncFilters();

  return { destroy() {} };
}

export function mountBenchmarkCompare() {
  const sectionEl = document.getElementById(SECTION_IDS.benchmarks);
  if (!sectionEl) {
    return { destroy() {} };
  }

  let selectedId = 'llama-3b';
  const maxPromptEval = Math.max(...BENCHMARK_MODELS.map((m) => m.promptEvalTokSec));
  const maxGenSpeed = Math.max(...BENCHMARK_MODELS.map((m) => m.generationTokSec));

  const getSelectedModel = () =>
    BENCHMARK_MODELS.find((m) => m.id === selectedId) || BENCHMARK_MODELS[0];

  const headerEl = createEl('div', { className: 'pb-section-header' }, [
    createEl('div', { style: { minWidth: '0' } }, [
      createEl(
        'h2',
        {
          id: 'benchmark-compare-heading',
          className: 'pb-section-title',
          'data-reveal': 'mask',
        },
        [
          'Verified split-inference telemetry. ',
          createEl('span', {
            className: 'pb-section-title-accent',
            textContent: 'Measured on real silicon.',
          }),
        ],
      ),
    ]),
    createEl(
      'p',
      { className: 'pb-section-subtitle', 'data-reveal': 'item' },
      [
        'Compare GGUF transformer layer splits, non-LMK Android RAM budgets, prompt evaluation, and token generation speeds recorded in ',
        createEl('code', { className: 'mono', textContent: 'AUDIT_REPORT_3B.md' }),
        ' and ',
        createEl('code', { className: 'mono', textContent: 'AUDIT_REPORT_7B.md' }),
        '.',
      ],
    ),
  ]);

  const tabRefs = new Map();
  const tabsEl = createEl(
    'div',
    {
      className: 'pb-bench-tabs',
      role: 'tablist',
      'aria-label': 'GGUF benchmark models',
    },
    BENCHMARK_MODELS.map((m) => {
      const badgeEl = createEl('span', {
        className: 'mono tabular',
        style: {
          fontSize: '0.76rem',
          padding: '2px 8px',
          borderRadius: '9999px',
        },
        textContent: `${m.sizeGb.toFixed(2)} GB · ${m.totalLayers}L`,
      });
      const btn = createEl(
        'button',
        {
          type: 'button',
          role: 'tab',
          'aria-selected': m.id === selectedId ? 'true' : 'false',
          className: 'pb-bench-tab',
          onClick: () => {
            selectedId = m.id;
            syncModel();
          },
        },
        [createEl('span', { textContent: m.shortName }), badgeEl],
      );
      tabRefs.set(m.id, { btn, badgeEl });
      return btn;
    }),
  );

  // Left Panel refs
  const modelNameEl = createEl('h3', {
    className: 'pb-wrap-anywhere',
    style: { fontSize: '1.22rem' },
  });
  const modelSubEl = createEl('p', {
    className: 'mono pb-wrap-anywhere',
    style: { fontSize: '0.78rem', color: 'var(--pb-ink-muted)', marginTop: '4px' },
  });
  const auditSourceEl = createEl('span', {
    className: 'pb-badge pb-badge-emerald mono',
  });

  const hostLayerSpanEl = createEl('span', {
    style: { display: 'inline-flex', alignItems: 'center', gap: '6px' },
  });
  const phoneLayerSpanEl = createEl('span', {
    style: { display: 'inline-flex', alignItems: 'center', gap: '6px' },
  });
  const hostLayerBarEl = createEl('div', {
    className: 'pb-bench-bar-fill',
    style: { backgroundColor: 'var(--pb-accent)' },
  });
  const phoneLayerBarEl = createEl('div', {
    className: 'pb-bench-bar-fill',
    style: { backgroundColor: 'var(--pb-emerald)' },
  });
  const hostLayersLabelEl = createEl('span');
  const phoneLayersLabelEl = createEl('span');

  const hostRamTextEl = createEl('span', {
    className: 'mono tabular',
    style: { fontWeight: '600' },
  });
  const hostRamBarEl = createEl('div', {
    className: 'pb-bench-bar-fill',
    style: { backgroundColor: 'var(--pb-accent)' },
  });

  const phoneBudgetLabelEl = createEl('span', {
    style: { color: 'var(--pb-ink-secondary)', fontWeight: '500' },
  });
  const phoneRamTextEl = createEl('span', {
    className: 'mono tabular',
    style: { fontWeight: '600', color: 'var(--pb-emerald)' },
  });
  const phoneRamBarEl = createEl('div', {
    className: 'pb-bench-bar-fill',
    style: { backgroundColor: 'var(--pb-emerald)' },
  });
  const phoneHeadroomMarkerEl = createEl('div', {
    'aria-hidden': 'true',
    style: {
      position: 'absolute',
      top: '0',
      bottom: '0',
      width: '2px',
      backgroundColor: 'var(--pb-ink)',
      opacity: '0.45',
    },
  });

  const leftPanelEl = createEl(
    'div',
    { className: 'pb-card pb-bench-panel', 'data-reveal': 'item' },
    [
      createEl(
        'div',
        {
          style: {
            display: 'flex',
            flexWrap: 'wrap',
            alignItems: 'center',
            justifyContent: 'space-between',
            gap: '10px',
            minWidth: '0',
          },
        },
        [
          createEl('div', { style: { minWidth: '0' } }, [
            modelNameEl,
            modelSubEl,
          ]),
          auditSourceEl,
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
        [
          createEl(
            'div',
            {
              style: {
                display: 'flex',
                flexWrap: 'wrap',
                justifyContent: 'space-between',
                gap: '8px',
                fontSize: '0.84rem',
                fontWeight: '600',
              },
            },
            [hostLayerSpanEl, phoneLayerSpanEl],
          ),
          createEl(
            'div',
            {
              className: 'pb-bench-bar-track',
              'aria-label': 'Host versus Phone layer split',
            },
            [hostLayerBarEl, phoneLayerBarEl],
          ),
          createEl(
            'div',
            {
              className: 'mono pb-wrap-anywhere',
              style: {
                display: 'flex',
                flexWrap: 'wrap',
                justifyContent: 'space-between',
                gap: '6px 12px',
                fontSize: '0.76rem',
                color: 'var(--pb-ink-secondary)',
              },
            },
            [hostLayersLabelEl, phoneLayersLabelEl],
          ),
        ],
      ),
      createEl(
        'div',
        {
          style: {
            display: 'flex',
            flexDirection: 'column',
            gap: '14px',
            minWidth: '0',
          },
        },
        [
          createEl(
            'div',
            {
              style: { display: 'flex', alignItems: 'center', gap: '8px', fontWeight: '600' },
            },
            [
              svgIconEl('memoryStick', {
                size: 16,
                style: 'color: var(--pb-accent)',
              }),
              createEl('span', {
                style: { fontSize: '0.94rem' },
                textContent: 'Memory Footprint vs Safe Headroom',
              }),
            ],
          ),
          createEl(
            'div',
            { style: { display: 'flex', flexDirection: 'column', gap: '6px' } },
            [
              createEl(
                'div',
                {
                  style: {
                    display: 'flex',
                    flexWrap: 'wrap',
                    justifyContent: 'space-between',
                    gap: '8px',
                    fontSize: '0.84rem',
                  },
                },
                [
                  createEl('span', {
                    style: { color: 'var(--pb-ink-secondary)', fontWeight: '500' },
                    textContent: 'Linux Host RAM',
                  }),
                  hostRamTextEl,
                ],
              ),
              createEl('div', { className: 'pb-bench-bar-track' }, [hostRamBarEl]),
            ],
          ),
          createEl(
            'div',
            { style: { display: 'flex', flexDirection: 'column', gap: '6px' } },
            [
              createEl(
                'div',
                {
                  style: {
                    display: 'flex',
                    flexWrap: 'wrap',
                    justifyContent: 'space-between',
                    gap: '8px',
                    fontSize: '0.84rem',
                  },
                },
                [phoneBudgetLabelEl, phoneRamTextEl],
              ),
              createEl(
                'div',
                {
                  className: 'pb-bench-bar-track',
                  style: { position: 'relative' },
                },
                [phoneRamBarEl, phoneHeadroomMarkerEl],
              ),
            ],
          ),
        ],
      ),
    ],
  );

  // Right Panel refs
  const promptValEl = createEl('div', {
    className: 'mono tabular',
    style: {
      fontSize: 'clamp(1.5rem, 2.5vw, 2rem)',
      fontWeight: '700',
      marginTop: '6px',
      color: 'var(--pb-ink)',
    },
  });
  const promptBarEl = createEl('div', {
    className: 'pb-bench-bar-fill',
    style: { backgroundColor: 'var(--pb-accent)' },
  });

  const genValEl = createEl('div', {
    className: 'mono tabular',
    style: {
      fontSize: 'clamp(1.5rem, 2.5vw, 2rem)',
      fontWeight: '700',
      marginTop: '6px',
      color: 'var(--pb-emerald)',
    },
  });
  const genBarEl = createEl('div', {
    className: 'pb-bench-bar-fill',
    style: { backgroundColor: 'var(--pb-emerald)' },
  });

  const graphReuseEl = createEl('div', {
    className: 'mono pb-wrap-anywhere',
    style: { fontSize: '0.84rem', fontWeight: '600', marginTop: '2px' },
  });
  const thermalNoteEl = createEl('div', {
    className: 'mono pb-wrap-anywhere',
    style: { fontSize: '0.84rem', fontWeight: '600', marginTop: '2px' },
  });
  const correctnessNoteEl = createEl('div', {
    className: 'pb-wrap-anywhere',
    style: { fontSize: '0.84rem', color: 'var(--pb-ink)', marginTop: '2px' },
  });

  const rightPanelEl = createEl(
    'div',
    { className: 'pb-card pb-bench-panel', 'data-reveal': 'item' },
    [
      createEl(
        'div',
        { style: { display: 'flex', alignItems: 'center', gap: '8px' } },
        [
          svgIconEl('activity', { size: 17, style: 'color: var(--pb-accent)' }),
          createEl('h3', {
            style: { fontSize: '1.08rem' },
            textContent: 'Throughput & Stability',
          }),
        ],
      ),
      createEl('div', { className: 'pb-bench-metrics-row' }, [
        createEl('div', { className: 'pb-bench-metric-tile' }, [
          createEl('div', {
            style: {
              fontSize: '0.78rem',
              color: 'var(--pb-ink-secondary)',
              fontWeight: '600',
            },
            textContent: 'Prompt Eval',
          }),
          promptValEl,
          createEl(
            'div',
            {
              className: 'pb-bench-bar-track',
              style: { height: '6px', marginTop: '10px' },
            },
            [promptBarEl],
          ),
        ]),
        createEl('div', { className: 'pb-bench-metric-tile' }, [
          createEl('div', {
            style: {
              fontSize: '0.78rem',
              color: 'var(--pb-ink-secondary)',
              fontWeight: '600',
            },
            textContent: 'Token Generation',
          }),
          genValEl,
          createEl(
            'div',
            {
              className: 'pb-bench-bar-track',
              style: { height: '6px', marginTop: '10px' },
            },
            [genBarEl],
          ),
        ]),
      ]),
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
        [
          createEl(
            'div',
            {
              style: {
                display: 'flex',
                alignItems: 'flex-start',
                gap: '10px',
                padding: '12px 14px',
                borderRadius: '12px',
                background: 'var(--pb-bg)',
                border: '1px solid var(--pb-hairline)',
              },
            },
            [
              svgIconEl('cpu', {
                size: 16,
                style: 'color: var(--pb-accent); margin-top: 2px; flex-shrink: 0;',
              }),
              createEl('div', { style: { minWidth: '0' } }, [
                createEl('div', {
                  style: {
                    fontSize: '0.78rem',
                    fontWeight: '600',
                    color: 'var(--pb-ink-secondary)',
                  },
                  textContent: 'GGML RPC Graph Reuse',
                }),
                graphReuseEl,
              ]),
            ],
          ),
          createEl(
            'div',
            {
              style: {
                display: 'flex',
                alignItems: 'flex-start',
                gap: '10px',
                padding: '12px 14px',
                borderRadius: '12px',
                background: 'var(--pb-bg)',
                border: '1px solid var(--pb-hairline)',
              },
            },
            [
              svgIconEl('flame', {
                size: 16,
                style: 'color: var(--pb-amber-signal); margin-top: 2px; flex-shrink: 0;',
              }),
              createEl('div', { style: { minWidth: '0' } }, [
                createEl('div', {
                  style: {
                    fontSize: '0.78rem',
                    fontWeight: '600',
                    color: 'var(--pb-ink-secondary)',
                  },
                  textContent: 'Passive Thermal Envelope',
                }),
                thermalNoteEl,
              ]),
            ],
          ),
          createEl(
            'div',
            {
              style: {
                display: 'flex',
                alignItems: 'flex-start',
                gap: '10px',
                padding: '12px 14px',
                borderRadius: '12px',
                background: 'var(--pb-emerald-tint)',
                border: '1px solid var(--pb-emerald-border)',
              },
            },
            [
              svgIconEl('checkCircle', {
                size: 16,
                style: 'color: var(--pb-emerald); margin-top: 2px; flex-shrink: 0;',
              }),
              createEl('div', { style: { minWidth: '0' } }, [
                createEl('div', {
                  style: {
                    fontSize: '0.78rem',
                    fontWeight: '600',
                    color: 'var(--pb-emerald)',
                  },
                  textContent: 'Correctness Verification',
                }),
                correctnessNoteEl,
              ]),
            ],
          ),
        ],
      ),
    ],
  );

  const testbedEl = createEl(
    'div',
    { className: 'pb-card pb-bench-testbed', 'data-reveal': 'item' },
    [
      createEl('div', { style: { minWidth: '0' } }, [
        createEl('div', {
          style: {
            fontSize: '0.74rem',
            fontWeight: '700',
            textTransform: 'uppercase',
            letterSpacing: '0.04em',
            color: 'var(--pb-ink-muted)',
          },
          textContent: 'Measured Host Hardware',
        }),
        createEl('p', {
          className: 'mono pb-wrap-anywhere',
          style: {
            fontSize: '0.82rem',
            marginTop: '4px',
            color: 'var(--pb-ink)',
          },
          textContent: BENCHMARK_TESTBED.host,
        }),
      ]),
      createEl('div', { style: { minWidth: '0' } }, [
        createEl('div', {
          style: {
            fontSize: '0.74rem',
            fontWeight: '700',
            textTransform: 'uppercase',
            letterSpacing: '0.04em',
            color: 'var(--pb-ink-muted)',
          },
          textContent: 'Measured Worker Hardware',
        }),
        createEl('p', {
          className: 'mono pb-wrap-anywhere',
          style: {
            fontSize: '0.82rem',
            marginTop: '4px',
            color: 'var(--pb-ink)',
          },
          textContent: BENCHMARK_TESTBED.worker,
        }),
      ]),
      createEl('p', {
        style: {
          gridColumn: '1 / -1',
          fontSize: '0.84rem',
          color: 'var(--pb-ink-secondary)',
          borderTop: '1px solid var(--pb-hairline)',
          paddingTop: '12px',
        },
        textContent: BENCHMARK_TESTBED.note,
      }),
    ],
  );

  sectionEl.replaceChildren(
    createEl('div', { className: 'pb-container' }, [
      headerEl,
      tabsEl,
      createEl('div', { className: 'pb-bench-grid' }, [
        leftPanelEl,
        rightPanelEl,
      ]),
      testbedEl,
    ]),
  );

  function syncModel() {
    const model = getSelectedModel();
    const hostLayerPct = Math.round((model.hostLayerCount / model.totalLayers) * 100);
    const phoneLayerPct = 100 - hostLayerPct;
    const maxRamScale = Math.max(
      model.phoneHeadroomMib,
      model.phoneRamMib,
      model.hostRamMib,
      2800,
    );
    const hostRamPct = Math.min(
      100,
      Math.round((model.hostRamMib / maxRamScale) * 100),
    );
    const phoneRamPct = Math.min(
      100,
      Math.round((model.phoneRamMib / maxRamScale) * 100),
    );
    const headroomPct = Math.min(
      100,
      Math.round((model.phoneHeadroomMib / maxRamScale) * 100),
    );

    for (const [id, ref] of tabRefs.entries()) {
      const selected = id === model.id;
      ref.btn.setAttribute('aria-selected', selected ? 'true' : 'false');
      ref.badgeEl.style.background = selected
        ? 'var(--pb-pill-active-tag-bg)'
        : 'var(--pb-bg)';
      ref.badgeEl.style.color = selected
        ? 'var(--pb-pill-active-ink)'
        : 'var(--pb-ink-secondary)';
    }

    modelNameEl.textContent = model.name;
    modelSubEl.textContent = `${model.filename} · ${model.sizeGb.toFixed(2)} GB · ${model.totalLayers} transformer blocks`;
    auditSourceEl.textContent = model.auditSource;

    hostLayerSpanEl.replaceChildren(
      svgIconEl('laptop', { size: 15, style: 'color: var(--pb-accent)' }),
      `Host (${model.hostLayerCount} layers)`,
    );
    phoneLayerSpanEl.replaceChildren(
      svgIconEl('smartphone', { size: 15, style: 'color: var(--pb-emerald)' }),
      `Phone (${model.phoneLayerCount} layers)`,
    );
    hostLayerBarEl.style.width = `${hostLayerPct}%`;
    phoneLayerBarEl.style.width = `${phoneLayerPct}%`;
    hostLayersLabelEl.textContent = model.hostLayersLabel;
    phoneLayersLabelEl.textContent = model.phoneLayersLabel;

    hostRamTextEl.textContent = `${model.hostRamMib.toLocaleString()} MiB${
      model.hostRepackMib
        ? ` (+${model.hostRepackMib.toLocaleString()} MiB repack)`
        : ''
    }`;
    hostRamBarEl.style.width = `${hostRamPct}%`;

    phoneBudgetLabelEl.textContent = `Android Worker RAM (Non-LMK Safe Budget: ${model.phoneHeadroomMib.toLocaleString()} MiB)`;
    phoneRamTextEl.textContent = `${model.phoneRamMib.toLocaleString()} MiB / ${model.phoneHeadroomMib.toLocaleString()} MiB`;
    phoneRamBarEl.style.width = `${phoneRamPct}%`;
    phoneHeadroomMarkerEl.style.left = `${headroomPct}%`;

    const promptText = model.promptEvalTokSec.toFixed(
      model.promptEvalTokSec % 1 === 0 ? 1 : 2,
    );
    promptValEl.replaceChildren(
      promptText,
      createEl('span', {
        style: {
          fontSize: '0.88rem',
          fontWeight: '500',
          marginLeft: '5px',
          color: 'var(--pb-ink-secondary)',
        },
        textContent: 'tok/s',
      }),
    );
    promptBarEl.style.width = `${Math.round((model.promptEvalTokSec / maxPromptEval) * 100)}%`;

    const genText = model.generationTokSec.toFixed(
      model.generationTokSec === 17.4 ? 1 : 2,
    );
    genValEl.replaceChildren(
      genText,
      createEl('span', {
        style: {
          fontSize: '0.88rem',
          fontWeight: '500',
          marginLeft: '5px',
          color: 'var(--pb-ink-secondary)',
        },
        textContent: 'tok/s',
      }),
    );
    genBarEl.style.width = `${Math.round((model.generationTokSec / maxGenSpeed) * 100)}%`;

    graphReuseEl.textContent = model.graphReuse;
    thermalNoteEl.textContent = model.thermalNote;
    correctnessNoteEl.textContent = model.correctnessNote;
  }

  syncModel();

  return { destroy() {} };
}

const TAB_FORMAT_TAGS = {
  tarball: '.tar.gz',
  deb: '.deb',
  arch: 'PKGBUILD',
  apk: '.apk',
  source: 'Source',
};

const DIST_MANIFEST_SUMMARY = [
  { name: 'pocketbridge-v1.0.0-linux-x86_64.tar.gz', size: '6.56 MB' },
  { name: 'pocketbridge_1.0.0_amd64.deb', size: '6.56 MB' },
  { name: 'llama-rpc-linux-x86_64.tar.gz', size: '10.94 MB' },
  { name: 'pocketbridge-worker-v1.0.0-release.apk', size: '7.96 MB' },
];

function getInstallMethodIconName(methodId) {
  switch (methodId) {
    case 'tarball':
      return 'fileArchive';
    case 'deb':
      return 'package';
    case 'arch':
      return 'terminal';
    case 'apk':
      return 'smartphone';
    case 'source':
      return 'wrench';
    default:
      return 'package';
  }
}

export function mountInstallStrip() {
  const sectionEl = document.getElementById(SECTION_IDS.install);
  if (!sectionEl) {
    return { destroy() {} };
  }

  let activeId = 'tarball';
  let copiedTarget = null;
  let copyTimerId = null;

  const getActiveMethod = () =>
    INSTALL_METHODS.find((m) => m.id === activeId) || INSTALL_METHODS[0];

  const headerEl = createEl('div', { className: 'pb-section-header' }, [
    createEl('div', { style: { minWidth: '0' } }, [
      createEl(
        'h2',
        {
          id: 'install-strip-heading',
          className: 'pb-section-title',
          'data-reveal': 'mask',
        },
        [
          'Install in minutes. ',
          createEl('span', {
            className: 'pb-section-title-accent',
            textContent: 'Verify every SHA-256 byte.',
          }),
        ],
      ),
    ]),
    createEl('p', {
      className: 'pb-section-subtitle',
      'data-reveal': 'item',
      textContent:
        'End users deploy prebuilt Linux packages and the signed Android APK with zero Rust or Android SDK dependencies. Developers can build and verify every artifact from source.',
    }),
  ]);

  const tabButtons = new Map();
  const tabsEl = createEl(
    'div',
    {
      className: 'pb-install-tabs',
      role: 'tablist',
      'aria-label': 'Installation methods',
    },
    INSTALL_METHODS.map((method) => {
      const btn = createEl(
        'button',
        {
          type: 'button',
          role: 'tab',
          'aria-selected': method.id === activeId ? 'true' : 'false',
          className: 'pb-install-tab',
          onClick: () => {
            activeId = method.id;
            copiedTarget = null;
            syncMethod();
          },
        },
        [
          svgIconEl(getInstallMethodIconName(method.id), {
            size: 16,
            strokeWidth: 2,
          }),
          createEl('span', { textContent: method.label }),
          createEl('span', {
            className: 'pb-install-tab-tag',
            textContent: TAB_FORMAT_TAGS[method.id] || '',
          }),
        ],
      );
      tabButtons.set(method.id, btn);
      return btn;
    }),
  );

  // Left panel refs
  const methodTitleEl = createEl('h3', {
    style: { fontSize: '1.22rem', lineHeight: '1.2' },
  });
  const methodBadgeEl = createEl('span');
  const methodSummaryEl = createEl('p', {
    style: {
      fontSize: '0.95rem',
      lineHeight: '1.55',
      color: 'var(--pb-ink-secondary)',
    },
  });
  const methodPlatformEl = createEl('span', { className: 'pb-install-kv-value' });
  const methodArtifactEl = createEl('span', { className: 'pb-install-kv-value' });
  const commandsCodeEl = createEl('code');
  const commandsCopyBtn = createEl('button', {
    type: 'button',
    className: 'pb-install-copy-btn',
  });
  const noteStrongEl = createEl('strong', { style: { color: 'var(--pb-ink)' } });
  const noteTextEl = createEl('span');

  // Right panel refs
  const verifyCodeEl = createEl('code');
  const verifyCopyBtn = createEl('button', {
    type: 'button',
    className: 'pb-install-copy-btn',
  });
  const digestHeaderEl = createEl('div', {
    style: {
      fontSize: '0.72rem',
      fontWeight: '700',
      textTransform: 'uppercase',
      letterSpacing: '0.04em',
      color: 'var(--pb-ink-muted)',
      marginBottom: '4px',
    },
  });
  const digestCodeEl = createEl('code', {
    className: 'mono pb-wrap-anywhere',
    style: { fontSize: '0.78rem', color: 'var(--pb-ink)' },
  });
  const digestBoxEl = createEl('div', { className: 'pb-install-note-strip' }, [
    digestHeaderEl,
    digestCodeEl,
  ]);
  const liveRegionEl = createEl('span', {
    className: 'pb-sr-only',
    'aria-live': 'polite',
  });

  function updateCopyBtn(btn, isCopied) {
    btn.className = `pb-install-copy-btn ${isCopied ? 'is-copied' : ''}`;
    btn.replaceChildren(
      svgIconEl(isCopied ? 'check' : 'copy', {
        size: 13,
        strokeWidth: isCopied ? 2.2 : 2,
      }),
      createEl('span', { textContent: isCopied ? 'Copied' : 'Copy' }),
    );
  }

  async function triggerCopy(target, text) {
    await copyTextToClipboard(text);
    copiedTarget = target;
    syncCopyStates();
    if (copyTimerId !== null) {
      window.clearTimeout(copyTimerId);
    }
    copyTimerId = window.setTimeout(() => {
      copiedTarget = null;
      syncCopyStates();
    }, 2000);
  }

  commandsCopyBtn.addEventListener('click', () => {
    const method = getActiveMethod();
    triggerCopy('commands', method.commands.join('\n'));
  });

  verifyCopyBtn.addEventListener('click', () => {
    const method = getActiveMethod();
    const verifySnippet = method.sha256
      ? `sha256sum -c SHA256SUMS\n# Expected ${method.artifact || method.label}:\n# ${method.sha256}`
      : 'sha256sum -c SHA256SUMS';
    triggerCopy('verify', verifySnippet);
  });

  const leftPanelEl = createEl(
    'div',
    { className: 'pb-card pb-install-panel', 'data-reveal': 'item' },
    [
      createEl(
        'div',
        {
          style: {
            display: 'flex',
            flexDirection: 'column',
            gap: '16px',
            minWidth: '0',
          },
        },
        [
          createEl('div', { className: 'pb-install-meta-row' }, [
            createEl(
              'div',
              {
                style: {
                  display: 'flex',
                  alignItems: 'center',
                  gap: '10px',
                  minWidth: '0',
                },
              },
              [
                svgIconEl('download', {
                  size: 18,
                  style: 'color: var(--pb-accent); flex-shrink: 0;',
                }),
                methodTitleEl,
              ],
            ),
            methodBadgeEl,
          ]),
          methodSummaryEl,
          createEl('div', { className: 'pb-install-kv-grid' }, [
            createEl('div', { className: 'pb-install-kv' }, [
              createEl('span', {
                className: 'pb-install-kv-label',
                textContent: 'Target Platform',
              }),
              methodPlatformEl,
            ]),
            createEl('div', { className: 'pb-install-kv' }, [
              createEl('span', {
                className: 'pb-install-kv-label',
                textContent: 'Release Artifact',
              }),
              methodArtifactEl,
            ]),
          ]),
          createEl('div', { className: 'pb-install-terminal' }, [
            createEl('div', { className: 'pb-install-term-head' }, [
              createEl('span', {
                className: 'mono',
                style: {
                  fontSize: '0.74rem',
                  color: 'var(--pb-studio-ink-muted)',
                },
                textContent: 'INSTALL & SETUP COMMANDS',
              }),
              commandsCopyBtn,
            ]),
            createEl(
              'pre',
              {
                className: 'pb-code-block',
                style: { margin: '0', color: 'var(--pb-studio-ink)' },
              },
              [commandsCodeEl],
            ),
          ]),
        ],
      ),
      createEl('div', { className: 'pb-install-note-strip' }, [
        noteStrongEl,
        noteTextEl,
      ]),
    ],
  );

  const rightPanelEl = createEl(
    'div',
    { className: 'pb-card pb-install-panel', 'data-reveal': 'item' },
    [
      createEl(
        'div',
        {
          style: {
            display: 'flex',
            flexDirection: 'column',
            gap: '16px',
            minWidth: '0',
          },
        },
        [
          createEl('div', { className: 'pb-install-meta-row' }, [
            createEl(
              'div',
              {
                style: {
                  display: 'flex',
                  alignItems: 'center',
                  gap: '8px',
                  minWidth: '0',
                },
              },
              [
                svgIconEl('shieldCheck', {
                  size: 18,
                  style: 'color: var(--pb-emerald); flex-shrink: 0;',
                }),
                createEl('h3', {
                  style: { fontSize: '1.1rem', lineHeight: '1.25' },
                  textContent: 'SHA256SUMS Verification',
                }),
              ],
            ),
            createEl('span', {
              className: 'pb-badge pb-badge-neutral mono',
              textContent: 'v1.0.0 · dist/',
            }),
          ]),
          createEl('div', { className: 'pb-install-terminal' }, [
            createEl('div', { className: 'pb-install-term-head' }, [
              createEl('span', {
                className: 'mono',
                style: {
                  fontSize: '0.74rem',
                  color: 'var(--pb-studio-ink-muted)',
                },
                textContent: 'CHECKSUM VERIFICATION',
              }),
              verifyCopyBtn,
            ]),
            createEl(
              'pre',
              {
                className: 'pb-code-block',
                style: { margin: '0', color: 'var(--pb-emerald-on-dark)' },
              },
              [verifyCodeEl],
            ),
          ]),
          digestBoxEl,
          createEl(
            'div',
            {
              style: {
                display: 'flex',
                flexDirection: 'column',
                gap: '8px',
                minWidth: '0',
              },
            },
            [
              createEl('div', {
                style: {
                  fontSize: '0.74rem',
                  fontWeight: '700',
                  textTransform: 'uppercase',
                  letterSpacing: '0.04em',
                  color: 'var(--pb-ink-muted)',
                },
                textContent: 'Release Artifacts (dist/)',
              }),
              createEl(
                'div',
                { className: 'pb-install-dist-list' },
                DIST_MANIFEST_SUMMARY.map((item) =>
                  createEl('div', { className: 'pb-install-dist-row' }, [
                    createEl('span', {
                      className: 'mono pb-wrap-anywhere',
                      style: { fontSize: '0.76rem', color: 'var(--pb-ink)' },
                      textContent: item.name,
                    }),
                    createEl('span', {
                      className: 'mono tabular',
                      style: {
                        fontSize: '0.74rem',
                        fontWeight: '600',
                        color: 'var(--pb-ink-secondary)',
                        flexShrink: '0',
                      },
                      textContent: item.size,
                    }),
                  ]),
                ),
              ),
            ],
          ),
        ],
      ),
      liveRegionEl,
    ],
  );

  const boundariesEl = createEl(
    'div',
    {
      className: 'pb-boundaries-block',
      'aria-labelledby': 'boundaries-heading',
    },
    [
      createEl('div', { className: 'pb-boundaries-head' }, [
        createEl(
          'h3',
          { id: 'boundaries-heading', className: 'pb-boundaries-title' },
          [
            'Technical boundaries. ',
            createEl('span', {
              className: 'pb-section-title-accent',
              textContent: 'Honest system constraints.',
            }),
          ],
        ),
        createEl('span', {
          className: 'pb-badge pb-badge-amber',
          textContent: 'Explicit Architectural Limits',
        }),
      ]),
      createEl(
        'div',
        { className: 'pb-boundaries-grid' },
        BOUNDARIES.map((boundary) =>
          createEl(
            'article',
            { className: 'pb-card pb-boundary-card', 'data-reveal': 'item' },
            [
              createEl('div', { className: 'pb-boundary-icon-row' }, [
                createEl('span', { className: 'pb-boundary-icon' }, [
                  svgIconEl('alertTriangle', { size: 18, strokeWidth: 2 }),
                ]),
                createEl('span', {
                  className: 'pb-badge pb-badge-neutral',
                  textContent: 'Boundary',
                }),
              ]),
              createEl('h4', {
                style: { fontSize: '1.08rem', lineHeight: '1.25' },
                textContent: boundary.title,
              }),
              createEl('p', {
                style: {
                  fontSize: '0.9rem',
                  fontWeight: '600',
                  color: 'var(--pb-ink)',
                },
                textContent: boundary.summary,
              }),
              createEl('p', {
                className: 'pb-wrap-anywhere',
                style: {
                  fontSize: '0.86rem',
                  lineHeight: '1.55',
                  color: 'var(--pb-ink-secondary)',
                },
                textContent: boundary.detail,
              }),
            ],
          ),
        ),
      ),
    ],
  );

  sectionEl.replaceChildren(
    createEl('div', { className: 'pb-container' }, [
      headerEl,
      tabsEl,
      createEl('div', { className: 'pb-install-stage' }, [
        leftPanelEl,
        rightPanelEl,
      ]),
      boundariesEl,
    ]),
  );

  function syncCopyStates() {
    updateCopyBtn(commandsCopyBtn, copiedTarget === 'commands');
    updateCopyBtn(verifyCopyBtn, copiedTarget === 'verify');
    liveRegionEl.textContent = copiedTarget
      ? 'Verification or install snippet copied to clipboard.'
      : '';
  }

  function syncMethod() {
    const method = getActiveMethod();
    const isSource = method.id === 'source';

    for (const [id, btn] of tabButtons.entries()) {
      btn.setAttribute('aria-selected', id === method.id ? 'true' : 'false');
    }

    methodTitleEl.textContent = method.label;
    methodBadgeEl.className = `pb-badge ${isSource ? 'pb-badge-accent' : 'pb-badge-emerald'}`;
    methodBadgeEl.textContent = isSource
      ? 'Developer Source Build'
      : 'Zero Dev Tools Required';
    methodSummaryEl.textContent = method.summary;
    methodPlatformEl.textContent = method.platform;
    methodArtifactEl.textContent = `${method.artifact || 'dist/'}${method.size ? ` (${method.size})` : ''}`;

    commandsCodeEl.textContent = method.commands.join('\n');
    noteStrongEl.textContent = isSource
      ? 'Build Toolchain Note: '
      : 'Runtime & Provisioning Note: ';
    noteTextEl.textContent = method.notes;

    const verifySnippet = method.sha256
      ? `sha256sum -c SHA256SUMS\n# Expected ${method.artifact || method.label}:\n# ${method.sha256}`
      : 'sha256sum -c SHA256SUMS';
    verifyCodeEl.textContent = verifySnippet;

    if (method.sha256) {
      digestBoxEl.hidden = false;
      digestBoxEl.style.display = '';
      digestHeaderEl.textContent = `Verified Artifact Digest (${method.artifact})`;
      digestCodeEl.textContent = method.sha256;
    } else {
      digestBoxEl.hidden = true;
      digestBoxEl.style.display = 'none';
    }

    syncCopyStates();
  }

  syncMethod();

  return {
    destroy() {
      if (copyTimerId !== null) {
        window.clearTimeout(copyTimerId);
      }
    },
  };
}

const SYSTEM_REQUIREMENTS = [
  {
    icon: 'laptop',
    label: 'Linux Host',
    value: 'x86_64 / arm64 · Non-root udev AOA 2.0 or mDNS LAN',
  },
  {
    icon: 'smartphone',
    label: 'Android Worker',
    value: 'Android 8.0+ (API 26+) · arm64-v8a · Zero ADB',
  },
  {
    icon: 'cpu',
    label: 'Wire & Security',
    value: 'protocol_version = 2 · HMAC-SHA256 · 4 MB Envelope',
  },
  {
    icon: 'shieldCheck',
    label: 'Release & License',
    value: 'PocketBridge v1.0.0 · MIT License · Vijaygovind Biju',
  },
];

export function mountSpecsFooter({ onNavigate } = {}) {
  const footerEl = document.getElementById(SECTION_IDS.specs);
  if (!footerEl) return;

  const handleAnchorClick = (event, href) => {
    if (typeof onNavigate === 'function' && href.startsWith('#')) {
      event.preventDefault();
      onNavigate(href.slice(1));
    }
  };

  const headingWrap = createEl('div', { style: { marginBottom: '20px' } }, [
    createEl('h2', {
      id: 'specs-footer-heading',
      style: {
        fontSize: 'clamp(1.35rem, 2.2vw, 1.75rem)',
        lineHeight: '1.15',
        letterSpacing: '-0.025em',
      },
      textContent: 'System specifications & directory.',
    }),
  ]);

  const reqsEl = createEl(
    'div',
    {
      className: 'pb-footer-reqs',
      'aria-label': 'System requirements summary',
    },
    SYSTEM_REQUIREMENTS.map((req) =>
      createEl('div', { className: 'pb-footer-req-cell' }, [
        createEl('span', { className: 'pb-footer-req-label' }, [
          createEl(
            'span',
            { style: { color: 'var(--pb-accent)', display: 'inline-flex' } },
            [svgIconEl(req.icon, { size: 16, strokeWidth: 1.9 })],
          ),
          createEl('span', { textContent: req.label }),
        ]),
        createEl('span', {
          className: 'pb-footer-req-val',
          textContent: req.value,
        }),
      ]),
    ),
  );

  const directoryEl = createEl('div', { className: 'pb-footer-directory' }, [
    createEl('div', { style: { minWidth: '0' } }, [
      createEl('div', {
        className: 'pb-footer-brand-title',
        textContent: 'PocketBridge v1.0.0',
      }),
      createEl('p', {
        className: 'pb-footer-brand-copy',
        textContent:
          'Zero-ADB wired USB AOA 2.0 and authenticated mDNS LAN compute offloading engine for Linux hosts and Android 8.0+ workers. Built with Rust, Kotlin, C++20 NEON, and llama.cpp GGML RPC.',
      }),
      createEl('div', {
        className: 'mono pb-wrap-anywhere',
        style: {
          marginTop: '12px',
          fontSize: '0.75rem',
          color: 'var(--pb-ink-muted)',
        },
        textContent: 'Repo modules: host/ · worker-android/ · plugins/ · packaging/ · dist/',
      }),
    ]),
    ...FOOTER_COLUMNS.map((col) =>
      createEl('div', { style: { minWidth: '0' } }, [
        createEl('h3', {
          className: 'pb-footer-col-title',
          textContent: col.heading,
        }),
        createEl(
          'ul',
          { className: 'pb-footer-col-list' },
          col.links.map((link) =>
            createEl('li', {}, [
              createEl('a', {
                href: link.href,
                className: 'pb-footer-link',
                textContent: link.label,
                onClick: (e) => handleAnchorClick(e, link.href),
              }),
            ]),
          ),
        ),
      ]),
    ),
  ]);

  const bottomEl = createEl('div', { className: 'pb-footer-bottom' }, [
    createEl('span', {
      textContent: 'PocketBridge v1.0.0 · MIT License · Author: Vijaygovind Biju',
    }),
    createEl('span', {
      className: 'mono pb-wrap-anywhere',
      style: { fontSize: '0.76rem' },
      textContent: 'Linux x86_64 / arm64 · Android 8.0+ (API 26+) · No ADB required',
    }),
  ]);

  footerEl.replaceChildren(
    createEl('div', { className: 'pb-container' }, [
      headingWrap,
      reqsEl,
      directoryEl,
      bottomEl,
    ]),
  );
}

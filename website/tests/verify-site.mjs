import fs from 'node:fs/promises';
import net from 'node:net';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright-core';
import { startStaticServer } from '../scripts/serve-static.mjs';

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const WEBSITE_DIR = path.resolve(__dirname, '..');
const VERIFICATION_DIR = path.join(WEBSITE_DIR, '.verification');

const DEFAULT_PORT = 4173;
const DEFAULT_HOST = '127.0.0.1';
const DEFAULT_URL = `http://${DEFAULT_HOST}:${DEFAULT_PORT}`;
const BRAVE_PATH = '/usr/bin/brave';

const ALL_PLUGIN_AND_ENGINE_IDS = [
  'chunk_transform.v1',
  'distributed_rendering.v1',
  'image-batch',
  'data-analytics',
  'llm-llama',
  'ai-whisper',
  'browser-cdp',
  'media-ffmpeg',
  'phone-cluster',
];

const CORE_ENGINE_IDS = ['chunk_transform.v1', 'distributed_rendering.v1'];
const HARDWARE_TESTED_IDS = ['image-batch', 'data-analytics'];
const IMPLEMENTED_PLUGIN_IDS = ['llm-llama', 'ai-whisper', 'browser-cdp', 'media-ffmpeg', 'phone-cluster'];

const NAV_HREFS = ['#capabilities', '#architecture', '#tui-cli', '#plugins', '#benchmarks', '#install'];
const ALL_SECTION_IDS = [
  'top',
  'pb-category-shelf',
  'audience',
  'capabilities',
  'architecture',
  'tui-cli',
  'plugins',
  'benchmarks',
  'install',
  'specs',
];

const REQUIRED_FACTS = [
  'PocketBridge',
  'AOA 2.0',
  '_pocketbridge._tcp',
  'HMAC-SHA256',
  'AndroidKeyStore',
  'libggml_rpc_server.so',
  '11434',
  'render.sock',
  '4 MB',
  'image-batch',
  'data-analytics',
  'llm-llama',
  'ai-whisper',
  'browser-cdp',
  'media-ffmpeg',
  'phone-cluster',
  'chunk_transform.v1',
  'distributed_rendering.v1',
];

const BANNED_PLACEHOLDERS = [
  /lorem ipsum/i,
  /\bTBD\b/i,
  /coming soon placeholder/i,
  /\bTODO\b/,
  /\bFIXME\b/,
  /\[insert/i,
];

const DISALLOWED_RUNTIME_PATTERNS = [
  /\/node_modules\//i,
  /\/src\/main\.tsx/i,
  /@vite\/client/i,
  /__vite/i,
  /\b(?:react|react-dom|gsap|lenis|lucide-react)\b/i,
];

function assert(condition, message) {
  if (!condition) {
    throw new Error(`Assertion failed: ${message}`);
  }
}

function logStep(message) {
  console.log(`[verify] ${message}`);
}

function findControl(scope, nameRegex) {
  return scope
    .getByRole('tab', { name: nameRegex })
    .or(scope.getByRole('button', { name: nameRegex }))
    .or(scope.getByRole('switch', { name: nameRegex }))
    .first();
}

async function isPortFree(host, port) {
  return new Promise((resolve) => {
    const srv = net.createServer();
    srv.unref();
    srv.once('error', () => resolve(false));
    srv.listen(port, host, () => {
      srv.close(() => resolve(true));
    });
  });
}

async function resolveStaticPort() {
  if (await isPortFree(DEFAULT_HOST, DEFAULT_PORT)) {
    return DEFAULT_PORT;
  }
  logStep(`Port ${DEFAULT_PORT} is already in use; allocating an ephemeral port for static server`);
  return 0;
}

async function waitForHttp200(url, timeoutMs = 15_000) {
  const deadline = Date.now() + timeoutMs;
  let lastError = 'no response yet';

  while (Date.now() < deadline) {
    try {
      const response = await fetch(url, { method: 'GET' });
      if (response.status === 200) {
        return;
      }
      lastError = `HTTP ${response.status}`;
    } catch (err) {
      lastError = err instanceof Error ? err.message : String(err);
    }
    await new Promise((resolve) => setTimeout(resolve, 150));
  }

  throw new Error(`Timed out waiting for ${url} to return HTTP 200 (${lastError})`);
}

async function closeServer(server) {
  if (!server) return;
  server.closeAllConnections?.();
  await new Promise((resolve) => {
    server.close(() => resolve());
  });
}

async function attachErrorCollectors(page, label) {
  const badResponses = [];
  const failedRequests = [];
  const pageErrors = [];
  const consoleErrors = [];
  const requestedUrls = [];

  page.on('response', (response) => {
    const status = response.status();
    const url = response.url();
    requestedUrls.push(url);
    if (status >= 400) {
      badResponses.push(`${status} ${response.request().resourceType()} ${url}`);
    }
  });

  page.on('requestfailed', (request) => {
    const failureText = request.failure()?.errorText ?? 'unknown error';
    failedRequests.push(`${failureText} (${request.resourceType()}) ${request.url()}`);
  });

  page.on('pageerror', (err) => {
    pageErrors.push(err instanceof Error ? err.stack || err.message : String(err));
  });

  page.on('console', (msg) => {
    if (msg.type() === 'error') {
      consoleErrors.push(msg.text());
    }
  });

  return {
    getRequestedUrls() {
      return [...requestedUrls];
    },
    assertClean() {
      assert(
        badResponses.length === 0,
        `[${label}] HTTP >= 400 responses detected:\n  - ${badResponses.join('\n  - ')}`,
      );
      assert(
        failedRequests.length === 0,
        `[${label}] Failed network requests detected:\n  - ${failedRequests.join('\n  - ')}`,
      );
      assert(
        pageErrors.length === 0,
        `[${label}] Uncaught pageerror events detected:\n  - ${pageErrors.join('\n  - ')}`,
      );
      assert(
        consoleErrors.length === 0,
        `[${label}] Console error events detected:\n  - ${consoleErrors.join('\n  - ')}`,
      );
    },
  };
}

async function assertStaticStackIntegrity(page, errors, label) {
  const state = await page.evaluate(() => {
    const scriptSrcs = Array.from(document.querySelectorAll('script')).map(
      (s) => s.getAttribute('src') || '',
    );
    const linkHrefs = Array.from(document.querySelectorAll('link[rel="stylesheet"]')).map(
      (l) => l.getAttribute('href') || '',
    );
    const inlineScripts = Array.from(document.querySelectorAll('script:not([src])')).map(
      (s) => s.textContent || '',
    );

    const globals = {
      vitePreamble: typeof window.__vite_plugin_react_preamble_installed__ !== 'undefined',
      react: typeof window.React !== 'undefined',
      reactDom: typeof window.ReactDOM !== 'undefined',
      gsap: typeof window.gsap !== 'undefined',
      lenis: typeof window.Lenis !== 'undefined',
      lucide: typeof window.lucide !== 'undefined',
    };

    const brokenImages = Array.from(document.querySelectorAll('img')).filter(
      (img) => !img.complete || img.naturalWidth === 0,
    );

    const loadedFontFamilies = Array.from(document.fonts)
      .filter((f) => f.status === 'loaded')
      .map((f) => f.family.replace(/['"]/g, ''));

    return {
      scriptSrcs,
      linkHrefs,
      inlineScripts,
      globals,
      brokenImageCount: brokenImages.length,
      loadedFontFamilies: Array.from(new Set(loadedFontFamilies)),
    };
  });

  for (const [name, present] of Object.entries(state.globals)) {
    assert(!present, `[${label}] Unexpected legacy framework global detected: ${name}`);
  }

  for (const assetRef of [...state.scriptSrcs, ...state.linkHrefs, ...errors.getRequestedUrls()]) {
    for (const pattern of DISALLOWED_RUNTIME_PATTERNS) {
      assert(
        !pattern.test(assetRef),
        `[${label}] Disallowed framework/build reference detected: ${assetRef}`,
      );
    }
    assert(
      !/\.tsx?(?:$|\?)/i.test(assetRef),
      `[${label}] TypeScript asset reference detected in served site: ${assetRef}`,
    );
  }

  for (const inlineCode of state.inlineScripts) {
    for (const pattern of DISALLOWED_RUNTIME_PATTERNS) {
      assert(
        !pattern.test(inlineCode),
        `[${label}] Disallowed framework/build inline script detected`,
      );
    }
  }

  assert(
    state.brokenImageCount === 0,
    `[${label}] Found ${state.brokenImageCount} broken <img> elements`,
  );
  assert(
    state.loadedFontFamilies.some((f) => /figtree/i.test(f)),
    `[${label}] Expected self-hosted Figtree font to be loaded (got: ${state.loadedFontFamilies.join(', ')})`,
  );
  assert(
    state.loadedFontFamilies.some((f) => /jetbrains\s*mono/i.test(f)),
    `[${label}] Expected self-hosted JetBrains Mono font to be loaded (got: ${state.loadedFontFamilies.join(', ')})`,
  );
}

async function assertNoHorizontalOverflow(page, contextLabel) {
  const metrics = await page.evaluate(() => ({
    scrollWidth: document.documentElement.scrollWidth,
    innerWidth: window.innerWidth,
  }));
  assert(
    metrics.scrollWidth <= metrics.innerWidth,
    `[${contextLabel}] Horizontal overflow detected: scrollWidth=${metrics.scrollWidth} > innerWidth=${metrics.innerWidth}`,
  );
}

async function assertControlsWithinViewport(page, contextLabel) {
  const violations = await page.evaluate(() => {
    const vw = window.innerWidth;
    const roots = Array.from(
      document.querySelectorAll('header, main, footer, [role="dialog"]'),
    );
    const seen = new Set();
    const out = [];

    const isHiddenBranch = (el) => {
      let cur = el;
      while (cur && cur.nodeType === 1) {
        if (cur.hasAttribute('hidden') || cur.getAttribute('aria-hidden') === 'true') {
          return true;
        }
        const style = getComputedStyle(cur);
        if (
          style.display === 'none' ||
          style.visibility === 'hidden' ||
          Number.parseFloat(style.opacity || '1') === 0
        ) {
          return true;
        }
        cur = cur.parentElement;
      }
      return false;
    };

    for (const root of roots) {
      const controls = root.querySelectorAll('a, button, [role="tab"], [role="switch"]');
      for (const el of controls) {
        if (seen.has(el)) continue;
        seen.add(el);
        if (el.closest('.pb-shelf-track, .pb-cat-track')) continue;
        if (isHiddenBranch(el)) continue;

        const rect = el.getBoundingClientRect();
        if (rect.width <= 0 || rect.height <= 0) continue;

        if (rect.left < -1 || rect.right > vw + 1) {
          const text = (el.getAttribute('aria-label') || el.textContent || '')
            .replace(/\s+/g, ' ')
            .trim()
            .slice(0, 60);
          out.push({
            tag: el.tagName.toLowerCase(),
            text,
            left: Math.round(rect.left * 10) / 10,
            right: Math.round(rect.right * 10) / 10,
            vw,
          });
        }
      }
    }

    return out;
  });

  assert(
    violations.length === 0,
    `[${contextLabel}] Interactive controls extend outside viewport [0, innerWidth]:\n  - ${violations
      .map((v) => `<${v.tag}> "${v.text}" [${v.left}, ${v.right}] vs vw=${v.vw}`)
      .join('\n  - ')}`,
  );
}

async function assertFullScrollSweep(page, label) {
  const maxScroll = await page.evaluate(() =>
    Math.max(0, document.documentElement.scrollHeight - window.innerHeight),
  );
  for (const ratio of [0, 0.25, 0.5, 0.75, 1]) {
    await page.evaluate((y) => window.scrollTo(0, y), Math.round(maxScroll * ratio));
    await page.waitForTimeout(120);
    const pct = Math.round(ratio * 100);
    await assertNoHorizontalOverflow(page, `${label} scroll ${pct}%`);
    await assertControlsWithinViewport(page, `${label} scroll ${pct}%`);
  }
}

async function settleAnimations(page, ms = 450) {
  await page.evaluate(async () => {
    await document.fonts.ready;
  });
  await page.waitForTimeout(ms);
}

async function waitForDialogSettled(page, dialog) {
  await dialog.waitFor({ state: 'visible', timeout: 4_000 });
  await page.evaluate(async () => {
    const dlg = document.querySelector('[role="dialog"]');
    if (!dlg) return;
    await new Promise((resolve) => requestAnimationFrame(resolve));
    const animations = dlg.getAnimations({ subtree: true });
    if (animations.length > 0) {
      await Promise.allSettled(animations.map((a) => a.finished));
    }
    await new Promise((resolve) => requestAnimationFrame(resolve));
  });
}

async function waitForScrollAndSettle(page, sectionId) {
  let previousY = -1;
  for (let i = 0; i < 16; i += 1) {
    await page.waitForTimeout(120);
    const state = await page.evaluate((id) => {
      const target = document.getElementById(id);
      const heading = target?.querySelector('h1, h2, h3');
      const opacity = heading ? Number.parseFloat(getComputedStyle(heading).opacity) : 1;
      return { y: Math.round(window.scrollY), opacity };
    }, sectionId);

    if (i >= 3 && Math.abs(state.y - previousY) <= 1 && state.opacity >= 0.9) {
      break;
    }
    previousY = state.y;
  }

  await page.evaluate((id) => {
    window.dispatchEvent(new CustomEvent('pb:settle-section', { detail: { id } }));
  }, sectionId);
  await page.waitForTimeout(200);
}

async function scrollToSection(page, sectionId) {
  await page.evaluate((id) => {
    const el = document.getElementById(id);
    if (!el) throw new Error(`Missing section #${id}`);
    el.scrollIntoView({ behavior: 'auto', block: 'start' });
    window.scrollBy(0, -72);
    window.dispatchEvent(new CustomEvent('pb:settle-section', { detail: { id } }));
  }, sectionId);
  await page.waitForTimeout(350);
}

async function assertSectionHeadingVisible(page, sectionId) {
  const result = await page.evaluate((id) => {
    const section = document.getElementById(id);
    if (!section) return { found: false };
    const heading = section.querySelector('h1, h2, h3');
    if (!heading) return { found: true, hasHeading: false };
    const style = getComputedStyle(heading);
    const rect = heading.getBoundingClientRect();
    return {
      found: true,
      hasHeading: true,
      opacity: Number.parseFloat(style.opacity),
      width: rect.width,
      height: rect.height,
      text: heading.textContent?.trim() ?? '',
    };
  }, sectionId);

  assert(result.found, `Target section #${sectionId} not found in DOM`);
  assert(result.hasHeading, `Target section #${sectionId} has no heading element`);
  assert(
    result.opacity >= 0.9,
    `Section #${sectionId} heading "${result.text}" stuck at low opacity (${result.opacity})`,
  );
  assert(
    result.width > 0 && result.height > 0,
    `Section #${sectionId} heading "${result.text}" has zero bounding box (${result.width}x${result.height})`,
  );
}

async function assertAllSectionsNonZero(page, label) {
  const results = await page.evaluate((ids) => {
    return ids.map((id) => {
      const el = document.getElementById(id);
      if (!el) return { id, found: false };
      const rect = el.getBoundingClientRect();
      const style = getComputedStyle(el);
      return {
        id,
        found: true,
        visible: style.display !== 'none' && style.visibility !== 'hidden',
        width: rect.width,
        height: rect.height,
      };
    });
  }, ALL_SECTION_IDS);

  for (const r of results) {
    assert(r.found, `[${label}] Section #${r.id} missing from DOM`);
    assert(r.visible, `[${label}] Section #${r.id} is hidden`);
    assert(
      r.width > 0 && r.height > 0,
      `[${label}] Section #${r.id} has zero bounding box (${r.width}x${r.height})`,
    );
  }
}

async function openAndVerifyMobileNav(page, targetHref, label) {
  const header = page.locator('header');
  const namedMenuBtn = header.getByRole('button', { name: /menu|navigation|open/i }).first();
  const expandedMenuBtn = header.locator('button[aria-expanded]:visible').first();
  const activeMenuBtn = (await namedMenuBtn.count()) > 0 ? namedMenuBtn : expandedMenuBtn;

  await activeMenuBtn.waitFor({ state: 'visible', timeout: 4_000 });
  await activeMenuBtn.click();
  await page.locator('#pb-mobile-nav-drawer').waitFor({ state: 'visible', timeout: 4_000 });
  await page.waitForTimeout(250);
  await assertNoHorizontalOverflow(page, `${label} mobile menu drawer open`);
  await assertControlsWithinViewport(page, `${label} mobile menu drawer open`);

  // Verify Tab / Shift+Tab focus trap stays strictly inside #pb-mobile-nav-drawer
  const drawerFocusInfo = await page.evaluate(() => {
    const drawer = document.getElementById('pb-mobile-nav-drawer');
    if (!drawer) return null;
    const selector =
      'button:not([disabled]), [href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';
    const focusables = Array.from(drawer.querySelectorAll(selector)).filter(
      (el) => el.getClientRects().length > 0 && getComputedStyle(el).visibility !== 'hidden',
    );
    const active = document.activeElement;
    return {
      focusableCount: focusables.length,
      initialInside: Boolean(active && drawer.contains(active)),
      initialIndex: focusables.indexOf(active),
    };
  });
  assert(
    drawerFocusInfo !== null && drawerFocusInfo.focusableCount >= 7,
    `[${label}] Expected >= 7 focusable items inside #pb-mobile-nav-drawer, got ${JSON.stringify(drawerFocusInfo)}`,
  );
  assert(
    drawerFocusInfo.initialInside,
    `[${label}] Initial focus was not placed inside #pb-mobile-nav-drawer: ${JSON.stringify(drawerFocusInfo)}`,
  );

  await page.keyboard.press('Shift+Tab');
  const afterShiftTab = await page.evaluate(() => {
    const drawer = document.getElementById('pb-mobile-nav-drawer');
    const active = document.activeElement;
    return {
      inside: Boolean(drawer && active && drawer.contains(active)),
      tag: active?.tagName?.toLowerCase() ?? null,
      href: active?.getAttribute?.('href') ?? null,
    };
  });
  assert(
    afterShiftTab.inside,
    `[${label}] Shift+Tab escaped #pb-mobile-nav-drawer: ${JSON.stringify(afterShiftTab)}`,
  );

  const visitedLabels = new Set();
  for (let i = 0; i < drawerFocusInfo.focusableCount + 2; i += 1) {
    await page.keyboard.press('Tab');
    const step = await page.evaluate(() => {
      const drawer = document.getElementById('pb-mobile-nav-drawer');
      const active = document.activeElement;
      const descriptor = active
        ? `${active.tagName.toLowerCase()}:${active.getAttribute('href') || active.getAttribute('aria-label') || active.textContent?.trim() || ''}`
        : 'none';
      return {
        inside: Boolean(drawer && active && drawer.contains(active)),
        descriptor,
      };
    });
    assert(
      step.inside,
      `[${label}] Tab step ${i + 1} escaped #pb-mobile-nav-drawer (${step.descriptor})`,
    );
    visitedLabels.add(step.descriptor);
  }
  assert(
    visitedLabels.size >= drawerFocusInfo.focusableCount,
    `[${label}] Expected Tab loop to wrap across all ${drawerFocusInfo.focusableCount} drawer items, visited ${visitedLabels.size}`,
  );

  const drawerLink = page
    .locator(
      `header a[href="${targetHref}"]:visible, [role="dialog"] a[href="${targetHref}"]:visible, nav a[href="${targetHref}"]:visible`,
    )
    .first();
  await drawerLink.scrollIntoViewIfNeeded();
  await drawerLink.waitFor({ state: 'visible', timeout: 4_000 });

  const linkBox = await drawerLink.boundingBox();
  const viewport = page.viewportSize();
  const linkEdges = linkBox
    ? {
        left: linkBox.x,
        right: linkBox.x + linkBox.width,
        top: linkBox.y,
        bottom: linkBox.y + linkBox.height,
      }
    : null;
  assert(
    linkEdges !== null &&
      linkEdges.left >= -1 &&
      linkEdges.right <= viewport.width + 1 &&
      linkEdges.top >= 0 &&
      linkEdges.bottom <= viewport.height + 1,
    `[${label}] Mobile drawer link ${targetHref} outside viewport: ${JSON.stringify(linkEdges)} vs ${JSON.stringify(viewport)}`,
  );

  await drawerLink.click();
  await waitForScrollAndSettle(page, targetHref.slice(1));
  await assertNoHorizontalOverflow(page, `${label} after menu navigation`);
  await assertControlsWithinViewport(page, `${label} after menu navigation`);

  const drawerStillVisible = await page
    .locator('[role="dialog"] a[href="#benchmarks"]:visible, .pb-mobile-drawer a[href="#benchmarks"]:visible')
    .first()
    .isVisible()
    .catch(() => false);
  assert(!drawerStillVisible, `[${label}] Mobile nav drawer did not close after clicking ${targetHref}`);
}

async function assertBenchBadgeWithinViewport(page, viewportWidth, label) {
  const benchSection = page.locator('#benchmarks');
  await scrollToSection(page, 'benchmarks');
  await findControl(benchSection, /Llama.*1B/i).click();
  await page.waitForTimeout(200);
  const benchText = await benchSection.innerText();
  assert(
    benchText.includes('85.5') && benchText.includes('17.4'),
    `[${label}] BenchmarkCompare Llama 3.2 1B did not show 85.5 / 17.4 tok/s`,
  );

  const badgeBoxes = await page.evaluate(() => {
    const bench = document.getElementById('benchmarks');
    if (!bench) return [];
    return Array.from(bench.querySelectorAll('.pb-badge')).map((el) => {
      const r = el.getBoundingClientRect();
      return {
        text: (el.textContent || '').trim(),
        left: Math.round(r.left * 10) / 10,
        right: Math.round(r.right * 10) / 10,
        width: Math.round(r.width * 10) / 10,
      };
    });
  });

  assert(badgeBoxes.length > 0, `[${label}] Expected .pb-badge inside #benchmarks`);
  for (const box of badgeBoxes) {
    assert(
      box.left >= -1 && box.right <= viewportWidth + 1,
      `[${label}] Benchmark .pb-badge "${box.text}" overflows viewport [0, ${viewportWidth}]: [${box.left}, ${box.right}]`,
    );
  }
}

async function runDesktopVerification(browser, baseUrl) {
  logStep('Starting desktop (1440x900) verification...');
  const context = await browser.newContext({
    viewport: { width: 1440, height: 900 },
    deviceScaleFactor: 1,
    permissions: ['clipboard-read', 'clipboard-write'],
  });
  const page = await context.newPage();
  const errors = await attachErrorCollectors(page, 'desktop-1440x900');

  try {
    const rootResponse = await page.goto(baseUrl, { waitUntil: 'networkidle' });
    assert(
      rootResponse !== null && rootResponse.status() === 200,
      `Root / expected HTTP 200, got ${rootResponse?.status()}`,
    );
    const title = await page.title();
    assert(
      title.includes('PocketBridge'),
      `Expected PocketBridge page title, got "${title}" (check static server at ${baseUrl})`,
    );

    await settleAnimations(page, 650);
    await assertStaticStackIntegrity(page, errors, 'desktop-1440x900');
    await assertNoHorizontalOverflow(page, 'desktop initial rest');
    await assertControlsWithinViewport(page, 'desktop initial rest');

    // Screenshot 1: desktop-hero.png
    await page.screenshot({ path: path.join(VERIFICATION_DIR, 'desktop-hero.png'), fullPage: false });
    logStep('Captured desktop-hero.png');

    // Verify all 6 desktop Navbar links scroll cleanly and reveal headings
    for (const href of NAV_HREFS) {
      const sectionId = href.slice(1);
      const link = page.locator(`header a[href="${href}"]:visible`).first();
      await link.waitFor({ state: 'visible', timeout: 5_000 });
      await link.click();
      await waitForScrollAndSettle(page, sectionId);
      await assertSectionHeadingVisible(page, sectionId);
      await assertNoHorizontalOverflow(page, `desktop after nav ${href}`);
      await assertControlsWithinViewport(page, `desktop after nav ${href}`);
    }
    logStep('Verified all 6 desktop Navbar links');

    // Category Icon Shelf interaction
    const tuiCategoryTile = page
      .getByRole('button', { name: /9-View TUI/i })
      .or(page.getByRole('link', { name: /9-View TUI/i }))
      .first();
    await tuiCategoryTile.scrollIntoViewIfNeeded();
    await tuiCategoryTile.click();
    await waitForScrollAndSettle(page, 'tui-cli');
    await assertSectionHeadingVisible(page, 'tui-cli');

    const lanCategoryTile = page
      .getByRole('button', { name: /Guided LAN/i })
      .or(page.getByRole('link', { name: /Guided LAN/i }))
      .first();
    await lanCategoryTile.scrollIntoViewIfNeeded();
    await lanCategoryTile.click();
    await page.waitForTimeout(450);
    const maybeDialog = page.locator('[role="dialog"]');
    if (await maybeDialog.isVisible().catch(() => false)) {
      await waitForDialogSettled(page, maybeDialog);
      await maybeDialog.getByRole('button', { name: /close/i }).first().click();
      await maybeDialog.waitFor({ state: 'hidden', timeout: 3_000 });
    }
    logStep('Verified CategoryShelf interactions');

    // Audience Switcher (#audience)
    await scrollToSection(page, 'audience');
    const audienceSection = page.locator('#audience');
    const endUserBtn = findControl(audienceSection, /End User/i);
    const devBtn = findControl(audienceSection, /Developer/i);

    await endUserBtn.click();
    await page.waitForTimeout(200);
    const endUserText = await audienceSection.innerText();
    assert(
      endUserText.includes('pocketbridge setup') || endUserText.includes('Zero developer tools'),
      'AudienceSwitcher End Users mode did not render expected end-user journey copy',
    );

    await devBtn.click();
    await page.waitForTimeout(200);
    const devText = await audienceSection.innerText();
    assert(
      devText.includes('cargo test') || devText.includes('Framed wire protocol'),
      'AudienceSwitcher Developers mode did not render expected developer journey copy',
    );
    assert(endUserText !== devText, 'AudienceSwitcher did not visibly update copy between End Users and Developers');
    logStep('Verified AudienceSwitcher (End Users <-> Developers)');

    // CapabilityShelves (#capabilities) + Screenshot 2
    await scrollToSection(page, 'capabilities');
    await settleAnimations(page, 350);
    await page.screenshot({ path: path.join(VERIFICATION_DIR, 'desktop-shelves.png'), fullPage: false });
    logStep('Captured desktop-shelves.png');

    const capabilitiesSection = page.locator('#capabilities');
    const nextBtn = capabilitiesSection
      .getByRole('button', { name: /scroll.*right|\bnext\b/i })
      .first();
    const prevBtn = capabilitiesSection
      .getByRole('button', { name: /scroll.*left|\bprev(?:ious)?\b/i })
      .first();

    const getFirstShelfScrollLeft = async () =>
      page.evaluate(() => {
        const cap = document.getElementById('capabilities');
        if (!cap) return -1;
        const shelves = Array.from(cap.querySelectorAll('*')).filter(
          (el) => el.scrollWidth > el.clientWidth + 10,
        );
        return shelves[0] ? Math.round(shelves[0].scrollLeft) : 0;
      });

    const initialScrollLeft = await getFirstShelfScrollLeft();
    await nextBtn.click();
    await page.waitForTimeout(500);
    const afterNextScrollLeft = await getFirstShelfScrollLeft();
    assert(
      afterNextScrollLeft > initialScrollLeft,
      `CapabilityShelves Next chevron did not advance shelf scrollLeft (${initialScrollLeft} -> ${afterNextScrollLeft})`,
    );

    await prevBtn.click();
    await page.waitForTimeout(500);
    const afterPrevScrollLeft = await getFirstShelfScrollLeft();
    assert(
      afterPrevScrollLeft < afterNextScrollLeft,
      `CapabilityShelves Prev chevron did not scroll shelf back (${afterNextScrollLeft} -> ${afterPrevScrollLeft})`,
    );
    logStep('Verified CapabilityShelves prev/next chevron controls');

    // CapabilityDrawer open/close (button + Escape)
    const aoaCardTrigger = capabilitiesSection
      .locator('button, [role="button"]')
      .filter({ hasText: 'Zero-ADB USB AOA 2.0' })
      .first();
    await aoaCardTrigger.click();
    const dialog = page.locator('[role="dialog"]');
    await waitForDialogSettled(page, dialog);
    const aoaDialogText = await dialog.innerText();
    assert(
      aoaDialogText.includes('99-pocketbridge-aoa.rules') && aoaDialogText.includes('pocketbridge'),
      'CapabilityDrawer did not display expected USB AOA specs/commands',
    );
    await assertNoHorizontalOverflow(page, 'desktop with CapabilityDrawer open');
    await assertControlsWithinViewport(page, 'desktop with CapabilityDrawer open');

    await dialog.getByRole('button', { name: /close/i }).first().click();
    await dialog.waitFor({ state: 'hidden', timeout: 4_000 });

    const rpcCardTrigger = capabilitiesSection
      .locator('button, [role="button"]')
      .filter({ hasText: 'In-Band GGML RPC Tunnel' })
      .first();
    await rpcCardTrigger.click();
    await waitForDialogSettled(page, dialog);
    await page.keyboard.press('Escape');
    await dialog.waitFor({ state: 'hidden', timeout: 4_000 });
    logStep('Verified CapabilityDrawer open & close (Close button + Escape)');

    // ProtocolCanvas (#architecture)
    await scrollToSection(page, 'architecture');
    const archSection = page.locator('#architecture');
    const canvasBox = await archSection.locator('canvas').first().boundingBox();
    assert(
      canvasBox !== null && canvasBox.width > 100 && canvasBox.height > 100,
      `ProtocolCanvas <canvas> dimensions invalid: ${JSON.stringify(canvasBox)}`,
    );

    await findControl(archSection, /mDNS LAN/i).click();
    await page.waitForTimeout(200);
    const lanArchText = await archSection.innerText();
    assert(
      lanArchText.includes('_pocketbridge._tcp.local') && lanArchText.includes('9876'),
      'ProtocolCanvas mDNS LAN tab did not update telemetry/stage text',
    );

    await findControl(archSection, /GGML RPC Split/i).click();
    await page.waitForTimeout(200);
    const rpcArchText = await archSection.innerText();
    assert(
      rpcArchText.includes('libggml_rpc_server.so') && rpcArchText.includes('RPC_TUNNEL_'),
      'ProtocolCanvas GGML RPC Split tab did not update telemetry/stage text',
    );

    await findControl(archSection, /USB AOA 2\.0/i).click();
    await page.waitForTimeout(200);
    const aoaArchText = await archSection.innerText();
    assert(
      aoaArchText.includes('StreamMux') || aoaArchText.includes('EP0'),
      'ProtocolCanvas USB AOA 2.0 tab did not update telemetry/stage text',
    );
    logStep('Verified ProtocolCanvas transport tabs and <canvas> rendering');

    // TuiConsoleShowcase (#tui-cli)
    await scrollToSection(page, 'tui-cli');
    const tuiSection = page.locator('#tui-cli');

    await findControl(tuiSection, /Dashboard/i).click();
    await page.waitForTimeout(150);

    const toggleSwitch = async (labelRegex) => {
      const accessibleControl = tuiSection
        .getByRole('switch', { name: labelRegex })
        .or(tuiSection.getByRole('button', { name: labelRegex }))
        .first();
      const textFallback = tuiSection
        .locator('button, [role="switch"]')
        .filter({ hasText: labelRegex })
        .first();
      const control = (await accessibleControl.count()) > 0 ? accessibleControl : textFallback;

      await control.waitFor({ state: 'visible', timeout: 4_000 });
      const beforeText = await control.innerText().catch(() => '');
      const beforeChecked =
        (await control.getAttribute('aria-checked')) ?? (await control.getAttribute('aria-pressed'));
      await control.click();
      await page.waitForTimeout(150);
      const afterText = await control.innerText().catch(() => '');
      const afterChecked =
        (await control.getAttribute('aria-checked')) ?? (await control.getAttribute('aria-pressed'));
      assert(
        beforeText !== afterText || beforeChecked !== afterChecked,
        `TuiConsoleShowcase toggle matching ${labelRegex} did not change state on click`,
      );
    };

    await toggleSwitch(/LLM Auto-Split/i);
    await toggleSwitch(/Rendering Dispatcher/i);

    for (const [viewRegex, expectedSnippet] of [
      [/\bBridge\b/i, 'image-batch'],
      [/\bScheduler\b/i, '1.15x'],
      [/\bDoctor\b/i, 'udev'],
      [/\bSettings\b/i, 'config.json'],
    ]) {
      await findControl(tuiSection, viewRegex).click();
      await page.waitForTimeout(150);
      const viewText = await tuiSection.innerText();
      assert(
        viewText.toLowerCase().includes(expectedSnippet.toLowerCase()),
        `TuiConsoleShowcase view ${viewRegex} did not display "${expectedSnippet}"`,
      );
    }

    await findControl(tuiSection, /Matrix Green/i).click();
    await page.waitForTimeout(150);
    await findControl(tuiSection, /Tokyo Night/i).click();
    await page.waitForTimeout(150);

    await findControl(tuiSection, /\bScheduler\b/i).click();
    await settleAnimations(page, 350);
    await page.screenshot({ path: path.join(VERIFICATION_DIR, 'desktop-protocol-tui.png'), fullPage: false });
    logStep('Captured desktop-protocol-tui.png');

    const copyBtn = tuiSection.getByRole('button', { name: /copy/i }).first();
    await copyBtn.click();
    await page.waitForTimeout(200);
    const tuiTextAfterCopy = await tuiSection.innerText();
    assert(
      /copied/i.test(tuiTextAfterCopy),
      'TuiConsoleShowcase CLI Copy button did not show copied feedback',
    );
    logStep('Verified TuiConsoleShowcase views, themes, toggles, and CLI copy');

    // PluginHubSection (#plugins)
    await scrollToSection(page, 'plugins');
    const pluginsSection = page.locator('#plugins');

    const countVisibleItems = async (ids) => {
      let visibleCount = 0;
      for (const id of ids) {
        const match = pluginsSection.getByText(id, { exact: false }).first();
        if (await match.isVisible().catch(() => false)) {
          visibleCount += 1;
        }
      }
      return visibleCount;
    };

    await findControl(pluginsSection, /^All/i).click();
    await page.waitForTimeout(150);
    const allCount = await countVisibleItems(ALL_PLUGIN_AND_ENGINE_IDS);
    assert(allCount === 9, `PluginHub "All" filter expected 9 visible items, got ${allCount}`);

    await findControl(pluginsSection, /Core Built-in/i).click();
    await page.waitForTimeout(150);
    const coreCount = await countVisibleItems(CORE_ENGINE_IDS);
    const nonCoreCount = await countVisibleItems([...HARDWARE_TESTED_IDS, ...IMPLEMENTED_PLUGIN_IDS]);
    assert(
      coreCount === 2 && nonCoreCount === 0,
      `PluginHub "Core Built-in" expected 2 core & 0 others, got ${coreCount} core / ${nonCoreCount} others`,
    );

    await findControl(pluginsSection, /Hardware Tested/i).click();
    await page.waitForTimeout(150);
    const hwCount = await countVisibleItems(HARDWARE_TESTED_IDS);
    const nonHwCount = await countVisibleItems([...CORE_ENGINE_IDS, ...IMPLEMENTED_PLUGIN_IDS]);
    assert(
      hwCount === 2 && nonHwCount === 0,
      `PluginHub "Hardware Tested" expected 2 hardware-tested & 0 others, got ${hwCount} / ${nonHwCount}`,
    );

    await findControl(pluginsSection, /Implemented/i).click();
    await page.waitForTimeout(150);
    const implCount = await countVisibleItems(IMPLEMENTED_PLUGIN_IDS);
    const nonImplCount = await countVisibleItems([...CORE_ENGINE_IDS, ...HARDWARE_TESTED_IDS]);
    assert(
      implCount === 5 && nonImplCount === 0,
      `PluginHub "Implemented" expected 5 implemented & 0 others, got ${implCount} / ${nonImplCount}`,
    );

    await findControl(pluginsSection, /^All/i).click();
    await page.waitForTimeout(150);
    logStep('Verified PluginHubSection filter tabs (9 -> 2 -> 2 -> 5)');

    // Open CapabilityDrawer on llm-llama & capture Screenshot 4: desktop-drawer-open.png
    const llmPluginCard = pluginsSection
      .locator('button, [role="button"]')
      .filter({ hasText: 'llm-llama' })
      .first();
    await llmPluginCard.click();
    await waitForDialogSettled(page, dialog);
    const pluginDialogText = await dialog.innerText();
    assert(
      pluginDialogText.includes('libggml_rpc_server.so') && pluginDialogText.includes('llm_pipeline.v1'),
      'Plugin CapabilityDrawer missing expected llm-llama specs',
    );
    await settleAnimations(page, 250);
    await page.screenshot({ path: path.join(VERIFICATION_DIR, 'desktop-drawer-open.png'), fullPage: false });
    logStep('Captured desktop-drawer-open.png');
    await dialog.getByRole('button', { name: /close/i }).first().click();
    await dialog.waitFor({ state: 'hidden', timeout: 4_000 });

    // BenchmarkCompare (#benchmarks) — 1B, 3B, 7B
    await scrollToSection(page, 'benchmarks');
    const benchSection = page.locator('#benchmarks');

    await findControl(benchSection, /Llama.*1B/i).click();
    await page.waitForTimeout(200);
    const bench1bText = await benchSection.innerText();
    assert(
      bench1bText.includes('85.5') && bench1bText.includes('17.4'),
      'BenchmarkCompare Llama 3.2 1B did not show 85.5 / 17.4 tok/s',
    );

    await findControl(benchSection, /Llama.*3B/i).click();
    await page.waitForTimeout(200);
    const bench3bText = await benchSection.innerText();
    assert(
      bench3bText.includes('40.8') && bench3bText.includes('10.08'),
      'BenchmarkCompare Llama-3.2-3B did not show 40.8 / 10.08 tok/s',
    );

    await findControl(benchSection, /Mistral.*7B/i).click();
    await page.waitForTimeout(200);
    const bench7bText = await benchSection.innerText();
    assert(
      bench7bText.includes('13.01') && bench7bText.includes('5.35'),
      'BenchmarkCompare Mistral-7B did not show 13.01 / 5.35 tok/s',
    );
    logStep('Verified BenchmarkCompare (Llama-3.2-1B, Llama-3.2-3B, Mistral-7B)');

    // InstallStrip (#install)
    await scrollToSection(page, 'install');
    const installSection = page.locator('#install');

    const installChecks = [
      [/tarball|\.tar\.gz/i, 'pocketbridge-v1.0.0-linux-x86_64.tar.gz'],
      [/debian|\.deb/i, 'pocketbridge_1.0.0_amd64.deb'],
      [/arch|pkgbuild/i, 'makepkg -si'],
      [/android|\.apk/i, 'pocketbridge-worker-v1.0.0-release.apk'],
      [/source/i, 'cargo test'],
    ];

    for (const [tabRegex, expectedText] of installChecks) {
      await findControl(installSection, tabRegex).click();
      await page.waitForTimeout(150);
      const installText = await installSection.innerText();
      assert(
        installText.includes(expectedText),
        `InstallStrip tab ${tabRegex} did not render "${expectedText}"`,
      );
    }

    await findControl(installSection, /tarball|\.tar\.gz/i).click();
    await page.evaluate(() => {
      const bench = document.getElementById('benchmarks');
      const install = document.getElementById('install');
      if (bench && install) {
        const midpointTop = Math.max(0, install.offsetTop - 420);
        window.scrollTo({ top: midpointTop, behavior: 'auto' });
        window.dispatchEvent(new CustomEvent('pb:settle-section', { detail: { id: 'benchmarks' } }));
        window.dispatchEvent(new CustomEvent('pb:settle-section', { detail: { id: 'install' } }));
      }
    });
    await settleAnimations(page, 350);
    await page.screenshot({
      path: path.join(VERIFICATION_DIR, 'desktop-benchmarks-install.png'),
      fullPage: false,
    });
    logStep('Captured desktop-benchmarks-install.png');

    // Grounded Content & Zero-Placeholder Check across rendered page
    const bodyText = await page.evaluate(() => document.body.innerText);
    for (const fact of REQUIRED_FACTS) {
      assert(bodyText.includes(fact), `Grounded content check failed: missing "${fact}" in document.body.innerText`);
    }
    assert(
      !/\bPKTB\b/.test(bodyText),
      'Grounded content check failed: rendered page must NOT claim "PKTB" magic bytes in implemented framing',
    );
    for (const bannedPattern of BANNED_PLACEHOLDERS) {
      assert(
        !bannedPattern.test(bodyText),
        `Zero-placeholder check failed: found banned text matching ${bannedPattern}`,
      );
    }
    logStep('Verified all 18 grounded facts, zero PKTB claim, and zero placeholders');

    await assertFullScrollSweep(page, 'desktop-1440x900');

    errors.assertClean();
    logStep('Desktop (1440x900) verification passed cleanly');
  } finally {
    await context.close();
  }
}

async function runMobileVerification(browser, baseUrl) {
  logStep('Starting standard mobile (390x844) verification...');
  const context = await browser.newContext({
    viewport: { width: 390, height: 844 },
    hasTouch: true,
    isMobile: true,
    deviceScaleFactor: 2,
    permissions: ['clipboard-read', 'clipboard-write'],
  });
  const page = await context.newPage();
  const errors = await attachErrorCollectors(page, 'mobile-390x844');

  try {
    const rootResponse = await page.goto(baseUrl, { waitUntil: 'networkidle' });
    assert(
      rootResponse !== null && rootResponse.status() === 200,
      `Mobile root / expected HTTP 200, got ${rootResponse?.status()}`,
    );

    await settleAnimations(page, 550);
    await assertStaticStackIntegrity(page, errors, 'mobile-390x844');
    await assertNoHorizontalOverflow(page, 'mobile-390x844 initial rest');
    await assertControlsWithinViewport(page, 'mobile-390x844 initial rest');

    // Screenshot 6: mobile-hero.png
    await page.screenshot({ path: path.join(VERIFICATION_DIR, 'mobile-hero.png'), fullPage: false });
    logStep('Captured mobile-hero.png');

    await openAndVerifyMobileNav(page, '#tui-cli', 'mobile-390x844');
    logStep('Verified mobile-390x844 navigation drawer open, navigation, and close');

    // Interactive TUI controls on mobile
    const tuiSection = page.locator('#tui-cli');
    await findControl(tuiSection, /\bBridge\b/i).click();
    await page.waitForTimeout(150);
    await findControl(tuiSection, /Tokyo Night/i).click();
    await page.waitForTimeout(150);
    await assertNoHorizontalOverflow(page, 'mobile-390x844 TuiConsoleShowcase interaction');
    await assertControlsWithinViewport(page, 'mobile-390x844 TuiConsoleShowcase interaction');

    // Screenshot 7: mobile-interactive.png
    await settleAnimations(page, 300);
    await page.screenshot({ path: path.join(VERIFICATION_DIR, 'mobile-interactive.png'), fullPage: false });
    logStep('Captured mobile-interactive.png');

    // PluginHubSection, BenchmarkCompare (Llama 3.2 1B badge fit), & InstallStrip
    await scrollToSection(page, 'plugins');
    const pluginsSection = page.locator('#plugins');
    await findControl(pluginsSection, /Hardware Tested/i).click();
    await page.waitForTimeout(150);
    await assertNoHorizontalOverflow(page, 'mobile-390x844 PluginHubSection filter');
    await assertControlsWithinViewport(page, 'mobile-390x844 PluginHubSection filter');

    await assertBenchBadgeWithinViewport(page, 390, 'mobile-390x844');

    await scrollToSection(page, 'install');
    const installSection = page.locator('#install');
    await findControl(installSection, /android|\.apk/i).click();
    await page.waitForTimeout(150);
    await assertNoHorizontalOverflow(page, 'mobile-390x844 InstallStrip tab');
    await assertControlsWithinViewport(page, 'mobile-390x844 InstallStrip tab');

    await assertFullScrollSweep(page, 'mobile-390x844');

    errors.assertClean();
    logStep('Mobile (390x844) verification passed cleanly');
  } finally {
    await context.close();
  }
}

async function runSmallPhone320Verification(browser, baseUrl) {
  const label = 'mobile-320x568';
  logStep(`Starting ${label} verification...`);
  const context = await browser.newContext({
    viewport: { width: 320, height: 568 },
    hasTouch: true,
    isMobile: true,
    deviceScaleFactor: 2,
  });
  const page = await context.newPage();
  const errors = await attachErrorCollectors(page, label);

  try {
    const res = await page.goto(baseUrl, { waitUntil: 'networkidle' });
    assert(res !== null && res.status() === 200, `[${label}] Expected HTTP 200, got ${res?.status()}`);

    await settleAnimations(page, 500);
    await assertStaticStackIntegrity(page, errors, label);
    await assertNoHorizontalOverflow(page, `${label} initial rest`);
    await assertControlsWithinViewport(page, `${label} initial rest`);

    await page.screenshot({ path: path.join(VERIFICATION_DIR, 'mobile-320-hero.png'), fullPage: false });
    logStep('Captured mobile-320-hero.png');

    await openAndVerifyMobileNav(page, '#benchmarks', label);

    // BenchmarkCompare Llama 3.2 1B .pb-badge fit within [0, 320]
    await assertBenchBadgeWithinViewport(page, 320, label);

    // ProtocolCanvas <canvas> width > 150px & <= 320px
    await scrollToSection(page, 'architecture');
    const canvasBox = await page.locator('#architecture canvas').first().boundingBox();
    assert(
      canvasBox !== null && canvasBox.width > 150 && canvasBox.width <= 320 && canvasBox.height > 100,
      `[${label}] ProtocolCanvas <canvas> dimensions invalid: ${JSON.stringify(canvasBox)}`,
    );

    // CapabilityDrawer (including distributed_rendering.v1) Close button & body fit within [0, 320]
    await scrollToSection(page, 'plugins');
    const pluginsSection = page.locator('#plugins');
    await findControl(pluginsSection, /^All/i).click();
    await page.waitForTimeout(150);
    const distRenderCard = pluginsSection
      .locator('button, [role="button"]')
      .filter({ hasText: 'distributed_rendering.v1' })
      .first();
    await distRenderCard.scrollIntoViewIfNeeded();
    await distRenderCard.click();

    const dialog = page.locator('[role="dialog"]');
    await waitForDialogSettled(page, dialog);
    await assertNoHorizontalOverflow(page, `${label} CapabilityDrawer open`);
    await assertControlsWithinViewport(page, `${label} CapabilityDrawer open`);

    const drawerMetrics = await page.evaluate(() => {
      const dlg = document.querySelector('[role="dialog"]');
      if (!dlg) return null;
      const body = dlg.querySelector('.pb-drawer-body') || dlg;
      const closeBtn = dlg.querySelector('button[aria-label*="Close" i], button');
      const dlgRect = dlg.getBoundingClientRect();
      const bodyRect = body.getBoundingClientRect();
      const closeRect = closeBtn ? closeBtn.getBoundingClientRect() : null;
      return {
        dlgLeft: dlgRect.left,
        dlgRight: dlgRect.right,
        bodyLeft: bodyRect.left,
        bodyRight: bodyRect.right,
        closeLeft: closeRect?.left ?? -999,
        closeRight: closeRect?.right ?? 999,
        closeTop: closeRect?.top ?? -999,
        closeBottom: closeRect?.bottom ?? 999,
      };
    });
    assert(drawerMetrics !== null, `[${label}] CapabilityDrawer metrics missing`);
    assert(
      drawerMetrics.bodyLeft >= -1 && drawerMetrics.bodyRight <= 321,
      `[${label}] CapabilityDrawer body exceeds [0, 320]: [${drawerMetrics.bodyLeft}, ${drawerMetrics.bodyRight}]`,
    );
    assert(
      drawerMetrics.closeLeft >= -1 &&
        drawerMetrics.closeRight <= 321 &&
        drawerMetrics.closeTop >= 0 &&
        drawerMetrics.closeBottom <= 568,
      `[${label}] CapabilityDrawer Close button clipped: ${JSON.stringify(drawerMetrics)}`,
    );

    await dialog.getByRole('button', { name: /close/i }).first().click();
    await dialog.waitFor({ state: 'hidden', timeout: 4_000 });

    await assertFullScrollSweep(page, label);
    errors.assertClean();
    logStep(`${label} verification passed cleanly`);
  } finally {
    await context.close();
  }
}

async function runShortLandscapePhone667Verification(browser, baseUrl) {
  const label = 'landscape-667x375';
  logStep(`Starting ${label} verification...`);
  const context = await browser.newContext({
    viewport: { width: 667, height: 375 },
    hasTouch: true,
    isMobile: true,
    deviceScaleFactor: 2,
  });
  const page = await context.newPage();
  const errors = await attachErrorCollectors(page, label);

  try {
    const res = await page.goto(baseUrl, { waitUntil: 'networkidle' });
    assert(res !== null && res.status() === 200, `[${label}] Expected HTTP 200, got ${res?.status()}`);

    await settleAnimations(page, 500);
    await assertStaticStackIntegrity(page, errors, label);
    await assertNoHorizontalOverflow(page, `${label} initial rest`);
    await assertControlsWithinViewport(page, `${label} initial rest`);

    await page.screenshot({ path: path.join(VERIFICATION_DIR, 'landscape-short-667x375.png'), fullPage: false });
    logStep('Captured landscape-short-667x375.png');

    // Mobile nav drawer scrollable & clickable within 375px height
    await openAndVerifyMobileNav(page, '#install', label);

    // Open CapabilityDrawer and verify Close button visible & body scrolls cleanly without clipping
    await page.evaluate(() => window.scrollTo(0, 0));
    await page.waitForTimeout(150);
    const inspectBtn = page.getByRole('button', { name: /Inspect AOA 2\.0/i }).first();
    await inspectBtn.scrollIntoViewIfNeeded();
    await inspectBtn.click();

    const dialog = page.locator('[role="dialog"]');
    await waitForDialogSettled(page, dialog);
    await assertNoHorizontalOverflow(page, `${label} CapabilityDrawer open`);
    await assertControlsWithinViewport(page, `${label} CapabilityDrawer open`);

    const closeBtn = dialog.getByRole('button', { name: /close/i }).first();
    const closeBox = await closeBtn.boundingBox();
    const closeEdges = closeBox
      ? {
          left: closeBox.x,
          right: closeBox.x + closeBox.width,
          top: closeBox.y,
          bottom: closeBox.y + closeBox.height,
        }
      : null;
    assert(
      closeEdges !== null &&
        closeEdges.top >= 0 &&
        closeEdges.bottom <= 375 &&
        closeEdges.left >= -1 &&
        closeEdges.right <= 668,
      `[${label}] CapabilityDrawer Close button not visible within 667x375: ${JSON.stringify(closeEdges)}`,
    );

    const drawerScrollCheck = await page.evaluate(() => {
      const dlg = document.querySelector('[role="dialog"]');
      const body = dlg?.querySelector('.pb-drawer-body');
      if (!body) return null;
      const before = body.scrollTop;
      const canScroll = body.scrollHeight > body.clientHeight;
      if (canScroll) {
        body.scrollTop = Math.min(120, body.scrollHeight - body.clientHeight);
      }
      return {
        clientHeight: body.clientHeight,
        scrollHeight: body.scrollHeight,
        canScroll,
        before,
        after: body.scrollTop,
      };
    });
    assert(drawerScrollCheck !== null, `[${label}] Missing .pb-drawer-body in CapabilityDrawer`);
    assert(
      !drawerScrollCheck.canScroll || drawerScrollCheck.after > drawerScrollCheck.before,
      `[${label}] .pb-drawer-body could not scroll in 375px short viewport: ${JSON.stringify(drawerScrollCheck)}`,
    );

    await closeBtn.click();
    await dialog.waitFor({ state: 'hidden', timeout: 4_000 });

    await assertFullScrollSweep(page, label);
    errors.assertClean();
    logStep(`${label} verification passed cleanly`);
  } finally {
    await context.close();
  }
}

async function runShortLandscape844Verification(browser, baseUrl) {
  const label = 'landscape-844x390';
  logStep(`Starting ${label} verification...`);
  const context = await browser.newContext({
    viewport: { width: 844, height: 390 },
    hasTouch: true,
    isMobile: true,
    deviceScaleFactor: 2,
  });
  const page = await context.newPage();
  const errors = await attachErrorCollectors(page, label);

  try {
    const res = await page.goto(baseUrl, { waitUntil: 'networkidle' });
    assert(res !== null && res.status() === 200, `[${label}] Expected HTTP 200, got ${res?.status()}`);

    await settleAnimations(page, 450);
    await assertStaticStackIntegrity(page, errors, label);
    await assertNoHorizontalOverflow(page, `${label} initial rest`);
    await assertControlsWithinViewport(page, `${label} initial rest`);

    // Interactive tab & drawer check
    await scrollToSection(page, 'architecture');
    const archSection = page.locator('#architecture');
    await findControl(archSection, /mDNS LAN/i).click();
    await page.waitForTimeout(150);
    assert(
      (await archSection.innerText()).includes('_pocketbridge._tcp.local'),
      `[${label}] ProtocolCanvas mDNS LAN tab did not update text`,
    );

    await scrollToSection(page, 'capabilities');
    const aoaBtn = page
      .locator('#capabilities')
      .locator('button, [role="button"]')
      .filter({ hasText: 'Zero-ADB USB AOA 2.0' })
      .first();
    await aoaBtn.click();
    const dialog = page.locator('[role="dialog"]');
    await waitForDialogSettled(page, dialog);
    await assertNoHorizontalOverflow(page, `${label} CapabilityDrawer open`);
    await assertControlsWithinViewport(page, `${label} CapabilityDrawer open`);
    await dialog.getByRole('button', { name: /close/i }).first().click();
    await dialog.waitFor({ state: 'hidden', timeout: 4_000 });

    await assertFullScrollSweep(page, label);
    errors.assertClean();
    logStep(`${label} verification passed cleanly`);
  } finally {
    await context.close();
  }
}

async function runTabletPortrait768Verification(browser, baseUrl) {
  const label = 'tablet-768x1024';
  logStep(`Starting ${label} verification...`);
  const context = await browser.newContext({
    viewport: { width: 768, height: 1024 },
    hasTouch: true,
    deviceScaleFactor: 2,
  });
  const page = await context.newPage();
  const errors = await attachErrorCollectors(page, label);

  try {
    const res = await page.goto(baseUrl, { waitUntil: 'networkidle' });
    assert(res !== null && res.status() === 200, `[${label}] Expected HTTP 200, got ${res?.status()}`);

    await settleAnimations(page, 500);
    await assertStaticStackIntegrity(page, errors, label);
    await assertNoHorizontalOverflow(page, `${label} initial rest`);
    await assertControlsWithinViewport(page, `${label} initial rest`);

    await page.screenshot({ path: path.join(VERIFICATION_DIR, 'tablet-768x1024.png'), fullPage: false });
    logStep('Captured tablet-768x1024.png');

    await scrollToSection(page, 'architecture');
    const archSection = page.locator('#architecture');
    const canvasBox = await archSection.locator('canvas').first().boundingBox();
    assert(
      canvasBox !== null && canvasBox.width > 200 && canvasBox.width <= 768 && canvasBox.height > 120,
      `[${label}] ProtocolCanvas <canvas> box invalid: ${JSON.stringify(canvasBox)}`,
    );
    await findControl(archSection, /GGML RPC Split/i).click();
    await page.waitForTimeout(150);

    await scrollToSection(page, 'plugins');
    const pluginsSection = page.locator('#plugins');
    await findControl(pluginsSection, /Implemented/i).click();
    await page.waitForTimeout(150);
    await findControl(pluginsSection, /^All/i).click();
    await page.waitForTimeout(150);
    const pluginsBox = await pluginsSection.boundingBox();
    assert(pluginsBox !== null && pluginsBox.height > 200, `[${label}] PluginHubSection invalid box`);

    await assertBenchBadgeWithinViewport(page, 768, label);

    await scrollToSection(page, 'install');
    await findControl(page.locator('#install'), /debian|\.deb/i).click();
    await page.waitForTimeout(150);

    await scrollToSection(page, 'specs');
    const footerBox = await page.locator('#specs').boundingBox();
    assert(footerBox !== null && footerBox.width > 0 && footerBox.height > 100, `[${label}] SpecsFooter invalid box`);

    await assertFullScrollSweep(page, label);
    errors.assertClean();
    logStep(`${label} verification passed cleanly`);
  } finally {
    await context.close();
  }
}

async function runNetbook1024x600Verification(browser, baseUrl) {
  const label = 'netbook-1024x600';
  logStep(`Starting ${label} verification...`);
  const context = await browser.newContext({
    viewport: { width: 1024, height: 600 },
    deviceScaleFactor: 1,
  });
  const page = await context.newPage();
  const errors = await attachErrorCollectors(page, label);

  try {
    const res = await page.goto(baseUrl, { waitUntil: 'networkidle' });
    assert(res !== null && res.status() === 200, `[${label}] Expected HTTP 200, got ${res?.status()}`);

    await settleAnimations(page, 450);
    await assertStaticStackIntegrity(page, errors, label);
    await assertNoHorizontalOverflow(page, `${label} initial rest`);
    await assertControlsWithinViewport(page, `${label} initial rest`);

    // Inline desktop navbar links (min-width: 1024px) must be visible, height <= 64, within [0, 1024]
    const navCheck = await page.evaluate((hrefs) => {
      const header = document.querySelector('header');
      const headerRect = header ? header.getBoundingClientRect() : null;
      const links = hrefs.map((href) => {
        const el = header?.querySelector(`a[href="${href}"]`);
        const rect = el ? el.getBoundingClientRect() : null;
        const style = el ? getComputedStyle(el) : null;
        return {
          href,
          visible: Boolean(el && style && style.display !== 'none' && style.visibility !== 'hidden'),
          left: rect?.left ?? -1,
          right: rect?.right ?? 9999,
          height: rect?.height ?? 0,
        };
      });
      return { headerHeight: headerRect?.height ?? 0, links };
    }, NAV_HREFS);

    assert(
      navCheck.headerHeight > 0 && navCheck.headerHeight <= 64,
      `[${label}] Header height ${navCheck.headerHeight}px exceeds 64px`,
    );
    for (const link of navCheck.links) {
      assert(link.visible, `[${label}] Inline navbar link ${link.href} not visible at 1024px`);
      assert(
        link.left >= 0 && link.right <= 1024 && link.height <= 48,
        `[${label}] Navbar link ${link.href} wrapped or clipped: ${JSON.stringify(link)}`,
      );
    }

    // Verify HeroStage & CapabilityDrawer
    await assertSectionHeadingVisible(page, 'top');
    const inspectBtn = page.getByRole('button', { name: /Inspect AOA 2\.0/i }).first();
    await inspectBtn.click();
    const dialog = page.locator('[role="dialog"]');
    await waitForDialogSettled(page, dialog);
    await assertNoHorizontalOverflow(page, `${label} CapabilityDrawer open`);
    await assertControlsWithinViewport(page, `${label} CapabilityDrawer open`);
    await dialog.getByRole('button', { name: /close/i }).first().click();
    await dialog.waitFor({ state: 'hidden', timeout: 4_000 });

    await assertFullScrollSweep(page, label);
    errors.assertClean();
    logStep(`${label} verification passed cleanly`);
  } finally {
    await context.close();
  }
}

async function runLaptop1280Verification(browser, baseUrl) {
  const label = 'laptop-1280x800';
  logStep(`Starting ${label} verification...`);
  const context = await browser.newContext({
    viewport: { width: 1280, height: 800 },
    deviceScaleFactor: 1,
  });
  const page = await context.newPage();
  const errors = await attachErrorCollectors(page, label);

  try {
    const res = await page.goto(baseUrl, { waitUntil: 'networkidle' });
    assert(res !== null && res.status() === 200, `[${label}] Expected HTTP 200, got ${res?.status()}`);

    await settleAnimations(page, 450);
    await assertStaticStackIntegrity(page, errors, label);
    await assertNoHorizontalOverflow(page, `${label} initial rest`);
    await assertControlsWithinViewport(page, `${label} initial rest`);

    for (const href of NAV_HREFS) {
      const link = page.locator(`header a[href="${href}"]:visible`).first();
      await link.waitFor({ state: 'visible', timeout: 4_000 });
    }
    await assertAllSectionsNonZero(page, label);

    await assertFullScrollSweep(page, label);
    errors.assertClean();
    logStep(`${label} verification passed cleanly`);
  } finally {
    await context.close();
  }
}

async function runUltrawideOr4kVerification(browser, baseUrl, width, height, screenshotName) {
  const label = `display-${width}x${height}`;
  logStep(`Starting ${label} verification...`);
  const context = await browser.newContext({
    viewport: { width, height },
    deviceScaleFactor: 1,
  });
  const page = await context.newPage();
  const errors = await attachErrorCollectors(page, label);

  try {
    const res = await page.goto(baseUrl, { waitUntil: 'networkidle' });
    assert(res !== null && res.status() === 200, `[${label}] Expected HTTP 200, got ${res?.status()}`);

    await settleAnimations(page, 550);
    await assertStaticStackIntegrity(page, errors, label);
    await assertNoHorizontalOverflow(page, `${label} initial rest`);
    await assertControlsWithinViewport(page, `${label} initial rest`);

    if (screenshotName) {
      await page.screenshot({ path: path.join(VERIFICATION_DIR, screenshotName), fullPage: false });
      logStep(`Captured ${screenshotName}`);
    }

    // Verify container centering (<= 1480px)
    const containerMetrics = await page.evaluate((vw) => {
      const containers = Array.from(document.querySelectorAll('main .pb-container')).slice(0, 5);
      return containers.map((el) => {
        const rect = el.getBoundingClientRect();
        return {
          width: Math.round(rect.width),
          centerDelta: Math.round(Math.abs((rect.left + rect.right) / 2 - vw / 2)),
        };
      });
    }, width);
    assert(containerMetrics.length > 0, `[${label}] Expected .pb-container elements`);
    for (const cm of containerMetrics) {
      assert(
        cm.width <= 1480 && cm.centerDelta <= 24,
        `[${label}] Container width/centering out of bounds: ${JSON.stringify(cm)}`,
      );
    }

    // Verify ProtocolCanvas crisp rendering
    await scrollToSection(page, 'architecture');
    const canvasMetrics = await page.evaluate(() => {
      const canvas = document.querySelector('#architecture canvas');
      if (!canvas) return null;
      const rect = canvas.getBoundingClientRect();
      return {
        cssWidth: rect.width,
        cssHeight: rect.height,
        backingWidth: canvas.width,
        backingHeight: canvas.height,
      };
    });
    assert(
      canvasMetrics !== null &&
        canvasMetrics.cssWidth > 200 &&
        canvasMetrics.cssHeight > 150 &&
        canvasMetrics.backingWidth >= Math.floor(canvasMetrics.cssWidth),
      `[${label}] ProtocolCanvas dimensions/crispness invalid: ${JSON.stringify(canvasMetrics)}`,
    );

    await assertAllSectionsNonZero(page, label);
    await assertFullScrollSweep(page, label);
    errors.assertClean();
    logStep(`${label} verification passed cleanly`);
  } finally {
    await context.close();
  }
}

async function main() {
  await fs.mkdir(VERIFICATION_DIR, { recursive: true });

  const externalUrl = process.env.VERIFY_URL?.trim();
  let baseUrl = externalUrl || DEFAULT_URL;
  let startedServer = null;
  let browser = null;

  const onSignal = async (signal) => {
    console.error(`[verify] Received ${signal}, shutting down...`);
    if (browser) await browser.close().catch(() => {});
    if (startedServer) await closeServer(startedServer).catch(() => {});
    process.exit(1);
  };
  process.once('SIGINT', onSignal);
  process.once('SIGTERM', onSignal);

  try {
    if (!externalUrl) {
      const staticPort = await resolveStaticPort();
      const started = await startStaticServer({ host: DEFAULT_HOST, port: staticPort });
      startedServer = started.server;
      baseUrl = started.url;
      logStep(`Static server ready at ${baseUrl}`);
      await waitForHttp200(baseUrl);
    } else {
      logStep(`Using VERIFY_URL=${baseUrl}`);
      await waitForHttp200(baseUrl);
    }

    browser = await chromium.launch({
      executablePath: BRAVE_PATH,
      headless: true,
      args: ['--headless=new', '--no-sandbox', '--disable-gpu'],
    });

    await runDesktopVerification(browser, baseUrl);
    await runMobileVerification(browser, baseUrl);
    await runSmallPhone320Verification(browser, baseUrl);
    await runShortLandscapePhone667Verification(browser, baseUrl);
    await runShortLandscape844Verification(browser, baseUrl);
    await runTabletPortrait768Verification(browser, baseUrl);
    await runNetbook1024x600Verification(browser, baseUrl);
    await runLaptop1280Verification(browser, baseUrl);
    await runUltrawideOr4kVerification(browser, baseUrl, 2560, 1440, 'ultrawide-2560x1440.png');
    await runUltrawideOr4kVerification(browser, baseUrl, 3840, 2160, null);

    logStep(`All checks passed across 10 viewports! Screenshots written to ${VERIFICATION_DIR}`);
  } finally {
    process.removeListener('SIGINT', onSignal);
    process.removeListener('SIGTERM', onSignal);

    if (browser) {
      await browser.close().catch(() => {});
    }
    if (startedServer) {
      await closeServer(startedServer).catch(() => {});
    }
  }
}

main().catch((err) => {
  console.error(`[verify] FAILED: ${err instanceof Error ? err.stack || err.message : String(err)}`);
  process.exit(1);
});

// Pure ES module theme controller for PocketBridge showcase website
export const THEME_STORAGE_KEY = 'pb-theme';

export const THEME_COLOR_BY_MODE = Object.freeze({
  dark: '#1A1D24',
  light: '#F5F5F7',
});

export function getTheme() {
  return document.documentElement.getAttribute('data-theme') === 'light'
    ? 'light'
    : 'dark';
}

export function applyTheme(nextTheme, { persist = true, emit = true } = {}) {
  const normalized = nextTheme === 'light' ? 'light' : 'dark';
  const root = document.documentElement;
  root.setAttribute('data-theme', normalized);
  root.style.colorScheme = normalized;

  const meta = document.querySelector('meta[name="theme-color"]');
  if (meta) {
    meta.setAttribute('content', THEME_COLOR_BY_MODE[normalized]);
  }

  if (persist) {
    try {
      window.localStorage.setItem(THEME_STORAGE_KEY, normalized);
    } catch {
      // Ignore storage failures in restricted browsing contexts
    }
  }

  if (emit) {
    window.dispatchEvent(
      new CustomEvent('pb:themechange', {
        detail: { theme: normalized },
      }),
    );
  }

  return normalized;
}

export function initTheme() {
  let saved = null;
  try {
    saved = window.localStorage.getItem(THEME_STORAGE_KEY);
  } catch {
    saved = null;
  }
  const resolved = saved === 'light' || saved === 'dark' ? saved : 'dark';
  return applyTheme(resolved, { persist: false, emit: false });
}

export function toggleTheme() {
  const next = getTheme() === 'dark' ? 'light' : 'dark';
  return applyTheme(next);
}

export function subscribeThemeChange(listener) {
  if (typeof listener !== 'function') {
    return () => {};
  }
  const handler = (event) => {
    listener(event?.detail?.theme === 'light' ? 'light' : 'dark', event);
  };
  window.addEventListener('pb:themechange', handler);
  return () => {
    window.removeEventListener('pb:themechange', handler);
  };
}

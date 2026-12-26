// Pure vanilla JS ES module entrypoint & application state store
import { findInspectableById } from './data.js';
import {
  bindMagneticButtons,
  initScrollChoreography,
  scrollToSection,
} from './motion.js';
import {
  mountCapabilityDrawer,
  mountCapabilityShelves,
  mountProtocolCanvasSection,
} from './sections-core.js';
import {
  mountBenchmarkCompare,
  mountInstallStrip,
  mountPluginHubSection,
  mountSpecsFooter,
  mountTuiConsoleShowcase,
} from './sections-showcase.js';
import {
  mountAudienceSwitcher,
  mountCategoryShelf,
  mountHeroStage,
  mountNavbar,
} from './sections-top.js';
import {
  applyTheme,
  initTheme,
  subscribeThemeChange,
  toggleTheme,
} from './theme.js';

function bootstrapApp() {
  const initialTheme = initTheme();

  const state = {
    audience: 'all',
    inspectedItem: null,
    theme: initialTheme,
  };

  let navbarCtrl = null;
  let heroCtrl = null;
  let audienceCtrl = null;
  let shelvesCtrl = null;
  let drawerCtrl = null;

  const setAudience = (nextAudience) => {
    const normalized =
      nextAudience === 'end-user' || nextAudience === 'developer'
        ? nextAudience
        : 'all';
    if (state.audience === normalized) return;
    state.audience = normalized;
    navbarCtrl?.setAudience(normalized);
    heroCtrl?.setAudience(normalized);
    audienceCtrl?.setAudience(normalized);
    shelvesCtrl?.setAudience(normalized);
  };

  const handleThemeToggle = () => {
    const nextTheme = toggleTheme();
    state.theme = nextTheme;
    navbarCtrl?.setTheme?.(nextTheme);
    return nextTheme;
  };

  const handleThemeChange = (nextTheme) => {
    const resolvedTheme = applyTheme(nextTheme);
    state.theme = resolvedTheme;
    navbarCtrl?.setTheme?.(resolvedTheme);
    return resolvedTheme;
  };

  const setInspectedItem = (item) => {
    state.inspectedItem = item || null;
    drawerCtrl?.setItem(state.inspectedItem);
  };

  const handleSelectCategory = (targetSectionId, inspectItemId) => {
    scrollToSection(targetSectionId);
    if (inspectItemId) {
      const match = findInspectableById(inspectItemId);
      if (match) {
        setInspectedItem(match);
      }
    }
  };

  navbarCtrl = mountNavbar({
    audience: state.audience,
    theme: state.theme,
    onAudienceChange: setAudience,
    onThemeToggle: handleThemeToggle,
    onThemeChange: handleThemeChange,
    onNavigate: scrollToSection,
  });

  subscribeThemeChange((nextTheme) => {
    const resolvedTheme = nextTheme === 'light' ? 'light' : 'dark';
    state.theme = resolvedTheme;
    navbarCtrl?.setTheme?.(resolvedTheme);
  });

  heroCtrl = mountHeroStage({
    audience: state.audience,
    onQuickLook: setInspectedItem,
    onNavigate: scrollToSection,
  });

  mountCategoryShelf({
    onSelectCategory: handleSelectCategory,
  });

  audienceCtrl = mountAudienceSwitcher({
    audience: state.audience,
    onAudienceChange: setAudience,
  });

  shelvesCtrl = mountCapabilityShelves({
    audience: state.audience,
    onInspectCapability: setInspectedItem,
  });

  mountProtocolCanvasSection();

  mountTuiConsoleShowcase();

  mountPluginHubSection({
    onInspectPlugin: setInspectedItem,
  });

  mountBenchmarkCompare();

  mountInstallStrip();

  mountSpecsFooter({
    onNavigate: scrollToSection,
  });

  drawerCtrl = mountCapabilityDrawer({
    onClose: () => setInspectedItem(null),
  });

  const mainEl = document.getElementById('pb-main') || document;
  initScrollChoreography(mainEl);
  bindMagneticButtons(document);
}

if (document.readyState === 'loading') {
  document.addEventListener('DOMContentLoaded', bootstrapApp, { once: true });
} else {
  bootstrapApp();
}

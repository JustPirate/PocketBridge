// Pure vanilla JS motion & scroll choreography engine (no GSAP or Lenis)
import { isTouchPrimaryDevice, prefersReducedMotion } from './dom.js';

const activeAnimations = new WeakMap();
const revealedElements = new WeakSet();
const boundMagneticElements = new WeakSet();

const EASING = 'cubic-bezier(0.16, 1, 0.3, 1)';

function clearRevealStyles(el) {
  el.style.opacity = '1';
  el.style.transform = '';
  el.style.clipPath = '';
}

function cancelAndSettleElement(el) {
  const anim = activeAnimations.get(el);
  if (anim) {
    try {
      anim.cancel();
    } catch {
      // Ignore already finished/cancelled animations
    }
    activeAnimations.delete(el);
  }
  revealedElements.add(el);
  clearRevealStyles(el);
}

function settleContainerElements(container) {
  if (!container) return;
  if (typeof container.matches === 'function' && container.matches('[data-reveal]')) {
    cancelAndSettleElement(container);
  }
  if (typeof container.querySelectorAll === 'function') {
    container.querySelectorAll('[data-reveal]').forEach((el) => {
      cancelAndSettleElement(el);
    });
  }
}

function resolveTarget(targetOrId) {
  if (!targetOrId) return null;
  if (typeof targetOrId === 'string') {
    const cleanId = targetOrId.replace(/^#/, '');
    return document.getElementById(cleanId);
  }
  if (targetOrId instanceof Element) {
    return targetOrId;
  }
  return null;
}

export function settleSectionNow(targetOrId) {
  const target = resolveTarget(targetOrId);
  if (!target) return;
  settleContainerElements(target);
  if (typeof window !== 'undefined') {
    window.dispatchEvent(
      new CustomEvent('pb:settle-section', {
        detail: { id: target.id || '' },
      }),
    );
  }
}

function runRevealAnimation(el) {
  if (revealedElements.has(el)) return;
  revealedElements.add(el);

  if (prefersReducedMotion() || typeof el.animate !== 'function') {
    clearRevealStyles(el);
    return;
  }

  const kind = el.getAttribute('data-reveal');
  const existing = activeAnimations.get(el);
  if (existing) {
    try {
      existing.cancel();
    } catch {
      // Ignore
    }
    activeAnimations.delete(el);
  }

  const keyframes =
    kind === 'mask'
      ? [
          {
            transform: 'translate3d(0, 16px, 0)',
            clipPath: 'inset(0 0 18% 0)',
            opacity: 1,
          },
          {
            transform: 'translate3d(0, 0, 0)',
            clipPath: 'inset(0 0 0% 0)',
            opacity: 1,
          },
        ]
      : [
          {
            transform: 'translate3d(0, 14px, 0)',
            opacity: 1,
          },
          {
            transform: 'translate3d(0, 0, 0)',
            opacity: 1,
          },
        ];

  const duration = kind === 'mask' ? 620 : 500;
  const anim = el.animate(keyframes, {
    duration,
    easing: EASING,
    fill: 'none',
  });

  activeAnimations.set(el, anim);

  const cleanup = () => {
    if (activeAnimations.get(el) === anim) {
      activeAnimations.delete(el);
    }
    clearRevealStyles(el);
  };

  anim.onfinish = cleanup;
  anim.oncancel = cleanup;
}

export function initScrollChoreography(root = document) {
  const container = root || document;
  const revealNodes = Array.from(container.querySelectorAll('[data-reveal]'));

  if (prefersReducedMotion() || typeof IntersectionObserver === 'undefined') {
    settleContainerElements(container);
    return () => {};
  }

  const observer = new IntersectionObserver(
    (entries) => {
      for (const entry of entries) {
        if (!entry.isIntersecting) continue;
        const el = entry.target;
        observer.unobserve(el);
        runRevealAnimation(el);
      }
    },
    {
      threshold: 0.08,
      rootMargin: '0px 0px -6% 0px',
    },
  );

  const vh = window.innerHeight || 900;
  for (const el of revealNodes) {
    if (revealedElements.has(el)) continue;
    const rect = el.getBoundingClientRect();
    const kind = el.getAttribute('data-reveal');
    if (rect.top < vh * 0.92 && rect.bottom > 0) {
      if (kind === 'mask') {
        runRevealAnimation(el);
      } else {
        revealedElements.add(el);
        clearRevealStyles(el);
      }
    } else {
      observer.observe(el);
    }
  }

  const onSettleEvent = (event) => {
    const sectionId = event?.detail?.id;
    const target = sectionId ? document.getElementById(sectionId) : container;
    if (target) {
      settleContainerElements(target);
      target.querySelectorAll('[data-reveal]').forEach((el) => observer.unobserve(el));
    }
  };

  const mq = window.matchMedia ? window.matchMedia('(prefers-reduced-motion: reduce)') : null;
  const onMotionChange = () => {
    if (prefersReducedMotion()) {
      observer.disconnect();
      settleContainerElements(container);
    }
  };

  window.addEventListener('pb:settle-section', onSettleEvent);
  mq?.addEventListener?.('change', onMotionChange);

  return () => {
    observer.disconnect();
    window.removeEventListener('pb:settle-section', onSettleEvent);
    mq?.removeEventListener?.('change', onMotionChange);
    for (const el of revealNodes) {
      const anim = activeAnimations.get(el);
      if (anim) {
        try {
          anim.cancel();
        } catch {
          // Ignore
        }
        activeAnimations.delete(el);
      }
      clearRevealStyles(el);
    }
  };
}

function getHeaderScrollOffset() {
  const header = document.querySelector('header.pb-navbar') || document.querySelector('header');
  if (!header) return 72;
  const height = header.getBoundingClientRect().height;
  return height > 0 ? Math.round(height + 12) : 72;
}

export function scrollToSection(sectionId) {
  const target = resolveTarget(sectionId);
  if (!target) return;

  settleSectionNow(target);

  const reduced = prefersReducedMotion();
  const offset = getHeaderScrollOffset();
  const top = Math.max(0, Math.round(target.getBoundingClientRect().top + window.scrollY - offset));

  window.scrollTo({
    top,
    behavior: reduced ? 'auto' : 'smooth',
  });

  if (reduced) {
    settleSectionNow(target);
    return;
  }

  let settled = false;
  let timerId = null;

  const finish = () => {
    if (settled) return;
    settled = true;
    if (timerId !== null) {
      window.clearTimeout(timerId);
    }
    window.removeEventListener('scrollend', finish);
    settleSectionNow(target);
  };

  window.addEventListener('scrollend', finish, { once: true });
  timerId = window.setTimeout(finish, 420);
}

export function bindMagneticButtons(root = document, options = {}) {
  const container = root || document;
  const defaultStrength = Number.isFinite(options.strength) ? options.strength : 5;
  const elements = Array.from(container.querySelectorAll('[data-magnetic]'));
  const cleanups = [];

  const isMagneticEnabled = () => {
    if (prefersReducedMotion()) return false;
    if (window.matchMedia?.('(pointer: coarse)').matches) return false;
    if (isTouchPrimaryDevice()) return false;
    return true;
  };

  for (const el of elements) {
    if (boundMagneticElements.has(el)) continue;
    boundMagneticElements.add(el);

    const inner = el.querySelector('.pb-magnetic-inner') || el;
    const strength = Number(el.dataset.magneticStrength) || defaultStrength;

    const resetTransform = () => {
      inner.style.transition = `transform 260ms ${EASING}`;
      inner.style.transform = 'translate3d(0, 0, 0)';
    };

    const onPointerMove = (event) => {
      if (!isMagneticEnabled()) {
        inner.style.transform = '';
        return;
      }
      if (event.pointerType && event.pointerType !== 'mouse' && event.pointerType !== 'pen') {
        return;
      }
      const rect = el.getBoundingClientRect();
      if (rect.width <= 0 || rect.height <= 0) return;

      const relX = (event.clientX - (rect.left + rect.width / 2)) / (rect.width / 2);
      const relY = (event.clientY - (rect.top + rect.height / 2)) / (rect.height / 2);
      const clampedX = Math.max(-1, Math.min(1, relX));
      const clampedY = Math.max(-1, Math.min(1, relY));

      const x = (clampedX * strength).toFixed(2);
      const y = (clampedY * strength).toFixed(2);

      inner.style.transition = `transform 110ms ${EASING}`;
      inner.style.transform = `translate3d(${x}px, ${y}px, 0)`;
    };

    const onPointerLeave = () => {
      if (!isMagneticEnabled()) {
        inner.style.transform = '';
        return;
      }
      resetTransform();
    };

    el.addEventListener('pointermove', onPointerMove);
    el.addEventListener('pointerleave', onPointerLeave);
    el.addEventListener('pointercancel', onPointerLeave);

    cleanups.push(() => {
      el.removeEventListener('pointermove', onPointerMove);
      el.removeEventListener('pointerleave', onPointerLeave);
      el.removeEventListener('pointercancel', onPointerLeave);
      inner.style.transform = '';
      inner.style.transition = '';
    });
  }

  return () => {
    for (const fn of cleanups) fn();
  };
}

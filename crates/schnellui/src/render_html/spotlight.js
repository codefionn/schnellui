(() => {
// Spotlight placement for the HTML backend. The markup and stylesheet already
// position a spotlight with CSS anchor positioning where the browser has it; this
// script computes the same layout from getBoundingClientRect, mirrors the
// retained renderer's placement rules (below, above, end, start; flip; clamp;
// arrow aimed at the target's centre) and writes the result into a constructed
// stylesheet. Nothing in the DOM changes, so DOM reconciliation still compares
// equal. Without script, the CSS alone shows the highlight and callout.
if (globalThis.__schnelluiSpotlights) return;

const MARGIN = 12;
// How far the arrow's tip sticks out of the callout, and the air between it and
// the hole; the sizes themselves are the `--sui-spot-*` tokens.
const ARROW_AIR = 4;
const ORDER = ['below', 'above', 'end', 'start'];
const OPPOSITE = { below: 'above', above: 'below', end: 'start', start: 'end' };

let sheet = null;
let fallbackStyle = null;
let applied = '';
let scheduled = 0;
let observer = null;

function rectOf(element) {
  const rect = element.getBoundingClientRect();
  if (rect.width > 0 && rect.height > 0) return rect;
  if (getComputedStyle(element).display === 'contents') {
    for (const child of element.children) {
      const inner = rectOf(child);
      if (inner) return inner;
    }
  }
  return null;
}

// The part of the target that is on screen, or null.
function visibleRect(element, view) {
  const rect = rectOf(element);
  if (!rect) return null;
  const x = Math.max(rect.left, 0);
  const y = Math.max(rect.top, 0);
  const right = Math.min(rect.right, view.width);
  const bottom = Math.min(rect.bottom, view.height);
  return right > x && bottom > y ? { x, y, width: right - x, height: bottom - y } : null;
}

function place(view, hole, size, wanted, gap) {
  const inner = {
    x: MARGIN,
    y: MARGIN,
    right: Math.max(view.width - MARGIN, MARGIN),
    bottom: Math.max(view.height - MARGIN, MARGIN),
  };
  const hx = hole.x + hole.width;
  const hy = hole.y + hole.height;
  const slack = {
    below: inner.bottom - (hy + gap) - size.height,
    above: hole.y - gap - inner.y - size.height,
    end: inner.right - (hx + gap) - size.width,
    start: hole.x - gap - inner.x - size.width,
  };
  const fits = side => slack[side] >= 0;
  let side;
  if (wanted !== 'auto' && fits(wanted)) side = wanted;
  else if (wanted !== 'auto' && fits(OPPOSITE[wanted])) side = OPPOSITE[wanted];
  else {
    side = ORDER.find(fits);
    if (!side) side = ORDER.reduce((best, s) => (slack[s] > slack[best] ? s : best), ORDER[0]);
  }
  const centreX = hole.x + hole.width / 2 - size.width / 2;
  const centreY = hole.y + hole.height / 2 - size.height / 2;
  let x;
  let y;
  if (side === 'below') { x = centreX; y = hy + gap; }
  else if (side === 'above') { x = centreX; y = hole.y - gap - size.height; }
  else if (side === 'end') { x = hx + gap; y = centreY; }
  else { x = hole.x - gap - size.width; y = centreY; }
  x = Math.max(Math.min(x, inner.right - size.width), inner.x);
  y = Math.max(Math.min(y, inner.bottom - size.height), inner.y);
  return { x, y, side };
}

// The arrow's centre on the callout edge facing the target.
function arrowAt(callout, hole, side, radius, reach) {
  const inset = radius + reach + 2;
  const along = (target, start, extent) => {
    const lo = start + inset;
    const hi = start + extent - inset;
    return lo > hi ? start + extent / 2 : Math.min(Math.max(target, lo), hi);
  };
  const cx = hole.x + hole.width / 2;
  const cy = hole.y + hole.height / 2;
  if (side === 'below') return { x: along(cx, callout.x, callout.width), y: callout.y };
  if (side === 'above') return { x: along(cx, callout.x, callout.width), y: callout.y + callout.height };
  if (side === 'end') return { x: callout.x, y: along(cy, callout.y, callout.height) };
  return { x: callout.x + callout.width, y: along(cy, callout.y, callout.height) };
}

// Borders on the arrow's outer edges: the square is turned 45 degrees, so the
// two borders that meet at the tip draw its outline.
const ARROW_BORDERS = {
  below: '1px 0 0 1px',
  above: '0 1px 1px 0',
  end: '0 0 1px 1px',
  start: '1px 1px 0 0',
};

const px = value => Math.round(value * 100) / 100 + 'px';
const box = (x, y, w, h) =>
  'left:' + px(x) + '!important;top:' + px(y) + '!important;width:' + px(w) +
  '!important;height:' + px(h) + '!important;right:auto!important;bottom:auto!important;';

function rulesFor(element, view) {
  const target = element.getAttribute('data-sui-target');
  const selector = '[data-sui-target="' + target + '"]';
  // The tokens: the theme's on :root, an instance's on the layer itself.
  const token = (name, fallback) => {
    const value = parseFloat(getComputedStyle(element).getPropertyValue('--sui-spot-' + name));
    return Number.isFinite(value) ? value : fallback;
  };
  const padding = token('pad', 6);
  const reach = token('arrow', 7);
  const wanted = element.getAttribute('data-sui-placement') || 'auto';
  const calloutElement = element.querySelector('.sui-spotlight-callout');
  const arrowElement = calloutElement && calloutElement.querySelector('.sui-spotlight-arrow');
  const targetElement = document.querySelector('[data-sui-ref="' + target + '"]');
  const seen = targetElement ? visibleRect(targetElement, view) : null;
  const hole = seen && {
    x: seen.x - padding,
    y: seen.y - padding,
    width: seen.width + 2 * padding,
    height: seen.height + 2 * padding,
  };
  let css = '';
  const none = ' {display:none!important}';
  if (hole) {
    css += selector + ' .sui-spotlight-box{display:block!important;' +
      box(hole.x, hole.y, hole.width, hole.height) + '}';
    css += selector + ' .sui-spotlight-pane-full' + none;
    const hx = hole.x + hole.width;
    const hy = hole.y + hole.height;
    const panes = {
      top: [0, 0, view.width, Math.max(hole.y, 0)],
      bottom: [0, hy, view.width, Math.max(view.height - hy, 0)],
      left: [0, hole.y, Math.max(hole.x, 0), hole.height],
      right: [hx, hole.y, Math.max(view.width - hx, 0), hole.height],
    };
    for (const name in panes) {
      css += selector + ' .sui-spotlight-pane-' + name + '{display:block!important;' +
        box(...panes[name]) + '}';
    }
  } else {
    css += selector + ' .sui-spotlight-box' + none;
    for (const name of ['top', 'bottom', 'left', 'right']) {
      css += selector + ' .sui-spotlight-pane-' + name + none;
    }
    css += selector + ' .sui-spotlight-pane-full{display:block!important;left:0!important;' +
      'top:0!important;right:0!important;bottom:0!important}';
  }
  if (calloutElement) {
    const rect = calloutElement.getBoundingClientRect();
    const size = { width: rect.width, height: rect.height };
    let spot;
    if (hole) {
      spot = place(view, hole, size, wanted, arrowElement ? reach + ARROW_AIR : token('gap-plain', 8));
    } else {
      spot = {
        x: (view.width - size.width) / 2,
        y: (view.height - size.height) / 2,
        side: null,
      };
    }
    css += selector + ' .sui-spotlight-callout{left:' + px(spot.x) + '!important;top:' +
      px(spot.y) + '!important;right:auto!important;bottom:auto!important;margin:0!important;' +
      'position-area:none!important;position-try-fallbacks:none!important;' +
      'justify-self:normal!important;align-self:normal!important}';
    if (arrowElement) {
      if (hole && spot.side) {
        const radius = parseFloat(getComputedStyle(calloutElement).borderTopLeftRadius) || 0;
        const placed = { x: spot.x, y: spot.y, width: size.width, height: size.height };
        const at = arrowAt(placed, hole, spot.side, radius, reach);
        const half = arrowElement.offsetWidth / 2 || 5;
        // Offsets are from the callout's padding edge, inside its 1px border.
        css += selector + ' .sui-spotlight-arrow{display:block!important;left:' +
          px(at.x - spot.x - 1 - half) + '!important;top:' + px(at.y - spot.y - 1 - half) +
          '!important;border-width:' + ARROW_BORDERS[spot.side] + '!important}';
      } else {
        css += selector + ' .sui-spotlight-arrow' + none;
      }
    }
  }
  return css;
}

function apply(css) {
  if (css === applied) return;
  applied = css;
  try {
    if (!sheet && typeof CSSStyleSheet === 'function' && 'adoptedStyleSheets' in document) {
      sheet = new CSSStyleSheet();
      document.adoptedStyleSheets = [...document.adoptedStyleSheets, sheet];
    }
    if (sheet) {
      sheet.replaceSync(css);
      return;
    }
  } catch (_) {
    sheet = null;
  }
  if (!fallbackStyle) {
    fallbackStyle = document.createElement('style');
    fallbackStyle.id = 'schnellui-spotlight-styles';
    document.head.appendChild(fallbackStyle);
  }
  fallbackStyle.textContent = css;
}

function layout() {
  scheduled = 0;
  const elements = document.querySelectorAll('.sui-spotlight[data-sui-target]');
  const view = {
    width: document.documentElement.clientWidth,
    height: document.documentElement.clientHeight,
  };
  let css = '';
  for (const element of elements) {
    css += rulesFor(element, view);
    if (observer) {
      const target = document.querySelector(
        '[data-sui-ref="' + element.getAttribute('data-sui-target') + '"]');
      if (target) observer.observe(target);
      const callout = element.querySelector('.sui-spotlight-callout');
      if (callout) observer.observe(callout);
    }
  }
  apply(css);
}

function schedule() {
  if (!scheduled) scheduled = requestAnimationFrame(layout);
}

if (typeof ResizeObserver === 'function') {
  observer = new ResizeObserver(schedule);
  observer.observe(document.documentElement);
}
window.addEventListener('resize', schedule);
window.addEventListener('scroll', schedule, { capture: true, passive: true });
window.addEventListener('load', layout);
if (document.fonts && document.fonts.ready) document.fonts.ready.then(layout);

// Escape dismisses the topmost spotlight through its hidden dismiss element,
// which carries the same Rust binding as a press on the dim.
document.addEventListener('keydown', event => {
  if (event.key !== 'Escape' || event.defaultPrevented) return;
  const all = document.querySelectorAll('.sui-spotlight .sui-spotlight-esc');
  const last = all[all.length - 1];
  if (!last) return;
  event.preventDefault();
  last.click();
});

globalThis.__schnelluiSpotlights = layout;
layout();
})()

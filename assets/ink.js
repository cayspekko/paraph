// Ink in the browser: read it, draw it as SVG, capture it from a pen.
//
// The format is described in src/ink.rs, which draws the same curves as PDF.
// The two must agree: a stroke runs from its first point to its last, curving
// through the midpoints in between.

const SVG = 'http://www.w3.org/2000/svg';
const PEN = 2.6;   // nib width, in CSS pixels
const UNITS = 10;  // ink units per CSS pixel: a tenth of a pixel is precise enough

export function parseInk(text) {
  const [head, ...strokes] = text.split(';');
  const [width, height, pen] = head.split(' ').map(Number);
  return { width, height, pen, strokes: strokes.map(stroke => stroke.split(' ').map(point => point.split(',').map(Number))) };
}

export function pathOf(points) {
  let d = `M${points[0].join(' ')}`;
  for (let i = 1; i < points.length - 1; i++) {
    const [x, y] = points[i], [nextX, nextY] = points[i + 1];
    d += `Q${x} ${y} ${(x + nextX) / 2} ${(y + nextY) / 2}`;
  }
  return `${d}L${points.at(-1).join(' ')}`;  // for a lone point this is a dot, thanks to round caps
}

/** Draw ink into an SVG element, a new one unless given. */
export function drawInk(text, svg = document.createElementNS(SVG, 'svg')) {
  const ink = parseInk(text);
  const path = document.createElementNS(SVG, 'path');
  path.setAttribute('d', ink.strokes.map(pathOf).join(''));
  path.setAttribute('stroke-width', ink.pen);
  svg.setAttribute('viewBox', `0 0 ${ink.width} ${ink.height}`);
  svg.classList.add('ink');
  svg.replaceChildren(path);
  return svg;
}

/** Draw every `<svg class="ink" data-ink="…">` the server sent. */
export function hydrate() {
  for (const svg of document.querySelectorAll('svg[data-ink]')) drawInk(svg.dataset.ink, svg);
}

/** Crop strokes to the box they occupy and write them in the ink format. */
function encode(strokes) {
  let [left, top, right, bottom] = [Infinity, Infinity, -Infinity, -Infinity];
  for (const [x, y] of strokes.flat()) {
    [left, top, right, bottom] = [Math.min(left, x - PEN), Math.min(top, y - PEN), Math.max(right, x + PEN), Math.max(bottom, y + PEN)];
  }
  const units = value => Math.round(value * UNITS);
  const head = [right - left, bottom - top, PEN].map(units).join(' ');
  return [head, ...strokes.map(stroke => stroke.map(([x, y]) => `${units(x - left)},${units(y - top)}`).join(' '))].join(';');
}

/**
 * Open the signature pad. Resolves to `{ name, ink }`, or null if dismissed.
 * What is drawn on screen is exactly what will be saved: the pad renders with
 * the same `pathOf` used everywhere else.
 */
export function openPad({ title, label, placeholder = '', name = '' }) {
  const dialog = document.createElement('dialog');
  dialog.innerHTML = `
    <form method="dialog">
      <h2></h2>
      <div class="surface"><svg class="ink"></svg></div>
      <label><span></span><input required maxlength="80" autocomplete="off"></label>
      <footer>
        <button type="button" class="quiet" data-do="clear">Clear</button>
        <span class="spacer"></span>
        <button type="button" data-do="cancel">Cancel</button>
        <button class="primary" value="save" disabled>Save</button>
      </footer>
    </form>`;
  const $ = selector => dialog.querySelector(selector);
  const [surface, svg, input, save] = [$('.surface'), $('svg'), $('input'), $('[value=save]')];
  $('h2').textContent = title;
  $('label span').textContent = label;
  Object.assign(input, { placeholder, value: name });

  const strokes = [];
  let stroke = null, path = null;
  const point = event => {
    const box = surface.getBoundingClientRect();
    const within = (value, size) => Math.round(Math.min(Math.max(value, 0), size) * UNITS) / UNITS;
    return [within(event.clientX - box.left, box.width), within(event.clientY - box.top, box.height)];
  };

  surface.addEventListener('pointerdown', event => {
    if (event.button) return;
    event.preventDefault();
    surface.setPointerCapture(event.pointerId);
    strokes.push(stroke = [point(event)]);
    path = document.createElementNS(SVG, 'path');
    path.setAttribute('stroke-width', PEN);
    path.setAttribute('d', pathOf(stroke));
    svg.append(path);
    save.disabled = false;
  });
  surface.addEventListener('pointermove', event => {
    if (!stroke) return;
    const samples = event.getCoalescedEvents?.() ?? [];
    for (const sample of samples.length ? samples : [event]) {
      const [x, y] = point(sample), [lastX, lastY] = stroke.at(-1);
      if (Math.hypot(x - lastX, y - lastY) >= 1.5) stroke.push([x, y]);
    }
    path.setAttribute('d', pathOf(stroke));
  });
  for (const lift of ['pointerup', 'pointercancel']) surface.addEventListener(lift, () => stroke = null);

  $('[data-do=cancel]').onclick = () => dialog.close('cancel');
  $('[data-do=clear]').onclick = () => {
    strokes.length = 0;
    svg.replaceChildren();
    save.disabled = true;
  };

  return new Promise(resolve => {
    dialog.addEventListener('close', () => {
      dialog.remove();
      resolve(dialog.returnValue === 'save' && strokes.length ? { name: input.value.trim(), ink: encode(strokes) } : null);
    });
    document.body.append(dialog);
    dialog.showModal();
  });
}

// The editor: show the pages, put ink on them, keep the server in step.
//
// A placement is { page, x, y, w, h, ink } with x, y, w, h as fractions of the
// page as displayed. Fractions survive zooming and resizing untouched, and are
// exactly what the server needs to stamp the PDF (see src/pdf.rs).

import { getDocument, GlobalWorkerOptions } from './pdf.min.mjs';
import { drawInk, hydrate, openPad, parseInk } from './ink.js';

GlobalWorkerOptions.workerSrc = new URL('./pdf.worker.min.mjs', import.meta.url).href;

const $ = selector => document.querySelector(selector);
const make = (tag, className) => Object.assign(document.createElement(tag), { className });
const clamp = (value, low, high) => Math.min(Math.max(value, low), Math.max(low, high));

const [editor, desk, slips, status] = [$('#editor'), $('#desk'), $('#slips'), $('#status')];
const { base, role } = editor.dataset;
let signer = editor.dataset.signer;

const layers = [];      // one transparent overlay per page
const placements = [];  // everything on the document; only `mine` can be changed
let armed = null;       // ink waiting to be placed
let selected = null;

// ─── Pages ──────────────────────────────────────────────────────────────────

const pdf = await getDocument({ url: `${base}/original.pdf` }).promise.catch(() => null);
if (!pdf) desk.firstElementChild.textContent = 'This document could not be opened.';
else desk.replaceChildren();

// Pages are laid out at once but painted only as they approach the screen.
const painters = new Map();
const nearby = new IntersectionObserver(entries => {
  for (const { target, isIntersecting } of entries) {
    if (!isIntersecting) continue;
    nearby.unobserve(target);
    painters.get(target)();
  }
}, { rootMargin: '100% 0px' });

for (let number = 1; number <= (pdf?.numPages ?? 0); number++) {
  const page = await pdf.getPage(number);
  const { width, height } = page.getViewport({ scale: 1 });
  const [sheet, canvas, layer] = [make('section', 'sheet'), make('canvas'), make('div', 'layer')];
  sheet.style.aspectRatio = `${width} / ${height}`;
  sheet.append(canvas, layer);
  desk.append(sheet);

  painters.set(sheet, () => {
    const viewport = page.getViewport({ scale: Math.min(3, sheet.clientWidth * devicePixelRatio / width) });
    [canvas.width, canvas.height] = [viewport.width, viewport.height];
    page.render({ canvasContext: canvas.getContext('2d'), viewport });
  });
  nearby.observe(sheet);

  const index = layers.push(layer) - 1;
  layer.addEventListener('pointermove', event => armed && hover(layer, event));
  layer.addEventListener('pointerleave', () => ghost.remove());
  layer.addEventListener('click', event => {
    if (armed) place(index, layer, event);
    else if (event.target === layer) select(null);
  });
}

// ─── Placements ─────────────────────────────────────────────────────────────

const lay = (box, { x, y, w, h }) => Object.assign(box.style, { left: `${x * 100}%`, top: `${y * 100}%`, width: `${w * 100}%`, height: `${h * 100}%` });

function mount(placement) {
  const box = placement.box = make('div', 'placed');
  box.append(drawInk(placement.ink));
  lay(box, placement);
  layers[placement.page]?.append(box);
  if (!placement.mine) {
    box.classList.add('locked');
    box.title = `Signed by ${placement.signer}`;
    return;
  }

  const [grip, remove] = [make('i', 'grip'), make('button', 'remove')];
  Object.assign(remove, { textContent: '×', title: 'Remove' });
  box.append(grip, remove);
  remove.addEventListener('click', event => {
    event.stopPropagation();
    discard(placement);
  });
  box.addEventListener('pointerdown', event => {
    if (event.target === remove || event.button) return;
    event.preventDefault();
    select(placement);
    drag(placement, event, event.target === grip);
  });
}

/** Move a placement, or resize it from its corner, until the pointer lifts. */
function drag(placement, down, resizing) {
  const { box } = placement;
  const page = layers[placement.page].getBoundingClientRect();
  const [from, shape, done] = [{ ...placement }, placement.h / placement.w, new AbortController()];

  const move = event => {
    const [dx, dy] = [(event.clientX - down.clientX) / page.width, (event.clientY - down.clientY) / page.height];
    if (resizing) {
      placement.w = clamp(from.w + dx, .03, Math.min(1 - from.x, (1 - from.y) / shape));
      placement.h = placement.w * shape;
    } else {
      placement.x = clamp(from.x + dx, 0, 1 - from.w);
      placement.y = clamp(from.y + dy, 0, 1 - from.h);
    }
    lay(box, placement);
  };
  const lift = () => {
    done.abort();
    save();
  };
  box.setPointerCapture(down.pointerId);
  box.addEventListener('pointermove', move, done);
  box.addEventListener('pointerup', lift, done);
  box.addEventListener('pointercancel', lift, done);
}

function select(placement) {
  selected?.box.classList.remove('selected');
  selected = placement;
  selected?.box.classList.add('selected');
}

function discard(placement) {
  placement.box.remove();
  placements.splice(placements.indexOf(placement), 1);
  if (selected === placement) selected = null;
  save();
}

// ─── Placing new ink ────────────────────────────────────────────────────────

const ghost = make('div', 'ghost');

/** Where the armed ink would land if dropped under the pointer: about a signature line tall. */
function landing(layer, event) {
  const page = layer.getBoundingClientRect(), ink = parseInk(armed);
  const w = Math.min(.3, .07 * (ink.width / ink.height) * (page.height / page.width));
  const h = w * (ink.height / ink.width) * (page.width / page.height);
  return {
    w, h,
    x: clamp((event.clientX - page.left) / page.width - w / 2, 0, 1 - w),
    y: clamp((event.clientY - page.top) / page.height - h / 2, 0, 1 - h),
  };
}

function hover(layer, event) {
  if (ghost.parentNode !== layer) layer.append(ghost);
  lay(ghost, landing(layer, event));
}

function place(page, layer, event) {
  const placement = { page, ink: armed, mine: true, ...landing(layer, event) };
  placements.push(placement);
  mount(placement);
  arm(null);
  select(placement);
  save();
}

function arm(ink) {
  armed = ink;
  ghost.remove();
  if (ink) ghost.replaceChildren(drawInk(ink));
  editor.classList.toggle('arming', !!ink);
  for (const slip of slips.children) slip.classList.toggle('armed', !!ink && slip.dataset.ink === ink);
}

// ─── The tray ───────────────────────────────────────────────────────────────

function addSlip(ink, name) {
  const slip = make('button', 'slip');
  slip.dataset.ink = ink;
  slip.append(drawInk(ink), Object.assign(make('span'), { textContent: name }));
  slips.append(slip);
}

slips.addEventListener('click', event => {
  const ink = event.target.closest('.slip')?.dataset.ink;
  if (ink) arm(armed === ink ? null : ink);
});

$('#draw').addEventListener('click', async () => {
  const made = await openPad(role === 'owner'
    ? { title: 'New signature', label: 'Label', placeholder: 'Full signature, initials…', name: 'My signature' }
    : { title: 'Draw your signature', label: 'Your full name', placeholder: 'As it should appear on the record', name: signer });
  if (!made) return;
  if (role === 'owner') {
    await fetch(`/signatures?name=${encodeURIComponent(made.name)}`, { method: 'POST', body: made.ink });
  } else {
    signer = made.name;
    if (placements.some(placement => placement.mine)) save();
  }
  addSlip(made.ink, made.name);
  arm(made.ink);
});

$('#share')?.addEventListener('click', async () => {
  const reply = await fetch(`${base}/link`, { method: 'POST' });
  if (!reply.ok) return;
  const dialog = make('dialog');
  dialog.innerHTML = `
    <form method="dialog">
      <h2>Signing link</h2>
      <p>Anyone with this link can add their signature to this document — no account needed. It works for one week. Make a fresh link for each person, so their signatures stay their own.</p>
      <input readonly>
      <footer><span class="spacer"></span><button>Done</button><button type="button" class="primary">Copy link</button></footer>
    </form>`;
  const [input, copy] = [dialog.querySelector('input'), dialog.querySelector('.primary')];
  input.value = location.origin + await reply.text();
  input.addEventListener('focus', () => input.select());
  copy.addEventListener('click', async () => {
    await navigator.clipboard.writeText(input.value);
    copy.textContent = 'Copied';
  });
  dialog.addEventListener('close', () => dialog.remove());
  document.body.append(dialog);
  dialog.showModal();
});

// ─── Saving ─────────────────────────────────────────────────────────────────
//
// Every change schedules a save of *all* of this holder's placements. Sending
// the whole set makes saves idempotent: order and retries cannot corrupt it.

let timer = 0, unsaved = false, saving = Promise.resolve();

function save() {
  unsaved = true;
  status.textContent = 'Saving…';
  clearTimeout(timer);
  timer = setTimeout(flush, 250);
}

function flush() {
  clearTimeout(timer);
  if (!unsaved) return saving;
  unsaved = false;
  const body = placements
    .filter(placement => placement.mine)
    .map(({ page, x, y, w, h, ink }) => [page, ...[x, y, w, h].map(n => n.toFixed(5)), ink].join('\t'))
    .join('\n');
  return saving = saving
    .then(() => fetch(`${base}/placements?by=${encodeURIComponent(signer)}`, { method: 'PUT', body }))
    .then(reply => {
      if (!reply.ok) throw reply;
      if (!unsaved) status.textContent = 'Saved';
    })
    .catch(() => {
      unsaved = true;
      status.textContent = 'Not saved yet — retrying';
      timer = setTimeout(flush, 3000);
    });
}

// A download must include the latest change, so it waits for the save to land.
$('#download').addEventListener('click', async event => {
  event.preventDefault();
  const { href } = event.currentTarget;
  await flush();
  location.assign(href);
});

addEventListener('keydown', event => {
  if (event.target.closest?.('input, dialog')) return;
  if (event.key === 'Escape') (arm(null), select(null));
  if (selected && (event.key === 'Backspace' || event.key === 'Delete')) {
    event.preventDefault();
    discard(selected);
  }
});

// ─── Begin ──────────────────────────────────────────────────────────────────

const read = (id, mine) => $(id).textContent.split('\n').filter(Boolean).map(line => {
  const [page, x, y, w, h, ink, signer] = line.split('\t');
  return { page: +page, x: +x, y: +y, w: +w, h: +h, ink, signer, mine };
});

hydrate();
placements.push(...read('#theirs', false), ...read('#mine', true));
placements.forEach(mount);
// A guest returning to their link finds the ink they already used.
if (role === 'guest') new Set(placements.filter(p => p.mine).map(p => p.ink)).forEach(ink => addSlip(ink, signer));

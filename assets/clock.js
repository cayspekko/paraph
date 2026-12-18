// The clock: a timestamp is today's date, written in ink.
//
// A timestamp is not text and not an image. It is ink like any signature (see
// ink.js), only written by rule instead of by hand — so it is placed, moved,
// saved and drawn into the PDF by exactly the code that handles signatures.
// All that is new is here: the characters of a date such as `2026-12-17` or
// `Dec 17, 2026`, as strokes. It says the day and never the time of day.
//
// Glyphs live on a grid, y downwards: capitals and figures stand from 0 to 16,
// small letters from 5.6, and tails hang to 21. Ink curves through the
// midpoints between a stroke's points (`pathOf` in ink.js), so a point given
// twice makes a sharp corner.

const UNIT = 20;   // ink units per grid square
const PEN = 1.5;   // nib width, in grid squares
const GAP = 3.2;   // between one glyph and the next
const SPACE = 5.5; // between one word and the next, on top of the gap

/** How tall a date without tails stands, in ink units: what the editor sizes a timestamp by. */
export const LINE = (16 + 2 * PEN) * UNIT;

/** Points along an ellipse between two angles in degrees: 0 is east, 90 is south. */
function arc(cx, cy, rx, ry, from, to) {
  const steps = Math.ceil(Math.abs(to - from) / 18);
  return Array.from({ length: steps + 1 }, (_, i) => {
    const angle = (from + (to - from) * i / steps) * Math.PI / 180;
    return [cx + rx * Math.cos(angle), cy + ry * Math.sin(angle)];
  });
}

// Shapes that several glyphs share.
const six = [...arc(8.3, 10.9, 8.1, 10.9, -100, -180), ...arc(4.6, 10.9, 4.4, 5.1, 180, -180).slice(1)];
const five = arc(4.2, 10.9, 4.6, 5.1, -134, 150);
const eye = arc(4.2, 10.8, 3.9, 5.2, -7, -310);
const round = cx => arc(cx, 10.8, 3.8, 5.2, -90, 270);  // the bowl of a small letter
const arch = to => arc(4.1, 9.6, 3.3, 4, 180, to);       // the shoulder of n and r

const GLYPHS = {
  0: [arc(4.5, 8, 4.3, 8, -90, 270)],
  1: [[[1.4, 3.6], [5.2, 0], [5.2, 0], [5.2, 16]]],
  2: [[...arc(4.5, 4.4, 4.2, 4.4, -165, 45), [0.4, 16], [0.4, 16], [8.9, 16]]],
  3: [[...arc(4.2, 4.1, 4, 4.1, -150, 90), ...arc(4.2, 12.1, 4.6, 3.9, -90, 150)]],
  4: [[[6.4, 16], [6.4, 0], [6.4, 0], [0.3, 11.4], [0.3, 11.4], [9, 11.4]]],
  5: [[[8.1, 0], [1.5, 0], [1.5, 0], five[0], ...five]],
  6: [six],
  7: [[[0.3, 0], [8.9, 0], [8.9, 0], [3.2, 16]]],
  8: [[...arc(4.5, 4.1, 3.8, 4.1, 90, -270), ...arc(4.5, 12.1, 4.5, 3.9, -90, 270).slice(1)]],
  9: [six.map(([x, y]) => [9 - x, 16 - y])],  // a 6, turned around

  '-': [[[1.3, 9], [6.3, 9]]],
  '/': [[[5.4, 0], [0.6, 16]]],
  '.': [[[1.5, 15.3], [1.5, 16]]],
  ',': [[[1.8, 15.3], [1.8, 16.6], [0.7, 19]]],
  ' ': [],

  // Only the letters that the months' short names are made of.
  A: [[[0.3, 16], [5, 0], [5, 0], [9.7, 16]], [[1.9, 10.6], [8.1, 10.6]]],
  D: [[[0.6, 16], [0.6, 0], [0.6, 0], ...arc(3.4, 8, 5.4, 8, -90, 90), [0.6, 16]]],
  F: [[[0.8, 16], [0.8, 0], [0.8, 0], [8, 0]], [[0.8, 7.6], [6.4, 7.6]]],
  J: [[[6.5, 0], ...arc(3.5, 11.5, 3, 4.5, 0, 160)]],
  M: [[[0.8, 16], [0.8, 0], [0.8, 0], [5.6, 11], [5.6, 11], [10.4, 0], [10.4, 0], [10.4, 16]]],
  N: [[[0.8, 16], [0.8, 0], [0.8, 0], [8.8, 16], [8.8, 16], [8.8, 0]]],
  O: [arc(4.9, 8, 4.7, 8, -90, 270)],
  S: [[...arc(4.5, 4.2, 3.9, 4.2, -25, -270), ...arc(4.5, 12.2, 4.3, 3.8, -90, 160).slice(1)]],
  a: [round(4.3), [[8.1, 5.6], [8.1, 16]]],
  b: [[[0.5, 0], [0.5, 16]], round(4.3)],
  c: [arc(4.2, 10.8, 3.9, 5.2, -50, -310)],
  e: [[[0.5, 10.2], eye[0], ...eye]],
  g: [round(4.3), [[8.1, 5.6], ...arc(4.5, 17.3, 3.6, 3.9, 0, 150)]],
  l: [[[0.9, 0], [0.9, 16]]],
  n: [[[0.8, 5.6], [0.8, 16]], [...arch(360), [7.4, 16]]],
  o: [arc(4.3, 10.8, 4, 5.2, -90, 270)],
  p: [[[0.5, 5.6], [0.5, 21]], round(4.3)],
  r: [[[0.8, 5.6], [0.8, 16]], arch(310)],
  t: [[[2.6, 1.8], ...arc(5.2, 13.2, 2.6, 2.8, 180, 60)], [[0.3, 5.6], [5.6, 5.6]]],
  u: [[[0.8, 5.6], ...arc(4.1, 12, 3.3, 4, 180, 0)], [[7.4, 5.6], [7.4, 16]]],
  v: [[[0.4, 5.6], [3.9, 16], [3.9, 16], [7.4, 5.6]]],
  y: [[[0.4, 5.6], [3.9, 16]], [[7.4, 5.6], [2.2, 21]]],
};

const MONTHS = 'Jan Feb Mar Apr May Jun Jul Aug Sep Oct Nov Dec'.split(' ');
const two = number => String(number).padStart(2, '0');

/** The ways to write a date, each shown on the timestamp's slip as it would be placed. */
const FORMATS = [
  (year, month, day) => `${year}-${two(month)}-${two(day)}`,   // 2026-12-17
  (year, month, day) => `${two(month)}/${two(day)}/${year}`,   // 12/17/2026
  (year, month, day) => `${two(day)}/${two(month)}/${year}`,   // 17/12/2026
  (year, month, day) => `${two(day)}.${two(month)}.${year}`,   // 17.12.2026
  (year, month, day) => `${MONTHS[month - 1]} ${day}, ${year}`,  // Dec 17, 2026
  (year, month, day) => `${day} ${MONTHS[month - 1]} ${year}`,   // 17 Dec 2026
];

/**
 * Write text as ink, with a nib's breadth of margin all round, as a drawn
 * signature has. A glyph is as wide as its ink, and leaves the same room on
 * its right as it was drawn with on its left.
 */
function write(text) {
  const units = value => Math.round(value * UNIT);
  const strokes = [];
  let [left, foot] = [PEN, 16];
  for (const char of text) {
    const points = GLYPHS[char].flat();
    for (const stroke of GLYPHS[char]) strokes.push(stroke.map(([x, y]) => `${units(left + x)},${units(PEN + y)}`).join(' '));
    foot = Math.max(foot, ...points.map(([, y]) => y));
    const across = points.map(([x]) => x);
    left += points.length ? Math.min(...across) + Math.max(...across) + GAP : SPACE;
  }
  return [[left - GAP + PEN, foot + 2 * PEN, PEN].map(units).join(' '), ...strokes].join(';');
}

/** The ink for a day, read off the calendar of whoever is signing, in the format numbered `style`. */
export function timestamp(style = 0, moment = new Date()) {
  return write(FORMATS[style % FORMATS.length](moment.getFullYear(), moment.getMonth() + 1, moment.getDate()));
}

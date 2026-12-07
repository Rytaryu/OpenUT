// OpenUT glyph renderer for the mockups and the icon files.
// It follows the procedure in docs/design/ui/notify.md (section 5.2) pixel by pixel,
// so the implementation in Rust can reproduce the same RGBA image without image files.
//
// Two families of looks:
// - The logo symbol (brand.md 1.1) and the symbol with a state badge in its opening (brand.md 1.2): the app icon,
//   the window's mark, the tray (one look per overall state), the toast logos and the SteamVR dashboard thumbnail.
// - The earlier marks ("ok", "wait", "fault", "battery"): kept so older mockups still draw; no icon file uses them.
//
// Works in the browser (window.OpenUTGlyph) and in Node (module.exports), so export.js can write PNG and ICO files
// from the exact coverage values, without a canvas round trip.
(function (root) {
  "use strict";

  // Geometry, as fractions of the icon size S (notify.md 5.2).
  const G = {
    ringRadius: 0.34, // centre line of the ring
    ringHalf: 0.08, // half of the ring width (width 0.16 S)
    dotRadius: 0.13,
    halfRadius: 0.42, // "wait": the left half of the disc inside the ring's outer edge is filled
    tri: [[0.5, 0.16], [0.89, 0.84], [0.11, 0.84]], // "fault": a triangle, grown by triRound so its corners are round
    triRound: 0.06,
    bang: { cx: 0.5, cy: 0.49, hx: 0.06, hy: 0.15, round: 0.04, dotY: 0.74, dotR: 0.07 }, // the "!" cut out (transparent)
    battery: { x0: 0.08, y0: 0.3, x1: 0.84, y1: 0.7, line: 0.07, round: 0.09, tip: [0.86, 0.42, 0.93, 0.58], level: [0.2, 0.41, 0.33, 0.59] },
  };

  // The logo symbol and its state badges (brand.md 1.1, 1.2; notify.md 5.2). Fractions of S.
  const LOGO = {
    // The ring and the dot are G's. The opening is the top-right quarter: x > 0.5 S and y < 0.5 S. With an even S the
    // two cuts fall on pixel edges, so they stay sharp.
    // The badge sits in the opening: a circle touching the top and right edges, clear of the ring's cut faces
    // (0.06 S) and of the centre dot (0.046 S). Nothing of the symbol is cut away for it.
    badge: { cx: 0.78, cy: 0.22, r: 0.22 },
    // "wait" badge: the main window's waiting mark (m1.md 1.4) scaled to the badge: a ring 0.12 / 0.42 of the
    // badge radius wide, and the left half filled.
    waitRing: 0.12 / 0.42,
    // "fault" badge: an equilateral triangle round the badge centre, its corners rounded by `triRound` (times r), sized
    // so the rounded corners touch the badge circle. The "!" is cut out only from `bangFrom` pixels up (the toast
    // logo); in the tray sizes (16 to 32) it blurs into a faint line, so the triangle stays solid.
    triRound: 0.18,
    bangFrom: 48,
    bang: { hx: 0.1, top: -0.42, bottom: 0.12, dotY: 0.34, dotR: 0.12 }, // times r, from the badge centre
    // "battery" badge (toast logo only): a horizontal battery round the badge centre. Times r.
    battery: { hx: 0.78, hy: 0.46, line: 0.16, round: 0.14, tipH: 0.5, tipW: 0.17, level: 0.4 },
  };

  // Which badge each look carries, and its colour token (m1.md 7.1). "logo" has none.
  const VARIANTS = {
    logo: null,
    "logo-wait": { badge: "wait", color: "#3A7BD5" }, // icon_wait
    "logo-fault": { badge: "fault", color: "#D64A3C" }, // icon_fault
    "logo-battery": { badge: "battery", color: "#D64A3C" }, // icon_fault
  };

  // Coverage of a pixel from a signed distance in pixels (negative = inside).
  function cover(d) {
    return Math.min(1, Math.max(0, 0.5 - d));
  }

  function hex(c) {
    const n = parseInt(c.slice(1), 16);
    return [(n >> 16) & 255, (n >> 8) & 255, n & 255];
  }

  // Signed distance to a polygon (exact; negative inside).
  function sdPoly(px, py, V) {
    let d = (px - V[0][0]) ** 2 + (py - V[0][1]) ** 2, s = 1;
    for (let i = 0, j = V.length - 1; i < V.length; j = i, i++) {
      const ex = V[j][0] - V[i][0], ey = V[j][1] - V[i][1], wx = px - V[i][0], wy = py - V[i][1];
      const t = Math.min(1, Math.max(0, (wx * ex + wy * ey) / (ex * ex + ey * ey)));
      const bx = wx - ex * t, by = wy - ey * t;
      d = Math.min(d, bx * bx + by * by);
      const c1 = py >= V[i][1], c2 = py < V[j][1], c3 = ex * wy > ey * wx;
      if ((c1 && c2 && c3) || (!c1 && !c2 && !c3)) s = -s;
    }
    return s * Math.sqrt(d);
  }

  // Signed distance to a box with round corners: centre (cx, cy), half sizes (hx, hy), corner radius r.
  function sdBox(px, py, cx, cy, hx, hy, r) {
    const qx = Math.abs(px - cx) - (hx - r), qy = Math.abs(py - cy) - (hy - r);
    return Math.hypot(Math.max(qx, 0), Math.max(qy, 0)) + Math.min(Math.max(qx, qy), 0) - r;
  }

  // Coverage of the logo symbol (brand.md 1.1): the ring without its top-right quarter, and the centre dot.
  function logoAt(px, py, S) {
    const r = Math.hypot(px - 0.5 * S, py - 0.5 * S);
    const ring = cover(Math.abs(r - G.ringRadius * S) - G.ringHalf * S);
    const gap = cover(Math.max(0.5 * S - px, py - 0.5 * S)); // the quarter x > S/2, y < S/2
    const dot = cover(r - G.dotRadius * S);
    return Math.max(ring * (1 - gap), dot);
  }

  // Coverage of a state badge (brand.md 1.2, notify.md 5.2) at the pixel centre (px, py).
  function badgeAt(kind, px, py, S) {
    const B = LOGO.badge, cx = B.cx * S, cy = B.cy * S, R = B.r * S;
    const d = Math.hypot(px - cx, py - cy);
    if (kind === "wait") {
      const w = LOGO.waitRing * R;
      return Math.max(cover(Math.abs(d - (R - w / 2)) - w / 2), cover(Math.max(d - R, px - cx)));
    }
    if (kind === "fault") {
      const rr = LOGO.triRound * R, rv = R - rr; // corners at rv from the centre; grown by rr they touch the circle
      const V = [-90, 30, 150].map((a) => [cx + rv * Math.cos((a * Math.PI) / 180), cy + rv * Math.sin((a * Math.PI) / 180)]);
      const tri = cover(sdPoly(px, py, V) - rr);
      if (S < LOGO.bangFrom) return tri;
      const b = LOGO.bang;
      const bar = cover(sdBox(px, py, cx, cy + ((b.top + b.bottom) / 2) * R, b.hx * R, ((b.bottom - b.top) / 2) * R, b.hx * R));
      const dot = cover(Math.hypot(px - cx, py - (cy + b.dotY * R)) - b.dotR * R);
      return tri * (1 - Math.max(bar, dot));
    }
    // "battery": the body outline, the terminal on its right (overlapping half the outline), a low level on the left.
    const T = LOGO.battery, hx = T.hx * R, hy = T.hy * R, line = T.line * R, tw = T.tipW * R;
    const bx = cx - tw / 2; // body centre: the body and the terminal together are centred on the badge
    const body = sdBox(px, py, bx, cy, hx, hy, T.round * R);
    const outline = cover(Math.abs(body + line / 2) - line / 2);
    const tip = cover(sdBox(px, py, bx + hx + tw / 2 - line / 2, cy, tw / 2, T.tipH * hy, 0.04 * R));
    const inner = hx - line * 2, lw = T.level * inner; // the level fills `level` of the inside width, from the left
    const level = cover(sdBox(px, py, bx - inner + lw / 2, cy, lw / 2, hy - line * 2, 0.04 * R));
    return Math.max(outline, tip, level);
  }

  // Coverage (0..1) of an earlier mark at the pixel centre (px, py), for size S.
  function alphaAt(variant, px, py, S) {
    const r = Math.hypot(px - 0.5 * S, py - 0.5 * S);
    const ring = cover(Math.abs(r - G.ringRadius * S) - G.ringHalf * S);
    const dot = cover(r - G.dotRadius * S);
    if (variant === "ok") return Math.max(ring, dot);
    if (variant === "wait") return Math.max(ring, dot, cover(Math.max(r - G.halfRadius * S, px - 0.5 * S)));
    if (variant === "fault") {
      const tri = cover(sdPoly(px, py, G.tri.map(([x, y]) => [x * S, y * S])) - G.triRound * S);
      const b = G.bang;
      const cut = Math.max(cover(sdBox(px, py, b.cx * S, b.cy * S, b.hx * S, b.hy * S, b.round * S)),
        cover(Math.hypot(px - b.cx * S, py - b.dotY * S) - b.dotR * S));
      return tri * (1 - cut);
    }
    // "battery" (the earlier toast logo of the low-battery notice): an outline, a terminal, a low level.
    const B = G.battery, w = (B.x1 - B.x0) / 2, h = (B.y1 - B.y0) / 2;
    const body = sdBox(px, py, (B.x0 + w) * S, (B.y0 + h) * S, w * S, h * S, B.round * S);
    const outline = cover(Math.abs(body + (B.line / 2) * S) - (B.line / 2) * S);
    const [tx0, ty0, tx1, ty1] = B.tip, [lx0, ly0, lx1, ly1] = B.level;
    const tip = cover(sdBox(px, py, ((tx0 + tx1) / 2) * S, ((ty0 + ty1) / 2) * S, ((tx1 - tx0) / 2) * S, ((ty1 - ty0) / 2) * S, 0.02 * S));
    const level = cover(sdBox(px, py, ((lx0 + lx1) / 2) * S, ((ly0 + ly1) / 2) * S, ((lx1 - lx0) / 2) * S, ((ly1 - ly0) / 2) * S, 0.02 * S));
    return Math.max(outline, tip, level);
  }

  // variant: "logo", "logo-wait", "logo-fault", "logo-battery" (the symbol in `color`, the badge in its state colour,
  // or in `badgeColor` when given), or an earlier mark: "ok", "wait", "fault", "battery" (one colour).
  // Returns RGBA bytes; the alpha is not premultiplied. The symbol and the badge never overlap, so each pixel takes the
  // colour of the part that covers it more.
  function render(size, variant, color, badgeColor) {
    const S = size, c = hex(color);
    const logo = Object.prototype.hasOwnProperty.call(VARIANTS, variant);
    const spec = logo ? VARIANTS[variant] : null;
    const b = spec ? hex(badgeColor || spec.color) : c;
    const out = new Uint8ClampedArray(S * S * 4);
    for (let y = 0; y < S; y++) {
      for (let x = 0; x < S; x++) {
        const i = (y * S + x) * 4, px = x + 0.5, py = y + 0.5;
        let a = 0, col = c;
        if (logo) {
          const s = logoAt(px, py, S), g = spec ? badgeAt(spec.badge, px, py, S) : 0;
          a = Math.max(s, g);
          if (g > s) col = b;
        } else {
          a = alphaAt(variant, px, py, S);
        }
        out[i] = col[0];
        out[i + 1] = col[1];
        out[i + 2] = col[2];
        out[i + 3] = Math.round(a * 255);
      }
    }
    return out;
  }

  // Draws into every <canvas data-glyph="variant" data-size="N" data-color="#... or --token">.
  // data-badge sets the badge colour (default: the state colour). data-scale lets a 16 px icon be shown enlarged with
  // hard pixels (for inspection).
  function paintAll(scope) {
    (scope || document).querySelectorAll("canvas[data-glyph]").forEach((cv) => {
      const size = parseInt(cv.dataset.size, 10);
      const scale = parseInt(cv.dataset.scale || "1", 10);
      const css = getComputedStyle(cv);
      const pick = (v) => (v && v.startsWith("--") ? css.getPropertyValue(v).trim() : v);
      const color = pick(cv.dataset.color);
      const badge = pick(cv.dataset.badge);
      cv.width = size;
      cv.height = size;
      cv.style.width = size * scale / (parseFloat(cv.dataset.dpr || "1")) + "px";
      cv.style.height = cv.style.width;
      if (scale > 1) cv.style.imageRendering = "pixelated";
      const ctx = cv.getContext("2d");
      ctx.putImageData(new ImageData(render(size, cv.dataset.glyph, color, badge), size, size), 0, 0);
    });
  }

  const api = { render, paintAll, G, LOGO, VARIANTS };
  if (typeof module === "object" && module.exports) module.exports = api;
  if (root.document) {
    root.OpenUTGlyph = api;
    root.document.addEventListener("DOMContentLoaded", () => paintAll());
  }
})(typeof window !== "undefined" ? window : globalThis);

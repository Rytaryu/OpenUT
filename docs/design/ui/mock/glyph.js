// OpenUT glyph renderer for the mockups.
// It follows the procedure in docs/design/ui/notify.md (section 5.2) pixel by pixel,
// so the implementation in Rust can reproduce the same RGBA image without image files.
// The tray, the window icon and the toast notification logo use it (one look per overall state, and the battery).

(function () {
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

  // Coverage (0..1) of the glyph at the pixel centre (px, py), for size S.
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
    // "battery" (toast logo of the low-battery notice): an outline, a terminal, a low level.
    const B = G.battery, w = (B.x1 - B.x0) / 2, h = (B.y1 - B.y0) / 2;
    const body = sdBox(px, py, (B.x0 + w) * S, (B.y0 + h) * S, w * S, h * S, B.round * S);
    const outline = cover(Math.abs(body + (B.line / 2) * S) - (B.line / 2) * S);
    const [tx0, ty0, tx1, ty1] = B.tip, [lx0, ly0, lx1, ly1] = B.level;
    const tip = cover(sdBox(px, py, ((tx0 + tx1) / 2) * S, ((ty0 + ty1) / 2) * S, ((tx1 - tx0) / 2) * S, ((ty1 - ty0) / 2) * S, 0.02 * S));
    const level = cover(sdBox(px, py, ((lx0 + lx1) / 2) * S, ((ly0 + ly1) / 2) * S, ((lx1 - lx0) / 2) * S, ((ly1 - ly0) / 2) * S, 0.02 * S));
    return Math.max(outline, tip, level);
  }

  // variant (notify.md 5.1): "ok" (ring + dot), "wait" (ring + dot, the left half filled), "fault" (a round triangle with
  // "!" cut out), "battery" (toast logo only). One colour; the alpha is not premultiplied.
  function render(size, variant, color) {
    const S = size, c = hex(color);
    const out = new Uint8ClampedArray(S * S * 4);
    for (let y = 0; y < S; y++) {
      for (let x = 0; x < S; x++) {
        const i = (y * S + x) * 4;
        out[i] = c[0];
        out[i + 1] = c[1];
        out[i + 2] = c[2];
        out[i + 3] = Math.round(alphaAt(variant, x + 0.5, y + 0.5, S) * 255);
      }
    }
    return out;
  }

  // Draws into every <canvas data-glyph="variant" data-size="N" data-color="#... or --token">.
  // data-scale lets a 16 px icon be shown enlarged with hard pixels (for inspection).
  function paintAll(root) {
    (root || document).querySelectorAll("canvas[data-glyph]").forEach((cv) => {
      const size = parseInt(cv.dataset.size, 10);
      const scale = parseInt(cv.dataset.scale || "1", 10);
      const css = getComputedStyle(cv);
      const pick = (v) => (v && v.startsWith("--") ? css.getPropertyValue(v).trim() : v);
      const color = pick(cv.dataset.color);
      cv.width = size;
      cv.height = size;
      cv.style.width = size * scale / (parseFloat(cv.dataset.dpr || "1")) + "px";
      cv.style.height = cv.style.width;
      if (scale > 1) cv.style.imageRendering = "pixelated";
      const ctx = cv.getContext("2d");
      ctx.putImageData(new ImageData(render(size, cv.dataset.glyph, color), size, size), 0, 0);
    });
  }

  window.OpenUTGlyph = { render, paintAll, G };
  document.addEventListener("DOMContentLoaded", () => paintAll());
})();

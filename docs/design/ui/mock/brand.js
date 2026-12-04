// OpenUT logo (brand.md): the symbol candidates and the wordmark, as SVG strings.
// Everything is drawn from circles, arcs and straight strokes; no typeface is used, so the files carry no font licence.
// Works in the browser (window.OpenUTBrand) and in Node (module.exports), so brand-export.js can write the files.
(function (root) {
  "use strict";

  // Brand colours (brand.md 3). They are the app's own tokens (m1.md 1.2, 7.1): no new colour is added.
  const COLORS = {
    markOnLight: "#2F9466", // icon_ok: the tray's normal mark; 3:1 or more on white and on GitHub's dark ground
    markOnDark: "#45C486", // ok: the normal state on the dark window
    inkOnLight: "#141821", // bg: the window's ground, used as the text colour on light grounds
    inkOnDark: "#ECEFF4", // ink: the window's text colour
  };

  // Symbol geometry, in a 100 x 100 box with the centre at (50, 50). The ring is the tray mark's ring (notify.md 5.2:
  // centre line radius 0.34, width 0.16). A and C keep its centre dot (radius 0.13).
  const RING = { r: 34, w: 16 };
  const DOT = 13;
  // B and C: the ring opens around the gap angle (screen degrees, 0 = right, -90 = up). B moves the dot into the gap.
  // The opening is the top-right quarter: the cuts sit at 12 o'clock (-90) and 3 o'clock (0), so with butt caps one
  // cut face is exactly vertical and the other exactly horizontal (the owner's note on #494; it was 76 degrees before).
  const GAP = { at: -45, half: 45 };
  const ORBIT_DOT = 12.5;
  // C1-C3 (brand.md 2.2): C with something added in its opening. C1 and C2 add a dot whose diameter is the ring's width
  // (on the ring's centre line, or riding its outer edge); C3 adds two arcs round the centre dot, each half the ring's
  // width, the outer one ending on the ring's outer edge so the outline stays a circle.
  const ADD_DOT = { r: 8, on: { c1: 34, c2: 41 } };
  const WAVES = { r: [24, 38], w: 8, half: 22 };
  // The candidate in use (brand.md 1): the owner chose C as it is (#495). brand-export.js writes it to brand/, and
  // brand.html marks it in both comparisons.
  const PICK = "c";

  const f = (n) => Number(n.toFixed(2));
  const polar = (r, deg) => [f(50 + r * Math.cos((deg * Math.PI) / 180)), f(50 + r * Math.sin((deg * Math.PI) / 180))];

  // The ring with the gap: from one cut to the other the long way round, cut square (butt caps).
  function openRing(color) {
    const [x0, y0] = polar(RING.r, GAP.at + GAP.half);
    const [x1, y1] = polar(RING.r, GAP.at - GAP.half);
    return `<path d="M${x0} ${y0}A${RING.r} ${RING.r} 0 1 1 ${x1} ${y1}" fill="none" stroke="${color}" stroke-width="${RING.w}" stroke-linecap="butt"/>`;
  }

  // An arc round the centre, centred on the gap's angle.
  function gapArc(r, half, w, color) {
    const [x0, y0] = polar(r, GAP.at - half);
    const [x1, y1] = polar(r, GAP.at + half);
    return `<path d="M${x0} ${y0}A${r} ${r} 0 0 1 ${x1} ${y1}" fill="none" stroke="${color}" stroke-width="${w}" stroke-linecap="butt"/>`;
  }

  // The symbol's parts. id: "a" ring and dot (the tray mark as it is), "b" orbit (the dot in the opened ring),
  // "c" open ring (the ring opened, the dot kept at the centre), and C with an addition in the opening:
  // "c1" a dot on the ring's line, "c2" a dot riding the ring's outer edge, "c3" waves.
  function symbolParts(id, color) {
    if (id === "c1" || id === "c2") {
      const [cx, cy] = polar(ADD_DOT.on[id], GAP.at);
      return symbolParts("c", color) + `<circle cx="${cx}" cy="${cy}" r="${ADD_DOT.r}" fill="${color}"/>`;
    }
    if (id === "c3") {
      return symbolParts("c", color) + WAVES.r.map((r) => gapArc(r, WAVES.half, WAVES.w, color)).join("");
    }
    if (id === "a") {
      return `<circle cx="50" cy="50" r="${RING.r}" fill="none" stroke="${color}" stroke-width="${RING.w}"/>` +
        `<circle cx="50" cy="50" r="${DOT}" fill="${color}"/>`;
    }
    if (id === "b") {
      const [cx, cy] = polar(RING.r, GAP.at);
      return openRing(color) + `<circle cx="${cx}" cy="${cy}" r="${ORBIT_DOT}" fill="${color}"/>`;
    }
    return openRing(color) + `<circle cx="50" cy="50" r="${DOT}" fill="${color}"/>`;
  }

  function symbol(id, color, size) {
    const wh = size ? ` width="${size}" height="${size}"` : "";
    return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"${wh} role="img" aria-label="OpenUT">` +
      `<title>OpenUT</title>${symbolParts(id, color)}</svg>`;
  }

  // Wordmark "OpenUT": monoline letters on a cap height of 100 (y 0..100, baseline at 100), stroke WM.w, square ends.
  // Round letters overshoot the flat lines by WM.ov. Lower case: x-height WM.x, descender WM.desc.
  const WM = { w: 15, ov: 2, x: 70, desc: 28 };

  function wordmarkPaths() {
    const w = WM.w, h = w / 2, ov = WM.ov, X = WM.x;
    const xTop = 100 - X; // the flat top of the lower case
    const P = [];
    let x = 0; // pen position: the left edge of the next letter's ink

    // O: a circle as tall as the caps plus the overshoot on both sides.
    const rO = 50 + ov - h;
    P.push(`<circle cx="${f(x + rO + h)}" cy="50" r="${f(rO)}"/>`);
    x += 2 * (rO + h) + 11;

    // p: a stem from the x-height to the descender, and a round bowl on the x-height.
    const rB = X / 2 + ov * 0.75 - h; // bowl centre-line radius
    const cyB = 100 - X / 2;
    const stem = x + h;
    P.push(`<path d="M${f(stem)} ${f(xTop)}V${f(100 + WM.desc)}"/>`);
    P.push(`<circle cx="${f(stem + rB)}" cy="${f(cyB)}" r="${f(rB)}"/>`);
    x = stem + 2 * rB + h + 11;

    // e: the same bowl; a bar through the middle; the stroke stops 40 degrees below the right end of the bar.
    {
      const cx = x + h + rB;
      const a = (40 * Math.PI) / 180;
      const ex = cx + rB * Math.cos(a), ey = cyB + rB * Math.sin(a);
      // The bar ends where its corners meet the bowl's outer edge, so the join on the right has no notch.
      const barEnd = cx + Math.sqrt((rB + h) ** 2 - h ** 2);
      P.push(`<path d="M${f(cx - rB)} ${f(cyB)}H${f(barEnd)}M${f(cx + rB)} ${f(cyB)}A${f(rB)} ${f(rB)} 0 1 0 ${f(ex)} ${f(ey)}"/>`);
      x = cx + rB + h + 14;
    }

    // n: a stem on the x-height and an arch that comes down into the right stem.
    {
      const s = x + h, rA = rB - 1;
      const cyA = xTop - ov * 0.75 + h + rA;
      P.push(`<path d="M${f(s)} ${f(xTop)}V100"/>`);
      P.push(`<path d="M${f(s)} ${f(cyA)}A${f(rA)} ${f(rA)} 0 0 1 ${f(s + 2 * rA)} ${f(cyA)}V100"/>`);
      x = s + 2 * rA + h + 16;
    }

    // U: two stems from the cap height into a round bottom.
    {
      const s = x + h, rU = 33;
      const cyU = 100 + ov - h - rU;
      P.push(`<path d="M${f(s)} 0V${f(cyU)}A${rU} ${rU} 0 0 0 ${f(s + 2 * rU)} ${f(cyU)}V0"/>`);
      x = s + 2 * rU + h + 8;
    }

    // T: the bar on the cap height and the stem in its middle.
    {
      const bw = 78;
      P.push(`<path d="M${f(x)} ${f(h)}H${f(x + bw)}M${f(x + bw / 2)} ${f(h)}V100"/>`);
      x += bw;
    }
    return { paths: P.join(""), width: x };
  }

  function wordmarkGroup(color, tx, ty, scale) {
    const { paths } = wordmarkPaths();
    return `<g transform="translate(${f(tx)} ${f(ty)}) scale(${scale})" fill="none" stroke="${color}" ` +
      `stroke-width="${WM.w}" stroke-linecap="butt" stroke-linejoin="miter">${paths}</g>`;
  }

  // Horizontal lockup: the symbol, a gap, the wordmark. The symbol's ring is centred on the cap height.
  // Units: the cap height is CAP; the ring's outer diameter is LOCK.ring x CAP; the gap is LOCK.gap x CAP.
  const LOCK = { ring: 1.42, gap: 0.38 };
  // The box is tight to the ink: the ring's left, top and bottom edges, the T's right edge, the p's descender.
  function lockupBox() {
    const CAP = 100, D = LOCK.ring * CAP, k = D / (2 * (RING.r + RING.w / 2));
    const capY = D / 2 - CAP / 2; // the cap height is centred on the ring
    const wx = D + LOCK.gap * CAP;
    const { width } = wordmarkPaths();
    return { D, k, capY, wx, W: wx + width, H: Math.max(D, capY + 100 + WM.desc) };
  }
  function lockup(id, markColor, textColor, height) {
    const b = lockupBox();
    const wh = height ? ` width="${f((b.W / b.H) * height)}" height="${height}"` : "";
    const t = b.D / 2 - 50 * b.k;
    return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${f(b.W)} ${f(b.H)}"${wh} role="img" aria-label="OpenUT">` +
      `<title>OpenUT</title>` +
      `<g transform="translate(${f(t)} ${f(t)}) scale(${f(b.k)})">${symbolParts(id, markColor)}</g>` +
      wordmarkGroup(textColor, b.wx, b.capY, 1) + `</svg>`;
  }

  const api = { COLORS, RING, DOT, GAP, ORBIT_DOT, ADD_DOT, WAVES, PICK, WM, LOCK, symbol, symbolParts, lockup, lockupBox, wordmarkPaths };
  if (typeof module !== "undefined" && module.exports) module.exports = api;
  else root.OpenUTBrand = api;
})(typeof window !== "undefined" ? window : globalThis);

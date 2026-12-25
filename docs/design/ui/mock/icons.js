// Icons of the OpenUT main window, VR overlays and toast notifications (docs/design/ui/m1.md, section 1.4).
// Every icon is made of circles, rounded rectangles, line segments, arcs and polygons only,
// so the app can draw the same shapes with egui's Painter (and fontdue / tiny loops for VR images)
// without image files. Coordinates are in a box of the given size; numbers are fractions of that box
// unless noted. Colours are CSS variables of tokens.css.

(function () {
  "use strict";

  const svg = (w, h, body, cls) =>
    `<svg class="${cls || ""}" width="${w}" height="${h}" viewBox="0 0 ${w} ${h}" aria-hidden="true">${body}</svg>`;

  // Arc path (degrees, 0 = right, clockwise in screen coordinates).
  function arc(cx, cy, r, a0, a1) {
    const p = (a) => [cx + r * Math.cos((a * Math.PI) / 180), cy + r * Math.sin((a * Math.PI) / 180)];
    const [x0, y0] = p(a0), [x1, y1] = p(a1);
    const large = Math.abs(a1 - a0) > 180 ? 1 : 0;
    return `M${x0.toFixed(2)} ${y0.toFixed(2)} A${r} ${r} 0 ${large} 1 ${x1.toFixed(2)} ${y1.toFixed(2)}`;
  }

  // State mark (1.4): ok = filled disc, wait = ring with the left half filled, fault = triangle with "!",
  // none = empty ring (not connected), standby = crescent (#648). s = box size in px. Shapes differ, so colour is not the only cue.
  function state(kind, s, color) {
    const c = s / 2, r = s * 0.42, sw = Math.max(1.5, s * 0.12);
    if (kind === "ok") return svg(s, s, `<circle cx="${c}" cy="${c}" r="${r}" fill="${color}"/>`, "g");
    if (kind === "wait")
      return svg(s, s,
        `<circle cx="${c}" cy="${c}" r="${r - sw / 2}" fill="none" stroke="${color}" stroke-width="${sw}"/>` +
        `<path d="M${c} ${c - r} A${r} ${r} 0 0 0 ${c} ${c + r} Z" fill="${color}"/>`, "g");
    // fair (setup.md 1.3): the ring with the lower half filled, for the middle grade of the scan result ("普通").
    if (kind === "fair")
      return svg(s, s,
        `<circle cx="${c}" cy="${c}" r="${r - sw / 2}" fill="none" stroke="${color}" stroke-width="${sw}"/>` +
        `<path d="M${c - r} ${c} A${r} ${r} 0 0 0 ${c + r} ${c} Z" fill="${color}"/>`, "g");
    // standby (m1.md 1.4; #648): a crescent, the sleep symbol of IEEE 1621. The disc of the ok mark, with a smaller
    // disc painted over it in the table's panel colour, up and to the right. The app paints it the same way (the mark
    // always sits on the panel), so the shape needs no concave fill.
    if (kind === "standby")
      return svg(s, s,
        `<circle cx="${c}" cy="${c}" r="${r}" fill="${color}"/>` +
        `<circle cx="${c + s * 0.2}" cy="${c - s * 0.16}" r="${s * 0.33}" fill="var(--panel)"/>`, "g");
    if (kind === "fault") {
      // Triangle with rounded corners approximated by a stroke join; the "!" is cut in the on-state colour.
      const t = s * 0.06, top = s * 0.1, bot = s * 0.9, l = s * 0.06, rr = s * 0.94;
      return svg(s, s,
        `<polygon points="${c},${top} ${rr},${bot} ${l},${bot}" fill="${color}" stroke="${color}" stroke-width="${t * 2}" stroke-linejoin="round"/>` +
        `<rect x="${c - s * 0.055}" y="${s * 0.36}" width="${s * 0.11}" height="${s * 0.28}" rx="${s * 0.05}" fill="var(--on-state)"/>` +
        `<circle cx="${c}" cy="${s * 0.75}" r="${s * 0.065}" fill="var(--on-state)"/>`, "g");
    }
    return svg(s, s, `<circle cx="${c}" cy="${c}" r="${r - sw / 2}" fill="none" stroke="${color}" stroke-width="${sw}"/>`, "g");
  }

  // Tracker pictogram (1.4), drawn on a 60 x 48 grid and shown at k times that size (k = 0.75 in a row: 45 x 36).
  // Not a picture of the product and without its logo: the outline seen from the front, a wide body with very round
  // corners, a smaller frame inside it, and one small dot at the middle of each side.
  // look: "on" (connected: a light body, dark details), "grey" (connected, last values: a dimmed body),
  //       "off" (not connected: a body close to the panel, details in the idle grey).
  // The state is not drawn on the pictogram; it is the mark and the word of the state column.
  function tracker(look, k) {
    const s = k || 1;
    const on = look !== "off";
    const body = look === "on" ? "var(--ink)" : look === "grey" ? "var(--muted)" : "var(--dark-body)";
    const detail = on ? "var(--panel)" : "var(--idle)";
    return `<svg class="pict" width="${60 * s}" height="${48 * s}" viewBox="0 0 60 48" aria-hidden="true">` +
      `<rect x="6" y="4" width="48" height="40" rx="15" fill="${body}"` + (on ? "" : ` stroke="var(--idle)" stroke-width="1.5"`) + `/>` +
      `<rect x="15" y="12.5" width="30" height="23" rx="8" fill="none" stroke="${detail}" stroke-width="2"/>` +
      `<circle cx="10.5" cy="24" r="1.8" fill="${detail}"/><circle cx="49.5" cy="24" r="1.8" fill="${detail}"/>` +
      `</svg>`;
  }

  // Host mark, a five-pointed star in a box of s (the host tracker, like VIVE Hub; no word "ホスト").
  function star(s, color) {
    const c = s / 2, R = s * 0.48, r = R * 0.47, pts = [];
    for (let i = 0; i < 10; i++) {
      const a = (-90 + i * 36) * Math.PI / 180, q = i % 2 ? r : R;
      pts.push(`${(c + q * Math.cos(a)).toFixed(2)},${(c + 0.04 * s + q * Math.sin(a)).toFixed(2)}`);
    }
    return svg(s, s, `<polygon points="${pts.join(" ")}" fill="${color}" stroke="${color}" stroke-width="${(s * 0.06).toFixed(2)}" stroke-linejoin="round"/>`, "g");
  }

  // Dongle pictogram (1.4) on the same 60 x 48 grid, shown at k times: a USB stick, its body and its plug.
  // Lit like the tracker: look "on" (light body), "grey", "off" (body close to the panel), "unknown" (dashed outline).
  function dongle(look, k) {
    const s = k || 1;
    const lit = look === "on" || look === "grey";
    const body = look === "on" ? "var(--ink)" : look === "grey" ? "var(--muted)" : look === "off" ? "var(--dark-body)" : "none";
    const edge = lit ? "" : ` stroke="var(--idle)" stroke-width="1.5"` + (look === "unknown" ? ` stroke-dasharray="4 3"` : "");
    const plug = lit ? body : "var(--idle)";
    return `<svg class="pict" width="${60 * s}" height="${48 * s}" viewBox="0 0 60 48" aria-hidden="true">` +
      `<rect x="4" y="12" width="38" height="24" rx="8" fill="${body}"${edge}/>` +
      `<rect x="42" y="17" width="14" height="14" rx="2" fill="none" stroke="${plug}" stroke-width="2"` +
        (look === "unknown" ? ` stroke-dasharray="4 3"` : "") + `/>` +
      (lit ? `<circle cx="14" cy="24" r="3" fill="var(--panel)"/>` : "") + `</svg>`;
  }

  // USB plug, 16 x 16: next to the battery of a tracker connected by USB whose state word is not "USB接続" (2.4).
  function usb(color) {
    const c = color || "var(--ink-2)";
    return svg(16, 16,
      `<rect x="4.5" y="6" width="7" height="6" rx="1.5" fill="none" stroke="${c}" stroke-width="1.6"/>` +
      `<path d="M6.5 2.5V6M9.5 2.5V6M8 12V15" stroke="${c}" stroke-width="1.6" stroke-linecap="round"/>`, "ic");
  }

  // Battery, 26 x 14. pct: 0..100 or null (unknown: outline only). charging: a bolt on top, cut out of the panel.
  function battery(pct, charging, color) {
    const c = color || "var(--ink)";
    const w = pct == null ? 0 : Math.max(1.5, (17 * pct) / 100);
    const bolt = charging
      ? `<polygon points="12.5,1.5 7.5,8 11,8 9.5,12.5 15,6 11.5,6" fill="${c}" stroke="var(--panel)" stroke-width="1.6" stroke-linejoin="round"/>`
      : "";
    return svg(26, 14,
      `<rect x="1" y="1.5" width="21" height="11" rx="2.5" fill="none" stroke="${c}" stroke-width="1.5"/>` +
      `<rect x="22.5" y="4.5" width="2.5" height="5" rx="1" fill="${c}"/>` +
      (w ? `<rect x="3" y="3.5" width="${w.toFixed(1)}" height="7" rx="1.2" fill="${c}"/>` : "") + bolt, "bat");
  }

  // Settings, 20 x 20: a gear of eight teeth (one polygon) around a ring. For each tooth at angle t
  // (0, 45, ... 315 degrees): inner radius 6.3 at t - 17 and t + 17, outer radius 8.8 at t - 10 and t + 10.
  function gear(color) {
    const c = color || "currentColor", pts = [];
    const p = (r, d) => `${(10 + r * Math.cos((d * Math.PI) / 180)).toFixed(2)},${(10 + r * Math.sin((d * Math.PI) / 180)).toFixed(2)}`;
    for (let i = 0; i < 8; i++) { const t = i * 45; pts.push(p(6.3, t - 17), p(8.8, t - 10), p(8.8, t + 10), p(6.3, t + 17)); }
    return svg(20, 20,
      `<polygon points="${pts.join(" ")}" fill="none" stroke="${c}" stroke-width="1.6" stroke-linejoin="round"/>` +
      `<circle cx="10" cy="10" r="2.8" fill="none" stroke="${c}" stroke-width="1.6"/>`, "ic");
  }

  // Power, 20 x 20: an arc of radius 6.5 around (10, 11), open by 60 degrees at the top, and a bar from y 3 to y 10.
  // With s and accent: the mark of the VR notice "a tracker went off after a long loss" (notify.md 2.2; #1232), in a box of s,
  // as thick as the battery. A ring round (0.50 s, 0.55 s), radius 0.36 s, line 0.08 s, open by 70 degrees at the top, in
  // `color`; a bar from (0.50 s, 0.11 s) to (0.50 s, 0.49 s), 0.12 s wide, in `accent`. Round ends.
  function power(color, s, accent) {
    const c = color || "currentColor";
    if (s) {
      const f = (v) => (v * s).toFixed(2);
      return svg(s, s,
        `<path d="${arc(0.5 * s, 0.55 * s, 0.36 * s, -55, 235)}" fill="none" stroke="${c}" stroke-width="${f(0.08)}" stroke-linecap="round"/>` +
        `<path d="M${f(0.5)} ${f(0.11)}V${f(0.49)}" fill="none" stroke="${accent || c}" stroke-width="${f(0.12)}" stroke-linecap="round"/>`, "g");
    }
    return svg(20, 20,
      `<path d="${arc(10, 11, 6.5, -60, 240)}" fill="none" stroke="${c}" stroke-width="1.7" stroke-linecap="round"/>` +
      `<path d="M10 3V10" stroke="${c}" stroke-width="1.7" stroke-linecap="round"/>`, "ic");
  }

  // More (the row's menu), 20 x 20: three dots in a column (x = 10; y = 4, 10, 16; radius 1.8).
  function more(color) {
    const c = color || "currentColor";
    return svg(20, 20, [4, 10, 16].map((y) => `<circle cx="10" cy="${y}" r="1.8" fill="${c}"/>`).join(""), "ic");
  }

  // Close, 20 x 20: two lines from (5, 5) to (15, 15) and from (15, 5) to (5, 15). Line 1.7, round ends (screens.md 1.3).
  // s scales the box and the line (the × of the window's strip draws it at 16, line 1.4; m1.md 2.1, #521).
  function close(color, s) {
    const c = color || "currentColor", k = (s || 20) / 20, f = (v) => (v * k).toFixed(2);
    return svg(s || 20, s || 20, `<path d="M${f(5)} ${f(5)}L${f(15)} ${f(15)}M${f(15)} ${f(5)}L${f(5)} ${f(15)}" stroke="${c}" ` +
      `stroke-width="${(1.7 * k).toFixed(2)}" stroke-linecap="round"/>`, "ic");
  }

  // Minimize, 16 x 16: one line from (3.5, 8) to (12.5, 8). Line 1.4, round ends (the window's strip; m1.md 2.1, #521).
  function minimize(color) {
    const c = color || "currentColor";
    return svg(16, 16, `<path d="M3.5 8L12.5 8" stroke="${c}" stroke-width="1.4" stroke-linecap="round"/>`, "ic");
  }

  // Maximize, 16 x 16: a square from (3.5, 3.5) to (12.5, 12.5), corner 1. Restore: the same square made smaller
  // ((3.5, 5.5) to (10.5, 12.5)) with the corner of a second one behind it ((5.5, 5.5) up to (5.5, 3.5), across to
  // (12.5, 3.5), down to (12.5, 10.5), back to (10.5, 10.5)). Line 1.4 (the window's strip; m1.md 2.1.1, #521).
  function maximize(color, restore) {
    const c = color || "currentColor", a = `fill="none" stroke="${c}" stroke-width="1.4" stroke-linejoin="round"`;
    return restore
      ? svg(16, 16, `<rect x="3.5" y="5.5" width="7" height="7" rx="1" ${a}/><path d="M5.5 5.5V3.5H12.5V10.5H10.5" ${a} stroke-linecap="round"/>`, "ic")
      : svg(16, 16, `<rect x="3.5" y="3.5" width="9" height="9" rx="1" ${a}/>`, "ic");
  }

  // Back, 20 x 20: a line from (4.5, 10) to (15.5, 10) and a head from (9.5, 5) through (4.5, 10) to (9.5, 15). Line 1.7,
  // round ends and joins (the settings screen goes back to the main view; screens.md 1.3, 2.2, #521).
  function back(color) {
    const c = color || "currentColor";
    return svg(20, 20, `<path d="M4.5 10L15.5 10M9.5 5L4.5 10L9.5 15" fill="none" stroke="${c}" stroke-width="1.7" ` +
      `stroke-linecap="round" stroke-linejoin="round"/>`, "ic");
  }

  // Unpair, 20 x 20 (screens.md 1.3, #500): a chain link broken in the middle. Drawn in a frame turned by -45 degrees
  // around (10, 10): the left half goes from (8.1, 6.7) to (5.3, 6.7), round the left half circle of radius 3.3 around
  // (5.3, 10) to (5.3, 13.3), then to (8.1, 13.3); the right half is its mirror about x = 10. Two short bars in the gap,
  // (10, 2.8)-(10, 4.8) and (10, 15.2)-(10, 17.2), mark the break. Line 1.7, round ends and joins. s scales the box
  // (the slot's button in the pairing dialog draws it at 16).
  function unpair(color, s) {
    const c = color || "currentColor", k = (s || 20) / 20;
    const turn = (x, y) => {
      const a = (-45 * Math.PI) / 180, dx = x - 10, dy = y - 10;
      return `${((10 + dx * Math.cos(a) - dy * Math.sin(a)) * k).toFixed(2)} ${((10 + dx * Math.sin(a) + dy * Math.cos(a)) * k).toFixed(2)}`;
    };
    const half = (side) => {
      const m = (x) => (side < 0 ? x : 20 - x), pts = [[8.1, 6.7], [5.3, 6.7]];
      for (let i = 1; i < 16; i++) { const t = ((-90 - (180 * i) / 16) * Math.PI) / 180; pts.push([5.3 + 3.3 * Math.cos(t), 10 + 3.3 * Math.sin(t)]); }
      pts.push([5.3, 13.3], [8.1, 13.3]);
      return "M" + pts.map(([x, y]) => turn(m(x), y)).join("L");
    };
    const bar = (y0, y1) => `M${turn(10, y0)}L${turn(10, y1)}`;
    return svg(s || 20, s || 20, `<path d="${half(-1)}${half(1)}${bar(2.8, 4.8)}${bar(15.2, 17.2)}" fill="none" stroke="${c}" ` +
      `stroke-width="${(1.7 * k).toFixed(2)}" stroke-linecap="round" stroke-linejoin="round"/>`, "ic");
  }

  // Busy, 20 x 20: an arc of 270 degrees, radius 6.5 around (10, 10), line 1.7 (screens.md 1.3). egui's Spinner turns it;
  // the mockup shows it still.
  function busy(color) {
    const c = color || "currentColor";
    return svg(20, 20, `<path d="${arc(10, 10, 6.5, -90, 180)}" fill="none" stroke="${c}" stroke-width="1.7" stroke-linecap="round"/>`, "ic");
  }

  // Done (setup.md 1.3), in a box of s: the polyline (0.28, 0.52), (0.44, 0.68), (0.74, 0.36) of the box, line 0.1 s,
  // round ends and joins. A step or an area that is done.
  function check(s, color) {
    const f = (v) => (v * s).toFixed(2);
    return svg(s, s, `<path d="M${f(0.28)} ${f(0.52)}L${f(0.44)} ${f(0.68)}L${f(0.74)} ${f(0.36)}" fill="none" stroke="${color}" ` +
      `stroke-width="${f(0.1)}" stroke-linecap="round" stroke-linejoin="round"/>`, "g");
  }

  // The tracker's light (screens.md 1.3), in a box of s: "steady" is a disc of radius 0.3 s; "blink" is a smaller disc
  // (0.2 s) inside a ring of radius 0.42 s cut in four (four arcs of 50 degrees), like a light that goes on and off.
  function led(kind, s, color) {
    const c = s / 2;
    if (kind === "steady") return svg(s, s, `<circle cx="${c}" cy="${c}" r="${(s * 0.3).toFixed(2)}" fill="${color}"/>`, "g");
    const r = s * 0.42, w = Math.max(1.4, s * 0.09);
    const arcs = [0, 90, 180, 270].map((a) => `<path d="${arc(c, c, r, a - 25 + 45, a + 25 + 45)}" fill="none" stroke="${color}" stroke-width="${w.toFixed(2)}" stroke-linecap="round"/>`).join("");
    return svg(s, s, `<circle cx="${c}" cy="${c}" r="${(s * 0.2).toFixed(2)}" fill="${color}"/>` + arcs, "g");
  }

  // Battery for the low-battery notice, in a box of s (notify.md 2.2): body 0.84 s x 0.50 s at (0.04 s, 0.25 s),
  // corners 0.10 s, outline 0.08 s in `edge`; terminal 0.08 s x 0.22 s at (0.89 s, 0.39 s); inside (0.05 s from the
  // outline), the remaining part filled in `fill`, at least 0.12 s wide, so the low level reads at a glance.
  function batteryLow(s, pct, edge, fill) {
    const bx = 0.04 * s, by = 0.25 * s, bw = 0.84 * s, bh = 0.5 * s, sw = 0.08 * s, pad = 0.05 * s;
    const iw = bw - 2 * sw - 2 * pad, fw = Math.max(0.12 * s, (iw * pct) / 100);
    const f = (v) => v.toFixed(2);
    return svg(s, s,
      `<rect x="${f(bx + sw / 2)}" y="${f(by + sw / 2)}" width="${f(bw - sw)}" height="${f(bh - sw)}" rx="${f(0.1 * s)}" fill="none" stroke="${edge}" stroke-width="${f(sw)}"/>` +
      `<rect x="${f(0.89 * s)}" y="${f(0.39 * s)}" width="${f(0.08 * s)}" height="${f(0.22 * s)}" rx="${f(0.03 * s)}" fill="${edge}"/>` +
      `<rect x="${f(bx + sw + pad)}" y="${f(by + sw + pad)}" width="${f(fw)}" height="${f(bh - 2 * sw - 2 * pad)}" rx="${f(0.03 * s)}" fill="${fill}"/>`, "g");
  }

  // Figure eight for the VR notice "calibrate again" (notify.md 2.2; #991): a small copy of the figure the person draws on
  // the dashboard (calib.md 1.3), stopped like its sample. In a box of s: the lemniscate x = a cos t / (1 + sin^2 t),
  // y = a sin t cos t / (1 + sin^2 t), a = 0.46 s (as wide as the battery), centred; line 0.08 s in `edge`. Positions along it are fractions of
  // its length from the crossing, heading up and to the left (t = pi / 2 upwards). The dot at 0.16 (radius 0.12 s) and
  // the line behind it from 0.04 to 0.16 (same width, round ends) in `accent`. 240 straight pieces.
  function eight(s, edge, accent) {
    const a = 0.46 * s, c = s / 2, n = 240, pts = [], len = [0];
    for (let i = 0; i <= n; i++) {
      const t = Math.PI / 2 + (2 * Math.PI * i) / n, d = 1 + Math.sin(t) ** 2;
      pts.push([c + (a * Math.cos(t)) / d, c + (a * Math.sin(t) * Math.cos(t)) / d]);
      if (i) len.push(len[i - 1] + Math.hypot(pts[i][0] - pts[i - 1][0], pts[i][1] - pts[i - 1][1]));
    }
    const at = (f) => {
      const L = f * len[n];
      let i = 1;
      while (i < n && len[i] < L) i++;
      const k = (L - len[i - 1]) / (len[i] - len[i - 1]);
      return [pts[i - 1][0] + (pts[i][0] - pts[i - 1][0]) * k, pts[i - 1][1] + (pts[i][1] - pts[i - 1][1]) * k];
    };
    const f = (v) => v.toFixed(2), P = (p) => `${f(p[0])} ${f(p[1])}`;
    const whole = "M" + pts.map(P).join("L") + "Z";
    const tail = [at(0.04)];
    for (let i = 0; i <= n; i++) if (len[i] > 0.04 * len[n] && len[i] < 0.16 * len[n]) tail.push(pts[i]);
    tail.push(at(0.16));
    const dot = at(0.16), w = 0.08 * s;
    return svg(s, s,
      `<path d="${whole}" fill="none" stroke="${edge}" stroke-width="${f(w)}" stroke-linejoin="round"/>` +
      `<path d="M${tail.map(P).join("L")}" fill="none" stroke="${accent}" stroke-width="${f(w)}" stroke-linecap="round" stroke-linejoin="round"/>` +
      `<circle cx="${f(dot[0])}" cy="${f(dot[1])}" r="${f(0.12 * s)}" fill="${accent}"/>`, "g");
  }

  // Info (release.md 1.2; #583), in a box of s: the ring of the "none" mark (radius 0.42 s, line 0.12 s) with an "i"
  // inside: a dot at (0.5, 0.31) radius 0.07 s and a bar from y 0.43 to 0.72, width 0.11 s, rounded. Always ink_2: it is
  // not a state, so it never takes a state colour. For lines that only tell (an update was stopped, a file left out).
  function info(s, color) {
    const c = s / 2, r = s * 0.42, sw = Math.max(1.5, s * 0.12), col = color || "var(--ink-2)";
    return svg(s, s,
      `<circle cx="${c}" cy="${c}" r="${r - sw / 2}" fill="none" stroke="${col}" stroke-width="${sw}"/>` +
      `<circle cx="${c}" cy="${(s * 0.31).toFixed(2)}" r="${(s * 0.07).toFixed(2)}" fill="${col}"/>` +
      `<rect x="${(c - s * 0.055).toFixed(2)}" y="${(s * 0.43).toFixed(2)}" width="${(s * 0.11).toFixed(2)}" height="${(s * 0.29).toFixed(2)}" rx="${(s * 0.05).toFixed(2)}" fill="${col}"/>`, "g");
  }

  // Download, 14 x 14 (release.md 2.1; #583): a stem (7, 2)-(7, 8.5), a chevron (3.8, 5.6)-(7, 8.8)-(10.2, 5.6) and a tray
  // line (2.5, 11.8)-(11.5, 11.8). Line 1.4, round ends and joins. On the strip's button "新しいバージョンがあります".
  function download(color) {
    const c = color || "currentColor";
    return svg(14, 14, `<path d="M7 2L7 8.5M3.8 5.6L7 8.8L10.2 5.6M2.5 11.8L11.5 11.8" fill="none" stroke="${c}" ` +
      `stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/>`, "ic");
  }

  // Language (languages.md 1.3; #1179): a globe in a box of 16: a circle, its equator, and one meridian ellipse. It marks the
  // control that changes the language of the screen, for someone who cannot read the current one.
  function globe(color) {
    const c = color || "currentColor";
    return svg(16, 16, `<g fill="none" stroke="${c}" stroke-width="1.3"><circle cx="8" cy="8" r="6.35"/>` +
      `<ellipse cx="8" cy="8" rx="2.8" ry="6.35"/><path d="M1.65 8H14.35"/></g>`, "globe");
  }

  // The mark of a control that opens a list (languages.md 1.3): two lines, in a box of 12.
  function chevron(color) {
    return svg(12, 12, `<path d="M2.5 4.25L6 7.75L9.5 4.25" fill="none" stroke="${color || "currentColor"}" stroke-width="1.6" ` +
      `stroke-linecap="round" stroke-linejoin="round"/>`, "chev");
  }

  window.OpenUTIcons = { state, tracker, star, dongle, usb, battery, gear, power, more, close, minimize, maximize, back, unpair, busy, led, arc, batteryLow, eight, check, info, download, globe, chevron };
})();

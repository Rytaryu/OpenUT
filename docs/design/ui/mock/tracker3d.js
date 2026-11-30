// The tracker model of the setup scan (setup.md 4.3): a rounded block in 3D, drawn as flat convex faces so that the app
// can draw it with egui's convex polygons and one mesh (no GPU 3D). It turns and tilts with the tracker in the hand.
// Units of the model: the 60 x 48 grid of the tracker pictogram (m1.md 1.4); the front outline is the pictogram's body.
// Frame of the view (right-handed): x to the right of the screen, y up, z out of the screen towards the viewer.
// The model at rest (rotation 1): its camera side faces into the screen (-z, the front of the area), its base faces the
// viewer (+z), its top is up. The viewer stands behind the user, a little above (VIEW.elev).
(() => {
  "use strict";
  const MODEL = {
    w: 48, h: 40, r: 15,                         // the outline seen from the front (m1.md 1.4: 48 x 40, rounded 15)
    d: 22, bevel: 2.5,                           // depth (camera side to base side); the bevel on both edges
    seg: 18,                                     // segments per quarter of a rounded corner
    frame: { w: 30, h: 23, r: 8, line: 2 },     // the inner frame on the camera side (m1.md 1.4)
    lens: { x: 18.5, r: 2.4, seg: 20 },          // the two cameras, left and right of the frame
    base: { w: 30, h: 22, r: 5, d: 3.5 },       // the mount on the back
    hole: { r: 3, seg: 20 },                     // the screw hole of the mount
  };
  // elev: how far above the user the viewer is (deg); f: the distance of the eye (px of the 400 box);
  // light: towards the light, in the frame of the view; amb + dif: the shading (setup.md 4.3).
  const VIEW = { elev: 12, f: 760, light: [-0.32, 0.62, 0.72], amb: 0.46, dif: 0.54 };
  // Albedo per look: body, base (the mount), marks (frame, cameras, hole).
  const LOOK = {
    on: { body: [236, 239, 244], base: [198, 204, 214], mark: "#1C212B" },
    grey: { body: [156, 164, 178], base: [132, 140, 154], mark: "#1C212B" },
  };

  // ---------- vectors, quaternions ----------
  const dot = (a, b) => a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
  const cross = (a, b) => [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
  const norm = (a) => { const l = Math.hypot(a[0], a[1], a[2]) || 1; return [a[0] / l, a[1] / l, a[2] / l]; };
  const sub = (a, b) => [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
  const rad = (d) => (d * Math.PI) / 180;
  // Quaternion [w, x, y, z].
  const qAxis = (axis, deg) => { const a = norm(axis), h = rad(deg) / 2, s = Math.sin(h); return [Math.cos(h), a[0] * s, a[1] * s, a[2] * s]; };
  const qMul = (p, q) => [
    p[0] * q[0] - p[1] * q[1] - p[2] * q[2] - p[3] * q[3],
    p[0] * q[1] + p[1] * q[0] + p[2] * q[3] - p[3] * q[2],
    p[0] * q[2] - p[1] * q[3] + p[2] * q[0] + p[3] * q[1],
    p[0] * q[3] + p[1] * q[2] - p[2] * q[1] + p[3] * q[0],
  ];
  const qMat = ([w, x, y, z]) => [
    [1 - 2 * (y * y + z * z), 2 * (x * y - w * z), 2 * (x * z + w * y)],
    [2 * (x * y + w * z), 1 - 2 * (x * x + z * z), 2 * (y * z - w * x)],
    [2 * (x * z - w * y), 2 * (y * z + w * x), 1 - 2 * (x * x + y * y)],
  ];
  function qSlerp(a, b, t) {
    let d = a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3];
    if (d < 0) { b = b.map((v) => -v); d = -d; }
    if (d > 0.9995) return norm4(a.map((v, i) => v + (b[i] - v) * t));
    const th = Math.acos(d), s = Math.sin(th), ka = Math.sin((1 - t) * th) / s, kb = Math.sin(t * th) / s;
    return a.map((v, i) => v * ka + b[i] * kb);
  }
  const norm4 = (q) => { const l = Math.hypot(q[0], q[1], q[2], q[3]) || 1; return q.map((v) => v / l); };
  const mv = (m, v) => [dot(m[0], v), dot(m[1], v), dot(m[2], v)];
  const mm = (a, b) => a.map((row) => [0, 1, 2].map((j) => row[0] * b[0][j] + row[1] * b[1][j] + row[2] * b[2][j]));

  // The camera axis from aim (the swing point of the design 4.3: degrees, x left +, y up +): the swing angle is the
  // distance from the centre, its direction on the screen is (-x, y). Into the screen at rest.
  function axisOfAim(aim) {
    const a = Math.hypot(aim.x, aim.y);
    if (a < 1e-6) return [0, 0, -1];
    const s = Math.sin(rad(a)), dx = -aim.x / a, dy = aim.y / a;
    return [s * dx, s * dy, -Math.cos(rad(a))];
  }
  // The rotation of the model from aim and a tilt (roll, deg; + turns the top to the right as the user sees it from
  // behind): the shortest turn from rest to the camera axis, then the tilt around that axis (setup.md 4.3, the mockup
  // and the fallback when orientation is not there).
  function fromAim(aim, roll) {
    const F = axisOfAim(aim), z = [0, 0, -1];
    const ax = cross(z, F), s = Math.hypot(ax[0], ax[1], ax[2]), c = dot(z, F);
    let swing = [1, 0, 0, 0];
    if (s > 1e-9) swing = qAxis(ax, (Math.atan2(s, c) * 180) / Math.PI);
    else if (c < 0) swing = qAxis([0, 1, 0], 180);
    return qMul(qAxis(F, roll || 0), swing);
  }

  // ---------- geometry (model units) ----------
  function outline(w, h, r, seg) {
    const pts = [], cx = w / 2 - r, cy = h / 2 - r;
    const corners = [[cx, cy, 0], [-cx, cy, 90], [-cx, -cy, 180], [cx, -cy, 270]]; // counter-clockwise seen from +z
    for (const [x0, y0, a0] of corners)
      for (let i = 0; i <= seg; i++) { const a = rad(a0 + (90 * i) / seg); pts.push([x0 + r * Math.cos(a), y0 + r * Math.sin(a)]); }
    return pts;
  }
  const ring = (ins, z, o = MODEL) => outline(o.w - 2 * ins, o.h - 2 * ins, Math.max(o.r - ins, 0.5), MODEL.seg).map(([x, y]) => [x, y, z]);
  const circle = (cx, cy, r, z, n) => Array.from({ length: n }, (_, i) => { const a = (2 * Math.PI * i) / n; return [cx + r * Math.cos(a), cy + r * Math.sin(a), z]; });
  // Faces: {pts, part: body|base, n (outward normal, model frame)}. Caps and strips between rings.
  const GEO = (() => {
    const M = MODEL, z0 = -M.d / 2, z1 = M.d / 2;
    const rings = [ring(M.bevel, z0), ring(0, z0 + M.bevel), ring(0, z1 - M.bevel), ring(M.bevel, z1)];
    const faces = [];
    const strip = (A, B, part) => {
      for (let i = 0; i < A.length; i++) {
        const j = (i + 1) % A.length, pts = [A[i], A[j], B[j], B[i]];
        const c = pts.reduce((s, p) => [s[0] + p[0] / 4, s[1] + p[1] / 4, s[2] + p[2] / 4], [0, 0, 0]);
        let n = norm(cross(sub(pts[1], pts[0]), sub(pts[3], pts[0])));
        const out = part === "base" ? [c[0], c[1], 0] : c; // outward: away from the axis of the part
        if (dot(n, out) < 0) n = n.map((v) => -v);
        faces.push({ pts, part, n });
      }
    };
    faces.push({ pts: rings[0].slice().reverse(), part: "body", n: [0, 0, -1], cap: "front" });
    strip(rings[0], rings[1], "body"); strip(rings[1], rings[2], "body"); strip(rings[2], rings[3], "body");
    faces.push({ pts: rings[3], part: "body", n: [0, 0, 1], cap: "back" });
    const B = M.base, b0 = ring(0, z1, B), b1 = ring(0, z1 + B.d, B);
    strip(b0, b1, "base");
    faces.push({ pts: b1, part: "base", n: [0, 0, 1], cap: "base" });
    const zf = z0 - 0.01, zb = z1 + B.d + 0.01;
    const marks = {
      frame: ring(0, zf, M.frame),
      lenses: [circle(-M.lens.x, 0, M.lens.r, zf, M.lens.seg), circle(M.lens.x, 0, M.lens.r, zf, M.lens.seg)],
      hole: circle(0, 0, M.hole.r, zb, M.hole.seg),
      front: [0, 0, z0], // where the line of sight starts
    };
    return { faces, marks };
  })();

  // ---------- drawing ----------
  const f2 = (v) => (+v).toFixed(2);
  const rgb = (c, k) => `rgb(${c.map((v) => Math.round(Math.min(255, v * k))).join(",")})`;
  // Lay the model out: q (rotation), the centre on the screen (cx, cy, in the 400 box), s (px per model unit).
  // Returns the faces to draw in order (polygons in screen px with their colour), where the line of sight starts, and
  // whether the camera faces into the screen (then the line of sight is drawn before the model, else after).
  function layout(q, cx, cy, s, look) {
    const L = LOOK[look] || LOOK.on, e = rad(VIEW.elev), ce = Math.cos(e), se = Math.sin(e);
    const Rx = [[1, 0, 0], [0, ce, -se], [0, se, ce]];
    const V = mm(Rx, qMat(q)), l = norm(VIEW.light), eye = [0, 0, VIEW.f];
    const toView = (p) => mv(V, [p[0] * s, p[1] * s, p[2] * s]);
    const proj = (v) => { const k = VIEW.f / (VIEW.f - v[2]); return [cx + v[0] * k, cy - v[1] * k]; };
    const seen = (n, c) => dot(n, sub(eye, c)) > 0;
    const out = { body: [], base: [], front: false, back: false, baseCap: false };
    for (const f of GEO.faces) {
      const vs = f.pts.map(toView), n = mv(V, f.n);
      const c = vs.reduce((a, v) => [a[0] + v[0] / vs.length, a[1] + v[1] / vs.length, a[2] + v[2] / vs.length], [0, 0, 0]);
      if (!seen(n, c)) continue;
      const shade = VIEW.amb + VIEW.dif * Math.max(0, dot(n, l));
      const col = rgb(f.part === "base" ? L.base : L.body, shade);
      out[f.part].push({ pts: vs.map(proj), col });
      if (f.cap === "front") out.front = true;
      if (f.cap === "back") out.back = true;
      if (f.cap === "base") out.baseCap = true;
    }
    const mark = (pts) => pts.map((p) => proj(toView(p)));
    const fz = mv(V, [0, 0, -1])[2];
    return { out, mark, start: proj(toView(GEO.marks.front)), into: fz <= 0, L };
  }
  const poly = (pts, fill) => `<polygon points="${pts.map((p) => p.map(f2).join(",")).join(" ")}" fill="${fill}" stroke="${fill}" stroke-width="0.7" stroke-linejoin="round"/>`;
  // The model as SVG. o: {q, cx, cy, s, look}.
  function svg(o) {
    const { out, mark, L } = layout(o.q, o.cx, o.cy, o.s, o.look);
    let body = out.body.map((f) => poly(f.pts, f.col)).join("");
    if (out.front) {
      const fr = mark(GEO.marks.frame);
      body += `<polygon points="${fr.map((p) => p.map(f2).join(",")).join(" ")}" fill="none" stroke="${L.mark}" stroke-width="${f2(MODEL.frame.line * o.s * 0.9)}" stroke-linejoin="round"/>`;
      body += GEO.marks.lenses.map((c) => poly(mark(c), L.mark)).join("");
    }
    let base = out.base.map((f) => poly(f.pts, f.col)).join("");
    if (out.baseCap) base += poly(mark(GEO.marks.hole), L.mark);
    // The mount sits on the back: in front of the body when the back is seen, behind it otherwise.
    return out.back ? body + base : base + body;
  }
  // The line of sight (setup.md 4.3): a band from the camera side of the model to the point it looks at, fading out.
  function sight(o, to, id) {
    const { start, into } = layout(o.q, o.cx, o.cy, o.s, o.look);
    const dx = to[0] - start[0], dy = to[1] - start[1], len = Math.hypot(dx, dy);
    if (len < 4) return { svg: "", into };
    const nx = -dy / len, ny = dx / len, w0 = 9 * o.s / 2.5, w1 = 5;
    const pts = [[start[0] + nx * w0, start[1] + ny * w0], [to[0] + nx * w1, to[1] + ny * w1], [to[0] - nx * w1, to[1] - ny * w1], [start[0] - nx * w0, start[1] - ny * w0]];
    const g = `<defs><linearGradient id="${id}" gradientUnits="userSpaceOnUse" x1="${f2(start[0])}" y1="${f2(start[1])}" x2="${f2(to[0])}" y2="${f2(to[1])}">` +
      `<stop offset="0" stop-color="var(--ink)" stop-opacity="0.30"/><stop offset="1" stop-color="var(--ink)" stop-opacity="0.08"/></linearGradient></defs>`;
    return { svg: g + `<polygon points="${pts.map((p) => p.map(f2).join(",")).join(" ")}" fill="url(#${id})"/>`, into };
  }

  window.OpenUTTracker3D = { MODEL, VIEW, LOOK, fromAim, axisOfAim, qSlerp, qAxis, qMul, svg, sight, layout };
})();

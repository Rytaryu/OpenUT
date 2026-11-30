// The tracker model of the setup scan (setup.md 4.7): the VIVE Ultimate Tracker as a rounded block in 3D, drawn as flat
// convex faces so that the app can draw it with egui's convex polygons (no GPU 3D). It turns and tilts with the tracker
// in the hand. The shape is drawn for OpenUT from the size of the product (77 x 58.6 x 27.3 mm) and how it looks in the
// hand: a rounded body a little wider at the top; on the front, a flat plate with a camera at each end, turned a little
// outwards; on the back, the mount; the light on the top edge. No logo, no picture or model from HTC.
// Units of the model: mm. Frame of the view (right-handed): x to the right of the screen, y up, z out of the screen
// towards the user's back. The model at rest (rotation 1): the front (plate and cameras) looks forward (-z, the front of
// the area, the computer for areas 0 and 4), the mount faces the user (+z), the light is on the top.
// The picture is a mirror (owner's 5th reply on #175): the tracker as seen from the front of the area, reflected so
// that left stays left. z is flipped before the view (VIEW.mirror): at rest the front faces the viewer, a swing to the
// left goes to the left of the screen, a tilt to the right tilts to the right. The viewer is a little above
// (VIEW.elev). The model turns by VIEW.swing of the swing (54 deg for 90), so that its front stays in view and it
// still turns towards where the camera looks, as VIVE Hub's model does; the tilt is shown in full.
(() => {
  "use strict";
  const MODEL = {
    a: 38.5, b: 29.3, n: 2.8, taper: 0.09,     // half width and half height of the outline (77 x 58.6), its squareness,
                                               // and how much narrower the bottom is than the top
    seg: 112,                                  // points on the outline
    // The body: rings of the outline along z (mount side +13.65 to front -13.65), each drawn in by `in` mm. Rounded at
    // both edges, more on the front (the front is domed).
    rings: [[13.65, 5.0], [12.2, 1.6], [9.0, 0], [-4.0, 0], [-9.0, 1.8], [-12.2, 4.2], [-13.65, 7.0]],
    plate: { in: 12.5, top: 1.1, bevel: 0.9 },   // the flat plate on the front: drawn in from the outline, raised, bevelled
    mount: { in: 15, hole: 3.2 },                // the mount on the back (seen at rest, from behind)
    lens: { y: 2, z: -6.0, toe: 0.45, bezel: 6.0, glass: 3.6, seg: 28 }, // a camera at each end of the front: height,
                                                                          // depth, how far it turns to the front, radii
    led: { z: -4.5, r: 1.7, seg: 16 },           // the light on the top edge, towards the front
  };
  // elev: how far above the user the viewer is (deg); f: the distance of the eye (px of the 400 box).
  // par: the distance of a second, wide eye at the centre of the field: a model away from the centre is seen a little
  // from the side (atan(offset / par)). 0: not used (the mirror shows the front anyway; setup.md 4.7).
  // light: towards the light, in the frame of the view (upper left, in front); amb + dif + spec^shine: the shading.
  const VIEW = { mirror: true, swing: 0.6, elev: 12, f: 760, par: 0, light: [-0.38, 0.66, 0.65], amb: 0.48, dif: 0.56, spec: 0.22, shine: 14 };
  // Colours per look (RGB): body (the mount side too), plate, the cameras (bezel, glass, rim; the bezel colour also
  // draws the mount), the light. The tracker is black; the model is drawn
  // in greys light enough to stand out on the dark field (setup.md 7). grey (a hint holds): flat light (flat), no shine,
  // the light off.
  const LOOK = {
    on: { body: [158, 166, 180], plate: [196, 202, 212], bezel: [34, 38, 46], glass: [10, 12, 16], rim: [206, 212, 222], led: "#45C486" },
    grey: { body: [168, 170, 176], plate: [184, 186, 192], bezel: [70, 72, 78], glass: [40, 42, 46], rim: [196, 198, 204], led: "#6B7588", flat: [0.62, 0.2] },
  };

  // ---------- vectors, quaternions ----------
  const dot = (a, b) => a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
  const cross = (a, b) => [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
  const norm = (a) => { const l = Math.hypot(a[0], a[1], a[2]) || 1; return [a[0] / l, a[1] / l, a[2] / l]; };
  const add = (a, b) => [a[0] + b[0], a[1] + b[1], a[2] + b[2]];
  const sub = (a, b) => [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
  const mul = (a, k) => [a[0] * k, a[1] * k, a[2] * k];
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
  const norm4 = (q) => { const l = Math.hypot(q[0], q[1], q[2], q[3]) || 1; return q.map((v) => v / l); };
  function qSlerp(a, b, t) {
    let d = a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3];
    if (d < 0) { b = b.map((v) => -v); d = -d; }
    if (d > 0.9995) return norm4(a.map((v, i) => v + (b[i] - v) * t));
    const th = Math.acos(d), s = Math.sin(th), ka = Math.sin((1 - t) * th) / s, kb = Math.sin(t * th) / s;
    return a.map((v, i) => v * ka + b[i] * kb);
  }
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
  // behind): the shortest turn from rest to the camera axis, then the tilt around that axis (setup.md 4.7: the mockup,
  // and the app while the design's orientation is not settled).
  // The swing is shown at VIEW.swing of its size (setup.md 4.7); the tilt is around the shown camera axis.
  function fromAim(aim, roll) {
    const k = VIEW.swing == null ? 1 : VIEW.swing;
    const F = axisOfAim({ x: aim.x * k, y: aim.y * k }), z = [0, 0, -1];
    const ax = cross(z, F), s = Math.hypot(ax[0], ax[1], ax[2]), c = dot(z, F);
    let swing = [1, 0, 0, 0];
    if (s > 1e-9) swing = qAxis(ax, (Math.atan2(s, c) * 180) / Math.PI);
    else if (c < 0) swing = qAxis([0, 1, 0], 180);
    return qMul(qAxis(F, roll || 0), swing);
  }

  // ---------- geometry (mm) ----------
  // The outline seen from the plate side: a superellipse, |x/a|^n + |y/b|^n = 1, narrowed towards the bottom.
  // Counter-clockwise seen from +z. `inset` draws it in by about that many mm.
  function outline(inset) {
    const M = MODEL, a = M.a - inset, b = M.b - inset, pts = [];
    for (let i = 0; i < M.seg; i++) {
      const t = (2 * Math.PI * i) / M.seg, c = Math.cos(t), s = Math.sin(t);
      const y = b * Math.sign(s) * Math.pow(Math.abs(s), 2 / M.n);
      const x = a * Math.sign(c) * Math.pow(Math.abs(c), 2 / M.n) * (1 - M.taper * (b - y) / (2 * b));
      pts.push([x, y]);
    }
    return pts;
  }
  const at = (pts, z) => pts.map(([x, y]) => [x, y, z]);
  // A disc of radius r around c, facing n (n seg points).
  function disc(c, n, r, seg) {
    const u = norm(Math.abs(n[1]) < 0.9 ? cross(n, [0, 1, 0]) : cross(n, [1, 0, 0])), v = cross(n, u);
    return Array.from({ length: seg }, (_, i) => { const t = (2 * Math.PI * i) / seg; return add(c, add(mul(u, r * Math.cos(t)), mul(v, r * Math.sin(t)))); });
  }
  // Where the outline (drawn in by inset) meets the line y = y0 on the right: its x.
  function edgeX(inset, y0) {
    const pts = outline(inset);
    let best = 0;
    for (let i = 0; i < pts.length; i++) {
      const [x0, ya] = pts[i], [x1, yb] = pts[(i + 1) % pts.length];
      if (x0 > 0 && (ya - y0) * (yb - y0) <= 0 && ya !== yb) best = Math.max(best, x0 + ((y0 - ya) / (yb - ya)) * (x1 - x0));
    }
    return best;
  }
  // How far the body is drawn in at depth z (between two rings, linear).
  function edgeIn(z) {
    const r = MODEL.rings;
    for (let i = 0; i + 1 < r.length; i++) {
      const [z0, a] = r[i], [z1, b] = r[i + 1];
      if ((z - z0) * (z - z1) <= 0) return z0 === z1 ? a : a + ((z - z0) / (z1 - z0)) * (b - a);
    }
    return 0;
  }
  // Faces: {pts, part, n (outward normal, model frame), cap?}. The body and the plate are each convex.
  const GEO = (() => {
    const M = MODEL, faces = [];
    const strip = (A, B, part) => {
      for (let i = 0; i < A.length; i++) {
        const j = (i + 1) % A.length, pts = [A[i], A[j], B[j], B[i]];
        const c = pts.reduce((s, p) => add(s, mul(p, 0.25)), [0, 0, 0]);
        let n = norm(cross(sub(pts[1], pts[0]), sub(pts[3], pts[0])));
        if (dot(n, [c[0], c[1], 0]) < 0) n = mul(n, -1); // outward: away from the axis
        faces.push({ pts, part, n });
      }
    };
    const R = M.rings.map(([z, ins]) => at(outline(ins), z));
    faces.push({ pts: R[0], part: "body", n: [0, 0, 1], cap: "back" });
    for (let i = 0; i + 1 < R.length; i++) strip(R[i], R[i + 1], "body");
    const zf = M.rings[M.rings.length - 1][0];
    faces.push({ pts: R[R.length - 1].slice().reverse(), part: "body", n: [0, 0, -1], cap: "front" });
    const P = M.plate, p0 = at(outline(P.in), zf), p1 = at(outline(P.in + P.bevel), zf - P.top);
    strip(p0, p1, "plate");
    faces.push({ pts: p1.slice().reverse(), part: "plate", n: [0, 0, -1], cap: "plate" });
    // The cameras: on the left and right ends of the front, turned a little towards the front (-z).
    const xe = edgeX(edgeIn(M.lens.z), M.lens.y) - 0.4;
    const lenses = [-1, 1].map((sgn) => {
      const n = norm([sgn, 0, -M.lens.toe]), c = [sgn * xe, M.lens.y, M.lens.z];
      return { n, bezel: disc(add(c, mul(n, 0.3)), n, M.lens.bezel, M.lens.seg), glass: disc(add(c, mul(n, 0.6)), n, M.lens.glass, M.lens.seg),
               glint: disc(add(add(c, mul(n, 0.8)), [0, 1.4, 0]), n, 1.1, 10) };
    });
    // The light: on the top edge, in the middle.
    const ledN = norm([0, 1, -0.15]), led = disc([0, M.b - 0.3, M.led.z], ledN, M.led.r, M.led.seg);
    // The mount and its screw hole, on the back.
    const zb = M.rings[0][0] + 0.05;
    const mount = at(outline(M.mount.in), zb), hole = disc([0, 0, zb + 0.05], [0, 0, 1], M.mount.hole, 20);
    return { faces, lenses, led: { pts: led, n: ledN }, mount, hole };
  })();

  // ---------- drawing ----------
  const f2 = (v) => (+v).toFixed(2);
  const rgb = (c, k) => `rgb(${c.map((v) => Math.round(Math.max(0, Math.min(255, v * k)))).join(",")})`;
  // Lay the model out: q (rotation), the centre on the screen (cx, cy, in the 400 box), s (px per mm), look.
  // Returns the visible faces with their colours (polygons in screen px), and which caps are seen.
  function layout(q, cx, cy, s, look, off) {
    const L = LOOK[look] || LOOK.on, e = rad(VIEW.elev), ce = Math.cos(e), se = Math.sin(e);
    const Rx = [[1, 0, 0], [0, ce, -se], [0, se, ce]];
    // The model seen from the centre of the field: turned by atan(dx / par) around y and atan(-dy / par) around x.
    const [ox, oy] = VIEW.par > 0 && off ? off : [0, 0], par = VIEW.par || 1;
    const py = Math.atan2(ox, par), px = -Math.atan2(-oy, par);
    const Ry = [[Math.cos(py), 0, Math.sin(py)], [0, 1, 0], [-Math.sin(py), 0, Math.cos(py)]];
    const Rp = [[1, 0, 0], [0, Math.cos(px), -Math.sin(px)], [0, Math.sin(px), Math.cos(px)]];
    // The mirror: flip z of the model, after its rotation, before the view (an orthogonal matrix, so normals follow).
    const Mz = VIEW.mirror ? [[1, 0, 0], [0, 1, 0], [0, 0, -1]] : [[1, 0, 0], [0, 1, 0], [0, 0, 1]];
    const V = mm(Rx, mm(Rp, mm(Ry, mm(Mz, qMat(q))))), l = norm(VIEW.light), eye = [0, 0, VIEW.f];
    const toView = (p) => mv(V, mul(p, s));
    const proj = (v) => { const k = VIEW.f / (VIEW.f - v[2]); return [cx + v[0] * k, cy - v[1] * k]; };
    const centre = (vs) => vs.reduce((a, v) => add(a, mul(v, 1 / vs.length)), [0, 0, 0]);
    const seen = (n, vs) => dot(n, sub(eye, centre(vs))) > 0;
    const shade = (n, vs) => {
      if (L.flat) return { k: L.flat[0] + L.flat[1] * Math.max(0, dot(n, l)), sp: 0 };
      const h = norm(add(l, norm(sub(eye, centre(vs)))));
      return { k: VIEW.amb + VIEW.dif * Math.max(0, dot(n, l)), sp: VIEW.spec * Math.pow(Math.max(0, dot(n, h)), VIEW.shine) };
    };
    const colour = (alb, sh) => rgb(alb.map((v) => v * sh.k + 255 * sh.sp), 1);
    const out = { body: [], plate: [], caps: {} };
    for (const f of GEO.faces) {
      const vs = f.pts.map(toView), n = mv(V, f.n);
      if (!seen(n, vs)) continue;
      out[f.part].push({ pts: vs.map(proj), col: colour(L[f.part], shade(n, vs)) });
      if (f.cap) out.caps[f.cap] = true;
    }
    const flat = (pts) => pts.map((p) => proj(toView(p)));
    const lenses = GEO.lenses.map((c) => {
      const n = mv(V, c.n), vs = c.bezel.map(toView);
      return seen(n, vs) ? { bezel: flat(c.bezel), glass: flat(c.glass), glint: flat(c.glint), sh: shade(n, vs) } : null;
    }).filter(Boolean);
    const ledN = mv(V, GEO.led.n), ledVs = GEO.led.pts.map(toView);
    const led = seen(ledN, ledVs) ? flat(GEO.led.pts) : null;
    return { out, L, lenses, led, mount: flat(GEO.mount), hole: flat(GEO.hole), colour };
  }
  const pts2 = (pts) => pts.map((p) => p.map(f2).join(",")).join(" ");
  const poly = (pts, fill) => `<polygon points="${pts2(pts)}" fill="${fill}" stroke="${fill}" stroke-width="0.7" stroke-linejoin="round"/>`;
  // The model as SVG. o: {q, cx, cy, s, look, off: its offset from the centre of the field in px (dx right, dy down)}.
  // Order: the body (convex, so its visible faces never overlap), the mount on the back or the plate on the front
  // (whichever cap faces the viewer), then the cameras and the light.
  function svg(o) {
    const { out, L, lenses, led, mount, hole, colour } = layout(o.q, o.cx, o.cy, o.s, o.look, o.off);
    let s = out.body.map((f) => poly(f.pts, f.col)).join("");
    if (out.caps.back)
      s += `<polygon points="${pts2(mount)}" fill="none" stroke="rgb(${L.bezel.join(",")})" stroke-width="${f2(1.2 * o.s)}" stroke-linejoin="round"/>` +
        poly(hole, `rgb(${L.bezel.join(",")})`);
    if (out.caps.front) s += out.plate.map((f) => poly(f.pts, f.col)).join("");
    // The cameras: a light rim (so a camera shows on the darkest side too), the dark bezel, the glass and a glint.
    for (const c of lenses)
      s += `<polygon points="${pts2(c.bezel)}" fill="${colour(L.bezel, c.sh)}" stroke="rgb(${L.rim.join(",")})" stroke-width="${f2(0.9 * o.s)}" stroke-linejoin="round"/>` + poly(c.glass, colour(L.glass, { k: 1, sp: c.sh.sp * 0.6 })) +
        `<polygon points="${pts2(c.glint)}" fill="#ECEFF4" opacity="${f2(0.25 + c.sh.sp)}"/>`;
    if (led) s += poly(led, L.led);
    return s;
  }

  window.OpenUTTracker3D = { MODEL, VIEW, LOOK, fromAim, axisOfAim, qSlerp, qAxis, qMul, svg, layout };
})();

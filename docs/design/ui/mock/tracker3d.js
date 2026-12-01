// The tracker model of the setup scan (setup.md 4.7): the VIVE Ultimate Tracker as a rounded block in 3D, drawn as flat
// convex faces so that the app can draw it with egui's convex polygons (no GPU 3D). It turns and tilts with the tracker
// in the hand. The shape is drawn for OpenUT from the size of the product (77 x 58.6 x 27.3 mm) and the owner's photos
// of it (#175, 2026-11-30): a body in two parts, a knurled band at the back and a domed shell at the front; on the
// front, a large flat plate with a rounded triangle on it (like a brand mark, but not HTC's logo), and between the
// plate and the ends a camera on each side, sunk in the shoulder of the shell and looking outwards and forwards; the
// light on the top edge; the USB-C port in the band at the bottom; on the back, the mount with its contacts and holes.
// No picture, model or logo from HTC.
// Units of the model: mm. Frame of the view (right-handed): x to the right of the screen, y up, z out of the screen
// towards the user's back. The model at rest (rotation 1): the front (plate and cameras) looks forward (-z, the front of
// the area, the computer for areas 0 and 4), the mount faces the user (+z), the light is on the top.
// The picture is a mirror (owner's 5th reply on #175): the tracker as seen from the front of the area, reflected so
// that left stays left. z is flipped before the view (VIEW.mirror): at rest the front faces the viewer, a swing to the
// left goes to the left of the screen, a tilt to the right tilts to the right. The viewer is a little above
// (VIEW.elev). The model turns as far as the hand (VIEW.swing 1): at a swing of 90 deg it is seen from the end, and the
// front no longer shows (owner's 7th reply on #175: that is fine). The tilt is shown in full.
(() => {
  "use strict";
  const MODEL = {
    a: 38.5, b: 29.3, n: 3.4, taper: 0.04,     // half width and half height of the outline (77 x 58.6), its squareness,
                                               // and how much narrower the bottom is than the top
    seg: 112,                                  // points on the outline
    // The body: rings of the outline along z (back +13.65 to front), each drawn in by ix (sideways) and iy (up and
    // down) mm, and what the strip from that ring to the next is: the knurled band at the back, the shell at the front.
    // The shell slopes much more at the ends (where the cameras sit) than at the top and bottom.
    rings: [[13.65, 3.0, 3.0, "band"], [12.4, 0.7, 0.7, "band"], [11.4, 0, 0, "band"], [1.6, 0, 0, "shell"],
            [0.4, 0.25, 0.2, "shell"], [-3.5, 1.6, 1.0, "shell"], [-7.0, 5.0, 2.2, "shell"], [-10.3, 11.5, 4.2, null]],
    // The plate on the front: a rounded square of its own (half sizes, squareness, taper), raised from the front of
    // the shell and bevelled.
    plate: { a: 23.5, b: 22.5, n: 3.6, taper: 0.05, y: 0.5, top: 2.6, bevel: 0.8 },
    // The mark on the plate: a rounded triangle, pointing up (centre height, side, corner radius, line width).
    mark: { y: 7.5, side: 12, r: 2.2, w: 1.4 },
    // A camera on each side, sunk in the shoulder of the shell: the centre (height, depth); the window, an oval on the
    // surface (half sizes along the slope and up, in mm of the surface), with a bevel around it (its width); the lens
    // in the window (radii of the bezel and the glass). Every point lies on the surface of the shell, so the camera
    // follows its curve and never stands out of the outline.
    lens: { y: 3, z: -7.0, win: [5.0, 4.3], bevel: 1.2, bezel: 3.1, glass: 2.1, seg: 32 },
    led: { z: -1.0, r: 1.4, seg: 16 },           // the light on the top edge of the shell
    usb: { z: 7.5, w: 9, h: 3.2 },               // the USB-C port in the band, at the bottom
    back: { slot: [24, 7], pins: 6, holes: [[27, 17], [2.2]] }, // the mount: contact slot (w, h), pins, holes (x, y; r)
  };
  // elev: how far above the user the viewer is (deg); f: the distance of the eye (px of the 400 box).
  // par: the distance of a second, wide eye at the centre of the field: a model away from the centre is seen a little
  // from the side (atan(offset / par)). 0: not used (the mirror shows the front anyway; setup.md 4.7).
  // light: towards the light, in the frame of the view (upper left, in front); amb + dif + spec^shine: the shading.
  // LENS_SEEN: a camera is drawn while its window faces the viewer by more than this (cos).
  const LENS_SEEN = 0.2;
  const VIEW = { mirror: true, swing: 1, elev: 12, f: 760, par: 0, light: [-0.38, 0.66, 0.65], amb: 0.48, dif: 0.56, spec: 0.22, shine: 14 };
  // Colours per look (RGB): the shell, the band, the plate, the mark (a factor of the plate's colour), the back, the
  // cameras (bevel, window, bezel, glass), the pins of the mount, dark details (seam, port, slot), the light. The tracker is black; the model is
  // drawn in greys light enough to stand out on the dark field (setup.md 7). grey (a hint holds): flat light (flat),
  // no shine.
  const LOOK = {
    on: { shell: [158, 166, 180], band: [146, 153, 166], plate: [190, 196, 207], mark: 0.62, back: [128, 134, 146],
          bevel: [172, 179, 192], window: [26, 29, 36], bezel: [58, 63, 74], glass: [6, 7, 10], rim: [206, 212, 222], dark: [36, 40, 48], led: "#C6CCD6" },
    grey: { shell: [168, 170, 176], band: [158, 160, 166], plate: [180, 182, 188], mark: 0.75, back: [140, 142, 148],
            bevel: [178, 180, 186], window: [64, 66, 72], bezel: [84, 86, 92], glass: [40, 42, 46], rim: [196, 198, 204], dark: [80, 82, 88], led: "#8B94A4", flat: [0.62, 0.2] },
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
  // A superellipse |x/a|^n + |y/b|^n = 1, narrowed towards the bottom by taper; counter-clockwise seen from +z.
  function superellipse(a, b, n, taper, seg, y0) {
    const pts = [];
    for (let i = 0; i < seg; i++) {
      const t = (2 * Math.PI * i) / seg, c = Math.cos(t), s = Math.sin(t);
      const y = b * Math.sign(s) * Math.pow(Math.abs(s), 2 / n);
      pts.push([a * Math.sign(c) * Math.pow(Math.abs(c), 2 / n) * (1 - (taper * (b - y)) / (2 * b)), y + (y0 || 0)]);
    }
    return pts;
  }
  // The outline of the body, drawn in by ix sideways and iy up and down.
  const outline = (ix, iy) => superellipse(MODEL.a - ix, MODEL.b - iy, MODEL.n, MODEL.taper, MODEL.seg);
  const at = (pts, z) => pts.map(([x, y]) => [x, y, z]);
  // A disc of radius r around c, facing n (seg points); sx stretches it along the disc's first axis.
  function disc(c, n, r, seg, sx) {
    const u = norm(Math.abs(n[1]) < 0.9 ? cross(n, [0, 1, 0]) : cross(n, [1, 0, 0])), v = cross(n, u);
    return Array.from({ length: seg }, (_, i) => { const t = (2 * Math.PI * i) / seg; return add(c, add(mul(u, r * (sx || 1) * Math.cos(t)), mul(v, r * Math.sin(t)))); });
  }
  // How far the body is drawn in at depth z, sideways (k = 1) or up and down (k = 2): linear between rings; beyond the
  // first or the last ring, that ring's.
  function insetAt(z, k) {
    const r = MODEL.rings;
    if (z >= r[0][0]) return r[0][k];
    if (z <= r[r.length - 1][0]) return r[r.length - 1][k];
    for (let i = 0; i + 1 < r.length; i++) {
      const z0 = r[i][0], z1 = r[i + 1][0];
      if ((z - z0) * (z - z1) <= 0) return z0 === z1 ? r[i][k] : r[i][k] + ((z - z0) / (z1 - z0)) * (r[i + 1][k] - r[i][k]);
    }
    return 0;
  }
  // Where the outline (drawn in by ix, iy) meets the line y = y0 on the right: its x.
  function edgeX(ix, iy, y0) {
    const pts = outline(ix, iy);
    let best = 0;
    for (let i = 0; i < pts.length; i++) {
      const [x0, ya] = pts[i], [x1, yb] = pts[(i + 1) % pts.length];
      if (x0 > 0 && (ya - y0) * (yb - y0) <= 0 && ya !== yb) best = Math.max(best, x0 + ((y0 - ya) / (yb - ya)) * (x1 - x0));
    }
    return best;
  }
  // A rounded triangle pointing up, centred on (cx, cy), in the plane z (an outline of points).
  function roundedTriangle(cx, cy, side, r, z) {
    const h = (side * Math.sqrt(3)) / 2, vs = [[cx, cy + (2 * h) / 3], [cx - side / 2, cy - h / 3], [cx + side / 2, cy - h / 3]];
    const pts = [];
    vs.forEach((v, i) => {
      const p = vs[(i + 2) % 3], q = vs[(i + 1) % 3];
      const d1 = norm([p[0] - v[0], p[1] - v[1], 0]), d2 = norm([q[0] - v[0], q[1] - v[1], 0]);
      const k = r / Math.tan(Math.PI / 6); // the corners are 60 deg
      const a = [v[0] + d1[0] * k, v[1] + d1[1] * k], b = [v[0] + d2[0] * k, v[1] + d2[1] * k];
      const bis = norm([d1[0] + d2[0], d1[1] + d2[1], 0]), cd = r / Math.sin(Math.PI / 6), c = [v[0] + bis[0] * cd, v[1] + bis[1] * cd];
      let a0 = Math.atan2(a[1] - c[1], a[0] - c[0]), a1 = Math.atan2(b[1] - c[1], b[0] - c[0]);
      while (a1 > a0) a1 -= 2 * Math.PI;
      if (a0 - a1 > Math.PI) a1 += 2 * Math.PI;
      for (let j = 0; j <= 8; j++) { const t = a0 + ((a1 - a0) * j) / 8; pts.push([c[0] + r * Math.cos(t), c[1] + r * Math.sin(t), z]); }
    });
    return pts;
  }
  // Faces: {pts, part, n (outward normal, model frame), cap?}. The body and the plate are each convex.
  const GEO = (() => {
    const M = MODEL, faces = [];
    const strip = (A, B, part, cx, cy) => {
      const out = [];
      for (let i = 0; i < A.length; i++) {
        const j = (i + 1) % A.length, pts = [A[i], A[j], B[j], B[i]];
        const c = pts.reduce((s, p) => add(s, mul(p, 0.25)), [0, 0, 0]);
        let n = norm(cross(sub(pts[1], pts[0]), sub(pts[3], pts[0])));
        if (dot(n, [c[0] - (cx || 0), c[1] - (cy || 0), 0]) < 0) n = mul(n, -1); // outward: away from the axis
        const f = { pts, part, n };
        faces.push(f);
        out.push(f);
      }
      return out;
    };
    const R = M.rings.map(([z, ix, iy]) => at(outline(ix, iy), z));
    faces.push({ pts: R[0], part: "back", n: [0, 0, 1], cap: "back" });
    const strips = [];
    for (let i = 0; i + 1 < R.length; i++) strips.push(strip(R[i], R[i + 1], M.rings[i][3]));
    const zf = M.rings[M.rings.length - 1][0];
    faces.push({ pts: R[R.length - 1].slice().reverse(), part: "shell", n: [0, 0, -1], cap: "front" });
    // The seam between the band and the shell: the ring where the strips change, with the strips on either side.
    const si = M.rings.findIndex((r, i) => i > 0 && M.rings[i - 1][3] === "band" && r[3] === "shell");
    const seam = { pts: R[si], before: strips[si - 1], after: strips[si] };
    const P = M.plate, p0 = at(superellipse(P.a, P.b, P.n, P.taper, M.seg, P.y), zf);
    const p1 = at(superellipse(P.a - P.bevel, P.b - P.bevel, P.n, P.taper, M.seg, P.y), zf - P.top);
    strip(p0, p1, "plate", 0, P.y);
    faces.push({ pts: p1.slice().reverse(), part: "plate", n: [0, 0, -1], cap: "plate" });
    const mark = roundedTriangle(0, P.y + M.mark.y, M.mark.side, M.mark.r, zf - P.top - 0.05);
    // The cameras: sunk in the shoulder of the shell, at each end. A point (y, z) of the side maps to the surface
    // (x from the outline at that depth), so the window and the lens are drawn on the curve of the shell. The bevel is
    // the wall of the sink, cut in at 45 deg: each piece faces in towards the centre, so the side towards the light is
    // lit and the other side is in shadow, as on a real sunk window.
    const L = M.lens, sideX = (y, z) => edgeX(insetAt(z, 1), insetAt(z, 2), y);
    const lenses = [-1, 1].map((sgn) => {
      const h = 0.05;
      const surf = (y, z, lift) => {
        const x = sideX(y, z), dy = (sideX(y + h, z) - sideX(y - h, z)) / (2 * h), dz = (sideX(y, z + h) - sideX(y, z - h)) / (2 * h);
        const n = norm([sgn, -dy, -dz]);
        return { p: add([sgn * x, y, z], mul(n, lift)), n, dz };
      };
      const c = surf(L.y, L.z, 0), zFront = M.rings[M.rings.length - 1][0] + 0.2;
      // The depth reached by going d mm along the surface from the centre (d > 0 towards the back), at height y.
      const zAlong = (y, d) => {
        let z = L.z, went = 0;
        const step = 0.05 * Math.sign(d);
        while (went < Math.abs(d) && z + step > zFront && z + step < M.rings[0][0]) {
          const dx = sideX(y, z + step) - sideX(y, z);
          went += Math.hypot(dx, step);
          z += step;
        }
        return z;
      };
      // A ring on the surface: half sizes a (along the slope, in mm of the surface) and b (up), lifted by lift.
      const ring = (a, b, lift, seg, dy) => Array.from({ length: seg }, (_, i) => {
        const t = (2 * Math.PI * i) / seg, y = L.y + (dy || 0) + b * Math.sin(t);
        return surf(y, zAlong(y, a * Math.cos(t)), lift).p;
      });
      const [wa, wb] = L.win, out = ring(wa + L.bevel, wb + L.bevel, 0.05, L.seg), inn = ring(wa, wb, 0.05, L.seg);
      const bevel = out.map((p, i) => {
        const j = (i + 1) % out.length, pts = [p, out[j], inn[j], inn[i]];
        const m = pts.reduce((a, q) => add(a, mul(q, 0.25)), [0, 0, 0]);
        let r = sub(m, c.p);
        r = norm(sub(r, mul(c.n, dot(r, c.n))));
        return { pts, n: norm(sub(c.n, r)) };
      });
      return { n: c.n, bevel, window: inn, bezel: ring(L.bezel, L.bezel, 0.1, L.seg), glass: ring(L.glass, L.glass, 0.15, L.seg),
               glint: ring(0.7, 0.7, 0.2, 10, 0.9) };
    });
    // The light on the top edge of the shell, and the USB-C port in the band at the bottom.
    const ledN = norm([0, 1, -0.1]), led = disc([0, M.b - insetAt(M.led.z, 2) + 0.05, M.led.z], ledN, M.led.r, M.led.seg);
    const U = M.usb, yb = -(M.b * (1 + 0) - 0) - 0.05, xw = U.w / 2, zh = U.h / 2;
    const usb = { n: [0, -1, 0], pts: superellipse(xw, zh, 4, 0, 24).map(([x, z]) => [x, yb, U.z + z]) };
    // The mount on the back: the contact slot and its pins, and four holes.
    const B = M.back, zb = M.rings[0][0] + 0.05;
    const slot = at(superellipse(B.slot[0] / 2, B.slot[1] / 2, 4, 0, 32), zb);
    const pins = Array.from({ length: B.pins }, (_, i) => { const x = (i - (B.pins - 1) / 2) * 3.4; return at(superellipse(0.8, 0.8, 6, 0, 8).map(([px, py]) => [px + x, py]), zb + 0.05); });
    const holes = [[-1, 1], [1, 1], [-1, -1], [1, -1]].map(([sx, sy]) => disc([sx * B.holes[0][0], sy * B.holes[0][1], zb], [0, 0, 1], B.holes[1][0], 16));
    return { faces, seam, mark, lenses, led: { pts: led, n: ledN }, usb, slot, pins, holes };
  })();

  // ---------- drawing ----------
  const f2 = (v) => (+v).toFixed(2);
  const rgb = (c, k) => `rgb(${c.map((v) => Math.round(Math.max(0, Math.min(255, v * k)))).join(",")})`;
  // Lay the model out: q (rotation), the centre on the screen (cx, cy, in the 400 box), s (px per mm), look.
  // Returns the visible faces with their colours (polygons in screen px), and what else is seen.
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
    const out = { body: [], plate: [], caps: {}, plateShade: null };
    const vis = new Set();
    for (const f of GEO.faces) {
      const vs = f.pts.map(toView), n = mv(V, f.n);
      if (!seen(n, vs)) continue;
      vis.add(f);
      const sh = shade(n, vs);
      (f.part === "plate" ? out.plate : out.body).push({ pts: vs.map(proj), col: colour(L[f.part], sh), part: f.part });
      if (f.cap) out.caps[f.cap] = true;
      if (f.cap === "plate") out.plateShade = sh;
    }
    const flat = (pts) => pts.map((p) => proj(toView(p)));
    // The seam: the pieces of its ring next to a visible strip.
    const sp = GEO.seam.pts, seam = [];
    for (let i = 0; i < sp.length; i++) if (vis.has(GEO.seam.before[i]) || vis.has(GEO.seam.after[i])) seam.push([proj(toView(sp[i])), proj(toView(sp[(i + 1) % sp.length]))]);
    // A camera is drawn while its window faces the viewer by more than LENS_SEEN (cos), so that a window seen edge-on,
    // whose far half would be behind the curve, is not drawn.
    const lenses = GEO.lenses.map((c) => {
      const n = mv(V, c.n), vs = c.window.map(toView);
      if (dot(n, norm(sub(eye, centre(vs)))) <= LENS_SEEN) return null;
      const sh = shade(n, vs);
      return { bevel: c.bevel.map((b) => ({ pts: flat(b.pts), col: colour(L.bevel, shade(mv(V, b.n), b.pts.map(toView))) })),
               window: flat(c.window), bezel: flat(c.bezel), glass: flat(c.glass), glint: flat(c.glint), sh };
    }).filter(Boolean);
    const seenFlat = (n, pts) => (seen(mv(V, n), pts.map(toView)) ? flat(pts) : null);
    return { out, L, lenses, seam, mark: out.caps.plate ? flat(GEO.mark) : null, led: seenFlat(GEO.led.n, GEO.led.pts),
             usb: seenFlat(GEO.usb.n, GEO.usb.pts), back: out.caps.back ? { slot: flat(GEO.slot), pins: GEO.pins.map(flat), holes: GEO.holes.map(flat) } : null,
             colour };
  }
  const pts2 = (pts) => pts.map((p) => p.map(f2).join(",")).join(" ");
  const poly = (pts, fill) => `<polygon points="${pts2(pts)}" fill="${fill}" stroke="${fill}" stroke-width="0.7" stroke-linejoin="round"/>`;
  // The model as SVG. o: {q, cx, cy, s, look, off: its offset from the centre of the field in px (dx right, dy down)}.
  // Order: the body (convex, so its visible faces never overlap), the seam, the details of the back or the plate
  // (whichever faces the viewer; the plate stands on the front, so nothing of the body hides it), the cameras, the
  // light and the port.
  function svg(o) {
    const { out, L, lenses, seam, mark, led, usb, back, colour } = layout(o.q, o.cx, o.cy, o.s, o.look, o.off);
    const dark = `rgb(${L.dark.join(",")})`;
    let s = out.body.map((f) => poly(f.pts, f.col)).join("");
    if (seam.length) s += `<path d="${seam.map(([a, b]) => `M${f2(a[0])} ${f2(a[1])}L${f2(b[0])} ${f2(b[1])}`).join("")}" stroke="${dark}" stroke-width="${f2(0.6 * o.s)}" stroke-linecap="round" fill="none"/>`;
    if (back) {
      s += poly(back.slot, dark) + back.pins.map((p) => poly(p, `rgb(${L.rim.join(",")})`)).join("") + back.holes.map((h) => poly(h, dark)).join("");
    }
    s += out.plate.map((f) => poly(f.pts, f.col)).join("");
    if (mark && out.plateShade)
      s += `<polygon points="${pts2(mark)}" fill="none" stroke="${colour(L.plate.map((v) => v * L.mark), out.plateShade)}" stroke-width="${f2(MODEL.mark.w * o.s)}" stroke-linejoin="round"/>`;
    // The cameras: the bevel (each piece shaded by its own slope), the dark window, the bezel, the glass and a glint.
    for (const c of lenses)
      s += c.bevel.map((b) => poly(b.pts, b.col)).join("") + poly(c.window, colour(L.window, c.sh)) +
        poly(c.bezel, colour(L.bezel, c.sh)) + poly(c.glass, colour(L.glass, { k: 1, sp: c.sh.sp * 0.6 })) +
        `<polygon points="${pts2(c.glint)}" fill="#ECEFF4" opacity="${f2(0.3 + c.sh.sp)}"/>`;
    if (led) s += poly(led, L.led);
    if (usb) s += poly(usb, dark);
    return s;
  }

  window.OpenUTTracker3D = { MODEL, VIEW, LOOK, fromAim, axisOfAim, qSlerp, qAxis, qMul, svg, layout };
})();

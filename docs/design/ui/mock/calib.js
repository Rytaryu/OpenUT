// The calibration page on the SteamVR dashboard (calib.md): its words, the figure eight with the moving dot, the
// devices row (controllers and trackers, calib.md 1.6), the steps before the start (calib.md 1.7), and a scripted run
// (the timeline the storyboard and the GIF are drawn from). Loaded by dashboard.html and calib-check.js.
// Kept apart from text.js and icons.js so the calibration page does not touch the files of the other pages.
(() => {
  // Words (calib.md 1.1). Headline: the state. Line: what to do now. "|" marks where a line may break (m1.md 1.3).
  const words = {
    tab: "OpenUT",
    // Before the start. press: the tracker's button starts the run (start ByButton, the first choice, calib.md 2.4);
    // laser: only the button on the page does (LaserOnly: the tracker's button cannot be read, or start is not known
    // yet, calib.md 3.2).
    hold: {
      press: "コントローラーに|重ねて|持った|トラッカーの|ボタンを|押してください",
      laser: "トラッカー1台と|コントローラーを、|片手で|重ねて|持ってください",
    },
    // The three steps under the line (calib.md 1.7), in the order the user does them.
    steps: { hold: "片手で重ねて持つ", press: "トラッカーのボタンを押す", laser: "下のボタンを押す", eight: "八の字を描く" },
    // The names in the devices row (calib.md 1.6): the controller's hand; a tracker's VIVE Hub number and the tail of
    // its serial (m1.md 3.3).
    hand: { L: "左", R: "右" },
    start: "キャリブレーションを始める",
    again: "やり直す",
    stop: "やめる",
    left: (s) => `残り${s}秒`,
    pct: (p) => `${p}%`,
    needed: "キャリブレーションが|必要です",
    recal: "キャリブレーションの|やり直しが|必要です",
    calibrated: { headline: "キャリブレーション済みです", action: "位置が|ずれたら、|やり直してください" },
    collecting: {
      headline: "キャリブレーション中です",
      // While the motion counts, and while it has not counted for less than 1.5 s or for no known reason (calib.md 2.2).
      move: "ゆっくり|八の字を|描きながら、|手首を|回してください",
      // After 1.5 s without counting, when the reason is known (the hint of calib.md 3.1).
      SameAxis: "別の|向きにも、|手首を|回してください",
      Apart: "トラッカーと|コントローラーを|重ねたまま|動かしてください",
    },
    // The fit has succeeded and the result is being saved: nothing to move, no button.
    saving: "そのまま|待ってください",
    // After the save (calib.md 1.8). Every connected tracker is tracking: ready. Otherwise the calibration is done,
    // and the line says what to do: hold up the waiting ones (the words of R3, m1.md 3.4), look at the main window for
    // the faulty ones, or, when the devices are not known, check the trackers (the line of ready).
    completed: {
      ready: "準備が|できました",
      readyAction: "ダッシュボードを|閉じて、|トラッカーの|位置を|確かめてください",
      headline: "キャリブレーションが|完了しました",
      waitAction: (names) => `${names}を、|カメラを|外向きにして、|胸の前に|持ってください`,
      faultAction: (names) => `${names}の|案内を|メインウィンドウで|確かめてください`,
      // When the names would break the line (two-digit numbers, trackers without a number).
      waitAll: "待機中の|トラッカー",
      faultAll: "異常の|トラッカー",
    },
    failed: "キャリブレーション|できませんでした",
    reason: {
      MoreRotation: "手首を|もっと|いろいろな|向きに|回してください",
      TimedOut: "手首を|もっと|いろいろな|向きに|回してください",
      Uncorrelated: "トラッカーと|コントローラーを|重ねたまま|動かしてください",
      ScaleOutOfRange: "トラッカーと|コントローラーを|重ねたまま|動かしてください",
      GripSlipped: "トラッカーと|コントローラーが|ずれないように|持ってください",
      AxisMismatch: "もう一度|やり直してください",
      SpaceChanged: "プレイエリアを|変えずに、|もう一度|やり直してください",
      SpaceUnavailable: "SteamVRを|起動し直してください",
    },
    saveFailed: "結果を|保存できませんでした",
    // One line, so the words end above the devices row (calib.md 1.2).
    saveAction: (prev) => (prev ? "前の|キャリブレーションを|使っています。|" : "") + "OpenUTを|起動し直してください",
  };

  // The trackers to name after the save (calib.md 1.8), in the order of the row. With their numbers: "トラッカー3",
  // "トラッカー3と5", "トラッカー2、3と5" (the row beside the line shows each tail). If one has no number, every tracker
  // is called by its label of m1.md 3.3 ("トラッカー（…0003）").
  function waitNames(ts) {
    if (!ts.length) return "";
    const numbered = ts.every((t) => t.hub);
    const parts = numbered ? ts.map((t, i) => (i ? `${t.hub}` : `トラッカー${t.hub}`)) : ts.map((t) => `トラッカー（…${t.tail}）`);
    if (parts.length === 1) return parts[0];
    return parts.slice(0, -1).join("、") + "と" + parts[parts.length - 1];
  }

  // After the save (calib.md 1.8): what the page says, from the devices row alone (no value is added for it).
  // devices: the row of calib.md 3.1, or undefined while it is not known. Ready only when the row is known, at least one
  // tracker is connected (its mark is not the empty ring) and every connected tracker is tracking. Otherwise:
  // "wait" (some connected trackers are waiting: name them), "fault" (none is waiting but some are faulty: name them),
  // "unknown" (no row, or no connected tracker: the line of ready, under the headline of the done calibration).
  function afterSave(devices) {
    const ts = Array.isArray(devices) ? devices.filter((d) => d && d.kind === "T" && d.state && d.state !== "none") : [];
    const of = (s) => ts.filter((d) => d.state === s);
    if (!ts.length) return { kind: "unknown", names: [] };
    if (of("wait").length) return { kind: "wait", names: of("wait") };
    if (of("fault").length) return { kind: "fault", names: of("fault") };
    if (ts.every((d) => d.state === "ok")) return { kind: "ready", names: [] };
    return { kind: "unknown", names: [] };
  }

  // The size of a tracker chip's tail (calib.md 1.6): 24, or the largest size down to 16 at which the mark (20), the
  // number (28 Bold) and the tail fit in the chip's 144 (160 less 8 on each side), with 6 between them.
  // measure(font, text) gives the advance width in px.
  const CHIP_IN = 160 - 16;
  function tailSize(t, measure) {
    const w = (f, s) => Math.ceil(measure(f, s));
    const head = 20 + 6 + (t.hub ? w("700 28px", String(t.hub)) + 6 : 0);
    for (let px = 24; px > 16; px--) if (head + w(`400 ${px}px`, "…" + t.tail) <= CHIP_IN) return px;
    return 16;
  }

  // Figure eight (calib.md 1.3). The lemniscate x = a cos t / (1 + sin^2 t), y = a sin t cos t / (1 + sin^2 t),
  // a = w / 2 - 2.5 x line (room for the dot), centred in a w x h box. Positions along it are fractions of its length
  // (not of t), measured from the crossing, heading up and to the left (t = pi / 2 upwards), so the dot moves at an
  // even speed. 480 straight pieces; the app may use any count that looks smooth at 400 px.
  const N = 480;
  function curve(w, h, line) {
    const a = w / 2 - line * 2.5, cx = w / 2, cy = h / 2, pts = [], len = [0];
    for (let i = 0; i <= N; i++) {
      const t = Math.PI / 2 + (2 * Math.PI * i) / N, d = 1 + Math.sin(t) ** 2;
      pts.push([cx + (a * Math.cos(t)) / d, cy + (a * Math.sin(t) * Math.cos(t)) / d]);
      if (i) len.push(len[i - 1] + Math.hypot(pts[i][0] - pts[i - 1][0], pts[i][1] - pts[i - 1][1]));
    }
    const total = len[N];
    // The point at fraction f (0..1) of the length.
    const at = (f) => {
      const L = (((f % 1) + 1) % 1) * total;
      let i = 1;
      while (i < N && len[i] < L) i++;
      const k = (L - len[i - 1]) / (len[i] - len[i - 1] || 1);
      return [pts[i - 1][0] + (pts[i][0] - pts[i - 1][0]) * k, pts[i - 1][1] + (pts[i][1] - pts[i - 1][1]) * k];
    };
    // Points from fraction f0 to f1 (f1 may pass 1: the stretch wraps through the crossing).
    const span = (f0, f1) => {
      const out = [], n = Math.max(2, Math.ceil(((f1 - f0) * N) / 1));
      for (let i = 0; i <= n; i++) out.push(at(f0 + ((f1 - f0) * i) / n));
      return out;
    };
    return { pts, at, span, total };
  }
  const d = (pts) => "M" + pts.map(([x, y]) => `${x.toFixed(1)} ${y.toFixed(1)}`).join("L");

  // o: { track, mark, f (where the dot is), trail (length of the coloured stretch behind the dot, as a fraction),
  //      hollow (the dot as a ring: the motion is not counting), ring (the ring's colour), hole (the ring's inside) }.
  function eight(w, h, line, o) {
    const c = curve(w, h, line), [x, y] = c.at(o.f), r = line * 2.5;
    const trail = o.trail ? `<path d="${d(c.span(o.f - o.trail, o.f))}" fill="none" stroke="${o.mark}" stroke-width="${line}" stroke-linecap="round" stroke-linejoin="round"/>` : "";
    const dot = o.hollow
      ? `<circle cx="${x.toFixed(1)}" cy="${y.toFixed(1)}" r="${(r - line * 0.4).toFixed(1)}" fill="${o.hole}" stroke="${o.ring}" stroke-width="${(line * 0.8).toFixed(1)}"/>`
      : `<circle cx="${x.toFixed(1)}" cy="${y.toFixed(1)}" r="${r}" fill="${o.mark}"/>`;
    return `<svg width="${w}" height="${h}" viewBox="0 0 ${w} ${h}" aria-hidden="true">` +
      `<path d="${d(c.pts)}" fill="none" stroke="${o.track}" stroke-width="${line}" stroke-linejoin="round"/>${trail}${dot}</svg>`;
  }

  // Pictograms of the devices row and the steps (calib.md 1.6, 1.7), on the 60 x 48 grid of the tracker pictogram
  // (icons.js), shown at k times. Circles, rounded rectangles, lines and arcs only, like icons.js: no image files, not a
  // picture of any product, no logo.
  // Controller: a round head with a small ring (the thumb pad) on a handle. look as the tracker's: "on" (light body),
  // "grey" (dimmed: not in the pair), "off" (not connected: a body close to the panel, the idle outline).
  const body = (look) => (look === "on" ? "var(--ink)" : look === "grey" ? "var(--muted)" : "var(--dark-body)");
  function wandShape(look, x, y) {
    const on = look !== "off", b = body(look), det = on ? "var(--panel)" : "var(--idle)";
    const edge = on ? "" : ` stroke="var(--idle)" stroke-width="1.5"`;
    return `<g transform="translate(${x} ${y})">` +
      `<rect x="23" y="22" width="14" height="24" rx="7" fill="${b}"${edge}/>` +
      `<circle cx="30" cy="16" r="14" fill="${b}"${edge}/>` +
      `<circle cx="30" cy="16" r="6" fill="none" stroke="${det}" stroke-width="2"/></g>`;
  }
  function wand(look, k) {
    const s = k || 1;
    return `<svg class="pict" width="${60 * s}" height="${48 * s}" viewBox="0 0 60 48" aria-hidden="true">${wandShape(look, 0, 0)}</svg>`;
  }
  // The tracker on the same grid (the same shapes as icons.js tracker()), placed at x, y.
  function trackerShape(look, x, y) {
    const on = look !== "off", b = body(look), det = on ? "var(--panel)" : "var(--idle)";
    return `<g transform="translate(${x} ${y})">` +
      `<rect x="6" y="4" width="48" height="40" rx="15" fill="${b}"` + (on ? "" : ` stroke="var(--idle)" stroke-width="1.5"`) + `/>` +
      `<rect x="15" y="12.5" width="30" height="23" rx="8" fill="none" stroke="${det}" stroke-width="2"/>` +
      `<circle cx="10.5" cy="24" r="1.8" fill="${det}"/><circle cx="49.5" cy="24" r="1.8" fill="${det}"/></g>`;
  }
  // Step 1, hold both in one hand: the tracker held over the controller's handle, its head showing above, the two cut
  // apart by a panel-coloured edge (as the state mark is cut from the tracker in m1.md 2.5). Grid 80 x 60.
  function holdPict(k) {
    const s = k || 1;
    return `<svg class="pict" width="${80 * s}" height="${60 * s}" viewBox="0 0 80 60" aria-hidden="true">` +
      wandShape("on", 4, 0) +
      `<g transform="translate(20 16)"><rect x="6" y="4" width="48" height="40" rx="15" fill="var(--ink)" stroke="var(--panel)" stroke-width="5"/></g>` +
      trackerShape("on", 20, 16) + `</svg>`;
  }
  // Step 2, press the tracker's button: the tracker with two arcs at its top right, the sign of a press. Where the
  // button sits on the tracker is not drawn (the step's words say which button). Grid 80 x 60.
  function pressPict(k) {
    const s = k || 1;
    const arc = (r) => {
      const a0 = (-100 * Math.PI) / 180, a1 = (-10 * Math.PI) / 180, cx = 60, cy = 14;
      return `<path d="M${(cx + r * Math.cos(a0)).toFixed(1)} ${(cy + r * Math.sin(a0)).toFixed(1)} A${r} ${r} 0 0 1 ${(cx + r * Math.cos(a1)).toFixed(1)} ${(cy + r * Math.sin(a1)).toFixed(1)}" fill="none" stroke="var(--wait)" stroke-width="3" stroke-linecap="round"/>`;
    };
    return `<svg class="pict" width="${80 * s}" height="${60 * s}" viewBox="0 0 80 60" aria-hidden="true">` +
      trackerShape("on", 4, 12) + `<circle cx="60" cy="14" r="4" fill="var(--wait)"/>` + arc(10) + arc(17) + `</svg>`;
  }
  // Step 2 when only the page's button starts the run: a button hit by the laser. Grid 80 x 60.
  function laserPict(k) {
    const s = k || 1;
    return `<svg class="pict" width="${80 * s}" height="${60 * s}" viewBox="0 0 80 60" aria-hidden="true">` +
      `<rect x="14" y="30" width="56" height="22" rx="6" fill="none" stroke="var(--ink)" stroke-width="3"/>` +
      `<line x1="6" y1="6" x2="46" y2="40" stroke="var(--wait)" stroke-width="3" stroke-linecap="round"/>` +
      `<circle cx="46" cy="40" r="5" fill="var(--wait)"/></svg>`;
  }

  // Motion arcs (calib.md 1.6): beside a device that moves, like the sign of a vibrating phone. level 1: one arc on
  // each side, at 40 from the pictogram's centre; level 2: a second arc at 50. Each spans 70 degrees.
  function shake(cx, cy, level, color) {
    if (!level) return "";
    let out = "";
    for (const r of level >= 2 ? [40, 50] : [40]) {
      for (const mid of [0, 180]) {
        const a0 = ((mid - 35) * Math.PI) / 180, a1 = ((mid + 35) * Math.PI) / 180;
        out += `<path d="M${(cx + r * Math.cos(a0)).toFixed(1)} ${(cy + r * Math.sin(a0)).toFixed(1)} A${r} ${r} 0 0 1 ${(cx + r * Math.cos(a1)).toFixed(1)} ${(cy + r * Math.sin(a1)).toFixed(1)}" fill="none" stroke="${color}" stroke-width="4" stroke-linecap="round"/>`;
      }
    }
    return out;
  }

  // The dot goes round once for every 2.5 s that the motion counts (calib.md 1.3): about 4 times in the ~10 s VIVE Hub
  // takes to reach 100% (#123). Its place comes from the counted time (countedMs), not from the progress, so it keeps
  // moving while the progress waits at 99% or while a rounded % does not change.
  const LOOP_MS = 2500;
  const dotAt = (countedMs) => countedMs / LOOP_MS;

  // The devices of the scripted run: both controllers and three trackers. Tracker 3 lies on the desk with its camera
  // down, so it is connected but not tracking (wait) until the user holds it up after the save. Serials are made up.
  const DEVICES = [
    { kind: "L" }, { kind: "R" },
    { kind: "T", hub: 1, tail: "0001" }, { kind: "T", hub: 2, tail: "0002" }, { kind: "T", hub: 3, tail: "0003" },
  ];

  // A scripted run (calib.md 4): what the hand does, second by second, and the view the flow would hand to the
  // dashboard. Progress grows 10% a second while the motion counts (VIVE Hub reaches 100% in about 10 s; #123) and
  // waits at 99% until the fit succeeds and the flow hands over Saving.
  // Each phase: [until (s), what the hand does, kind, which devices move (level 1 or 2)].
  // kind: idle (before the start), wave (only the right controller is waved), hold (holding both, before the press),
  // ready (pressed, not moving yet), count, same (only one axis), save, done, raise (tracker 3 held up), all.
  const run = [
    [1.5, "開く", "idle", {}],
    [3.0, "右を振る", "wave", { R: 2 }],
    [4.0, "重ねて持つ", "hold", { R: 1, 2: 1 }],
    [5.0, "ボタンを押す", "ready", {}],
    [9.0, "八の字を描く", "count", { R: 2, 2: 2 }],
    [11.5, "同じ向きだけ", "same", { R: 2, 2: 2 }],
    [18.0, "別の向きも回す", "count", { R: 2, 2: 2 }],
    [18.8, "保存", "save", {}],
    [21.0, "完了", "done", {}],
    [22.5, "3を胸の前に", "raise", { 3: 1 }],
    [25.0, "準備完了", "all", {}],
  ];
  const START = 4.0, RATE = 10, CAP = 99, HINT_AFTER = 1.5, COUNT_HOLD = 0.5, EPS = 1e-6;
  // The devices row at time t: tracker 3 starts tracking at the end of "raise".
  function devicesAt(t, moving) {
    return DEVICES.map((dv) => {
      const key = dv.kind === "T" ? dv.hub : dv.kind;
      const state = dv.kind === "T" && dv.hub === 3 && t < 22.5 ? "wait" : "ok";
      return { ...dv, state, move: moving[key] || 0 };
    });
  }
  // The view at time t (s): { status, progress, left, counting, countedMs, hint, pair, devices, start }, as the flow
  // would hand it over (calib.md 3.1). last is when the flow last counted the motion. counting is true for less than
  // 0.5 s after it (false from 0.5 s on, and false until the motion first counts); the hint comes from 1.5 s after it
  // (after the start until the motion first counts). Neither is read from the progress. countedMs adds up the time
  // counting was true. The pair is the one whose samples counted: known from the first count until the save ends.
  function viewAt(t) {
    let p = 0, from = 0, kind = null, moving = {}, last = null, counted = 0;
    for (const [until, , k, mv] of run) {
      const to = Math.min(until, t);
      if (k === "count" && to > from) {
        p += (to - from) * RATE;
        last = to;
        counted += to - from + (t > until ? Math.min(COUNT_HOLD, t - until) : 0);
      }
      if (t < until) { kind = k; moving = mv; break; }
      from = until;
    }
    const devices = devicesAt(t, moving), start = "ByButton";
    if (["idle", "wave", "hold"].includes(kind)) return { status: "Needed", devices, start };
    const pair = last !== null || t >= 5.0 ? { c: "R", t: 2 } : null;
    if (kind === "save") return { status: "Saving", devices, pair };
    if (kind === "done" || kind === "raise" || kind === "all" || kind === null) return { status: "Completed", devices };
    const since = t - (last ?? START);
    const counting = last !== null && since < COUNT_HOLD - EPS;
    const hint = !counting && since >= HINT_AFTER - EPS && kind === "same" ? "SameAxis" : null;
    return {
      status: "Collecting", progress: Math.min(CAP, Math.floor(p + EPS)), devices, pair: last !== null ? pair : null,
      left: Math.max(0, Math.ceil(20 - (t - START) - EPS)), counting, countedMs: Math.round(counted * 1000), hint,
    };
  }

  window.OpenUTCalib = {
    words, waitNames, afterSave, tailSize, CHIP_IN, eight, curve, dotAt, LOOP_MS, run, viewAt, START, DEVICES,
    wand, wandShape, trackerShape, holdPict, pressPict, laserPict, shake,
  };
})();

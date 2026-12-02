// The calibration page on the SteamVR dashboard (calib.md): its words, the figure eight with the moving dot, the
// devices row (controllers and trackers, pictograms and marks only, calib.md 1.6), the steps before the start
// (calib.md 1.7), and a scripted run (the timeline the storyboard and the GIF are drawn from). Loaded by
// dashboard.html and calib-check.js.
// Kept apart from text.js and icons.js so the calibration page does not touch the files of the other pages.
(() => {
  // Words (calib.md 1.1). Headline: the state. Line: what to do now. "|" marks where a line may break (m1.md 1.3).
  const words = {
    tab: "OpenUT",
    // Before the start. press: the tracker's button starts the run (start ByButton, the first choice, calib.md 2.4);
    // laser: only the button on the page does (LaserOnly: the tracker's button cannot be read, or start is not known
    // yet, calib.md 3.2). Both lines say what to press: the tracker's button, or the page's button by its own name in
    // 「」 (the words of the start button below), so the two starts are not taken for each other (calib.md 1.1, #316).
    // The laser line opens with the words of the first step, so it reads as the first two steps in one sentence.
    hold: {
      press: "コントローラーに|重ねて|持った|トラッカーの|ボタンを|押してください",
      laser: "片手で|重ねて|持ち、|「キャリブレーションを始める」を|押してください",
    },
    // The three steps under the line (calib.md 1.7), in the order the user does them. The second step names whose
    // button it is: the tracker's, or the page's (laser; until #316 it was "下のボタン", which read as a button on the
    // underside of the tracker).
    steps: { hold: "片手で重ねて持つ", press: "トラッカーのボタンを押す", laser: "画面のボタンを押す", eight: "八の字を描く" },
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
      // Only the figure eight: no line asks to turn the wrist or change the direction (D-69 5, D-71).
      move: "ゆっくり|八の字を|描いてください",
      // After 1.5 s without counting, when the reason is known (the hint of calib.md 3.1, walkthrough.md 4.3.5 4). Only
      // what the user can put right at once (D-71): the two are not moving together, the eight is too small. Small also
      // comes 1.5 s into the fit stage (99%) when the first fit did not hold: nothing counts there any more.
      Apart:"トラッカーと|コントローラーを|重ねたまま|動かしてください",
      Small: "もっと|大きく|八の字を|描いてください",
    },
    // The fit has succeeded and the result is being saved: nothing to move, no button.
    saving: "そのまま|待ってください",
    // After the save (calib.md 1.8). Every connected tracker is tracking: ready. Otherwise the calibration is done,
    // and the line says what to do: hold up the waiting ones (the words of R3, m1.md 3.1), look at the main window for
    // the faulty ones, or, when the devices are not known, check the trackers (the line of ready). The page shows no
    // numbers (D-69 4), so the line points at the framed chips of the devices row, not at a name.
    completed: {
      ready: "準備が|できました",
      readyAction: "ダッシュボードを|閉じて、|トラッカーの|位置を|確かめてください",
      headline: "キャリブレーションが|完了しました",
      waitAction: "枠で|囲んだ|トラッカーを、|カメラを|外向きにして、|胸の前に|持ってください",
      faultAction: "枠で|囲んだ|トラッカーの|案内を、|メインウィンドウで|確かめてください",
    },
    failed: "キャリブレーション|できませんでした",
    // Why the run failed, as what to do next (calib.md 1.1, D-71). The names are the seven the flow hands over
    // (walkthrough.md 4.3.5 7: NoMotion, Small, Uncorrelated, GripSlipped, AxisMismatch, AxisConflict, ScaleOutOfRange)
    // and the three of the space and the save. No single "timed out": a run that reaches the deadline fails with what
    // it lacked. A scale that cannot be told from the samples is fixed at 1 and is no failure (D-82): nothing on the
    // page changes.
    reason: {
      NoMotion: "ゆっくり|八の字を|描いてください",
      Small: "もっと|大きく|八の字を|描いてください",
      Uncorrelated: "トラッカーと|コントローラーを|重ねたまま|動かしてください",
      ScaleOutOfRange: "トラッカーと|コントローラーを|重ねたまま|動かしてください",
      GripSlipped: "トラッカーと|コントローラーが|ずれないように|持ってください",
      AxisMismatch: "もう一度|やり直してください",
      // The fit disagreed with the known axis group (walkthrough.md 4.3.4, #251): drawing on is unlikely to help, so
      // the line asks for one more try and, if it fails again, for a report of the problem (a likely fault of OpenUT).
      // The verb follows the settings row "問題を報告する" (screens.md 2.5), the one way in to the report, so the line
      // names no log and no place to send it (#278, #281). It does not ask to change the grip or the eight, and frames
      // no step (calib.md 1.1).
      AxisConflict: "もう一度|やり直して、|また|失敗したら、|問題を|報告してください",
      SpaceChanged: "プレイエリアを|変えずに、|もう一度|やり直してください",
      SpaceUnavailable: "SteamVRを|起動し直してください",
    },
    // A reason not in the table above (calib.md 1.1, D-76): the TimedOut and MoreRotation the flow still hands over
    // until it follows walkthrough.md 4.3.5, the fit's Unsolved (the flow is to hand it over as AxisMismatch), any
    // made-up value, or none. Nothing says what was missing, so the line only says how to retry; no step is framed, and
    // the line asks for no turn (D-71).
    otherReason: "もう一度、|ゆっくり|八の字を|描いてください",
    // The save did not succeed (calib.md 1.1, walkthrough.md 4.3.8 2). The flow keeps the result it found, and the
    // button saves that same result again (no new eight). The line: the previous calibration (when there is one) is
    // still the one in use, and what to check before saving again. Restarting OpenUT would lose the result, so the
    // line no longer asks for it. One line, so the words end above the devices row (calib.md 1.2).
    saveFailed: "結果を|保存できませんでした",
    saveAction: (prev) => (prev ? "前の|結果を|使っています。|" : "") + "空き容量を|確かめて、|もう一度|保存してください",
    saveAgain: "もう一度保存する",
  };

  // The step of the three (calib.md 1.7: 0 hold, 1 press, 2 the eight) that a failure's line is about: its column
  // gets the frame on the failed page (calib.md 1.9). Reasons not listed frame no step.
  const failStep = { NoMotion: 2, Small: 2, Uncorrelated: 0, ScaleOutOfRange: 0, GripSlipped: 0 };

  // Lookups that never fail on a value the page does not know (calib.md 1.1, 3.1, D-76). Only the table's own keys
  // count: a name such as "constructor" or "toString", a non-string or no value takes the fallback, not a property of
  // the object. reasonLine: the line of a failure (otherReason when the reason is not in the table). reasonStep: the
  // step it frames, or undefined (none). hintLine: the line while collecting (the everyday line when the hint is
  // empty or not one of Apart and Small).
  const own = (o, k) => typeof k === "string" && Object.prototype.hasOwnProperty.call(o, k);
  const HINTS = ["Apart", "Small"];
  const reasonLine = (r) => (own(words.reason, r) ? words.reason[r] : words.otherReason);
  const reasonStep = (r) => (own(failStep, r) ? failStep[r] : undefined);
  const hintLine = (h) => (HINTS.includes(h) ? words.collecting[h] : words.collecting.move);

  // After the save (calib.md 1.8): what the page says, from the devices row alone (no value is added for it).
  // devices: the row of calib.md 3.1, or undefined while it is not known. Ready only when the row is known, at least one
  // tracker is connected (its mark is not the empty ring) and every connected tracker is tracking. Otherwise:
  // "wait" (some connected trackers are waiting: frame them), "fault" (none is waiting but some are faulty: frame
  // them), "unknown" (no row, or no connected tracker: the line of ready, under the headline of the done calibration).
  // framed: the trackers whose chips get the frame (the ones the line is about).
  function afterSave(devices) {
    const ts = Array.isArray(devices) ? devices.filter((d) => d && d.kind === "T" && d.state && d.state !== "none") : [];
    const of = (s) => ts.filter((d) => d.state === s);
    if (!ts.length) return { kind: "unknown", framed: [] };
    if (of("wait").length) return { kind: "wait", framed: of("wait") };
    if (of("fault").length) return { kind: "fault", framed: of("fault") };
    if (ts.every((d) => d.state === "ok")) return { kind: "ready", framed: [] };
    return { kind: "unknown", framed: [] };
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
  // (icons.js), shown at k times. Circles, rounded rectangles and lines only, like icons.js: no image files, not a
  // picture of any product, no logo. look: "on" (light body), "grey" (dimmed: not in the frame), "off" (not connected: a
  // body close to the panel, the idle outline).
  const body = (look) => (look === "on" ? "var(--ink)" : look === "grey" ? "var(--muted)" : "var(--dark-body)");
  // Controller (calib.md 1.6, D-69 2): a round head with the thumb stick (a small dot) on a handle, and a guard loop on
  // the outer side, from the top of the head down to the foot of the handle. side "R" is drawn here; "L" is its mirror
  // image, so the two hands differ by shape alone, and the pair reads like two hands held up, the loops facing out.
  // No ring around the head: rings round a dot read as a signal sign. Parts: head centre (27, 15), radius 11;
  // handle 12 x 27 from (21, 20), round ends; thumb stick centre (25.5, 13.5), radius 3.6, in the detail colour;
  // loop: the curve (33, 6) to (34, 45) with control points (50, 6) and (50, 40), 4.5 thick, round ends.
  // Not connected: every part also gets a 1.5 idle outline, drawn under the bodies so it goes round the joined shape.
  function controllerShape(side, look, x, y) {
    const on = look !== "off", b = body(look), det = on ? "var(--panel)" : "var(--idle)";
    const flip = side === "L" ? ` transform="translate(60 0) scale(-1 1)"` : "";
    const parts = (fill, grow) =>
      `<path d="M33 6C50 6 50 40 34 45" fill="none" stroke="${fill}" stroke-width="${4.5 + grow}" stroke-linecap="round"/>` +
      `<rect x="${21 - grow / 2}" y="${20 - grow / 2}" width="${12 + grow}" height="${27 + grow}" rx="${6 + grow / 2}" fill="${fill}"/>` +
      `<circle cx="27" cy="15" r="${11 + grow / 2}" fill="${fill}"/>`;
    return `<g transform="translate(${x} ${y})"><g${flip}>` +
      (on ? "" : parts("var(--idle)", 3)) + parts(b, 0) +
      `<circle cx="25.5" cy="13.5" r="3.6" fill="${det}"/></g></g>`;
  }
  // The tracker on the same grid (the same shapes as icons.js tracker()), placed at x, y.
  function trackerShape(look, x, y) {
    const on = look !== "off", b = body(look), det = on ? "var(--panel)" : "var(--idle)";
    return `<g transform="translate(${x} ${y})">` +
      `<rect x="6" y="4" width="48" height="40" rx="15" fill="${b}"` + (on ? "" : ` stroke="var(--idle)" stroke-width="1.5"`) + `/>` +
      `<rect x="15" y="12.5" width="30" height="23" rx="8" fill="none" stroke="${det}" stroke-width="2"/>` +
      `<circle cx="10.5" cy="24" r="1.8" fill="${det}"/><circle cx="49.5" cy="24" r="1.8" fill="${det}"/></g>`;
  }
  // Step 1, hold both in one hand: the tracker held over the controller's handle, its head and loop showing above,
  // the two cut apart by a panel-coloured edge. Grid 80 x 60.
  function holdPict(k) {
    const s = k || 1;
    return `<svg class="pict" width="${80 * s}" height="${60 * s}" viewBox="0 0 80 60" aria-hidden="true">` +
      controllerShape("L", "on", 2, 0) +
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
    return `<svg class="pict press" width="${80 * s}" height="${60 * s}" viewBox="0 0 80 60" aria-hidden="true">` +
      trackerShape("on", 4, 12) + `<circle cx="60" cy="14" r="4" fill="var(--wait)"/>` + arc(10) + arc(17) + `</svg>`;
  }
  // Step 2 when only the page's button starts the run (calib.md 1.7, #316): this page in small, the laser on its
  // button. A landscape screen (bg, a 2.5 idle outline, corners 5) with the headline (ink_2) and the line (idle) as two
  // bars at its top and the start button at its bottom left, filled ink like the real one on this page (LaserOnly
  // fills it, calib.md 1.1), where the real one sits. The laser (wait) comes in from the top right, from outside the
  // screen, passes clear of the two bars, and ends in a dot near the middle of the button (at its end the dot and the
  // button read as a toggle switch), cut from the button by a 2 wide bg edge (blue on ink is 2.3:1; the edge also
  // covers the bit of the laser that crosses the button). No tracker in the picture: nothing of the tracker is
  // pressed. The screen is wider than tall and its corners are small, so it does not read as the tracker (48 x 40,
  // corners 15). Grid 80 x 60.
  function laserPict(k) {
    const s = k || 1;
    return `<svg class="pict screen" width="${80 * s}" height="${60 * s}" viewBox="0 0 80 60" aria-hidden="true">` +
      `<rect x="2" y="7" width="62" height="46" rx="5" fill="var(--bg)" stroke="var(--idle)" stroke-width="2.5"/>` +
      `<rect x="8.5" y="14" width="26" height="4.5" rx="2.25" fill="var(--ink-2)"/>` +
      `<rect x="8.5" y="22" width="34" height="3" rx="1.5" fill="var(--idle)"/>` +
      `<rect x="8.5" y="35" width="34" height="11" rx="3.5" fill="var(--ink)"/>` +
      `<line x1="72" y1="2" x2="25.5" y2="39" stroke="var(--wait)" stroke-width="3" stroke-linecap="round"/>` +
      `<circle cx="25.5" cy="39" r="6.5" fill="var(--bg)"/><circle cx="25.5" cy="39" r="4.5" fill="var(--wait)"/></svg>`;
  }

  // Motion (calib.md 1.6, 2.3, D-69 3): a device that moves rocks its own pictogram, and nothing is drawn outside it.
  // The pose follows the dashboard's own beat, not the hand and not the time of a redraw. While some device moves, a
  // clock ticks every BEATS[0] ms (BEATS[1] if 10 redraws a second are too heavy, calib.md 7.3); each tick counts the
  // beat k up by one and redraws the row. k alone picks the pose: every 100 ms +12, 0, -12, 0, every 200 ms +12 and
  // -12 by turns (2.5 rockings a second either way), so the swing shows whenever the first tick falls. The clock starts
  // at k = 0 (+12) when a device starts moving while none did, and stops when none moves. Every moving device takes
  // the pose of the same k, so the two of a pair rock together; a redraw between two ticks keeps the pose of k. A
  // still picture (no k) shows the +12 pose. Turned about the centre of the pictogram's grid (30, 24); at 12 degrees
  // the tracker's body still ends above the state mark.
  const ROCK = 12, BEATS = [100, 200];
  const POSES = { 100: [ROCK, 0, -ROCK, 0], 200: [ROCK, -ROCK] };
  const rockAngle = (k, beat) => {
    const p = POSES[beat] || POSES[BEATS[0]];
    return k == null ? ROCK : p[((Math.floor(k) % p.length) + p.length) % p.length];
  };
  // The beat at time t (s) of a clock that started at from (s) and ticks every beat ms: 0 from its start, one more at
  // each tick.
  const beatAt = (t, from, beat) => Math.floor(((t - from) * 1000) / (beat || BEATS[0]) + 1e-6);

  // The dot goes round once for every 2.5 s that the motion counts (calib.md 1.3): about 4 times in the ~10 s VIVE Hub
  // takes to reach 100% (#123). Its place comes from the counted time (countedMs), not from the progress, so it keeps
  // moving while the progress waits at 98% or while a rounded % does not change. It stops when the flow stops counting
  // (countedMs adds only the counted samples, walkthrough.md 4.3.5 3) and turns into a ring 0.5 s later.
  const LOOP_MS = 2500;
  const dotAt = (countedMs) => countedMs / LOOP_MS;

  // The devices of the scripted run: both controllers and three trackers (calib.md 1.6, 3.1). id is the card's
  // identifier, which the page never shows (D-69 1): for a tracker, its device number (walkthrough.md 1.5; the
  // trackers are in the order of these numbers in K3), for a controller, its SteamVR device index (walkthrough.md
  // 4.3.8 5). The two are counted apart, so the pair is matched kind by kind (inPair of dashboard.html).
  // The third tracker lies on the desk with its camera down, so it is connected but not tracking (wait) until the
  // user holds it up after the save.
  const HAND_ID = { L: 3, R: 4 };
  const DEVICES = [{ kind: "L", id: HAND_ID.L }, { kind: "R", id: HAND_ID.R }, { kind: "T", id: 1 }, { kind: "T", id: 2 }, { kind: "T", id: 3 }];

  // A scripted run (calib.md 4): what the hand does, second by second, and the view the flow would hand to the
  // dashboard, by the rules of walkthrough.md 4.3.5. The eight is large enough all along, so the time of the eight
  // is what is short (T): the progress is the counted time over 8 s, held at 98 until it is enough. When it is, the flow
  // enters the fit stage and tries the fit in the same tick; here the first fit holds, so the next view is Saving and
  // 99% is never drawn (it shows only when the first fit does not hold; the "full" scene of dashboard.html).
  // Each phase: [until (s), what the hand does, kind, which devices move (L, R, or the tracker's id)].
  // kind: idle (before the start), wave (only the right controller is waved), hold (holding both, before the press),
  // lift (pressed, then the hands are raised: it moves both, but it is not the eight, so it does not count, D-71),
  // begin (the first half second of the eight: not yet an eight sample, walkthrough.md 4.3.5 1), count, small (an
  // eight too small to count), save, done, raise (tracker 3 held up), all.
  const run = [
    [1.5, "開く", "idle", {}],
    [3.0, "右を振る", "wave", { R: 1 }],
    [4.0, "重ねて持つ", "hold", { R: 1, 2: 1 }],
    [5.0, "押して持ち上げる", "lift", { R: 1, 2: 1 }],
    [5.5, "描きはじめ", "begin", { R: 1, 2: 1 }],
    [9.0, "八の字を描く", "count", { R: 1, 2: 1 }],
    [13.5, "小さく描く", "small", { R: 1, 2: 1 }],
    [18.0, "大きく描く", "count", { R: 1, 2: 1 }],
    [18.8, "保存", "save", {}],
    [21.0, "完了", "done", {}],
    [22.5, "3つめを胸の前に", "raise", { 3: 1 }],
    [25.0, "準備完了", "all", {}],
  ];
  // ENOUGH: the time of the eight the fit needs (T of walkthrough.md 4.3.5 2). CAP: the most the progress shows
  // before the fit stage. The run is started with tracker 2's button (ByButton), so the pressed tracker is the pair's
  // tracker from the press on, and only the controller is chosen (walkthrough.md 4.3.8 3 4): until then the pair holds
  // the tracker alone, and only its chip is framed. The controller (walkthrough.md 4.3.2): every PAIR_EVERY from the
  // start, the flow looks at the samples of the last PAIR_WINDOW; once a controller has PAIR_MOVED of moving samples in
  // them (30 samples at 30 a second, each 0.10 m/s or more: C2 of 4.3.5 1), it takes the controller whose correlation
  // with the pressed tracker is the highest, if that is PAIR_MIN_R or more, and none if it is lower. RUN_R is that
  // highest correlation in the scripted run (the right controller, held with tracker 2, from the lift on): made up,
  // not measured. With it, the controller is chosen at 5.0 s, from the lift alone, before the dot moves.
  // viewAt(t, { r }) plays the same hands with another correlation (calib-check.js gives 0.79: no controller is chosen,
  // nothing counts, the hint is Apart and the deadline gives Uncorrelated).
  const START = 4.0, ENOUGH = 8, CAP = 98, HINT_AFTER = 1.5, COUNT_HOLD = 0.5, EPS = 1e-6;
  const DEADLINE = START + 20, PAIR_EVERY = 0.25, PAIR_WINDOW = 5, PAIR_MOVED = 1.0, PAIR_MIN_R = 0.8, RUN_R = 0.9;
  const APART_MOVED = 0.5, SMALL_AFTER_PAIR = 2.0, PRESSED = 2;
  // The devices row at time t: the third tracker starts tracking at the end of "raise".
  function devicesAt(t, moving) {
    return DEVICES.map((dv) => {
      const key = dv.kind === "T" ? dv.id : dv.kind;
      const state = dv.kind === "T" && dv.id === 3 && t < 22.5 ? "wait" : "ok";
      return { ...dv, state, move: moving[key] || 0 };
    });
  }
  // How long the right controller moved between a and b (s). Only the samples from the start count: the flow collects
  // them from the start (walkthrough.md 4.3.1). In a phase where it moves, all of its samples are moving ones (C2).
  function movedR(a, b) {
    let from = 0, s = 0;
    for (const [until, , , mv] of run) {
      const lo = Math.max(from, a, START), hi = Math.min(until, b);
      if (mv.R && hi > lo) s += hi - lo;
      from = until;
    }
    return s;
  }
  // When the flow chooses the pair's controller, for a run whose highest correlation is r: the first PAIR_EVERY step
  // from the start at which the controller has PAIR_MOVED of moving samples in the last PAIR_WINDOW, if r is
  // PAIR_MIN_R or more. Infinity when it never does (then the pair keeps the pressed tracker alone).
  function pairFrom(r) {
    if (!(r >= PAIR_MIN_R)) return Infinity;
    for (let at = START; at <= DEADLINE + EPS; at += PAIR_EVERY) if (movedR(at - PAIR_WINDOW, at) >= PAIR_MOVED - EPS) return at;
    return Infinity;
  }
  // The view at time t (s): { status, progress, left, counting, countedMs, hint, pair, devices, start }, as the flow
  // would hand it over (calib.md 3.1, walkthrough.md 4.3.5, 4.3.8). o.r: the highest correlation (RUN_R if not given).
  // pair: { t: the pressed tracker's device number, c: the chosen controller's SteamVR device index, or null until one
  // is chosen }. A sample counts only once the controller is chosen (C1). last is when the flow last counted a sample.
  // counting is true for less than 0.5 s after it (false from 0.5 s on, and false until a sample first counts); the
  // hint comes from 1.5 s after it (after the start until a sample first counts): Small when the pair moved but did not
  // count (while nothing has counted yet, only from 2.0 s after the controller was chosen: walkthrough.md 4.3.8 7),
  // Apart when the controller moved for 0.5 s of the last 1.5 s with no controller chosen. Neither is read from the
  // progress. countedMs adds up the counted samples only (not the 0.5 s after the last one). The pair, once complete,
  // is kept through the save. The scripted counts add up to ENOUGH exactly at the end of the last count, where the fit
  // holds and the save begins. With no controller chosen, nothing counts: the run stays Collecting until the deadline,
  // which gives Uncorrelated if the controller moved for 1 s in all (NoMotion if not; walkthrough.md 4.3.5 7 4).
  function viewAt(t, o = {}) {
    const found = pairFrom(o.r ?? RUN_R);
    let from = 0, kind = null, moving = {}, last = null, counted = 0;
    for (const [until, , k, mv] of run) {
      const lo = Math.max(from, found), to = Math.min(until, t);
      if (k === "count" && to > lo) { counted += to - lo; last = to; }
      if (t < until) { kind = k; moving = mv; break; }
      from = until;
    }
    const devices = devicesAt(t, moving), start = "ByButton";
    if (["idle", "wave", "hold"].includes(kind)) return { status: "Needed", devices, start };
    const chosen = t >= found - EPS, pair = { t: PRESSED, c: chosen ? HAND_ID.R : null };
    if (found === Infinity && t >= DEADLINE - EPS) {
      return { status: "Failed", reason: movedR(START, DEADLINE) >= PAIR_MOVED - EPS ? "Uncorrelated" : "NoMotion", devices, start };
    }
    if (found !== Infinity && kind === "save") return { status: "Saving", devices, pair };
    if (found !== Infinity && (kind === "done" || kind === "raise" || kind === "all" || kind === null)) return { status: "Completed", devices };
    const since = t - (last ?? START);
    const counting = last !== null && since < COUNT_HOLD - EPS;
    const late = !counting && since >= HINT_AFTER - EPS;
    const smallOK = last !== null || t - found >= SMALL_AFTER_PAIR - EPS;
    const hint = late && chosen && smallOK && kind === "small" ? "Small"
      : late && !chosen && movedR(t - HINT_AFTER, t) >= APART_MOVED - EPS ? "Apart" : null;
    return {
      status: "Collecting", progress: Math.min(CAP, Math.floor((100 * counted) / ENOUGH + EPS)), devices, pair,
      left: Math.max(0, Math.ceil(20 - (t - START) - EPS)), counting, countedMs: Math.round(counted * 1000), hint,
    };
  }

  // The beat of the scripted run at time t (calib.md 2.3, 4.2): the clock starts when a phase with moving devices
  // follows one without (1.5 s and 21.0 s) and runs while some device moves. null while none moves.
  function runBeat(t, beat) {
    let from = 0, since = null;
    for (const [until, , , mv] of run) {
      if (!Object.keys(mv).length) since = null;
      else if (since === null) since = from;
      if (t < until) return since === null ? null : beatAt(t, since, beat);
      from = until;
    }
    return null;
  }

  window.OpenUTCalib = {
    words, failStep, reasonLine, reasonStep, hintLine, afterSave, eight, curve, dotAt, LOOP_MS, run, viewAt, runBeat, START, DEVICES, HAND_ID,
    controllerShape, trackerShape, holdPict, pressPict, laserPict, rockAngle, beatAt, ROCK, BEATS,
  };
})();

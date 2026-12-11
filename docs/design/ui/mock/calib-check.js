// Usage: node docs/design/ui/mock/calib-check.js   (prints the tables in calib.md 5 and 6). Needs Playwright.
// The calibration page on the SteamVR dashboard: contrast ratios (WCAG 2; text 4.5, marks and outlines 3), in the font
// of the mockups whether its words fit (calib.md 1.2, 1.7), whether the devices row fits and a rocking pictogram stays
// in its chip (calib.md 1.6), what the page says and frames for views that lack values or carry waiting or faulty
// trackers (calib.md 1.8, 3.2), which step a failure frames (calib.md 1.9), that a reason or a hint the page does not
// know still draws the page (calib.md 1.1, 3.1, D-76), that no line asks to turn the wrist or the direction (D-71),
// whether a moving device rocks on the beat of 100 ms and of 200 ms whenever the clock starts (calib.md 1.6, 2.3),
// which chips a pair frames and dims, matched kind by kind by the chips' identifiers, also when the pair's controller
// has no chip or is not chosen yet (calib.md 1.6, walkthrough.md 4.3.8 5), what the page of a failed save offers
// (calib.md 1.1, walkthrough.md 4.3.8 2), what the completed page, the calibrated page and the page before a retry
// offer and where (calib.md 1.10), that the left end holds only the start button and that no button at the right end
// covers the place of the start button (calib.md 1.10), what lies under the place of a press on the page that follows,
// by a press or by itself, and that no press there starts or stops a run it was not meant to (calib.md 1.10), and
// whether the scripted run
// of the GIF follows walkthrough.md 4.3.2 and 4.3.5, also with a pair whose correlation is 0.79 (calib.md 4.2). Ends with "all OK", "all fit" and "all pass".
const { chromium } = require("playwright");
const path = require("path");

const hex = (h) => { const n = parseInt(h.slice(1), 16); return [(n >> 16) & 255, (n >> 8) & 255, n & 255]; };
const lin = (c) => { c /= 255; return c <= 0.04045 ? c / 12.92 : Math.pow((c + 0.055) / 1.055, 2.4); };
const L = (rgb) => 0.2126 * lin(rgb[0]) + 0.7152 * lin(rgb[1]) + 0.0722 * lin(rgb[2]);
const ratio = (a, b) => { const x = L(hex(a)), y = L(hex(b)); return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05); };
// m1.md 7.1 (the same values as contrast.js).
const t = { bg: "#141821", panel: "#1C212B", panel2: "#262C38", line: "#2F3644", ink: "#ECEFF4", ink2: "#A2ABBA",
  muted: "#8B94A4", idle: "#6B7588", onInk: "#10131A", ok: "#45C486", wait: "#4BA3FF", fault: "#FF7266" };

const rows = [];
const add = (what, kind, fg, bg, need) => { const r = ratio(fg, bg); rows.push([what, kind, fg, bg, r.toFixed(1), need, r >= need ? "OK" : "NG"]); };
add("見出し / 背景", "文字", t.ink, t.bg, 4.5);
add("すること / 背景", "文字", t.ink2, t.bg, 4.5);
add("進み具合の % / 枠", "文字", t.ink, t.panel, 4.5);
add("残りの秒数 / 枠", "文字", t.ink2, t.panel, 4.5);
add("状態の印（待機中）/ 背景", "図形", t.wait, t.bg, 3);
add("状態の印（正常）/ 背景", "図形", t.ok, t.bg, 3);
add("状態の印（異常）/ 背景", "図形", t.fault, t.bg, 3);
add("八の字の線 / 枠", "図形", t.idle, t.panel, 3);
add("八の字の点と、うしろの線（数に入っている。青）/ 枠", "図形", t.wait, t.panel, 3);
add("八の字の点（数に入っていない。輪）/ 枠", "図形", t.ink2, t.panel, 3);
add("八の字の点と、うしろの線（見本）/ 枠", "図形", t.ink2, t.panel, 3);
add("進み具合の棒（青）/ 棒の地", "図形", t.wait, t.line, 3);
add("塗ったボタンの文字 / ボタン", "文字", t.onInk, t.ink, 4.5);
add("枠線のボタンの枠 / 背景", "図形", t.idle, t.bg, 3);
add("枠線のボタンの文字 / 背景", "文字", t.ink, t.bg, 4.5);
// The devices row (calib.md 1.6). No words: pictograms and marks only.
add("機器の列: 絵 / カード", "図形", t.ink, t.panel, 3);
add("機器の列: 絵の中の線と点 / 絵", "図形", t.panel, t.ink, 3);
add("機器の列: 状態の印（正常）/ カード", "図形", t.ok, t.panel, 3);
add("機器の列: 状態の印（待機中）/ カード", "図形", t.wait, t.panel, 3);
add("機器の列: 状態の印（異常）/ カード", "図形", t.fault, t.panel, 3);
add("機器の列: つながっていない印と絵の縁 / カード", "図形", t.idle, t.panel, 3);
add("機器の列: 枠のカードの絵 / 枠のカード", "図形", t.ink, t.panel2, 3);
add("機器の列: 枠のカードの青い枠 / 枠のカード", "図形", t.wait, t.panel2, 3);
add("機器の列: 枠のカードの青い枠 / 背景", "図形", t.wait, t.bg, 3);
add("機器の列: 枠のカードの状態の印（正常）/ 枠のカード", "図形", t.ok, t.panel2, 3);
add("機器の列: 枠のカードの状態の印（待機中）/ 枠のカード", "図形", t.wait, t.panel2, 3);
add("機器の列: 枠のないカードの絵（灰色）/ カード", "図形", t.muted, t.panel, 3);
add("機器の列: 灰色の絵の中の線と点 / 絵", "図形", t.panel, t.muted, 3);
// The steps before the start (calib.md 1.7).
add("手順の文字 / 枠", "文字", t.ink, t.panel, 4.5);
add("手順の絵 / 枠", "図形", t.ink, t.panel, 3);
add("手順のあいだの印 / 枠", "図形", t.idle, t.panel, 3);
// The framed step on a failed page (calib.md 1.9): the frame of the devices row, on the middle panel.
add("失敗の枠の段: 文字 / 枠の段", "文字", t.ink, t.panel2, 4.5);
add("失敗の枠の段: 絵 / 枠の段", "図形", t.ink, t.panel2, 3);
add("失敗の枠の段: 八の字の線 / 枠の段", "図形", t.idle, t.panel2, 3);
add("失敗の枠の段: 八の字の見本の点 / 枠の段", "図形", t.ink2, t.panel2, 3);
add("失敗の枠の段: 青い枠 / 枠", "図形", t.wait, t.panel, 3);

(async () => {
  console.log("| 組み合わせ | 種類 | 前 | 後ろ | 比 | 基準 | 結果 |");
  console.log("|---|---|---|---|---|---|---|");
  for (const r of rows) console.log("| " + r.join(" | ") + " |");
  const badC = rows.filter((r) => r[6] === "NG").map((r) => r[0]);
  console.error(badC.length ? "NG: " + badC.join(", ") : "all OK");

  const browser = await chromium.launch();
  const page = await browser.newPage();
  await page.goto("file://" + path.resolve(__dirname, "dashboard.html") + "?s=needed");
  await page.evaluate(() => document.fonts.ready);
  const out = await page.evaluate(() => {
    const fam = getComputedStyle(document.documentElement).getPropertyValue("--font").trim();
    const { wrap, measure } = window.OpenUTWrap, K = window.OpenUTCalib, C = K.words;
    const m = (w, px, s) => Math.ceil(measure(`${w} ${px}px ${fam}`, s.replace(/\|/g, "")));
    const fit = [], words = [], rock = [], beats = [];
    // Words 1088 wide (1280 - 64 - 44 - 20 - 64); the headline and the line must end 24 above the devices row (190).
    const TW = 1280 - 64 - 64 - 44 - 20;
    const done = C.completed;
    const pages = [
      ["Needed", C.needed, C.hold], ["NeedsRecalibration", C.recal, C.hold],
      ["Calibrated", C.calibrated.headline, C.calibrated.action],
      ["Calibrated（待機中のトラッカーがある）", C.calibrated.headline, C.completed.waitAction],
      ["Calibrated（異常のトラッカーがある）", C.calibrated.headline, C.completed.faultAction],
      ["やり直す前", C.retry, C.hold],
      ["Completed（準備ができた）", done.ready, done.readyAction],
      ["Completed（待機中のトラッカーがある）", done.headline, done.waitAction],
      ["Completed（異常のトラッカーがある）", done.headline, done.faultAction],
      ["Completed（機器が分からない）", done.headline, done.readyAction],
      ["Collecting（動かしている）", C.collecting.headline, C.collecting.move],
      ["Collecting（重ねていない）", C.collecting.headline, C.collecting.Apart],
      ["Collecting（動きが小さい）", C.collecting.headline, C.collecting.Small],
      ["Saving", C.collecting.headline, C.saving],
      ...Object.entries(C.reason).map(([k, a]) => [`Failed ${k}`, C.failed, a]),
      ["Failed（表にない理由）", C.failed, C.otherReason],
      ["Failed SaveFailed（前の結果あり）", C.saveFailed, C.saveAction(true)], ["Failed SaveFailed（前の結果なし）", C.saveFailed, C.saveAction(false)],
    ];
    for (const [k, h, a] of pages) {
      const hl = wrap(h, `700 44px ${fam}`, TW), al = wrap(a, `400 30px ${fam}`, TW);
      words.push({ k, h: hl.length, a: al.length, bottom: 56 + 56 * hl.length + 12 + 42 * al.length });
    }
    // The row over the bar (1.2): the widest % and the widest seconds, with at least 24 between them, in 440.
    fit.push(["% と残りの秒数の行（100% ＋ 24 ＋ 残り20秒）", m(700, 56, C.pct(100)) + 24 + m(400, 30, C.left(20)), 440]);
    for (const b of [C.start, C.finish, C.again, C.back, C.stop, C.saveAgain]) fit.push([`ボタン「${b}」（40 ＋ 32 Bold ＋ 40）`, 40 + m(700, 32, b) + 40, 1280 - 128]);
    // The page before a retry (1.10): the filled start button at the left end and 戻る at the right end, at least 24
    // apart, in 1152.
    fit.push([`ボタンの行。左の「${C.start}」 ＋ 24 ＋ 右の「${C.back}」`, 40 + m(700, 32, C.start) + 40 + 24 + 40 + m(700, 32, C.back) + 40, 1152]);
    // The devices row (1.6): two controller chips and n tracker chips of 96, 12 between, 36 between the groups, in
    // 1152: five trackers (a dongle's most), and eight (the most that fit).
    for (const n of [5, 8]) fit.push([`機器の列。トラッカー ${n} 台（96 × ${n + 2} ＋ 12 × ${n} ＋ 36）`, 96 * (n + 2) + 12 * n + 36, 1152]);
    // A rocking pictogram (1.6) at its widest pose (+-12) must stay inside its 96 x 100 chip and end above the state
    // mark (top 70). Measured on the drawn shapes (the bounds of each part, turned, plus half its stroke), for every
    // look. The chip is drawn by dashboard.html's own dash(), outside the page's zoom.
    const host = document.createElement("div");
    host.style.cssText = "position:absolute;left:0;top:0";
    document.body.appendChild(host);
    const kinds = [["左コントローラー", "L"], ["右コントローラー", "R"], ["トラッカー", "T"]];
    // Beats 0 and 2 of 100 ms: the +12 and -12 poses.
    for (const [label, kind] of kinds) for (const state of ["ok", "none"]) for (const k of [0, 2]) {
      host.innerHTML = window.OpenUTDash.dash({ status: "Calibrated", devices: [{ kind, id: 1, state, move: 1 }] }, { k, ms: 100 });
      const dashEl = host.querySelector(".dash");
      dashEl.style.zoom = "1";
      const svg = dashEl.querySelector(".chip svg"), box = svg.getBoundingClientRect();
      let l = Infinity, r = -Infinity, tp = Infinity, b = -Infinity;
      for (const el of svg.querySelectorAll("rect, circle, path")) {
        const q = el.getBoundingClientRect(), sw = (parseFloat(el.getAttribute("stroke-width")) || 0) * 1.25 / 2;
        l = Math.min(l, q.left - sw); r = Math.max(r, q.right + sw); tp = Math.min(tp, q.top - sw); b = Math.max(b, q.bottom + sw);
      }
      rock.push([label, state === "ok" ? "つながっている" : "つながっていない", k ? `−${K.ROCK}°` : `＋${K.ROCK}°`,
        Math.round(l - box.left), Math.round(r - box.left), Math.round(tp - box.top), Math.round(b - box.top)]);
    }
    // The beat (1.6, 2.3): after the save, the framed waiting tracker is picked up and moved. The clock starts at from
    // (s) and ticks every ms; the page is drawn at each of the first 4 ticks and once halfway between two ticks (a value
    // changed), and the angle is read from the drawn chip. The poses must be +12, 0, -12, 0 (100 ms) or +12, -12, +12,
    // -12 (200 ms), the same for every from, and a redraw between ticks keeps the pose of the tick before it.
    const moved = { status: "Completed", devices: [{ kind: "L", state: "ok", move: 0 }, { kind: "R", state: "ok", move: 0 },
      { kind: "T", id: 1, state: "ok", move: 0 }, { kind: "T", id: 2, state: "ok", move: 0 }, { kind: "T", id: 3, state: "wait", move: 1 }] };
    const drawn = (t, from, ms) => {
      host.innerHTML = window.OpenUTDash.dash(moved, { k: K.beatAt(t, from, ms), ms });
      const g = host.querySelector(".chip.pair svg g"), m = /rotate\(([-\d.]+)\)/.exec(g.getAttribute("transform") || "");
      return m ? Number(m[1]) : 0;
    };
    for (const ms of K.BEATS) for (const from of [0, 0.05, 0.1, 0.13]) {
      const ticks = [0, 1, 2, 3].map((i) => from + (i * ms) / 1000);
      const at = ticks.map((t) => drawn(t, from, ms)), half = ticks.map((t) => drawn(t + ms / 2000, from, ms));
      const want = [0, 1, 2, 3].map((i) => K.rockAngle(i, ms));
      beats.push([ms, from, ticks, at, half, want]);
    }
    host.remove();
    // The steps (1.7): each words in its 384 column, 12 clear on each side.
    for (const s of Object.values(C.steps)) fit.push([`手順「${s}」（28）`, m(400, 28, s), 384 - 24]);
    // What the page says for made-up views (calib.md 1.8, 3.2): [case, view, what to check, expected]. Each view is
    // drawn with dashboard.html's own content() and dash(); a view that throws fails.
    const { content, dash } = window.OpenUTDash;
    const flat = (s) => (s || "").replace(/\|/g, "");
    // The words of the steps a start shows, in their order (calib.md 1.7).
    const steps = (...keys) => keys.map((k) => C.steps[k]).join(" › ");
    // Controllers carry their SteamVR device index (3 and 4), trackers their device number (1, 2, ...).
    const H = K.HAND_ID;
    const dv = (L, R, ...ts) => [{ kind: "L", id: H.L, state: L, move: 0 }, { kind: "R", id: H.R, state: R, move: 0 },
      ...ts.map((st, i) => ({ kind: "T", id: i + 1, state: st, move: 0 }))];
    const col = (pair, devices) => ({ status: "Collecting", progress: 35, left: 15, counting: true, countedMs: 3500, pair, devices });
    const cases = [
      ["Completed: 正常 1・異常 1", { status: "Completed", devices: dv("ok", "ok", "ok", "fault") }, "h", flat(done.headline)],
      ["Completed: 正常 1・異常 1", { status: "Completed", devices: dv("ok", "ok", "ok", "fault") }, "a", flat(done.faultAction)],
      ["Completed: 正常 1・異常 1", { status: "Completed", devices: dv("ok", "ok", "ok", "fault") }, "framed", "2つめのトラッカー"],
      ["Completed: 待機中 1・異常 1", { status: "Completed", devices: dv("ok", "ok", "wait", "fault") }, "a", flat(done.waitAction)],
      ["Completed: 待機中 1・異常 1", { status: "Completed", devices: dv("ok", "ok", "wait", "fault") }, "framed", "1つめのトラッカー"],
      ["Completed: 正常 1・待機中 2", { status: "Completed", devices: dv("ok", "ok", "ok", "wait", "wait") }, "framed", "2つめのトラッカー、3つめのトラッカー"],
      ["Completed: 機器の列が空", { status: "Completed", devices: [] }, "h", flat(done.headline)],
      ["Completed: 機器の列がない", { status: "Completed" }, "h", flat(done.headline)],
      ["Completed: トラッカーが全部未接続", { status: "Completed", devices: dv("ok", "ok", "none", "none") }, "h", flat(done.headline)],
      ["Completed: 全部が正常（未接続 1 を除く）", { status: "Completed", devices: dv("ok", "none", "ok", "ok", "none") }, "h", flat(done.ready)],
      ["Needed: start も devices もない", { status: "Needed" }, "a", flat(C.hold)],
      ["Needed: start も devices もない", { status: "Needed" }, "btn", "fill"],
      ["Needed: start も devices もない", { status: "Needed" }, "chips", "0"],
      // Every start shows the same page (calib.md 1.1, 1.7, #321, #746): two steps, hold and the eight; neither the line
      // nor a step asks for a press; the filled start button is the one thing to press. With ByButton, a short press
      // of the tracker's button also starts the run, but the page does not teach it. "same" draws the page with
      // ByButton and with LaserOnly and compares the two.
      ...["ByButton", "LaserOnly"].flatMap((st) => [
        [`Needed: start が ${st}`, { status: "Needed", start: st, devices: dv("ok", "ok", "ok") }, "a", flat(C.hold)],
        [`Needed: start が ${st}`, { status: "Needed", start: st, devices: dv("ok", "ok", "ok") }, "texts", steps("hold", "eight")],
        [`Needed: start が ${st}`, { status: "Needed", start: st, devices: dv("ok", "ok", "ok") }, "push", "なし"],
        [`Needed: start が ${st}`, { status: "Needed", start: st, devices: dv("ok", "ok", "ok") }, "btn", "fill"],
        [`NeedsRecalibration: start が ${st}`, { status: "NeedsRecalibration", start: st }, "a", flat(C.hold)],
        [`NeedsRecalibration: start が ${st}`, { status: "NeedsRecalibration", start: st }, "texts", steps("hold", "eight")],
        [`NeedsRecalibration: start が ${st}`, { status: "NeedsRecalibration", start: st }, "push", "なし"],
        [`NeedsRecalibration: start が ${st}`, { status: "NeedsRecalibration", start: st }, "btn", "fill"],
        [`Failed(Uncorrelated): start が ${st}`, { status: "Failed", reason: "Uncorrelated", start: st, devices: dv("ok", "ok", "ok") }, "on", C.steps.hold],
        [`Failed(Uncorrelated): start が ${st}`, { status: "Failed", reason: "Uncorrelated", start: st, devices: dv("ok", "ok", "ok") }, "texts", steps("hold", "eight")],
        [`Failed(Uncorrelated): start が ${st}`, { status: "Failed", reason: "Uncorrelated", start: st, devices: dv("ok", "ok", "ok") }, "push", "なし"],
        [`Failed(Uncorrelated): start が ${st}`, { status: "Failed", reason: "Uncorrelated", start: st, devices: dv("ok", "ok", "ok") }, "btn", "fill"],
      ]),
      ["Needed", { status: "Needed", devices: dv("ok", "ok", "ok") }, "same", "同じ"],
      ["NeedsRecalibration", { status: "NeedsRecalibration", devices: dv("ok", "ok", "ok") }, "same", "同じ"],
      ["Failed(Small)", { status: "Failed", reason: "Small", devices: dv("ok", "ok", "ok") }, "same", "同じ"],
      ["Failed(SpaceUnavailable)", { status: "Failed", reason: "SpaceUnavailable", devices: dv("ok", "ok", "ok") }, "same", "同じ"],
      ["Needed: start も devices もない", { status: "Needed" }, "texts", steps("hold", "eight")],
      ["Failed(Small): start が LaserOnly", { status: "Failed", reason: "Small", start: "LaserOnly" }, "on", C.steps.eight],
      ["Failed(Small): start がない", { status: "Failed", reason: "Small" }, "on", C.steps.eight],
      ["Failed(Small): start がない", { status: "Failed", reason: "Small" }, "texts", steps("hold", "eight")],
      ["Failed(Small)", { status: "Failed", reason: "Small", start: "ByButton" }, "on", C.steps.eight],
      ["Failed(NoMotion)", { status: "Failed", reason: "NoMotion", start: "ByButton" }, "on", C.steps.eight],
      ["Failed(Uncorrelated)", { status: "Failed", reason: "Uncorrelated", start: "ByButton" }, "on", C.steps.hold],
      ["Failed(ScaleOutOfRange)", { status: "Failed", reason: "ScaleOutOfRange", start: "ByButton" }, "on", C.steps.hold],
      ["Failed(GripSlipped)", { status: "Failed", reason: "GripSlipped", start: "LaserOnly" }, "on", C.steps.hold],
      ["Failed(AxisMismatch)", { status: "Failed", reason: "AxisMismatch", start: "ByButton" }, "on", "なし"],
      // The fit disagreed with the known axis group (walkthrough.md 4.3.4): its own line, the two steps, no frame.
      ["Failed(AxisConflict)", { status: "Failed", reason: "AxisConflict", start: "ByButton", devices: dv("ok", "ok", "ok") }, "a", flat(C.reason.AxisConflict)],
      ["Failed(AxisConflict)", { status: "Failed", reason: "AxisConflict", start: "ByButton", devices: dv("ok", "ok", "ok") }, "steps", "2"],
      ["Failed(AxisConflict)", { status: "Failed", reason: "AxisConflict", start: "ByButton", devices: dv("ok", "ok", "ok") }, "on", "なし"],
      ["Failed(SpaceChanged)", { status: "Failed", reason: "SpaceChanged", start: "ByButton" }, "on", "なし"],
      ["Failed(SpaceUnavailable)", { status: "Failed", reason: "SpaceUnavailable", start: "ByButton" }, "steps", "0"],
      // Reasons the table does not know (D-76): the TimedOut and MoreRotation of the flow as it is now, the fit's
      // Unsolved (the flow hands it over as AxisMismatch, walkthrough.md 4.3.5 7), a made-up value, a name the object
      // itself has (constructor), and none. Each draws the line of a plain retry, the two steps and no frame.
      ...[["TimedOut", "TimedOut"], ["MoreRotation", "MoreRotation"], ["Unsolved", "Unsolved"], ["でたらめな値", "Zq9_でたらめ"],
        ["constructor", "constructor"], ["理由がない", undefined]].flatMap(([k, r]) => [
        [`Failed(${k})`, { status: "Failed", reason: r, start: "ByButton", devices: dv("ok", "ok", "ok") }, "a", flat(C.otherReason)],
        [`Failed(${k})`, { status: "Failed", reason: r, start: "ByButton", devices: dv("ok", "ok", "ok") }, "steps", "2"],
        [`Failed(${k})`, { status: "Failed", reason: r, start: "ByButton", devices: dv("ok", "ok", "ok") }, "on", "なし"],
      ]),
      ["Collecting: progress も devices も pair もない", { status: "Collecting", left: 14 }, "chips", "0"],
      ["Collecting: progress も devices も pair もない", { status: "Collecting", left: 14 }, "pct", "なし"],
      ["Collecting: progress も devices も pair もない", { status: "Collecting", left: 14 }, "bar", "なし"],
      ["Collecting: progress も devices も pair もない", { status: "Collecting", left: 14 }, "a", flat(C.collecting.move)],
      // A hint the page does not know (the SameAxis of the 3rd version, a key of the words such as headline): the
      // everyday line (calib.md 3.1).
      ["Collecting: hint が SameAxis", { status: "Collecting", progress: 40, left: 13, counting: false, countedMs: 4500, hint: "SameAxis" },
        "a", flat(C.collecting.move)],
      ["Collecting: hint が headline", { status: "Collecting", progress: 40, left: 13, counting: false, countedMs: 4500, hint: "headline" },
        "a", flat(C.collecting.move)],
      ["Collecting: 0%（持ち上げただけ）", { status: "Collecting", progress: 0, left: 20, counting: false, countedMs: 0 }, "pct", "0%"],
      ["Collecting: pair が右と2つめのトラッカー", col({ c: H.R, t: 2 }, dv("ok", "ok", "ok", "ok", "ok")), "framed", "右コントローラー、2つめのトラッカー"],
      ["Collecting: pair が右と2つめのトラッカー", col({ c: H.R, t: 2 }, dv("ok", "ok", "ok", "ok", "ok")), "dim", "左コントローラー、1つめのトラッカー、3つめのトラッカー"],
      // The pair's controller has no chip (its role is not known, or it is the second controller of one role;
      // walkthrough.md 4.3.8 5): the tracker alone is framed, no controller is dimmed.
      ["Collecting: pair のコントローラーのカードがない", col({ c: 7, t: 2 }, dv("ok", "ok", "ok", "ok", "ok")), "framed", "2つめのトラッカー"],
      ["Collecting: pair のコントローラーのカードがない", col({ c: 7, t: 2 }, dv("ok", "ok", "ok", "ok", "ok")), "dim", "1つめのトラッカー、3つめのトラッカー"],
      // Started with the tracker's button: the pressed tracker from the press on, the controller not chosen yet
      // (walkthrough.md 4.3.8 3 4). The same drawing.
      ["Collecting: pair が押したトラッカーだけ（コントローラーはまだ）", col({ c: null, t: 2 }, dv("ok", "ok", "ok", "ok", "ok")), "framed", "2つめのトラッカー"],
      ["Collecting: pair が押したトラッカーだけ（コントローラーはまだ）", col({ c: null, t: 2 }, dv("ok", "ok", "ok", "ok", "ok")), "dim", "1つめのトラッカー、3つめのトラッカー"],
      // The controller's index happens to equal a tracker's number: the two are counted apart, so the pair frames no
      // controller (walkthrough.md 4.3.8 5).
      ["Collecting: pair のコントローラーの番号が、トラッカーの番号と同じ", col({ c: 1, t: 2 }, dv("ok", "ok", "ok", "ok", "ok")), "framed", "2つめのトラッカー"],
      // Saving keeps the frame of the pair (walkthrough.md 4.3.8 5).
      ["Saving: pair が右と2つめのトラッカー", { status: "Saving", pair: { c: H.R, t: 2 }, devices: dv("ok", "ok", "ok", "ok", "ok") }, "framed", "右コントローラー、2つめのトラッカー"],
      // A pair whose tracker the row does not hold, and a pair with no tracker: no frame, nothing dimmed.
      ["Collecting: pair のトラッカーが列にない", col({ c: H.R, t: 9 }, dv("ok", "ok", "ok", "ok")), "framed", "なし"],
      ["Collecting: pair のトラッカーが列にない", col({ c: H.R, t: 9 }, dv("ok", "ok", "ok", "ok")), "dim", "なし"],
      ["Collecting: pair にトラッカーがない", col({ c: H.R }, dv("ok", "ok", "ok", "ok")), "dim", "なし"],
      // A failed save (walkthrough.md 4.3.8 2): the filled button saves the same result again; no steps.
      ["Failed(SaveFailed)。前の結果あり", { status: "Failed", reason: "SaveFailed", has: true, devices: dv("ok", "ok", "ok") }, "a", flat(C.saveAction(true))],
      ["Failed(SaveFailed)。前の結果なし", { status: "Failed", reason: "SaveFailed", has: false, devices: dv("ok", "ok", "ok") }, "a", flat(C.saveAction(false))],
      // It starts no run, so it is at the right end, filled (calib.md 1.10, 12th version).
      ["Failed(SaveFailed)", { status: "Failed", reason: "SaveFailed", has: true, devices: dv("ok", "ok", "ok") }, "btnText", "なし"],
      ["Failed(SaveFailed)", { status: "Failed", reason: "SaveFailed", has: true, devices: dv("ok", "ok", "ok") }, "side", `${C.saveAgain}（塗り）`],
      ["Failed(SaveFailed)", { status: "Failed", reason: "SaveFailed", has: true, devices: dv("ok", "ok", "ok") }, "steps", "0"],
      // 99% is the fit stage (walkthrough.md 4.3.5 2, 7). When the first fit does not hold, nothing counts: the dot is
      // a ring, and 1.5 s on the hint is Small.
      ["Collecting: 99%（計算の段階。1 回目の計算が成り立たない）", { status: "Collecting", progress: 99, left: 6, counting: false,
        countedMs: 8000, hint: "Small", pair: { c: H.R, t: 2 }, devices: dv("ok", "ok", "ok", "ok") }, "pct", "99%"],
      ["Collecting: 99%（計算の段階。1 回目の計算が成り立たない）", { status: "Collecting", progress: 99, left: 6, counting: false,
        countedMs: 8000, hint: "Small", pair: { c: H.R, t: 2 }, devices: dv("ok", "ok", "ok", "ok") }, "dot", "輪"],
      ["Collecting: 99%（計算の段階。1 回目の計算が成り立たない）", { status: "Collecting", progress: 99, left: 6, counting: false,
        countedMs: 8000, hint: "Small", pair: { c: H.R, t: 2 }, devices: dv("ok", "ok", "ok", "ok") }, "a", flat(C.collecting.Small)],
      ["Collecting: 数に入っている", { status: "Collecting", progress: 35, left: 15, counting: true, countedMs: 3500 }, "dot", "塗り"],
      // While collecting, やめる is outlined at the right end and the left end is empty (calib.md 1.10, 12th version):
      // the start button just pressed at the left end leaves no button under the laser.
      ["Collecting: 数に入っている", { status: "Collecting", progress: 35, left: 15, counting: true, countedMs: 3500 }, "btnText", "なし"],
      ["Collecting: 数に入っている", { status: "Collecting", progress: 35, left: 15, counting: true, countedMs: 3500 }, "side", `${C.stop}（枠線）`],
      ["Collecting: progress がない", { status: "Collecting", left: 14 }, "side", `${C.stop}（枠線）`],
      ["Saving", { status: "Saving", devices: dv("ok", "ok", "ok", "ok") }, "btnText", "なし"],
      ["Saving", { status: "Saving", devices: dv("ok", "ok", "ok", "ok") }, "side", "なし"],
      ["Collecting: progress がない", { status: "Collecting", left: 14 }, "dot", "見本"],
      ["Completed: 全部が正常", { status: "Completed", devices: dv("ok", "ok", "ok", "ok") }, "framed", "なし"],
      // The completed page (calib.md 1.8, 1.10, #834): the one button is the filled 完了 at the right end, whatever
      // the devices (12th version: where the start button never is); no button starts a run, nothing at the left end.
      ...[["全部が正常", dv("ok", "ok", "ok", "ok")], ["待機中 1", dv("ok", "ok", "ok", "wait")], ["異常 1", dv("ok", "ok", "ok", "fault")],
        ["機器の列がない", undefined]].flatMap(([k, d]) => [
        [`Completed: ${k}`, { status: "Completed", devices: d }, "btnText", "なし"],
        [`Completed: ${k}`, { status: "Completed", devices: d }, "side", `${C.finish}（塗り）`],
      ]),
      // The calibrated page (1.10): read from the devices row like the completed page, so 完了 keeps the mark, the
      // frame and the line of a tracker that is not ready. やり直す (outlined) at the right end, nothing at the left.
      ["Calibrated: 全部が正常", { status: "Calibrated", devices: dv("ok", "ok", "ok", "ok") }, "mark", "正常"],
      ["Calibrated: 全部が正常", { status: "Calibrated", devices: dv("ok", "ok", "ok", "ok") }, "a", flat(C.calibrated.action)],
      ["Calibrated: 全部が正常", { status: "Calibrated", devices: dv("ok", "ok", "ok", "ok") }, "btnText", "なし"],
      ["Calibrated: 全部が正常", { status: "Calibrated", devices: dv("ok", "ok", "ok", "ok") }, "side", `${C.again}（枠線）`],
      ["Calibrated: 待機中 1", { status: "Calibrated", devices: dv("ok", "ok", "ok", "wait") }, "mark", "待機中"],
      ["Calibrated: 待機中 1", { status: "Calibrated", devices: dv("ok", "ok", "ok", "wait") }, "a", flat(C.completed.waitAction)],
      ["Calibrated: 待機中 1", { status: "Calibrated", devices: dv("ok", "ok", "ok", "wait") }, "framed", "2つめのトラッカー"],
      ["Calibrated: 正常 1・異常 1", { status: "Calibrated", devices: dv("ok", "ok", "ok", "fault") }, "a", flat(C.completed.faultAction)],
      ["Calibrated: 正常 1・異常 1", { status: "Calibrated", devices: dv("ok", "ok", "ok", "fault") }, "framed", "2つめのトラッカー"],
      ["Calibrated: トラッカーが全部未接続", { status: "Calibrated", devices: dv("ok", "ok", "none", "none") }, "mark", "待機中"],
      ["Calibrated: トラッカーが全部未接続", { status: "Calibrated", devices: dv("ok", "ok", "none", "none") }, "a", flat(C.calibrated.action)],
      ["Calibrated: 機器の列がない", { status: "Calibrated" }, "mark", "待機中"],
      ["Calibrated: 機器の列がない", { status: "Calibrated" }, "h", flat(C.calibrated.headline)],
      // The page before a retry (1.10): the line and the two steps of the first start, no frame, the filled start
      // button at the left end and 戻る at the right end. The flow is still Calibrated.
      ["Calibrated。やり直す前", { status: "Calibrated", retry: true, devices: dv("ok", "ok", "ok", "wait") }, "h", flat(C.retry)],
      ["Calibrated。やり直す前", { status: "Calibrated", retry: true, devices: dv("ok", "ok", "ok", "wait") }, "a", flat(C.hold)],
      ["Calibrated。やり直す前", { status: "Calibrated", retry: true, devices: dv("ok", "ok", "ok", "wait") }, "texts", steps("hold", "eight")],
      ["Calibrated。やり直す前", { status: "Calibrated", retry: true, devices: dv("ok", "ok", "ok", "wait") }, "on", "なし"],
      ["Calibrated。やり直す前", { status: "Calibrated", retry: true, devices: dv("ok", "ok", "ok", "wait") }, "framed", "なし"],
      ["Calibrated。やり直す前", { status: "Calibrated", retry: true, devices: dv("ok", "ok", "ok", "wait") }, "btnText", C.start],
      ["Calibrated。やり直す前", { status: "Calibrated", retry: true, devices: dv("ok", "ok", "ok", "wait") }, "btn", "fill"],
      ["Calibrated。やり直す前", { status: "Calibrated", retry: true, devices: dv("ok", "ok", "ok", "wait") }, "side", `${C.back}（枠線）`],
      ["Calibrated。やり直す前", { status: "Calibrated", retry: true, devices: dv("ok", "ok", "ok", "wait") }, "push", "なし"],
    ];
    const chipName = (el, i, all) => {
      if (el.classList.contains("c")) return i === 0 ? "左コントローラー" : "右コントローラー";
      return `${all.filter((c) => c.classList.contains("t")).indexOf(el) + 1}つめのトラッカー`;
    };
    const judged = cases.map(([k, v, what, want]) => {
      let got;
      try {
        const c = content(v), box = document.createElement("div");
        box.innerHTML = dash(v);
        got = what === "h" ? flat(c.h) : what === "a" ? flat(c.a) : what === "btn" ? (c.btn && c.btn[1] ? "fill" : "outline")
          : what === "btnText" ? (c.btn ? c.btn[0] : "なし")
          : what === "side" ? (c.side ? `${c.side[0]}（${c.side[1] ? "塗り" : "枠線"}）` : "なし")
          : what === "mark" ? ({ ok: "正常", wait: "待機中", fault: "異常" }[c.mark] || c.mark)
          : what === "chips" ? String(box.querySelectorAll(".chip").length)
          : what === "framed" || what === "dim" ? (() => {
            const all = [...box.querySelectorAll(".chip")], cls = what === "framed" ? "pair" : "dim";
            const on = all.map((el, i) => (el.classList.contains(cls) ? chipName(el, i, all) : null)).filter(Boolean);
            return on.length ? on.join("、") : "なし";
          })()
          : what === "dot" ? (() => {
            // The dot of the eight (calib.md 1.3): filled wait (counting), a ring (not counting), ink_2 (the guide).
            const dot = box.querySelector("svg.e8 circle");
            if (!dot) return "なし";
            return dot.hasAttribute("stroke") ? "輪" : dot.getAttribute("fill") === "var(--wait)" ? "塗り" : "見本";
          })()
          // The framed step, by its words (calib.md 1.9).
          : what === "on" ? (box.querySelector(".step.on p") ? box.querySelector(".step.on p").textContent : "なし")
          : what === "pct" ? (box.querySelector(".pct") ? box.querySelector(".pct").textContent : "なし")
          : what === "bar" ? (box.querySelector(".bar") ? "あり" : "なし")
          : what === "steps" ? String(box.querySelectorAll(".step").length)
          : what === "texts" ? [...box.querySelectorAll(".step p")].map((p) => p.textContent).join(" › ")
          // Whether the line or a step asks for a press (押), of whatever button (calib.md 1.1, 1.7, #321).
          : what === "push" ? ([flat(c.a), ...[...box.querySelectorAll(".step p")].map((p) => p.textContent)].some((w) => w.includes("押")) ? "あり" : "なし")
          // The page with ByButton and with LaserOnly, drawn the same (#746).
          : what === "same" ? (dash({ ...v, start: "ByButton" }) === dash({ ...v, start: "LaserOnly" }) ? "同じ" : "違う")
          : "見るものが分からない";
      } catch (e) { got = "例外: " + e.message; }
      return [k, what, want, got];
    });
    // The place just pressed (calib.md 1.10): a press that ends one page lands, if it is repeated at once, on the page
    // that follows. The pages are drawn with dash() at zoom 1, the buttons' boxes compared.
    // [press or auto, the press, the page before, which button (btn: the left end, side: the right end), the page
    // after, its name, the button of the page after under that place, expected].
    // press: the page after is the one the press opens. No press there may land on the start button or on やめる.
    // auto: the page changed by itself just as the press came (a deadline, the end of the save, a tracker's button,
    // a changed SteamVR space, also on the page of a failed save). The press may land on the start button or on やめる
    // only if it was that same button.
    const placeHost = document.createElement("div");
    placeHost.style.cssText = "position:absolute;left:0;top:0";
    document.body.appendChild(placeHost);
    const boxes = (v) => {
      placeHost.innerHTML = dash(v);
      const d = placeHost.querySelector(".dash");
      d.style.zoom = "1";
      const o = d.getBoundingClientRect();
      return [...d.querySelectorAll(".btn")].map((b) => {
        const r = b.getBoundingClientRect();
        return { side: b.classList.contains("side"), fill: b.classList.contains("fill"), text: b.textContent,
          l: r.left - o.left, r: r.right - o.left, t: r.top - o.top, b: r.bottom - o.top };
      });
    };
    const ready = dv("ok", "ok", "ok", "ok"), waits = dv("ok", "ok", "ok", "wait");
    const run0 = { status: "Collecting", progress: 0, left: 20, counting: false, countedMs: 0, hint: null, pair: null, devices: ready };
    const needed = { status: "Needed", devices: ready }, recal = { status: "NeedsRecalibration", devices: ready };
    const calibrated = { status: "Calibrated", devices: ready }, before = { status: "Calibrated", retry: true, devices: ready };
    const failed = { status: "Failed", reason: "Small", devices: ready }, saving = { status: "Saving", devices: ready };
    const presses = [
      ["press", "キャリブレーションを始める（始める前）", needed, "btn", run0, "集めている", "なし"],
      ["press", "キャリブレーションを始める（やり直しが必要）", recal, "btn", run0, "集めている", "なし"],
      ["press", "キャリブレーションを始める（失敗のあと）", failed, "btn", run0, "集めている", "なし"],
      ["press", "キャリブレーションを始める（SpaceUnavailable）", { status: "Failed", reason: "SpaceUnavailable", devices: ready }, "btn", run0, "集めている", "なし"],
      ["press", "キャリブレーションを始める（やり直す前）", before, "btn", run0, "集めている", "なし"],
      ["press", "やめる（前のキャリブレーションがない）", col(null, ready), "side", needed, "始める前", "なし"],
      ["press", "やめる（前のキャリブレーションがある）", col(null, ready), "side", calibrated, "キャリブレーション済み", C.again],
      ["press", "完了（準備ができた）", { status: "Completed", devices: ready }, "side", calibrated, "キャリブレーション済み", C.again],
      ["press", "完了（待機中のトラッカーがある）", { status: "Completed", devices: waits }, "side", { status: "Calibrated", devices: waits }, "キャリブレーション済み", C.again],
      ["press", "完了（機器の列がない）", { status: "Completed" }, "side", { status: "Calibrated" }, "キャリブレーション済み", C.again],
      ["press", "やり直す", calibrated, "side", before, "やり直す前", C.back],
      ["press", "戻る", before, "side", calibrated, "キャリブレーション済み", C.again],
      ["press", "もう一度保存する", { status: "Failed", reason: "SaveFailed", has: true, devices: ready }, "side", saving, "保存中", "なし"],
      ["auto", "やめる（期限で失敗になった）", col(null, ready), "side", failed, "失敗", "なし"],
      ["auto", "やめる（計算が成り立った）", col(null, ready), "side", saving, "保存中", "なし"],
      ["auto", "キャリブレーションを始める（トラッカーのボタンで始まった）", needed, "btn", run0, "集めている", "なし"],
      ["auto", "キャリブレーションを始める（失敗のあと、トラッカーのボタンで始まった）", failed, "btn", run0, "集めている", "なし"],
      ["auto", "キャリブレーションを始める（始める前、空間が変わった）", needed, "btn", recal, "やり直しが必要", C.start],
      ["auto", "キャリブレーションを始める（やり直す前、空間が変わった）", before, "btn", recal, "やり直しが必要", C.start],
      ["auto", "戻る（やり直す前、空間が変わった）", before, "side", recal, "やり直しが必要", "なし"],
      ["auto", "やり直す（空間が変わった）", calibrated, "side", recal, "やり直しが必要", "なし"],
      ["auto", "完了（準備ができた画面で、空間が変わった）", { status: "Completed", devices: ready }, "side", recal, "やり直しが必要", "なし"],
      ["auto", "完了（待機中のトラッカーがある画面で、空間が変わった）", { status: "Completed", devices: waits }, "side", { status: "NeedsRecalibration", devices: waits }, "やり直しが必要", "なし"],
      // A failed save whose space changes drops the result kept for it: the flow goes back to the page before a start
      // (src/calib_flow.rs, retained_save).
      ["auto", "もう一度保存する（前のキャリブレーションがある。空間が変わった）", { status: "Failed", reason: "SaveFailed", has: true, devices: ready }, "side", recal, "やり直しが必要", "なし"],
      ["auto", "もう一度保存する（前のキャリブレーションがない。空間が変わった）", { status: "Failed", reason: "SaveFailed", has: false, devices: ready }, "side", needed, "始める前", "なし"],
    ];
    const places = presses.map(([how, k, from, which, to, toName, want]) => {
      const b = boxes(from).find((x) => x.side === (which === "side"));
      if (!b) return [how, k, toName, "押すボタンがない", want];
      const hit = boxes(to).filter((x) => x.l < b.r && b.l < x.r && x.t < b.b && b.t < x.b).map((x) => x.text);
      const got = hit.length ? hit.join("、") : "なし";
      // No press may land on a button that starts or stops a run, unless the page changed by itself and the button is
      // the one the user meant to press (キャリブレーションを始める on a page that changed to another start).
      const bad = hit.some((x) => (x === C.start || x === C.stop) && (how === "press" || x !== b.text));
      return [how, k, toName, bad ? `${got}（試行が${hit.includes(C.stop) ? "止まる" : "始まる"}）` : got, want];
    });
    // The left end holds only the start button, and no button at the right end covers the start button's place, on
    // every page (calib.md 1.10, 12th version). Filled or outlined does not decide the end.
    const startAt = boxes({ status: "Needed", devices: ready }).find((x) => x.text === C.start);
    const sides = [["始める前", needed], ["やり直しが必要", recal], ["集めている", run0], ["保存中", saving],
      ["完了", { status: "Completed", devices: ready }], ["キャリブレーション済み", calibrated], ["やり直す前", before],
      ["失敗", failed], ["失敗（SpaceUnavailable）", { status: "Failed", reason: "SpaceUnavailable", devices: ready }],
      ["失敗（表にない理由）", { status: "Failed", reason: "TimedOut", devices: ready }],
      ["保存できなかった", { status: "Failed", reason: "SaveFailed", has: true, devices: ready }]].map(([k, v]) => {
      const bs = boxes(v);
      const where = bs.map((x) => `${x.text}（${x.side ? "右" : "左"}・${x.fill ? "塗り" : "枠線"}）`).join("、") || "なし";
      const clear = (x) => !(x.l < startAt.r && startAt.l < x.r && x.t < startAt.b && startAt.t < x.b);
      const ok = bs.every((x) => (x.text === C.start) === !x.side) && bs.filter((x) => x.side).every(clear);
      return [k, where, ok ? "OK" : "NG"];
    });
    // Whether the start button sits on the left end of every page that has it, where the first start has it.
    const retryStart = boxes({ status: "Calibrated", retry: true, devices: ready }).find((x) => x.text === C.start);
    places.push(["press", "やり直す前の「キャリブレーションを始める」の場所", "—", retryStart && startAt && retryStart.l === startAt.l && retryStart.t === startAt.t ? "始める前と同じ" : "違う", "始める前と同じ"]);
    // The filled 完了 is at least 240 wide (1.2).
    const finishW = Math.round(boxes({ status: "Completed", devices: ready })[0].r - boxes({ status: "Completed", devices: ready })[0].l);
    places.push(["press", "「完了」の幅", "—", finishW >= 240 ? "240 以上" : String(finishW), "240 以上"]);
    placeHost.remove();
    // The scripted run of the GIF (calib.md 4.2) by the rules of walkthrough.md 4.3.5 and 4.3.8: the view at some
    // times, against what the rules give. The run is started with the page's button (#746), so the flow chooses the
    // whole pair (walkthrough.md 4.3.2): none at 4.75 s (the controller has moved for 0.75 s since the press), the right
    // controller and tracker 2 at 5.0 s (1 s of moving samples, and the run's correlation is 0.8 or more), from the
    // lift, before the first counted sample; the dot stops at the last counted sample and is a ring 0.5 s later; the
    // hint comes 1.5 s after it; the progress stops at 98 and the next view is Saving (the first fit holds). Then the
    // same hands whose highest correlation is 0.79: 1 s of moving samples is there, but no pair is chosen, so nothing
    // counts, the hint is Apart from 1.5 s after the press, and the deadline gives Uncorrelated. Over the whole run, at
    // 10 frames a second: the most % a Collecting view shows, and whether countedMs ever goes down.
    const yes = (b) => (b ? "はい" : "いいえ");
    const runRows = [
      [null, 4.5, "Collecting", 0, false, 0, "", ""], [null, 4.75, "Collecting", 0, false, 0, "", ""],
      [null, 5.0, "Collecting", 0, false, 0, "", "R・2"],
      [null, 5.4, "Collecting", 0, false, 0, "", "R・2"], [null, 5.6, "Collecting", 1, true, 100, "", "R・2"],
      [null, 9.0, "Collecting", 43, true, 3500, "", "R・2"], [null, 9.4, "Collecting", 43, true, 3500, "", "R・2"],
      [null, 9.5, "Collecting", 43, false, 3500, "", "R・2"], [null, 10.4, "Collecting", 43, false, 3500, "", "R・2"],
      [null, 10.5, "Collecting", 43, false, 3500, "Small", "R・2"], [null, 13.6, "Collecting", 45, true, 3600, "", "R・2"],
      [null, 17.9, "Collecting", 98, true, 7900, "", "R・2"], [null, 18.0, "Saving", null, null, null, "", "R・2"],
      [0.79, 5.0, "Collecting", 0, false, 0, "", ""], [0.79, 5.5, "Collecting", 0, false, 0, "Apart", ""],
      [0.79, 9.0, "Collecting", 0, false, 0, "Apart", ""], [0.79, 24.0, "Failed(Uncorrelated)", null, null, null, "", ""],
    ].map(([r, t, ...want]) => {
      const v = r === null ? K.viewAt(t) : K.viewAt(t, { r });
      const st = v.status === "Failed" ? `Failed(${v.reason})` : v.status;
      // The pair as the chips it frames: the controller's index read back as its hand (none until it is chosen).
      const hand = (c) => (c === H.L ? "L" : c === H.R ? "R" : c == null ? "" : `#${c}`);
      const got = [st, v.progress ?? null, v.counting ?? null, v.countedMs ?? null, v.hint || "",
        v.pair ? [hand(v.pair.c), v.pair.t].filter((x) => x !== "").join("・") : ""];
      const show = (x) => [x[0], x[1] == null ? "—" : `${x[1]}%`, x[2] == null ? "—" : yes(x[2]), x[3] == null ? "—" : x[3], x[4] || "なし", x[5] || "なし"];
      return [r === null ? t.toFixed(2).replace(/0$/, "") : `${t.toFixed(1)}（相関 ${r}）`, show(want).join("、"), show(got).join("、")];
    });
    let peak = 0, prevMs = 0, drops = false;
    for (let i = 0; i <= 250; i++) {
      const v = K.viewAt(i / 10);
      if (v.status !== "Collecting") continue;
      peak = Math.max(peak, v.progress);
      if (v.countedMs < prevMs) drops = true;
      prevMs = v.countedMs;
    }
    const runSweep = { peak, drops };
    // No line, step or reason asks to turn the wrist or to change the direction (D-71).
    const all = [];
    const walk = (o) => (typeof o === "string" ? all.push(o.replace(/\|/g, "")) : typeof o === "function" ? all.push(o(true), o(false))
      : o && typeof o === "object" ? Object.values(o).forEach(walk) : null);
    walk(C);
    // "外向きにして" (how to hold a waiting tracker after the save, m1.md R3) is a way to hold it, not a turn.
    const turn = all.filter((w) => /手首|回して|回す|別の向き|いろいろな向き|向きを変え/.test(w));
    return { words, fit, rock, judged, beats, turn, runRows, runSweep, places, sides };
  });
  await browser.close();
  console.log("\n| 確かめたこと | 要る幅 | ある幅 | 結果 |");
  console.log("|---|---|---|---|");
  for (const [w, need, have] of out.fit) console.log(`| ${w} | ${need} | ${have} | ${need <= have ? "OK" : "NG"} |`);
  // Inside the chip (0..96 across, from 0 down) and above the state mark (70).
  const rockOK = ([, , , l, r, tp, b]) => l >= 0 && r <= 96 && tp >= 0 && b <= 70;
  console.log("\n| 揺れる絵 | つながり | 角度 | 左 | 右 | 上 | 下（70 まで） | 結果 |");
  console.log("|---|---|---|---|---|---|---|---|");
  for (const row of out.rock) console.log(`| ${row.join(" | ")} | ${rockOK(row) ? "OK" : "NG"} |`);
  console.log("\n| 状態 | 見出しの行数 | することの行数 | 文字の下の端（166 まで） |");
  console.log("|---|---|---|---|");
  for (const d of out.words) console.log(`| ${d.k} | ${d.h} | ${d.a} | ${d.bottom} |`);
  const deg = (a) => (a > 0 ? `＋${a}°` : a < 0 ? `−${-a}°` : "0°");
  const beatOK = ([, , , at, half, want]) => want.every((w, i) => at[i] === w && half[i] === w);
  console.log("\n| コマの間隔 | タイマーが動きはじめた時刻 | コマの時刻 | コマで描いた角度 | コマのあいだに描き直した角度 | 結果 |");
  console.log("|---|---|---|---|---|---|");
  for (const row of out.beats) {
    const [ms, from, ticks, at, half] = row;
    console.log(`| ${ms} ms | ${from.toFixed(2)} 秒 | ${ticks.map((t) => t.toFixed(2)).join("、")} | ${at.map(deg).join("、")} | ` +
      `${half.map(deg).join("、")} | ${beatOK(row) ? "OK" : "NG"} |`);
  }
  const what = { h: "見出し", a: "すること", btn: "ボタン", btnText: "左の端のボタンの名前", side: "右の端のボタン", mark: "画面の印", chips: "機器の列のカードの数", texts: "手順の段", push: "することの 1 行と手順の、押す指示", same: "ByButton と LaserOnly の画面", framed: "枠のカード",
    dim: "灰色のカード", dot: "八の字の点", on: "枠の段", pct: "%", bar: "棒", steps: "手順の段の数" };
  console.log("\n| 渡した値 | 見るもの | 期待 | 結果 | 判定 |");
  console.log("|---|---|---|---|---|");
  for (const [k, w, want, got] of out.judged) console.log(`| ${k} | ${what[w]} | ${want} | ${got} | ${want === got ? "OK" : "NG"} |`);
  const bad = out.fit.filter(([, need, have]) => need > have).map(([w]) => w)
    .concat(out.rock.filter((row) => !rockOK(row)).map(([k, s, a]) => `揺れる絵 ${k} ${s} ${a}`))
    .concat(out.words.filter((d) => d.bottom > 190 - 24).map((d) => d.k));
  console.error(bad.length ? "NG: " + bad.join(", ") : "all fit");
  console.log("\n| 画面 | ボタン（場所・塗り方） | 左の端は「キャリブレーションを始める」だけ |");
  console.log("|---|---|---|");
  for (const [k, where, ok] of out.sides) console.log(`| ${k} | ${where} | ${ok} |`);
  for (const [how, title] of [["press", "押して替わる画面"], ["auto", "押さずに替わる画面"]]) {
    console.log(`\n${title}\n\n| 押したボタン | 次の画面 | その場所にある、次の画面のボタン | 期待 | 判定 |`);
    console.log("|---|---|---|---|---|");
    for (const [h, k, toName, got, want] of out.places) if (h === how) console.log(`| ${k} | ${toName} | ${got} | ${want} | ${got === want ? "OK" : "NG"} |`);
  }
  console.log("\n| 動画の時刻（秒） | 期待（状態、%、数に入っている、counted_ms、知らせ、組） | 結果 | 判定 |");
  console.log("|---|---|---|---|");
  for (const [t, want, got] of out.runRows) console.log(`| ${t} | ${want} | ${got} | ${want === got ? "OK" : "NG"} |`);
  const sweepOK = out.runSweep.peak === 98 && !out.runSweep.drops;
  console.log(`\n動画の全コマ（1 秒に 10 コマ）: 集めているあいだの % の最大 ${out.runSweep.peak}（98 まで）、` +
    `counted_ms が減ったコマ ${out.runSweep.drops ? "あり" : "なし"}。${sweepOK ? "OK" : "NG"}`);
  console.log(`\n回すことを求める文言: ${out.turn.length ? out.turn.join("、") : "なし"}`);
  const failed = out.judged.filter(([, , want, got]) => want !== got).map(([k, w]) => `${k}（${what[w]}）`)
    .concat(out.places.filter(([, , , got, want]) => got !== want).map(([, k]) => `押した場所 ${k}`))
    .concat(out.sides.filter(([, , ok]) => ok !== "OK").map(([k]) => `ボタンの場所 ${k}`))
    .concat(out.runRows.filter(([, want, got]) => want !== got).map(([t]) => `動画の ${t} 秒`))
    .concat(sweepOK ? [] : ["動画の全コマ"])
    .concat(out.turn.map((w) => `回すことを求める文言「${w}」`))
    .concat(out.beats.filter((row) => !beatOK(row)).map(([ms, from]) => `揺れのコマ ${ms} ms、${from} 秒から`));
  console.error(failed.length ? "NG: " + failed.join(", ") : "all pass");
})();

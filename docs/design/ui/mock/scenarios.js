// Scenes of the main window, written in the shape of the display model (design 7.4, DisplayModel).
// map, calib: the tracker map and the space calibration under the dongle (m1.md 2.3): "ok", "wait", "fault" or "unknown".
// A scene that does not say has both "ok" (window.html).
// No guide (PRD W-10, D-46): `guide` is not used, and the line of the status panel is a notice,
// a problem on the side of the app, or "VIVE Hubを起動してください" (m1.md 2.3).
// The serial numbers are made-up examples in the shape of the design's examples (00XX0000A0001):
// no real serial number is in this repository.

(function () {
  "use strict";
  const X = window.OpenUTText;

  // A device row: { serial, tail, hub, link: "dongle"|"usb"|"none", battery: % | null, charging,
  //                 state: "ok"|"wait"|"fault"|null, fw, host }
  const dev = (o) => Object.assign({ link: "dongle", battery: null, charging: false, state: null, host: false, fw: "1.0.999.178" }, o);
  const S = (n) => `00XX0000A000${n}`;
  const lab = (d) => X.label(d);

  const t1 = dev({ serial: S(1), tail: "0001", hub: 2, battery: 82, state: "ok", host: true });
  const t2 = dev({ serial: S(2), tail: "0002", hub: 1, battery: 64, state: "wait" });
  const t3 = dev({ serial: S(3), tail: "0003", link: "none" });

  const scenes = {};

  scenes.a = {
    title: "待機中（同期中の台がある）",
    overall: "wait", line: null, faults: [], dongle: "on",
    devices: [t1, t2, t3],
  };
  // #583 (release.md 2.2): the same, and the second tracker runs a firmware that this version was not checked with.
  scenes.fw = Object.assign({}, scenes.a, { title: "待機中（確かめていないファームウェアの台がある）",
    devices: [t1, Object.assign({}, t2, { fw: "1.0.999.200" }), t3] });

  {
    const h = dev({ serial: S(1), tail: "0001", hub: 2, battery: 82, state: "fault", host: true });
    const n = X.notice("R1", "Raised", "", lab(h));
    scenes.b = {
      title: "異常（トラッキングが始まらない。★の台の電源を入れ直す）",
      overall: "fault", line: { fault: n }, faults: [n], dongle: "on",
      devices: [h, dev({ serial: S(2), tail: "0002", hub: 1, battery: 64, state: "wait" }),
                dev({ serial: S(3), tail: "0003", hub: 3, battery: 71, state: "wait" })],
    };
  }

  scenes.c = {
    title: "正常（5 台。1 台は USB で充電中）",
    overall: "ok", line: null, faults: [], dongle: "on",
    devices: [
      dev({ serial: S(1), tail: "0001", hub: 3, battery: 82, state: "ok" }),
      dev({ serial: S(2), tail: "0002", hub: 1, battery: 64, state: "ok", host: true }),
      dev({ serial: S(3), tail: "0003", hub: 2, battery: 100, state: "ok", link: "usb", charging: true }),
      dev({ serial: S(4), tail: "0004", hub: 5, battery: 47, state: "ok" }),
      dev({ serial: S(5), tail: "0005", hub: 4, battery: 9, state: "ok" }),
    ],
  };

  scenes.d = {
    title: "VIVE Hub が止まっている",
    overall: "wait", line: { hub: true }, faults: [], dongle: "unknown", map: "unknown", calib: "unknown",
    devices: [1, 2, 3].map((n) => dev({ serial: S(n), tail: `000${n}`, link: "none" })),
  };

  scenes.e = {
    title: "VIVE Hub のログが見つからない（フォルダーを選ぶ）",
    overall: "wait", line: { hub: true }, faults: [], dongle: "unknown", map: "unknown", calib: "unknown",
    devices: [], pickFolder: true,
  };

  scenes.f = {
    title: "灰色（最後に読めた値。VIVE Hub を起動し直す）",
    overall: "wait", line: { health: "Stalled" }, faults: [], dongle: "on",
    devices: [t1, t2, t3], greyed: true,
  };

  {
    const a = dev({ serial: S(1), tail: "0001", hub: 2, battery: 82, state: "ok", host: true });
    const b = dev({ serial: S(2), tail: "0002", hub: 1, battery: 64, state: "fault" });
    const c = dev({ serial: S(3), tail: "0003", link: "none", state: "fault" });
    const d = dev({ serial: S(4), tail: "0004", hub: 3, battery: 55, state: "ok" });
    const r4 = X.notice("R4", "Raised", lab(c), "");
    const r2 = X.notice("R2", "Raised", lab(b), lab(a));
    const ok = Object.assign(X.notice("R4", "Resolved", lab(d), ""), { resolved: true });
    scenes.g = {
      title: "異常が 2 つと、つながった台（案内の一覧）",
      overall: "fault", line: { fault: r4 }, faults: [ok, r2, r4], dongle: "on",
      devices: [a, b, c, d],
    };
  }

  // The picture for the README (brand.md 4): normal, three trackers tracking, the smallest window size.
  scenes.readme = {
    title: "README の画像（正常。3 台がトラッキング中）",
    overall: "ok", line: null, faults: [], dongle: "on",
    devices: [
      dev({ serial: S(1), tail: "0001", hub: 1, battery: 86, state: "ok", host: true }),
      dev({ serial: S(2), tail: "0002", hub: 2, battery: 72, state: "ok" }),
      dev({ serial: S(3), tail: "0003", hub: 3, battery: 64, state: "ok" }),
    ],
    size: [1000, 600],
  };

  // The row's unpair button under the pointer, with its tooltip (screens.md 3.2; #500).
  scenes.h = {
    title: "行の解除のボタン（screens.md 3.2）",
    overall: "ok", line: null, faults: [], dongle: "on",
    devices: scenes.c.devices, unpairHover: 2,
  };
  // The form for later, when a third operation is added to the row: open with ?s=v&act=menu (screens.md 3.2).
  scenes.v = {
    title: "行の操作が 3 つになったとき（screens.md 3.2）",
    overall: "ok", line: null, faults: [], dongle: "on",
    devices: scenes.c.devices, menuOpen: 2,
  };

  {
    // Minimum size, six trackers: five connected (tails of 5 characters, because two serials share "0001")
    // and one that is not. The sixth card is reached by scrolling.
    const T = (s, tail, o) => dev(Object.assign({ serial: s, tail }, o));
    const a = T("00XX0000A0001", "A0001", { hub: 4, battery: 100, state: "ok", link: "usb", charging: true });
    const b = T("00XX0000A0002", "A0002", { hub: 2, battery: 58, state: "fault", host: true });
    const c = T("00XX0000A0003", "A0003", { hub: 1, battery: null, state: "wait" });
    const d = T("00XX0000B0001", "B0001", { hub: 5, battery: 33, state: "wait" });
    const e = T("00XX0000B0002", "B0002", { hub: 3, battery: 76, state: "wait" });
    const f = T("00XX0000B0003", "B0003", { link: "none", fw: null });
    const n = X.notice("R1", "Escalated", "", lab(b));
    scenes.i = {
      title: "最小の大きさ（1000 × 600）、6 台",
      overall: "fault", line: { fault: n }, faults: [n], dongle: "on",
      devices: [a, b, c, d, e, f], size: [1000, 600],
    };
  }

  {
    // Minimum size, the longest tails (design 3.2, 4.4): two made-up serials of 32 characters that share their
    // last 31, so every tail is 32 characters (the tail has one length for every tracker; a shorter serial shows whole).
    // One is the host with R1, the other is not connected (no VIVE Hub number) with R4.
    const R = "7KWM3X9QH2VT8ND4ZR6BY0PC5FJ0001";
    const a = dev({ serial: "00XX0000A0003", tail: "00XX0000A0003", hub: 2, battery: 71, state: "ok" });
    const b = dev({ serial: "A" + R, tail: "A" + R, hub: 1, battery: 58, state: "fault", host: true });
    const c = dev({ serial: "B" + R, tail: "B" + R, link: "none", state: "fault" });
    const r1 = X.notice("R1", "Raised", "", lab(b));
    const r4 = X.notice("R4", "Raised", lab(c), "");
    scenes.j = {
      title: "最小の大きさ、末尾が 32 文字の 2 台",
      overall: "fault", line: { fault: r1 }, faults: [r4, r1], dongle: "on",
      devices: [a, b, c], size: [1000, 600],
    };
  }

  {
    // Minimum size, a serial of 32 characters with a short tail (4) and a firmware version of 32 characters
    // (digits and periods; design 4.4 takes up to 32). Both made up.
    const a = dev({ serial: "00XX0000A0001", tail: "0001", hub: 1, battery: 90, state: "ok", host: true });
    const b = dev({ serial: "Q2HN8XW4TB6RM0ZK3JD7VC5PL9FY1234", tail: "1234", hub: 3, battery: 64, state: "wait",
                    fw: "1234567.1234567.1234567.12345678" });
    const c = dev({ serial: "00XX0000A0002", tail: "0002", hub: 2, battery: 77, state: "ok" });
    scenes.k = {
      title: "最小の大きさ、32 文字のシリアル番号（末尾 4 文字）とバージョン",
      overall: "wait", line: null, faults: [], dongle: "on",
      devices: [a, c, b], size: [1000, 600],
    };
  }

  // Power (screens.md 3.1): the third row is going off (busy), the row that is not connected cannot be pressed.
  scenes.l = {
    title: "電源を切っているところ（1 台）",
    overall: "ok", line: null, faults: [], dongle: "on",
    devices: [
      dev({ serial: S(1), tail: "0001", hub: 2, battery: 82, state: "ok", host: true }),
      dev({ serial: S(2), tail: "0002", hub: 1, battery: 64, state: "ok" }),
      dev({ serial: S(3), tail: "0003", hub: 3, battery: 23, state: "ok" }),
      dev({ serial: S(4), tail: "0004", link: "none" }),
    ],
    pending: [2],
  };

  // Unpair (screens.md 3.2, #683 C9, #886): the unpair of the row that is not connected was pressed and its result is
  // not known yet. The row stays in the table with the busy mark in place of its unpair button (row_unpair_busy).
  scenes.ub = {
    title: "つながっていないトラッカーの解除の結果を待っているところ",
    overall: "ok", line: null, faults: [], dongle: "on",
    devices: scenes.l.devices,
    unpairPending: [3],
  };

  // No tracker map yet (m1.md 2.3, provisional): the trackers are connected but none tracks, and the calibration has to
  // be done after the setup. What the whole state is then is for the design to decide (m1.md 10.4); here it is "wait".
  scenes.m = {
    title: "トラッカーマップがない（セットアップの前）",
    overall: "wait", line: null, faults: [], dongle: "on", map: "fault", calib: "fault",
    devices: [
      dev({ serial: S(1), tail: "0001", hub: 2, battery: 82, state: "wait", host: true }),
      dev({ serial: S(2), tail: "0002", hub: 1, battery: 64, state: "wait" }),
      dev({ serial: S(3), tail: "0003", hub: 3, battery: 71, state: "wait" }),
    ],
  };

  // OpenUT's own calibration in SteamVR (m1.md 2.3; Calibrating, k6-setup.md 8.2, #680): the map is ready, the
  // calibration flow is collecting or saving.
  scenes.n = {
    title: "キャリブレーションをしているところ",
    overall: "ok", line: null, faults: [], dongle: "on", map: "ok", calib: "wait",
    devices: scenes.c.devices.slice(0, 3),
  };

  // OpenUT was started again while three trackers stayed connected (adopted: mvp-integrated.md 2.4.2). They track, but
  // they never tell their serial number, firmware or VIVE Hub number in this run, and no tracker shows the host star
  // (2.4.2 4). Their rows are drawn as any row with no serial (m1.md 2.5). Behind the dialog of setup-dlg-adopt.
  {
    const a = () => dev({ serial: "", tail: "", state: "ok", fw: null });
    scenes.o = {
      title: "起動の前からつながっていたトラッカー（3 台）",
      overall: "ok", line: null, faults: [], dongle: "on",
      devices: [a(), a(), a()],
    };
  }

  // Behind pair-g (screens.md 4.3; #500): 0001 connected (the host), a tracker kept from before OpenUT started (no
  // serial in this run, so its row has no unpair button), 0003 paired and off. The fourth slot is a record only: no row.
  scenes.w = {
    title: "ペアリングの枠の見え方（すべて）",
    overall: "ok", line: null, faults: [], dongle: "on",
    devices: [t1, dev({ serial: "", tail: "", battery: 76, state: "ok", fw: null }), t3],
  };

  // After the end of a session: すべてオフにする switched all three off (screens.md 3.7; #500). Behind exit-g: no tracker
  // can be switched off, so the window's × asks only whether to end or start again.
  scenes.ex = {
    title: "使い終えて、すべてオフにしたあと",
    overall: "wait", line: null, faults: [], dongle: "on",
    devices: [1, 2, 3].map((n) => dev({ serial: S(n), tail: `000${n}`, link: "none" })), allOffNone: true,
  };

  // Behind the pairing dialog right after a fourth tracker paired (screens.md 4.3): its row is added, still syncing.
  scenes.p = {
    title: "ペアリングの直後（4 台目）",
    overall: "wait", line: null, faults: [], dongle: "on",
    devices: [t1, t2, t3, dev({ serial: S(4), tail: "0004", hub: 3, battery: 90, state: "wait" })],
  };

  // Right after `openut run` starts, before any tracker connects (screens.md 4.3; #398 6): the table has no row,
  // because no tracker has told its serial number in this run. Behind the pairing dialog of pair-f.
  // allOffNone: "すべてオフにする" cannot be pressed with no tracker connected (screens.md 3.1).
  scenes.q = {
    title: "起動の直後（つながっているトラッカーがない）",
    overall: "wait", line: null, faults: [], dongle: "on",
    devices: [], allOffNone: true,
  };

  // No tracker has connected for k4.reconnect_hint_s (mvp-integrated.md 2.4.3, the first row): the advice takes the
  // line of the status panel (2.3). r: pairing is in range (1.2), so the advice names 新規ペアリング. s: it is not.
  scenes.r = {
    title: "つながらないときの案内（ペアリングが範囲にある）",
    overall: "wait", line: null, faults: [], dongle: "on", map: "unknown", calib: "unknown",
    devices: [], allOffNone: true, advice: "pair", size: [1000, 600],
  };
  scenes.s = Object.assign({}, scenes.r, { title: "つながらないときの案内（ペアリングが範囲にない）", advice: "reconnect" });

  // While no tracker is connected, after the wake of #499 (mvp-integrated.md 2.10.8; m1.md 2.3; #529). The rows of
  // the runtime have no VIVE Hub number (k4-tracking.md 9.2 4), so the names are "VIVE Ultimate Tracker".
  // wa: the wake woke the paired slots: power on first, no word of pairing (2.10.8 1). Right after the start, the table
  //     has no row: no tracker has told its serial number in this run (scene q).
  // wb: on the way: two of three trackers connected and syncing; the advice is gone with the first one.
  // wc: still none after k4.reconnect_hint_s: power on again, pairing as the later step (2.10.8 2).
  // wd: no slot holds a pairing record: the first pairing (2.10.8 4). we: the same when pairing is not in range.
  {
    const base = { overall: "wait", line: null, faults: [], dongle: "on", map: "unknown", calib: "unknown",
      devices: [], allOffNone: true, size: [1000, 600] };
    scenes.wa = Object.assign({}, base, { title: "待機中（ペアリング済みのトラッカーを待っている）", advice: "powerOn" });
    scenes.wb = Object.assign({}, base, { title: "つながる途中（3 台のうち 2 台）", allOffNone: false,
      devices: [dev({ serial: S(1), tail: "0001", battery: 82, state: "wait", host: true }),
                dev({ serial: S(2), tail: "0002", battery: 64, state: "wait" })] });
    scenes.wc = Object.assign({}, base, { title: "つながらないまま 30 秒たった", advice: "retry" });
    scenes.wd = Object.assign({}, base, { title: "ペアリング済みのトラッカーがない", advice: "firstPair" });
    scenes.we = Object.assign({}, base, { title: "ペアリング済みのトラッカーがない（この版ではペアリングが使えない）", advice: "firstPairHub", ops: "nopair" });

    // A client could not join the host's Wi-Fi after its retries (ClientWifiFailed; mvp-integrated.md 2.10.2 3).
    // wf: one client: its notice takes the line, its row is 異常, the whole is 異常 (m1.md 2.3).
    // wg: two clients: one notice each; the first takes the line, the other is a card of the list.
    const host = dev({ serial: S(1), tail: "0001", battery: 82, state: "ok", host: true });
    const c2 = (o) => dev(Object.assign({ serial: S(2), tail: "0002", battery: 64, state: "ok" }, o));
    const c3 = (o) => dev(Object.assign({ serial: S(3), tail: "0003", battery: 71, state: "ok" }, o));
    const f2 = X.clientWifi(X.label(c2())), f3 = X.clientWifi(X.label(c3()));
    scenes.wf = { title: "トラッカーがほかのトラッカーとつながらない", overall: "fault", line: { fault: f3 }, faults: [f3],
      dongle: "on", map: "ok", calib: "ok", devices: [host, c2(), c3({ state: "fault" })], size: [1000, 600] };
    scenes.wg = { title: "同じ（2 台）", overall: "fault", line: { fault: f2 }, faults: [f2, f3],
      dongle: "on", map: "ok", calib: "ok", devices: [host, c2({ state: "fault" }), c3({ state: "fault" })], size: [1000, 600] };
  }

  // A client cannot get the Wi-Fi details because the host is not known (mvp-integrated.md 2.4.2 3, 2.4.3 the second
  // row). Two trackers were connected before OpenUT started (no serial, no star: 2.4.2 4) and track; the third
  // connected in this run (no VIVE Hub number from the dongle) and waits. t: the advice takes the line.
  // u: a tracker that was connected before has gone (R4), so the notice takes the line and the advice is the last card.
  {
    const a = () => dev({ serial: "", tail: "", battery: 76, state: "ok", fw: null });
    const n = dev({ serial: S(3), tail: "0003", battery: 71, state: "wait" });
    scenes.t = {
      title: "起動の前からつながっていたトラッカーのせいで、トラッキングを始められない",
      overall: "wait", line: null, faults: [], dongle: "on", map: "ok", calib: "ok",
      devices: [a(), a(), n], advice: "unknownHost", size: [1000, 600],
    };
    const gone = dev({ serial: "", tail: "", link: "none", state: "fault", fw: null });
    const r4 = X.notice("R4", "Raised", X.label(gone), "");
    scenes.u = {
      title: "同じ（異常の案内があるとき。案内は一覧の最後）",
      overall: "fault", line: { fault: r4 }, faults: [r4], dongle: "on", map: "ok", calib: "ok",
      devices: [a(), n, gone], advice: "unknownHost", size: [1000, 600],
    };
  }

  // Quitting from the tray at the end of a session (screens.md 3.6; #466): three trackers on, the host is 0001.
  // x: before the choice. y: "電源を切って終了" was chosen; clients go first, so 0002 is off, 0003 and the host are
  // still being switched off (spinners). z: the end of the wait: 0002 went off, 0003 and the host did not; failed
  // lists them, in the order of the table, for the list in the dialog (3.6).
  {
    const h = (o) => dev(Object.assign({ serial: S(1), tail: "0001", hub: 2, battery: 58, state: "ok", host: true }, o));
    const b = (o) => dev(Object.assign({ serial: S(2), tail: "0002", hub: 1, battery: 41, state: "ok" }, o));
    const c = (o) => dev(Object.assign({ serial: S(3), tail: "0003", hub: 3, battery: 47, state: "ok" }, o));
    // Switched off: not connected, so no VIVE Hub number in the name (m1.md 2.5) and no battery.
    const off = { link: "none", state: null, battery: null, hub: null };
    scenes.x = {
      title: "使い終えるとき（3 台がつながっている）",
      overall: "ok", line: null, faults: [], dongle: "on",
      devices: [h(), b(), c()],
    };
    scenes.y = {
      title: "終了のときに電源を切っているところ",
      overall: "ok", line: null, faults: [], dongle: "on",
      devices: [h(), b(off), c()], pending: [0, 2], allOffBusy: true,
    };
    scenes.z = {
      title: "終了のときに、2 台の電源を切れなかった",
      overall: "ok", line: null, faults: [], dongle: "on",
      devices: [h(), b(off), c()], failed: [0, 2],
    };

    // Behind the pairing dialog of #521 (screens.md 4.2, 4.3): only the trackers connected through the dongle are shown
    // in the dialog, left-aligned; the table keeps every row. p1: one connected, two paired and switched off (their rows
    // are 未接続; the dialog does not show them). p4: right after a fourth tracker connected (its row is still syncing).
    // p5: five connected through the dongle: no room for another.
    const d = (n, o) => dev(Object.assign({ serial: S(n), tail: `000${n}`, hub: n, battery: 60 + n * 5, state: "ok" }, o));
    scenes.p1 = {
      title: "ペアリング（1 台がつながっている。2 台は電源が切れている）",
      overall: "ok", line: null, faults: [], dongle: "on",
      devices: [h(), b(off), c(off)],
    };
    scenes.p4 = {
      title: "ペアリングの直後（4 台目）",
      overall: "wait", line: null, faults: [], dongle: "on",
      devices: [h(), b(), c(), d(4, { hub: 4, battery: 90, state: "wait" })],
    };
    // p3o: three connected; the fourth (0004) is paired and switched off, and one more slot holds a record whose tracker
    // was not seen in this run (no row). No free slot: the dialog lists the two records to unpair (screens.md 4.3).
    scenes.p3o = {
      title: "ペアリング（3 台がつながっていて、空きがない）",
      overall: "ok", line: null, faults: [], dongle: "on",
      devices: [h(), b(), c(), d(4, Object.assign({}, off))],
    };
    scenes.p5 = {
      title: "ペアリング（5 台がつながっている）",
      overall: "ok", line: null, faults: [], dongle: "on",
      devices: [h(), b(), c(), d(4), d(5)],
    };
    // p2r: the dialog was opened with 0001, 0003 and 0004 connected; then 0002, switched on again, connected (its row
    // is still syncing). The table keeps the order of the serials; the dialog adds its card at the right end (4.3).
    scenes.p2r = {
      title: "ペアリング（開いたあとに、電源を入れ直した 0002 がつながった）",
      overall: "wait", line: null, faults: [], dongle: "on",
      devices: [h(), b({ state: "wait", battery: 90 }), c(), d(4)],
    };
  }

  // The advice under a row (m1.md 2.5 "行の案内"; #648; mvp-integrated.md 2.12.2 2, 2.12.4 (3)). The integrated run:
  // the rows have no VIVE Hub number. hint: "identify" | "standby" | "loss" (lostS: seconds since the pose was lost).
  // ha: a tracker connected 20 s ago and has not told its identity (IdentifyStalled): no serial yet, 準備中 and the band.
  // hb: a client lost its position 3 minutes 20 seconds ago (more than k4.loss_hint_s): 同期中 and the band with the length.
  // hc: a client went to standby (p83:0:11) and its connection ended: dark pictogram, crescent, スタンバイ, the band.
  //     The whole stays 正常 (the two others track): standby is not a fault (2.12.4 (3) 2).
  // hd: side by side, with a tracker that is switched off and one on its way (同期中, no band yet): what tells them apart.
  // he: right after the start, the only tracker that is connected has not told its identity (準備中): its power button
  //     and "すべてオフにする" cannot be pressed, as there is no tracker that can be switched off (#649).
  // fresh: a connection whose identity has not come (identifying; k4-tracking.md 2.2): no serial, and its power button
  //     cannot be pressed (#649; settings-power.md 4.9). A tracker kept from before the start (Attached) is not one.
  {
    const host = dev({ serial: S(1), tail: "0001", battery: 82, state: "ok", host: true });
    const two = (o) => dev(Object.assign({ serial: S(2), tail: "0002", battery: 64, state: "ok" }, o));
    const three = (o) => dev(Object.assign({ serial: S(3), tail: "0003", battery: 71, state: "ok" }, o));
    const fresh = (o) => dev(Object.assign({ serial: "", tail: "", battery: null, state: "wait", fw: null, identifying: true }, o));
    const base = { line: null, faults: [], dongle: "on", map: "ok", calib: "ok", size: [1000, 600] };
    scenes.ha = Object.assign({}, base, { title: "名乗りが 20 秒届かないトラッカー（準備中）", overall: "wait",
      devices: [host, two(), fresh({ hint: "identify" })] });
    scenes.hb = Object.assign({}, base, { title: "位置を見失って 3 分たったトラッカー", overall: "wait",
      devices: [host, two({ state: "wait", hint: "loss", lostS: 200 }), three()] });
    scenes.hc = Object.assign({}, base, { title: "スタンバイに入ったトラッカー", overall: "ok",
      devices: [host, two(), three({ link: "none", state: null, battery: null, hint: "standby" })] });
    scenes.hd = Object.assign({}, base, { title: "スタンバイ、電源オフ、つながる途中、準備中、位置を見失っている", overall: "wait",
      size: [1120, 760],
      devices: [host, two({ state: "wait", hint: "loss", lostS: 760 }),
        three({ link: "none", state: null, battery: null, hint: "standby" }),
        dev({ serial: S(4), tail: "0004", link: "none" }),
        fresh({}), fresh({ hint: "identify" })] });
    scenes.he = Object.assign({}, base, { title: "名乗りが届いていないトラッカーだけがつながっている", overall: "wait",
      allOffNone: true, devices: [fresh({ hint: "identify" })] });
    // #1034 (m1.md 2.5; D-342): the estimate is on and 0002 lost tracking. ef: 20 s ago (before k4.loss_hint_s): the
    // state column says 位置を推定中, no band yet. eg: 3 minutes 20 seconds ago: the same word, and the band of the loss.
    // eh: 0002 is estimated, 0003 lost tracking too but cannot be estimated (no usable model yet, loss-estimation.md
    // 5.7): it stays 同期中, as it does today.
    scenes.ef = Object.assign({}, base, { title: "位置を推定しているトラッカー（20 秒）", overall: "wait",
      devices: [host, two({ state: "wait", estimating: true }), three()] });
    scenes.eg = Object.assign({}, base, { title: "位置を推定しているトラッカー（3 分）", overall: "wait",
      devices: [host, two({ state: "wait", estimating: true, hint: "loss", lostS: 200 }), three()] });
    scenes.eh = Object.assign({}, base, { title: "推定しているトラッカーと、推定できないトラッカー", overall: "wait",
      devices: [host, two({ state: "wait", estimating: true }), three({ state: "wait" })] });
  }

  window.OpenUTScenes = scenes;
  // The two made-up serials of scene j, for vr.html and fit.js.
  window.OpenUTLong32 = ["A7KWM3X9QH2VT8ND4ZR6BY0PC5FJ0001", "B7KWM3X9QH2VT8ND4ZR6BY0PC5FJ0001"];
})();

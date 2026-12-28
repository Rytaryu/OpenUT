// Wording of the 6th version (docs/design/ui/m1.md, chapter 3), for the mockups and for mock/fit.js.
// "|" marks a place where a line may break, "\n" a new line after "。" (section 5.4, wrap.js).
// The app keeps the same strings in openut_core::text.

(function () {
  "use strict";

  // Tracker label (design 3.2), written without the word "ホスト" (PM, 2026-11-28): "トラッカー{N}（…{tail}）",
  // "トラッカー（…{tail}）", and, when neither the number nor the tail is known, "★マークのトラッカー" for the host
  // (VIVE Hub marks the host with a star) or "トラッカー".
  function label(d) {
    if (!d.tail) return d.host ? "★マークのトラッカー" : "トラッカー";
    return (d.hub ? `トラッカー${d.hub}` : "トラッカー") + `（…${d.tail}）`;
  }

  // Name in the first column of the table (3.3): the model name, as VIVE Hub writes it, and the number of VIVE Hub
  // when it is known ("VIVE Ultimate Tracker 2"). The tail is not in the name: it is the bold end of the serial.
  const rowName = (hub) => (hub ? `VIVE Ultimate Tracker ${hub}` : "VIVE Ultimate Tracker");

  // R5: the wait in seconds, written without rounding (3.3).
  function span(s) {
    const h = Math.floor(s / 3600), m = Math.floor((s % 3600) / 60), x = s % 60;
    return (h ? `${h}時間` : "") + (m ? `${m}分` : "") + (x || !s ? `${x}秒` : "");
  }

  // Notices (design 7.1). T, H: labels. more: n of "（ほか{n}件）" (0 = none).
  function notice(rule, stage, T, H, opts) {
    const o = opts || {};
    const more = o.more ? `|（ほか${o.more}件）` : "";
    // A label may break before its "（" (5.4), so a long tail does not break inside the brackets.
    T = (T || "").replace("（", "|（");
    H = (H || "").replace("（", "|（");
    const R1A = `${H}の|電源だけを|入れ直してください`;
    const t = {
      "R1 Raised": [`トラッキングが|始まりません${more}`, R1A],
      "R1 Escalated": [`まだ|トラッキングが|始まりません${more}`, R1A],
      "R1 Resolved": [`トラッキングが|始まりました${more}`, null],
      "R2 Raised": [`${T}の|準備に|時間が|かかっています${more}`, `${H}の|近くに|置いて、|待ってください`],
      // R3: the meaning of the VIVE Hub notice (camera facing out, held in front of the chest). PM, 2026-11-28 23:01.
      "R3 Raised": [`${T}の|トラッキングが|始まりません${more}`, `カメラを|外向きにして、|胸の前に|持ってください`],
      "R4 Raised": [`${T}の|接続が|切れました${more}`, `電源が|入っているか|確かめてください`],
      // Only in the list of the main window's status bar, for 30 seconds: not pushed (design 7.1, m1.md 2.3).
      "R4 Resolved": [`${T}が|つながりました${more}`, null],
      "R5 Raised": [`${T}の|トラッキングが|${span(o.wait || 60)}以上|止まっています${more}`, `カメラが|隠れていないか、|周りが|暗くないかを|確認してください`],
    }[`${rule} ${stage}`];
    return { headline: t[0], action: t[1] };
  }

  // The one line of the status bar when VIVE Hub is not running or its logs are not found (design 7.4, G1).
  const hubLine = "VIVE Hubを|起動してください";

  // Advice while no tracker is connected, or when trackers connected before OpenUT started keep a client from starting
  // (mvp-integrated.md 2.4.3, 2.10.8; m1.md 2.3, 3.2; #529). A headline and an action, like a notice. Shown only:
  // nothing is sent. Which one is shown is in the table of m1.md 2.3.
  // powerOn: no tracker yet, and the wake of this run woke the paired slots or had none to wake: power on first, with
  //   no word of pairing (2.10.8 1).
  // retry: still none after k4.reconnect_hint_s: power on again, and pairing only as the later step (2.10.8 2). The
  //   pairing dialog shows the long press itself (screens.md 4.2), so the advice only says to open it. The headline
  //   names the trackers, so the action does not (it then fits one card of the list, m1.md 2.8).
  // pair: the wake could not run (2.10.8 3): the advice of #410, pairing first. Unchanged.
  // reconnect: retry and pair when pairing is not in range (mvp-integrated.md 1.2, 2.4.3). Unchanged.
  // firstPair: no slot holds a pairing record (2.10.8 4). firstPairHub: the same when this build cannot pair (release
  //   design 1.3; release.md 6.1, #583): pair with VIVE Hub, then start OpenUT again. It replaces firstPairTry (#529),
  //   which said to start with --try MVP (gone, D-227).
  // unknownHost: the second row of 2.4.3. Unchanged.
  const advice = {
    powerOn: { headline: "ペアリング済みの|トラッカーを|待っています", action: "使う|トラッカーの|電源を|入れてください" },
    retry: { headline: "トラッカーが|つながっていません", action: "電源を|入れ直してください。\nそれでも|つながらないときは、|新規ペアリングを|開いてください" },
    pair: { headline: "トラッカーが|つながっていません", action: "新規ペアリングを|開いてから、|トラッカーの|電源ボタンを2秒長押ししてください" },
    reconnect: { headline: "トラッカーが|つながっていません", action: "トラッカーの|電源を|入れ直してください" },
    firstPair: { headline: "ペアリング済みの|トラッカーが|ありません", action: "新規ペアリングを|開いてから、|トラッカーの|電源ボタンを2秒長押ししてください" },
    firstPairHub: { headline: "ペアリング済みの|トラッカーが|ありません", action: "VIVE Hubで|ペアリングしてから、|OpenUTを|起動し直してください" },
    unknownHost: { headline: "OpenUTの|起動前に|つながった|トラッカーが|あります", action: "すべての|トラッカーの|電源を|入れ直してください" },
  };

  // A client that could not join the host's Wi-Fi after its retries (mvp-integrated.md 2.10.2 3, ClientWifiFailed;
  // m1.md 2.3, 3.1; #529). One notice per tracker. The word "ホスト" is not used (1.3): the trackers link with each
  // other, which is what the user can picture. The action does not repeat {T} (10.14): the headline names one tracker.
  function clientWifi(T) {
    T = (T || "").replace("（", "|（");
    return { headline: `${T}が|ほかの|トラッカーと|つながりません`, action: "電源を|入れ直してください" };
  }

  // Problems on the side of the app (design 7.4): the line only.
  const health = {
    Unreadable: "OpenUTを|再起動してください",
    Stalled: "VIVE Hubを|再起動してください",
    FormatMismatch: "OpenUTを|新しい|バージョンに|してください",
  };

  // The word in the state column of a tracker row (2.5): one word for the connection and the state together, in the words of
  // VIVE Hub where known (provisional, to be checked by the owner: m1.md 8.1).
  // #648 (m1.md 2.5): 電源オフ (#703, copy.md; was スタンバイ) for a tracker that went to standby, until it connects again;
  // 準備中 for a tracker whose identity has not come for k4.identify_hint_ms (mvp-integrated.md 2.12.2 2, 2.12.4 (3)).
  function cardWord(d) {
    if (d.hint === "standby") return "電源オフ";
    if (d.link === "none") return "未接続";
    if (d.state === "fault") return "異常";
    if (d.hint === "identify") return "準備中";
    // #1034 (m1.md 2.5; D-342, PRD 4.1 C-8): the estimate is on, the tracker has lost tracking and its position is
    // being estimated (moved with the body). Same mark and colour as 同期中 (a waiting state); the word says why.
    if (d.state === "wait" && d.estimating) return "位置を推定中";
    if (d.state === "wait") return "同期中";
    return d.link === "usb" ? "USB接続" : "接続済み";
  }

  // The length of a loss on a row (m1.md 2.5, 3.2; #648): whole minutes, rounded down, shown from k4.loss_hint_s
  // (60 s). 60-119 s → "1分"; 3600 s → "1時間"; 3725 s → "1時間2分". Units that are 0 are left out.
  function lossSpan(s) {
    const m = Math.floor(s / 60), h = Math.floor(m / 60), r = m % 60;
    return (h ? `${h}時間` : "") + (r || !h ? `${r}分` : "");
  }

  // The advice under a row (m1.md 2.5 "行の案内"; #648). One band per row at most; the first that applies:
  // standby, identify, loss. lead: the bold part (or none); action: what to do, one sentence. Nothing is pushed.
  // identify: the identity has not come for k4.identify_hint_ms (mvp-integrated.md 2.12.2 2). The state word says
  //   準備中, so the action names it: wait, and power it again if the word stays.
  // standby: p83:0:11 came (2.12.4 (3) 1). The tracker switched itself off: switch it on (#701: a short press reconnects).
  // Both name the tracker's own power button (#649; settings-power.md 4.9): the row's power button only switches a
  //   tracker off, and on a row of 準備中 it cannot be pressed at all.
  // loss: the pose has been lost for k4.loss_hint_s or longer (2.12.4 (3) 4). The words of R5 for the length and, since
  //   #703 (D-275 (4)), for the action too: a check that holds for every kind of loss the PC cannot tell apart.
  function rowHint(d) {
    if (d.hint === "standby") return { lead: null, action: "トラッカーの|電源ボタンを|押して、|電源を|入れてください" };
    if (d.hint === "identify") return { lead: null, action: "しばらく|待っても|準備中の|ままなら、|トラッカーの|電源ボタンで|入れ直してください" };
    if (d.hint === "loss") return { lead: `トラッキングが|${lossSpan(d.lostS)}|止まっています`, action: "カメラが|隠れていないか、|周りが|暗くないかを|確認してください" };
    return null;
  }

  // How many trackers are tracking now, over the rows of the table (2.5). VIVE Hub writes it the same way.
  const tracking = (a, b) => `現在トラッキング中：${a} / ${b}`;

  const words = {
    overall: { ok: "正常", wait: "待機中", fault: "異常" },
    dongle: { on: "接続済み", off: "未接続", unknown: "—" },
    unknown: "—",
    dongleName: "ドングル",
    // The tracker map and the space calibration (m1.md 2.3, owner's reply on #106), under the dongle in the status panel, as
    // VIVE Hub shows them in its overview panel. The words for "ready" are VIVE Hub's (準備完了, 校正完了); the others are
    // provisional (m1.md 8.1, 10.4). Keyed by the mark: ok, wait (in progress), fault (the user has to do it).
    space: {
      map: { name: "トラッカーマップ", ok: "準備完了", wait: "作成中", fault: "未作成" },
      calib: { name: "キャリブレーション", ok: "校正完了", wait: "校正中", fault: "必要" },
    },
    // The two operations (2.4), in the words of VIVE Hub: the row's name and its button.
    ops: {
      pair: { name: "トラッカーのペアリング", button: "新規ペアリング" },
      setup: { name: "トラッカーのセットアップ", button: "設定の開始" },
    },
    // Column headers of the tracker table (2.5). "PCトラッカー", "状態", "ファームウェア", "アクション" are VIVE Hub's.
    cols: { tracker: "PCトラッカー", state: "状態", battery: "バッテリー", firmware: "ファームウェア", actions: "アクション" },
    allOff: "すべてオフにする",
    powerOff: "電源を切る",
    // The row's unpair button (screens.md 3.2, #500): pressed once, it unpairs, with no confirmation (owner, #106).
    // Its name is the tooltip and the name for screen readers; the same words as the slot's button in the pairing dialog.
    unpair: "ペアリングを解除",
    // The row's menu comes back only when a third operation is added to the row (screens.md 3.2): then it holds the
    // operations that are not the power and the unpair buttons. menu.example is a placeholder for the mockup of that
    // form only (window.html?act=menu); it is not an operation of OpenUT.
    menuLabel: "その他の操作",
    menu: { unpair: "ペアリングを解除", example: "トラッカーの入れ直しの手順" },
    settings: "設定",
    pickFolder: "フォルダーを選ぶ",
    // The strip of the main window (m1.md 2.1.1; #521): the names of its three buttons, shown as tooltips and read by screen
    // readers. The × ends OpenUT, so it is named with the word of the exit dialog's button (and of the tray menu
    // until #732), not Windows' "閉じる".
    frame: { minimize: "最小化", maximize: "最大化", restore: "元に戻す", close: "終了" },
    // The settings screen goes back to the main view with this button at the left of its title (screens.md 2.2; #521).
    back: "戻る",
    // The tray menu was removed with the tray (#732; D-279; screens.md 3.6). These two words are kept only for
    // exit-options.html, the comparison of #521 (exit-options.png), which drew the tray menu of that time.
    trayOpen: "OpenUTを開く",
    trayQuit: "終了",
    // The one line under the status panel when the pairing admission could not be closed (#732; copy.md 1;
    // design k5-pairing.md 2.4). Shown only while 新規ペアリング can be pressed. It names the two buttons to press:
    // 新規ペアリング in the operation row, then これで完了です in the pairing dialog (its default button), which closes
    // the admission again. The owner rejected the first words (#754): the admission is an internal word, and
    // "閉じてください" did not say what to close.
    pairCloseFailed: "ペアリングを完了できませんでした。新規ペアリングを開いて、「これで完了です」を押してください",

    // Settings (screens.md, chapter 2).
    set: {
      title: "設定",
      close: "閉じる",
      // The side bar (release.md 3.1; #583): SteamVR is added between 全般 and 問題の報告, and 問題の報告 is shown in the
      // integrated run (design release.md 2.6, 5.4). The log monitor (--log-watch) shows 全般 and バージョン情報 only.
      nav: { general: "全般", steamvr: "SteamVR", report: "問題の報告", about: "バージョン情報" },
      // The language of the screen (languages.md 1; localization.md 4; #1179). The other choices are the names of the
      // languages, as pictures (icons/lang-*.png). languageFailed: the font of the chosen language could not be loaded,
      // so the screen and the setting stay as they were.
      language: "言語",
      languageAuto: "自動（Windowsの表示言語）",
      languageFailed: "フォントを読み込めないため、言語を変更できませんでした",
      autostart: "Windowsの起動時にOpenUTを起動する",
      notifyVr: "VRの中に通知を表示する",
      notifyDesktop: "デスクトップに通知を表示する",
      freq: "電源周波数",
      freqs: ["50Hz", "60Hz"],
      // The switch of the position estimate while a tracker has lost tracking (loss-estimation.md 9.2; #1034).
      // On (default): while tracking has stopped, the position follows the body. Off: the position stays where tracking
      // stopped (R-5, as before). No sound and no notice either way (D-342): the row says 位置を推定中 (cardWord).
      // The switch label is owner-specified (D-361); its behavior and placement stay unchanged.
      estimate: "トラッキング喪失時にトラッカー位置を推定する",
      // The switch of the voice guide of the tracker setup (setup-voice.md 6; #1284). The name starts with the words of
      // the operation in the main window (トラッカーのセットアップ). Off: the effect sounds stay.
      setupVoice: "トラッカーのセットアップを音声で案内する",
      on: "オン",
      off: "オフ",
      app: "OpenUT",
      // 使い方 is renamed ヘルプ (release.md 3.5; RELEASE.md 6). It opens docs/guide/ of this version's tag (release), or of
      // main (development build). The trial mark "（試し用）" is gone with the trial build (D-227).
      docs: { name: "ヘルプ", button: "GitHubで開く" },
      // The licences ship as a folder next to openut.exe; the button opens it in Explorer (D-97, settings-power.md 2.6).
      license: { name: "ライセンス", button: "フォルダーを開く" },
      // One line under a row (screens.md 2.7), with a state mark: what to do, or what did not work.
      // freqPending: some connected tracker still runs at the old frequency (settings-power.md 3.3).
      // saveFailed: the change was not saved and the row is back to the saved value (settings-power.md 2.2, 2.3).
      // licenseMissing: the licenses folder is not next to openut.exe (settings-power.md 2.6).
      // licenseCannotOpen: the folder may be there, but Explorer could not be started or the folder could not be read
      // (settings-power.md 2.6, #269). Same verb as the button, so the line answers the press.
      freqPending: "トラッカーの電源を入れ直すと切り替わります",
      saveFailed: "設定を保存できませんでした",
      licenseMissing: "ライセンスのファイルが見つかりません",
      licenseCannotOpen: "ライセンスのフォルダーを開けませんでした",
    },

    // Dialogs over the main window (screens.md 3.4): why an operation did not start. One line to say what to do, as everywhere.
    // Unpairing has no confirmation (owner's reply on #106): it starts when the entry is pressed (screens.md 3.2).
    dlg: {
      hub: { title: "VIVE Hubが起動しています", body: "VIVE Hubを終了してから、やり直してください", ok: "閉じる" },
      dongle: { title: "ドングルが接続されていません", body: "ドングルをPCに接続してから、やり直してください", ok: "閉じる" },
      // The trial build was started without the --try name the operation needs (k5-pairing.md 5, settings-power.md 4.8).
      // Shown with K5 (pairing, unpairing); trialFor() gives the other names (K6 setup, W14 power).
      trial: { title: "--try K5を付けずに起動しています", body: "openut run --try K5で起動し直してください", ok: "閉じる" },
      // The safety stop closed the send gate for the rest of this run (k4-tracking.md 4; #398, #401). No operation that
      // sends can start until OpenUT is started again, so the line says to restart, not to retry. The title gives the
      // reason in the user's words and the state that holds now ("止めています"), the same tail for both reasons.
      // stopHub: the stop reason is HubAppeared, or the VIVE Hub server is running now (screens.md 3.4).
      stopHub: { title: "VIVE Hubが起動したので、操作を止めています", body: "VIVE Hubを終了してから、OpenUTを再起動してください", ok: "閉じる" },
      // stopData: the stop reason is CaptureOverflow (OpenUT could not take every report the dongle sent).
      stopData: { title: "ドングルとの通信に問題が起きたので、操作を止めています", body: "OpenUTを再起動してください", ok: "閉じる" },
      // stopDongle: the stop reason is DongleRemoved, and the VIVE Hub server is not running now (mvp-integrated.md 1.5, 2;
      // #420). Reconnecting the dongle does not lift the stop, so the line says to connect it and then start OpenUT again,
      // in that order. "接続し、" and not "接続してから、" (the form of stopHub's line): that one needs 415 of the 392.
      stopDongle: { title: "ドングルが外れたので、操作を止めています", body: "ドングルをPCに接続し、OpenUTを再起動してください", ok: "閉じる" },
      // Another operation is running (mvp-integrated.md 1.4, 1.5, 5; #420). It ends by itself or by the user, and then
      // the press works, so the line ends with "やり直してください" like hub and dongle. The verb is intransitive
      // ("終わってから"): the pairing reason is mostly met right after the dialog was closed (Closing, k5-pairing.md 2.1),
      // when there is nothing left for the user to end.
      busyPair: { title: "ペアリングの途中です", body: "ペアリングが終わってから、やり直してください", ok: "閉じる" },
      busySetup: { title: "セットアップの途中です", body: "セットアップが終わってから、やり直してください", ok: "閉じる" },
      // A tracker is being switched off (Busy, settings-power.md 4.3). Its row shows the spinner (screens.md 3.1).
      busyPower: { title: "トラッカーの電源を切っています", body: "電源が切れてから、やり直してください", ok: "閉じる" },
      busyUnpair: { title: "ペアリングを解除しています", body: "解除が終わってから、やり直してください", ok: "閉じる" },
    },
    trialFor: (name) => ({ title: `--try ${name}を付けずに起動しています`, body: `openut run --try ${name}で起動し直してください`, ok: "閉じる" }),

    // Pairing (screens.md, chapter 4). Two steps on the tracker; the screen shows the result in the slots.
    pair: {
      title: "トラッカーのペアリング",
      steps: ["電源ボタンを押して、電源を入れてください", "電源ボタンを2秒長押ししてください"],
      // No free slot (#521; design mvp-integrated.md 2.11.6 4). full: some slot holds the record of a tracker that is not
      // connected; the list under these lines unpairs them one by one. fullFive: five trackers are connected.
      // copy.md (#703): both say the number the user can see, and what to do (the cards and the list unpair them).
      full: ["ペアリングできるのは5台までです", "使わないトラッカーのペアリングを解除してください"],
      fullFive: ["ペアリングできるのは5台までです", "使わないトラッカーのペアリングを解除してください"],
      // The dongle stopped taking new trackers after pair.open_max_s (k5-pairing.md 2.1; design 2.11.6 3).
      ended: ["ペアリングの受付が終わりました", "もう一度ペアリングするには、閉じてから開き直してください"],
      // While unpairing is not in the default build (3.5, provisional): the slots have no remove button.
      fullNoRemove: ["空きがありません", "VIVE Hubで、使わないトラッカーのペアリングを解除してください"],
      remove: "ペアリングを解除",
      done: "これで完了です",
      // An unpair pressed in this dialog did not go through (TrackerChanged, UnpairFailed; k5-pairing.md 4.1; #683 C8):
      // the line of the main window, shown at the foot of the dialog while it is open (screens.md 4.2).
      unpairFailed: "ペアリングを解除できませんでした。もう一度押してください",
    },

    // Quitting from the tray while trackers are connected (screens.md 3.6; mvp-integrated.md 2.9.4.4; #466).
    // The title says why the user is asked: the trackers are still on, so "電源" in the buttons is theirs, not the PC's.
    // No line under it: the two buttons name what each does. "電源を切って" says that quitting this way switches the
    // trackers off; "OpenUTを" says that only OpenUT starts again (not the PC, not the trackers).
    exit: {
      title: "トラッカーの電源が入っています",
      cancel: "キャンセル",
      restart: "OpenUTを再起動",
      off: "電源を切って終了",
      // The window's × of the integrated app when no tracker can be switched off (screens.md 3.7; #500, D-195): the
      // same three places, the filled one on the right ends OpenUT and sends nothing more. The × gives no choice of its
      // own, so the dialog shows the other way to end (restart) next to quitting.
      quitTitle: "OpenUTを終了しますか？",
      quit: "終了",
      // While TC-41 goes out (settings-power.md 4.3): the same words as the busy dialog of 3.4 (words.dlg.busyPower).
      offing: "トラッカーの電源を切っています",
      // Some trackers did not go off: n of them, listed by their labels (label()) between the title and the line, so
      // the dialog itself says which ones (the table behind the scrim is not read). The line is the one of a single
      // power-off that did not take (3.3).
      failed: (n) => ({ title: `${n}台のトラッカーの電源を切れませんでした`, body: "トラッカーの電源ボタンで切ってください", ok: "終了" }),
      // OpenUT could not start again (mvp-integrated.md 2.9.4.4 (8)). The main window is closed by then, so this is a
      // message box of Windows (rfd::MessageDialog, level Error, caption "OpenUT", like the start failure of the log
      // monitor in src/main.rs), its lines joined with "\n": head, then the reason, then again.
      restartFailed: {
        caption: "OpenUT",
        head: "OpenUTを再起動できませんでした",
        again: "OpenUTをもう一度起動してください",
        // (6) 3 ran out of time (run.restart_close_ms): the old OpenUT could not close the dongle and the rest.
        close: "ドングルとの接続を閉じられませんでした",
        // The new OpenUT could not be started: the kind of the error of Windows, short (std::io::ErrorKind).
        notFound: "OpenUTの実行ファイルが見つかりません",
        denied: "OpenUTの実行ファイルへのアクセスが拒否されました",
        code: (c) => `エラーコード ${c}`,
      },
    },

    // A power-off that did not take (screens.md 3.3, provisional): shown in the list of notices of the main window.
    powerFail: (t) => ({ headline: `${t}の|電源を|切れませんでした`, action: "トラッカーの|電源ボタンで|切ってください" }),

    // A notice for the main window's list when calibration is needed (notify.md 1.2, provisional: the design decides).
    calibNotice: { headline: "キャリブレーションが|必要です", action: "SteamVRの|ダッシュボードで、|OpenUTを|開いてください" },

    // Setup, the making of the tracker map (setup.md, chapter 6; design k6-setup.md, chapter 7).
    // One line says what to do now (30 Bold). A hint replaces nothing: it is added under that line while it holds.
    setup: {
      title: "トラッカーのセットアップ",
      // The six steps of the design (7.1), short enough for one row at the minimum size (setup.md 3.2).
      steps: ["トラッカーを選ぶ", "静止させる", "中心を決める", "低い位置", "高い位置", "結果と保存"],
      identify: "緑に|点滅している|トラッカーを|1つ|持って、|電源ボタンを|押してください",
      identifyNote: "ボタンを|押すと、|いまの|トラッカーマップは|消えます",
      // What the user holds and points is "トラッカー" (D-215, #559). Which face goes to the computer is shown by the
      // picture (the dashed line from the tracker to the screen). "カメラ" is written, as "トラッカーのカメラ", only where
      // the sentence is about what the camera sees (hint.room, failNext.noPose).
      starting: "トラッカーを|コンピューターに|向けて、|動かさずに|持ってください",
      // Step 3 says one thing in the big line: where, then the press. The line may break only after "、", so the place and
      // the action land on lines of their own (2 lines at the minimum size). How to hold the tracker is the line under it
      // (centerNote, the 22 line of "next") and the picture (120cm以上, 約150cm, the room seen from above). setup.md 2.1, 6.
      center: "部屋の中心で、|電源ボタンを押してください",
      centerNote: "胸の高さで、|トラッカーを|コンピューターに|向けてください",
      lowIntro: "しゃがんで、|トラッカーを|コンピューターに|向けてください",
      highIntro: "立ち上がって、|トラッカーを|コンピューターに|向けてください",
      // The line of the whole scan (design 7.1, step 4). No angle (#597): the swing counts at about 45 deg (30 down), and
      // deeper is not needed (#572); the blue arc and the sound say when it is far enough. The line does not change
      // with armed (#593, D-225): there is no "back to the front" and no "towards the computer" inside the scan; the
      // first area of a row starts only once the tracker faces the computer (the intro screens wait for it).
      scan: "トラッカーを|上、|下、|左、|右に|振ってください",
      // From area_done to next_area_started, whatever armed is (design 7.3 3); also after the minimum length, until the
      // user has turned (D-226).
      turn: "右へ|90度|向きを|変えてください",
      // The same for a user who turned left into the second area (turn of the view is left; #1297, D-396).
      turnLeft: "左へ|90度|向きを|変えてください",
      // hint of the view (design 7.2): too fast, not tracking, not level. room may take 2 lines at the minimum size
      // (setup.md 8); it breaks only between the camera and what to do with it.
      hint: { slow: "ゆっくり|動かしてください", room: "トラッカーのカメラを|部屋に向けてください", level: "まっすぐ|持ってください" },
      // lost of the view (design 4.9, #560): the tracker has lost its position during steps 3 to 5. The big line says
      // what happened (the words of fail.noPose); the line under it says what to do, in the words of steps 2 and 3
      // (chest height, towards the computer, held still). Back from lost, the screen is the scan again, with the line
      // of the scan or of the turn (#597): no words of its own. setup.md 2.5.
      lost: "トラッカーが|位置を|見失いました",
      lostNext: "胸の高さで、|トラッカーを|コンピューターに|向けて、|動かさずに持ってください",
      // The two lengths drawn in the picture of step 3 (VIVE Hub's numbers).
      dist: "約150cm",
      height: "120cm以上",
      scanned: "スキャンが|終わりました",
      overall: (q) => `スキャンの結果：${q}`,
      quality: { good: "良好", fair: "普通", poor: "悪い", unknown: "分からない" },
      saving: "トラッカーマップを|保存しています",
      saved: "トラッカーマップを|保存しました",
      savedNext: "SteamVRの|ダッシュボードで、|OpenUTを|開いて、|キャリブレーションしてください",
      unconfirmed: "保存できたかを|確かめています",
      unconfirmedNext: "このまま|待ってください",
      unknown: "保存できたかを|確かめられませんでした",
      unknownNext: "トラッキングが|始まらなければ、|もう一度|セットアップしてください",
      saveFailed: "トラッカーマップを|保存できませんでした",
      again: "もう一度|セットアップしてください",
      // Cancelled after the first press (steps 2 to 6). The heading says what became of the map, by start_sent
      // (setup.md 2.2; design 3.3): Maybe (one of the three start commands may have gone out) = the map is gone;
      // Pending (their results have not come back) = not known yet; No (all three Dropped) = the map is as before.
      cancelled: "トラッカーマップが|ありません",
      cancelledPending: "トラッカーマップが|残っているかを|確かめています",
      cancelledKept: "トラッカーマップは、|始める前のままです",
      // Stopped (design 6.2). T: the label of the tracker that makes the map (label()).
      // hub, dongle and data: the send gate's stop flag is up for the rest of this run (HubAppeared, DongleRemoved,
      // CaptureOverflow; mvp-integrated.md 1.5, 2). Retrying cannot start setup again, so the screen has no retry
      // button and the next line says to start OpenUT again (setup.md 2.2; #424). These lines are the same words as the
      // dialog of screens.md 3.4 (words.dlg.stopHub, stopDongle, stopData), which the user meets if they press again.
      fail: {
        host: (T) => `${(T || "").replace("（", "|（")}の|接続が|切れました`,
        hub: "VIVE Hubが|起動したので、|セットアップを|止めました",
        dongle: "ドングルが|外れたので、|セットアップを|止めました",
        data: "ドングルとの|通信に|問題が|起きたので、|セットアップを|止めました",
        noPose: "トラッカーが|位置を|出せませんでした",
        timeout: "セットアップが|時間内に|終わりませんでした",
        // the tracker stayed lost for setup.lost_max_s (design 4.9 3, 6.2; #560): the pair of lost above
        lost: "トラッカーが|位置を|取り戻せませんでした",
        // Stage 9, the map was not saved (ALE not sent; design 3.6, 6.2, 7.4; #683 S1). quality: MapQualityLow.
        // qualityMissing: MapQualityMissing (the tracker's value did not come).
        quality: "スキャンが|足りないので、|トラッカーマップを|保存しませんでした",
        qualityMissing: "トラッカーマップの|品質を|確認できなかったので、|保存しませんでした",
      },
      failNext: {
        host: "もう一度|セットアップしてください",
        hub: "VIVE Hubを|終了してから、|OpenUTを|再起動してください",
        dongle: "ドングルを|PCに|接続し、|OpenUTを|再起動してください",
        data: "OpenUTを|再起動してください",
        noPose: "トラッカーの|カメラを|部屋に|向けて、|もう一度やり直してください",
        timeout: "もう一度|セットアップしてください",
        // the cause is not known (design U-72), so nothing more than to start again (design 4.9 3)
        lost: "もう一度|セットアップしてください",
        // where or why the scan fell short is not known (design 7.4 1; U-70), so nothing more than to start again
        quality: "もう一度|セットアップしてください",
        // One action, like the other stopped screens (README chapter 9, rule 5). The way out when the screen comes back
        // again (VIVE Hub; design 7.4 2 (3)) is not shown here; the user guide covers it (#908, D-310; setup.md 2.2).
        qualityMissing: "もう一度|セットアップしてください",
      },
      cancel: "取り消す",
      close: "閉じる",
      retry: "やり直す",
      // The reason it did not start (screens.md 3.4), added for setup (design 3.2).
      noTracker: { title: "トラッカーが接続されていません", body: "トラッカーの電源を入れてから、やり直してください", ok: "閉じる" },
      // Trackers that were connected before OpenUT started (adopted: mvp-integrated.md 2.4.2 5, 1.4, 1.5). Setup does
      // not start while one is connected. Power cycling them clears the reason without starting OpenUT again, so the
      // line ends with "やり直してください" like the reasons above (screens.md 3.4).
      adopted: { title: "OpenUTの起動前につながったトラッカーがあります", body: "トラッカーの電源を入れ直してから、やり直してください", ok: "閉じる" },
    },
  };
  // The tracker map under the dongle (m1.md 2.3) while the save is being confirmed (design 8, Unconfirmed).
  words.space.map.unconfirmed = "確認中";

  // Release, update, help, the problem report and SteamVR (docs/design/ui/release.md; #583. What to show and when:
  // docs/design/release.md). "\n" ends a sentence: every screen breaks the line after "。" (m1.md 1.3).
  words.rel = {
    // The strip of the main window (release.md 2.1): shown while a newer version is known (design 4.3). Opens バージョン情報.
    strip: "新しいバージョンがあります",
    // バージョン情報 (release.md 3.5)
    kind: { release: "リリース", dev: "開発版" },
    commit: (c) => `コミット ${c}`,
    check: "新しいバージョンを確認する",
    newer: "新しいバージョン",
    update: "更新して再起動",
    page: "ダウンロードページを開く",
    cancel: "やめる",
    preparing: "準備しています",
    restarting: "再起動しています",
    mb: (a, b) => `${a} / ${b} MB`,
    cancelled: "更新をやめました",
    // ベータ版を受け取る (release.md 3.5; design release.md 15.5; #1112). A switch under 新しいバージョンを確認する, shown only
    // by versions whose major is 1 or more (design 15.4). desc: the second line of the row, what a beta gives and what it
    // risks, for the one deciding to turn it on (D-276 rule 1). stay: the line under the row while the switch is off and
    // a beta runs (major 1 or more with a suffix): OpenUT stays on this beta until the next stable version; the small
    // button opens the latest stable release, to go back now (design 15.3, 4.8.7).
    beta: {
      name: "ベータ版を受け取る",
      desc: "試験的な機能を先に使えますが、不具合が残っていることがあります",
      stay: "次の安定版が出たら通知します",
      stable: "安定版のページを開く",
    },
    // Why 更新して再起動 did not start (design 4.8.1, 4.8.4). The user can act, then press again: the waiting mark.
    why: {
      steamvr: "SteamVRを終了してから、もう一度押してください",
      pair: "ペアリングが終わってから、もう一度押してください",
      setup: "セットアップが終わってから、もう一度押してください",
      power: "トラッカーの電源が切れてから、もう一度押してください",
      stopping: "少し待ってから、もう一度押してください",
      // #1129: the installation could no longer be found while the installer was downloaded (UpdateFailure::NotInstalled).
      // 更新して再起動 is not shown when OpenUT is not installed (design 4.8.1), so this is the only line for it.
      notInstalled: "ダウンロードページからインストールしてください",
      // #1219 (design 9 (13)(a), 16.7): the PC's clock is behind the time the installer was signed. The time is checked
      // against a signed record, so the clock is wrong whenever this shows: "set it", not "check it".
      clock: "PCの日付と時刻を合わせてから、もう一度押してください",
      // The folder of the zip form (before #667). Kept for release-ver-f.png only; the installer form has no such case.
      exists: (v) => `新しいバージョンのフォルダー（OpenUT-${v}）が、もうあります。\nそのOpenUT.exeを開くか、フォルダーを消してから、もう一度押してください`,
    },
    // The update did not work (design 4.8.8): the fault mark. OpenUT goes on with the version it runs.
    fail: {
      download: "ダウンロードできませんでした",
      // SHA-256 (design 4.8.3) and every other reason of design 16.7. #1219: was ダウンロードしたファイルが正しくありません, which
      // is false when the file is genuine and this OpenUT is too old to check it.
      verify: "ダウンロードしたファイルが正規のものか確認できませんでした",
      // The zip form (before #667) only; kept for the older images.
      extract: "新しいバージョンを展開できませんでした",
      // #1129: the folder for the installer could not be made (UpdateFailure::Location). Was the zip form's place.
      place: "更新できませんでした。ダウンロードページからインストールしてください",
    },
    // The SteamVR page (release.md 3.3; design 2.6).
    vr: {
      openut: "OpenUTのドライバー", registered: "登録済み", unregistered: "未登録", noVr: "SteamVRが見つかりません",
      // Until the check at start has come back (release.md 3.3; #683 C13): both rows, no button.
      checking: "確認中",
      register: "登録", reregister: "登録し直す", unregister: "登録を解除",
      hub: "VIVE Hubのドライバー", enabled: "有効", disabled: "無効", none: "なし",
      disable: "無効にする", restore: "有効にする",
      howto: "手順を開く",
      restartVr: "SteamVRを再起動すると切り替わります",
      quitVr: "SteamVRを終了してから、もう一度押してください",
      regFailed: "登録できませんでした",
      unregFailed: "登録を解除できませんでした",
      // hub-off and hub-on that did not work (design 2.5; HubDriverError in src/steamvr_settings/storage.rs), by kind.
      hubErr: {
        read: "SteamVRの設定を読めませんでした",
        check: "SteamVRが終了しているかを確かめられませんでした",
        write: "SteamVRの設定を書き換えられませんでした",
        record: "VIVE Hubのドライバーを自動で切り替えられませんでした",
        changed: "SteamVRの設定が変わりました。\nもう一度押してください",
      },
    },

    // The question at start (release.md 4; design 2.3): a dialog over the main window.
    hubAsk: {
      title: "VIVE HubのSteamVRドライバーが有効です",
      body: "無効にすると、|VIVE Hubを|起動しても、|SteamVRに|トラッカーが|二重に出ません。\n設定のSteamVRから、|いつでも|元に戻せます",
      never: "今後は聞かない", later: "今はしない", ok: "無効にする",
    },

    // The 問題の報告 page (release.md 3.4; design 5).
    report: {
      // #1129: 作成, as the line of D-273 when the file is made (one word for one operation; copy.md 3.1).
      file: "報告用のファイル", make: "作成",
      send: "報告する", sendButton: "GitHubで開く",
      record: "次の起動のときだけ、ドングルの記録を残す",
      recordPending: "次にOpenUTを起動したときに、記録を取ります",
      making: "ファイルを作成しています",
      done: "匿名化した報告用のファイルを作成しました",
      doneDongle: "ドングルの記録には、トラッカーの位置と向き（体の動き）が入っています",
      left: (what) => `${what}は、個人の情報を除けなかったため、入れていません`,
      what: { dongle: "ドングルの記録", log: "アプリのログの一部", env: "環境の情報" },
      tooBig: "ドングルの記録は、大きすぎるため、入れていません",
      failed: "ファイルを作成できませんでした",
      notOpened: "フォルダーを開けませんでした。\nファイルは%LOCALAPPDATA%\\OpenUT\\reportsにあります",
    },

    // Cards in the list of notices of the main window (release.md 2.2; design 2.1, 2.2, 2.5, 4.8.6, 7).
    card: {
      registered: { headline: "SteamVRに|OpenUTを|登録しました", kind: "ok" },
      registeredVr: { headline: "SteamVRを|再起動すると、|トラッカーが|出ます", kind: "wait" },
      noVr: { headline: "SteamVRが|見つかりません", action: "SteamVRを|入れてから、|OpenUTを|再起動してください", kind: "wait" },
      regFailed: { headline: "SteamVRに|OpenUTを|登録できませんでした", kind: "fault", button: "手順を開く" },
      // #667: the installer writes over the same folder, so the lines about the new folder are gone (#1129).
      updated: (v) => ({ headline: `OpenUT ${v}に|更新しました`, kind: "ok" }),
      firmware: (fw) => ({ headline: `ファームウェア${fw}は、|このバージョンの|OpenUTで|確かめていません`, kind: "info" }),
    },

    // No paired tracker, and pairing is not usable in this build: advice.firstPairHub (was FirstPairTry, D-220).

    // Message boxes of Windows (release.md 5; design 4.8.5 7, 4.8.6, 1.2).
    box: {
      // #667, #1129 (design 4.8.5 7): the installer could not be started; OpenUT starts again with the version it runs.
      launchHead: "インストーラーを起動できませんでした",
      launchNotFound: "インストーラーが見つかりません",
      launchDenied: "インストーラーへのアクセスが拒否されました",
      launchTail: "いまのバージョンで再起動します",
      earlyHead: (v) => `OpenUT ${v}を起動できませんでした`,
      // #1129 (design 4.8.6): the installer of the version before is not on the PC; GitHub Releases is where it is.
      earlyTail: "前のバージョンに戻すときは、GitHub Releasesのページから前のバージョンをインストールしてください",
      noTry: "--tryはなくなりました。\n引数を付けずに起動してください",
      // #680 C1 (design release.md 1.9, rows 2 and 3). The first line says what happened; the console line follows as
      // it is. A wrong argument: the usage line of src/cli.rs follows.
      argsHead: "起動の引数が正しくありません",
      // The tracker-name table is locked by another OpenUT: this line replaces the console line as well. Since #732
      // (design release.md 1.10.4) a usual second OpenUT shows nothing and brings the running window to the front; this
      // line remains for when that check could not be made and for the console's run. The tray line was removed.
      runningHead: "OpenUTはすでに起動しています",
      // Any other error of the integrated or log-watch form, before the main window or after it (the same line).
      endHead: "エラーのため、OpenUTを終了します",
    },
  };

  // The low-battery notice (notify.md 1.1; D-50, D-62). p: the remaining percent, as the table shows it. more: notices
  // merged into this one (several trackers low at once; notify.md 2.4). The words are those of copy.md (B1), the same as
  // the app (src/notify/message.rs), cut where src/notify/steamvr.rs cuts them (#991; notify.md 1.2 had other words).
  function battery(T, p, more) {
    T = (T || "").replace("（", "|（");
    return { headline: `${T}|の電池が|少なくなっています|（残り${p}%）${more ? `|（ほか${more}件）` : ""}`, action: "充電してください" };
  }

  // The VR notice "calibrate again" (notify.md 2.6; design space-change.md, chapter 4; #991). One sentence: its first
  // clause in the headline's style, the thing to do in the action's style, as the battery notice splits state and action.
  const recalib = { headline: "プレイエリアが|変わったので、", action: "キャリブレーションを|やり直してください" };

  // The VR notice right after a tracker went off by itself, 15 minutes into a loss (notify.md 2.9; D-388; #1232). The headline
  // is that of R4, the thing to do is step 1 of the pairing dialog. more: other trackers that went off, merged into this one.
  function standby(T, more) {
    T = (T || "").replace("（", "|（");
    return { headline: `${T}|の接続が|切れました${more ? `|（ほか${more}件）` : ""}`, action: "電源ボタンを押して、|電源を入れてください" };
  }

  const plain = (s) => (s || "").replace(/\|/g, "").replace(/\n/g, "");

  window.OpenUTText = { label, rowName, span, notice, battery, recalib, standby, hubLine, advice, clientWifi, health, cardWord, lossSpan, rowHint, tracking, words, plain };
})();

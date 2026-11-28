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
    const R1A = `${H}の|電源だけを|入れ直してください。\nほかの|トラッカーと|ドングルは、|そのままに|してください`;
    const t = {
      "R1 Raised": [`トラッキングが|始まりません${more}`, R1A],
      "R1 Escalated": [`まだ|トラッキングが|始まりません${more}`, R1A],
      "R1 Resolved": [`トラッキングが|始まらない|問題が|直りました${more}`, null],
      "R2 Raised": [`${T}の|準備に|時間が|かかっています${more}`, `${H}の|近くに|置いて、|待ってください`],
      // R3: the meaning of the VIVE Hub notice (camera facing out, held in front of the chest). PM, 2026-11-28 23:01.
      "R3 Raised": [`${T}の|トラッキングが|始まりません${more}`, `カメラを|外向きにして、|胸の前に|持ってください`],
      "R4 Raised": [`${T}の|接続が|切れました${more}`, `電源が|入っているか|確かめてください`],
      // Only in the list of the main window's status bar, for 30 seconds: not pushed (design 7.1, m1.md 2.3).
      "R4 Resolved": [`${T}が|つながりました${more}`, null],
      "R5 Raised": [`${T}の|トラッキングが|${span(o.wait || 60)}以上|止まっています${more}`, `カメラの前を|あけて、|明るい方へ|向けてください`],
    }[`${rule} ${stage}`];
    return { headline: t[0], action: t[1] };
  }

  // The one line of the status bar when VIVE Hub is not running or its logs are not found (design 7.4, G1).
  const hubLine = "VIVE Hubを|起動してください";

  // Problems on the side of the app (design 7.4): the line only.
  const health = {
    Unreadable: "OpenUTを|起動し直してください",
    Stalled: "VIVE Hubを|起動し直してください",
    FormatMismatch: "OpenUTを|新しい|バージョンに|してください",
  };

  // The word in the state column of a tracker row (2.5): one word for the connection and the state together, in the words of
  // VIVE Hub where known (provisional, to be checked by the owner: m1.md 8.1).
  function cardWord(d) {
    if (d.link === "none") return "未接続";
    if (d.state === "fault") return "異常";
    if (d.state === "wait") return "同期中";
    return d.link === "usb" ? "USB接続" : "接続済み";
  }

  // How many trackers are tracking now, over the rows of the table (2.5). VIVE Hub writes it the same way.
  const tracking = (a, b) => `現在トラッキング中：${a} / ${b}`;

  const words = {
    overall: { ok: "正常", wait: "待機中", fault: "異常" },
    dongle: { on: "接続済み", off: "未接続", unknown: "—" },
    unknown: "—",
    dongleName: "ドングル",
    // The two operations (2.4), in the words of VIVE Hub: the row's name and its button.
    ops: {
      pair: { name: "トラッカーのペアリング", button: "新規ペアリング" },
      setup: { name: "トラッカーのセットアップ", button: "設定の開始" },
    },
    // Column headers of the tracker table (2.5). "PCトラッカー", "状態", "ファームウェア", "アクション" are VIVE Hub's.
    cols: { tracker: "PCトラッカー", state: "状態", battery: "バッテリー", firmware: "ファームウェア", actions: "アクション" },
    allOff: "すべてオフにする",
    powerOff: "電源を切る",
    menuLabel: "その他の操作",
    menu: { unpair: "ペアリングを解除" },
    settings: "設定",
    pickFolder: "フォルダーを選ぶ",
    trayOpen: "OpenUTを開く",
    trayQuit: "終了",

    // Settings (screens.md, chapter 2).
    set: {
      title: "設定",
      close: "閉じる",
      nav: { general: "全般", report: "問題の報告", about: "バージョン情報" },
      autostart: "Windowsの起動時にOpenUTを起動する",
      notifyVr: "VRの中に通知を表示する",
      notifyDesktop: "デスクトップに通知を表示する",
      freq: "電源周波数",
      freqs: ["50Hz", "60Hz"],
      on: "オン",
      off: "オフ",
      report: { name: "問題を報告する", button: "報告する" },
      app: "OpenUT",
      docs: { name: "使い方", button: "GitHubで開く" },
      license: { name: "ライセンス", button: "表示する" },
    },

    // Dialogs over the main window (screens.md, chapter 3). One line to say what will happen or what to do, as everywhere.
    dlg: {
      unpair: { title: "ペアリングを解除しますか", body: "解除すると、ペアリングし直すまで使えません", cancel: "キャンセル", ok: "ペアリングを解除" },
      hub: { title: "VIVE Hubが起動しています", body: "VIVE Hubを終了してから、やり直してください", ok: "閉じる" },
      dongle: { title: "ドングルが接続されていません", body: "ドングルをPCに接続してから、やり直してください", ok: "閉じる" },
    },

    // Pairing (screens.md, chapter 4). Two steps on the tracker; the screen shows the result in the slots.
    pair: {
      title: "トラッカーのペアリング",
      steps: ["電源ボタンを押して、電源を入れてください", "電源ボタンを2秒長押ししてください"],
      full: ["空きがありません", "使わないトラッカーのペアリングを解除してください"],
      // While unpairing is not in the default build (3.5, provisional): the slots have no remove button.
      fullNoRemove: ["空きがありません", "VIVE Hubで、使わないトラッカーのペアリングを解除してください"],
      remove: "ペアリングを解除",
      done: "これで完了です",
    },

    // A power-off that did not take (screens.md 3.3, provisional): shown in the list of notices of the main window.
    powerFail: (t) => ({ headline: `${t}の|電源を|切れませんでした`, action: "トラッカーの|電源ボタンで|切ってください" }),

    // Setup, the making of the tracker map (setup.md). VIVE Hub calls the operation "セットアップ" and the map
    // "トラッカーマップ" (PRD W-10, m1.md 10.1-8). One line says what to do now; the step row says where the user is.
    setup: {
      title: "トラッカーのセットアップ",
      confirm: { title: "セットアップを始めますか", body: "始めると、|いまの|トラッカーマップは|消えます。\n取り消しても|戻りません", cancel: "キャンセル", ok: "セットアップを始める" },
      noTracker: { title: "トラッカーが接続されていません", body: "トラッカーの|電源を|入れてから、|やり直してください", ok: "閉じる" },
      steps: ["トラッカーを選ぶ", "中心を決める", "プレイエリアを歩く", "完了を待つ"],
      say: {
        pick: "使うトラッカーを|1台持って、|電源ボタンを|押してください",
        // The second press sets the centre of the play area (VIVE's procedure for Windows; setup.md 2.1, 7-1).
        center: "プレイエリアの|中心で、|トラッカーの|カメラを|PCの画面に向けて、|もう一度|電源ボタンを|押してください",
        walk: "トラッカーを|持ったまま、|プレイエリアを|ゆっくり|歩いてください",
        refine: "そのまま|待ってください",
        done: "セットアップが|完了しました",
        fail: "セットアップを|完了できませんでした",
      },
      next: { done: "SteamVRで|キャリブレーションを|やり直してください", fail: "もう一度|セットアップしてください" },
      cancel: "取り消す",
      close: "閉じる",
      retry: "やり直す",
      cancelConfirm: { title: "セットアップを取り消しますか", body: "取り消しても、|前の|トラッカーマップは|戻りません", cancel: "続ける", ok: "取り消す" },
    },

    // Calibration on the SteamVR dashboard (notify.md, chapter 3). The states and reasons are those of PR #96
    // (CalibrationStatus, CalibrationFailure, RotationProgress). Headline: the state. Line: what to do now.
    calib: {
      tab: "OpenUT",
      hold: "トラッカー1台と|コントローラーを、|片手で|重ねて|持ってください",
      start: "キャリブレーションを始める",
      again: "やり直す",
      stop: "やめる",
      left: (s) => `残り${s}秒`,
      needed: "キャリブレーションが|必要です",
      recal: "キャリブレーションの|やり直しが|必要です",
      calibrated: { headline: "キャリブレーション済みです", action: "位置が|ずれたら、|やり直してください" },
      collecting: {
        headline: "キャリブレーション中です",
        None: "ゆっくり|8の字を|描きながら、|手首を|回してください",
        OneAxis: "別の|向きにも、|手首を|回してください",
        Ready: "そのまま|動かし続けてください",
      },
      // Collection is over and the result is being saved (notify.md 3.1): nothing to move, no button.
      saving: "そのまま|待ってください",
      completed: { headline: "キャリブレーションが|完了しました", action: "ダッシュボードを|閉じて、|トラッカーの|位置を|確かめてください" },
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
      saveAction: (prev) => (prev ? "前の|キャリブレーションを|使っています。\n" : "") + "OpenUTを|起動し直してください",
    },

    // A notice for the main window's list when calibration is needed (notify.md 1.2, provisional: the design decides).
    calibNotice: { headline: "キャリブレーションが|必要です", action: "SteamVRの|ダッシュボードで、|OpenUTを|開いてください" },
  };

  // The low-battery notice (notify.md 1.1, new; D-50). p: the remaining percent, as the table shows it.
  function battery(T, p) {
    T = (T || "").replace("（", "|（");
    return { headline: `${T}の|バッテリーが|残り${p}%です`, action: "充電してください" };
  }

  const plain = (s) => (s || "").replace(/\|/g, "").replace(/\n/g, "");

  window.OpenUTText = { label, rowName, span, notice, battery, hubLine, health, cardWord, tracking, words, plain };
})();

// The mockups in another language (docs/design/ui/languages.md; #1179). Load it after text.js, calib.js and wrap.js, and
// before scenarios.js and the script of the page. ?lang=en, zh-Hans, zh-Hant or ko replaces the words, the font and the line breaking; without
// ?lang nothing changes. The English words are those of docs/design/ui/text/*.toml (#1187). The others are drafts to check
// the layout with, until #1190 writes the real ones there, with the terms of glossary.toml and the rules of style.md.
// \u00A0 (no-break space) sits between the parts that must stay on one line: a name and its number, a number and its unit.
(function () {
  "use strict";
  const lang = new URLSearchParams(location.search).get("lang") || "ja";
  window.OpenUTLang = lang;
  if (lang === "ja") return;

  // The fonts of docs/design/localization.md 5.1, and the stand-ins on Linux: Selawik (Microsoft's open source replacement
  // for Segoe UI, SIL OFL 1.1) and Noto Sans CJK of the same region. Selawik comes first: some Linux systems answer
  // "Segoe UI" with another font.
  const FONT = {
    en: '"Selawik", "Segoe UI"',
    "zh-Hans": '"Microsoft YaHei UI", "Noto Sans CJK SC"',
    "zh-Hant": '"Microsoft JhengHei UI", "Noto Sans CJK TC"',
    ko: '"Malgun Gothic", "Noto Sans CJK KR"',
  };
  document.documentElement.lang = lang;
  document.documentElement.style.setProperty("--font", FONT[lang]);

  const N = "\u00A0";
  const T = {
    // en: the texts of docs/design/ui/text/*.toml (#1187). l10n-fit.js stops when a fixed word here is not one of them.
    en: {
      label: (d) => (!d.tail ? (d.host ? "Tracker marked with a star" : "Tracker") : (d.hub ? `Tracker${N}${d.hub}` : "Tracker") + ` (…${d.tail})`),
      tracking: (a, b) => `Tracking now: ${a} / ${b}`,
      battery: (t, p, more) => ({ headline: `${t} has a low battery, ${p}%${N}left${more ? ` (+${more}${N}more)` : ""}`, action: "Charge the tracker" }),
      standby: (t, more) => ({ headline: `${t} disconnected${more ? ` (+${more}${N}more)` : ""}`, action: "Press the power button to turn on the tracker" }),
      // Not in the .toml files yet: the app does not show this notice (notify.md 2.6).
      recalib: { headline: "The play area changed", action: "Calibrate again" },
      cardWord: { "電源オフ": "Off", "未接続": "Not connected", "異常": "Problem", "準備中": "Getting ready", "位置を推定中": "Estimating", "同期中": "Syncing", "USB接続": "USB connected", "接続済み": "Connected" },
      notice: (rule, stage, t, h, o) => {
        const more = o && o.more ? ` (+${o.more}${N}more)` : "";
        const n = {
          "R1 Raised": ["Tracking hasn't started", `Turn only this tracker off and on again: ${h}`],
          "R1 Escalated": ["Tracking still hasn't started", `Turn only this tracker off and on again: ${h}`],
          "R1 Resolved": ["Tracking started", null],
          "R2 Raised": [`${t} is taking a while to get ready`, `Place it near this tracker and wait: ${h}`],
          "R3 Raised": [`${t} hasn't started tracking`, "Hold it in front of your chest with the cameras facing out"],
          "R4 Raised": [`${t} disconnected`, "Make sure it's turned on"],
          "R4 Resolved": [`${t} connected`, null],
          "R5 Raised": [`${t} hasn't tracked for at least ${Math.floor(((o && o.wait) || 60) / 60)}${N}min`, "Make sure the cameras aren't covered and the room isn't too dark"],
        }[`${rule} ${stage}`];
        return { headline: n[0] + more, action: n[1] };
      },
      hubLine: "Start VIVE Hub",
      health: { Unreadable: "Restart OpenUT", Stalled: "Restart VIVE Hub", FormatMismatch: "Update OpenUT to a newer version" },
      advice: {
        powerOn: { headline: "Waiting for paired trackers", action: "Turn on the trackers you want to use" },
        retry: { headline: "No trackers connected", action: "Turn the trackers off and on again.\nIf they still don't connect, open \"Pair new\"." },
        pair: { headline: "No trackers connected", action: `Open "Pair new", then press and hold the tracker's power button for 2${N}seconds` },
        reconnect: { headline: "No trackers connected", action: "Turn the trackers off and on again" },
        firstPair: { headline: "No paired trackers", action: `Open "Pair new", then press and hold the tracker's power button for 2${N}seconds` },
        firstPairHub: { headline: "No paired trackers", action: "Pair the trackers in VIVE Hub, then restart OpenUT" },
        unknownHost: { headline: "Some trackers connected before OpenUT started", action: "Turn all trackers off and on again" },
      },
      clientWifi: (t) => ({ headline: `${t} can't connect to the other trackers`, action: "Turn it off and on again" }),
      rowHint: (d) => ({
        standby: { lead: null, action: "Press the tracker's power button to turn it on" },
        identify: { lead: null, action: "If \"Getting ready\" doesn't go away after a while, turn the tracker off and on again with its power button" },
        loss: { lead: `No tracking for ${Math.floor(d.lostS / 60)}${N}min`, action: "Make sure the cameras aren't covered and the room isn't too dark" },
      }[d.hint] || null),
      words: {
        overall: { ok: "Ready", wait: "Waiting", fault: "Problem" },
        dongle: { on: "Connected", off: "Not connected" }, dongleName: "Dongle",
        space: { map: { name: "Tracking map", ok: "Ready", wait: "Creating", fault: "Not created", unconfirmed: "Checking" },
                 calib: { name: "Calibration", ok: "Done", wait: "In progress", fault: "Needed" } },
        ops: { pair: { name: "Tracker pairing", button: "Pair new" }, setup: { name: "Tracker setup", button: "Start setup" } },
        cols: { tracker: "PC trackers", state: "Status", battery: "Battery", firmware: "Firmware", actions: "Actions" },
        allOff: "Turn all off", powerOff: "Turn off", unpair: "Unpair", settings: "Settings", pickFolder: "Choose folder", back: "Back",
        frame: { minimize: "Minimize", maximize: "Maximize", restore: "Restore", close: "Exit" },
        pairCloseFailed: "Couldn't finish pairing. Open \"Pair new\", then select \"Done\".",
        powerFail: (t) => ({ headline: `Couldn't turn off ${t}`, action: "Use the tracker's power button to turn it off" }),
        set: {
          title: "Settings", close: "Close",
          nav: { general: "General", steamvr: "SteamVR", report: "Report a problem", about: "About" },
          language: "Language", languageAuto: "Automatic (Windows display language)",
          languageFailed: "Couldn't change the language because its font couldn't be loaded",
          autostart: "Start OpenUT when Windows starts", notifyVr: "Show notifications in VR", notifyDesktop: "Show notifications on the desktop",
          freq: "Power frequency", freqs: [`50${N}Hz`, `60${N}Hz`], estimate: "Estimate tracker positions when tracking is lost", on: "On", off: "Off",
          docs: { name: "Help", button: "Open on GitHub" }, license: { name: "Licenses", button: "Open folder" },
          freqPending: "Turn the trackers off and on again to apply this change", saveFailed: "Couldn't save the setting",
          licenseMissing: "Couldn't find the license files", licenseCannotOpen: "Couldn't open the license folder",
        },
        dlg: {
          hub: { title: "VIVE Hub is running", body: "Close VIVE Hub, then try again", ok: "Close" },
          dongle: { title: "The dongle isn't connected", body: "Connect the dongle to your computer, then try again", ok: "Close" },
          stopHub: { title: "Tracker controls are unavailable because VIVE Hub started", body: "Close VIVE Hub, then restart OpenUT", ok: "Close" },
          stopData: { title: "Tracker controls are unavailable because of a problem communicating with the dongle", body: "Restart OpenUT", ok: "Close" },
          stopDongle: { title: "Tracker controls are unavailable because the dongle was disconnected", body: "Connect the dongle to your computer, then restart OpenUT", ok: "Close" },
          busyPair: { title: "Pairing is in progress", body: "Try again after pairing finishes", ok: "Close" },
          busySetup: { title: "Setup is in progress", body: "Try again after setup finishes", ok: "Close" },
          busyPower: { title: "Turning off the trackers", body: "Try again after the trackers turn off", ok: "Close" },
          busyUnpair: { title: "Unpairing the tracker", body: "Try again after unpairing finishes", ok: "Close" },
        },
        pair: {
          title: "Tracker pairing", steps: ["Press the power button to turn on the tracker", `Press and hold the power button for 2${N}seconds`],
          full: [`You can pair up to 5${N}trackers`, "Unpair a tracker you don't use"], fullFive: [`You can pair up to 5${N}trackers`, "Unpair a tracker you don't use"],
          ended: ["Pairing has timed out", "To pair again, close this screen, then open it again"], remove: "Unpair", done: "Done",
          unpairFailed: "Couldn't unpair the tracker. Select \"Unpair\" again.",
        },
        setup: {
          title: "Tracker setup", steps: ["Pick a tracker", "Hold still", "Set the center", "Low position", "High position", "Result and saving"],
          identify: "Pick up one tracker that's blinking green, then press its power button", identifyNote: "Pressing the button deletes the current tracking map",
          starting: "Point the tracker at your computer and hold it still",
          center: "Stand in the center of the room, then press the power button", centerNote: "Hold the tracker at chest height and point it at your computer",
          lowIntro: "Crouch down and point the tracker at your computer", highIntro: "Stand up and point the tracker at your computer",
          scan: "Swing the tracker up, down, left, and right", turn: `Turn 90${N}degrees to the right`,
          hint: { slow: "Move the tracker more slowly", room: "Point the tracker's cameras into the room", level: "Hold the tracker straight" },
          lost: "The tracker lost track of its position", lostNext: "Hold the tracker at chest height, point it at your computer, and keep it still",
          dist: `About 150${N}cm (5${N}ft)`, height: `120${N}cm+`,
          scanned: "Scan complete", overall: (q) => `Scan result: ${q}`, quality: { good: "Good", fair: "Fair", poor: "Poor", unknown: "Unknown" },
          saving: "Saving the tracking map", saved: "Tracking map saved", savedNext: "In the SteamVR dashboard, open OpenUT and calibrate",
          unconfirmed: "Checking whether the tracking map was saved", unconfirmedNext: "Wait a moment",
          unknown: "Couldn't confirm that the tracking map was saved", unknownNext: "If tracking doesn't start, run setup again",
          saveFailed: "Couldn't save the tracking map", again: "Run setup again",
          cancelled: "There's no tracking map", cancelledPending: "Checking whether the tracking map is still there", cancelledKept: "The tracking map is the same as before setup",
          fail: {
            host: (t) => `${t} disconnected`, hub: "Setup stopped because VIVE Hub started", dongle: "Setup stopped because the dongle was disconnected",
            data: "Setup stopped because of a problem communicating with the dongle", noPose: "The tracker couldn't find its position",
            timeout: "Setup didn't finish in time", lost: "The tracker couldn't recover its position",
            quality: "The tracking map wasn't saved because there wasn't enough scan data",
            qualityMissing: "The tracking map wasn't saved because its quality couldn't be confirmed",
          },
          failNext: {
            host: "Run setup again", hub: "Close VIVE Hub, then restart OpenUT", dongle: "Connect the dongle to your computer, then restart OpenUT",
            data: "Restart OpenUT", noPose: "Point the tracker's cameras into the room, then try again", timeout: "Run setup again", lost: "Run setup again",
            quality: "Run setup again", qualityMissing: "Run setup again",
          },
          cancel: "Cancel", close: "Close", retry: "Start over",
          noTracker: { title: "No trackers connected", body: "Turn on a tracker, then try again", ok: "Close" },
          adopted: { title: "Some trackers connected before OpenUT started", body: "Turn the trackers off and on again, then try again", ok: "Close" },
        },
        exit: {
          title: "Some trackers are still on", cancel: "Cancel", restart: "Restart OpenUT", off: "Turn off and exit",
          quitTitle: "Exit OpenUT?", quit: "Exit", offing: "Turning off the trackers",
          failed: (n) => ({ title: n === 1 ? `Couldn't turn off 1${N}tracker` : `Couldn't turn off ${n}${N}trackers`, body: "Use the tracker's power button to turn it off", ok: "Exit" }),
        },
        rel: {
          strip: "New version available", check: "Check for new versions", newer: "New version", update: "Update and restart",
          page: "Open download page", cancel: "Stop", preparing: "Preparing", restarting: "Restarting",
          beta: { name: "Get beta versions", desc: "You can try experimental features early, but some problems may remain",
                  stay: "You'll be notified when the next stable version is available", stable: "Open stable version page" },
          why: { steamvr: "Close SteamVR, then select the button again", notInstalled: "Install the new version from the download page",
                 clock: "Set the correct date and time on your computer, then select the button again" },
          fail: { verify: "Couldn't confirm that the downloaded file is genuine", place: "Couldn't update. Install the new version from the download page." },
          vr: {
            openut: "OpenUT driver", registered: "Registered", unregistered: "Not registered", noVr: "SteamVR not found", checking: "Checking",
            register: "Register", unregister: "Unregister", hub: "VIVE Hub driver", enabled: "On", disabled: "Off", none: "Not installed",
            disable: "Turn off", restore: "Turn on", howto: "Open guide",
            restartVr: "Restart SteamVR to apply this change", quitVr: "Close SteamVR, then select the button again",
            regFailed: "Couldn't register the driver",
            hubErr: { record: "Couldn't turn the VIVE Hub driver on or off automatically", write: "Couldn't change the SteamVR settings" },
          },
          hubAsk: { title: "The VIVE Hub driver for SteamVR is on", ok: "Turn off", later: "Not now", never: "Don't ask again",
                    body: "If you turn it off, trackers won't appear twice in SteamVR even when VIVE Hub is running.\nYou can turn it back on anytime under \"SteamVR\" in Settings." },
          report: {
            file: "Report file", make: "Create", send: "Report the problem", sendButton: "Open on GitHub", making: "Creating the file",
            done: "Created an anonymized report file", failed: "Couldn't create the file",
            notOpened: "Couldn't open the folder.\nThe file is in %LOCALAPPDATA%\\OpenUT\\reports.",
          },
        },
      },
      calib: {
        hold: "Hold one tracker and a controller together in one hand",
        steps: { hold: "Hold both in one hand", eight: "Draw a figure eight" },
        start: "Start calibration", finish: "Done", again: "Start over", back: "Back", stop: "Stop",
        left: (s) => `${s}${N}s left`, needed: "Calibration needed", recal: "Recalibration needed", retry: "Calibrate again",
        calibrated: { headline: "Calibrated", action: "If the positions are off, calibrate again" },
        collecting: { headline: "Calibrating", move: "Slowly draw a figure eight", Apart: "Keep the tracker and controller together while you move them", Small: "Draw a bigger figure eight" },
        saving: "Wait a moment",
        completed: {
          ready: "Ready to go", readyAction: "Close the dashboard and check the tracker positions", headline: "Calibration complete",
          waitAction: "Hold the outlined trackers in front of your chest with the cameras facing out",
          faultAction: "In the main window, check what to do for the outlined trackers",
        },
        failed: "Couldn't calibrate",
        reason: {
          NoMotion: "Slowly draw a figure eight", Small: "Draw a bigger figure eight", Uncorrelated: "Keep the tracker and controller together while you move them",
          ScaleOutOfRange: "Keep the tracker and controller together while you move them", GripSlipped: "Hold the tracker and controller so they don't shift",
          AxisMismatch: "Try again", AxisConflict: "Try again. If it fails again, report the problem.",
          SpaceChanged: "Try again without changing the play area", SpaceUnavailable: "Restart SteamVR",
        },
        otherReason: "Slowly draw a figure eight again", saveFailed: "Couldn't save the result",
        saveAction: (prev) => (prev ? "The previous result is in use. Check your free disk space, then save again." : "Check your free disk space, then save again"),
        saveAgain: "Save again",
      },
    },
    "zh-Hans": {
      label: (d) => (!d.tail ? (d.host ? "带星标的追踪器" : "追踪器") : (d.hub ? `追踪器${N}${d.hub}` : "追踪器") + `（…${d.tail}）`),
      battery: (t, p, more) => ({ headline: `${t}电量不足（剩余${N}${p}%）${more ? `（另有${N}${more}${N}个）` : ""}`, action: "请充电" }),
      words: {
        back: "返回", settings: "设置",
        set: {
          title: "设置", close: "关闭", nav: { general: "常规", steamvr: "SteamVR", report: "报告问题", about: "关于" },
          language: "语言", languageAuto: "自动（Windows 显示语言）", languageFailed: "无法加载字体，因此未能更改语言",
          autostart: "Windows 启动时启动 OpenUT", notifyVr: "在 VR 中显示通知", notifyDesktop: "在桌面上显示通知",
          freq: "电源频率", freqs: [`50${N}Hz`, `60${N}Hz`], estimate: "丢失追踪时估算追踪器位置", on: "开", off: "关",
          docs: { name: "帮助", button: "在 GitHub 上打开" }, license: { name: "许可证", button: "打开文件夹" },
          freqPending: "重新打开追踪器电源后生效", saveFailed: "无法保存设置",
        },
        exit: {
          title: "追踪器的电源仍处于打开状态", cancel: "取消", restart: "重启 OpenUT", off: "关闭电源并退出", quitTitle: "要退出 OpenUT 吗？", quit: "退出",
          offing: "正在关闭追踪器的电源", failed: (n) => ({ title: `无法关闭${N}${n}${N}个追踪器的电源`, body: "请使用追踪器的电源按钮关闭", ok: "退出" }),
        },
        rel: { update: "更新并重启", page: "打开下载页面", newer: "新版本", check: "检查新版本",
          vr: { openut: "OpenUT 驱动程序", registered: "已注册", unregistered: "未注册", noVr: "找不到 SteamVR", checking: "正在检查", register: "注册", unregister: "取消注册",
                regFailed: "无法注册", hub: "VIVE Hub 驱动程序", enabled: "已启用", disabled: "已禁用", none: "无", disable: "禁用", restore: "启用", howto: "打开指南" },
          beta: { stable: "打开稳定版页面" },
          report: { file: "报告文件", make: "创建", send: "报告", sendButton: "在 GitHub 上打开" } },
      },
      calib: {
        hold: "用一只手同时握住一个追踪器和控制器", steps: { hold: "用一只手同时握住", eight: "画 8 字" },
        start: "开始校准", finish: "完成", again: "重新校准", back: "返回", stop: "停止", left: (s) => `剩余${N}${s}${N}秒`,
        needed: "需要校准", recal: "需要重新校准", retry: "重新校准", calibrated: { headline: "已校准", action: "如果位置有偏差，请重新校准" },
        collecting: { headline: "正在校准", move: "请慢慢画 8 字", Apart: "请将追踪器和控制器贴在一起移动", Small: "请把 8 字画得更大" }, saving: "请稍候",
        completed: { ready: "准备就绪", readyAction: "请关闭主面板，检查追踪器的位置", headline: "校准完成",
          waitAction: "请将带框的追踪器举到胸前，摄像头朝外", faultAction: "请在主窗口中查看带框追踪器的提示" },
        failed: "无法校准", reason: { GripSlipped: "请握稳追踪器和控制器，不要让它们错位", AxisConflict: "请重试。如果再次失败，请报告问题。", SpaceChanged: "请不要更改游玩区，然后重试" },
        otherReason: "请重试，慢慢画 8 字", saveFailed: "无法保存结果",
        saveAction: (prev) => (prev ? "正在使用之前的结果。" : "") + "请检查可用空间，然后重新保存" + (prev ? "。" : ""), saveAgain: "重新保存",
      },
    },
    "zh-Hant": {
      label: (d) => (!d.tail ? (d.host ? "有星形標記的追蹤器" : "追蹤器") : (d.hub ? `追蹤器${N}${d.hub}` : "追蹤器") + `（…${d.tail}）`),
      battery: (t, p, more) => ({ headline: `${t}電量偏低（剩餘${N}${p}%）${more ? `（另有${N}${more}${N}個）` : ""}`, action: "請充電" }),
      words: {
        back: "返回", settings: "設定",
        set: {
          title: "設定", close: "關閉", nav: { general: "一般", steamvr: "SteamVR", report: "回報問題", about: "關於" },
          language: "語言", languageAuto: "自動（Windows 顯示語言）", languageFailed: "無法載入字型，因此無法變更語言",
          autostart: "在 Windows 啟動時啟動 OpenUT", notifyVr: "在 VR 中顯示通知", notifyDesktop: "在桌面上顯示通知",
          freq: "電源頻率", freqs: [`50${N}Hz`, `60${N}Hz`], estimate: "失去追蹤時估算追蹤器位置", on: "開啟", off: "關閉",
          docs: { name: "說明", button: "在 GitHub 開啟" }, license: { name: "授權", button: "開啟資料夾" },
          freqPending: "將追蹤器關閉再重新開啟後才會生效", saveFailed: "無法儲存設定",
        },
        exit: {
          title: "追蹤器的電源仍為開啟", cancel: "取消", restart: "重新啟動 OpenUT", off: "關閉電源並結束", quitTitle: "要結束 OpenUT 嗎？", quit: "結束",
          offing: "正在關閉追蹤器的電源", failed: (n) => ({ title: `無法關閉${N}${n}${N}個追蹤器的電源`, body: "請使用追蹤器的電源按鈕關閉", ok: "結束" }),
        },
        rel: { update: "更新並重新啟動", page: "開啟下載頁面", newer: "新版本", check: "檢查新版本",
          vr: { openut: "OpenUT 驅動程式", registered: "已註冊", unregistered: "未註冊", noVr: "找不到 SteamVR", checking: "正在檢查", register: "註冊", unregister: "取消註冊",
                regFailed: "無法註冊", hub: "VIVE Hub 驅動程式", enabled: "已啟用", disabled: "已停用", none: "無", disable: "停用", restore: "啟用", howto: "查看步驟" },
          beta: { stable: "開啟穩定版頁面" },
          report: { file: "回報用檔案", make: "建立", send: "回報問題", sendButton: "在 GitHub 開啟" } },
      },
      calib: {
        hold: "請用單手將追蹤器和控制器疊在一起握住", steps: { hold: "單手疊在一起握住", eight: "畫 8 字形" },
        start: "開始校正", finish: "完成", again: "重新校正", back: "返回", stop: "停止", left: (s) => `剩餘${N}${s}${N}秒`,
        needed: "需要校正", recal: "需要重新校正", retry: "重新校正", calibrated: { headline: "已校正", action: "如果位置偏移，請重新校正" },
        collecting: { headline: "正在校正", move: "請慢慢畫 8 字形", Apart: "移動時請讓追蹤器和控制器保持疊在一起", Small: "請將 8 字形畫大一點" }, saving: "請稍候",
        completed: { ready: "準備就緒", readyAction: "請關閉主控台，確認追蹤器的位置", headline: "校正完成",
          waitAction: "請將有外框的追蹤器拿到胸前，並讓相機朝外", faultAction: "請在主視窗查看有外框的追蹤器該如何處理" },
        failed: "無法校正",
        reason: { NoMotion: "請慢慢畫 8 字形", Small: "請將 8 字形畫大一點", Uncorrelated: "移動時請讓追蹤器和控制器保持疊在一起",
          ScaleOutOfRange: "移動時請讓追蹤器和控制器保持疊在一起", GripSlipped: "請握緊追蹤器和控制器，避免錯位", AxisMismatch: "請再試一次",
          AxisConflict: "請再試一次。如果再次失敗，請回報問題。", SpaceChanged: "請不要變更遊玩區，再試一次", SpaceUnavailable: "請重新啟動 SteamVR" },
        otherReason: "請再試一次，慢慢畫 8 字形", saveFailed: "無法儲存結果",
        saveAction: (prev) => (prev ? "正在使用上一次的結果。" : "") + "請確認可用空間，然後再儲存一次" + (prev ? "。" : ""), saveAgain: "再儲存一次",
      },
    },
    ko: {
      label: (d) => (!d.tail ? (d.host ? "별표가 있는 트래커" : "트래커") : (d.hub ? `트래커${N}${d.hub}` : "트래커") + `(…${d.tail})`),
      battery: (t, p, more) => ({ headline: `${t}의 배터리가 부족합니다(${p}%${N}남음)${more ? `(외${N}${more}개)` : ""}`, action: "충전하세요" }),
      words: {
        back: "뒤로", settings: "설정",
        set: {
          title: "설정", close: "닫기", nav: { general: "일반", steamvr: "SteamVR", report: "문제 신고", about: "정보" },
          language: "언어", languageAuto: "자동(Windows 표시 언어)", languageFailed: "글꼴을 불러올 수 없어 언어를 변경하지 못했습니다",
          autostart: "Windows 시작 시 OpenUT 시작", notifyVr: "VR에 알림 표시", notifyDesktop: "데스크톱에 알림 표시",
          freq: "전원 주파수", freqs: ["50Hz", "60Hz"], estimate: "트래킹이 끊기면 트래커 위치 추정", on: "켬", off: "끔",
          docs: { name: "도움말", button: "GitHub에서 열기" }, license: { name: "라이선스", button: "폴더 열기" },
          freqPending: "트래커의 전원을 껐다가 켜면 적용됩니다", saveFailed: "설정을 저장하지 못했습니다",
        },
        exit: {
          title: "트래커의 전원이 켜져 있습니다", cancel: "취소", restart: "OpenUT 다시 시작", off: "전원 끄고 종료", quitTitle: "OpenUT를 종료하시겠습니까?", quit: "종료",
          offing: "트래커의 전원을 끄고 있습니다", failed: (n) => ({ title: `트래커 ${n}개의 전원을 끄지 못했습니다`, body: "트래커의 전원 버튼으로 끄세요", ok: "종료" }),
        },
        rel: { update: "업데이트 후 다시 시작", page: "다운로드 페이지 열기", newer: "새 버전", check: "새 버전 확인",
          vr: { openut: "OpenUT 드라이버", registered: "등록됨", unregistered: "등록되지 않음", noVr: "SteamVR을 찾을 수 없음", checking: "확인 중", register: "등록", unregister: "등록 해제",
                regFailed: "등록하지 못했습니다", hub: "VIVE Hub 드라이버", enabled: "켜짐", disabled: "꺼짐", none: "없음", disable: "끄기", restore: "켜기", howto: "안내 열기" },
          beta: { stable: "안정 버전 페이지 열기" },
          report: { file: "신고용 파일", make: "만들기", send: "신고", sendButton: "GitHub에서 열기" } },
      },
      calib: {
        hold: "트래커 1개와 컨트롤러를 한 손에 겹쳐 잡으세요", steps: { hold: "한 손에 겹쳐 잡기", eight: "8자 그리기" },
        start: "보정 시작", finish: "완료", again: "다시 보정", back: "뒤로", stop: "중지", left: (s) => `${s}초 남음`,
        needed: "보정이 필요합니다", recal: "다시 보정해야 합니다", retry: "다시 보정합니다", calibrated: { headline: "보정되었습니다", action: "위치가 어긋나면 다시 보정하세요" },
        collecting: { headline: "보정하고 있습니다", move: "천천히 8자를 그리세요", Apart: "트래커와 컨트롤러를 겹친 채로 움직이세요", Small: "8자를 더 크게 그리세요" }, saving: "잠시 기다리세요",
        completed: { ready: "준비되었습니다", readyAction: "대시보드를 닫고 트래커의 위치를 확인하세요", headline: "보정이 완료되었습니다",
          waitAction: "테두리가 있는 트래커를 카메라가 바깥쪽을 향하도록 가슴 앞에 드세요", faultAction: "테두리가 있는 트래커의 안내를 메인 창에서 확인하세요" },
        failed: "보정하지 못했습니다", reason: { GripSlipped: "트래커와 컨트롤러가 어긋나지 않게 잡으세요", AxisConflict: "다시 시도하세요. 또 실패하면 문제를 신고하세요.", SpaceChanged: "플레이 영역을 바꾸지 말고 다시 시도하세요" },
        otherReason: "다시 천천히 8자를 그리세요", saveFailed: "결과를 저장하지 못했습니다",
        saveAction: (prev) => (prev ? "이전 결과를 사용하고 있습니다. " : "") + "여유 공간을 확인한 후 다시 저장하세요" + (prev ? "." : ""), saveAgain: "다시 저장",
      },
    },
  }[lang];

  window.OpenUTL10n = T; // for l10n-fit.js

  const merge = (to, from) => {
    for (const [k, v] of Object.entries(from || {})) {
      if (k === "__proto__" || k === "constructor" || k === "prototype") continue;
      if (v && typeof v === "object" && !Array.isArray(v) && Object.hasOwn(to, k) && to[k] && typeof to[k] === "object") merge(to[k], v);
      else to[k] = v;
    }
  };
  const X = window.OpenUTText, C = window.OpenUTCalib, M = window.OpenUTWrap;
  if (X) {
    const word = X.cardWord;
    merge(X.words, T.words);
    X.label = T.label;
    X.battery = T.battery;
    if (T.tracking) X.tracking = T.tracking;
    if (T.cardWord) X.cardWord = (d) => T.cardWord[word(d)] || word(d);
    for (const k of ["hubLine", "clientWifi", "rowHint", "notice", "standby", "recalib"]) if (T[k]) X[k] = T[k];
    for (const k of ["health", "advice"]) merge(X[k], T[k]);
  }
  if (C) merge(C.words, T.calib);

  // Line breaking (languages.md 3.2; localization.md 5.3). en, ko: at a space (U+0020 only); a word wider than the line
  // is cut where the line is full. zh-Hans, zh-Hant: at any character, but not before NO_START, not after NO_END, and not inside
  // a run of letters and digits (with the "%" or "…" that belongs to it).
  if (M) {
    const NO_START = new Set("，。、！？：；）》”」』…%"), NO_END = new Set("（《“「『");
    const RUN = /[0-9A-Za-z.\-%…\u00A0]/;
    const measure = M.measure;
    const cut = (font, width, s, out) => {
      let cur = "";
      for (const c of s) { if (cur && measure(font, cur + c) > width) { out.push(cur); cur = ""; } cur += c; }
      return cur;
    };
    const units = (line) => {
      if (!lang.startsWith("zh-")) return line.split(" ").map((w, i) => (i ? " " + w : w));
      const u = [];
      for (const c of line) {
        const last = u[u.length - 1], end = last && last[last.length - 1];
        if (last && (NO_START.has(c) || NO_END.has(end) || (RUN.test(c) && RUN.test(end)) || c === N || end === N)) u[u.length - 1] += c;
        else u.push(c);
      }
      return u;
    };
    M.wrap = (text, font, width) => {
      const out = [];
      for (const line of text.replace(/\|/g, "").split("\n")) {
        let cur = "";
        for (const u of units(line)) {
          if (measure(font, cur + u) <= width) { cur += u; continue; }
          if (cur) out.push(cur.trimEnd());
          const w = u.replace(/^ /, "");
          cur = measure(font, w) <= width ? w : cut(font, width, w, out);
        }
        out.push(cur);
      }
      return out;
    };
  }
})();

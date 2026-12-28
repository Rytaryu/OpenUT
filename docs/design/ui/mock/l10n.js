// The mockups in another language (docs/design/ui/languages.md; #1179). Load it after text.js, calib.js, wrap.js
// and l10n-text.js, and before scenarios.js and the script of the page. ?lang=en, zh-Hans, zh-Hant or ko replaces the words,
// the font and the line breaking; without ?lang nothing changes. The words are the texts of docs/design/ui/text/*.toml
// (#1187, #1190), which l10n-text-build.js copies to l10n-text.js. The languages without texts there have drafts.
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
  // The languages with texts in the .toml files. t(id, values) is the text of "<file>.<item>" with its {names} filled in.
  const texts = (window.OpenUTCatalog || {})[lang];
  const t = (id, values) => {
    if (!Object.hasOwn(texts, id)) throw new Error(`${id} (${lang}) is not in l10n-text.js: run l10n-text-build.js`);
    return texts[id].replace(/\{(\w+)\}/g, (all, name) => (values && Object.hasOwn(values, name) ? String(values[name]) : all));
  };
  // The headline of a notice that also stands for `more` others (0: none).
  const merged = (id, values, more) => (more ? t(`${id}_${more === 1 ? "one" : "many"}`, { ...values, count: more }) : t(id, values));
  const lost = (tracker, more) => (more ? merged("notice.connection_lost", { tracker }, more) : t("common.connection_lost", { tracker }));
  // "The play area changed". Not in the .toml files: the app does not show this notice yet (notify.md 2.6).
  const RECALIB = { en: "The play area changed", "zh-Hans": "游玩区已更改", "zh-Hant": "遊玩區已變更" };
  const catalog = () => ({
    label: (d) => (!d.tail ? t(d.host ? "common.tracker_host" : "common.tracker") : d.hub ? t("common.tracker_number_tail", { number: d.hub, tail: d.tail }) : t("common.tracker_tail", { tail: d.tail })),
    rowName: (number) => (number ? t("main_window.tracker_name", { number }) : t("main_window.tracker_name_only")),
    tracking: (tracking, total) => t("main_window.tracking_count", { tracking, total }),
    battery: (tracker, percent, more) => ({ headline: merged("notice.battery_low_percent", { tracker, percent }, more), action: t("notice.charge") }),
    standby: (tracker, more) => ({ headline: lost(tracker, more), action: t("common.press_power_button") }),
    recalib: RECALIB[lang] && { headline: RECALIB[lang], action: t("calibration.retrying") },
    cardWord: { "電源オフ": t("main_window.state_off"), "未接続": t("main_window.state_disconnected"), "異常": t("main_window.state_fault"), "準備中": t("main_window.state_preparing"), "位置を推定中": t("main_window.state_estimating"), "同期中": t("main_window.state_syncing"), "USB接続": t("main_window.state_usb"), "接続済み": t("main_window.state_connected") },
    notice: (rule, stage, tracker, host, o) => {
      const more = o && o.more, duration = t("common.duration_minutes", { minutes: Math.floor(((o && o.wait) || 60) / 60) });
      const [headline, action] = {
        "R1 Raised": () => [merged("notice.tracking_not_started", {}, more), t("notice.restart_tracker", { tracker: host })],
        "R1 Escalated": () => [merged("notice.tracking_still_not_started", {}, more), t("notice.restart_tracker", { tracker: host })],
        "R1 Resolved": () => [merged("notice.tracking_started", {}, more), null],
        "R2 Raised": () => [merged("notice.preparing_slowly", { tracker }, more), t("notice.wait_near_host", { host })],
        "R3 Raised": () => [merged("notice.tracker_not_started", { tracker }, more), t("notice.show_cameras")],
        "R4 Raised": () => [lost(tracker, more), t("notice.check_power")],
        "R4 Resolved": () => [merged("notice.connected", { tracker }, more), null],
        "R5 Raised": () => [merged("notice.tracking_stopped", { tracker, duration }, more), t("common.check_camera")],
      }[`${rule} ${stage}`]();
      return { headline, action };
    },
    hubLine: t("main_window.start_hub"),
    health: { Unreadable: t("common.restart_openut"), Stalled: t("main_window.restart_hub"), FormatMismatch: t("main_window.update_openut") },
    advice: {
      powerOn: { headline: t("main_window.waiting_for_trackers"), action: t("main_window.power_on_trackers") },
      retry: { headline: t("main_window.no_tracker_connected"), action: t("main_window.restart_trackers_or_pair") },
      pair: { headline: t("main_window.no_tracker_connected"), action: t("main_window.pair_trackers") },
      reconnect: { headline: t("main_window.no_tracker_connected"), action: t("main_window.restart_trackers") },
      firstPair: { headline: t("main_window.no_paired_tracker"), action: t("main_window.pair_trackers") },
      firstPairHub: { headline: t("main_window.no_paired_tracker"), action: t("main_window.pair_in_hub") },
      unknownHost: { headline: t("common.connected_before_start"), action: t("main_window.restart_all_trackers") },
    },
    clientWifi: (tracker) => ({ headline: t("main_window.tracker_not_linked", { tracker }), action: t("main_window.restart_tracker") }),
    rowHint: (d) => ({
      standby: { lead: null, action: t("main_window.turn_on_tracker") },
      identify: { lead: null, action: t("main_window.still_preparing") },
      loss: { lead: t("main_window.tracking_stopped", { duration: t("common.duration_minutes", { minutes: Math.floor((d.lostS || 0) / 60) }) }), action: t("common.check_camera") },
    }[d.hint] || null),
    words: {
      overall: { ok: t("main_window.overall_ok"), wait: t("main_window.overall_waiting"), fault: t("main_window.overall_fault") },
      dongle: { on: t("main_window.dongle_connected"), off: t("main_window.dongle_disconnected") }, dongleName: t("main_window.dongle"),
      space: { map: { name: t("main_window.tracker_map"), ok: t("main_window.map_ready"), wait: t("main_window.map_creating"), fault: t("main_window.map_needed"), unconfirmed: t("common.checking") },
               calib: { name: t("main_window.calibration"), ok: t("main_window.calibration_done"), wait: t("main_window.calibration_running"), fault: t("main_window.calibration_needed") } },
      ops: { pair: { name: t("common.pairing"), button: t("main_window.new_pairing") }, setup: { name: t("common.setup"), button: t("main_window.start_setup") } },
      cols: { tracker: t("main_window.column_tracker"), state: t("main_window.column_state"), battery: t("main_window.column_battery"), firmware: t("main_window.column_firmware"), actions: t("main_window.column_action") },
      allOff: t("main_window.power_off_all"), powerOff: t("main_window.power_off"), unpair: t("common.unpair"), settings: t("common.settings"), pickFolder: t("main_window.choose_folder"), back: t("common.back"),
      frame: { minimize: t("main_window.minimize"), maximize: t("main_window.maximize"), restore: t("main_window.restore"), close: t("common.quit") },
      pairCloseFailed: t("main_window.pairing_not_closed"),
      powerFail: (tracker) => ({ headline: t("main_window.power_off_failed", { tracker }), action: t("common.use_power_button") }),
      set: {
        title: t("common.settings"), close: t("common.close"),
        nav: { general: t("settings.general"), steamvr: "SteamVR", report: t("settings.report"), about: t("settings.version") },
        language: t("settings.language"), languageAuto: t("settings.language_auto"),
        languageFailed: t("settings.language_font_failed"),
        autostart: t("settings.start_with_windows"), notifyVr: t("settings.notify_in_vr"), notifyDesktop: t("settings.notify_on_desktop"),
        freq: t("settings.power_frequency"), freqs: [t("settings.power_frequency_50"), t("settings.power_frequency_60")], estimate: t("settings.estimate_position"),
        // Chinese and Korean come with their voice lines (#1284); until then, no text.
        setupVoice: Object.hasOwn(texts, "settings.setup_voice_guide") ? t("settings.setup_voice_guide") : undefined, on: t("settings.on"), off: t("settings.off"),
        docs: { name: t("settings.help"), button: t("settings.open_github") }, license: { name: t("settings.licenses"), button: t("settings.open_folder") },
        freqPending: t("settings.power_frequency_pending"), saveFailed: t("common.save_failed"),
        licenseMissing: t("settings.licenses_missing"), licenseCannotOpen: t("settings.licenses_not_opened"),
      },
      dlg: {
        hub: { title: t("common.hub_running"), body: t("common.quit_hub_and_retry"), ok: t("common.close") },
        dongle: { title: t("common.dongle_missing"), body: t("common.connect_dongle_and_retry"), ok: t("common.close") },
        stopHub: { title: t("common.hub_started"), body: t("common.quit_hub_and_restart"), ok: t("common.close") },
        stopData: { title: t("common.dongle_fault"), body: t("common.restart_openut"), ok: t("common.close") },
        stopDongle: { title: t("common.dongle_stopped"), body: t("common.connect_dongle_and_restart"), ok: t("common.close") },
        busyPair: { title: t("common.pairing_running"), body: t("common.retry_after_pairing"), ok: t("common.close") },
        busySetup: { title: t("common.setup_running"), body: t("common.retry_after_setup"), ok: t("common.close") },
        busyPower: { title: t("common.powering_off"), body: t("common.retry_after_power_off"), ok: t("common.close") },
        busyUnpair: { title: t("common.unpairing"), body: t("common.retry_after_unpairing"), ok: t("common.close") },
      },
      pair: {
        title: t("common.pairing"), steps: [t("common.press_power_button"), t("dialogs.hold_power_button")],
        full: [t("dialogs.pairing_full"), t("dialogs.unpair_unused")], fullFive: [t("dialogs.pairing_full"), t("dialogs.unpair_unused")],
        ended: [t("dialogs.pairing_ended"), t("dialogs.pair_again")], remove: t("common.unpair"), done: t("dialogs.pairing_done"),
        unpairFailed: t("common.unpair_failed"),
      },
      setup: {
        title: t("common.setup"), steps: [t("setup.step_tracker"), t("setup.step_still"), t("setup.step_center"), t("setup.step_low"), t("setup.step_high"), t("setup.step_result")],
        identify: t("setup.identify_tracker"), identifyNote: t("setup.replace_existing_map"),
        starting: t("setup.hold_tracker_still"),
        center: t("setup.select_room_center"), centerNote: t("setup.hold_at_chest"),
        lowIntro: t("setup.crouch"), highIntro: t("setup.stand_up"),
        scan: t("setup.swing_tracker"), turn: t("setup.turn_right"),
        hint: { slow: t("setup.move_slowly"), room: t("setup.point_camera_into_room"), level: t("setup.hold_level") },
        lost: t("setup.tracking_lost"), lostNext: t("setup.hold_still_to_recover"),
        dist: t("setup.distance_about_150_cm"), height: t("setup.height_minimum_120_cm"),
        scanned: t("setup.scan_finished"), overall: (quality) => t("setup.scan_summary", { quality }), quality: { good: t("setup.quality_good"), fair: t("setup.quality_fair"), poor: t("setup.quality_poor"), unknown: t("setup.quality_unknown") },
        saving: t("setup.saving_map"), saved: t("setup.map_saved"), savedNext: t("setup.calibrate_in_dashboard"),
        unconfirmed: t("setup.confirming_save"), unconfirmedNext: t("setup.wait"),
        unknown: t("setup.save_could_not_be_confirmed"), unknownNext: t("setup.retry_if_tracking_does_not_start"),
        saveFailed: t("setup.map_save_failed"), again: t("setup.retry_setup"),
        cancelled: t("setup.map_absent"), cancelledPending: t("setup.checking_previous_map"), cancelledKept: t("setup.map_unchanged"),
        fail: {
          host: (tracker) => t("common.connection_lost", { tracker }), hub: t("setup.hub_stopped_setup"), dongle: t("setup.dongle_removed_stopped_setup"),
          data: t("setup.dongle_fault_stopped_setup"), noPose: t("setup.tracker_did_not_track"),
          timeout: t("setup.setup_timed_out"), lost: t("setup.tracking_did_not_recover"),
          quality: t("setup.not_enough_scan"),
          qualityMissing: t("setup.quality_not_confirmed"),
        },
        failNext: {
          host: t("setup.retry_setup"), hub: t("common.quit_hub_and_restart"), dongle: t("common.connect_dongle_and_restart"),
          data: t("common.restart_openut"), noPose: t("setup.point_camera_and_retry"), timeout: t("setup.retry_setup"), lost: t("setup.retry_setup"),
          quality: t("setup.retry_setup"), qualityMissing: t("setup.retry_setup"),
        },
        cancel: t("setup.cancel"), close: t("common.close"), retry: t("common.retry"),
        noTracker: { title: t("setup.no_tracker_connected"), body: t("setup.retry_after_tracker_power"), ok: t("common.close") },
        adopted: { title: t("common.connected_before_start"), body: t("setup.restart_tracker_and_retry"), ok: t("common.close") },
      },
      exit: {
        title: t("dialogs.trackers_are_on"), cancel: t("dialogs.cancel"), restart: t("dialogs.restart"), off: t("dialogs.power_off_and_quit"),
        quitTitle: t("dialogs.quit_question"), quit: t("common.quit"), offing: t("common.powering_off"),
        failed: (n) => ({ title: t(n === 1 ? "dialogs.power_off_failed_one" : "dialogs.power_off_failed_many", { count: n }), body: t("common.use_power_button"), ok: t("common.quit") }),
      },
      rel: {
        strip: t("main_window.new_version"), check: t("settings.check_for_updates"), newer: t("settings.new_version"), update: t("settings.update_and_restart"),
        page: t("settings.open_download_page"), cancel: t("common.stop"), preparing: t("settings.preparing_update"), restarting: t("settings.restarting"),
        beta: { name: t("settings.receive_beta"), desc: t("settings.beta_description"),
                stay: t("settings.beta_waiting"), stable: t("settings.open_stable_page") },
        why: { steamvr: t("common.quit_steamvr_and_press_again"), notInstalled: t("settings.install_from_download_page"),
               clock: t("settings.adjust_clock_and_press_again") },
        fail: { verify: t("settings.download_invalid"), place: t("settings.update_failed") },
        vr: {
          openut: t("settings.openut_driver"), registered: t("settings.driver_registered"), unregistered: t("settings.driver_not_registered"), noVr: t("common.steamvr_not_found"), checking: t("common.checking"),
          register: t("settings.register"), unregister: t("settings.unregister"), hub: t("settings.hub_driver"), enabled: t("settings.hub_driver_enabled"), disabled: t("settings.hub_driver_disabled"), none: t("settings.hub_driver_absent"),
          disable: t("common.disable"), restore: t("settings.enable"), howto: t("common.open_steps"),
          restartVr: t("settings.driver_changes_after_restart"), quitVr: t("common.quit_steamvr_and_press_again"),
          regFailed: t("settings.register_failed"),
          hubErr: { record: t("common.hub_driver_not_switched"), write: t("common.steamvr_settings_not_written") },
        },
        hubAsk: { title: t("dialogs.hub_driver_is_on"), ok: t("common.disable"), later: t("dialogs.not_now"), never: t("dialogs.never_ask"),
                  body: t("dialogs.hub_driver_explained") },
        report: {
          file: t("settings.report_file"), make: t("settings.create_report"), send: t("settings.send_report"), sendButton: t("settings.open_github"), making: t("settings.creating_report"),
          done: t("settings.report_created"), failed: t("settings.report_failed"),
          notOpened: t("settings.report_folder_failed"),
        },
      },
    },
    calib: {
      hold: t("calibration.hold_together"),
      steps: { hold: t("calibration.hold_step"), eight: t("calibration.figure_step") },
      start: t("calibration.start"), finish: t("common.done"), again: t("common.retry"), back: t("common.back"), stop: t("common.stop"),
      left: (seconds) => t("calibration.remaining", { seconds }), needed: t("calibration.needed"), recal: t("calibration.recalibration_needed"), retry: t("calibration.retrying"),
      calibrated: { headline: t("calibration.calibrated"), action: t("calibration.retry_if_offset") },
      collecting: { headline: t("calibration.running"), move: t("calibration.move_figure_eight"), Apart: t("calibration.keep_together"), Small: t("calibration.move_larger") },
      saving: t("calibration.wait"),
      completed: {
        ready: t("calibration.ready"), readyAction: t("calibration.check_position"), headline: t("calibration.completed"),
        waitAction: t("calibration.show_outlined_cameras"),
        faultAction: t("calibration.check_outlined_tracker"),
      },
      failed: t("calibration.failed"),
      reason: {
        NoMotion: t("calibration.move_figure_eight"), Small: t("calibration.move_larger"), Uncorrelated: t("calibration.keep_together"),
        ScaleOutOfRange: t("calibration.keep_together"), GripSlipped: t("calibration.grip_slipped"),
        AxisMismatch: t("calibration.retry_again"), AxisConflict: t("calibration.retry_and_report"),
        SpaceChanged: t("calibration.keep_play_area"), SpaceUnavailable: t("calibration.restart_steamvr"),
      },
      otherReason: t("calibration.retry_slowly"), saveFailed: t("calibration.save_failed"),
      saveAction: (prev) => (prev ? t("calibration.save_again_using_previous") : t("calibration.save_again")),
      saveAgain: t("calibration.retry_save"),
    },
  });
  // Drafts to check the layout with, until #1190 writes the real texts.
  const draft = {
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
  };
  const T = texts ? catalog() : draft[lang];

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
    for (const k of ["hubLine", "clientWifi", "rowHint", "notice", "standby", "recalib", "rowName"]) if (T[k]) X[k] = T[k];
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

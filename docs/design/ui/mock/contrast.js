// Usage: node docs/design/ui/mock/contrast.js   (prints the table in m1.md, chapter 9)
// Contrast ratios (WCAG 2) for the colour pairs of the 7th version. Text needs 4.5, marks and outlines 3.
const hex = (h) => { const n = parseInt(h.slice(1), 16); return [(n >> 16) & 255, (n >> 8) & 255, n & 255]; };
const lin = (c) => { c /= 255; return c <= 0.04045 ? c / 12.92 : Math.pow((c + 0.055) / 1.055, 2.4); };
const L = (rgb) => 0.2126 * lin(rgb[0]) + 0.7152 * lin(rgb[1]) + 0.0722 * lin(rgb[2]);
const over = (fg, a, bg) => fg.map((c, i) => Math.round(c * a + bg[i] * (1 - a)));
const ratio = (a, b) => { const x = L(a), y = L(b); return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05); };
const t = {
  bg: '#141821', panel: '#1C212B', panel2: '#262C38', line: '#2F3644', ink: '#ECEFF4', ink2: '#A2ABBA', muted: '#8B94A4',
  idle: '#6B7588', darkBody: '#252B36', onInk: '#10131A', ok: '#45C486', wait: '#4BA3FF', fault: '#FF7266', onState: '#10131A',
};
const rows = [];
const show = (c) => (Array.isArray(c) ? '#' + c.map((v) => v.toString(16).padStart(2, '0')).join('').toUpperCase() : c);
const add = (what, kind, fg, bg, need) => {
  const r = ratio(Array.isArray(fg) ? fg : hex(fg), Array.isArray(bg) ? bg : hex(bg));
  rows.push([what, kind, show(fg), show(bg), r.toFixed(1), need, r >= need ? 'OK' : 'NG']);
};
// Main window
add('文字 / 背景', '文字', t.ink, t.bg, 4.5);
add('文字 / パネル・表', '文字', t.ink, t.panel, 4.5);
add('文字 / メニュー・指を置いたボタン', '文字', t.ink, t.panel2, 4.5);
add('見出しの列・シリアル番号の前の部分・灰色の値 / 表', '文字', t.ink2, t.panel, 4.5);
add('台数の文字 / 背景', '文字', t.ink2, t.bg, 4.5);
add('灰色の状態の語 / 表', '文字', t.muted, t.panel, 4.5);
add('接続済み・正常の文字 / パネル・表', '文字', t.ok, t.panel, 4.5);
add('同期中・待機中の文字 / パネル・表', '文字', t.wait, t.panel, 4.5);
add('異常の文字 / パネル・表', '文字', t.fault, t.panel, 4.5);
add('「フォルダーを選ぶ」の文字 / ボタン', '文字', t.onInk, t.ink, 4.5);
add('メニューの項目（指を置いたとき）/ その背景', '文字', t.ink, t.line, 4.5);
add('ボタンの枠 / パネル', '図形', t.idle, t.panel, 3);
add('ボタンの枠 / 背景（すべてオフにする）', '図形', t.idle, t.bg, 3);
add('異常の印の「!」/ 異常の色', '図形', t.onState, t.fault, 3);
add('正常・待機中・異常の印 / 表', '図形', t.ok, t.panel, 3);
add('　（待機中）', '図形', t.wait, t.panel, 3);
add('　（異常）', '図形', t.fault, t.panel, 3);
add('灰色の印 / 表', '図形', t.muted, t.panel, 3);
add('未接続の印・トラッカーの輪郭 / 表', '図形', t.idle, t.panel, 3);
add('つながったトラッカー・ドングルの胴 / 表', '図形', t.ink, t.panel, 3);
add('ドングルの列の名前（ドングル、トラッカーマップ、キャリブレーション）/ パネル', '文字', t.ink2, t.panel, 4.5);
add('つながったトラッカーの中の枠と点 / 胴', '図形', t.panel, t.ink, 3);
add('灰色のトラッカーの胴 / 表', '図形', t.muted, t.panel, 3);
add('灰色のトラッカーの中の枠と点 / 胴', '図形', t.panel, t.muted, 3);
add('未接続のトラッカーの中の枠と点 / 胴', '図形', t.idle, t.darkBody, 3);
add('★ / 表', '図形', t.ink, t.panel, 3);
add('電源・メニュー・歯車のボタン、USB の印 / 表・パネル', '図形', t.ink2, t.panel, 3);
add('メニューのボタン（開いているとき）/ その背景', '図形', t.ink, t.panel2, 3);
// The advice under a row and the standby mark (m1.md 2.5; #648)
add('行の案内の文字 / 行の案内の帯', '文字', t.ink, t.panel2, 4.5);
add('スタンバイの印 / 表', '図形', t.ink2, t.panel, 3);
add('スタンバイの語 / 表', '文字', t.ink, t.panel, 4.5);
// Settings, dialogs, pairing (screens.md, chapter 5)
add('設定: サイドバーの選んだ項目・印 / その背景', '文字', t.ink, t.panel, 4.5);
add('設定: サイドバーのほかの項目 / 背景', '文字', t.ink2, t.bg, 4.5);
add('設定: 「オン」「オフ」・バージョン / 行', '文字', t.ink2, t.panel, 4.5);
add('設定: スイッチ（オン）の地 / 行', '図形', t.ink, t.panel, 3);
add('設定: スイッチ（オン）のつまみ / 地', '図形', t.panel, t.ink, 3);
add('設定: スイッチ（オフ）の輪郭とつまみ / 行', '図形', t.idle, t.panel, 3);
add('設定: 2 択の選んだ側の文字 / その地', '文字', t.onInk, t.ink, 4.5);
add('設定: 2 択の枠 / 行', '図形', t.idle, t.panel, 3);
add('設定: 行の下の 1 行 / 行', '文字', t.ink2, t.panel, 4.5);
// #1179 (languages.md 1.4): the language row. Its list has the ground of the other popups.
add('設定: 言語の部品の文字と名前の画像 / 行', '文字', t.ink, t.panel, 4.5);
add('設定: 言語の部品の地球と山形 / 行', '図形', t.ink2, t.panel, 3);
add('　（一覧を開いているとき、指を置いたとき）', '図形', t.ink2, t.panel2, 3);
add('設定: 言語の一覧の文字、名前の画像、選んだ印 / 一覧', '文字', t.ink, t.panel2, 4.5);
add('　（指を置いた行）', '文字', t.ink, t.line, 4.5);
add('設定: 行の下の 1 行の印（待機中）/ 行', '図形', t.wait, t.panel, 3);
add('設定: 行の下の 1 行の印（異常）/ 行', '図形', t.fault, t.panel, 3);
add('ダイアログ: 題 / ダイアログ', '文字', t.ink, t.panel, 4.5);
add('ダイアログ: 1 行 / ダイアログ', '文字', t.ink2, t.panel, 4.5);
add('ペアリング: 手順の番号 / ダイアログ', '文字', t.ink2, t.panel, 4.5);
add('ペアリング: ライトの印（青）/ ダイアログ', '図形', t.wait, t.panel, 3);
// The pairing cards (screens.md 4.3, #521): only connected trackers, on panel-2 with a solid ok edge drawn inside; the
// card that waits for the next one, on bg with a dashed wait edge that does not blink.
add('ペアリング: 待っているカードの破線（明滅しない）/ カードの地', '図形', t.wait, t.bg, 3);
add('ペアリング: 待っているカードの破線（明滅しない）/ ダイアログ', '図形', t.wait, t.panel, 3);
add('ペアリング: 待っているカードのライトの印（いちばん明るいとき）/ カードの地', '図形', t.wait, t.bg, 3);
add('ペアリング: 待っているカードのライトの印（いちばん暗いとき。不透明度 0.65）/ カードの地', '図形', over(hex(t.wait), 0.65, hex(t.bg)), t.bg, 3);
add('ペアリング: カードのシリアル番号の前の部分 / カード', '文字', t.ink2, t.panel2, 4.5);
add('ペアリング: カードのシリアル番号の末尾 / カード', '文字', t.ink, t.panel2, 4.5);
add('ペアリング: トラッカーの胴 / カード', '図形', t.ink, t.panel2, 3);
add('ペアリング: カードの縁 / カード', '図形', t.ok, t.panel2, 3);
add('ペアリング: カードの縁 / ダイアログ', '図形', t.ok, t.panel, 3);
add('ペアリング: シリアル番号が分からないカードの「—」/ カード', '文字', t.ink2, t.panel2, 4.5);
add('ペアリング: カードの解除のボタン / カード', '図形', t.ink2, t.panel2, 3);
add('ペアリング: カードの解除のボタン（指を置いたとき）/ その地', '図形', t.ink, t.line, 3);
// No free slot: the list of records of trackers that are not connected (screens.md 4.3, #521), on panel-2.
add('ペアリング: 記録の一覧のシリアル番号の前の部分・「—」/ 一覧の地', '文字', t.ink2, t.panel2, 4.5);
add('ペアリング: 記録の一覧のシリアル番号の末尾 / 一覧の地', '文字', t.ink, t.panel2, 4.5);
add('ペアリング: 記録の一覧のトラッカーの輪郭（暗い絵）/ 一覧の地', '図形', t.idle, t.panel2, 3);
add('ペアリング: 記録の一覧の「ペアリングを解除」の文字 / 一覧の地', '文字', t.ink, t.panel2, 4.5);
add('ペアリング: 記録の一覧の「ペアリングを解除」の枠線 / 一覧の地', '図形', t.idle, t.panel2, 3);
add('ペアリング: 記録の一覧の「ペアリングを解除」の文字（指を置いたとき）/ その地', '文字', t.ink, t.line, 4.5);
add('表: 電源を切っている印 / 表', '図形', t.ink2, t.panel, 3);
add('表: 押せない電源のボタン / 表', '図形', t.idle, t.panel, 3);
// The row's unpair button (screens.md 3.2, #500) and the tooltip that names it.
add('表: 解除のボタン / 表', '図形', t.ink2, t.panel, 3);
add('表: 解除のボタン（指を置いたとき）/ その地', '図形', t.ink, t.panel2, 3);
add('表: ボタンの名前（ツールチップ）/ その地', '文字', t.ink, t.panel2, 4.5);
add('押せない「すべてオフにする」の文字 / 背景', '文字', t.muted, t.bg, 4.5);
add('終了のダイアログ: 切れなかったトラッカーの呼び名 / 一覧の地', '文字', t.ink, t.panel2, 4.5);
// The strip at the top of the window (m1.md 2.1.1, #521) and the back button of the settings screen (screens.md 2.2).
// The × under the pointer and pressed takes the red of Windows' close button, with a white ×.
add('帯: 「OpenUT」/ 帯', '文字', t.ink2, t.bg, 4.5);
add('帯: ボタンのアイコン / 帯', '図形', t.ink2, t.bg, 3);
add('帯: 最小化・最大化のアイコン（指を置いたとき）/ その地', '図形', t.ink, t.panel2, 3);
add('帯: × のアイコン（指を置いたとき）/ その地', '図形', '#FFFFFF', '#C42B1C', 3);
add('帯: × のアイコン（押しているとき）/ その地', '図形', '#FFFFFF', '#A1251A', 3);
add('帯: ボタンの名前（ツールチップ）/ その地', '文字', t.ink, t.panel2, 4.5);
add('設定: 戻るボタン / 背景', '図形', t.ink2, t.bg, 3);
add('設定: 戻るボタン（指を置いたとき）/ その地', '図形', t.ink, t.panel2, 3);
// Setup (setup.md, chapter 7). fair: the middle grade of the scan result; waitFill: the share of the current area.
const fair = '#F2A541', waitFill = '#356BA6';
add('セットアップ: いますること・題 / パネル', '文字', t.ink, t.panel, 4.5);
add('セットアップ: 次にすること / パネル', '文字', t.ink2, t.panel, 4.5);
add('セットアップ: ヒントの文字 / ヒントの地', '文字', t.ink, t.panel2, 4.5);
add('セットアップ: ヒントの印（青）/ ヒントの地', '図形', t.wait, t.panel2, 3);
add('セットアップ: いまの手順の番号 / 青の丸', '文字', t.onState, t.wait, 4.5);
add('セットアップ: 済んだ手順の印 / 緑の丸', '図形', t.onState, t.ok, 3);
add('セットアップ: 止まった手順の番号 / 赤の丸', '文字', t.onState, t.fault, 4.5);
add('セットアップ: これからの手順の輪 / 背景', '図形', t.idle, t.bg, 3);
add('セットアップ: これからの手順の名前 / 背景', '文字', t.ink2, t.bg, 4.5);
// The scan view (setup.md 4.2): the ring on the field. The field runs from the panel colour (centre) to bg (edge); the
// ring lies on bg. The dots (r 5) are wider than the track (4), so they meet the field around it.
add('セットアップ: 輪の点（まだ）/ スキャンの地（輪のあたり）', '図形', t.idle, t.bg, 3);
add('セットアップ: 輪の済んだ部分（緑）/ スキャンの地（輪のあたり）', '図形', t.ok, t.bg, 3);
add('セットアップ: 輪の数えている部分（青）/ スキャンの地（輪のあたり）', '図形', t.wait, t.bg, 3);
// The tracker model (setup.md 4.7), on the lightest part of the field (panel). Some face is always within about 22.5 deg
// of the viewer; the light is 49.5 deg from the viewer, so that face gets at least cos(72 deg) of the light:
// 0.48 + 0.56 x 0.31 = 0.65 of its colour (grey: flat light, 0.62 + 0.2 x 0.31 = 0.68).
// The tracker model (setup.md 4.7): its faces are shaded by the pose, so the poses of the scan are tried (swing up to
// 180 deg in any direction, tilt up to 90 deg either way) and the darkest case is shown: the brightest visible face of
// the front cover while the front is towards the viewer (a swing up to 90 deg; beyond it the model is seen from the end
// or the back), and of the whole model (cover, band, plate, back) in any pose.
const T3 = (() => {
  const vm = require('vm'), fs = require('fs'), ctx = { window: {}, Math, Array, Set, Object, Number };
  vm.createContext(ctx);
  vm.runInContext(fs.readFileSync(require('path').join(__dirname, 'tracker3d.js'), 'utf8'), ctx);
  return ctx.window.OpenUTTracker3D;
})();
const worst = (look, parts, most) => {
  let low = null;
  for (let x = -180; x <= 180; x += 15) for (let y = -180; y <= 180; y += 15) {
    if (Math.hypot(x, y) > most) continue;
    for (let r = -90; r <= 90; r += 30) {
      const { out } = T3.layout(T3.fromAim({ x, y }, r), 200, 200, 2, look);
      let best = null;
      for (const f of out.body.concat(out.plate)) {
        if (!parts.includes(f.part)) continue;
        const c = f.col.match(/\d+/g).map(Number);
        if (!best || L(c) > L(best)) best = c;
      }
      if (best && (!low || L(best) < L(low))) low = best;
    }
  }
  return low;
};
// A camera: its dark window is outlined by the bevel around it, whose side towards the light is lit; the brightest piece
// of the bevel against the window, in the pose where it is darkest (of the poses where the camera is drawn).
const lens = (() => {
  let low = null;
  for (let x = -180; x <= 180; x += 15) for (let y = -180; y <= 180; y += 15) {
    if (Math.hypot(x, y) > 180) continue;
    for (let r = -90; r <= 90; r += 30) {
      for (const c of T3.layout(T3.fromAim({ x, y }, r), 200, 200, 2, 'on').lenses) {
        const win = T3.LOOK.on.window.map((v) => Math.round(v * c.sh.k + 255 * c.sh.sp));
        const bev = c.bevel.map((b) => b.col.match(/\d+/g).map(Number)).sort((a, b) => L(b) - L(a))[0];
        if (!low || ratio(bev, win) < ratio(low[0], low[1])) low = [bev, win];
      }
    }
  }
  return low;
})();
add('セットアップ: 模型の前カバーのいちばん明るい面（前面が見る人の側のとき、最も暗い姿勢）/ スキャンの地（中心）', '図形', worst('on', ['shell'], 90), t.panel, 3);
add('セットアップ: 模型のいちばん明るい面（どの姿勢でも、最も暗い姿勢）/ スキャンの地（中心）', '図形', worst('on', ['shell', 'band', 'plate', 'back'], 180), t.panel, 3);
add('　（止めているとき。灰色）', '図形', worst('grey', ['shell', 'band', 'plate', 'back'], 180), t.panel, 3);
add('セットアップ: 模型のカメラの面取りのいちばん明るい所 / カメラの窓（最も暗い姿勢）', '図形', lens[0], lens[1], 3);
add('セットアップ: 右・左への矢印 / 向ける場所の地', '図形', t.ink, t.bg, 3);
// Lost (setup.md 2.5): the fault mark on the model sits on a disc of --bg; the ring is drawn at LOST.dim (0.55).
add('セットアップ: 位置を見失ったときの模型の異常の印 / 印の下の円', '図形', t.fault, t.bg, 3);
add('セットアップ: 印の下の円 / 模型（灰色）のいちばん暗い面', '図形', t.bg, T3.LOOK.grey.shell.map((v) => Math.round(v * T3.LOOK.grey.flat[0])), 3);
add('セットアップ: 位置を見失ったときの輪の済んだ部分（緑を 0.55）/ スキャンの地（輪のあたり）', '図形', over(hex(t.ok), 0.55, hex(t.bg)), t.bg, 3);
add('セットアップ: 位置を見失ったときの左上の異常の印 / パネル', '図形', t.fault, t.panel, 3);
add('セットアップ: エリアが済んだときの縁（緑）/ パネル', '図形', t.ok, t.panel, 3);
// The room as a box (setup.md 4.3): the faces while scanning, then the three grades and the legend of the result.
const doneFill = '#1E3A35', timeoutFill = '#432A2F', okIn = '#3EA776', fairIn = '#CB8D3D', faultIn = '#D6635B';
add('セットアップ: 部屋の箱の線（まだ・済んだ・時間切れの面）/ パネル', '図形', t.idle, t.panel, 3);
add('　（同じ線 / 箱の面と床）', '図形', t.idle, t.bg, 3);
add('セットアップ: いまのエリアの縁（青）/ 箱の面', '図形', t.wait, t.bg, 3);
add('　（同じ縁 / パネル）', '図形', t.wait, t.panel, 3);
add('セットアップ: いまのエリアの進んだ部分 / 箱の面', '図形', waitFill, t.bg, 3);
add('セットアップ: 済んだエリアの印（緑）/ 済んだ面', '図形', t.ok, doneFill, 3);
add('セットアップ: 時間切れのエリアの印（赤）/ 時間切れの面', '図形', t.fault, timeoutFill, 3);
add('セットアップ: 部屋の人とコンピューター / 床', '図形', t.ink2, t.bg, 3);
add('セットアップ: 結果の面（良好）/ パネル', '図形', t.ok, t.panel, 3);
add('セットアップ: 結果の面（普通）/ パネル', '図形', fair, t.panel, 3);
add('セットアップ: 結果の面（悪い）/ パネル', '図形', t.fault, t.panel, 3);
add('セットアップ: 結果の奥の面（良好）/ パネル', '図形', okIn, t.panel, 3);
add('セットアップ: 結果の奥の面（普通）/ パネル', '図形', fairIn, t.panel, 3);
add('セットアップ: 結果の奥の面（悪い）/ パネル', '図形', faultIn, t.panel, 3);
add('セットアップ: 面の印（普通）/ 普通の面', '図形', t.onState, fair, 3);
add('　（奥の面）', '図形', t.onState, fairIn, 3);
add('セットアップ: 面の印（悪い）/ 悪い面', '図形', t.onState, t.fault, 3);
add('　（奥の面）', '図形', t.onState, faultIn, 3);
add('セットアップ: 面の印（分からない）/ 分からない面', '図形', t.ink2, t.panel2, 3);
add('セットアップ: 凡例の語 / パネル', '文字', t.ink, t.panel, 4.5);
add('セットアップ: 普通の印 / パネル', '図形', fair, t.panel, 3);
add('セットアップ: 絵の人とコンピューター / パネル', '図形', t.ink2, t.panel, 3);
add('セットアップ: 絵の視線（青・緑）/ パネル', '図形', t.wait, t.panel, 3);
add('　（緑。水平のとき）', '図形', t.ok, t.panel, 3);
add('　（灰色。水平でないとき）', '図形', t.idle, t.panel, 3);
add('セットアップ: 絵の長さの線 / パネル', '図形', t.idle, t.panel, 3);
add('セットアップ: 絵の長さの数 / パネル', '文字', t.ink, t.panel, 4.5);
add('セットアップ: 上から見た部屋の中心の線 / 部屋の地', '図形', t.idle, t.bg, 3);
add('セットアップ: 上から見た部屋の立つ所（青）/ 部屋の地', '図形', t.wait, t.bg, 3);
add('セットアップ: 上から見た部屋のコンピューター / 部屋の地', '図形', t.ink2, t.bg, 3);
add('セットアップ: ライトの印（緑）/ パネル', '図形', t.ok, t.panel, 3);
// VR notice overlay: rgba(30,34,40,.94) over the worst cases (white and black scenes)
for (const [scene, bg] of [['白い景色', [255, 255, 255]], ['黒い景色', [0, 0, 0]]]) {
  const panel = over(hex('#1E2228'), 0.94, bg);
  add(`VR（${scene}）: 見出し / オーバーレイ`, '文字', '#F3F6FA', panel, 4.5);
  add(`VR（${scene}）: すること / オーバーレイ`, '文字', '#C3CEDC', panel, 4.5);
  add(`VR（${scene}）: 異常の印 / オーバーレイ`, '図形', t.fault, panel, 3);
  add(`VR（${scene}）: 正常の印 / オーバーレイ`, '図形', t.ok, panel, 3);
  add(`VR（${scene}）: 電池の輪郭 / オーバーレイ`, '図形', '#F3F6FA', panel, 3);
  add(`VR（${scene}）: 八の字の点とうしろの線 / オーバーレイ`, '図形', t.wait, panel, 3);
}
// Windows surfaces (taskbar, toast notification): one colour for light and dark
for (const [bar, bg] of [['明るいタスクバー', '#F3F3F3'], ['暗いタスクバー', '#1C1C1C'], ['トースト通知（明るい）', '#F9F9F9'], ['トースト通知（暗い）', '#2C2C2C']]) {
  add(`${bar}: マーク（正常）`, '図形', '#2F9466', bg, 3);
  add(`${bar}: マーク（待機中）`, '図形', '#3A7BD5', bg, 3);
  add(`${bar}: マーク（異常）`, '図形', '#D64A3C', bg, 3);
}
// Behind the scrim of a dialog (screens.md 1.4: #080A0E at 0.62, mixed as sRGB values like egui). The main window is
// dimmed on purpose while a dialog is open and nothing on it is to be read then: a dialog says all it needs itself
// (screens.md 3.6). For reference only: printed in a second table, not counted.
const dim = (c) => over(hex('#080A0E'), 0.62, hex(c));
const refs = [];
const ref = (what, kind, fg, bg) => refs.push([what, kind, show(dim(fg)), show(dim(bg)), ratio(dim(fg), dim(bg)).toFixed(2)]);
ref('幕の向こう: 表の名前 / 表', '文字', t.ink, t.panel);
ref('幕の向こう: シリアル番号の前の部分 / 表', '文字', t.ink2, t.panel);
ref('幕の向こう: 接続済みの文字 / 表', '文字', t.ok, t.panel);
console.log('| 組み合わせ | 種類 | 前 | 後ろ | 比 | 基準 | 結果 |');
console.log('|---|---|---|---|---|---|---|');
for (const r of rows) console.log('| ' + r.join(' | ') + ' |');
console.log('');
console.log('| 幕の向こう（参考。読ませるものを置かない。基準に数えない） | 種類 | 前 | 後ろ | 比 |');
console.log('|---|---|---|---|---|');
for (const r of refs) console.log('| ' + r.join(' | ') + ' |');
const bad = rows.filter((r) => r[6] === 'NG');
console.error(bad.length ? 'NG: ' + bad.map((r) => r[0]).join(', ') : 'all OK');

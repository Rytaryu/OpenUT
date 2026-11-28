// Usage: node docs/design/ui/mock/contrast.js   (prints the table in m1.md, chapter 9)
// Contrast ratios (WCAG 2) for the colour pairs of the 6th version. Text needs 4.5, marks and outlines 3.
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
add('つながったトラッカーの中の枠と点 / 胴', '図形', t.panel, t.ink, 3);
add('灰色のトラッカーの胴 / 表', '図形', t.muted, t.panel, 3);
add('灰色のトラッカーの中の枠と点 / 胴', '図形', t.panel, t.muted, 3);
add('未接続のトラッカーの中の枠と点 / 胴', '図形', t.idle, t.darkBody, 3);
add('★ / 表', '図形', t.ink, t.panel, 3);
add('電源・メニュー・歯車のボタン、USB の印 / 表・パネル', '図形', t.ink2, t.panel, 3);
add('メニューのボタン（開いているとき）/ その背景', '図形', t.ink, t.panel2, 3);
// Settings, dialogs, pairing (screens.md, chapter 5)
add('設定: サイドバーの選んだ項目・印 / その背景', '文字', t.ink, t.panel, 4.5);
add('設定: サイドバーのほかの項目 / 背景', '文字', t.ink2, t.bg, 4.5);
add('設定: 「オン」「オフ」・バージョン / 行', '文字', t.ink2, t.panel, 4.5);
add('設定: スイッチ（オン）の地 / 行', '図形', t.ink, t.panel, 3);
add('設定: スイッチ（オン）のつまみ / 地', '図形', t.panel, t.ink, 3);
add('設定: スイッチ（オフ）の輪郭とつまみ / 行', '図形', t.idle, t.panel, 3);
add('設定: 2 択の選んだ側の文字 / その地', '文字', t.onInk, t.ink, 4.5);
add('設定: 2 択の枠 / 行', '図形', t.idle, t.panel, 3);
add('ダイアログ: 題 / ダイアログ', '文字', t.ink, t.panel, 4.5);
add('ダイアログ: 1 行 / ダイアログ', '文字', t.ink2, t.panel, 4.5);
add('ダイアログ: 台の名前・末尾 / 台の枠', '文字', t.ink, t.bg, 4.5);
add('ダイアログ: シリアル番号の前の部分 / 台の枠', '文字', t.ink2, t.bg, 4.5);
add('ペアリング: 手順の番号 / ダイアログ', '文字', t.ink2, t.panel, 4.5);
add('ペアリング: ライトの印（青）/ ダイアログ', '図形', t.wait, t.panel, 3);
add('ペアリング: 待っている枠の破線（明滅しない）/ 枠の地', '図形', t.wait, t.bg, 3);
add('ペアリング: 待っている枠の破線（明滅しない）/ ダイアログ', '図形', t.wait, t.panel, 3);
add('ペアリング: 待っている枠のライトの印（いちばん明るいとき）/ 枠の地', '図形', t.wait, t.bg, 3);
add('ペアリング: 待っている枠のライトの印（いちばん暗いとき。不透明度 0.65）/ 枠の地', '図形', over(hex(t.wait), 0.65, hex(t.bg)), t.bg, 3);
add('ペアリング: 空いた枠の破線 / ダイアログ', '図形', t.idle, t.panel, 3);
add('ペアリング: 埋まった枠のシリアル番号の前の部分 / 枠', '文字', t.ink2, t.panel2, 4.5);
add('ペアリング: 埋まった枠の末尾 / 枠', '文字', t.ink, t.panel2, 4.5);
add('ペアリング: つながったトラッカーの胴 / 枠', '図形', t.ink, t.panel2, 3);
add('ペアリング: つながっていないトラッカーの輪郭 / 枠', '図形', t.idle, t.panel2, 3);
add('ペアリング: 正常の印 / 枠', '図形', t.ok, t.panel2, 3);
add('ペアリング: 新しい台の縁 / 枠', '図形', t.ok, t.panel2, 3);
add('ペアリング: 枠の × / 枠', '図形', t.ink2, t.panel2, 3);
add('表: 電源を切っている印 / 表', '図形', t.ink2, t.panel, 3);
add('表: 押せない電源のボタン / 表', '図形', t.idle, t.panel, 3);
add('押せない「すべてオフにする」の文字 / 背景', '文字', t.muted, t.bg, 4.5);
// Setup page (setup.md, chapter 3)
add('セットアップ: いますること・名前 / パネル', '文字', t.ink, t.panel, 4.5);
add('セットアップ: 次にすること・済んだ手順の名前 / パネル', '文字', t.ink2, t.panel, 4.5);
add('セットアップ: いまの手順の番号 / 青の丸', '文字', t.onState, t.wait, 4.5);
add('セットアップ: 済んだ手順の印 / 緑の丸', '図形', t.onState, t.ok, 3);
add('セットアップ: 失敗した手順の番号 / 赤の丸', '文字', t.onState, t.fault, 4.5);
add('セットアップ: いまの手順の丸（青）/ パネル', '図形', t.wait, t.panel, 3);
add('セットアップ: 済んだ手順の丸（緑）/ パネル', '図形', t.ok, t.panel, 3);
add('セットアップ: これからの手順の輪 / パネル', '図形', t.idle, t.panel, 3);
add('セットアップ: バーの進んだ部分（青）/ バーの地', '図形', t.wait, t.line, 3);
add('セットアップ: バーの進んだ部分（緑）/ バーの地', '図形', t.ok, t.line, 3);
add('セットアップ: バーの進んだ部分（青）/ パネル', '図形', t.wait, t.panel, 3);
// Calibration on the SteamVR dashboard (notify.md, chapter 3). The page is opaque, on bg.
add('ダッシュボード: 見出し / 背景', '文字', t.ink, t.bg, 4.5);
add('ダッシュボード: すること・残りの秒数 / 背景・枠', '文字', t.ink2, t.bg, 4.5);
add('ダッシュボード: 残りの秒数 / 枠', '文字', t.ink, t.panel, 4.5);
add('ダッシュボード: 状態の印（待機中）/ 背景', '図形', t.wait, t.bg, 3);
add('ダッシュボード: 状態の印（正常）/ 背景', '図形', t.ok, t.bg, 3);
add('ダッシュボード: 状態の印（異常）/ 背景', '図形', t.fault, t.bg, 3);
add('ダッシュボード: 8の字の線 / 枠', '図形', t.ink2, t.panel, 3);
add('ダッシュボード: 8の字の手の位置（青）/ 枠', '図形', t.wait, t.panel, 3);
add('ダッシュボード: 進んだ区切り（青）/ 区切りの地', '図形', t.wait, t.line, 3);
add('ダッシュボード: 塗ったボタンの文字 / ボタン', '文字', t.onInk, t.ink, 4.5);
add('ダッシュボード: 枠線のボタンの枠 / 背景', '図形', t.idle, t.bg, 3);
add('ダッシュボード: 枠線のボタンの文字 / 背景', '文字', t.ink, t.bg, 4.5);
// VR notice overlay: rgba(30,34,40,.94) over the worst cases (white and black scenes)
for (const [scene, bg] of [['白い景色', [255, 255, 255]], ['黒い景色', [0, 0, 0]]]) {
  const panel = over(hex('#1E2228'), 0.94, bg);
  add(`VR（${scene}）: 見出し / オーバーレイ`, '文字', '#F3F6FA', panel, 4.5);
  add(`VR（${scene}）: すること / オーバーレイ`, '文字', '#C3CEDC', panel, 4.5);
  add(`VR（${scene}）: 異常の印 / オーバーレイ`, '図形', t.fault, panel, 3);
  add(`VR（${scene}）: 正常の印 / オーバーレイ`, '図形', t.ok, panel, 3);
  add(`VR（${scene}）: 電池の輪郭 / オーバーレイ`, '図形', '#F3F6FA', panel, 3);
}
// Windows surfaces (taskbar, toast notification): one colour for light and dark
for (const [bar, bg] of [['明るいタスクバー', '#F3F3F3'], ['暗いタスクバー', '#1C1C1C'], ['トースト通知（明るい）', '#F9F9F9'], ['トースト通知（暗い）', '#2C2C2C']]) {
  add(`${bar}: マーク（正常）`, '図形', '#2F9466', bg, 3);
  add(`${bar}: マーク（待機中）`, '図形', '#3A7BD5', bg, 3);
  add(`${bar}: マーク（異常）`, '図形', '#D64A3C', bg, 3);
}
console.log('| 組み合わせ | 種類 | 前 | 後ろ | 比 | 基準 | 結果 |');
console.log('|---|---|---|---|---|---|---|');
for (const r of rows) console.log('| ' + r.join(' | ') + ' |');
const bad = rows.filter((r) => r[6] === 'NG');
console.error(bad.length ? 'NG: ' + bad.map((r) => r[0]).join(', ') : 'all OK');

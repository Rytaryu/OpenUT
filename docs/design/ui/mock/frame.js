// The strip at the top of the main window (m1.md 2.1; screens.md 3.7; #521). OpenUT draws it itself: the window has no
// title bar of Windows (egui: ViewportBuilder::with_decorations(false)). Left: the logo symbol (brand.md 1.2: always the
// same, in the colour for dark grounds; the state is shown by the status panel under it) and "OpenUT"; right: minimize, maximize (restore when maximized) and ×, 46 x 32 each, flush with the right edge. The strip has the window's ground (bg),
// so it runs on into the content with no line. The scrim of a dialog starts under it (screens.md 1.4).
//
// OpenUTFrame.strip(o):
//   o.glyph  ignored since #704 (the mark used to follow the overall state); callers may still pass it.
//   o.hover  "min", "max" or "x": the pointer is on that button. o.tip: also show its name as egui's tooltip does.
//   o.maximized  the window is maximized: the middle button restores.
//   o.press  "x": the button is pressed.
//   o.os     draw the title bar of Windows 11 instead (the look before #521, for comparing).
//   o.restartBtn  plan 2 of screens.md 3.7 only (not taken): a quiet "OpenUTを再起動" button left of the window buttons.
//   o.update  true or "hover": the button "新しいバージョンがあります" left of the window buttons (release.md 2.1; #583).
// Needs icons.js (minimize, maximize, close) and text.js (words.frame).
(function () {
  "use strict";
  const css = `
  .strip { height: 32px; background: var(--bg); display: flex; align-items: center; padding-left: 20px; position: relative;
           -webkit-user-select: none; user-select: none; }
  .strip .mk { width: 16px; height: 16px; }
  .strip .tt { margin-left: 8px; font-size: 12px; line-height: 16px; color: var(--ink-2); }
  .strip .cb { margin-left: auto; display: flex; height: 100%; }
  .strip .cb span { width: 46px; display: grid; place-items: center; color: var(--ink-2); }
  .strip .cb span.hmin, .strip .cb span.hmax { background: var(--panel-2); color: var(--ink); }
  .strip .cb span.hx { background: var(--close-hover); color: #FFFFFF; }
  .strip .cb span.px { background: var(--close-press); color: #FFFFFF; }
  /* "新しいバージョンがあります" (release.md 2.1; #583): a quiet outlined button, left of the window buttons, 12 apart. */
  .strip .up { margin-right: 12px; height: 24px; padding: 0 10px 0 8px; border-radius: 6px; display: flex; align-items: center;
               gap: 6px; font-size: 13px; color: var(--ink-2); box-shadow: inset 0 0 0 1px var(--idle); white-space: nowrap; }
  .strip .up.hover { background: var(--panel-2); color: var(--ink); }
  .strip .cb .up span { width: auto; display: inline; color: inherit; }
  .strip .rs { margin-right: 16px; height: 24px; padding: 0 10px; border-radius: 6px; display: flex; align-items: center;
               font-size: 13px; color: var(--ink-2); box-shadow: inset 0 0 0 1px var(--line); white-space: nowrap; }
  .strip .tip { position: absolute; z-index: 5; top: 38px; background: var(--panel-2); border-radius: 6px;
                box-shadow: 0 0 0 1px var(--line), 0 8px 24px rgba(0, 0, 0, 0.4); padding: 5px 8px; font-size: 13px;
                line-height: 18px; color: var(--ink); white-space: nowrap; }
  /* Windows 11 draws this one (the look before #521). */
  .ostb { height: 32px; background: #0F1218; display: flex; align-items: center; padding-left: 12px; font-size: 12px;
          color: #C9CED6; gap: 8px; position: relative; }
  .ostb .mk { width: 16px; height: 16px; }
  .ostb .btns { margin-left: auto; display: flex; height: 100%; }
  .ostb .btns span { width: 46px; display: grid; place-items: center; color: #AEB5BF; font-size: 12px; }
  .ostb .btns span.xh { background: #C42B1C; color: #FFFFFF; }
  .ostb .tip { position: absolute; z-index: 5; top: 38px; right: 6px; background: #2B2B2B; border-radius: 4px; padding: 5px 8px;
               font-size: 12px; color: #FFFFFF; box-shadow: 0 0 0 1px #3A3A3A; }`;
  const style = document.createElement("style");
  style.textContent = css;
  document.head.appendChild(style);

  function strip(o) {
    o = o || {};
    const I = window.OpenUTIcons, F = window.OpenUTText.words.frame;
    const mark = `<canvas class="mk" data-glyph="logo" data-size="32" data-dpr="2" data-color="--ok"></canvas>`;
    if (o.os)
      return `<div class="ostb">${mark}<span>OpenUT</span><div class="btns"><span>—</span><span>☐</span>` +
        `<span${o.hover === "x" ? ' class="xh"' : ""}>✕</span></div>${o.hover === "x" && o.tip ? `<span class="tip">閉じる</span>` : ""}</div>`;
    const cls = (k) => (o.press === k ? "px" : o.hover === k ? "h" + k : "");
    // The tooltip opens under the pointer and stays inside the window: under the ×, its right edge 6 from the window's.
    const name = { min: F.minimize, max: o.maximized ? F.restore : F.maximize, x: F.close };
    const tip = o.tip && o.hover ? `<span class="tip" style="right:${{ x: 6, max: 52, min: 98 }[o.hover]}px">${name[o.hover]}</span>` : "";
    const rs = o.restartBtn ? `<div style="display:flex;align-items:center"><div class="rs">${window.OpenUTText.words.exit.restart}</div></div>` :
      o.update ? `<div style="display:flex;align-items:center"><div class="up${o.update === "hover" ? " hover" : ""}">` +
        `${I.download()}<span>${window.OpenUTText.words.rel.strip}</span></div></div>` : "";
    return `<div class="strip">${mark}<span class="tt">OpenUT</span><div class="cb">${rs}` +
      `<span class="${cls("min")}" title="${name.min}">${I.minimize()}</span>` +
      `<span class="${cls("max")}" title="${name.max}">${I.maximize(null, o.maximized)}</span>` +
      `<span class="${cls("x")}" title="${name.x}">${I.close(null, 16)}</span></div>${tip}</div>`;
  }

  window.OpenUTFrame = { strip };
})();

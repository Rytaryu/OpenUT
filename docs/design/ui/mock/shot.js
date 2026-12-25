// Usage: node docs/design/ui/mock/shot.js <html> <outdir> <deviceScaleFactor> <name>[=<query>]... Needs Playwright.
// Each name is an element id to capture ("page" = the whole page); "=<query>" opens the page with that query first,
// e.g. "window-a=s=a" captures #win of window.html?s=a into window-a.png.
// It stops without writing when the text is drawn with a font that is not Japanese (#717): on Linux, the generic
// sans-serif for Japanese can be a Chinese font, which draws kanji such as 化 with Chinese shapes. Install
// fonts-noto-cjk (Noto Sans CJK JP) or Noto Sans JP; tokens.css names them before the generic family. For ?lang=en,
// zh-Hans, zh-Hant and ko it checks the font of that language in the same way.
const { chromium } = require('playwright');
const path = require('path');
const JAPANESE = ['Yu Gothic UI', 'Meiryo UI', 'Noto Sans JP', 'Noto Sans CJK JP'];
// The other languages of l10n.js (?lang=; languages.md 5; #1179), by the lang of the page: the app's font or its stand-in.
const FONTS = { ja: JAPANESE, en: ['Segoe UI', 'Selawik'], 'zh-Hans': ['Microsoft YaHei UI', 'Noto Sans CJK SC'], 'zh-Hant': ['Microsoft JhengHei UI', 'Noto Sans CJK TC'], ko: ['Malgun Gothic', 'Noto Sans CJK KR'] };
async function foreignFonts(page, selector) {
  const allowed = FONTS[await page.evaluate(() => document.documentElement.lang)] || JAPANESE;
  const cdp = await page.context().newCDPSession(page);
  await cdp.send('DOM.enable');
  await cdp.send('CSS.enable');
  const { root } = await cdp.send('DOM.getDocument', { depth: -1 });
  const { nodeIds } = await cdp.send('DOM.querySelectorAll', { nodeId: root.nodeId, selector });
  const found = new Set();
  for (const nodeId of nodeIds) {
    const { fonts } = await cdp.send('CSS.getPlatformFontsForNode', { nodeId }).catch(() => ({ fonts: [] }));
    for (const f of fonts) if (f.glyphCount > 0 && !allowed.includes(f.familyName)) found.add(f.familyName);
  }
  await cdp.detach();
  return [...found];
}
(async () => {
  const [html, outdir, dsf, ...items] = process.argv.slice(2);
  const browser = await chromium.launch();
  const page = await browser.newPage({ deviceScaleFactor: Number(dsf), viewport: { width: 1800, height: 1400 } });
  for (const item of items) {
    const [name, query] = item.split(/=(.*)/s);
    await page.goto('file://' + path.resolve(html) + (query ? '?' + query : ''));
    await page.evaluate(() => document.fonts.ready);
    await page.waitForTimeout(300);
    const id = query ? (await page.evaluate(() => (document.querySelector('[data-shot]') || {}).id)) || 'win' : name;
    const foreign = await foreignFonts(page, id === 'page' ? 'body, body *' : `#${id}, #${id} *`);
    if (foreign.length) {
      console.error(`${name}: text is drawn with ${foreign.join(', ')}, not the font of the page's language. Install fonts-noto-cjk (and Selawik for English: languages.md 5).`);
      process.exitCode = 1;
      continue;
    }
    const out = path.join(outdir, name + '.png');
    if (id === 'page') await page.screenshot({ path: out, fullPage: true });
    else await page.locator('#' + id).screenshot({ path: out });
    console.log('wrote', out);
  }
  await browser.close();
})();

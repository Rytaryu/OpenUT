// Usage: node docs/design/ui/mock/export.js   (writes docs/design/ui/icons/). Node only; no browser is needed.
// Renders the logo symbol and its state badges (glyph.js; brand.md 1.2, notify.md 5.2) straight from the coverage
// values, encodes PNG with zlib, and packs the app icon into one .ico. The file list is brand.md 1.2.
const fs = require("fs");
const path = require("path");
const zlib = require("zlib");
const { render } = require("./glyph.js");

// Colours (m1.md 7.1; brand.md 3.1). The symbol is icon_ok (= markOnLight) wherever the ground may be light or dark
// (taskbar, tray, toast, Explorer, installer); markOnDark (= ok) where the ground is always the dark window or SteamVR.
const ON_ANY = "#2F9466";
const ON_DARK = "#45C486";

// [file, variant, size, colour]
const jobs = [];
// Tray (notify.md 5.1): one look per overall state, at the small icon sizes of 100 / 125 / 150 / 200 %.
const TRAY = { ok: "logo", wait: "logo-wait", fault: "logo-fault" };
for (const [state, variant] of Object.entries(TRAY)) for (const n of [16, 20, 24, 32]) jobs.push([`tray-${state}-${n}.png`, variant, n, ON_ANY]);
// Toast logos (notify.md 4.2).
jobs.push(["toast-ok-96.png", "logo", 96, ON_ANY], ["toast-fault-96.png", "logo-fault", 96, ON_ANY],
  ["toast-battery-96.png", "logo-battery", 96, ON_ANY]);
// The app icon: every size of the .ico, also as PNG for checking (brand.md 1.2).
const ICO = [16, 20, 24, 30, 32, 36, 40, 48, 60, 64, 72, 80, 96, 256];
for (const n of ICO) jobs.push([`app-${n}.png`, "logo", n, ON_ANY]);
// The mark on the window's strip (m1.md 2.1.1): 16 logical pixels at 100 / 125 / 150 / 200 %.
for (const n of [16, 20, 24, 32]) jobs.push([`frame-${n}.png`, "logo", n, ON_DARK]);
// The SteamVR dashboard thumbnail (calib.md 1.4). The app draws it itself; this file is to compare against.
jobs.push(["steamvr-thumbnail-128.png", "logo", 128, ON_DARK]);
// The installer's small wizard image (Inno Setup WizardSmallImageFile), one per image-area size at 100 % to 250 %.
for (const n of [58, 77, 97, 116, 124, 143, 159]) jobs.push([`setup-small-${n}.png`, "logo", n, ON_ANY]);

// CRC-32 for PNG chunks.
const CRC = new Int32Array(256).map((_, n) => {
  let c = n;
  for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
  return c;
});
function crc32(buf) {
  let c = -1;
  for (const b of buf) c = CRC[(c ^ b) & 255] ^ (c >>> 8);
  return (c ^ -1) >>> 0;
}
function chunk(type, data) {
  const len = Buffer.alloc(4), crc = Buffer.alloc(4), td = Buffer.concat([Buffer.from(type, "ascii"), data]);
  len.writeUInt32BE(data.length);
  crc.writeUInt32BE(crc32(td));
  return Buffer.concat([len, td, crc]);
}
// RGBA (not premultiplied) -> PNG, 8 bits per channel, no filter.
function png(rgba, n) {
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(n, 0);
  ihdr.writeUInt32BE(n, 4);
  ihdr[8] = 8; // bit depth
  ihdr[9] = 6; // RGBA
  const raw = Buffer.alloc(n * (n * 4 + 1));
  for (let y = 0; y < n; y++) {
    raw[y * (n * 4 + 1)] = 0;
    Buffer.from(rgba.buffer, y * n * 4, n * 4).copy(raw, y * (n * 4 + 1) + 1);
  }
  return Buffer.concat([Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), chunk("IHDR", ihdr),
    chunk("IDAT", zlib.deflateSync(raw, { level: 9 })), chunk("IEND", Buffer.alloc(0))]);
}
// RGBA -> the image of one .ico entry: a 32-bit DIB (BGRA, bottom-up, with a 1-bit AND mask) below 256, PNG at 256.
function dib(rgba, n) {
  const head = Buffer.alloc(40);
  head.writeUInt32LE(40, 0);
  head.writeInt32LE(n, 4);
  head.writeInt32LE(n * 2, 8); // the colour rows and the mask rows
  head.writeUInt16LE(1, 12);
  head.writeUInt16LE(32, 14);
  head.writeUInt32LE(n * n * 4, 20);
  const pix = Buffer.alloc(n * n * 4);
  const maskRow = Math.ceil(n / 32) * 4, mask = Buffer.alloc(maskRow * n);
  for (let y = 0; y < n; y++) {
    const dy = n - 1 - y;
    for (let x = 0; x < n; x++) {
      const s = (y * n + x) * 4, d = (dy * n + x) * 4;
      pix[d] = rgba[s + 2];
      pix[d + 1] = rgba[s + 1];
      pix[d + 2] = rgba[s];
      pix[d + 3] = rgba[s + 3];
      if (rgba[s + 3] === 0) mask[dy * maskRow + (x >> 3)] |= 0x80 >> (x & 7);
    }
  }
  return Buffer.concat([head, pix, mask]);
}
function ico(images) {
  const dir = Buffer.alloc(6 + 16 * images.length);
  dir.writeUInt16LE(0, 0);
  dir.writeUInt16LE(1, 2); // icon
  dir.writeUInt16LE(images.length, 4);
  let offset = dir.length;
  images.forEach(([n, data], i) => {
    const e = 6 + 16 * i;
    dir[e] = n >= 256 ? 0 : n;
    dir[e + 1] = n >= 256 ? 0 : n;
    dir.writeUInt16LE(1, e + 4); // planes
    dir.writeUInt16LE(32, e + 6); // bits per pixel
    dir.writeUInt32LE(data.length, e + 8);
    dir.writeUInt32LE(offset, e + 12);
    offset += data.length;
  });
  return Buffer.concat([dir, ...images.map(([, data]) => data)]);
}

const dir = path.resolve(__dirname, "../icons");
fs.mkdirSync(dir, { recursive: true });
for (const [name, variant, n, color] of jobs) {
  fs.writeFileSync(path.join(dir, name), png(render(n, variant, color), n));
  console.log("wrote", name);
}
const entries = ICO.map((n) => {
  const rgba = render(n, "logo", ON_ANY);
  return [n, n >= 256 ? png(rgba, n) : dib(rgba, n)];
});
fs.writeFileSync(path.join(dir, "openut.ico"), ico(entries));
console.log("wrote openut.ico", ICO.join(", "));

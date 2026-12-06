// Rasterize egui's real tessellated meshes and uploaded font atlas, without a GPU.
import { readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { basename, join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { deflateSync } from 'node:zlib';

const edge = (a, b, x, y) => (b[0] - a[0]) * (y - a[1]) - (b[1] - a[1]) * (x - a[0]);
const topLeft = (a, b) => b[1] < a[1] || (b[1] === a[1] && b[0] > a[0]);
const clamp = (value, max) => Math.max(0, Math.min(max, value));

function sample(texture, u, v, channel) {
  const [width, height] = texture.size;
  const x = clamp(u * width - 0.5, width - 1), y = clamp(v * height - 0.5, height - 1);
  const x0 = Math.floor(x), y0 = Math.floor(y), dx = x - x0, dy = y - y0;
  const at = (px, py) => texture.rgba[(clamp(py, height - 1) * width + clamp(px, width - 1)) * 4 + channel];
  return (at(x0, y0) * (1 - dx) + at(x0 + 1, y0) * dx) * (1 - dy)
    + (at(x0, y0 + 1) * (1 - dx) + at(x0 + 1, y0 + 1) * dx) * dy;
}

export function rasterize(scene) {
  const { width, height, scale, textures, meshes } = scene;
  if (![width, height].every(n => Number.isInteger(n) && n > 0 && n <= 8192)) throw Error('invalid capture dimensions');
  const pixels = new Float64Array(width * height * 4);
  for (const mesh of meshes) {
    const texture = textures[mesh.texture];
    if (!texture) throw Error('missing egui texture');
    const clip = mesh.clip.map(n => n * scale);
    for (let i = 0; i < mesh.indices.length; i += 3) {
      let [a, b, c] = mesh.indices.slice(i, i + 3).map(index => {
        const vertex = mesh.vertices[index].slice();
        vertex[0] *= scale; vertex[1] *= scale;
        return vertex;
      });
      let area = edge(a, b, c[0], c[1]);
      if (!area) continue;
      if (area < 0) { [b, c] = [c, b]; area = -area; }
      const minX = Math.max(0, Math.ceil(Math.max(Math.min(a[0], b[0], c[0]), clip[0]) - 0.5));
      const minY = Math.max(0, Math.ceil(Math.max(Math.min(a[1], b[1], c[1]), clip[1]) - 0.5));
      const maxX = Math.min(width, Math.ceil(Math.min(Math.max(a[0], b[0], c[0]), clip[2]) - 0.5));
      const maxY = Math.min(height, Math.ceil(Math.min(Math.max(a[1], b[1], c[1]), clip[3]) - 0.5));
      const edges = [[b, c], [c, a], [a, b]];
      for (let y = minY; y < maxY; y++) for (let x = minX; x < maxX; x++) {
        const weights = edges.map(([p, q]) => edge(p, q, x + 0.5, y + 0.5));
        if (weights.some((w, j) => w < 0 || (w === 0 && !topLeft(...edges[j])))) continue;
        const interpolate = channel => (weights[0] * a[channel] + weights[1] * b[channel] + weights[2] * c[channel]) / area;
        const u = interpolate(2), v = interpolate(3), rgba = [0, 1, 2, 3].map(k => interpolate(k + 4) * sample(texture, u, v, k) / 255);
        const offset = (y * width + x) * 4, remaining = 1 - rgba[3] / 255;
        // egui uses premultiplied RGBA and multiplies vertex/texture colors in gamma space.
        for (let k = 0; k < 4; k++) pixels[offset + k] = rgba[k] + pixels[offset + k] * remaining;
      }
    }
  }
  return Buffer.from(pixels.map((value, index) => index % 4 === 3 ? value
    : pixels[index - index % 4 + 3] ? Math.min(255, value * 255 / pixels[index - index % 4 + 3]) : 0));
}

function chunk(type, data) {
  const tag = Buffer.from(type), body = Buffer.concat([tag, data]);
  let crc = 0xffffffff;
  for (const byte of body) {
    crc ^= byte;
    for (let bit = 0; bit < 8; bit++) crc = (crc >>> 1) ^ (0xedb88320 & -(crc & 1));
  }
  const length = Buffer.alloc(4), checksum = Buffer.alloc(4);
  length.writeUInt32BE(data.length); checksum.writeUInt32BE((crc ^ 0xffffffff) >>> 0);
  return Buffer.concat([length, body, checksum]);
}

export function png(width, height, rgba) {
  const header = Buffer.alloc(13); header.writeUInt32BE(width); header.writeUInt32BE(height, 4); header[8] = 8; header[9] = 6;
  const rows = Buffer.alloc(height * (width * 4 + 1));
  for (let y = 0; y < height; y++) rgba.copy(rows, y * (width * 4 + 1) + 1, y * width * 4, (y + 1) * width * 4);
  return Buffer.concat([Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), chunk('IHDR', header), chunk('IDAT', deflateSync(rows)), chunk('IEND', Buffer.alloc(0))]);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const directory = process.argv[2];
  const names = readdirSync(directory).filter(name => name.endsWith('.json'));
  if (!names.length) throw Error('no egui captures');
  for (const name of names) {
    const scene = JSON.parse(readFileSync(join(directory, name), 'utf8'));
    writeFileSync(join(directory, name.replace(/\.json$/, '.png')), png(scene.width, scene.height, rasterize(scene)));
    console.log(`Captured ${basename(name, '.json')}: ${scene.width}x${scene.height}`);
  }
}

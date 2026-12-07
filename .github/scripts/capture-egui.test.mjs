import test from 'node:test';
import assert from 'node:assert/strict';
import { inflateSync } from 'node:zlib';
import { rasterize, png } from './capture-egui.mjs';

const vertex = (x, y, color) => [x, y, 0.5, 0.5, ...color];
const quad = color => ({ texture: 'Managed(0)', clip: [0, 0, 2, 2], vertices: [[0, 0], [2, 0], [2, 2], [0, 2]].map(([x, y]) => vertex(x, y, color)), indices: [0, 1, 2, 0, 2, 3] });
const scene = meshes => ({ width: 2, height: 2, scale: 1, textures: { 'Managed(0)': { size: [1, 1], rgba: [255, 255, 255, 255] } }, meshes });

test('shared triangle edges are drawn once, with premultiplied-alpha blending', () => {
  const actual = rasterize(scene([quad([0, 0, 255, 255]), quad([128, 0, 0, 128])]));
  assert.deepEqual([...actual], Array(4).fill([128, 0, 127, 255]).flat());
});

test('clip rectangles and font-texture alpha affect actual pixels', () => {
  const input = scene([quad([200, 100, 50, 255])]);
  input.textures['Managed(0)'].rgba = [128, 128, 128, 128];
  input.meshes[0].clip = [0, 0, 1, 2];
  assert.deepEqual([...rasterize(input)], [200, 100, 50, 128, 0, 0, 0, 0, 200, 100, 50, 128, 0, 0, 0, 0]);
});

test('PNG has exact dimensions and lossless RGBA scanlines', () => {
  const rgba = rasterize(scene([quad([45, 196, 134, 255])])), image = png(2, 2, rgba);
  assert.equal(image.subarray(1, 4).toString(), 'PNG');
  assert.equal(image.readUInt32BE(16), 2); assert.equal(image.readUInt32BE(20), 2);
  const length = image.readUInt32BE(33), rows = inflateSync(image.subarray(41, 41 + length));
  assert.deepEqual([...rows], [0, ...rgba.subarray(0, 8), 0, ...rgba.subarray(8)]);
});

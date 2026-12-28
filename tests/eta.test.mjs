import assert from 'node:assert/strict';
import fs from 'node:fs';
import test from 'node:test';
import ts from 'typescript';

const exports = {};
const code = ts.transpileModule(fs.readFileSync('src/lib/format.ts', 'utf8'), {
  compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
}).outputText;
new Function('exports', code)(exports);
const eta = options => exports.transferEta({
  stage: 'transferring', size: 100, transferred: 1, bytesPerSecond: 1, ...options,
});

test('rounds the remaining payload time up and rolls over units', () => {
  assert.equal(eta({bytesPerSecond: 2}), '约剩 50 秒');
  assert.equal(eta({size: 61}), '约剩 1 分钟');
  assert.equal(eta({size: 3601}), '约剩 1 小时');
  assert.equal(eta({size: 3602}), '约剩 1 小时 1 分钟');
});

test('does not estimate before data, at completion or during hashing and verification', () => {
  for (const stage of ['queued', 'hashing', 'waiting', 'verifying', 'connecting']) {
    assert.equal(eta({stage}), '');
  }
  for (const bytesPerSecond of [0, -1, NaN, Infinity]) assert.equal(eta({bytesPerSecond}), '');
  for (const transferred of [0, 100, 101]) assert.equal(eta({transferred}), '');
});

import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import test from 'node:test';
import ts from 'typescript';

function loadPrimaryAction() {
  const cache = new Map();
  function load(filename) {
    if (cache.has(filename)) return cache.get(filename);
    const code = ts.transpileModule(fs.readFileSync(filename, 'utf8'), {
      compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2020 },
    }).outputText;
    const module = { exports: {} };
    cache.set(filename, module.exports);
    new Function('module', 'exports', 'require', code)(
      module,
      module.exports,
      (name) => load(path.resolve(path.dirname(filename), `${name}.ts`)),
    );
    cache.set(filename, module.exports);
    return module.exports;
  }
  return load(path.resolve('src/lib/primaryAction.ts'));
}

const { resolvePrimaryAction } = loadPrimaryAction();

const peer = {
  id: 'peer-1',
  name: 'MacBook',
  platform: 'macos',
  version: '0.1.13',
  protocolVersion: 1,
  minProtocolVersion: 1,
  capabilities: [],
  addresses: ['192.168.1.2'],
  port: 48631,
  lastSeenMs: 1,
  relayAvailable: false,
  peerToPeerAvailable: false,
  bluetoothAvailable: false,
};

const files = [{ path: '/tmp/a.txt', name: 'a.txt', size: 1024 }];

test('disables send button with warn tone when trusted peer route is unchosen', () => {
  const action = resolvePrimaryAction({
    peer,
    trusted: true,
    files,
    busyPairing: false,
    busyFile: false,
    transportPreference: 'ask',
  });
  assert.equal(action.disabled, true);
  assert.equal(action.tone, 'warn');
  assert.match(action.label, /选择连接方式/);
});

test('enables send button when trusted peer has an explicit route', () => {
  const action = resolvePrimaryAction({
    peer,
    trusted: true,
    files,
    busyPairing: false,
    busyFile: false,
    transportPreference: 'lan',
  });
  assert.equal(action.disabled, false);
  assert.equal(action.tone, 'ok');
  assert.equal(action.label, '发送');
});

test('allows picking files while warning when trusted peer route is unchosen', () => {
  const action = resolvePrimaryAction({
    peer,
    trusted: true,
    files: [],
    busyPairing: false,
    busyFile: false,
    transportPreference: 'ask',
  });
  assert.equal(action.disabled, false);
  assert.equal(action.tone, 'warn');
  assert.equal(action.label, '选择文件');
});

test('disables pairing action when untrusted peer has no route chosen', () => {
  const action = resolvePrimaryAction({
    peer,
    trusted: false,
    files: [],
    busyPairing: false,
    busyFile: false,
    transportPreference: 'ask',
  });
  assert.equal(action.disabled, true);
  assert.equal(action.tone, 'warn');
});

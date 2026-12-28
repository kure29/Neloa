import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';
import test from 'node:test';
import ts from 'typescript';

// Run the real hook and its helpers with deterministic state slots and an IPC
// adapter. This lets tests deliver native events before command promises resolve.
function mountApp() {
  const state = [];
  const effects = [];
  const listeners = new Map();
  const modules = new Map();
  let cursor = 0;
  let mounting = true;
  const react = {
    useState(initial) {
      const index = cursor++;
      if (mounting) state[index] = typeof initial === 'function' ? initial() : initial;
      return [state[index], value => {
        state[index] = typeof value === 'function' ? value(state[index]) : value;
      }];
    },
    useRef(initial) {
      const index = cursor++;
      if (mounting) state[index] = { current: initial };
      return state[index];
    },
    useMemo: compute => compute(),
    useCallback: callback => callback,
    useEffect: effect => { if (mounting) effects.push(effect); },
  };
  const overrides = {
    isDesktopRuntime: false,
    previewPlatform: () => 'macos',
    detectShell: () => 'desktop',
    decideFileOffer: async () => {},
    startFileTransfer: async () => 'A',
  };
  const bridge = new Proxy(overrides, {
    get(target, key) {
      if (key in target) return target[key];
      if (key.startsWith('on')) return callback => {
        listeners.set(key, callback);
        return key === 'onShellChange' ? () => {} : Promise.resolve(() => {});
      };
      if (key.startsWith('get')) return () => new Promise(() => {});
      throw new Error(`Unexpected bridge call: ${key}`);
    },
  });
  const frames = new Map();
  let frameId = 0;
  const window = {
    requestAnimationFrame(callback) {
      frames.set(++frameId, callback);
      return frameId;
    },
    cancelAnimationFrame(id) { frames.delete(id); },
    setTimeout: () => 1,
    clearTimeout: () => {},
    localStorage: { getItem: () => null, setItem: () => {} },
  };
  function load(filename) {
    if (modules.has(filename)) return modules.get(filename);
    const exports = {};
    modules.set(filename, exports);
    const code = ts.transpileModule(fs.readFileSync(filename, 'utf8'), {
      compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
    }).outputText;
    vm.runInNewContext(code, {
      exports, window,
      require(name) {
        if (name === 'react') return react;
        if (name === '../bridge') return bridge;
        return load(path.resolve(path.dirname(filename), `${name}.ts`));
      },
    }, { filename });
    return exports;
  }
  const { useNeloa } = load(path.resolve('src/lib/useNeloa.ts'));
  function render() { cursor = 0; return useNeloa(); }
  render();
  mounting = false;
  const cleanups = effects.map(effect => effect());
  return {
    render, bridge: overrides,
    unmount() { cleanups.forEach(cleanup => cleanup?.()); },
    pendingFrames: () => frames.size,
    paint() {
      const callbacks = [...frames.values()];
      frames.clear();
      callbacks.forEach(callback => callback());
    },
    emit(name, payload) { assert.ok(listeners.has(name)); listeners.get(name)(payload); },
  };
}

const offer = id => ({ transferId: id, name: `${id}.txt`, peerId: 'peer', peerName: 'Peer', size: 1 });
const result = (status = 'completed', direction = 'received') => ({
  ...offer('A'), status, direction, message: status, atMs: 1,
});

for (const accepted of [false, true]) {
  test(`terminal event before ${accepted ? 'accept' : 'reject'} response preserves the next offer`, async () => {
    const app = mountApp();
    app.emit('onFileOffer', offer('A'));
    app.emit('onFileOffer', offer('B'));
    app.bridge.decideFileOffer = async () => {
      app.emit('onFileTransferResult', result(accepted ? 'completed' : 'rejected'));
    };
    await app.render().submitFileOffer(accepted);
    const current = app.render();
    assert.deepEqual(Array.from(current.fileOffers, item => item.transferId), ['B']);
    assert.equal(current.transferStore.getSnapshot().length, 0);
    assert.equal(current.history.length, 1);
  });
}

test('accept response does not regress progress received during the command', async () => {
  const app = mountApp();
  app.emit('onFileOffer', offer('A'));
  app.bridge.decideFileOffer = async () => {
    app.emit('onFileTransferProgress', {
      ...offer('A'), direction: 'received', stage: 'transferring', transferred: 1, bytesPerSecond: 1,
    });
  };
  await app.render().submitFileOffer(true);
  const current = app.render();
  assert.equal(current.fileOffers.length, 0);
  assert.equal(current.transferStore.getSnapshot()[0].stage, 'transferring');
  assert.equal(current.transferStore.getSnapshot()[0].transferred, 1);
});

test('send response does not resurrect an already failed transfer', async () => {
  const app = mountApp();
  app.emit('onPeersChanged', { active: true, peers: [{ id: 'peer', name: 'Peer' }] });
  await app.render().configureTransportPreference('peer', 'lan');
  app.bridge.startFileTransfer = async () => {
    app.emit('onFileTransferResult', result('failed', 'sent'));
    return 'A';
  };
  app.render().retryTransfer({ ...offer('A'), path: '/example.txt' });
  await new Promise(setImmediate);
  const current = app.render();
  assert.equal(current.transferStore.getSnapshot().length, 0);
  assert.equal(current.history[0].status, 'failed');
});

test('queued sends remain cancellable and active transfers stay above the queue', async () => {
  const app = mountApp();
  const progress = (id, stage) => app.emit('onFileTransferProgress', {
    ...offer(id), direction: 'sent', stage, transferred: 0, bytesPerSecond: 0,
  });
  progress('A', 'queued');
  progress('B', 'queued');
  progress('C', 'transferring');
  const order = () => Array.from(app.render().transferStore.getSnapshot(), item => item.transferId);
  assert.deepEqual(order(), ['C', 'A', 'B']);
  assert.equal(app.render().transferStore.getFirstForPeer('peer').transferId, 'C');

  app.bridge.cancelFileTransfer = async id => {
    assert.equal(id, 'A');
    app.emit('onFileTransferResult', result('cancelled', 'sent'));
    return true;
  };
  await app.render().cancelTransfer('A');
  assert.deepEqual(order(), ['C', 'B']);
  assert.equal(app.render().history[0].status, 'cancelled');
  progress('B', 'connecting');
  progress('B', 'waiting');
  assert.equal(app.render().transferStore.getSnapshot().find(item => item.transferId === 'B').stage, 'waiting');
  assert.equal(app.render().transferStore.getSnapshot().length, 2);
});

for (const accepted of [true, false]) {
  test(`batch decision ${accepted} covers queued members once and leaves unrelated offers alone`, async () => {
    const app = mountApp();
    const decisions = [];
    app.bridge.decideFileOffer = async (id, value) => { decisions.push([id, value]); };
    const files = ['A','B','C'].map(id => ({name: id + '.txt', size: 1}));
    const send = (id, index, key = 'bound-manifest') => app.emit('onFileOffer', {
      ...offer(id), batch: {id: key, files, index},
    });
    send('B', 1);
    send('A', 0);
    send('X', 0, 'another-sender');
    await app.render().submitFileOffer(accepted);
    send('C', 2);
    send('duplicate', 2);
    assert.deepEqual(decisions, [['B', accepted], ['A', accepted], ['C', accepted]]);
    assert.deepEqual(Array.from(app.render().fileOffers, item => item.transferId), ['X','duplicate']);
  });
}

test('progress bursts publish one snapshot per frame without changing unrelated transfers', () => {
  const app = mountApp();
  const store = app.render().transferStore;
  const progress = (id, transferred) => app.emit('onFileTransferProgress', {
    ...offer(id), size: 100, direction: 'sent', stage: 'transferring', transferred, bytesPerSecond: 1,
  });
  progress('A', 0);
  progress('B', 0);
  const original = store.getSnapshot();
  let updates = 0;
  const stop = store.subscribe(() => updates++);
  for (let i = 1; i <= 20; i++) progress('A', i);
  assert.equal(store.getSnapshot(), original);
  assert.equal(app.pendingFrames(), 1);
  app.paint();
  assert.equal(updates, 1);
  assert.equal(store.getCount(), 2);
  assert.equal(store.getSnapshot()[0].transferred, 20);
  assert.equal(store.getSnapshot()[1], original[1]);
  assert.equal(original[0].transferred, 0);
  stop();
  progress('B', 1);
  app.paint();
  assert.equal(updates, 1);
});

test('pause and completion supersede pending frames and never resurrect a transfer', () => {
  const app = mountApp();
  const store = app.render().transferStore;
  const progress = (stage, transferred) => app.emit('onFileTransferProgress', {
    ...offer('A'), size: 100, direction: 'sent', stage, transferred, bytesPerSecond: 1,
  });
  progress('transferring', 0);
  progress('transferring', 5);
  progress('paused', 5);
  assert.equal(store.getSnapshot()[0].stage, 'paused');
  assert.equal(app.pendingFrames(), 0);
  progress('transferring', 5);
  progress('transferring', 100);
  app.emit('onFileTransferResult', result('completed', 'sent'));
  assert.equal(store.getCount(), 0);
  app.paint();
  assert.equal(store.getCount(), 0);
  assert.equal(app.render().history.length, 1);
});

test('unmount cancels scheduled progress updates', () => {
  const app = mountApp();
  const progress = { ...offer('A'), stage: 'transferring', direction: 'sent', transferred: 0 };
  app.emit('onFileTransferProgress', progress);
  app.emit('onFileTransferProgress', { ...progress, transferred: 1 });
  assert.equal(app.pendingFrames(), 1);
  app.unmount();
  assert.equal(app.pendingFrames(), 0);
});

import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { Script } from 'node:vm';

const filename = fileURLToPath(new URL('../assets/appearance.js', import.meta.url));
const appearance = new Script(readFileSync(filename, 'utf8'), { filename });
const key = 'cratezip.appearance';

function webview(initial = {}) {
  const root = { dataset: {} };
  const media = new EventTarget();
  media.matches = initial.light ?? false;
  const picker = new EventTarget();
  const storage = initial.storage ?? new Map();
  let mounted = false;
  let disconnected = false;
  let updateDom;

  class MutationObserver {
    constructor(callback) { updateDom = callback; }
    observe() {}
    disconnect() { disconnected = true; }
  }

  appearance.runInNewContext({
    window: { matchMedia: () => media },
    document: { documentElement: root, getElementById: () => mounted ? picker : null },
    localStorage: {
      getItem: name => storage.get(name),
      setItem: (name, value) => storage.set(name, value),
    },
    MutationObserver,
  });

  updateDom();
  assert.equal(disconnected, false);
  mounted = true;
  updateDom();
  assert.equal(disconnected, true);

  return {
    root, picker,
    changeSystem(light) {
      media.matches = light;
      media.dispatchEvent(new Event('change'));
    },
    select(value) {
      picker.value = value;
      picker.dispatchEvent(new Event('change'));
    },
  };
}

test('System follows the device and Light and Dark override it', () => {
  const storage = new Map([[key, 'unknown']]);
  const view = webview({ light: true, storage });
  assert.equal(view.picker.value, 'system');
  assert.equal(view.root.dataset.appearance, 'light');
  view.changeSystem(false);
  assert.equal(view.root.dataset.appearance, 'dark');

  view.select('light');
  assert.equal(view.root.dataset.appearance, 'light');
  assert.equal(storage.get(key), 'light');
  view.select('dark');
  view.changeSystem(true);
  assert.equal(view.root.dataset.appearance, 'dark');
  assert.equal(storage.get(key), 'dark');

  view.select('system');
  assert.equal(view.root.dataset.appearance, 'light');
  assert.equal(storage.get(key), 'system');
});

test('the saved override is restored when the sidebar mounts', () => {
  const view = webview({ storage: new Map([[key, 'light']]) });
  assert.equal(view.root.dataset.appearance, 'light');
  assert.equal(view.picker.value, 'light');
});

test('the appearance still changes when storage is unavailable', () => {
  const unavailable = () => { throw new Error('Storage unavailable'); };
  const view = webview({ storage: { get: unavailable, set: unavailable } });
  assert.equal(view.picker.value, 'system');
  view.select('light');
  assert.equal(view.root.dataset.appearance, 'light');
});

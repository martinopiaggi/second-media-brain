// The browser extension against a stand-in for Chrome, the page and the desktop app. Run: node --test tests/*.mjs
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { beforeEach, mock, test } from 'node:test';

const TOKEN = `smb_${'a'.repeat(64)}`;
const PAGE = 'https://example.com/gallery';
const POST = 'https://x.com/someone/status/1';

const saved = { imported: 1, skipped: 0, failed: 0, errors: [] };
const known = { imported: 0, skipped: 1, failed: 0, errors: [] };
const partial = { imported: 2, skipped: 1, failed: 1, errors: ['HTTP 404'] };
const lost = { imported: 0, skipped: 0, failed: 1, errors: ['HTTP 500'] };

// ---------- the desktop app ----------

let adds; // the body of each POST /api/add
let tokens; // the Authorization header of each
let answer; // (body) => the finished job, or a promise of one

globalThis.fetch = async (url, options) => {
  const reply = (body) => new Response(JSON.stringify(body));
  if (url.endsWith('/api/autocomplete')) return reply({ folders: [] });
  assert.ok(url.endsWith('/api/add'), url);
  const body = JSON.parse(options.body);
  adds.push(body);
  tokens.push(options.headers.authorization);
  return reply({ job: { id: 'job', status: 'done', ...(await answer(body)) } });
};

// ---------- Chrome ----------

let notifications;
let badges;
let config;
let session;
const listeners = {};
const event = (name) => ({ addListener: (listener) => { listeners[name] = listener; } });

globalThis.chrome = {
  action: {
    onClicked: event('action'),
    setBadgeBackgroundColor() {},
    setBadgeText: ({ text }) => badges.push(text),
  },
  contextMenus: { onClicked: event('menu') },
  notifications: { create: (options) => notifications.push(options) },
  runtime: { onStartup: event('startup'), onInstalled: event('installed') },
  scripting: { executeScript: async () => [] },
  storage: { local: { get: async () => ({ config }) }, session: { get: async () => session } },
};

beforeEach(() => {
  mock.timers.reset();
  adds = [];
  tokens = [];
  notifications = [];
  badges = [];
  config = { token: TOKEN };
  answer = () => saved;
});

const { getConfig, save } = await import('../extension/lib.js');
await import('../extension/background.js');

const settle = () => new Promise((resolve) => setImmediate(resolve));

async function until(condition, what) {
  for (let turn = 0; turn < 200; turn++) {
    if (condition()) return;
    await settle();
  }
  assert.fail(`never happened: ${what}`);
}

// ---------- lib.js ----------

test('a job that saved only part resolves with its counts, after one request', async () => {
  answer = () => partial;
  const job = await save(await getConfig(), { candidates: [POST, 'https://example.com/other.jpg'], pageUrl: PAGE });
  assert.deepEqual([job.imported, job.skipped, job.failed], [2, 1, 1]);
  assert.equal(adds.length, 1);
});

test('a job that saved nothing rejects with the reason', async () => {
  answer = () => lost;
  await assert.rejects(save(await getConfig(), { candidates: [POST], pageUrl: PAGE }), /HTTP 500/);
  assert.equal(adds.length, 1);
});

// ---------- background.js: saving from the menu ----------

async function saveLink() {
  mock.timers.enable({ apis: ['setTimeout'] }); // the badge clears itself after a while
  listeners.menu({ menuItemId: 'save-link', linkUrl: POST, pageUrl: PAGE }, { id: 1 });
  await until(() => badges.length > 1, 'the badge shows the outcome');
}

test('a partly saved link is reported as such and saved with one request', async () => {
  answer = () => partial;
  await saveLink();
  assert.equal(badges.at(-1), '!');
  assert.equal(notifications.length, 1);
  assert.match(notifications[0].title, /^Some of it couldn't be saved$/);
  assert.match(notifications[0].message, /again to retry.*2 saved, 1 already in the library, 1 failed: HTTP 404/);
  assert.equal(adds.length, 1);
});

test('media already there beside a failure is not reported as already saved', async () => {
  answer = () => ({ ...known, failed: 1, errors: ['HTTP 404'] });
  await saveLink();
  assert.equal(badges.at(-1), '!');
  assert.match(notifications[0].message, /1 already in the library, 1 failed/);
});

test('whole, known and failed saves keep their own reports', async () => {
  await saveLink();
  assert.deepEqual([badges.at(-1), notifications.length], ['✓', 0]);

  mock.timers.reset();
  badges = [];
  answer = () => known;
  await saveLink();
  assert.deepEqual([badges.at(-1), notifications.at(-1).title], ['=', 'Already in Second Media Brain']);

  mock.timers.reset();
  badges = [];
  answer = () => lost;
  await saveLink();
  assert.deepEqual([badges.at(-1), notifications.at(-1).message], ['!', 'HTTP 500']);
});

// ---------- pick.js: the picker ----------

class FakeElement extends EventTarget {
  children = [];
  dataset = {};
  textContent = '';
  value = '';
  checked = true;
  append(...children) { this.children.push(...children); }
  replaceChildren(...children) { this.children = children; }
  click() { if (!this.disabled) this.dispatchEvent(new Event('click')); }
}

let opened = 0;

/** Opens a picker of its own over pictures with these addresses, best first. */
async function openPicker(...media) {
  const elements = new Map();
  const $ = (id) => elements.get(id) || elements.set(id, new FakeElement()).get(id);
  globalThis.document = Object.assign(new EventTarget(), { getElementById: $, createElement: () => new FakeElement() });
  globalThis.window = new EventTarget();
  globalThis.location = { hash: '#list' };
  session = { list: { pageUrl: PAGE, title: 'Gallery', media: media.map((candidates) => ({ kind: 'image', candidates, title: '' })) } };
  await import(`../extension/pick.js?picker=${++opened}`);
  await until(() => $('all').disabled === false, 'the picker lists the pictures');
  const { window } = globalThis;
  return {
    $,
    cards: $('grid').children,
    /** Whether Chrome would ask before closing the tab. */
    asksToStay: () => !window.dispatchEvent(new Event('beforeunload', { cancelable: true })),
    async run() {
      $('save').click();
      await until(() => $('status').className !== 'dim', 'the picker finishes');
    },
  };
}

const states = (picker) => picker.cards.map((card) => card.dataset.state);
const picture = (name) => [`https://example.com/${name}.jpg`, `https://example.com/${name}-small.jpg`];

test('the picker tells saved, known, partly saved and failed items apart', async () => {
  const picker = await openPicker(picture('new'), picture('known'), [POST], picture('broken'));
  const jobs = { [picture('new')[0]]: saved, [picture('known')[0]]: known, [POST]: partial, [picture('broken')[0]]: lost };
  answer = ({ url }) => jobs[url];
  picker.$('all').click();
  await picker.run();
  assert.deepEqual(states(picker), ['saved', 'skipped', 'partial', 'failed']);
  const { textContent, className } = picker.$('status');
  assert.match(textContent, /^1 saved · 1 already in Second Media Brain · 1 partly saved · 1 failed — .*HTTP 404/);
  assert.equal(className, 'error');
  assert.match(picker.cards[2].title, /2 saved, 1 already in the library, 1 failed: HTTP 404/);
  assert.equal(picker.cards[3].title, 'HTTP 500');
  assert.equal(adds.length, 4, 'one request each');
});

test('retry sends only what failed, and a partial save without its fallbacks', async () => {
  const post = [POST, 'https://example.com/fallback.jpg'];
  const picker = await openPicker(picture('new'), post, picture('broken'));
  answer = ({ url }) => (url === POST ? partial : url === picture('broken')[0] ? lost : saved);
  picker.$('all').click();
  await picker.run();
  assert.equal(picker.$('save').textContent, 'Retry 2');
  assert.equal(picker.$('save').disabled, false);

  adds = [];
  answer = ({ url }) => (url === POST ? { ...saved, skipped: 3 } : saved);
  await picker.run();
  assert.deepEqual(adds.map(({ url, fallbackUrls }) => [url, fallbackUrls]), [
    [POST, []],
    [picture('broken')[0], [picture('broken')[1]]],
  ]);
  assert.deepEqual(states(picker), ['saved', 'saved', 'saved']);
  assert.equal(picker.$('status').textContent, '3 saved');
  assert.equal(picker.$('status').className, 'ok');
  assert.equal(picker.cards[2].title, picture('broken')[0], 'the old error is gone');
  assert.equal(picker.$('save').disabled, true);
});

test('a partial save whose retry fails outright stays partial', async () => {
  const picker = await openPicker([POST, 'https://example.com/fallback.jpg']);
  answer = () => partial;
  picker.$('all').click();
  await picker.run();
  answer = () => lost;
  await picker.run();
  await picker.run();
  assert.deepEqual(states(picker), ['partial']);
  assert.deepEqual(adds.map(({ fallbackUrls }) => fallbackUrls.length), [1, 0, 0]);
});

test('a retry uses a token changed since the picker opened', async () => {
  const picker = await openPicker(picture('a'));
  answer = () => lost;
  picker.$('all').click();
  await picker.run();
  config = { token: `smb_${'b'.repeat(64)}` };
  answer = () => saved;
  await picker.run();
  assert.deepEqual(tokens, [`Bearer ${TOKEN}`, `Bearer ${config.token}`]);
  assert.deepEqual(states(picker), ['saved']);
});

test('closing the picker asks first while saves are queued, and only then', async () => {
  const picker = await openPicker(...['a', 'b', 'c', 'd', 'e', 'f'].map(picture));
  const release = [];
  answer = () => new Promise((resolve) => release.push(() => resolve(saved)));
  assert.equal(picker.asksToStay(), false);
  picker.$('all').click();
  picker.$('save').click();
  await until(() => release.length === 4, 'the first saves start');
  assert.equal(picker.asksToStay(), true);
  assert.equal(picker.$('status').textContent, '0 of 6 done. Keep this tab open.');
  release.splice(0).forEach((finish) => finish());
  await until(() => release.length === 2, 'the queued saves start');
  assert.equal(picker.asksToStay(), true);
  release.splice(0).forEach((finish) => finish());
  await until(() => picker.$('status').className === 'ok', 'the picker finishes');
  assert.equal(adds.length, 6);
  assert.equal(picker.asksToStay(), false);
});

// ---------- README.md ----------

test('the setup guide covers the release ZIP', async () => {
  const guide = await readFile(new URL('../extension/README.md', import.meta.url), 'utf8');
  assert.match(guide, /`Second-Media-Brain-extension\.zip`/);
  assert.match(guide, /Extract/);
  assert.match(guide, /select the folder that contains `manifest\.json`/);
});

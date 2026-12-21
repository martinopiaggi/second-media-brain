import { getConfig, save, suggestFolders, tagList } from './lib.js';

const $ = (id) => document.getElementById(id);
const SMALL = 200; // pixels: under this, mostly icons and tracking pixels
const AT_ONCE = 4;
const MARKS = { saving: '…', saved: '✓', skipped: '=', failed: '!' };

let config;
let page;
let saving = false;
const items = []; // { media, card, mark, on, state }

function shown({ media: { kind, width, height } }) {
  // Only a size the page knew hides a picture: one not loaded yet stays.
  const small = (width && width < SMALL) || (height && height < SMALL);
  return $(kind).checked && !($('small').checked && small);
}

const available = (item) => item.state !== 'saved' && item.state !== 'skipped';
const chosen = () => items.filter((item) => item.on && shown(item) && available(item));

function selectAll(on) {
  if (saving) return;
  for (const item of items) {
    // Select only visible media, but never leave a hidden selection behind on Clear all.
    if (!on || (shown(item) && available(item))) item.on = on;
  }
  refresh();
}

function onKey(event) {
  if (event.defaultPrevented || event.isComposing || event.altKey || event.shiftKey) return;
  if (event.target.matches?.('input:not([type=checkbox]), textarea, select') || event.target.isContentEditable) return;
  const command = event.ctrlKey || event.metaKey;
  if (command && event.key.toLowerCase() === 'a') selectAll(true);
  else if (!command && event.key === 'Escape') selectAll(false);
  else return;
  event.preventDefault();
}

function refresh() {
  let visible = 0, count = 0, hidden = 0, remaining = 0;
  for (const item of items) {
    const show = shown(item);
    if (show) {
      visible++;
      if (item.on) count++;
      else if (available(item)) remaining++;
    } else if (item.on) hidden++;
    item.card.hidden = !show;
    item.card.disabled = saving || !available(item);
    item.card.ariaPressed = String(item.on);
    if (item.card.dataset.state !== item.state) item.card.dataset.state = item.state;
    const mark = MARKS[item.state] || (item.on ? '✓' : '');
    if (item.mark.textContent !== mark) item.mark.textContent = mark;
  }
  $('empty').hidden = visible > 0;
  $('empty').textContent = 'No media matches these filters.';
  $('count').textContent = `${count} of ${visible} selected` + (hidden ? ` · ${hidden} hidden` : '');
  $('all').disabled = saving || !remaining;
  $('clear').disabled = saving || !(count + hidden);
  $('save').disabled = saving || !count;
  $('save').textContent = count ? `Save ${count}` : 'Save';
}

function card(item) {
  const { media } = item;
  const button = Object.assign(document.createElement('button'), { type: 'button', className: 'card', title: media.candidates[0] });
  const size = Object.assign(document.createElement('span'), { className: 'size' });
  if (media.width) size.textContent = `${media.width}×${media.height}`;
  const thumb = Object.assign(document.createElement('span'), { className: 'thumb' });
  if (media.preview) {
    const img = Object.assign(document.createElement('img'), { src: media.preview, alt: media.title, loading: 'lazy', referrerPolicy: 'no-referrer' });
    img.addEventListener('load', () => {
      if (!media.width && media.preview === media.candidates[0]) {
        Object.assign(media, { width: img.naturalWidth, height: img.naturalHeight });
        size.textContent = `${media.width}×${media.height}`;
        if (!shown(item)) refresh();
      }
    });
    thumb.append(img);
  } else {
    thumb.textContent = media.kind === 'video' ? 'Video' : 'Picture';
  }
  const meta = Object.assign(document.createElement('span'), { className: 'meta' });
  meta.append(size, media.kind);
  item.mark = Object.assign(document.createElement('span'), { className: 'state', ariaHidden: 'true' });
  button.append(thumb, meta, item.mark);
  button.addEventListener('click', () => {
    item.on = !item.on;
    refresh();
  });
  return button;
}

async function saveChosen() {
  const queue = chosen();
  saving = true;
  $('status').className = 'dim';
  const folder = $('folder').value.trim();
  const tags = tagList($('tags').value);
  const errors = [];
  let finished = 0;
  const worker = async () => {
    for (let item; (item = queue.shift()); ) {
      item.state = 'saving';
      refresh();
      try {
        const job = await save(config, { candidates: item.media.candidates, pageUrl: page.pageUrl, title: item.media.title }, { folder, tags });
        item.state = job.imported ? 'saved' : 'skipped';
        item.on = false;
      } catch (err) {
        item.state = 'failed';
        item.card.title = err.message;
        errors.push(err.message);
      }
      $('status').textContent = `${++finished} done…`;
      refresh();
    }
  };
  await Promise.all(Array.from({ length: AT_ONCE }, worker));
  saving = false;
  const count = (state) => items.filter((item) => item.state === state).length;
  const parts = [`${count('saved')} saved`];
  if (count('skipped')) parts.push(`${count('skipped')} already in Second Media Brain`);
  if (errors.length) parts.push(`${errors.length} failed: ${errors[0]}`);
  $('status').textContent = parts.join(' · ');
  $('status').className = errors.length ? 'error' : 'ok';
  refresh();
}

async function init() {
  const id = location.hash.slice(1);
  page = (await chrome.storage.session.get(id))[id];
  if (!page) {
    $('empty').textContent = 'This list is gone: click the Second Media Brain button on the page again.';
    $('empty').hidden = false;
    return;
  }
  config = await getConfig();
  document.title = `Save to Second Media Brain — ${page.title || page.pageUrl}`;
  $('page').textContent = page.title || page.pageUrl;
  $('folder').value = config.folder;
  $('tags').value = config.tags;
  for (const media of page.media) {
    const item = { media, on: false, state: '' };
    item.card = card(item);
    items.push(item);
  }
  $('grid').append(...items.map((item) => item.card));
  for (const id of ['image', 'gif', 'video', 'small']) $(id).addEventListener('change', refresh);
  $('all').addEventListener('click', () => selectAll(true));
  $('clear').addEventListener('click', () => selectAll(false));
  document.addEventListener('keydown', onKey);
  $('save').addEventListener('click', saveChosen);
  refresh();
  suggestFolders(config, $('folders')).catch(() => {});
}

init().catch((err) => {
  $('empty').textContent = err.message;
  $('empty').hidden = false;
});

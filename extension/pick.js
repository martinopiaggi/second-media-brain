import { describeJob, getConfig, save, suggestFolders, tagList } from './lib.js';

const $ = (id) => document.getElementById(id);
const SMALL = 200; // pixels: under this, mostly icons and tracking pixels
const AT_ONCE = 4;
const MARKS = { saving: '…', saved: '✓', skipped: '=', partial: '!', failed: '!' };

let page;
let saving = false;
const items = []; // { media, card, mark, on, state, problem }

function shown({ media: { kind, width, height } }) {
  // Only a size the page knew hides a picture: one not loaded yet stays.
  const small = (width && width < SMALL) || (height && height < SMALL);
  return $(kind).checked && !($('small').checked && small);
}

const unfinished = (item) => item.state === 'partial' || item.state === 'failed';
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
  // A failed item stays selected, so after a run the button offers what is left.
  const retry = count > 0 && chosen().every(unfinished);
  $('save').textContent = count ? `${retry ? 'Retry' : 'Save'} ${count}` : 'Save';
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

/** Saves one item, leaving its outcome in `state` and `problem`. */
async function saveItem(item, options) {
  const partial = item.state === 'partial';
  // What a partial save lacks comes from the same address: a fallback could bring a second copy of what it saved.
  const candidates = partial ? item.media.candidates.slice(0, 1) : item.media.candidates;
  item.state = 'saving';
  refresh();
  try {
    // Read each time: a retry may follow a new token in the options.
    const job = await save(await getConfig(), { candidates, pageUrl: page.pageUrl, title: item.media.title }, options);
    item.state = job.failed ? 'partial' : job.imported ? 'saved' : 'skipped';
    item.problem = job.failed ? describeJob(job) : '';
  } catch (err) {
    item.state = partial ? 'partial' : 'failed';
    item.problem = err.message;
  }
  item.on = unfinished(item);
  item.card.title = item.problem || item.media.candidates[0];
}

function showOutcome() {
  const count = (state) => items.filter((item) => item.state === state).length;
  const parts = [`${count('saved')} saved`];
  if (count('skipped')) parts.push(`${count('skipped')} already in Second Media Brain`);
  if (count('partial')) parts.push(`${count('partial')} partly saved`);
  if (count('failed')) parts.push(`${count('failed')} failed`);
  const problem = items.find(unfinished)?.problem;
  $('status').textContent = parts.join(' · ') + (problem ? ` — ${problem}` : '');
  $('status').className = problem ? 'error' : 'ok';
}

async function saveChosen() {
  const queue = chosen();
  const total = queue.length;
  saving = true;
  $('status').className = 'dim';
  const folder = $('folder').value.trim();
  const tags = tagList($('tags').value);
  let finished = 0;
  const progress = () => {
    $('status').textContent = `${finished} of ${total} done. Keep this tab open.`;
  };
  progress();
  const worker = async () => {
    for (let item; (item = queue.shift()); ) {
      await saveItem(item, { folder, tags });
      finished++;
      progress();
      refresh();
    }
  };
  await Promise.all(Array.from({ length: AT_ONCE }, worker));
  saving = false;
  showOutcome();
  refresh();
}

// The queue lives in this page, so closing it drops what hasn't started: have Chrome ask first.
function onLeave(event) {
  if (saving) event.preventDefault();
}

async function init() {
  const id = location.hash.slice(1);
  page = (await chrome.storage.session.get(id))[id];
  if (!page) {
    $('empty').textContent = 'This list is gone: click the Second Media Brain button on the page again.';
    $('empty').hidden = false;
    return;
  }
  const config = await getConfig();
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
  window.addEventListener('beforeunload', onLeave);
  refresh();
  suggestFolders(config, $('folders')).catch(() => {});
}

init().catch((err) => {
  $('empty').textContent = err.message;
  $('empty').hidden = false;
});

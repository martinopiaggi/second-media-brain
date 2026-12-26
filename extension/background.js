import { describeJob, getConfig, save } from './lib.js';

const isHttp = (url) => /^https?:\/\//i.test(url || '');
// Links worth a "Save" entry: files of pictures and videos, and X posts, whose media Second Media Brain downloads itself.
const MEDIA_LINKS = [
  ...['jpg', 'jpeg', 'png', 'gif', 'webp', 'avif', 'mp4', 'webm', 'mov'].flatMap((ext) => [`*://*/*.${ext}`, `*://*/*.${ext}?*`]),
  '*://*.x.com/*/status/*',
  '*://*.twitter.com/*/status/*',
];
const EXTENSIONS = { 'image/jpeg': 'jpg', 'image/png': 'png', 'image/gif': 'gif', 'image/webp': 'webp', 'image/avif': 'avif' };

let refreshingMenus = false;

function refreshMenus() {
  if (refreshingMenus) return;
  refreshingMenus = true;
  chrome.contextMenus.removeAll(() => {
    refreshingMenus = false;
    const { name } = chrome.runtime.getManifest();
    chrome.contextMenus.create({ id: 'save', title: `Save to ${name}`, contexts: ['image', 'video'] });
    chrome.contextMenus.create({
      id: 'save-link',
      title: `Save the linked picture or video to ${name}`,
      contexts: ['link'],
      targetUrlPatterns: MEDIA_LINKS,
    });
    chrome.contextMenus.create({ id: 'pick', title: `Save to ${name}…`, contexts: ['page', 'frame'] });
  });
}

chrome.runtime.onStartup.addListener(refreshMenus);
chrome.runtime.onInstalled.addListener(({ reason }) => {
  refreshMenus();
  if (reason === 'install') chrome.runtime.openOptionsPage();
});

chrome.action.onClicked.addListener(openPicker);

chrome.contextMenus.onClicked.addListener((info, tab) => {
  handleMenu(info, tab).catch(failed);
});

// ---------- feedback: the badge, and a notification when there is something to read ----------

function badge(text, color) {
  chrome.action.setBadgeBackgroundColor({ color });
  chrome.action.setBadgeText({ text });
  if (text !== '…') setTimeout(() => chrome.action.setBadgeText({ text: '' }), 4000);
}

function notify(title, message) {
  chrome.notifications.create({ type: 'basic', iconUrl: 'icons/icon128.png', title, message: String(message).slice(0, 300) });
}

// Every poll calls the badge, an extension API, which also keeps the worker alive through a long download.
const waiting = () => badge('…', '#5b8cff');

function done(job) {
  if (job.failed) {
    badge('!', '#e03131');
    return notify("Some of it couldn't be saved", `Save it again to retry the rest. ${describeJob(job)}`);
  }
  if (job.imported) return badge('✓', '#2f9e44');
  badge('=', '#868e96');
  notify('Already in Second Media Brain', 'This one is in your library already.');
}

function failed(err) {
  badge('!', '#e03131');
  notify("Second Media Brain couldn't save it", err.message);
}

// ---------- saving ----------

function saveMedia(config, media) {
  waiting();
  return save(config, media, { onWait: waiting });
}

/** Runs `func` in a frame of the page, with media.js loaded there. */
async function inPage(tab, frameId, func, args = []) {
  const target = { tabId: tab.id, frameIds: [frameId || 0] };
  await chrome.scripting.executeScript({ target, files: ['media.js'] });
  const [result] = await chrome.scripting.executeScript({ target, func, args });
  return result?.result;
}

async function handleMenu(info, tab) {
  if (info.menuItemId === 'save') return done(await saveElement(info, tab));
  // When X puts a layer over the photo, save just that photo, not every attachment of the linked post.
  const pageUrl = info.frameUrl || info.pageUrl;
  if (!info.srcUrl && /^https:\/\/(?:[\w-]+\.)*(?:x|twitter)\.com\//i.test(pageUrl)) {
    const [photo] = await chrome.scripting.executeScript({
      target: { tabId: tab.id, frameIds: [info.frameId || 0] },
      func: () => globalThis.__secondMediaBrainContext?.coveredSrc,
    }).catch(() => []);
    if (photo?.result) return done(await saveElement({ ...info, srcUrl: photo.result }, tab));
  }
  if (info.menuItemId === 'pick') return openPicker(tab);
  if (info.menuItemId === 'save-link') {
    const config = await getConfig();
    done(await saveMedia(config, { candidates: [info.linkUrl], pageUrl: info.pageUrl }));
  }
}

/** The picture or video right-clicked, at its full size when the page says where that is. */
async function saveElement(info, tab) {
  const config = await getConfig();
  const pageUrl = info.frameUrl || info.pageUrl;
  const src = info.srcUrl || '';
  const found = await inPage(tab, info.frameId, (src, hd) => {
    const element = [...document.querySelectorAll('img, video')].find((e) => (e.currentSrc || e.src) === src);
    return element ? globalThis.__secondMediaBrainMedia.describe(element, { hd }) : null;
  }, [src, config.hd]).catch(() => null); // out of reach: the address Chrome gave is still good
  const media = found || { candidates: [], inline: /^(?:blob|data):/i.test(src) ? src : '' };
  const candidates = [...new Set([...media.candidates, src].filter(isHttp))];
  if (candidates.length) return saveMedia(config, { candidates, pageUrl, title: media.title });
  if (!media.inline) throw new Error('This video streams in pieces, so there is no file to save.');
  const blob = await (async () => {
    const dataUrl = media.inline.startsWith('data:')
      ? media.inline
      : await inPage(tab, info.frameId, (url) => globalThis.__secondMediaBrainMedia.inline(url), [media.inline]);
    return (await fetch(dataUrl)).blob();
  })().catch(() => {
    throw new Error("The page won't hand this picture over.");
  });
  const fileName = `image.${EXTENSIONS[blob.type] || 'png'}`;
  return saveMedia(config, { blob, fileName, pageUrl: isHttp(pageUrl) ? pageUrl : '', title: media.title });
}

// ---------- the picker: every picture and video on the page ----------

async function openPicker(tab) {
  try {
    if (!isHttp(tab?.url)) throw new Error('Chrome keeps this page to itself.');
    const { hd } = await getConfig();
    const scan = async (allFrames) => {
      const target = { tabId: tab.id, allFrames };
      await chrome.scripting.executeScript({ target, files: ['context.js', 'media.js'] });
      return chrome.scripting.executeScript({ target, args: [hd], func: (hd) => globalThis.__secondMediaBrainMedia.scan({ hd }) });
    };
    // Frames from other sites may be out of reach; then the page alone.
    const results = await scan(true).catch(() => scan(false));
    const seen = new Set();
    const media = results.flatMap((result) => result.result || []).filter(({ candidates: [key] }) => !seen.has(key) && seen.add(key));
    if (!media.length) throw new Error('There are no pictures or videos on this page.');
    const id = crypto.randomUUID();
    await chrome.storage.session.set({ [id]: { pageUrl: tab.url, title: tab.title || '', media } });
    await chrome.tabs.create({ url: `pick.html#${id}`, index: tab.index + 1, openerTabId: tab.id });
  } catch (err) {
    failed(err);
  }
}

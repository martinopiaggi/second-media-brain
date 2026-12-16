// Settings and the three calls Second Media Brain answers: /api/autocomplete, /api/add and /api/jobs/<id>.

export const DEFAULT_SERVER = 'http://127.0.0.1:8095';

export async function getConfig() {
  const { config = {} } = await chrome.storage.local.get('config');
  return {
    server: (config.server || DEFAULT_SERVER).replace(/\/+$/, ''),
    token: config.token || '',
    folder: config.folder || '',
    tags: config.tags || '',
    hd: config.hd !== false,
  };
}

export async function setConfig(patch) {
  await chrome.storage.local.set({ config: { ...(await getConfig()), ...patch } });
}

export const tagList = (text) => String(text || '').split(',').map((tag) => tag.trim()).filter(Boolean);

export async function api(config, path, options = {}) {
  if (!config.token) throw new Error('Paste the token from Second Media Brain in the extension options first.');
  let response;
  try {
    response = await fetch(config.server + path, {
      ...options,
      headers: { authorization: `Bearer ${config.token}`, ...options.headers },
    });
  } catch {
    throw new Error(`Second Media Brain isn't answering at ${config.server}: is it open?`);
  }
  const data = await response.json().catch(() => ({}));
  if (response.status === 401) throw new Error('Token rejected. Copy it again from Second Media Brain.');
  if (!response.ok) throw new Error(data.error || `Second Media Brain answered ${response.status}.`);
  return data;
}

/** Folder paths ("Design / Logos") and tags, for suggestions. */
export async function suggestions(config) {
  const { folders = [], tags = [] } = await api(config, '/api/autocomplete');
  const byId = new Map(folders.map((folder) => [folder.id, folder]));
  const path = (folder, depth = 0) => {
    const parent = byId.get(folder.parentId);
    return parent && depth < 32 ? `${path(parent, depth + 1)} / ${folder.name}` : folder.name;
  };
  return { folders: folders.map((folder) => path(folder)).sort((a, b) => a.localeCompare(b)), tags };
}

/** Fills a <datalist> with the library's folder paths; quietly does nothing when Second Media Brain can't be reached. */
export async function suggestFolders(config, list) {
  try {
    const { folders } = await suggestions(config);
    list.replaceChildren(...folders.map((value) => Object.assign(document.createElement('option'), { value })));
  } catch {
    /* suggestions are a nicety */
  }
}

/**
 * Saves one picture, GIF or video and resolves the finished job: { imported, skipped, failed, errors }.
 * `media` is { candidates (addresses, best first), pageUrl, title }, or { blob, fileName, pageUrl, title } for what
 * only the page could read. `onWait` runs while Second Media Brain downloads.
 */
export async function save(config, media, { folder = config.folder, tags = tagList(config.tags), onWait } = {}) {
  let data;
  if (media.blob) {
    const form = new FormData();
    for (const [key, value] of Object.entries({ pageUrl: media.pageUrl, name: media.title, folder, tags: tags.join(',') })) {
      if (value) form.append(key, value);
    }
    form.append('file', media.blob, media.fileName);
    data = await api(config, '/api/add', { method: 'POST', body: form });
  } else {
    const [url, ...fallbackUrls] = media.candidates;
    const body = { url, fallbackUrls: fallbackUrls.slice(0, 3), pageUrl: media.pageUrl, name: media.title || undefined, folder, tags };
    data = await api(config, '/api/add', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify(body),
    });
  }
  let job = data.job;
  const started = Date.now();
  while (job.status !== 'done') {
    if (Date.now() - started > 15 * 60_000) throw new Error('Still downloading after 15 minutes: look in Second Media Brain later.');
    await onWait?.();
    await new Promise((resolve) => setTimeout(resolve, 1000));
    job = await api(config, `/api/jobs/${job.id}`);
  }
  if (!job.imported && !job.skipped) throw new Error(job.errors[0] || 'It could not be saved.');
  return job;
}

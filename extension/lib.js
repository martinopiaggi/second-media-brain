const DEFAULT_SERVER = 'http://127.0.0.1:8095';

function normalize(config) {
  return {
    server: (config.server || DEFAULT_SERVER).trim().replace(/\/+$/, ''),
    token: (config.token || '').trim(),
    folder: (config.folder || '').trim(),
    tags: (config.tags || '').trim(),
    hd: config.hd !== false,
  };
}

export async function getConfig() {
  const { config = {} } = await chrome.storage.local.get('config');
  return normalize(config);
}

export async function setConfig(values) {
  const config = normalize(values);
  validate(config);
  await chrome.storage.local.set({ config });
  return config;
}

function validate({ server, token }) {
  if (!/^smb_[a-fA-F0-9]{64}$/.test(token)) {
    throw new Error('Copy the token from Second Media Brain → Browser extension.');
  }
  const local = /^http:\/\/(?:127\.0\.0\.1|localhost)(?::(\d{1,5}))?$/i.exec(server);
  if (!local || Number(local[1]) === 0 || Number(local[1]) > 65535) {
    throw new Error('Use the local server URL shown in Second Media Brain.');
  }
}

export const tagList = (text) => String(text || '').split(',').map((tag) => tag.trim()).filter(Boolean);

async function api(config, path, options = {}) {
  validate(config);
  let response;
  try {
    response = await fetch(config.server + path, {
      ...options,
      redirect: 'error',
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

export async function suggestFolders(config, list) {
  const { folders = [] } = await api(config, '/api/autocomplete');
  const byId = new Map(folders.map((folder) => [folder.id, folder]));
  const path = (folder, depth = 0) => {
    const parent = byId.get(folder.parentId);
    return parent && depth < 32 ? `${path(parent, depth + 1)} / ${folder.name}` : folder.name;
  };
  const names = folders.map((folder) => path(folder)).sort((a, b) => a.localeCompare(b));
  list.replaceChildren(...names.map((value) => Object.assign(document.createElement('option'), { value })));
}

/** What a finished job did, for one that saved only part of its media: "2 saved, 1 already in the library, 1 failed: why". */
export function describeJob({ imported, skipped, failed, errors }) {
  const parts = [];
  if (imported) parts.push(`${imported} saved`);
  if (skipped) parts.push(`${skipped} already in the library`);
  if (failed) parts.push(`${failed} failed: ${errors[0]}`);
  return parts.join(', ');
}

/**
 * Saves one picture, GIF or video and resolves the finished job: { imported, skipped, failed, errors }. An X post
 * brings several media, so a job can resolve with some `failed`: callers must check it. Rejects when nothing was
 * saved or found in the library.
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

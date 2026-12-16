import { DEFAULT_SERVER, getConfig, setConfig, suggestFolders, suggestions } from './lib.js';

const $ = (id) => document.getElementById(id);

function status(text, kind = '') {
  $('status').textContent = text;
  $('status').className = kind;
}

$('form').addEventListener('submit', async (event) => {
  event.preventDefault();
  await setConfig({
    token: $('token').value.trim(),
    folder: $('folder').value.trim(),
    tags: $('tags').value.trim(),
    hd: $('hd').checked,
    server: $('server').value.trim() || DEFAULT_SERVER,
  });
  status('Connecting…');
  try {
    const config = await getConfig();
    await suggestions(config);
    status('Connected', 'ok');
    suggestFolders(config, $('folders'));
  } catch (err) {
    status(err.message, 'error');
  }
});

(async () => {
  const config = await getConfig();
  for (const field of ['token', 'folder', 'tags', 'server']) $(field).value = config[field];
  $('hd').checked = config.hd;
  if (config.token) suggestFolders(config, $('folders'));
})();

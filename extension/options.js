import { getConfig, setConfig, suggestFolders } from './lib.js';

const $ = (id) => document.getElementById(id);
const fields = ['token', 'folder', 'tags', 'server'];

function status(text, kind = '') {
  $('status').textContent = text;
  $('status').className = kind;
}

$('form').addEventListener('submit', async (event) => {
  event.preventDefault();
  status('Connecting…');
  try {
    const values = Object.fromEntries(fields.map((id) => [id, $(id).value]));
    const config = await setConfig({ ...values, hd: $('hd').checked });
    await suggestFolders(config, $('folders'));
    status('Connected', 'ok');
  } catch (err) {
    status(err.message, 'error');
  }
});

const config = await getConfig();
for (const id of fields) $(id).value = config[id];
$('hd').checked = config.hd;
if (config.token) suggestFolders(config, $('folders')).catch(() => {});

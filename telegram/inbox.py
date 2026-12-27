import hashlib
import json
import math
import os
import stat
import subprocess
import tempfile
from datetime import UTC, datetime
from pathlib import Path

LIMIT = 20 * 1024 * 1024
CONFIG_DIR = Path.home() / '.config' / 'second-media-brain-telegram'
FORMATS = {
    'jpg': 'image/jpeg', 'png': 'image/png', 'gif': 'image/gif', 'webp': 'image/webp',
    'avif': 'image/avif', 'mp4': 'video/mp4', 'mov': 'video/quicktime',
    'mkv': 'video/x-matroska', 'webm': 'video/webm', 'avi': 'video/x-msvideo',
}


class Rejected(Exception):
    pass


def atomic(path, data, *, replace=False):
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as f:
        temp = Path(f.name)
        try:
            f.write(data)
            f.flush()
            os.fsync(f.fileno())
            if replace:
                os.replace(temp, path)
            else:
                # Create without replacing a file another writer may have just published.
                os.link(temp, path)
        finally:
            temp.unlink(missing_ok=True)


def read_file(path, limit):
    if not stat.S_ISREG(path.lstat().st_mode):
        raise ValueError('Expected a regular file')
    with os.fdopen(os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK), 'rb') as f:
        if not stat.S_ISREG(os.fstat(f.fileno()).st_mode):
            raise ValueError('Expected a regular file')
        data = f.read(limit + 1)
    if not data or len(data) > limit:
        raise ValueError('Invalid file size')
    return data


def check_library(root):
    for path in (root, root / 'files', root / 'metadata', root / 'metadata/items'):
        if path.is_symlink() or not path.is_dir():
            raise ValueError('Choose an existing Second Media Brain library, not a symlink.')


def check_inbox(folder, library=None):
    if not folder.is_dir() or folder.is_symlink():
        raise ValueError('Create the dedicated inbox directory first.')
    inbox = folder.resolve()
    for other in (CONFIG_DIR, Path(__file__).parent, library):
        if other is None:
            continue
        other = other.resolve()
        if inbox.is_relative_to(other) or other.is_relative_to(inbox):
            raise ValueError('Keep the inbox separate from configuration, code and the library.')
    if (folder / 'metadata/items').exists():
        raise ValueError('Do not use a library as the inbox.')


def probe(raw):
    if not 0 < len(raw) <= LIMIT:
        raise Rejected('Send a nonempty file up to 20 MB.')
    with tempfile.NamedTemporaryFile() as f:
        f.write(raw)
        f.flush()
        args = ['ffprobe', '-v', 'error', '-protocol_whitelist', 'file',
                '-format_whitelist', 'mov,matroska,avi,gif,jpeg_pipe,png_pipe,webp_pipe',
                '-select_streams', 'v:0', '-show_entries',
                'stream=width,height:stream_disposition=attached_pic:format=format_name,duration:format_tags=major_brand',
                '-of', 'json', f.name]
        try:
            data = json.loads(subprocess.check_output(args, stderr=subprocess.DEVNULL, timeout=20))
            stream = data['streams'][0]
            fmt = data['format']
            container = fmt['format_name'].split(',')[0]
            if container == 'mov':
                brand = fmt.get('tags', {}).get('major_brand', '').strip()
                ext = {'qt': 'mov', 'avif': 'avif', 'avis': 'avif'}.get(brand, 'mp4')
            elif container == 'matroska':
                ext = 'webm' if b'webm' in raw[:256] else 'mkv'
            else:
                ext = {'jpeg_pipe': 'jpg', 'png_pipe': 'png', 'webp_pipe': 'webp', 'gif': 'gif', 'avi': 'avi'}[container]
            width, height = stream['width'], stream['height']
            if width <= 0 or height <= 0 or width * height > 100_000_000 or stream.get('disposition', {}).get('attached_pic'):
                raise ValueError()
            duration = float(fmt.get('duration', 0))
        except (subprocess.SubprocessError, KeyError, IndexError, ValueError, TypeError):
            raise Rejected('Unsupported or damaged media. Send a photo, GIF or video.') from None
    info = {'width': width, 'height': height, 'mime': FORMATS[ext]}
    if math.isfinite(duration) and duration > 0:
        info['duration'] = duration
    return ext, info


def queue(folder, raw, caption, timestamp):
    check_inbox(folder)
    probe(raw)
    digest = hashlib.sha256(raw).hexdigest()
    media = folder / f'{digest}.media'
    manifest = folder / f'{digest}.json'
    if manifest.is_symlink() or (manifest.exists() and not manifest.is_file()):
        raise ValueError('Invalid delivery marker')
    if media.exists():
        if read_file(media, LIMIT) != raw:
            raise ValueError('Conflicting delivery')
    else:
        atomic(media, raw)
    if not manifest.exists():
        atomic(manifest, json.dumps({'date': timestamp, 'caption': caption}).encode())
    return 'Queued for the desktop.'


def store(root, raw, caption, timestamp):
    check_library(root)
    ext, details = probe(raw)
    item = 'tg' + hashlib.sha256(raw).hexdigest()[:32]
    records = root / 'metadata/items'
    files = root / 'files'
    filename = f'{item}.{ext}'
    # IDs survive file renames. Never reset an edited or trashed record on redelivery.
    for path in records.glob('*.json'):
        if '.sync-conflict-' in path.name or path.name.startswith('._'):
            continue
        if path.is_symlink() or not path.is_file():
            raise ValueError('Expected a regular item file')
        record = json.loads(path.read_bytes())
        if record['id'] == item:
            if record.get('file', path.stem) != path.stem or read_file(files / path.stem, LIMIT) != raw:
                raise ValueError('Conflicting library item')
            if record.get('trashed'):
                return 'Already in Trash. Restore it in Second Media Brain.'
            return 'Already in Second Media Brain.'
        if path.stem.casefold() == filename.casefold():
            raise ValueError('Conflicting item filename')

    created = datetime.fromtimestamp(timestamp, UTC)
    stamp = created.isoformat(timespec='milliseconds').replace('+00:00', 'Z')
    name = ' '.join(caption.split())[:120] or created.strftime('Telegram %Y-%m-%d %H.%M.%S')
    record = dict(id=item, name=name, source='telegram', size=len(raw), tags=['telegram'],
                  created=stamp, updated=stamp, **details)
    if caption:
        record['text'] = caption
    data = (json.dumps(record, indent=2, ensure_ascii=False) + '\n').encode()
    original = files / filename
    if original.exists():
        # A previous attempt may have stopped between the two atomic publications.
        if read_file(original, LIMIT) != raw:
            raise ValueError('Conflicting original')
    else:
        if any(p.name.casefold() == filename.casefold() for p in files.iterdir()):
            raise ValueError('Conflicting original filename')
        atomic(original, raw)
    atomic(records / (filename + '.json'), data)
    return 'Saved to Second Media Brain.'

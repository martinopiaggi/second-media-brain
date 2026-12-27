import argparse
import hashlib
import json
import logging
import os
import re
import time
from pathlib import Path

from inbox import LIMIT, Rejected, check_inbox, check_library, read_file, store

logger = logging.getLogger(__name__)
MANIFEST = re.compile(r'[a-f0-9]{64}\.json')


def ingest(library, manifest):
    if not MANIFEST.fullmatch(manifest.name):
        raise ValueError('Invalid delivery name')
    meta = json.loads(read_file(manifest, 65536))
    caption, timestamp = meta['caption'], meta['date']
    if not isinstance(caption, str) or len(caption) > 4096 or type(timestamp) is not int or timestamp <= 0:
        raise ValueError('Invalid delivery metadata')
    media = manifest.with_suffix('.media')
    raw = read_file(media, LIMIT)
    if hashlib.sha256(raw).hexdigest() != manifest.stem:
        raise ValueError('Incomplete or damaged delivery')
    store(library, raw, caption, timestamp)
    # Both files can sync in either order. Only acknowledge after the library write succeeds.
    manifest.unlink()
    media.unlink()


def scan(folder, library):
    check_inbox(folder, library)
    check_library(library)
    pending = 0
    for path in folder.glob('*.json'):
        if not MANIFEST.fullmatch(path.name):
            continue
        try:
            ingest(library, path)
            logger.info('Imported Telegram delivery')
        except (OSError, ValueError, TypeError, KeyError, OverflowError, Rejected) as exc:
            pending += 1
            logger.warning('Delivery incomplete or invalid (%s)', type(exc).__name__)
    return pending


def main():
    parser = argparse.ArgumentParser(description='Import a synced Telegram inbox on one desktop.')
    parser.add_argument('--library', required=True, type=Path)
    parser.add_argument('--inbox', required=True, type=Path)
    parser.add_argument('--once', action='store_true', help='scan once; exit 1 if deliveries remain pending')
    args = parser.parse_args()
    os.umask(0o077)
    logging.basicConfig(level=logging.INFO)
    while True:
        try:
            pending = scan(args.inbox, args.library)
        except (OSError, ValueError):
            parser.error('Check the inbox and library directories. They must be separate and available.')
        if args.once:
            return int(bool(pending))
        time.sleep(10)


if __name__ == '__main__':
    raise SystemExit(main())

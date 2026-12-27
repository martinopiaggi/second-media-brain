import argparse
import fcntl
import json
import logging
import os
import re
import time
from contextlib import contextmanager
from functools import partial
from http.client import HTTPException, HTTPSConnection
from pathlib import Path

from inbox import CONFIG_DIR, LIMIT, Rejected, atomic, check_inbox, check_library, queue, read_file, store

CONFIG = CONFIG_DIR / 'config.json'
CURSOR = CONFIG_DIR / 'offset'
logger = logging.getLogger(__name__)
TOKEN = re.compile(r'[1-9][0-9]*:[A-Za-z0-9_-]{25,}')


@contextmanager
def exclusive():
    CONFIG_DIR.mkdir(parents=True, mode=0o700, exist_ok=True)
    if CONFIG_DIR.is_symlink() or CONFIG_DIR.stat().st_mode & 0o077:
        raise SystemExit('Configuration directory must be private (chmod 700).')
    with (CONFIG_DIR / 'lock').open('a') as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            raise SystemExit('Stop the running bot or setup before continuing.') from None
        yield


def load_config():
    if CONFIG.is_symlink() or not CONFIG.is_file() or CONFIG.stat().st_mode & 0o077:
        raise SystemExit('Run setup.py first. Configuration must be private (chmod 600).')
    config = json.loads(read_file(CONFIG, 4096))
    owner, token = config['owner'], config['token']
    if type(owner) is not int or owner <= 0 or not TOKEN.fullmatch(token):
        raise SystemExit('Invalid configuration. Run setup again.')
    return owner, token


class TelegramError(Exception):
    def __init__(self, status):
        self.status = status
        super().__init__(f'Telegram returned HTTP {status}')


class Telegram:
    def __init__(self, token):
        self.token = token

    def request(self, path, body=None):
        # The token is part of the path. Don't follow redirects or log requests.
        conn = HTTPSConnection('api.telegram.org', timeout=60)
        try:
            if body is None:
                conn.request('GET', path)
            else:
                conn.request('POST', path, json.dumps(body).encode(), {'Content-Type': 'application/json'})
            response = conn.getresponse()
            if response.status != 200:
                raise TelegramError(response.status)
            return response.read(LIMIT + 1)
        finally:
            conn.close()

    def call(self, method, **params):
        result = json.loads(self.request(f'/bot{self.token}/{method}', params))
        if not result.get('ok'):
            raise TelegramError(result.get('error_code', 500))
        return result['result']

    def download(self, media):
        if media.get('file_size', 0) > LIMIT:
            raise Rejected('Telegram only lets bots download up to 20 MB.')
        try:
            info = self.call('getFile', file_id=media['file_id'])
            if info.get('file_size', 0) > LIMIT:
                raise Rejected('Telegram only lets bots download up to 20 MB.')
            raw = self.request(f"/file/bot{self.token}/{info['file_path']}")
        except TelegramError as exc:
            if exc.status in (400, 404):
                raise Rejected('Telegram cannot deliver this file. Resend it under 20 MB.') from None
            raise
        if len(raw) > LIMIT:
            raise Rejected('Telegram only lets bots download up to 20 MB.')
        if not raw or len(raw) != info.get('file_size', media.get('file_size', len(raw))):
            raise ValueError('Incomplete download')
        return raw


def private_sender(message):
    sender = message.get('from', {}).get('id')
    chat = message.get('chat', {})
    if type(sender) is int and sender > 0 and chat.get('type') == 'private' and chat.get('id') == sender:
        return sender


def attachment(message):
    if message.get('photo'):
        return max(message['photo'], key=lambda photo: photo['width'] * photo['height'])
    for key in ('animation', 'video', 'video_note', 'document'):
        if message.get(key):
            return message[key]


def handle(api, owner, update, save, captions=False):
    message = update.get('message', {})
    if private_sender(message) != owner:
        return
    media = attachment(message)
    response = 'Send a picture, GIF or video up to 20 MB. Send as a file for original quality.'
    if media:
        caption = message.get('caption', '')[:4096] if captions else ''
        try:
            response = save(api.download(media), caption, message['date'])
        except Rejected as exc:
            response = str(exc)
    try:
        api.call('sendMessage', chat_id=owner, text=response)
    except (OSError, HTTPException, TelegramError, ValueError, KeyError):
        logger.warning('Could not send confirmation; not repeating download')


def poll(api, owner, save, captions):
    offset = int(read_file(CURSOR, 32)) if CURSOR.exists() else 0
    updates = api.call('getUpdates', offset=offset, timeout=30, allowed_updates=['message'], limit=20)
    for update in updates:
        handle(api, owner, update, save, captions)
        atomic(CURSOR, str(update['update_id'] + 1).encode(), replace=True)


def main():
    parser = argparse.ArgumentParser(description='Receive media from your paired Telegram chat.')
    target = parser.add_mutually_exclusive_group(required=True)
    target.add_argument('--library', type=Path, help='local mode: existing Second Media Brain library')
    target.add_argument('--inbox', type=Path, help='relay mode: dedicated synced directory')
    parser.add_argument('--captions', action='store_true', help='also save message captions as titles and source text')
    args = parser.parse_args()
    if args.library:
        check_library(args.library)
        save = partial(store, args.library)
    else:
        check_inbox(args.inbox)
        save = partial(queue, args.inbox)
    os.umask(0o077)
    with exclusive():
        owner, token = load_config()
        api = Telegram(token)
        delay = 2
        while True:
            try:
                poll(api, owner, save, args.captions)
                delay = 2
            except Exception as exc:
                # Even exception text can contain a token, local path or message.
                logger.error('Polling or storage failed (%s); retrying in %ds', type(exc).__name__, delay)
                time.sleep(delay)
                delay = min(delay * 2, 120)


if __name__ == '__main__':
    try:
        main()
    except KeyboardInterrupt:
        pass
    except Exception as exc:
        raise SystemExit(f'Cannot start ({type(exc).__name__}). Check setup and destination directories.') from None

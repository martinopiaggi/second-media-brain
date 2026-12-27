import getpass
import json
import os
import re
import secrets
import sys
import time
import warnings

from bot import CONFIG, CURSOR, TOKEN, Telegram, TelegramError, exclusive, load_config, private_sender
from inbox import atomic


def verify(raw):
    token = re.sub(r'\x1b\[20[01]~|[\u200b-\u200f\u2060\ufeff]', '', raw).strip().removeprefix('bot')
    if not TOKEN.fullmatch(token):
        raise SystemExit('Paste only the complete token from BotFather.')
    api = Telegram(token)
    me = api.call('getMe')
    username = me.get('username', '')
    if not me.get('is_bot') or str(me.get('id')) != token.split(':')[0] or not re.fullmatch(r'[A-Za-z0-9_]+', username):
        raise SystemExit('Could not verify the bot identity.')
    if api.call('getWebhookInfo').get('url'):
        raise SystemExit('This bot already has an active webhook. Choose a dedicated bot.')
    return token, api, username


def pair(api, username):
    code = secrets.token_urlsafe(24)
    print('Open this one-time link in your own Telegram account and press Start:')
    print(f'https://t.me/{username}?start={code}', flush=True)
    deadline = time.monotonic() + 300
    offset = 0
    while time.monotonic() < deadline:
        updates = api.call('getUpdates', offset=offset, allowed_updates=['message'], timeout=20)
        for update in updates:
            offset = update['update_id'] + 1
            message = update.get('message', {})
            owner = private_sender(message)
            if owner and message.get('text') == '/start ' + code:
                if time.monotonic() >= deadline:
                    break
                if input(f'Allow only Telegram user {owner}? [y/N] ').strip().lower() != 'y':
                    raise SystemExit('Not paired.')
                return owner, offset
    raise SystemExit('Pairing timed out. Run setup again.')


def configure(raw):
    token, api, username = verify(raw)
    if CONFIG.exists():
        owner, old = load_config()
        if old.split(':')[0] != token.split(':')[0]:
            raise SystemExit('Different bot. Reset the existing pairing before switching bots.')
    else:
        owner, offset = pair(api, username)
        atomic(CURSOR, str(offset).encode(), replace=True)
    atomic(CONFIG, json.dumps({'token': token, 'owner': owner}).encode(), replace=True)
    print('Paired. Start bot.py on this machine to receive new messages.')


def main():
    if len(sys.argv) != 1 or not sys.stdin.isatty() or not sys.stdout.isatty():
        raise SystemExit('Run setup.py without arguments in an interactive terminal. For SSH use ssh -t.')
    os.umask(0o077)
    with exclusive(), warnings.catch_warnings():
        warnings.simplefilter('error', getpass.GetPassWarning)
        configure(getpass.getpass('BotFather token (hidden): '))


if __name__ == '__main__':
    try:
        main()
    except (KeyboardInterrupt, EOFError):
        sys.exit('Pairing cancelled.')
    except TelegramError as exc:
        sys.exit(f'Telegram returned HTTP {exc.status}. Check the token and stop any other poller.')
    except Exception as exc:
        sys.exit(f'Setup failed ({type(exc).__name__}). Check permissions and network access.')

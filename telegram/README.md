# Telegram inbox

Send a photo, GIF or video to a bot you own. It appears in Second Media Brain with the `telegram` tag, even if the desktop app was closed. This is an optional Linux companion, not a hosted service. It never needs a public port, webhook or browser extension token.

| Mode | Where the bot runs | What happens when the PC is off |
| --- | --- | --- |
| [Local](#local) | Your PC | Telegram holds undelivered updates for **at most 24 hours**. |
| [Relay](#relay) | Your own always-on server | The server queues files until your PC syncs and imports them. Only the PC needs access to the library. |

## Requirements

- Linux, Python 3.11+ (standard library only), FFmpeg including `ffprobe`, and a filesystem supporting hard links. For the relay, install these on **both** machines and set up [Syncthing](https://syncthing.net/) or equivalent two-way file sync.
- An existing library created with Second Media Brain, and a backup. Use one receiver per bot and one importer per inbox. Stop any previous integration first.
- Extract `Second-Media-Brain-telegram.zip` or use the repository's `telegram/` directory. Run the commands below from that directory. The desktop packages do not install or start these scripts.

## Pair once

On the machine that will **receive Telegram messages** (the PC for local mode, the server for relay mode):

1. In Telegram, open [BotFather](https://t.me/BotFather), use `/newbot` and create a dedicated bot. Don't reuse a bot with a webhook or another poller.
2. In a private interactive terminal, run `python3 -B setup.py`. For a server, log in with SSH first. Paste only the bot token at the hidden prompt. Never put it in a command, service file, repository or shared directory.
3. Open the five-minute link in your own Telegram account. Check the bot name, press **Start**, then confirm the account ID in the terminal only if you initiated the request. Don't share the link. Start the receiver before sending media; pairing ignores earlier messages.

Only messages from that account in its matching private chat are processed. Other users, groups and channels get no reply. Pairing never enables a service.

## Local

Use the actual library directory, not its `files/` subdirectory. For example:

```sh
python3 -B bot.py --library "$HOME/Pictures/References"
```

Send a photo to the bot and look for `#telegram` in the desktop app. A successful reply means the files were written. Use **Ctrl+R** if needed. Leave the command running or install the optional service below. **Ctrl+C** stops it.

## Relay

1. Create a dedicated empty directory on both machines, for example `mkdir -m 700 "$HOME/TelegramInbox"`. Share **only that directory** in send/receive mode. Keep the library, configuration and source code outside it. Use trusted devices only.
2. On the paired server, run:

   ```sh
   python3 -B bot.py --inbox "$HOME/TelegramInbox"
   ```

3. On one desktop, run the importer. It needs no Telegram credentials and makes no network requests:

   ```sh
   python3 -B importer.py --inbox "$HOME/TelegramInbox" --library "$HOME/Pictures/References"
   ```

The bot's reply means **queued**, not imported. The inbox holds a `.media` file named by SHA-256 and a matching `.json` containing only the message date and optional caption. The desktop checks the bytes, probes the media again, writes the original followed by its item record, then removes the delivered pair. Deletions sync back to the server. Missing or damaged files stay pending for retry. `--once` scans once and exits nonzero if a manifest is still pending. Don't share an inbox between multiple importers.

## Privacy and limits

- Telegram bot chats are **not end-to-end encrypted**. Telegram, the receiver and anyone with access to the shared inbox can read the media. Original files may contain location or other embedded metadata. Backups and sync history may retain deleted files. Checksums check integrity, not the identity of a sync peer.
- The default discards captions. Add `--captions` to **bot.py** to keep them as source text and use the first 120 characters as a title. No account IDs, Telegram file IDs, usernames, forwarded-message details or sender filenames are copied into library records or the inbox.
- The [hosted Bot API](https://core.telegram.org/bots/api#getfile) limits downloads to **20 MB**. Send as a **file** for original quality. The receiver checks the content rather than trusting filenames. Supported formats: JPEG, PNG, GIF, WebP, AVIF, MP4, MOV, WebM, MKV and AVI, subject to your FFmpeg build.
- Repeated Telegram deliveries of the same bytes keep the first item, including edits and Trash state. The inbox does not modify unrelated desktop imports. Imports are external changes, not desktop undo steps.
- The token and paired ID are in `~/.config/second-media-brain-telegram/config.json` (mode `600`). The polling offset and lock stay in the same private directory (mode `700`). Never share it, the pairing terminal or unredacted logs. The scripts log error types instead of Telegram URLs or message contents.
- To rotate a token, stop the receiver, revoke it with BotFather, run setup again for the same bot and restart. This keeps the paired owner. To change bots or owners, stop the receiver, revoke the old token and remove **only** the receiver's `config.json` and `offset` before pairing again.

## Optional systemd user services

First verify the foreground commands. Stop them before enabling a service. On each machine, install the scripts and copy **only the relevant template**:

```sh
install -d "$HOME/.local/share/second-media-brain-telegram" "$HOME/.config/systemd/user"
install -m 644 bot.py importer.py inbox.py setup.py "$HOME/.local/share/second-media-brain-telegram/"
unit=second-media-brain-telegram.service  # use second-media-brain-import.service on the relay desktop
install -m 644 "services/$unit" "$HOME/.config/systemd/user/$unit"
```

Edit the **installed copy**, not the repository. Set both `ExecStart` and `ReadWritePaths` to your chosen directories (`%h` is your home). The receiver template defaults to local mode. On a relay server replace `--library "%h/Pictures/References"` with `--inbox %h/TelegramInbox` and replace the library path in `ReadWritePaths` with `%h/TelegramInbox`, keeping the private configuration path. On the relay desktop edit the importer template instead.

```sh
systemctl --user daemon-reload
systemctl --user enable --now "$unit"
systemctl --user status "$unit"
```

For an always-on server, check that the user service runs after logout. To stop it, use `systemctl --user disable --now "$unit"`. Nothing needs to run as root.

## Offline checks

```sh
python3 -B -m unittest discover -s tests -v
```

Tests use simulated Telegram responses, generated media and disposable libraries. No real bot, credentials, sync connection or desktop library are needed.

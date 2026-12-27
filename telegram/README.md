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

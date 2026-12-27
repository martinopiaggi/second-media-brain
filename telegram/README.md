# Telegram inbox

Send photos, GIFs and videos to your own bot. Search for `#telegram` in Second Media Brain to find them. The desktop app can be closed.

| Choose | Where the bot runs | When your PC is off |
| --- | --- | --- |
| [Local](#local) | Your Linux PC | Telegram holds messages for up to 24 hours. |
| [Relay](#relay) | Your Linux server | The server queues files until your PC syncs. |

**Privacy:** Bot chats aren't end-to-end encrypted. Only your paired private chat can submit files. Captions are off by default. Add `--captions` to `bot.py` to save them. The download limit is **20 MB** per file.

## Before you start

- Create a library in Second Media Brain and back it up.
- Install Python 3.11+ and FFmpeg with `ffprobe` on each machine. Use a filesystem that supports hard links.
- Extract `Second-Media-Brain-telegram.zip` or use the repository's `telegram/` folder. Run the commands from that folder.

## Pair once

On the computer that runs the bot:

1. Open [BotFather](https://t.me/BotFather) and send `/newbot` to create a dedicated bot.
2. Run `python3 -B setup.py` in a private terminal. Paste the token at the hidden prompt. Keep it out of commands, Git and synced folders.
3. Open the five-minute link in your own Telegram account. Check the bot name, press **Start**, then confirm your ID in the terminal. Don't share the link.

Start **one** receiver below before sending files. Replace the example library path with the folder containing `files/` and `metadata/`.

## Local

```sh
python3 -B bot.py --library "$HOME/Pictures/References"
```

Leave this running. Send a photo to the bot. **Saved** means it's in the library. Press **Ctrl+R** in the app if needed. Stop the receiver with **Ctrl+C**.

## Relay

Create an empty folder on both machines with `mkdir -m 700 "$HOME/TelegramInbox"`. Use [Syncthing](https://syncthing.net/) to sync **only this folder** in both directions. Keep your library, code and bot configuration outside it.

**On the paired server:**

```sh
python3 -B bot.py --inbox "$HOME/TelegramInbox"
```

**On one desktop** (no token needed):

```sh
python3 -B importer.py --inbox "$HOME/TelegramInbox" --library "$HOME/Pictures/References"
```

**Queued** means the server received the file. The desktop checks each delivery, imports it and removes the inbox copy from both machines through sync. Incomplete files stay queued for retry.

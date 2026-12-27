import hashlib
import json
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import Mock, patch

import bot
import importer
import inbox
import setup


def message(sender=7, chat=7, kind='private', update=1, **fields):
    return {'update_id': update, 'message': {
        'from': {'id': sender}, 'chat': {'id': chat, 'type': kind}, 'date': 100, **fields,
    }}


class PairingTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        folder = Path(temp.name) / 'private'
        self.patch(bot, 'CONFIG_DIR', folder)
        for module in (bot, setup):
            self.patch(module, 'CONFIG', folder / 'config.json')
            self.patch(module, 'CURSOR', folder / 'offset')
        self.token = '12:' + 'test_' * 7
        self.api = self.patch(setup, 'Telegram', Mock()).return_value
        self.identity = {'id': 12, 'username': 'ExampleInboxBot', 'is_bot': True}

    def patch(self, module, name, value):
        change = patch.object(module, name, value)
        self.addCleanup(change.stop)
        return change.start()

    def test_owner_confirms_one_time_code_in_matching_private_chat(self):
        start = '/start valid'
        self.api.call.side_effect = [self.identity, {}, [
            message(text='/start wrong'), message(kind='group', text=start),
            message(chat=3, text=start), message(update=4, text=start),
            message(update=5, document={'file_id': 'next'}),
        ]]
        with bot.exclusive(), patch('secrets.token_urlsafe', return_value='valid'), \
                patch('builtins.input', return_value='y') as confirm, patch('builtins.print') as output:
            setup.configure('  bot' + self.token + '\n')
            confirm.assert_called_once()
            self.assertNotIn(self.token, str(output.call_args_list))
            self.assertEqual(bot.load_config(), (7, self.token))
            self.assertEqual(bot.CURSOR.read_text(), '5')
            self.assertEqual(bot.CONFIG.stat().st_mode & 0o777, 0o600)
            self.assertEqual(bot.CONFIG_DIR.stat().st_mode & 0o777, 0o700)
            self.api.download.assert_not_called()
            with self.assertRaises(SystemExit), bot.exclusive():
                self.fail('second poller started')
            bot.CONFIG.chmod(0o644)
            with self.assertRaises(SystemExit):
                bot.load_config()

    def test_declined_or_expired_pairing_does_not_store_credentials(self):
        self.api.call.return_value = [message(text='/start valid')]
        with patch('secrets.token_urlsafe', return_value='valid'), patch('builtins.print'):
            with patch('builtins.input', return_value='n'), self.assertRaisesRegex(SystemExit, 'Not paired'):
                setup.pair(self.api, 'ExampleInboxBot')
            with patch('time.monotonic', side_effect=[0, 1, 301, 302]), self.assertRaisesRegex(SystemExit, 'timed out'):
                setup.pair(self.api, 'ExampleInboxBot')
        self.assertFalse(bot.CONFIG.exists())

    def test_rotation_retains_owner_and_offset_and_rejects_another_bot(self):
        self.api.call.side_effect = [self.identity, {}, dict(self.identity, id=13), {}]
        with bot.exclusive(), patch('builtins.print'):
            inbox.atomic(bot.CONFIG, json.dumps({'token': self.token, 'owner': 7}).encode())
            inbox.atomic(bot.CURSOR, b'44')
            new = self.token + 'x'
            setup.configure(new)
            with self.assertRaisesRegex(SystemExit, 'Different bot'):
                setup.configure('13:' + 'sample' * 6)
            self.assertEqual(bot.load_config(), (7, new))
            self.assertEqual(bot.CURSOR.read_text(), '44')

    def test_invalid_token_and_existing_webhook(self):
        with self.assertRaises(SystemExit):
            setup.verify('invalid')
        self.api.call.assert_not_called()
        self.api.call.side_effect = [self.identity, {'url': 'https://example.invalid/webhook'}]
        with self.assertRaisesRegex(SystemExit, 'webhook') as error:
            setup.verify(self.token)
        self.assertNotIn(self.token, str(error.exception))

    def test_poll_retries_failed_storage_without_acknowledging_later_updates(self):
        self.api.call.return_value = [message(sender=3), message(video={'file_id': 'clip'}, update=2),
                                      message(update=3)]
        with bot.exclusive():
            with self.assertRaises(OSError):
                bot.poll(self.api, 7, Mock(side_effect=OSError()), False)
            self.assertEqual(bot.CURSOR.read_text(), '2')
            self.api.call.side_effect = [self.api.call.return_value[1:], True, True]
            bot.poll(self.api, 7, Mock(return_value='Stored'), False)
            self.assertEqual(bot.CURSOR.read_text(), '4')
            self.assertEqual(self.api.call.call_args_list[1].kwargs['offset'], 2)


class ReceiverTests(unittest.TestCase):
    def test_rejects_other_users_and_groups_before_downloading_or_replying(self):
        api, save = Mock(), Mock()
        for sender, chat, kind in [(9, 9, 'private'), (9, 7, 'private'), (7, 9, 'private'), (7, 7, 'group')]:
            bot.handle(api, 7, message(sender, chat, kind, video={'file_id': 'clip'}), save)
        bot.handle(api, 7, {'channel_post': {}}, save)
        self.assertFalse(api.mock_calls)
        save.assert_not_called()

    def test_largest_photo_and_opt_in_captions(self):
        api, save = Mock(), Mock(return_value='Saved')
        sizes = [{'width': 10, 'height': 9}, {'width': 8, 'height': 7}]
        update = message(photo=sizes, caption='Private caption')
        bot.handle(api, 7, update, save)
        api.download.assert_called_once_with(sizes[0])
        save.assert_called_once_with(api.download.return_value, '', 100)
        bot.handle(api, 7, update, save, captions=True)
        save.assert_called_with(api.download.return_value, 'Private caption', 100)
        self.assertNotIn('Private caption', str(api.call.call_args_list))

    def test_download_size_and_incomplete_body(self):
        api = bot.Telegram('test')
        with patch.object(api, 'request') as request:
            with self.assertRaises(inbox.Rejected):
                api.download({'file_size': inbox.LIMIT + 1})
            request.assert_not_called()
            request.side_effect = [json.dumps({'ok': True, 'result': {'file_size': 5, 'file_path': 'file'}}), b'abc']
            with self.assertRaisesRegex(ValueError, 'Incomplete'):
                api.download({'file_id': 'doc'})

    def test_failed_reply_does_not_retry_or_log_secret_text(self):
        api = Mock()
        api.call.side_effect = OSError('private request path')
        save = Mock(return_value='Saved')
        with self.assertLogs(level='WARNING') as logs:
            bot.handle(api, 7, message(animation={'file_id': 'clip'}), save)
        save.assert_called_once()
        self.assertNotIn('private request path', str(logs.output))


class DeliveryTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        temp = tempfile.TemporaryDirectory()
        cls.addClassCleanup(temp.cleanup)
        cls.samples = {}
        for ext in ('jpg', 'png', 'gif', 'mp4', 'webm'):
            path = Path(temp.name) / ('sample.' + ext)
            frames = '2' if ext in ('mp4', 'webm') else '1'
            subprocess.run(['ffmpeg', '-v', 'error', '-f', 'lavfi', '-i', 'testsrc2=size=128x96:rate=5',
                            '-threads', '1', '-frames:v', frames, str(path)], check=True, timeout=30)
            cls.samples[ext] = path.read_bytes()

    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name) / 'Library'
        self.records = self.root / 'metadata/items'
        self.files = self.root / 'files'
        self.folder = Path(temp.name) / 'Inbox'
        for path in (self.records, self.files, self.folder):
            path.mkdir(parents=True)
        self.raw = self.samples['jpg']
        self.digest = hashlib.sha256(self.raw).hexdigest()
        self.manifest = self.folder / (self.digest + '.json')
        self.media = self.manifest.with_suffix('.media')

    def test_local_imports_match_actual_content_without_chat_metadata(self):
        for ext, raw in self.samples.items():
            api = Mock()
            api.download.return_value = raw
            update = message(document={'file_name': 'private.txt', 'file_id': 'opaque', 'mime_type': 'text/plain'},
                             caption='private caption')
            bot.handle(api, 7, update, lambda *args: inbox.store(self.root, *args))
            original, = self.files.glob('*.' + ext)
            self.assertEqual(original.read_bytes(), raw)
            record = json.loads((self.records / (original.name + '.json')).read_bytes())
            self.assertEqual((record['width'], record['height'], record['tags']), (128, 96, ['telegram']))
            self.assertEqual(record['source'], 'telegram')
            self.assertNotIn('text', record)
            self.assertNotIn('private', str(record))
            self.assertNotIn('opaque', str(record))

    def test_relay_waits_for_content_then_cleans_up_only_its_delivery(self):
        inbox.queue(self.folder, self.raw, 'Lighting', 100)
        self.assertEqual(json.loads(self.manifest.read_bytes()), {'date': 100, 'caption': 'Lighting'})
        self.media.unlink()
        with self.assertRaises(FileNotFoundError):
            importer.ingest(self.root, self.manifest)
        self.media.write_bytes(b'wrong')
        with self.assertRaises(ValueError):
            importer.ingest(self.root, self.manifest)
        self.assertFalse(list(self.records.iterdir()))
        self.media.write_bytes(self.raw)
        unrelated = self.folder / 'other.json'
        unrelated.write_text('{}')
        self.assertEqual(importer.scan(self.folder, self.root), 0)
        self.assertEqual(list(self.folder.iterdir()), [unrelated])
        path, = self.records.iterdir()
        self.assertEqual(json.loads(path.read_bytes())['text'], 'Lighting')

    def test_replay_preserves_edits_renames_and_trash(self):
        inbox.store(self.root, self.raw, 'Initial', 100)
        path, = self.records.iterdir()
        item = json.loads(path.read_bytes())
        item.update(notes='Keep', trashed=item['created'])
        renamed = self.records / 'Renamed.jpg.json'
        renamed.write_text(json.dumps(item))
        path.unlink()
        (self.files / path.stem).rename(self.files / renamed.stem)
        self.assertIn('Trash', inbox.store(self.root, self.raw, 'Different', 111))
        self.assertEqual(list(self.records.iterdir()), [renamed])
        self.assertEqual(json.loads(renamed.read_bytes()), item)

    def test_rejected_content_and_oversize_do_not_leave_deliveries(self):
        for data in (b'', b'<html>expired</html>', b'x' * (inbox.LIMIT + 1)):
            with self.assertRaises(inbox.Rejected):
                inbox.queue(self.folder, data, '', 100)
        self.assertFalse(list(self.folder.iterdir()))

    def test_invalid_delivery_does_not_block_the_rest_or_reveal_its_caption(self):
        bad = self.folder / ('0' * 64 + '.json')
        bad.write_text(json.dumps({'caption': 'not public', 'date': 'bad'}))
        inbox.queue(self.folder, self.raw, '', 100)
        with self.assertLogs(level='WARNING') as logs:
            self.assertEqual(importer.scan(self.folder, self.root), 1)
        self.assertNotIn('not public', str(logs.output))
        self.assertEqual(list(self.folder.iterdir()), [bad])
        self.assertEqual(len(list(self.records.iterdir())), 1)

    def test_conflict_retains_the_original_and_delivery_for_retry(self):
        inbox.queue(self.folder, self.raw, '', 100)
        original = self.files / ('tg' + self.digest[:32] + '.jpg')
        original.write_bytes(b'keep')
        with self.assertRaises(ValueError):
            importer.ingest(self.root, self.manifest)
        self.assertEqual(original.read_bytes(), b'keep')
        self.assertTrue(self.manifest.is_file() and self.media.is_file())
        self.assertFalse(list(self.records.iterdir()))
        original.write_bytes(self.raw)
        importer.ingest(self.root, self.manifest)
        self.assertEqual(len(list(self.records.iterdir())), 1)

    def test_rejects_overlapping_directories_and_symlinked_deliveries(self):
        for folder in (self.root, self.files, self.root.parent):
            with self.assertRaises(ValueError):
                inbox.check_inbox(folder, self.root)
        other = self.root.parent / 'other'
        other.write_bytes(self.raw)
        self.media.symlink_to(other)
        self.manifest.write_text(json.dumps({'date': 100, 'caption': ''}))
        with self.assertRaises(ValueError):
            importer.ingest(self.root, self.manifest)
        self.assertEqual(other.read_bytes(), self.raw)
        self.assertFalse(list(self.files.iterdir()))


if __name__ == '__main__':
    unittest.main()

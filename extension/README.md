# Second Media Brain for Chrome and Helium

Save images, GIFs and videos to the library open in Second Media Brain.

## Install

1. Get the extension folder:
   - **From a release:** download `Second-Media-Brain-extension.zip` from the same [release](https://github.com/martinopiaggi/second-media-brain/releases) as your desktop app. Extract it to a folder you will keep: Chrome loads the extension from there each time it starts.
   - **From source:** use the `extension/` folder of the checkout.
2. Open `chrome://extensions`, enable **Developer mode**, click **Load unpacked** and select the folder that contains `manifest.json`. Chrome can’t load the ZIP itself.

To update, replace the contents of that folder with the new version and click the reload button on the extension’s card in `chrome://extensions`. Your options are kept.

## Connect

1. Open a library in Second Media Brain. Choose **Second Media Brain → Browser extension** and copy the token.
2. Paste the token into the extension options, which open on install, and click **Save and test**. Optionally set a folder such as `Design / Lighting` and comma-separated tags.

Keep the desktop app open while saving. The extension connects to `http://127.0.0.1:8095`. If you set `SECOND_MEDIA_BRAIN_PORT`, copy the server URL shown in the app into the options.

## Save media

- Right-click an image or video and choose **Save to Second Media Brain**. The extension tries the full-size file first.
- Right-click a media link or an X post to save its attachments. Right-click a single photo to save just that photo. On X, hold **Shift** while right-clicking to use the site’s own menu.
- Click the toolbar button to pick several items. **Ctrl+A** (**Command+A** on macOS) selects visible items. **Esc** clears all selections. Only visible selections are saved.

Keep the picker tab open until it finishes: closing it drops the items still waiting, so Chrome asks first. Items that fail stay selected, and **Retry** saves just those. Hover over one to see why it failed.

When only part of an X post could be saved, the extension says so. Save the post again to retry the rest: media already in the library is skipped.

If the app rejects the token, copy it from the desktop app and save it again. **New token** revokes the previous one.

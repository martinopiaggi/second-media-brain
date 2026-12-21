# Second Media Brain for Chrome and Helium

Save images, GIFs and videos to the library open in Second Media Brain.

## Connect

1. Open a library in Second Media Brain. Choose **Second Media Brain → Browser extension** and copy the token.
2. Open `chrome://extensions`, enable **Developer mode**, click **Load unpacked** and select the `extension/` folder.
3. Paste the token into the extension options and click **Save and test**. Optionally set a folder such as `Design / Lighting` and comma-separated tags.

Keep the desktop app open while saving. The extension connects to `http://127.0.0.1:8095`. If you set `SECOND_MEDIA_BRAIN_PORT`, copy the server URL shown in the app into the options.

## Save media

- Right-click an image or video and choose **Save to Second Media Brain**. The extension tries the full-size file first.
- Right-click a media link or an X post to save its attachments. Right-click a single photo to save just that photo. On X, hold **Shift** while right-clicking to use the site’s own menu.
- Click the toolbar button to pick several items. **Ctrl+A** (**Command+A** on macOS) selects visible items. **Esc** clears all selections. Only visible selections are saved.

If the app rejects the token, copy it from the desktop app and save it again. **New token** revokes the previous one.

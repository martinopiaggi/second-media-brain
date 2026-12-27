# Browser extension

Save images, GIFs and videos from Chrome or Helium to the library open in Second Media Brain.

## Install

1. Download `Second-Media-Brain-extension.zip` from [Releases](https://github.com/martinopiaggi/second-media-brain/releases/latest). Extract it to a folder you'll keep. From source, use `extension/`.
2. Open `chrome://extensions` and turn on **Developer mode**.
3. Click **Load unpacked** and select the folder that contains `manifest.json`, not the ZIP.

To update, replace the files in that folder and click **Reload** on the extension card. Your settings stay in place.

## Connect

1. Open a library in the desktop app. Choose **Second Media Brain → Browser extension** and copy the token.
2. Paste it into the extension options and click **Save and test**. You can set a default folder and comma-separated tags.

Keep the desktop app open. The default address is `http://127.0.0.1:8095`. If you changed `SECOND_MEDIA_BRAIN_PORT`, use the address shown in the app.

## Save media

- **One item:** Right-click an image, video or media link and choose **Save to Second Media Brain**.
- **X posts:** Right-click a post for all attachments or a photo for just that photo. **Shift+right-click** opens the site's menu.
- **Several items:** Click the toolbar button. **Ctrl+A** (**Command+A** on Mac) selects visible items. **Esc** clears the selection. Only visible selections are saved.

## Troubleshooting

- **Failed items:** Keep the picker open until it finishes. Hover over a failed item for details. **Retry** saves only failed items.
- **Partial X post:** Save the post again. The app skips media it already has.
- **Rejected token:** Copy it from the desktop app again. **New token** revokes the existing token.

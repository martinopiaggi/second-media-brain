# Second Media Brain for Chrome

Saves pictures, GIFs and videos into the library open in Second Media Brain. Nothing else: no pages, links, notes or screenshots.

## Install

1. Open `chrome://extensions`, turn on **Developer mode**, click **Load unpacked** and pick this folder.
2. In the options that open, paste the token from **Second Media Brain → Browser extension…** and click **Save and test**.

Second Media Brain must be open: it answers on `http://127.0.0.1:8095`, on this computer only.

## Use

- **Right-click a picture or a video**, *Save to Second Media Brain*: it goes to the default folder, with the default tags. The badge
  shows ✓ when it is saved; a notification says why when it isn't.
- **On X and Twitter**, right-click a photo to get Chrome's menu instead of *Copy photo link*. Hold **Shift** while
  right-clicking to let the site handle it as usual. On other sites that block the menu, try opening the toolbar picker
  once, then return to the page and right-click again. This lasts until the page reloads.
- **Right-click a link** to a picture, a video or an X post, *Save the linked picture or video*. An X post link brings
  all its photos, GIFs and videos; clicking a photo itself targets just that photo.
- **The toolbar button** (or right-click the page, *Save to Second Media Brain…*) opens the picker with nothing selected.
  Click individual tiles or **Select all** (**Ctrl+A** / **⌘A**) for all visible items. Only visible selections are saved.
  **Clear all** (**Esc**) also clears hidden selections. The shortcuts leave text fields alone.

After an update, reload Second Media Brain on `chrome://extensions` and refresh any open X tabs. Allow site access on X and Twitter
for the right-click helper; it runs automatically only on those sites.

The full-size file behind a thumbnail is tried first (srcset, `data-*` attributes, links to the file, and the size
parameters of X, Pinterest, Wikimedia, Unsplash, Google, Shopify, Cloudinary, Imgur and WordPress), the one shown next.
The page goes along as the Referer, so pictures that refuse hotlinking still download. Videos a site streams in pieces
(`blob:`) have no file to save, except on X, where the post's video is downloaded instead.

## Files

| File            | What it does                                        |
| --------------- | --------------------------------------------------- |
| `background.js` | Right-click entries, the toolbar button, the badge. |
| `context.js`    | Keeps Chrome's right-click menu available on media. |
| `media.js`      | Finds the media on a page and their full size.      |
| `pick.*`        | The list of a page's pictures and videos.           |
| `options.*`     | Token, default folder and tags.                     |
| `lib.js`        | Settings and the calls to Second Media Brain.       |

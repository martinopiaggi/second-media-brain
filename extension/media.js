// Finds the pictures, GIFs and videos on a page, and the full-size address behind each thumbnail. Injected into the
// page on demand (a classic script: it publishes globalThis.__secondMediaBrainMedia). Addresses come best first; Second Media Brain tries
// them in turn, so a wrong full-size guess costs one failed download, never the picture.
(() => {
  if (globalThis.__secondMediaBrainMedia) return;

  const IMAGE_EXT = /\.(?:jpe?g|png|gif|webp|avif|bmp|tiff?|heic)$/i;
  // Attributes lazy-loaders and zoom plugins keep the full-size file in, best first.
  const FULL_ATTRS = [
    'data-orig-file', 'data-full-url', 'data-full-src', 'data-full', 'data-original', 'data-original-src',
    'data-zoom-src', 'data-zoom-image', 'data-hi-res-src', 'data-hires', 'data-large-file', 'data-large',
  ];
  // Attributes that hold the shown file of a lazy-loaded <img>.
  const LAZY_ATTRS = ['data-src', 'data-lazy-src', 'data-lazy'];

  const isHttp = (url) => /^https?:\/\//i.test(url || '');
  const unique = (list) => [...new Set(list.filter(isHttp))];
  const absolute = (value, base) => {
    try {
      return value ? new URL(String(value).trim(), base).href : '';
    } catch {
      return '';
    }
  };
  const pathOf = (url) => {
    try {
      return new URL(url).pathname;
    } catch {
      return '';
    }
  };

  /** The widest entry of a srcset (URLs may hold commas; descriptors are w or x). */
  function largest(srcset, base) {
    let best = null;
    for (const part of String(srcset || '').split(/,\s+(?=\S)/)) {
      const [url, descriptor = ''] = part.trim().split(/\s+/);
      const size = parseFloat(descriptor) || 1;
      if (url && (!best || size > best.size)) best = { url: absolute(url.replace(/,+$/, ''), base), size };
    }
    return best?.url || '';
  }

  const withParams = (url, edit) => {
    try {
      const next = new URL(url);
      edit(next.searchParams);
      return next.href;
    } catch {
      return url;
    }
  };

  // Thumbnail address -> the full-size one, for CDNs that write the size into the address.
  const RULES = [
    // X: ?name=small -> name=orig, and the old ".jpg:small"
    (url) => /^https?:\/\/pbs\.twimg\.com\/media\//i.test(url)
      && (/:\w+$/.test(url) ? url.replace(/:\w+$/, ':orig') : withParams(url, (params) => params.set('name', 'orig'))),
    // Pinterest: /236x/ -> /originals/
    (url) => /^https?:\/\/i\.pinimg\.com\//i.test(url) && url.replace(/\/\d+x\d*(?:_RS)?\//, '/originals/'),
    // Wikimedia: /thumb/a/ab/File.jpg/300px-File.jpg -> /a/ab/File.jpg
    (url) => {
      const match = /^https?:\/\/(?:upload|thumb)\.wikimedia\.org(\/wikipedia\/[^/]+)\/thumb\/(.+?)\/[^/?]+(?:\?.*)?$/i.exec(url);
      return match && `https://upload.wikimedia.org${match[1]}/${match[2]}`;
    },
    // Unsplash: drop the sizing parameters
    (url) => /^https?:\/\/(?:images|plus)\.unsplash\.com\//i.test(url)
      && withParams(url, (params) => ['w', 'h', 'q', 'fit', 'crop', 'dpr', 'fm', 'auto', 'cs'].forEach((key) => params.delete(key))),
    // Google: =s220, =w800-h600 -> =s0
    (url) => /^https?:\/\/[^/]*\.googleusercontent\.com\//i.test(url) && url.replace(/=[swh]\d+(?:-[a-z0-9]+)*$/i, '=s0'),
    // Shopify: photo_300x300.jpg -> photo.jpg
    (url) => /cdn\.shopify\.com|\/cdn\/shop\//i.test(url)
      && url.replace(/_(?:pico|icon|thumb|small|compact|medium|large|grande|\d+x\d*|x\d+)(?=\.[a-z]+(?:\?|$))/i, ''),
    // Cloudinary: /upload/w_300,c_fill/v123/ -> /upload/v123/
    (url) => /^https?:\/\/res\.cloudinary\.com\/[^/]+\/image\/upload\//i.test(url)
      && url.replace(/(\/image\/upload\/)(?:[a-z]{1,3}_[^/]+\/)+/i, '$1'),
    // Imgur: ABCDEFGm.jpg -> ABCDEFG.jpg
    (url) => url.replace(/^(https?:\/\/i\.imgur\.com\/[A-Za-z0-9]{7})[sbtmlh](\.)/i, '$1$2'),
    // WordPress and many others: photo-300x200.jpg -> photo.jpg
    (url) => url.replace(/-\d{2,4}x\d{2,4}(?=\.(?:jpe?g|png|webp|gif|avif)(?:\?|$))/i, ''),
  ];
  const fullSize = (url) => unique(RULES.map((rule) => rule(url) || '')).filter((next) => next !== url);

  /** The addresses of an <img>, best first. */
  function imageCandidates(img, hd) {
    const base = img.ownerDocument.baseURI;
    const shown = unique([absolute(img.currentSrc || img.getAttribute('src'), base)]);
    if (!hd) return shown;
    const attr = (names) => names.map((name) => absolute(img.getAttribute(name), base));
    const full = unique(attr(FULL_ATTRS));
    const link = absolute(img.closest('a')?.getAttribute('href'), base);
    const linked = IMAGE_EXT.test(pathOf(link)) && !/\/wiki\/|[?&]title=/i.test(link) ? [link] : [];
    const sources = [img, ...(img.closest('picture')?.querySelectorAll('source') || [])];
    const widest = unique(sources.map((source) => largest(source.getAttribute('srcset'), base)));
    const lazy = unique(attr(LAZY_ATTRS));
    const guessed = [...widest, ...lazy, ...shown, ...full].flatMap(fullSize);
    return unique([...full, ...guessed.slice(0, 1), ...linked, ...widest, ...guessed.slice(1), ...lazy, ...shown]);
  }

  /** An X post's address, for a video X streams in pieces: Second Media Brain downloads the post's videos itself. */
  function postOf(element) {
    const article = element.closest('article');
    const link = article?.querySelector('a[href*="/status/"]:has(time)') || article?.querySelector('a[href*="/status/"]');
    if (link) return link.href;
    return /\/status\/\d+/.test(location.pathname) ? location.href.split('?')[0] : '';
  }

  const kindOf = (url, video) => (video ? 'video' : /\.gif$/i.test(pathOf(url)) ? 'gif' : 'image');

  /**
   * What an element shows: { kind, candidates, inline, poster, title }, or null. `inline` is a blob: or data:
   * address only the page can read, for an image with no other.
   */
  function describe(element, { hd = true } = {}) {
    const title = element.getAttribute('alt') || element.getAttribute('title') || '';
    if (element.tagName === 'IMG') {
      const shown = element.currentSrc || element.getAttribute('src') || '';
      if (/\.svg(?:$|\?)/i.test(shown)) return null;
      const candidates = imageCandidates(element, hd);
      const inline = /^(?:blob:|data:image\/)/i.test(shown) ? shown : '';
      return { kind: kindOf(candidates[0] || shown, false), candidates, inline, poster: '', title };
    }
    if (element.tagName === 'VIDEO') {
      const base = element.ownerDocument.baseURI;
      const src = absolute(element.currentSrc || element.getAttribute('src') || element.querySelector('source')?.getAttribute('src'), base);
      const direct = isHttp(src) && !/\.(?:m3u8|mpd)(?:$|\?)/i.test(src) ? [src] : [];
      const post = direct.length ? '' : postOf(element);
      // A looping, muted, silent clip is how sites show GIFs.
      const gif = element.loop && element.muted && !element.controls;
      return {
        kind: gif && !post ? 'gif' : 'video',
        candidates: direct.length ? direct : post ? [post] : [],
        inline: '',
        poster: absolute(element.getAttribute('poster'), base),
        title,
      };
    }
    return null;
  }

  /** Every picture and video on the page: [{ kind, candidates, preview, width, height, title }]. */
  function scan({ hd = true } = {}) {
    const found = new Map();
    for (const element of document.querySelectorAll('img, video')) {
      const media = describe(element, { hd });
      const key = media?.candidates[0];
      if (!key || found.has(key)) continue;
      const video = element.tagName === 'VIDEO';
      const shown = video ? media.poster : element.currentSrc || element.src;
      // Sizes are the file's when the browser knows them, unless a bigger original was found.
      const exact = !video && key === shown;
      found.set(key, {
        ...media,
        preview: isHttp(shown) ? shown : video ? '' : key,
        width: exact ? element.naturalWidth : video ? element.videoWidth : 0,
        height: exact ? element.naturalHeight : video ? element.videoHeight : 0,
      });
    }
    return [...found.values()];
  }

  /** A blob: or data: address the page made, as a data: URL that can be sent to the extension. */
  async function inline(url, maxBytes = 50 * 1024 * 1024) {
    const blob = await (await fetch(url)).blob();
    if (blob.size > maxBytes) throw new Error('That picture is too large to save from the page.');
    return new Promise((resolve, reject) => {
      const reader = new FileReader();
      reader.onload = () => resolve(reader.result);
      reader.onerror = () => reject(reader.error);
      reader.readAsDataURL(blob);
    });
  }

  globalThis.__secondMediaBrainMedia = { describe, scan, inline };
})();

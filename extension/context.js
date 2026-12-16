// X replaces Chrome's menu with “Copy photo link”. Keep the browser's default action for media only.
// This also runs on demand on other sites when the user opens the picker.
(() => {
  if (globalThis.__secondMediaBrainContext) return;
  const onX = /(^|\.)(x|twitter)\.com$/i.test(location.hostname);
  const context = globalThis.__secondMediaBrainContext = { coveredSrc: '' };

  window.addEventListener('contextmenu', (event) => {
    if (!event.isTrusted) return;
    context.coveredSrc = '';
    if (event.shiftKey || !chrome.runtime?.id) return;
    const target = event.composedPath()[0];
    if (!(target instanceof Element) || target.isContentEditable) return;
    if (!target.matches('img, video')) {
      if (!onX) return;
      // A transparent layer can receive the click instead of the photo. Chrome then supplies only a link or page.
      const container = target.closest('[data-testid="tweetPhoto"], a[href*="/photo/"], [role="img"]');
      if (!container) return;
      const { clientX: x, clientY: y } = event;
      const covered = [...container.querySelectorAll('img')].find((img) => {
        const rect = img.getBoundingClientRect();
        return x >= rect.left && x < rect.right && y >= rect.top && y < rect.bottom;
      });
      if (!covered) return;
      context.coveredSrc = covered.currentSrc || covered.src;
    }
    event.stopImmediatePropagation(); // No preventDefault: Chrome still opens its native menu.
  }, true);
})();

// Resolves once the page stands still: fonts are loaded and nothing has changed for `quiet` ms.
// Gives up after `cap` ms.
(quiet, cap) =>
  new Promise((resolve) => {
    let changed = performance.now();
    const observer = new MutationObserver(() => (changed = performance.now()));
    observer.observe(document, { subtree: true, childList: true, attributes: true, characterData: true });
    const done = () => {
      observer.disconnect();
      clearTimeout(timer);
      resolve(true);
    };
    const timer = setTimeout(done, cap);
    const look = () => {
      if (performance.now() - changed >= quiet && document.fonts.status === 'loaded') done();
      else requestAnimationFrame(look);
    };
    requestAnimationFrame(look);
  })

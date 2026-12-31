// Measures a page and changes nothing. Returns { findings: [{ check, where, detail }], counts }.
(() => {
  const LIMIT = 25; // Findings per check, so that one bad pattern does not drown the rest.
  const IMAGE_LIMIT = 1000; // `audit.rs` drops those that were refused, and then keeps 25.
  const MIN_TARGET = 44;
  const CONTROLS =
    'button, input:not([type=hidden]), select, textarea, summary, a[href], [role=button], [role=link], [role=tab], [role=checkbox], [role=radio], [role=switch], [role=menuitem]';
  const MEDIA = 'img, video, canvas, svg, picture, iframe';
  const findings = [];
  const counts = {};
  const root = document.documentElement;

  const textOf = (el) => (el.textContent || '').trim().replace(/\s+/g, ' ');
  const describe = (el) => {
    if (el === root) return el.localName;
    const id = el.id ? `#${el.id}` : '';
    const names = [...el.classList].slice(0, 2).map((name) => `.${name}`).join('');
    const text = (el.getAttribute('aria-label') || textOf(el) || el.getAttribute('src') || '').slice(0, 40);
    return `${el.localName}${id}${names}${text ? ` "${text}"` : ''}`;
  };
  const add = (check, el, detail) => {
    counts[check] = (counts[check] || 0) + 1;
    const limit = check === 'broken_image' ? IMAGE_LIMIT : LIMIT;
    if (counts[check] <= limit) findings.push({ check, where: describe(el), detail });
  };
  const px = (n) => `${Math.round(n)}px`;

  // Every element, also those in open shadow roots.
  const everything = [];
  const walk = (scope) => {
    for (const el of scope.querySelectorAll('*')) {
      everything.push(el);
      if (el.shadowRoot) walk(el.shadowRoot);
    }
  };
  // An SVG file has no body.
  walk(document.body || root);
  const parentOf = (el) => el.parentElement || el.getRootNode().host || null;

  const styles = new Map();
  const styleOf = (el) => {
    if (!styles.has(el)) styles.set(el, getComputedStyle(el));
    return styles.get(el);
  };
  const isShown = (el) => el.checkVisibility({ opacityProperty: true, visibilityProperty: true });
  const isVisible = (el) => {
    const box = el.getBoundingClientRect();
    return box.width >= 2 && box.height >= 2 && isShown(el);
  };
  const visible = everything.filter((el) => (el.localName === 'svg' || !el.closest('svg')) && isVisible(el));
  const hasOwnText = (el) => [...el.childNodes].some((node) => node.nodeType === 3 && node.data.trim());
  const isHidden = (el) => el.closest('[aria-hidden=true]') !== null;
  const hides = (value) => /hidden|clip/.test(value);

  // 1. The page can be scrolled sideways. Names the elements that stick out.
  const pageWidth = root.clientWidth;
  if (root.scrollWidth > pageWidth + 1) {
    add('page_overflow', root, `${px(root.scrollWidth)} of content in ${px(pageWidth)}`);
    const isContained = (el) => {
      for (let node = parentOf(el); node && node !== document.body && node !== root; node = parentOf(node)) {
        if (styleOf(node).overflowX !== 'visible') return true;
      }
      return false;
    };
    const rightOf = (el) => el.getBoundingClientRect().right + scrollX;
    const wide = visible.filter((el) => rightOf(el) > pageWidth + 1 && !isContained(el));
    const parents = new Set(wide.map(parentOf));
    for (const el of wide.filter((item) => !parents.has(item))) {
      add('overflowing_element', el, `right edge at ${px(rightOf(el))} of ${px(pageWidth)}`);
    }
  }

  // Colors are read back from a canvas, so that oklch(), color-mix() and names become plain RGBA.
  const canvas = document.createElementNS('http://www.w3.org/1999/xhtml', 'canvas');
  canvas.width = canvas.height = 1;
  const pen = canvas.getContext('2d', { willReadFrequently: true });
  const colors = new Map();
  const toRgba = (color) => {
    if (!colors.has(color)) {
      pen.clearRect(0, 0, 1, 1);
      pen.fillStyle = color;
      pen.fillRect(0, 0, 1, 1);
      const [r, g, b, a] = pen.getImageData(0, 0, 1, 1).data;
      colors.set(color, [r, g, b, a / 255]);
    }
    return colors.get(color);
  };
  const blend = (top, under) => [0, 1, 2].map((i) => top[i] * top[3] + under[i] * (1 - top[3])).concat(1);
  const luminance = (rgb) => {
    const [r, g, b] = rgb.map((v) => (v / 255 <= 0.03928 ? v / 255 / 12.92 : ((v / 255 + 0.055) / 1.055) ** 2.4));
    return 0.2126 * r + 0.7152 * g + 0.0722 * b;
  };
  const scheme = styleOf(root).colorScheme;
  const isDark = /dark/.test(scheme) && (!/light/.test(scheme) || matchMedia('(prefers-color-scheme: dark)').matches);
  const pageColor = isDark ? [18, 18, 18, 1] : [255, 255, 255, 1];

  // The color behind an element, and the opacity on the way to it. Null if an image, a gradient or
  // a blur is in between, because then nobody can tell without a picture.
  const backdrop = (el) => {
    const layers = [];
    let opacity = 1;
    for (let node = el; node; node = parentOf(node)) {
      const style = styleOf(node);
      if (style.backgroundImage !== 'none' || (style.backdropFilter || 'none') !== 'none') return null;
      const color = toRgba(style.backgroundColor);
      if (color[3] > 0) layers.push(color);
      opacity *= Number(style.opacity);
      if (color[3] === 1) break;
    }
    return { opacity, color: layers.reverse().reduce((under, top) => blend(top, under), pageColor) };
  };

  // Things that can be behind a text without being around it, such as a large photo.
  const isLayer = (el) => {
    if (el.matches(MEDIA)) return true;
    const style = styleOf(el);
    const isPainted = style.backgroundImage !== 'none' || toRgba(style.backgroundColor)[3] > 0;
    return /absolute|fixed/.test(style.position) && isPainted;
  };
  let layers = null;
  const isOverLayer = (el) => {
    layers ||= visible.filter(isLayer);
    const range = document.createRange();
    range.selectNodeContents(el);
    const glyphs = [...range.getClientRects()];
    return layers.some((layer) => {
      if (layer.contains(el) || el.contains(layer)) return false;
      const box = layer.getBoundingClientRect();
      return glyphs.some((g) => g.left < box.right && g.right > box.left && g.top < box.bottom && g.bottom > box.top);
    });
  };

  // What a finger can hit. The label belongs to its checkbox.
  const targetSize = (el) => {
    const labels = /^(checkbox|radio)$/.test(el.type) ? [...(el.labels || [])] : [];
    const boxes = [el, ...labels].map((item) => item.getBoundingClientRect());
    const span = (from, to) => Math.max(...boxes.map((b) => b[to])) - Math.min(...boxes.map((b) => b[from]));
    return [span('left', 'right'), span('top', 'bottom')];
  };

  // What a screen reader could say. An approximation of the ARIA rules that errs towards a name.
  const hasName = (el) => {
    const labelled = (el.getAttribute('aria-labelledby') || '').split(/\s+/).filter(Boolean);
    return (
      [el.getAttribute('aria-label'), el.title, el.placeholder, el.alt].some((name) => name && name.trim()) ||
      labelled.some((id) => el.getRootNode().getElementById(id)) ||
      [...(el.labels || [])].some(textOf) ||
      (el.localName !== 'select' && textOf(el) !== '') ||
      (/^(submit|reset|button)$/.test(el.type) && el.localName === 'input' && el.getAttribute('value') !== '') ||
      [...el.querySelectorAll('[aria-label], [title], img[alt]')].some((part) => part.ariaLabel || part.title || part.alt) ||
      el.querySelector('svg title') !== null
    );
  };

  // How much of a box an ancestor cuts off. Nothing if the ancestor can be scrolled, or if the
  // whole box is out of sight, as in a closed menu or a slide show.
  const cutBy = (el) => {
    const box = el.getBoundingClientRect();
    for (let node = parentOf(el); node && node !== document.body && node !== root; node = parentOf(node)) {
      const style = styleOf(node);
      if (style.overflowX === 'visible' && style.overflowY === 'visible') continue;
      const frame = node.getBoundingClientRect();
      const x = hides(style.overflowX) ? Math.max(frame.left - box.left, box.right - frame.right) : 0;
      const y = hides(style.overflowY) ? Math.max(frame.top - box.top, box.bottom - frame.bottom) : 0;
      const isOut = x >= box.width || y >= box.height;
      return isOut || Math.max(x, y) <= 2 ? null : { node, lost: Math.max(x, y) };
    }
    return null;
  };

  for (const el of visible) {
    const style = styleOf(el);
    const hasText = hasOwnText(el);
    const size = parseFloat(style.fontSize);
    const isControl = el.matches(CONTROLS);

    // 2. A text that does not fit into its own box.
    if (hasText && el.clientWidth) {
      const ellipsis = style.textOverflow === 'ellipsis' ? ', ends in an ellipsis' : '';
      if (hides(style.overflowX) && el.scrollWidth > el.clientWidth + 1) {
        add('clipped_text', el, `${px(el.scrollWidth)} of text in ${px(el.clientWidth)} width${ellipsis}`);
      } else if (hides(style.overflowY) && el.scrollHeight > el.clientHeight + Math.max(2, size * 0.3)) {
        add('clipped_text', el, `${px(el.scrollHeight)} of text in ${px(el.clientHeight)} height`);
      }
    }

    if (isControl) {
      // 3. A control that is partly out of sight.
      const cut = cutBy(el);
      if (cut) add('clipped_element', el, `${describe(cut.node)} cuts off ${px(cut.lost)}`);

      // 4. A control that is too small for a finger. Links in a text are fine, as in WCAG 2.5.8.
      if (!(el.localName === 'a' && style.display === 'inline')) {
        const [width, height] = targetSize(el);
        if (Math.min(width, height) < MIN_TARGET - 0.5) {
          add('small_target', el, `${Math.round(width)} x ${Math.round(height)}, needs ${MIN_TARGET} x ${MIN_TARGET}`);
        }
      }

      // 5. A control that a screen reader cannot name.
      if (!isHidden(el) && !hasName(el)) add('unnamed_control', el, 'no text, label or title');
    }

    // 6. A text that is hard to read. WCAG AA: 4.5, or 3 for large text.
    if (hasText && !isHidden(el) && !el.closest('[disabled], [aria-disabled=true]')) {
      const behind = backdrop(el);
      const ink = toRgba(style.color);
      if (behind && ink[3] > 0) {
        const front = blend([ink[0], ink[1], ink[2], ink[3] * behind.opacity], behind.color);
        const [light, dark] = [luminance(front), luminance(behind.color)].sort((a, b) => b - a);
        const ratio = (light + 0.05) / (dark + 0.05);
        const needed = size >= 24 || (size >= 18.66 && style.fontWeight >= 700) ? 3 : 4.5;
        if (ratio < needed && !isOverLayer(el)) add('low_contrast', el, `${ratio.toFixed(2)}, needs ${needed}`);
      }
    }
  }

  // 7. Images without a picture, and images that a screen reader cannot describe.
  for (const img of everything) {
    if (img.localName !== 'img') continue;
    if (img.hasAttribute('src') && img.complete && img.naturalWidth === 0) {
      // 200 is also `IMAGE_URL` in `page/events.rs`.
      add('broken_image', img, (img.currentSrc || img.getAttribute('src') || 'empty src').slice(0, 200));
    }
    const isSilent = isHidden(img) || /^(none|presentation)$/.test(img.getAttribute('role') || '');
    const isNamed = img.hasAttribute('alt') || img.ariaLabel || img.hasAttribute('aria-labelledby') || img.title;
    if (!isSilent && !isNamed && isShown(img)) add('missing_alt', img, 'no alt attribute');
  }

  // 8. Neighbors that cover the text or the controls of each other. Compares what is painted, not
  // the padding around it, and leaves out what was put on top on purpose.
  const isInFlow = (el) => /static|relative/.test(styleOf(el).position);
  const isComparable = (el) => {
    const style = styleOf(el);
    return (
      (style.position === 'static' || style.zIndex === 'auto') &&
      !/fixed|sticky/.test(style.position) &&
      !/^(inline|contents)$/.test(style.display) &&
      style.float === 'none' &&
      style.pointerEvents !== 'none' &&
      el.getAttribute('aria-hidden') !== 'true'
    );
  };
  const contents = [new Map(), new Map()];
  const contentOf = (el, withMedia) => {
    const cache = contents[withMedia ? 1 : 0];
    if (cache.has(el)) return cache.get(el);
    const boxes = [];
    const wanted = withMedia ? `${CONTROLS}, ${MEDIA}` : CONTROLS;
    for (const item of [el, ...el.querySelectorAll(wanted)]) {
      if (boxes.length < 200 && item.matches(wanted) && isVisible(item)) boxes.push(item.getBoundingClientRect());
    }
    const texts = document.createTreeWalker(el, NodeFilter.SHOW_TEXT);
    const range = document.createRange();
    while (boxes.length < 400 && texts.nextNode()) {
      const node = texts.currentNode;
      if (!node.data.trim() || !isShown(node.parentElement)) continue;
      range.selectNodeContents(node);
      boxes.push(...range.getClientRects());
    }
    cache.set(el, boxes);
    return boxes;
  };
  const shared = (a, b) => [
    Math.min(a.right, b.right) - Math.max(a.left, b.left),
    Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top),
  ];
  // With a small line height, the boxes of neighboring lines touch. Hence the 30%.
  const collide = (a, b) => {
    const [x, y] = shared(a, b);
    return x > 2 && y > 2 && y > Math.min(a.height, b.height) * 0.3;
  };
  const families = new Map();
  for (const el of visible) {
    if (el === document.body || (el.localName === 'svg' && !isInFlow(el))) continue;
    const parent = parentOf(el);
    if (!families.has(parent)) families.set(parent, []);
    families.get(parent).push(el);
  }
  for (const family of families.values()) {
    const items = family.length > 1 ? family.slice(0, 150).filter(isComparable) : [];
    const boxes = items.map((el) => el.getBoundingClientRect());
    for (let i = 0; i < items.length; i++) {
      for (let j = i + 1; j < items.length; j++) {
        const [x, y] = shared(boxes[i], boxes[j]);
        if (x <= 2 || y <= 2) continue;
        const withMedia = isInFlow(items[i]) && isInFlow(items[j]);
        const others = contentOf(items[j], withMedia);
        const isHit = contentOf(items[i], withMedia).some((a) => others.some((b) => collide(a, b)));
        if (isHit) add('overlap', items[j], `shares ${px(x)} x ${px(y)} with ${describe(items[i])}`);
      }
    }
  }

  return { findings, counts };
})()

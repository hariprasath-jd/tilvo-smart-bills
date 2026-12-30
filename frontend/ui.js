/**
 * Tilvo Smart Bills UI behaviour: sliding tab highlight, select lists, tooltips and
 * the exit animations CSS cannot do alone. It never changes what gets billed: every
 * animation runs after the real state has already changed.
 * ES2019 compatible for Windows 7 SP1 WebView2 109 / Chrome 109 / Firefox 115 ESR.
 */
(function () {
  'use strict';

  var motionQuery = window.matchMedia('(prefers-reduced-motion: reduce)');

  // ---- Appearance ---------------------------------------------------------------
  // Theme, colour and layout choices: attributes on <html>, styled in styles.css.
  // Kept per user on this PC; the last used look also dresses the login screen.

  var LOOK_KEY = 'tilvosmartbills_look';
  // The first value of each is the default
  var LOOKS = {
    theme: ['light', 'dark', 'auto'],
    accent: ['green', 'blue', 'violet', 'pink', 'graphite'],
    sidebar: ['color', 'plain'],
    cart: ['right', 'left'],
    rows: ['normal', 'compact'],
    motion: ['on', 'off']
  };
  var darkQuery = window.matchMedia('(prefers-color-scheme: dark)');
  var look = {};

  function lookKey(username) { return username ? LOOK_KEY + '_' + String(username).toLowerCase() : LOOK_KEY; }

  function applyLook(next) {
    var root = document.documentElement;
    Object.keys(LOOKS).forEach(function (k) {
      look[k] = LOOKS[k].indexOf(next[k]) === -1 ? LOOKS[k][0] : next[k];
      root.setAttribute('data-' + k, look[k]);
    });
    if (look.theme === 'auto') root.setAttribute('data-theme', darkQuery.matches ? 'dark' : 'light');
    return look;
  }

  function loadLook(username) {
    var saved = null;
    try { saved = JSON.parse(localStorage.getItem(lookKey(username))); } catch (_) {}
    applyLook(saved || {});
    if (username) storeLook('');
    return look;
  }

  function storeLook(username) {
    try { localStorage.setItem(lookKey(username), JSON.stringify(look)); } catch (_) {}
  }

  function saveLook(username, changes) {
    applyLook(Object.assign({}, look, changes));
    storeLook(username);
    storeLook('');
    return look;
  }

  darkQuery.addEventListener('change', function () { applyLook(look); });
  loadLook('');

  function reduced() { return motionQuery.matches || look.motion === 'off'; }

  if ((navigator.hardwareConcurrency || 1) > 4) document.documentElement.classList.add('fx');

  // Restart a one-shot CSS animation class.
  function replay(el, cls) {
    if (!el || reduced()) return;
    el.classList.remove(cls);
    void el.offsetWidth;
    el.classList.add(cls);
    el.addEventListener('animationend', function done(e) {
      if (e.target !== el) return;
      el.removeEventListener('animationend', done);
      el.classList.remove(cls);
    });
  }

  // Change a figure and nudge it if it differs. The new value shows at once: a total
  // must never read as an amount that is not on the bill.
  function setText(el, text) {
    if (el.textContent === text) return;
    el.textContent = text;
    replay(el, 'tick');
  }

  function removeToast(el) {
    if (!el.parentNode || el.classList.contains('leaving')) return;
    if (reduced()) { el.parentNode.removeChild(el); return; }
    el.classList.add('leaving');
    setTimeout(function () { if (el.parentNode) el.parentNode.removeChild(el); }, 160);
  }

  // Closed windows leave the page immediately; an inert copy without ids or data
  // attributes plays the exit, so nothing can find or press it.
  function ghost(backdrop) {
    if (reduced() || !backdrop || !backdrop.firstElementChild) return;
    var copy = backdrop.cloneNode(true);
    var from = backdrop.querySelectorAll('input, select, textarea');
    copy.querySelectorAll('input, select, textarea').forEach(function (el, i) {
      if (el.type === 'password' || el.type === 'file') el.value = '';
      else el.value = from[i].value;
    });
    [copy].concat(Array.prototype.slice.call(copy.querySelectorAll('*'))).forEach(function (el) {
      Array.prototype.slice.call(el.attributes).forEach(function (a) {
        if (a.name === 'id' || a.name === 'role' || a.name.indexOf('data-') === 0) el.removeAttribute(a.name);
      });
    });
    copy.classList.add('modal-ghost');
    copy.setAttribute('aria-hidden', 'true');
    copy.inert = true;
    document.body.appendChild(copy);
    var body = backdrop.querySelector('.modal-body');
    if (body) copy.querySelector('.modal-body').scrollTop = body.scrollTop;
    setTimeout(function () { if (copy.parentNode) copy.parentNode.removeChild(copy); }, 170);
  }

  // Cart lines are redrawn as a whole. Slide the ones that moved and bring new ones in.
  function animateList(box, selector, redraw) {
    if (reduced() || !box.animate) return redraw();
    var before = {};
    var count = 0;
    box.querySelectorAll(selector).forEach(function (el) {
      before[el.getAttribute('data-key')] = el.offsetTop;
      count += 1;
    });
    redraw();
    var ease = 'cubic-bezier(0.22, 1, 0.36, 1)';
    var rows = box.querySelectorAll(selector);
    // A whole bill loaded at once (reload, held bill) fades in together.
    var loaded = !count && rows.length > 1;
    rows.forEach(function (el) {
      var old = before[el.getAttribute('data-key')];
      if (old === undefined) {
        el.animate(
          loaded ? [{ opacity: 0 }, { opacity: 1 }]
            : [{ opacity: 0, transform: 'translateX(22px)' }, { opacity: 1, transform: 'none' }],
          { duration: 300, easing: ease }
        );
      } else if (Math.abs(old - el.offsetTop) > 1) {
        el.animate([{ transform: 'translateY(' + (old - el.offsetTop) + 'px)' }, { transform: 'none' }], { duration: 280, easing: ease });
      }
    });
  }

  // ---- Sliding highlight behind the selected tab --------------------------------

  var GROUPS = '.nav-list, .sub-tabs, .cat-chips, .pay-method-tabs, .tt-nums, .gst-type';

  function placeCursor(group, slide) {
    var active = group.querySelector(':scope > .active:not(.hidden)');
    var cursor = group.querySelector(':scope > .seg-cursor');
    if (!active || !active.offsetWidth) {
      if (cursor) cursor.style.display = 'none';
      // Even a no-op remove() counts as a class change and would call this again
      if (group.classList.contains('has-cursor')) group.classList.remove('has-cursor');
      group.cursorAt = null;
      return;
    }
    var at = [active.offsetLeft, active.offsetTop, active.offsetWidth, active.offsetHeight].join();
    if (cursor && group.cursorAt === at) return;
    var from = group.cursorAt;
    if (!cursor) {
      cursor = document.createElement('span');
      cursor.className = 'seg-cursor';
      cursor.setAttribute('aria-hidden', 'true');
      group.appendChild(cursor);
      if (from) setCursor(cursor, from); // the group was redrawn: continue from where it was
    }
    cursor.style.display = '';
    void cursor.offsetWidth;
    cursor.classList.toggle('moving', Boolean(from && slide));
    setCursor(cursor, at);
    group.cursorAt = at;
    group.classList.add('has-cursor');
    if (from && slide && group.scrollWidth > group.clientWidth) {
      active.scrollIntoView({ block: 'nearest', inline: 'nearest', behavior: 'smooth' });
    }
  }

  function setCursor(cursor, at) {
    var r = at.split(',');
    cursor.style.transform = 'translate(' + r[0] + 'px,' + r[1] + 'px)';
    cursor.style.width = r[2] + 'px';
    cursor.style.height = r[3] + 'px';
  }

  var groupClasses = new MutationObserver(function (muts) {
    var seen = [];
    muts.forEach(function (m) {
      var g = m.target.closest(GROUPS);
      if (g && seen.indexOf(g) === -1) seen.push(g);
    });
    seen.forEach(function (g) { placeCursor(g, true); updateStrip(g); });
  });
  // Shown again, text size changed, sidebar resized: move without sliding.
  var groupSizes = new ResizeObserver(function (entries) {
    entries.forEach(function (e) { placeCursor(e.target, false); updateStrip(e.target); });
  });

  function watchGroups(root) {
    root.querySelectorAll(GROUPS).forEach(function (g) {
      if (g.cursorWatched) return;
      g.cursorWatched = true;
      groupClasses.observe(g, { childList: true, subtree: true, attributes: true, attributeFilter: ['class'] });
      groupSizes.observe(g);
      placeCursor(g, false);
      if (g.matches('.cat-chips, .sub-tabs')) addStrip(g);
    });
  }

  // ---- Scroll buttons for a tab row that does not fit ---------------------------

  function addStrip(g) {
    var strip = document.createElement('div');
    strip.className = 'strip';
    g.parentNode.insertBefore(strip, g);
    strip.appendChild(g);
    g.strip = strip;
    [-1, 1].forEach(function (dir) {
      var b = document.createElement('button');
      b.type = 'button';
      b.className = 'strip-btn ' + (dir < 0 ? 'prev' : 'next');
      b.tabIndex = -1; // the tabs themselves take the keyboard and scroll into view
      b.setAttribute('aria-label', dir < 0 ? 'Scroll left' : 'Scroll right');
      b.innerHTML = '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="' +
        (dir < 0 ? 'M9.8 4l-4 4 4 4' : 'M6.2 4l4 4-4 4') + '"/></svg>';
      b.addEventListener('click', function () {
        g.scrollBy({ left: dir * g.clientWidth * 0.7, behavior: reduced() ? 'auto' : 'smooth' });
      });
      strip.appendChild(b);
    });
    g.addEventListener('scroll', function () { updateStrip(g); }, { passive: true });
    // The mouse wheel moves the row sideways until it reaches its end
    g.addEventListener('wheel', function (e) {
      if (!e.deltaY || e.ctrlKey || !strip.classList.contains(e.deltaY < 0 ? 'can-prev' : 'can-next')) return;
      e.preventDefault();
      g.scrollLeft += e.deltaY;
    }, { passive: false });
    updateStrip(g);
  }

  function updateStrip(g) {
    if (!g.strip) return;
    g.strip.classList.toggle('can-prev', g.scrollLeft > 2);
    g.strip.classList.toggle('can-next', g.scrollLeft + g.clientWidth < g.scrollWidth - 2);
  }

  // ---- Screen entrances ---------------------------------------------------------

  function enter(el) {
    if (!el || reduced()) return;
    clearTimeout(el.enterTimer);
    el.classList.remove('entering');
    void el.offsetWidth;
    el.classList.add('entering');
    el.enterTimer = setTimeout(function () { el.classList.remove('entering'); }, 750);
  }

  // ---- Select list --------------------------------------------------------------
  // The real <select> stays the control: it keeps its value, focus style, label and
  // change events. Only the list the browser would open is replaced.

  var openList = null;

  function closeList(refocus) {
    if (!openList) return;
    var o = openList;
    openList = null;
    o.sel.classList.remove('is-open');
    window.removeEventListener('keydown', o.onKey, true);
    o.catcher.remove();
    o.pop.remove();
    if (refocus && o.sel.isConnected) o.sel.focus();
  }

  function choose(opt) {
    if (!openList || opt.disabled) return;
    var sel = openList.sel;
    var changed = sel.value !== opt.value;
    closeList(true);
    if (!changed) return;
    sel.value = opt.value;
    sel.dispatchEvent(new Event('input', { bubbles: true }));
    sel.dispatchEvent(new Event('change', { bubbles: true }));
  }

  // Under the control, or above it where there is more room.
  function placePop(pop, r, max) {
    var below = window.innerHeight - r.bottom - 14;
    var above = r.top - 14;
    var need = Math.min(max, pop.scrollHeight);
    var up = below < need && above > below;
    pop.classList.toggle('up', up);
    pop.style.maxHeight = Math.min(max, up ? above : below) + 'px';
    if (up) pop.style.bottom = (window.innerHeight - r.top + 6) + 'px';
    else pop.style.top = (r.bottom + 6) + 'px';
    pop.style.left = Math.max(8, Math.min(r.left, window.innerWidth - pop.offsetWidth - 8)) + 'px';
  }

  function openSelect(sel) {
    closeList(false);
    hideTip();
    var opts = Array.prototype.slice.call(sel.options);
    var catcher = document.createElement('div');
    catcher.className = 'pop-catch';
    var pop = document.createElement('div');
    pop.className = 'pop-list';
    var list = document.createElement('div');
    list.className = 'pop-options';
    list.id = 'pop-options';
    list.tabIndex = -1;
    list.setAttribute('role', 'listbox');
    var name = sel.getAttribute('aria-label') || (sel.labels && sel.labels[0] && sel.labels[0].textContent.trim());
    if (name) list.setAttribute('aria-label', name);
    var search = null;
    if (opts.length > 10) {
      search = document.createElement('input');
      search.className = 'input';
      search.type = 'text';
      search.placeholder = 'Type to search...';
      search.setAttribute('aria-label', 'Search the list');
      search.setAttribute('role', 'combobox');
      search.setAttribute('aria-expanded', 'true');
      search.setAttribute('aria-controls', 'pop-options');
      pop.appendChild(search);
    }
    pop.appendChild(list);
    var keyEl = search || list;
    var shown = [];
    var at = -1;

    function focusRow(i, scroll) {
      if (list.children[at] && shown.length) list.children[at].classList.remove('is-focused');
      at = i;
      var row = shown.length ? list.children[at] : null;
      if (!row) { keyEl.removeAttribute('aria-activedescendant'); return; }
      row.classList.add('is-focused');
      keyEl.setAttribute('aria-activedescendant', row.id);
      if (scroll) row.scrollIntoView({ block: 'nearest' });
    }
    function draw() {
      var q = search ? search.value.trim().toLowerCase() : '';
      shown = opts.filter(function (o) { return !o.hidden && (!q || o.text.toLowerCase().indexOf(q) !== -1); });
      list.textContent = '';
      shown.forEach(function (o, i) {
        var row = document.createElement('div');
        row.className = 'pop-option';
        row.id = 'pop-option-' + i;
        row.setAttribute('role', 'option');
        row.setAttribute('aria-selected', o.selected ? 'true' : 'false');
        if (o.disabled) row.setAttribute('aria-disabled', 'true');
        row.textContent = o.text;
        row.addEventListener('mousemove', function () { if (at !== i) focusRow(i, false); });
        row.addEventListener('click', function () { choose(o); });
        list.appendChild(row);
      });
      if (!shown.length) {
        var none = document.createElement('div');
        none.className = 'pop-none';
        none.textContent = 'Nothing found';
        list.appendChild(none);
      }
      at = -1;
      focusRow(q ? 0 : Math.max(0, shown.indexOf(sel.options[sel.selectedIndex])), true);
    }

    var typed = '';
    var typedAt = 0;
    function onKey(e) {
      if (!pop.contains(e.target)) return;
      if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
        var n = at + (e.key === 'ArrowDown' ? 1 : -1);
        if (n >= 0 && n < shown.length) focusRow(n, true);
      } else if (!search && (e.key === 'Home' || e.key === 'End')) {
        focusRow(e.key === 'Home' ? 0 : shown.length - 1, true);
      } else if (e.key === 'Enter' || (!search && e.key === ' ')) {
        if (shown[at]) choose(shown[at]);
      } else if (e.key === 'Escape' || e.key === 'Tab') {
        closeList(true);
        if (e.key === 'Tab') return; // focus is back on the select, so Tab moves on from it
      } else if (/^F\d/.test(e.key)) {
        closeList(true); // F2 / F4 / F8 act on the bill as usual
        return;
      } else {
        if (!search && e.key.length === 1 && !e.ctrlKey && !e.altKey && !e.metaKey) {
          var now = Date.now();
          typed = (now - typedAt < 700 ? typed : '') + e.key.toLowerCase();
          typedAt = now;
          for (var i = 0; i < shown.length; i += 1) {
            if (shown[i].text.toLowerCase().indexOf(typed) === 0) { focusRow(i, true); break; }
          }
          e.preventDefault();
        }
        return;
      }
      e.preventDefault();
      e.stopPropagation(); // Escape must close the list, not the dialog under it
    }
    // On window, ahead of the app's own Escape handling on document
    window.addEventListener('keydown', onKey, true);
    if (search) {
      search.addEventListener('input', draw);
      // Keep the search box's focus when a row is pressed
      list.addEventListener('mousedown', function (e) { e.preventDefault(); });
    }
    catcher.addEventListener('mousedown', function (e) { e.preventDefault(); });
    catcher.addEventListener('click', function () { closeList(true); });

    document.body.appendChild(catcher);
    document.body.appendChild(pop);
    openList = { sel: sel, pop: pop, catcher: catcher, onKey: onKey };
    sel.classList.add('is-open');

    var r = sel.getBoundingClientRect();
    pop.style.minWidth = Math.max(r.width, 120) + 'px';
    pop.style.maxWidth = Math.max(r.width, Math.min(360, window.innerWidth - 16)) + 'px';
    draw();
    placePop(pop, r, 300);
    focusRow(at, true);
    keyEl.focus();
  }

  function selectFrom(e) {
    var el = e.target;
    return el && el.tagName === 'SELECT' && el.classList.contains('select') && !el.disabled && !el.multiple ? el : null;
  }

  document.addEventListener('mousedown', function (e) {
    var sel = selectFrom(e);
    if (!sel || e.button !== 0) return;
    e.preventDefault();
    sel.focus();
    openSelect(sel);
  });
  document.addEventListener('keydown', function (e) {
    var sel = selectFrom(e);
    if (!sel || e.defaultPrevented) return;
    if (e.key === ' ' || (e.altKey && (e.key === 'ArrowDown' || e.key === 'ArrowUp'))) {
      e.preventDefault();
      openSelect(sel);
    }
  });
  window.addEventListener('resize', function () { closeList(true); });

  // ---- Calendar -----------------------------------------------------------------
  // Same idea as the select list: the browser's date field stays, with its typing,
  // limits and change events. Only the calendar it would open is replaced.

  var MONTHS = ['January', 'February', 'March', 'April', 'May', 'June', 'July',
    'August', 'September', 'October', 'November', 'December'];

  function isoOf(d) {
    return String(d.getFullYear()).padStart(4, '0') + '-' + String(d.getMonth() + 1).padStart(2, '0') + '-' + String(d.getDate()).padStart(2, '0');
  }
  function dateOf(iso) {
    var p = iso.split('-').map(Number);
    return new Date(p[0], p[1] - 1, p[2]);
  }
  function addMonths(d, n) {
    var last = new Date(d.getFullYear(), d.getMonth() + n + 1, 0);
    return new Date(last.getFullYear(), last.getMonth(), Math.min(d.getDate(), last.getDate()));
  }

  function openCalendar(input) {
    closeList(false);
    hideTip();
    var today = isoOf(new Date());
    var min = input.min || '0001-01-01';
    var max = input.max || '9999-12-31';
    // The other end of a From / To pair, to shade the days between
    var pair = /-(from|to)$/.exec(input.id);
    pair = pair && document.getElementById(input.id.replace(/(from|to)$/, pair[1] === 'from' ? 'to' : 'from'));
    pair = pair ? pair.value : '';

    var catcher = document.createElement('div');
    catcher.className = 'pop-catch';
    var pop = document.createElement('div');
    pop.className = 'pop-list cal';
    pop.setAttribute('role', 'dialog');
    pop.setAttribute('aria-label', 'Choose a date');
    var at = dateOf(clamp(input.value || today)); // the day the arrow keys stand on
    var byMonth = false;

    function clamp(iso) { return iso < min ? min : iso > max ? max : iso; }

    function arrow(dir, label) {
      return '<button type="button" class="cal-nav" data-go="' + dir + '" aria-label="' + label + '"><svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="' +
        (dir < 0 ? 'M9.8 4l-4 4 4 4' : 'M6.2 4l4 4-4 4') + '"/></svg></button>';
    }

    function dayCells() {
      var html = 'Su Mo Tu We Th Fr Sa'.split(' ').map(function (d) { return '<span class="cal-dow">' + d + '</span>'; }).join('');
      var first = new Date(at.getFullYear(), at.getMonth(), 1);
      var from = input.value && pair ? (input.value < pair ? input.value : pair) : '';
      var to = from === pair ? input.value : pair;
      // Always six weeks, so the box keeps its size from month to month
      for (var i = 0; i < 42; i += 1) {
        var d = new Date(first.getFullYear(), first.getMonth(), 1 - first.getDay() + i);
        var iso = isoOf(d);
        var cls = 'cal-day';
        if (d.getMonth() !== at.getMonth()) cls += ' other';
        if (iso === today) cls += ' today';
        if (from && iso >= from && iso <= to) cls += ' between';
        if (iso === input.value) cls += ' picked';
        html += '<button type="button" class="' + cls + '" data-day="' + iso + '" tabindex="' + (iso === isoOf(at) ? 0 : -1) + '"' +
          (iso === input.value ? ' aria-current="date"' : '') + (iso < min || iso > max ? ' disabled' : '') +
          ' aria-label="' + d.getDate() + ' ' + MONTHS[d.getMonth()] + ' ' + d.getFullYear() + '">' + d.getDate() + '</button>';
      }
      return html;
    }

    function monthCells() {
      return MONTHS.map(function (name, i) {
        var ym = isoOf(new Date(at.getFullYear(), i, 1)).slice(0, 7);
        var cls = 'cal-month' + (ym === today.slice(0, 7) ? ' today' : '') + (ym === input.value.slice(0, 7) ? ' picked' : '');
        return '<button type="button" class="' + cls + '" data-month="' + i + '" tabindex="' + (i === at.getMonth() ? 0 : -1) + '"' +
          (ym < min.slice(0, 7) || ym > max.slice(0, 7) ? ' disabled' : '') + ' aria-label="' + name + '">' + name.slice(0, 3) + '</button>';
      }).join('');
    }

    function draw(slide) {
      var y = at.getFullYear();
      pop.innerHTML =
        '<div class="cal-head">' + arrow(-1, byMonth ? 'Previous year' : 'Previous month') +
          '<button type="button" class="cal-title" data-title aria-live="polite" title="' + (byMonth ? 'Back to the days' : 'Choose month and year') + '">' +
            (byMonth ? y : MONTHS[at.getMonth()] + ' ' + y) + '</button>' + arrow(1, byMonth ? 'Next year' : 'Next month') +
        '</div>' +
        '<div class="' + (byMonth ? 'cal-months' : 'cal-days') + (slide ? (slide < 0 ? ' from-left' : ' from-right') : '') + '">' + (byMonth ? monthCells() : dayCells()) + '</div>' +
        '<div class="cal-foot">' +
          '<button type="button" class="btn btn-sm btn-ghost" data-clear' + (input.value && !input.required ? '' : ' disabled') + '>Clear</button>' +
          '<button type="button" class="btn btn-sm" data-day="' + today + '"' + (today < min || today > max ? ' disabled' : '') + '>Today</button>' +
        '</div>';
    }

    function focusAt() {
      var b = pop.querySelector('[tabindex="0"]');
      if (b) b.focus();
    }

    function moveTo(d) {
      d = dateOf(clamp(isoOf(d)));
      var step = (d.getFullYear() - at.getFullYear()) * 12 + d.getMonth() - at.getMonth();
      at = d;
      draw(step);
      focusAt();
    }

    function pick(iso) {
      closeList(true);
      if (input.value === iso) return;
      input.value = iso;
      input.dispatchEvent(new Event('input', { bubbles: true }));
      input.dispatchEvent(new Event('change', { bubbles: true }));
    }

    pop.addEventListener('click', function (e) {
      var b = e.target.closest('button');
      if (!b) return;
      if (b.hasAttribute('data-day')) return pick(b.getAttribute('data-day'));
      if (b.hasAttribute('data-clear')) return pick('');
      if (b.hasAttribute('data-go')) {
        var dir = Number(b.getAttribute('data-go'));
        moveTo(addMonths(at, dir * (byMonth ? 12 : 1)));
        pop.querySelector('[data-go="' + dir + '"]').focus();
        return;
      }
      byMonth = !byMonth;
      moveTo(b.hasAttribute('data-month') ? addMonths(at, Number(b.getAttribute('data-month')) - at.getMonth()) : at);
    });

    function onKey(e) {
      if (!pop.contains(e.target)) return;
      if (/^F\d/.test(e.key)) return closeList(true);
      var days = { ArrowLeft: -1, ArrowRight: 1, ArrowUp: -7, ArrowDown: 7, Home: -at.getDay(), End: 6 - at.getDay() }[e.key];
      var months = { ArrowLeft: -1, ArrowRight: 1, ArrowUp: -3, ArrowDown: 3 }[e.key];
      if (e.key === 'Escape') {
        closeList(true);
      } else if (e.key === 'Tab') {
        var stops = Array.prototype.slice.call(pop.querySelectorAll('button:not(:disabled):not([tabindex="-1"])'));
        stops[(stops.indexOf(document.activeElement) + (e.shiftKey ? -1 : 1) + stops.length) % stops.length].focus();
      } else if (e.key === 'PageUp' || e.key === 'PageDown') {
        moveTo(addMonths(at, (e.key === 'PageUp' ? -1 : 1) * (byMonth || e.shiftKey ? 12 : 1)));
      } else if (byMonth ? months : days !== undefined) {
        moveTo(byMonth ? addMonths(at, months) : new Date(at.getFullYear(), at.getMonth(), at.getDate() + days));
      } else {
        // Enter and Space press the focused button; nothing under the calendar may hear them
        if (e.key === 'Enter' || e.key === ' ') e.stopPropagation();
        return;
      }
      e.preventDefault();
      e.stopPropagation();
    }
    window.addEventListener('keydown', onKey, true);
    catcher.addEventListener('mousedown', function (e) { e.preventDefault(); });
    catcher.addEventListener('click', function () { closeList(true); });

    draw(0);
    document.body.appendChild(catcher);
    document.body.appendChild(pop);
    openList = { sel: input, pop: pop, catcher: catcher, onKey: onKey };
    input.classList.add('is-open');
    placePop(pop, input.getBoundingClientRect(), 400);
    focusAt();
  }

  function dateFrom(e) {
    var el = e.target;
    return el && el.tagName === 'INPUT' && el.type === 'date' && !el.disabled && !el.readOnly ? el : null;
  }

  // The icon at the end of the field; the rest of it is for typing the date
  document.addEventListener('click', function (e) {
    var input = dateFrom(e);
    if (!input || e.button !== 0 || e.clientX < input.getBoundingClientRect().right - 32) return;
    e.preventDefault(); // instead of the browser's own calendar
    openCalendar(input);
  });
  document.addEventListener('keydown', function (e) {
    var input = dateFrom(e);
    if (!input || e.defaultPrevented) return;
    if (e.key === ' ' || e.key === 'F4' || (e.altKey && (e.key === 'ArrowDown' || e.key === 'ArrowUp'))) {
      e.preventDefault();
      openCalendar(input);
    }
  });

  // ---- Tooltips -----------------------------------------------------------------
  // Shows an element's title in the app's style. The title is put back afterwards.

  var tip = null;

  function hideTip() {
    if (!tip) return;
    clearTimeout(tip.timer);
    clearInterval(tip.watch);
    if (!tip.el.hasAttribute('title')) tip.el.setAttribute('title', tip.text);
    if (tip.box) tip.box.remove();
    tip = null;
  }

  function showTip() {
    var t = tip;
    if (!t.el.isConnected || !t.el.offsetWidth) return hideTip();
    var box = document.createElement('div');
    box.className = 'tip';
    box.setAttribute('aria-hidden', 'true');
    box.textContent = t.text;
    document.body.appendChild(box);
    t.box = box;
    var r = t.el.getBoundingClientRect();
    var side = Boolean(t.el.closest('.sidebar.collapsed'));
    var x = side ? r.right + 8 : r.left + r.width / 2 - box.offsetWidth / 2;
    var y = side ? r.top + r.height / 2 - box.offsetHeight / 2 : r.bottom + 7;
    if (!side && y + box.offsetHeight > window.innerHeight - 6) y = r.top - box.offsetHeight - 7;
    box.style.left = Math.max(6, Math.min(x, window.innerWidth - box.offsetWidth - 6)) + 'px';
    box.style.top = y + 'px';
    // Lists redraw under the pointer, which sends no event for the element that went away.
    t.watch = setInterval(function () { if (!t.el.isConnected || !t.el.offsetWidth) hideTip(); }, 250);
  }

  document.addEventListener('mouseover', function (e) {
    var el = e.target.closest ? e.target.closest('[title]') : null;
    if (tip && tip.el.contains(e.target) && !el) return;
    hideTip();
    if (!el || !el.title || openList) return;
    tip = { el: el, text: el.title, box: null };
    el.removeAttribute('title');
    tip.timer = setTimeout(showTip, 450);
  });
  document.addEventListener('mousedown', hideTip, true);
  document.addEventListener('keydown', hideTip, true);
  document.addEventListener('scroll', hideTip, true);
  document.documentElement.addEventListener('mouseleave', hideTip);

  // ---- Start --------------------------------------------------------------------

  watchGroups(document);
  // Dialogs bring their own tab groups.
  new MutationObserver(function () { watchGroups(document.getElementById('modal-root')); })
    .observe(document.getElementById('modal-root'), { childList: true });
  // Announce a screen when it goes from hidden to shown.
  document.querySelectorAll('.view-panel').forEach(function (panel) {
    var wasHidden = panel.classList.contains('hidden');
    new MutationObserver(function () {
      var hidden = panel.classList.contains('hidden');
      if (wasHidden && !hidden) enter(panel);
      wasHidden = hidden;
    }).observe(panel, { attributes: true, attributeFilter: ['class'] });
  });

  window.PosUi = {
    replay: replay,
    setText: setText,
    removeToast: removeToast,
    ghost: ghost,
    loadLook: loadLook,
    saveLook: saveLook,
    animateList: animateList,
    enter: enter,
    closeList: closeList,
    watchGroups: watchGroups
  };
})();

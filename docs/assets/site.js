// Works in Chromium 109, the last one on Windows 7.
(function () {
  'use strict';
  var calm = window.matchMedia('(prefers-reduced-motion: reduce)').matches;
  // Counts up to the number already written in the page.
  function count(el) {
    var text = el.textContent, m = /^[\d.]+/.exec(text), end = m ? Number(m[0]) : 0;
    if (!end) return;
    var places = (m[0].split('.')[1] || '').length, t0 = 0;
    requestAnimationFrame(function step(t) {
      t0 = t0 || t;
      var p = Math.min((t - t0) / 1100, 1);
      el.textContent = p < 1 ? (end * (1 - Math.pow(1 - p, 3))).toFixed(places) + text.slice(m[0].length) : text;
      if (p < 1) requestAnimationFrame(step);
    });
  }
  // Sections come in as they are scrolled to.
  if ('IntersectionObserver' in window) {
    document.documentElement.className = 'js';
    var seen = new IntersectionObserver(function (entries) {
      entries.forEach(function (en) {
        if (!en.isIntersecting) return;
        en.target.classList.add('on');
        var n = en.target.querySelector('dt');
        if (n && !calm) count(n);
        seen.unobserve(en.target);
      });
    }, { rootMargin: '0px 0px -8% 0px' });
    document.querySelectorAll('.facts li,.split>*,.three>*,.get>*,.nums>*,ol>li,main h2,.ways>*').forEach(function (el) {
      if (el.closest('form') || (el.tagName === 'H2' && el.closest('.split'))) return;
      el.style.setProperty('--n', Array.prototype.indexOf.call(el.parentNode.children, el) % 3);
      el.classList.add('show');
      seen.observe(el);
    });
  }

  var form = document.getElementById('contact');
  if (!form) return;
  var url = form.getAttribute('data-send');
  if (!url) { form.parentNode.classList.add('alone'); return; }
  form.hidden = false;
  var said = form.querySelector('.said');
  var button = form.querySelector('button');
  var value = function (id) { return document.getElementById(id).value.trim(); };
  var id = '';
  // Kept until the message has arrived, so trying again cannot send it twice.
  function newId() {
    id = Array.prototype.map.call(crypto.getRandomValues(new Uint8Array(8)), function (b) { return ('0' + b.toString(16)).slice(-2); }).join('');
  }
  newId();
  form.addEventListener('input', newId);
  function say(text, bad) { said.className = bad ? 'said bad' : 'said'; said.textContent = text; }

  form.addEventListener('submit', function (e) {
    e.preventDefault();
    if (value('c-web')) return;
    button.disabled = true;
    button.textContent = 'Sending...';
    say('');
    // Sent as plain text on purpose: the mail script cannot answer the check that browsers make for JSON.
    fetch(url, {
      method: 'POST',
      body: JSON.stringify({
        id: id, kind: 'contact', version: 'website',
        title: value('c-about') + ' from ' + value('c-name'),
        reply: value('c-mail'),
        body: 'Name: ' + value('c-name') + '\nEmail: ' + value('c-mail') + '\n\n' + value('c-text')
      })
    }).then(function (r) { return r.json(); }).then(function (r) {
      if (!r.received) throw new Error(r.busy ? 'busy' : 'refused');
      form.reset();
      newId();
      say('Message sent. Thank you! The reply will come to your email.');
      var post = document.querySelector('.post');
      if (post) post.classList.add('sent');
    }).catch(function (err) {
      say(err.message === 'busy'
        ? 'Too many messages came in today. Your text is still here, so please try again tomorrow.'
        : 'The message could not be sent. Your text is still here. Check the internet connection and try again.', true);
    }).then(function () {
      button.disabled = false;
      button.textContent = 'Send message';
    });
  });
})();

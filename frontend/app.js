/**
 * Tilvo Smart Bills Main Application Controller
 * ES2019 compatible for Windows 7 SP1 WebView2 109 / Chrome 109 / Firefox 115 ESR.
 */
(function () {
  'use strict';

  var api = window.PosApi;
  var printer = window.PosPrint;

  var BANNER_KEY = 'tilvosmartbills_banner_dismissed_boot';
  var SIDEBAR_KEY = 'tilvosmartbills_sidebar_collapsed';
  var UPDATE_DIALOG_KEY = 'tilvosmartbills_update_dialog_boot';
  var APP_SIZE_KEY = 'tilvosmartbills_app_size';

  var state = {
    user: null,
    settings: null,
    dbPath: '',
    appVersion: '1.0.4',
    appEdition: 'retail',
    appArch: 'x64',
    bootId: '',
    appSize: 'normal',
    updateStatus: null,
    updatePollTimer: null,
    products: [],
    allProducts: [],
    categories: [],
    customers: [],
    heldBills: [],
    selectedCategory: 'All',
    cart: [], // { product, qty, line_discount_paise }
    cartCustomerId: null,
    supplyType: 'intra',
    taxInclusive: true,
    discountType: 'none',
    discountValue: 0,
    resumedHoldId: null,
    editingSaleId: null,
    editingInvoiceNo: '',
    editingNotes: '',
    editingPaymentMethod: 'cash',
    editingOriginalQtyByProduct: {},
    lastQuote: null,
    invTab: 'all',
    setTab: 'store',
    activeView: 'pos',
    quoteSeq: 0
  };

  function $(id) { return document.getElementById(id); }

  function esc(str) {
    return String(str == null ? '' : str)
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;');
  }

  function sym() {
    return (state.settings && state.settings.currency_symbol) || 'Rs.';
  }

  function money(paise) {
    var s = sym();
    return (s === 'Rs.' || /^[A-Za-z.]+$/.test(s) ? s + ' ' : s) + printer.fmtNum(paise);
  }

  function todayIso() {
    var d = new Date();
    var m = String(d.getMonth() + 1).padStart(2, '0');
    var day = String(d.getDate()).padStart(2, '0');
    return d.getFullYear() + '-' + m + '-' + day;
  }

  var VIEW_TITLES = {
    pos: 'Billing',
    held: 'Held Bills',
    invoices: 'Invoices',
    inventory: 'Inventory',
    customers: 'Customers',
    reports: 'Reports',
    expenses: 'Expenses',
    feedback: 'Bug Report & Feedback',
    settings: 'Settings'
  };

  function isSuperAdmin() {
    return Boolean(state.user && state.user.role === 'superadmin');
  }

  function isAdmin() {
    return Boolean(state.user && (state.user.role === 'admin' || state.user.role === 'superadmin'));
  }

  function roleDisplayLabel(role) {
    if (role === 'superadmin') return 'SU-ADMIN';
    if (role === 'admin') return 'ADMIN';
    return 'CASHIER';
  }

  function roleBadgeClass(role) {
    if (role === 'superadmin') return 'badge-amber';
    if (role === 'admin') return 'badge-blue';
    return 'badge-gray';
  }

  function fontSizeLabel(fs) {
    if (fs === 'small') return 'Small';
    if (fs === 'large') return 'Large';
    if (fs === 'xlarge') return 'X-Large';
    return 'Normal';
  }

  function appSizeLabel(sz) {
    if (sz === 'compact') return '90%';
    if (sz === 'large') return '110%';
    if (sz === 'xlarge') return '120%';
    return '100%';
  }

  function appSizeStorageKey(user) {
    return user && user.username ? (APP_SIZE_KEY + '_' + String(user.username).toLowerCase()) : APP_SIZE_KEY;
  }

  function loadSavedAppSize(user) {
    var val = storageGet(appSizeStorageKey(user)) || storageGet(APP_SIZE_KEY) || 'normal';
    var allowed = { compact: 1, normal: 1, large: 1, xlarge: 1 };
    return allowed[val] ? val : 'normal';
  }

  function applyFontSize(fs) {
    var allowed = { small: 1, normal: 1, large: 1, xlarge: 1 };
    var val = allowed[fs] ? fs : 'normal';
    document.documentElement.setAttribute('data-font-size', val);
    if ($('set-font-size')) $('set-font-size').value = val;
    document.querySelectorAll('[data-font-opt]').forEach(function (btn) {
      var active = btn.getAttribute('data-font-opt') === val;
      btn.classList.toggle('active', active);
      btn.setAttribute('aria-pressed', active ? 'true' : 'false');
    });
    updateProfilePopover();
  }

  function applyAppSize(sz, persist) {
    var allowed = { compact: 1, normal: 1, large: 1, xlarge: 1 };
    var val = allowed[sz] ? sz : 'normal';
    state.appSize = val;
    document.documentElement.setAttribute('data-app-size', val);
    if ($('set-app-size')) $('set-app-size').value = val;
    document.querySelectorAll('[data-size-opt]').forEach(function (btn) {
      var active = btn.getAttribute('data-size-opt') === val;
      btn.classList.toggle('active', active);
      btn.setAttribute('aria-pressed', active ? 'true' : 'false');
    });
    if (persist) {
      storageSet(appSizeStorageKey(state.user), val);
      storageSet(APP_SIZE_KEY, val);
    }
    updateProfilePopover();
  }

  function userInitials(user) {
    if (!user) return 'U';
    var src = String(user.display_name || user.username || 'U').trim();
    var parts = src.replace(/[()]/g, ' ').split(/\s+/).filter(Boolean);
    if (parts.length >= 2) {
      return (parts[0].charAt(0) + parts[1].charAt(0)).toUpperCase();
    }
    return src.slice(0, 2).toUpperCase() || 'U';
  }

  function updateProfilePopover() {
    var u = state.user;
    var initials = userInitials(u);
    var role = (u && u.role) || 'cashier';
    var roleCls = 'role-' + (role === 'superadmin' || role === 'admin' ? role : 'cashier');

    var av = $('sidebar-avatar-initials');
    if (av) {
      av.textContent = initials;
      av.className = 'profile-avatar-circle ' + roleCls;
    }
    var phcAv = $('phc-avatar');
    if (phcAv) {
      phcAv.textContent = initials;
      phcAv.className = 'profile-avatar-circle phc-avatar ' + roleCls;
    }
    if ($('phc-name')) $('phc-name').textContent = (u && u.display_name) || '-';
    if ($('phc-username')) $('phc-username').textContent = u && u.username ? ('@' + u.username) : '-';
    if ($('phc-role')) {
      $('phc-role').textContent = roleDisplayLabel(role);
      $('phc-role').className = 'badge ' + roleBadgeClass(role);
    }
    if ($('phc-prefs')) {
      var fs = (u && u.font_size) || document.documentElement.getAttribute('data-font-size') || 'normal';
      $('phc-prefs').textContent = 'Text: ' + fontSizeLabel(fs) + ' | App Size: ' + appSizeLabel(state.appSize);
    }
  }

  function showProfilePopover() {
    var sb = $('app-sidebar');
    var anchor = $('sidebar-profile-collapsed');
    var card = $('profile-hover-card');
    if (!sb || !anchor || !card || !state.user || !sb.classList.contains('collapsed')) return;
    updateProfilePopover();
    card.classList.remove('hidden');
    card.setAttribute('aria-hidden', 'false');
    var rect = anchor.getBoundingClientRect();
    var cardH = card.offsetHeight || 110;
    var left = Math.round(rect.right + 12);
    var top = Math.round(rect.top + (rect.height / 2) - cardH + 26);
    var maxTop = window.innerHeight - cardH - 10;
    if (top < 10) top = 10;
    if (top > maxTop) top = Math.max(10, maxTop);
    card.style.left = left + 'px';
    card.style.top = top + 'px';
  }

  function hideProfilePopover() {
    var card = $('profile-hover-card');
    if (!card) return;
    card.classList.add('hidden');
    card.setAttribute('aria-hidden', 'true');
  }

  function toast(msg, kind) {
    var box = $('toast-container');
    var el = document.createElement('div');
    el.className = 'toast ' + (kind || '');
    el.textContent = msg;
    box.appendChild(el);
    setTimeout(function () {
      if (el.parentNode) el.parentNode.removeChild(el);
    }, 3200);
  }

  function openModal(html, large) {
    var root = $('modal-root');
    root.innerHTML = '<div class="modal' + (large ? ' modal-lg' : '') + '">' + html + '</div>';
    root.classList.remove('hidden');
  }

  function closeModal() {
    var root = $('modal-root');
    root.classList.add('hidden');
    root.innerHTML = '';
  }

  function downloadCsv(filename, csvText) {
    var blob = new Blob([csvText], { type: 'text/csv;charset=utf-8;' });
    var url = URL.createObjectURL(blob);
    var a = document.createElement('a');
    a.href = url;
    a.download = filename;
    document.body.appendChild(a);
    a.click();
    document.body.removeChild(a);
    setTimeout(function () { URL.revokeObjectURL(url); }, 1000);
  }

  // ---------------------------------------------------------------------------
  // Auth & Boot
  // ---------------------------------------------------------------------------

  function applyDemoBadge(isDemo) {
    state.demoMode = Boolean(isDemo);
    var lb = $('login-demo-badge');
    var sb = $('sidebar-demo-badge');
    if (lb) lb.classList.toggle('hidden', !state.demoMode);
    if (sb) sb.classList.toggle('hidden', !state.demoMode);
  }

  function storageGet(k) {
    try { return localStorage.getItem(k) || ''; } catch (_) { return ''; }
  }

  function storageSet(k, v) {
    try { localStorage.setItem(k, v); } catch (_) {}
  }

  function applyAppMeta(meta) {
    if (!meta) return;
    if (meta.app_version) state.appVersion = String(meta.app_version);
    if (meta.app_edition) state.appEdition = String(meta.app_edition);
    if (meta.app_arch) state.appArch = String(meta.app_arch);
    if (meta.boot_id) state.bootId = String(meta.boot_id);
    if ($('sidebar-version')) $('sidebar-version').textContent = 'v' + state.appVersion;
    if ($('ob-version')) $('ob-version').textContent = 'v' + state.appVersion;
    if ($('ob-edition')) {
      var isDemoEd = state.appEdition === 'demo' || state.demoMode;
      $('ob-edition').textContent = isDemoEd ? 'Demo' : 'Retail';
      $('ob-edition').className = 'badge ' + (isDemoEd ? 'badge-amber' : 'badge-green');
    }
    if ($('upd-current-ver')) $('upd-current-ver').textContent = 'v' + state.appVersion;
    if ($('upd-edition-arch')) {
      $('upd-edition-arch').textContent = (state.appEdition === 'demo' ? 'Demo' : 'Retail') + ' | ' + state.appArch;
    }
  }

  function applySidebarCollapsed(collapsed) {
    var sb = $('app-sidebar');
    var btn = $('btn-sidebar-toggle');
    if (!sb) return;
    sb.classList.toggle('collapsed', Boolean(collapsed));
    if (btn) {
      btn.title = collapsed ? 'Expand sidebar' : 'Collapse sidebar';
      btn.setAttribute('aria-expanded', collapsed ? 'false' : 'true');
    }
    hideProfilePopover();
    storageSet(SIDEBAR_KEY, collapsed ? '1' : '0');
  }

  function showOpeningBannerIfFirstOpen() {
    var banner = $('opening-banner');
    if (!banner) return;
    var boot = state.bootId || 'session';
    if (storageGet(BANNER_KEY) === boot) {
      banner.classList.add('hidden');
      return;
    }
    var storeName = (state.settings && state.settings.store_name) || 'Tilvo Smart Bills';
    if ($('ob-title')) $('ob-title').textContent = 'Welcome to ' + storeName;
    if ($('ob-version')) $('ob-version').textContent = 'v' + state.appVersion;
    banner.classList.remove('hidden');
  }

  function dismissOpeningBanner() {
    var banner = $('opening-banner');
    if (banner) banner.classList.add('hidden');
    storageSet(BANNER_KEY, state.bootId || 'session');
  }

  function formatBytes(n) {
    if (!n || n <= 0) return '';
    if (n < 1024) return n + ' B';
    if (n < 1024 * 1024) return (n / 1024).toFixed(1) + ' KB';
    return (n / (1024 * 1024)).toFixed(2) + ' MB';
  }

  function formatCheckedTs(iso) {
    if (!iso) return 'Never';
    try {
      var d = new Date(iso);
      if (isNaN(d.getTime())) return iso;
      return d.toLocaleString();
    } catch (_) {
      return iso;
    }
  }

  function renderUpdateUi(st) {
    if (!st) return;
    state.updateStatus = st;
    if (st.current_version) state.appVersion = st.current_version;
    if (st.edition) state.appEdition = st.edition;
    if (st.arch) state.appArch = st.arch;
    if (st.boot_id) state.bootId = st.boot_id;

    var hasUpdate = Boolean(st.update_available && st.release);
    var isSkipped = Boolean(st.is_skipped);
    var showBadge = hasUpdate && !isSkipped;

    if ($('badge-update')) $('badge-update').classList.toggle('hidden', !(isAdmin() && showBadge));
    if ($('tab-badge-update')) $('tab-badge-update').classList.toggle('hidden', !showBadge);
    if ($('ob-update-pill')) {
      $('ob-update-pill').classList.toggle('hidden', !hasUpdate);
      if (hasUpdate) $('ob-update-pill').textContent = 'Update v' + st.release.version + ' available';
    }
    if ($('ob-btn-update')) {
      $('ob-btn-update').classList.toggle('hidden', !(isAdmin() && hasUpdate));
      if (hasUpdate) $('ob-btn-update').textContent = 'Update to v' + st.release.version;
    }
    if ($('ob-sub') && hasUpdate && !isAdmin()) {
      $('ob-sub').textContent = 'Version v' + st.release.version + ' is available. Ask an administrator to update.';
    } else if ($('ob-sub')) {
      $('ob-sub').textContent = 'Offline-first register ready | Encrypted database (AES-256-GCM)';
    }

    if ($('sidebar-version')) $('sidebar-version').textContent = 'v' + state.appVersion;
    if ($('upd-current-ver')) $('upd-current-ver').textContent = 'v' + state.appVersion;
    if ($('upd-edition-arch')) {
      $('upd-edition-arch').textContent = (state.appEdition === 'demo' ? 'Demo' : 'Retail') + ' | ' + state.appArch;
    }
    if ($('upd-last-checked')) $('upd-last-checked').textContent = formatCheckedTs(st.last_checked);

    if (!isAdmin()) return;

    var badge = $('upd-status-badge');
    var msg = $('upd-status-msg');
    if (badge && msg) {
      if (st.checking) {
        badge.className = 'badge badge-blue';
        badge.textContent = 'Checking...';
        msg.textContent = 'Checking for updates...';
      } else if (hasUpdate) {
        badge.className = 'badge badge-amber';
        badge.textContent = isSkipped ? 'Skipped v' + st.release.version : 'Update Available';
        msg.textContent = 'New release v' + st.release.version + ' is ready (installed: v' + state.appVersion + ').';
      } else if (st.error) {
        badge.className = 'badge badge-red';
        badge.textContent = 'Check Failed';
        msg.textContent = st.error;
      } else if (st.release) {
        badge.className = 'badge badge-green';
        badge.textContent = 'Up to Date';
        msg.textContent = 'You are running the latest version (v' + state.appVersion + ').';
      } else {
        badge.className = 'badge badge-gray';
        badge.textContent = 'Not Checked';
        msg.textContent = 'Click "Check for Updates Now" to check for a newer release.';
      }
    }

    if ($('upd-auto-check') && st.auto_check !== undefined) {
      $('upd-auto-check').checked = Boolean(st.auto_check);
    }
    if ($('btn-reset-skip')) {
      $('btn-reset-skip').classList.toggle('hidden', !st.skipped_version);
    }
    if ($('upd-skipped-note')) {
      $('upd-skipped-note').classList.toggle('hidden', !st.skipped_version);
      if (st.skipped_version) $('upd-skipped-note').textContent = 'Skipped version: v' + st.skipped_version;
    }

    var card = $('upd-release-card');
    if (card) {
      if (hasUpdate && st.release) {
        card.classList.remove('hidden');
        $('upd-rel-title').textContent = st.release.name || ('Tilvo Smart Bills v' + st.release.version);
        $('upd-rel-tag').textContent = st.release.tag_name || ('v' + st.release.version);
        $('upd-rel-date').textContent = st.release.published_at ? formatCheckedTs(st.release.published_at) : '';
        $('upd-rel-notes').textContent = st.release.body || 'No release notes provided.';
        if (st.release.asset) {
          $('upd-rel-asset').textContent = 'Matched installer: ' + st.release.asset.name +
            (st.release.asset.size ? ' (' + formatBytes(st.release.asset.size) + ')' : '');
          $('btn-upd-install').disabled = false;
        } else {
          $('upd-rel-asset').textContent = 'No matching installer found for ' +
            (state.appEdition === 'demo' ? 'Demo' : 'Retail') + ' ' + state.appArch + '.';
          $('btn-upd-install').disabled = true;
        }
      } else {
        card.classList.add('hidden');
      }
    }
  }

  function setRestartStatusBox(container, text, kind) {
    if (!container) return;
    var box = container.querySelector('.upd-restart-box');
    if (!box) {
      box = document.createElement('div');
      box.className = 'upd-restart-box';
      container.appendChild(box);
    }
    box.className = 'upd-restart-box' + (kind ? ' ' + kind : '');
    box.textContent = text;
  }

  function runInstallUpdate(btnEl) {
    var orig = btnEl ? btnEl.textContent : 'Download & Install';
    var statusHost = (btnEl && btnEl.closest)
      ? (btnEl.closest('.modal-body') || btnEl.closest('.upd-release-card') || $('upd-release-card'))
      : $('upd-release-card');
    if (btnEl && btnEl.closest && btnEl.closest('.modal-content')) {
      var modalBody = btnEl.closest('.modal-content').querySelector('.modal-body');
      if (modalBody) statusHost = modalBody;
    }
    if (btnEl) {
      btnEl.disabled = true;
      btnEl.textContent = 'Downloading...';
    }
    setRestartStatusBox(statusHost, 'Downloading and verifying the update package...', '');

    api.installUpdate().then(function (res) {
      if (res && res.installing) {
        var targetVer = res.target_version ? ('v' + res.target_version) : 'the new version';
        var oldBoot = res.boot_id || state.bootId || '';
        if (btnEl) btnEl.textContent = 'Restarting...';
        setRestartStatusBox(
          statusHost,
          'Update ' + targetVer + ' verified. Closing this instance to install and launch ' + targetVer + '...',
          ''
        );
        toast(res.message || 'Restarting to install update...', 'ok');

        var attempts = 0;
        var maxAttempts = 12; // ~18s
        function pollForExit() {
          attempts += 1;
          api.health().then(function (h) {
            if (h && oldBoot && h.boot_id && h.boot_id !== oldBoot) {
              if (btnEl) btnEl.textContent = 'Updated!';
              setRestartStatusBox(
                statusHost,
                'Update installed! Reloading Tilvo Smart Bills ' + targetVer + '...',
                'done'
              );
              setTimeout(function () { window.location.reload(); }, 800);
              return;
            }
            if (attempts >= maxAttempts) {
              if (btnEl) {
                btnEl.disabled = false;
                btnEl.textContent = 'Retry Install';
              }
              setRestartStatusBox(
                statusHost,
                'This window is still connected to the old instance after 18s. Please check Settings -> Logs (as Super Admin), or close and reopen Tilvo Smart Bills to finish installing.',
                'err'
              );
              toast('Restart timed out - check Settings -> Logs', 'warn');
              return;
            }
            setRestartStatusBox(
              statusHost,
              'Waiting for old app instance to close (' + attempts + '/' + maxAttempts + ')...',
              ''
            );
            setTimeout(pollForExit, 1500);
          }).catch(function () {
            if (btnEl) btnEl.textContent = 'Restarted';
            setRestartStatusBox(
              statusHost,
              'Old instance closed cleanly! Tilvo Smart Bills ' + targetVer + ' is installing and will open in a new window shortly. You may close this window.',
              'done'
            );
            setTimeout(function () {
              try { window.close(); } catch (_e) {}
            }, 2500);
          });
        }
        setTimeout(pollForExit, 1200);
      } else {
        setRestartStatusBox(
          statusHost,
          (res && res.message) || 'Update package downloaded.',
          'done'
        );
        toast((res && res.message) || 'Update downloaded', 'ok');
        if (btnEl) {
          btnEl.disabled = false;
          btnEl.textContent = orig;
        }
      }
    }).catch(function (err) {
      setRestartStatusBox(statusHost, err.message || 'Update failed', 'err');
      toast(err.message || 'Update failed', 'err');
      if (btnEl) {
        btnEl.disabled = false;
        btnEl.textContent = orig;
      }
    });
  }

  function openUpdateDialog(st) {
    if (!st || !st.update_available || !st.release || !isAdmin()) return;
    var rel = st.release;
    var assetLine = rel.asset
      ? 'Installer: ' + esc(rel.asset.name) + (rel.asset.size ? ' (' + esc(formatBytes(rel.asset.size)) + ')' : '')
      : 'No matching binary asset attached for this build.';
    openModal(
      '<div class="modal-head">' +
        '<h3>Update Available: v' + esc(rel.version) + '</h3>' +
        '<button type="button" class="btn btn-ghost btn-sm" data-close-modal>X</button>' +
      '</div>' +
      '<div class="modal-body" id="dlg-upd-body">' +
        '<p class="small" style="margin-top:0;">A newer version of <strong>Tilvo Smart Bills</strong> is available. ' +
          'Installed: <span class="mono">v' + esc(state.appVersion) + '</span> | Latest: <span class="mono"><strong>v' + esc(rel.version) + '</strong></span>' +
          (rel.published_at ? ' | ' + esc(formatCheckedTs(rel.published_at)) : '') +
        '</p>' +
        '<pre class="upd-rel-notes" style="margin-bottom:10px;">' + esc(rel.body || 'No release notes provided.') + '</pre>' +
        '<div class="small muted">' + assetLine + '</div>' +
        '<div class="small muted" style="margin-top:4px;">Your encrypted database and store settings are preserved during updates.</div>' +
      '</div>' +
      '<div class="modal-foot">' +
        '<button type="button" class="btn btn-ghost" id="dlg-upd-skip">Skip Version</button>' +
        '<button type="button" class="btn" data-close-modal>Later</button>' +
        '<button type="button" class="btn btn-primary" id="dlg-upd-install"' + (rel.asset ? '' : ' disabled') + '>Download &amp; Install</button>' +
      '</div>'
    );
    $('dlg-upd-skip').addEventListener('click', function () {
      api.skipUpdateVersion(rel.version).then(function (newSt) {
        renderUpdateUi(newSt);
        closeModal();
        toast('Skipped v' + rel.version, 'ok');
      }).catch(function (err) { toast(err.message, 'err'); });
    });
    $('dlg-upd-install').addEventListener('click', function () {
      runInstallUpdate($('dlg-upd-install'));
    });
  }

  function refreshUpdateStatus(allowAutoDialog) {
    if (state.updatePollTimer) {
      clearTimeout(state.updatePollTimer);
      state.updatePollTimer = null;
    }
    return api.updateStatus().then(function (st) {
      renderUpdateUi(st);
      if (allowAutoDialog && isAdmin() && st.update_available && !st.is_skipped && st.release) {
        var key = (state.bootId || 'session') + ':' + st.release.version;
        if (storageGet(UPDATE_DIALOG_KEY) !== key) {
          storageSet(UPDATE_DIALOG_KEY, key);
          openUpdateDialog(st);
        }
      } else if (allowAutoDialog && st.checking) {
        state.updatePollTimer = setTimeout(function () { refreshUpdateStatus(true); }, 2000);
      }
      return st;
    }).catch(function () {});
  }

  function showSetup() {
    state.user = null;
    $('app-shell').classList.add('hidden');
    $('login-screen').classList.remove('hidden');
    $('login-form').classList.add('hidden');
    $('setup-form').classList.remove('hidden');
    $('login-subtitle').textContent = 'Initial Store Setup';
    $('login-card-box').style.maxWidth = '500px';
    setTimeout(function () { if ($('su-store')) $('su-store').focus(); }, 60);
  }

  function showLogin() {
    state.user = null;
    hideProfilePopover();
    if ($('login-password')) $('login-password').value = '';
    if ($('login-error')) {
      $('login-error').textContent = '';
      $('login-error').classList.add('hidden');
    }
    $('app-shell').classList.add('hidden');
    $('login-screen').classList.remove('hidden');
    $('setup-form').classList.add('hidden');
    $('login-form').classList.remove('hidden');
    $('login-subtitle').textContent = 'Offline-First GST Retail Terminal';
    $('login-card-box').style.maxWidth = '';
    setTimeout(function () { $('login-username').focus(); }, 60);
  }

  function enterApp(user, settings, dbPath, demoMode, meta) {
    state.user = user;
    state.settings = settings;
    state.dbPath = (user && user.role === 'superadmin' && dbPath) ? dbPath : '';
    state.taxInclusive = Boolean(settings.tax_inclusive);
    if (demoMode !== undefined) applyDemoBadge(demoMode);
    if (meta) applyAppMeta(meta);
    applyAppSize(loadSavedAppSize(user), false);
    applyFontSize(user && user.font_size ? user.font_size : 'normal');
    updateProfilePopover();

    if ($('login-password')) $('login-password').value = '';
    if ($('su-pass')) $('su-pass').value = '';
    if ($('su-pass2')) $('su-pass2').value = '';

    $('login-screen').classList.add('hidden');
    $('app-shell').classList.remove('hidden');
    applySidebarCollapsed(storageGet(SIDEBAR_KEY) === '1');
    $('nav-store-name').textContent = settings.store_name || 'Tilvo Smart Bills';
    $('nav-store-sub').textContent = settings.gstin ? ('GSTIN: ' + settings.gstin.slice(0, 10) + '...') : 'Offline Retail POS';
    $('nav-user-name').textContent = user.display_name;
    $('nav-user-role').textContent = roleDisplayLabel(user.role);
    if ($('topbar-role-pill')) {
      $('topbar-role-pill').textContent = roleDisplayLabel(user.role);
      $('topbar-role-pill').className = 'badge ' + roleBadgeClass(user.role);
    }
    if ($('active-db-path')) {
      $('active-db-path').textContent = isSuperAdmin()
        ? (state.dbPath || '%LOCALAPPDATA%\\TilvoSmartBills\\retail_pos.db.enc')
        : '-';
    }

    document.querySelectorAll('.admin-only').forEach(function (el) {
      if (isAdmin()) el.classList.remove('hidden');
      else el.classList.add('hidden');
    });
    document.querySelectorAll('.su-admin-only').forEach(function (el) {
      if (isSuperAdmin()) el.classList.remove('hidden');
      else el.classList.add('hidden');
    });

    if (!isAdmin()) {
      state.setTab = 'appearance';
    } else if (!isSuperAdmin() && (state.setTab === 'users' || state.setTab === 'backup' || state.setTab === 'logs')) {
      state.setTab = 'store';
    }

    $('rep-from').value = todayIso();
    $('rep-to').value = todayIso();
    $('inv-from').value = '';
    $('inv-to').value = '';
    if ($('exp-from')) $('exp-from').value = '';
    if ($('exp-to')) $('exp-to').value = '';

    showOpeningBannerIfFirstOpen();
    updateToggleButtons();
    loadCoreData().then(function () {
      switchView('pos');
      setTimeout(function () { $('pos-search').focus(); }, 60);
    });
    // Check cached/background update status and prompt admin if newer release exists
    refreshUpdateStatus(true);
    setTimeout(function () {
      if (state.user && (!state.updateStatus || (!state.updateStatus.release && !state.updateStatus.error))) {
        refreshUpdateStatus(true);
      }
    }, 3000);
  }

  function loadCoreData() {
    return Promise.all([
      api.listProducts({}),
      api.listCategories(),
      api.listCustomers(''),
      api.dashboard(),
      api.listHeldBills()
    ]).then(function (res) {
      state.allProducts = res[0] || [];
      state.products = state.allProducts;
      state.categories = res[1] || [];
      state.customers = res[2] || [];
      state.heldBills = res[4] || [];
      renderDashboardBadges(res[3]);
      renderCategories();
      renderProductGrid();
      renderCustomerDropdown();
      renderCartTabs();
    }).catch(function (err) {
      toast(err.message || 'Failed to load store data', 'err');
    });
  }

  function refreshHeldTabs() {
    return api.listHeldBills().then(function (bills) {
      state.heldBills = bills || [];
      renderCartTabs();
      refreshBadges();
    }).catch(function () {});
  }

  function refreshBadges() {
    api.dashboard().then(renderDashboardBadges).catch(function () {});
  }

  function renderDashboardBadges(d) {
    if (!d) return;
    $('pos-today-sales').textContent = money(d.today_sales_paise);
    $('pos-today-bills').textContent = String(d.today_bills || 0);

    var held = $('badge-held');
    if (d.held_bill_count > 0) {
      held.textContent = String(d.held_bill_count);
      held.classList.remove('hidden');
    } else {
      held.classList.add('hidden');
    }

    var low = $('badge-lowstock');
    if (d.low_stock_count > 0) {
      low.textContent = String(d.low_stock_count);
      low.classList.remove('hidden');
    } else {
      low.classList.add('hidden');
    }
  }

  // ---------------------------------------------------------------------------
  // Navigation
  // ---------------------------------------------------------------------------

  function switchView(view) {
    if (view === 'expenses' && !isAdmin()) {
      toast('Administrator access required', 'warn');
      view = 'pos';
    }
    state.activeView = view;
    if ($('app-page-title')) $('app-page-title').textContent = VIEW_TITLES[view] || 'Tilvo Smart Bills';
    document.querySelectorAll('.nav-btn').forEach(function (btn) {
      var isActive = btn.getAttribute('data-view') === view;
      btn.classList.toggle('active', isActive);
      if (isActive) btn.setAttribute('aria-current', 'page');
      else btn.removeAttribute('aria-current');
    });
    document.querySelectorAll('.view-panel').forEach(function (panel) {
      panel.classList.toggle('hidden', panel.id !== 'view-' + view);
    });
    if (view === 'pos') {
      refreshBadges();
      renderProductGrid();
      $('pos-search').focus();
    } else if (view === 'held') {
      loadHeldBills();
    } else if (view === 'invoices') {
      loadInvoices();
    } else if (view === 'inventory') {
      loadInventory();
    } else if (view === 'customers') {
      loadCustomersView();
    } else if (view === 'reports') {
      loadReport();
    } else if (view === 'expenses') {
      loadExpensesView();
    } else if (view === 'feedback') {
      loadFeedbackView();
    } else if (view === 'settings') {
      if (!isAdmin()) {
        state.setTab = 'appearance';
      } else if (!isSuperAdmin() && (state.setTab === 'users' || state.setTab === 'backup' || state.setTab === 'logs')) {
        state.setTab = 'store';
      }
      if ($('settings-page-sub')) {
        $('settings-page-sub').textContent = isAdmin()
          ? 'Customize appearance, and configure store GST details, categories, updates, and administration.'
          : 'Customize your personal text size and display scale.';
      }
      applySettingsTabVisibility();
      applyAppSize(state.appSize || loadSavedAppSize(state.user), false);
      applyFontSize((state.user && state.user.font_size) || 'normal');
      if (isAdmin()) fillSettingsForm();
      if (state.setTab === 'categories' && isAdmin()) loadCategoriesManage();
      if (state.setTab === 'users' && isSuperAdmin()) loadUsers();
      if (state.setTab === 'backup' && isSuperAdmin()) loadBackupsView();
      if (state.setTab === 'logs' && isSuperAdmin()) loadLogsView();
      if (state.setTab === 'updates' && isAdmin()) refreshUpdateStatus(false);
    }
  }

  // ---------------------------------------------------------------------------
  // Billing / POS View
  // ---------------------------------------------------------------------------

  function renderCategories() {
    var html = '<button type="button" class="cat-chip' + (state.selectedCategory === 'All' ? ' active' : '') + '" data-cat="All">All Items</button>';
    state.categories.forEach(function (cat) {
      html += '<button type="button" class="cat-chip' + (state.selectedCategory === cat ? ' active' : '') + '" data-cat="' + esc(cat) + '">' + esc(cat) + '</button>';
    });
    $('pos-categories').innerHTML = html;
  }

  function filteredPosProducts() {
    var q = ($('pos-search').value || '').trim().toLowerCase();
    return state.allProducts.filter(function (p) {
      if (state.selectedCategory !== 'All' && p.category !== state.selectedCategory) return false;
      if (!q) return true;
      return (
        p.name.toLowerCase().indexOf(q) !== -1 ||
        p.sku.toLowerCase().indexOf(q) !== -1 ||
        (p.barcode || '').toLowerCase().indexOf(q) !== -1 ||
        (p.hsn_code || '').toLowerCase().indexOf(q) !== -1
      );
    });
  }

  function allowNegativeStock() {
    return Boolean(state.settings && state.settings.allow_negative_stock);
  }

  function availableStockFor(product) {
    var base = Number(product && product.stock_qty) || 0;
    if (state.editingSaleId && state.editingOriginalQtyByProduct) {
      base += Number(state.editingOriginalQtyByProduct[product.id]) || 0;
    }
    return Math.round(base * 1000) / 1000;
  }

  function renderProductGrid() {
    var list = filteredPosProducts();
    var grid = $('pos-product-grid');
    if (!list.length) {
      var msg = !state.allProducts.length
        ? (isAdmin()
            ? 'No products added yet. Open <strong>Inventory -> + Add Product</strong> (or Import CSV) to start billing.'
            : 'No products available yet. Ask your store administrator to add products in Inventory.')
        : 'No matching products found.';
      grid.innerHTML = '<div class="muted" style="grid-column:1/-1;padding:30px;text-align:center;">' + msg + '</div>';
      return;
    }
    var allowNeg = allowNegativeStock();
    grid.innerHTML = list.map(function (p) {
      var avail = availableStockFor(p);
      var outOfStock = avail <= 0;
      var blocked = outOfStock && !allowNeg;
      var stockCls = outOfStock ? 'zero' : (p.stock_qty <= p.low_stock_threshold ? 'low' : '');
      var cardCls = outOfStock ? 'prod-card out-of-stock' : 'prod-card';
      var stockLabel = blocked ? 'Out of stock' : (printer.fmtQty(p.stock_qty) + ' ' + esc(p.unit));
      return (
        '<button type="button" class="' + cardCls + '" data-add-id="' + p.id + '"' +
          (blocked ? ' disabled title="Out of stock (0 available)"' : '') + '>' +
          '<div>' +
            '<div class="prod-top">' +
              '<span class="prod-sku">' + esc(p.sku) + '</span>' +
              '<span class="badge badge-gray">' + printer.fmtPct(p.gst_rate_bps) + '</span>' +
            '</div>' +
            '<div class="prod-name">' + esc(p.name) + '</div>' +
          '</div>' +
          '<div class="prod-bottom">' +
            '<span class="prod-price">' + money(p.price_paise) + '</span>' +
            '<span class="prod-stock ' + stockCls + '">' + stockLabel + '</span>' +
          '</div>' +
        '</button>'
      );
    }).join('');
  }

  function renderCustomerDropdown() {
    var sel = $('cart-customer');
    var prev = state.cartCustomerId ? String(state.cartCustomerId) : '';
    var html = '<option value="">Walk-in Customer (Intra-State)</option>';
    state.customers.forEach(function (c) {
      var tag = c.state_code && state.settings && c.state_code !== state.settings.state_code ? ' [IGST]' : '';
      html += '<option value="' + c.id + '">' + esc(c.name) + (c.phone ? ' | ' + esc(c.phone) : '') + tag + '</option>';
    });
    sel.innerHTML = html;
    sel.value = prev;
  }

  function updateToggleButtons() {
    $('toggle-supply-intra').classList.toggle('active', state.supplyType === 'intra');
    $('toggle-supply-inter').classList.toggle('active', state.supplyType === 'inter');
    $('toggle-tax-mode').classList.toggle('active', state.taxInclusive);
    $('toggle-tax-mode').textContent = state.taxInclusive ? 'Incl. GST' : 'Excl. GST';
  }

  function addToCart(product) {
    var existing = null;
    for (var i = 0; i < state.cart.length; i++) {
      if (state.cart[i].product.id === product.id) {
        existing = state.cart[i];
        break;
      }
    }
    var avail = availableStockFor(product);
    var nextQty = existing ? Math.round((existing.qty + 1) * 1000) / 1000 : 1;
    if (!allowNegativeStock()) {
      if (avail <= 0) {
        toast(product.name + ' is out of stock (0 available)', 'warn');
        return false;
      }
      if (nextQty > avail + 1e-6) {
        toast('Only ' + printer.fmtQty(avail) + ' ' + product.unit + ' of ' + product.name + ' in stock', 'warn');
        return false;
      }
    }
    if (existing) {
      existing.qty = nextQty;
    } else {
      state.cart.push({ product: product, qty: 1, line_discount_paise: 0 });
    }
    refreshCartQuote();
    return true;
  }

  function clearCart(keepHoldId) {
    state.cart = [];
    state.discountType = 'none';
    state.discountValue = 0;
    state.lastQuote = null;
    if (!keepHoldId) state.resumedHoldId = null;
    state.editingSaleId = null;
    state.editingInvoiceNo = '';
    state.editingNotes = '';
    state.editingPaymentMethod = 'cash';
    state.editingOriginalQtyByProduct = {};
    state.cartCustomerId = null;
    state.supplyType = 'intra';
    if ($('cart-customer')) $('cart-customer').value = '';
    $('cart-disc-type').value = 'none';
    $('cart-disc-value').value = '0';
    $('cart-disc-value').disabled = true;
    updateToggleButtons();
    renderCartTabs();
    renderCartItems();
    renderQuoteSummary(null);
  }

  function loadHeldIntoCart(held) {
    state.editingSaleId = null;
    state.editingInvoiceNo = '';
    state.editingNotes = '';
    state.editingOriginalQtyByProduct = {};
    var missingCount = 0;
    state.cart = (held.items || []).map(function (it) {
      var prod = state.allProducts.filter(function (p) { return p.id === it.product_id; })[0];
      if (!prod) {
        missingCount += 1;
        return null;
      }
      return { product: prod, qty: it.qty, line_discount_paise: it.line_discount_paise || 0 };
    }).filter(Boolean);
    state.cartCustomerId = held.customer_id || null;
    state.discountType = held.discount_type || 'none';
    state.discountValue = held.discount_value || 0;
    state.supplyType = held.supply_type || 'intra';
    state.resumedHoldId = held.id;
    $('cart-customer').value = state.cartCustomerId ? String(state.cartCustomerId) : '';
    $('cart-disc-type').value = state.discountType;
    $('cart-disc-value').value = String(state.discountValue);
    $('cart-disc-value').disabled = state.discountType === 'none';
    updateToggleButtons();
    renderCartTabs();
    refreshCartQuote();
    if (missingCount > 0) {
      toast(missingCount + ' unavailable/archived item(s) removed from parked bill - please verify cart', 'warn');
    }
  }

  function autoParkCurrentIfNeeded() {
    if (!state.cart.length || state.resumedHoldId || state.editingSaleId) {
      return Promise.resolve();
    }
    return api.holdBill({
      label: 'Auto-parked Bill',
      customer_id: state.cartCustomerId,
      items: cartToInputs(),
      discount_type: state.discountType,
      discount_value: Number(state.discountValue || 0),
      supply_type: state.supplyType,
      notes: ''
    }).then(function (hb) {
      toast('Parked current bill as ' + hb.hold_code, 'ok');
    });
  }

  function renderCartTabs() {
    var strip = $('cart-tabs');
    if (!strip) return;
    var activeNew = !state.resumedHoldId && !state.editingSaleId;
    var html = '<button type="button" class="bill-tab' + (activeNew ? ' active' : '') + '" data-tab-new="1">+ New Bill</button>';
    (state.heldBills || []).forEach(function (hb) {
      var isAct = state.resumedHoldId === hb.id;
      html += '<button type="button" class="bill-tab held' + (isAct ? ' active' : '') + '" data-tab-hold="' + hb.id + '" title="' + esc(hb.label) + '">' +
        '<span>' + esc(hb.hold_code) + ' | ' + money(hb.estimated_total_paise) + '</span>' +
        '<span class="bill-tab-x" data-tab-discard="' + hb.id + '" title="Discard held bill">X</span>' +
      '</button>';
    });
    strip.innerHTML = html;

    var newBtn = strip.querySelector('[data-tab-new]');
    if (newBtn) {
      newBtn.addEventListener('click', function () {
        if (!state.resumedHoldId && !state.editingSaleId) return;
        clearCart(false);
        renderCartTabs();
        toast('Switched to new bill');
      });
    }
    strip.querySelectorAll('[data-tab-hold]').forEach(function (btn) {
      btn.addEventListener('click', function (e) {
        if (e.target && e.target.hasAttribute('data-tab-discard')) return;
        var id = Number(btn.getAttribute('data-tab-hold'));
        if (state.resumedHoldId === id) return;
        var found = (state.heldBills || []).filter(function (x) { return x.id === id; })[0];
        if (!found) return;
        autoParkCurrentIfNeeded().then(function () {
          loadHeldIntoCart(found);
          return refreshHeldTabs();
        }).then(function () {
          toast('Loaded ' + found.hold_code, 'ok');
        }).catch(function (err) { toast(err.message, 'err'); });
      });
    });
    strip.querySelectorAll('[data-tab-discard]').forEach(function (x) {
      x.addEventListener('click', function (e) {
        e.stopPropagation();
        var id = Number(x.getAttribute('data-tab-discard'));
        api.deleteHeldBill(id).then(function () {
          if (state.resumedHoldId === id) clearCart(false);
          return refreshHeldTabs();
        }).then(function () {
          toast('Held bill discarded');
        }).catch(function (err) { toast(err.message, 'err'); });
      });
    });
  }

  function cartToInputs() {
    return state.cart.map(function (c) {
      return {
        product_id: c.product.id,
        qty: c.qty,
        line_discount_paise: c.line_discount_paise || 0
      };
    });
  }

  function refreshCartQuote() {
    renderCartItems();
    if (!state.cart.length) {
      state.lastQuote = null;
      renderQuoteSummary(null);
      return;
    }
    var seq = ++state.quoteSeq;
    api.quote({
      items: cartToInputs(),
      supply_type: state.supplyType,
      discount_type: state.discountType,
      discount_value: Number(state.discountValue || 0),
      tax_inclusive: state.taxInclusive
    }).then(function (q) {
      if (seq !== state.quoteSeq) return;
      state.lastQuote = q;
      renderQuoteSummary(q);
    }).catch(function (err) {
      toast(err.message || 'Quote failed', 'err');
    });
  }

  function renderCartItems() {
    var box = $('cart-items');
    $('cart-item-count').textContent = String(state.cart.length);
    var payBtn = $('btn-cart-pay');
    var showPreview = !(state.settings && state.settings.show_bill_preview === false);
    payBtn.disabled = state.cart.length === 0;
    if (state.editingSaleId) {
      payBtn.textContent = showPreview ? 'Preview & Save (F8)' : 'Save Bill (F8)';
    } else {
      payBtn.textContent = showPreview ? 'Preview & Pay (F8)' : 'Pay & Bill (F8)';
    }

    var badge = $('cart-resumed-badge');
    if (state.editingSaleId) {
      badge.textContent = 'Editing ' + state.editingInvoiceNo;
      badge.classList.remove('hidden');
    } else if (state.resumedHoldId) {
      badge.textContent = 'Held Tab';
      badge.classList.remove('hidden');
    } else {
      badge.classList.add('hidden');
    }

    if (!state.cart.length) {
      box.innerHTML = '<div class="cart-empty">Click any product card or scan a barcode to add items to the bill.</div>';
      return;
    }
    box.innerHTML = state.cart.map(function (line, idx) {
      var p = line.product;
      var raw = Math.round(p.price_paise * line.qty) - (line.line_discount_paise || 0);
      return (
        '<div class="cart-line">' +
          '<div class="cart-line-top">' +
            '<div>' +
              '<div class="cart-line-name">' + esc(p.name) + '</div>' +
              '<div class="cart-line-meta">' + money(p.price_paise) + ' / ' + esc(p.unit) + ' | GST ' + printer.fmtPct(p.gst_rate_bps) + '</div>' +
            '</div>' +
            '<div class="cart-line-total">' + money(Math.max(0, raw)) + '</div>' +
          '</div>' +
          '<div class="cart-line-ctrl">' +
            '<div class="qty-stepper">' +
              '<button type="button" data-qdec="' + idx + '">-</button>' +
              '<input type="number" step="0.1" min="0.1" value="' + printer.fmtQty(line.qty) + '" data-qinp="' + idx + '" aria-label="Quantity" />' +
              '<button type="button" data-qinc="' + idx + '">+</button>' +
            '</div>' +
            '<span class="disc-inline">Disc Rs. <input type="number" min="0" step="1" value="' + ((line.line_discount_paise || 0) / 100) + '" data-ldisc="' + idx + '" aria-label="Line discount in rupees" /></span>' +
            '<button type="button" class="btn btn-ghost btn-sm" style="color:var(--danger);padding:3px 6px;" data-qdel="' + idx + '" title="Remove item">X</button>' +
          '</div>' +
        '</div>'
      );
    }).join('');
  }

  function renderQuoteSummary(q) {
    if (!q) {
      $('sum-subtotal').textContent = money(0);
      $('sum-discount').textContent = '-' + money(0);
      $('sum-taxable').textContent = money(0);
      $('sum-cgst').textContent = money(0);
      $('sum-sgst').textContent = money(0);
      $('sum-igst').textContent = money(0);
      $('sum-round').textContent = money(0);
      $('sum-grand').textContent = money(0);
      $('sum-cgst-row').classList.toggle('hidden', state.supplyType === 'inter');
      $('sum-sgst-row').classList.toggle('hidden', state.supplyType === 'inter');
      $('sum-igst-row').classList.toggle('hidden', state.supplyType !== 'inter');
      return;
    }
    $('sum-subtotal').textContent = money(q.subtotal_paise);
    $('sum-discount').textContent = '-' + money(q.discount_paise);
    $('sum-disc-row').classList.toggle('hidden', q.discount_paise <= 0);
    $('sum-taxable').textContent = money(q.taxable_paise);
    $('sum-cgst').textContent = money(q.cgst_paise);
    $('sum-sgst').textContent = money(q.sgst_paise);
    $('sum-igst').textContent = money(q.igst_paise);
    $('sum-cgst-row').classList.toggle('hidden', q.supply_type === 'inter');
    $('sum-sgst-row').classList.toggle('hidden', q.supply_type === 'inter');
    $('sum-igst-row').classList.toggle('hidden', q.supply_type !== 'inter');
    $('sum-round').textContent = (q.round_off_paise > 0 ? '+' : '') + money(q.round_off_paise);
    $('sum-round-row').classList.toggle('hidden', q.round_off_paise === 0);
    $('sum-grand').textContent = money(q.grand_total_paise);
  }

  // ---------------------------------------------------------------------------
  // Hold Bill & Checkout Modals
  // ---------------------------------------------------------------------------

  function openHoldModal() {
    if (!state.cart.length) return toast('Add items before holding a bill', 'warn');
    openModal(
      '<div class="modal-head"><h3>Hold / Park Bill</h3><button type="button" class="btn btn-ghost btn-sm" data-close-modal>X</button></div>' +
      '<div class="modal-body">' +
        '<div class="field" style="margin-bottom:12px;"><label for="hold-label">Label (e.g. Customer Name / Counter)</label><input id="hold-label" class="input" placeholder="Waiting for UPI / Counter 1" /></div>' +
        '<div class="field"><label for="hold-notes">Notes (optional)</label><textarea id="hold-notes" class="textarea" placeholder="Add a quick reminder..."></textarea></div>' +
      '</div>' +
      '<div class="modal-foot">' +
        '<button type="button" class="btn" data-close-modal>Cancel</button>' +
        '<button type="button" class="btn btn-amber" id="confirm-hold-btn">Park This Bill</button>' +
      '</div>'
    );
    setTimeout(function () { $('hold-label').focus(); }, 40);
    $('confirm-hold-btn').addEventListener('click', function () {
      api.holdBill({
        label: $('hold-label').value,
        customer_id: state.cartCustomerId,
        items: cartToInputs(),
        discount_type: state.discountType,
        discount_value: Number(state.discountValue || 0),
        supply_type: state.supplyType,
        notes: $('hold-notes').value
      }).then(function (hb) {
        closeModal();
        clearCart(false);
        refreshHeldTabs();
        toast('Bill parked as ' + hb.hold_code + ' (tab added above)', 'ok');
      }).catch(function (err) {
        toast(err.message, 'err');
      });
    });
  }

  function openCheckoutModal() {
    if (!state.cart.length || !state.lastQuote) return;
    var quote = state.lastQuote;
    var customer = state.cartCustomerId
      ? state.customers.filter(function (x) { return x.id === state.cartCustomerId; })[0]
      : null;
    var paper = (state.settings && state.settings.default_paper_size) || '80mm';
    var isEdit = Boolean(state.editingSaleId);
    var showPreview = !(state.settings && state.settings.show_bill_preview === false);

    // STEP 1: Printable Bill Preview FIRST (before payment)
    function showPreviewStep() {
      openModal(
        '<div class="modal-head">' +
          '<h3>' + (isEdit ? ('Step 1/2: Preview Edited Bill ' + esc(state.editingInvoiceNo)) : 'Step 1/2: Bill Preview (Before Payment)') + '</h3>' +
          '<div class="toolbar">' +
            '<button type="button" class="btn btn-sm' + (paper === '58mm' ? ' btn-primary' : '') + '" data-dp="58mm">58mm</button>' +
            '<button type="button" class="btn btn-sm' + (paper === '80mm' ? ' btn-primary' : '') + '" data-dp="80mm">80mm</button>' +
            '<button type="button" class="btn btn-sm' + (paper === 'a4' ? ' btn-primary' : '') + '" data-dp="a4">A4</button>' +
            '<button type="button" class="btn btn-ghost btn-sm" data-close-modal>X</button>' +
          '</div>' +
        '</div>' +
        '<div class="modal-body">' +
          '<div id="draft-receipt-stage" class="receipt-preview-stage" style="align-items:flex-start;">' +
            printer.renderDraftReceipt(quote, state.settings, customer, state.user && state.user.display_name, paper) +
          '</div>' +
        '</div>' +
        '<div class="modal-foot">' +
          '<button type="button" class="btn" data-close-modal>Edit Cart</button>' +
          '<button type="button" class="btn" id="btn-print-draft">Print Draft</button>' +
          '<button type="button" class="btn btn-primary btn-lg" id="btn-proceed-pay">' + (isEdit ? 'Proceed to Save & Pay ->' : 'Proceed to Payment ->') + '</button>' +
        '</div>',
        true
      );

      document.querySelectorAll('[data-dp]').forEach(function (b) {
        b.addEventListener('click', function () {
          paper = b.getAttribute('data-dp');
          document.querySelectorAll('[data-dp]').forEach(function (x) {
            x.classList.toggle('btn-primary', x === b);
          });
          $('draft-receipt-stage').innerHTML = printer.renderDraftReceipt(
            quote,
            state.settings,
            customer,
            state.user && state.user.display_name,
            paper
          );
        });
      });

      $('btn-print-draft').addEventListener('click', function () {
        printer.printDraftReceipt(quote, state.settings, customer, state.user && state.user.display_name, paper);
      });

      $('btn-proceed-pay').addEventListener('click', showPaymentStep);
    }

    // STEP 2: Payment Collection & Final Invoice
    function showPaymentStep() {
      var total = quote.grand_total_paise;
      var totalRupees = (total / 100).toFixed(2);
      var method = isEdit ? (state.editingPaymentMethod || 'cash') : 'cash';
      var payTitle = showPreview
        ? (isEdit ? ('Step 2/2: Save Changes - ' + esc(state.editingInvoiceNo)) : 'Step 2/2: Complete Payment')
        : (isEdit ? ('Save Changes - ' + esc(state.editingInvoiceNo)) : 'Complete Payment');

      openModal(
        '<div class="modal-head">' +
          '<h3>' + payTitle + '</h3>' +
          '<button type="button" class="btn btn-ghost btn-sm" data-close-modal>X</button>' +
        '</div>' +
        '<div class="modal-body">' +
          '<div class="checkout-total-banner">' +
            '<div><div class="small muted">Amount Payable (' + state.cart.length + ' items)</div><div class="small">GST: ' + money(quote.total_tax_paise) + '</div></div>' +
            '<div class="amt">' + money(total) + '</div>' +
          '</div>' +
          '<div class="pay-method-tabs">' +
            '<button type="button" class="pay-tab' + (method === 'cash' ? ' active' : '') + '" data-pm="cash">Cash</button>' +
            '<button type="button" class="pay-tab' + (method === 'upi' ? ' active' : '') + '" data-pm="upi">UPI</button>' +
            '<button type="button" class="pay-tab' + (method === 'card' ? ' active' : '') + '" data-pm="card">Card</button>' +
            '<button type="button" class="pay-tab' + (method === 'split' ? ' active' : '') + '" data-pm="split">Split</button>' +
          '</div>' +
          '<div id="pm-cash-pane"' + (method !== 'cash' ? ' class="hidden"' : '') + '>' +
            '<div class="field"><label for="chk-tendered">Cash Tendered (Rs.)</label><input id="chk-tendered" class="input tabular" type="number" step="1" min="0" value="' + totalRupees + '" style="font-size:17px;font-weight:700;" /></div>' +
            '<div class="quick-cash">' +
              '<button type="button" class="btn btn-sm" data-qc="' + totalRupees + '">Exact</button>' +
              '<button type="button" class="btn btn-sm" data-qc="100">Rs. 100</button>' +
              '<button type="button" class="btn btn-sm" data-qc="200">Rs. 200</button>' +
              '<button type="button" class="btn btn-sm" data-qc="500">Rs. 500</button>' +
              '<button type="button" class="btn btn-sm" data-qc="1000">Rs. 1,000</button>' +
              '<button type="button" class="btn btn-sm" data-qc="2000">Rs. 2,000</button>' +
            '</div>' +
            '<div id="chk-change-box" class="change-box"><span>Change to Return</span><span id="chk-change-val">' + money(0) + '</span></div>' +
          '</div>' +
          '<div id="pm-upi-pane"' + (method !== 'upi' ? ' class="hidden"' : '') + ' style="padding:10px 12px;background:var(--info-soft);border-radius:var(--radius-sm);font-size:13px;">' +
            'Collect <strong>' + money(total) + '</strong> via UPI to <strong>' + esc((state.settings && state.settings.upi_id) || 'your store UPI') + '</strong> and confirm.' +
          '</div>' +
          '<div id="pm-card-pane"' + (method !== 'card' ? ' class="hidden"' : '') + ' style="padding:10px 12px;background:var(--surface-alt);border:1px solid var(--border);border-radius:var(--radius-sm);font-size:13px;">' +
            'Swipe/tap card for <strong>' + money(total) + '</strong> on EDC terminal and confirm.' +
          '</div>' +
          '<div id="pm-split-pane"' + (method !== 'split' ? ' class="hidden"' : '') + '>' +
            '<div class="form-grid">' +
              '<div class="field"><label>Cash (Rs.)</label><input id="sp-cash" class="input tabular" type="number" min="0" step="0.01" value="' + totalRupees + '" /></div>' +
              '<div class="field"><label>UPI (Rs.)</label><input id="sp-upi" class="input tabular" type="number" min="0" step="0.01" value="0" /></div>' +
              '<div class="field"><label>Card (Rs.)</label><input id="sp-card" class="input tabular" type="number" min="0" step="0.01" value="0" /></div>' +
              '<div class="field" style="justify-content:center;"><div class="small muted">Remaining</div><strong id="sp-rem" class="tabular">Rs. 0.00</strong></div>' +
            '</div>' +
          '</div>' +
          '<div class="form-grid" style="margin-top:12px;">' +
            '<div class="field"><label for="chk-paper">Receipt Format</label>' +
              '<select id="chk-paper" class="select">' +
                '<option value="80mm"' + (paper === '80mm' ? ' selected' : '') + '>80mm Thermal</option>' +
                '<option value="58mm"' + (paper === '58mm' ? ' selected' : '') + '>58mm Thermal</option>' +
                '<option value="a4"' + (paper === 'a4' ? ' selected' : '') + '>A4 GST Invoice</option>' +
              '</select>' +
            '</div>' +
            '<div class="field"><label for="chk-notes">Bill Note (optional)</label><input id="chk-notes" class="input" value="' + esc(isEdit ? state.editingNotes : '') + '" placeholder="e.g. Home delivery" /></div>' +
          '</div>' +
        '</div>' +
        '<div class="modal-foot">' +
          '<button type="button" class="btn" id="btn-back-preview">' + (showPreview ? '<- Back to Preview' : 'Preview Bill') + '</button>' +
          '<button type="button" class="btn btn-primary btn-lg" id="confirm-pay-btn">' + (isEdit ? 'Save Updated Bill' : 'Complete Sale & View Receipt') + '</button>' +
        '</div>'
      );

      function updateCashChange() {
        var tend = Math.round(Number($('chk-tendered').value || 0) * 100);
        var diff = tend - total;
        var box = $('chk-change-box');
        if (diff >= 0) {
          box.classList.remove('short');
          box.firstElementChild.textContent = 'Change to Return';
          $('chk-change-val').textContent = money(diff);
        } else {
          box.classList.add('short');
          box.firstElementChild.textContent = 'Amount Short';
          $('chk-change-val').textContent = money(-diff);
        }
      }

      function updateSplitRem() {
        var c = Math.round(Number($('sp-cash').value || 0) * 100);
        var u = Math.round(Number($('sp-upi').value || 0) * 100);
        var k = Math.round(Number($('sp-card').value || 0) * 100);
        var rem = total - (c + u + k);
        $('sp-rem').textContent = money(rem);
        $('sp-rem').style.color = rem === 0 ? 'var(--accent-ink)' : 'var(--danger)';
      }

      document.querySelectorAll('.pay-tab').forEach(function (tab) {
        tab.addEventListener('click', function () {
          method = tab.getAttribute('data-pm');
          document.querySelectorAll('.pay-tab').forEach(function (t) { t.classList.toggle('active', t === tab); });
          $('pm-cash-pane').classList.toggle('hidden', method !== 'cash');
          $('pm-upi-pane').classList.toggle('hidden', method !== 'upi');
          $('pm-card-pane').classList.toggle('hidden', method !== 'card');
          $('pm-split-pane').classList.toggle('hidden', method !== 'split');
        });
      });

      document.querySelectorAll('[data-qc]').forEach(function (b) {
        b.addEventListener('click', function () {
          $('chk-tendered').value = b.getAttribute('data-qc');
          updateCashChange();
        });
      });

      $('chk-tendered').addEventListener('input', updateCashChange);
      ['sp-cash', 'sp-upi', 'sp-card'].forEach(function (id) {
        $(id).addEventListener('input', updateSplitRem);
      });
      $('btn-back-preview').addEventListener('click', function () {
        paper = $('chk-paper').value;
        showPreviewStep();
      });

      $('confirm-pay-btn').addEventListener('click', function () {
        var selectedPaper = $('chk-paper').value;
        var basePayload = {
          items: cartToInputs(),
          customer_id: state.cartCustomerId,
          supply_type: state.supplyType,
          discount_type: state.discountType,
          discount_value: Number(state.discountValue || 0),
          tax_inclusive: state.taxInclusive,
          payment_method: method,
          cash_paise: method === 'split' ? Math.round(Number($('sp-cash').value || 0) * 100) : 0,
          upi_paise: method === 'split' ? Math.round(Number($('sp-upi').value || 0) * 100) : 0,
          card_paise: method === 'split' ? Math.round(Number($('sp-card').value || 0) * 100) : 0,
          tendered_paise: method === 'cash' ? Math.round(Number($('chk-tendered').value || 0) * 100) : total,
          notes: $('chk-notes').value || ''
        };
        $('confirm-pay-btn').disabled = true;
        var reqPromise = isEdit
          ? api.updateSale(Object.assign({ id: state.editingSaleId }, basePayload))
          : api.checkout(Object.assign({ held_bill_id: state.resumedHoldId }, basePayload));

        reqPromise.then(function (sale) {
          clearCart(false);
          loadCoreData();
          openReceiptModal(sale, selectedPaper);
          toast((isEdit ? 'Updated invoice ' : 'Saved invoice ') + sale.invoice_no, 'ok');
        }).catch(function (err) {
          $('confirm-pay-btn').disabled = false;
          toast(err.message, 'err');
        });
      });
    }

    if (showPreview) showPreviewStep();
    else showPaymentStep();
  }

  function openReceiptModal(sale, initialPaper) {
    var paper = initialPaper || (state.settings && state.settings.default_paper_size) || '80mm';
    openModal(
      '<div class="modal-head">' +
        '<h3>Invoice ' + esc(sale.invoice_no) + '</h3>' +
        '<div class="toolbar">' +
          '<button type="button" class="btn btn-sm' + (paper === '58mm' ? ' btn-primary' : '') + '" data-rp="58mm">58mm</button>' +
          '<button type="button" class="btn btn-sm' + (paper === '80mm' ? ' btn-primary' : '') + '" data-rp="80mm">80mm</button>' +
          '<button type="button" class="btn btn-sm' + (paper === 'a4' ? ' btn-primary' : '') + '" data-rp="a4">A4</button>' +
          '<button type="button" class="btn btn-ghost btn-sm" data-close-modal>X</button>' +
        '</div>' +
      '</div>' +
      '<div class="modal-body">' +
        '<div id="receipt-stage" class="receipt-preview-stage">' + printer.renderReceipt(sale, state.settings, paper) + '</div>' +
      '</div>' +
      '<div class="modal-foot">' +
        '<button type="button" class="btn" data-close-modal>Close</button>' +
        '<button type="button" class="btn btn-primary" id="btn-print-now">Print Invoice</button>' +
      '</div>',
      true
    );
    document.querySelectorAll('[data-rp]').forEach(function (b) {
      b.addEventListener('click', function () {
        paper = b.getAttribute('data-rp');
        document.querySelectorAll('[data-rp]').forEach(function (x) {
          x.classList.toggle('btn-primary', x === b);
        });
        $('receipt-stage').innerHTML = printer.renderReceipt(sale, state.settings, paper);
      });
    });
    $('btn-print-now').addEventListener('click', function () {
      printer.printReceipt(sale, state.settings, paper);
    });
  }

  // ---------------------------------------------------------------------------
  // Held Bills View
  // ---------------------------------------------------------------------------

  function loadHeldBills() {
    api.listHeldBills().then(function (bills) {
      var wrap = $('held-bills-list');
      if (!bills.length) {
        wrap.innerHTML = '<div class="card muted">No parked bills right now. Use <strong>Hold F4</strong> on the Billing screen to pause a cart.</div>';
        return;
      }
      wrap.innerHTML = bills.map(function (b) {
        return (
          '<div class="held-card">' +
            '<div style="display:flex;justify-content:space-between;align-items:center;">' +
              '<strong>' + esc(b.hold_code) + ' | ' + esc(b.label) + '</strong>' +
              '<span class="badge badge-amber">' + b.item_count + ' items</span>' +
            '</div>' +
            '<div class="small muted">' + esc(b.customer_name) + ' | ' + esc(b.created_at) + '</div>' +
            (b.notes ? '<div class="small">' + esc(b.notes) + '</div>' : '') +
            '<div style="display:flex;justify-content:space-between;align-items:center;margin-top:4px;">' +
              '<strong style="font-size:17px;" class="tabular">' + money(b.estimated_total_paise) + '</strong>' +
              '<div class="toolbar">' +
                '<button type="button" class="btn btn-sm" style="color:var(--danger);" data-del-hold="' + b.id + '">Discard</button>' +
                '<button type="button" class="btn btn-primary btn-sm" data-resume-hold="' + b.id + '">Resume</button>' +
              '</div>' +
            '</div>' +
          '</div>'
        );
      }).join('');

      wrap.querySelectorAll('[data-del-hold]').forEach(function (btn) {
        btn.addEventListener('click', function () {
          api.deleteHeldBill(Number(btn.getAttribute('data-del-hold'))).then(function () {
            loadHeldBills();
            refreshBadges();
            toast('Held bill discarded');
          });
        });
      });

      wrap.querySelectorAll('[data-resume-hold]').forEach(function (btn) {
        btn.addEventListener('click', function () {
          var id = Number(btn.getAttribute('data-resume-hold'));
          var found = bills.filter(function (x) { return x.id === id; })[0];
          if (!found) return;
          loadHeldIntoCart(found);
          switchView('pos');
          toast('Resumed ' + found.hold_code, 'ok');
        });
      });
    });
  }

  // ---------------------------------------------------------------------------
  // Invoices View
  // ---------------------------------------------------------------------------

  function loadInvoices() {
    api.listSales({
      search: $('inv-search').value,
      from: $('inv-from').value,
      to: $('inv-to').value,
      limit: 150
    }).then(function (rows) {
      var tb = $('invoices-tbody');
      if (!rows.length) {
        tb.innerHTML = '<tr><td colspan="9" class="text-center muted" style="padding:26px;">No invoices found for the selected filter.</td></tr>';
        return;
      }
      tb.innerHTML = rows.map(function (s) {
        var stBadge = s.status === 'refunded'
          ? '<span class="badge badge-red">Refunded</span>'
          : '<span class="badge badge-green">Paid</span>';
        return (
          '<tr>' +
            '<td class="mono" style="white-space:nowrap;"><strong>' + esc(s.invoice_no) + '</strong></td>' +
            '<td class="small" style="white-space:nowrap;">' + esc(s.created_at) + '</td>' +
            '<td>' + esc(s.customer_name) + '</td>' +
            '<td>' + esc(s.cashier_name) + '</td>' +
            '<td><span class="badge badge-blue">' + esc(s.payment_method.toUpperCase()) + '</span></td>' +
            '<td class="text-right tabular">' + money(s.total_tax_paise) + '</td>' +
            '<td class="text-right tabular"><strong>' + money(s.grand_total_paise) + '</strong></td>' +
            '<td>' + stBadge + '</td>' +
            '<td class="text-right" style="white-space:nowrap;">' +
              '<span style="display:inline-flex;gap:5px;">' +
              '<button type="button" class="btn btn-sm" data-view-sale="' + s.id + '">Receipt</button>' +
              (s.editable
                ? '<button type="button" class="btn btn-sm" data-edit-sale="' + s.id + '">Edit</button>'
                : '') +
              (isAdmin() && s.status !== 'refunded'
                ? '<button type="button" class="btn btn-sm" style="color:var(--danger);" data-refund-sale="' + s.id + '" data-inv-no="' + esc(s.invoice_no) + '">Refund</button>'
                : '') +
              (isAdmin() && s.status === 'refunded'
                ? (s.repurchased_invoice_no
                    ? '<span class="badge badge-blue" title="Already repurchased">Repurchased ' + esc(s.repurchased_invoice_no) + '</span>'
                    : '<button type="button" class="btn btn-sm btn-primary" data-repurchase-sale="' + s.id + '">Repurchase</button>')
                : '') +
              '</span>' +
            '</td>' +
          '</tr>'
        );
      }).join('');

      tb.querySelectorAll('[data-view-sale]').forEach(function (b) {
        b.addEventListener('click', function () {
          api.getSale(Number(b.getAttribute('data-view-sale'))).then(function (sale) {
            openReceiptModal(sale);
          }).catch(function (err) { toast(err.message, 'err'); });
        });
      });

      tb.querySelectorAll('[data-edit-sale]').forEach(function (b) {
        b.addEventListener('click', function () {
          api.getSale(Number(b.getAttribute('data-edit-sale'))).then(function (sale) {
            state.resumedHoldId = null;
            state.editingSaleId = sale.id;
            state.editingInvoiceNo = sale.invoice_no;
            state.editingNotes = sale.notes || '';
            state.editingPaymentMethod = sale.payment_method || 'cash';
            state.editingOriginalQtyByProduct = {};
            (sale.items || []).forEach(function (it) {
              if (it.product_id) {
                state.editingOriginalQtyByProduct[it.product_id] =
                  (state.editingOriginalQtyByProduct[it.product_id] || 0) + (Number(it.qty) || 0);
              }
            });
            state.cartCustomerId = sale.customer_id || null;
            state.supplyType = sale.supply_type || 'intra';
            state.taxInclusive = Boolean(sale.tax_inclusive);
            state.discountType = sale.discount_type || 'none';
            state.discountValue = sale.discount_value || 0;
            state.cart = (sale.items || []).map(function (it) {
              var prod = state.allProducts.filter(function (p) { return p.id === it.product_id; })[0];
              return prod ? { product: prod, qty: it.qty, line_discount_paise: 0 } : null;
            }).filter(Boolean);
            $('cart-customer').value = state.cartCustomerId ? String(state.cartCustomerId) : '';
            $('cart-disc-type').value = state.discountType;
            $('cart-disc-value').value = String(state.discountValue);
            $('cart-disc-value').disabled = state.discountType === 'none';
            updateToggleButtons();
            renderCartTabs();
            switchView('pos');
            refreshCartQuote();
            toast('Editing ' + sale.invoice_no + ' (cashier edit window: 1 hr)', 'ok');
          }).catch(function (err) { toast(err.message, 'err'); });
        });
      });

      tb.querySelectorAll('[data-refund-sale]').forEach(function (b) {
        b.addEventListener('click', function () {
          var id = Number(b.getAttribute('data-refund-sale'));
          var no = b.getAttribute('data-inv-no');
          var needPw = !(state.settings && state.settings.require_refund_password === false);
          openModal(
            '<div class="modal-head"><h3>Refund ' + esc(no) + '</h3><button type="button" class="btn btn-ghost btn-sm" data-close-modal>X</button></div>' +
            '<div class="modal-body">' +
              '<p class="small">This marks the invoice as <strong>Refunded</strong>, restores sold quantities back to inventory, and deducts loyalty points.</p>' +
              '<div class="field" style="margin-bottom:10px;"><label for="ref-reason">Reason</label><input id="ref-reason" class="input" placeholder="e.g. Damaged item returned" /></div>' +
              (needPw
                ? '<div class="field"><label for="ref-password">Administrator Password *</label><input id="ref-password" class="input" type="password" autocomplete="off" data-lpignore="true" placeholder="Enter your admin password to confirm" /></div>'
                : '') +
            '</div>' +
            '<div class="modal-foot">' +
              '<button type="button" class="btn" data-close-modal>Cancel</button>' +
              '<button type="button" class="btn btn-danger" id="btn-confirm-refund">Confirm Refund</button>' +
            '</div>'
          );
          if (needPw) {
            setTimeout(function () { if ($('ref-password')) $('ref-password').focus(); }, 40);
          }
          $('btn-confirm-refund').addEventListener('click', function () {
            var pw = needPw ? ($('ref-password').value || '') : '';
            if (needPw && !pw) {
              return toast('Administrator password is required to refund', 'warn');
            }
            var refBtn = $('btn-confirm-refund');
            refBtn.disabled = true;
            api.refundSale(id, $('ref-reason').value, pw).then(function () {
              closeModal();
              loadInvoices();
              loadCoreData();
              toast('Invoice ' + no + ' refunded & stock restored', 'ok');
            }).catch(function (err) {
              refBtn.disabled = false;
              toast(err.message, 'err');
            });
          });
        });
      });

      tb.querySelectorAll('[data-repurchase-sale]').forEach(function (b) {
        b.addEventListener('click', function () {
          var id = Number(b.getAttribute('data-repurchase-sale'));
          api.getSale(id).then(function (sale) {
            openRepurchaseModal(sale);
          }).catch(function (err) { toast(err.message, 'err'); });
        });
      });
    });
  }

  function openRepurchaseModal(sale) {
    var total = sale.grand_total_paise;
    var totalRupees = (total / 100).toFixed(2);
    var method = 'cash';
    openModal(
      '<div class="modal-head"><h3>Repurchase Refunded ' + esc(sale.invoice_no) + '</h3><button type="button" class="btn btn-ghost btn-sm" data-close-modal>X</button></div>' +
      '<div class="modal-body">' +
        '<p class="small muted" style="margin-top:0;">Creates a new sequential invoice linked to <strong>' + esc(sale.invoice_no) + '</strong>, re-deducts stock, and keeps the original bill marked Refunded for audit history.</p>' +
        '<div class="checkout-total-banner">' +
          '<div><div class="small muted">' + esc(sale.customer_name) + ' (' + (sale.items || []).length + ' items)</div><div class="small">GST: ' + money(sale.total_tax_paise) + '</div></div>' +
          '<div class="amt">' + money(total) + '</div>' +
        '</div>' +
        '<div class="pay-method-tabs">' +
          '<button type="button" class="pay-tab active" data-rpm="cash">Cash</button>' +
          '<button type="button" class="pay-tab" data-rpm="upi">UPI</button>' +
          '<button type="button" class="pay-tab" data-rpm="card">Card</button>' +
          '<button type="button" class="pay-tab" data-rpm="split">Split</button>' +
        '</div>' +
        '<div id="rpm-cash-pane">' +
          '<div class="field"><label for="rpm-tendered">Cash Tendered (Rs.)</label><input id="rpm-tendered" class="input tabular" type="number" step="1" min="0" value="' + totalRupees + '" style="font-size:16px;font-weight:700;" /></div>' +
          '<div id="rpm-change-box" class="change-box"><span>Change to Return</span><span id="rpm-change-val">' + money(0) + '</span></div>' +
        '</div>' +
        '<div id="rpm-split-pane" class="hidden">' +
          '<div class="form-grid">' +
            '<div class="field"><label>Cash (Rs.)</label><input id="rsp-cash" class="input tabular" type="number" min="0" step="0.01" value="' + totalRupees + '" /></div>' +
            '<div class="field"><label>UPI (Rs.)</label><input id="rsp-upi" class="input tabular" type="number" min="0" step="0.01" value="0" /></div>' +
            '<div class="field"><label>Card (Rs.)</label><input id="rsp-card" class="input tabular" type="number" min="0" step="0.01" value="0" /></div>' +
            '<div class="field" style="justify-content:center;"><div class="small muted">Remaining</div><strong id="rsp-rem" class="tabular">Rs. 0.00</strong></div>' +
          '</div>' +
        '</div>' +
        '<div class="field" style="margin-top:10px;"><label for="rpm-notes">Note (optional)</label><input id="rpm-notes" class="input" placeholder="e.g. Customer repurchased same items" /></div>' +
      '</div>' +
      '<div class="modal-foot">' +
        '<button type="button" class="btn" data-close-modal>Cancel</button>' +
        '<button type="button" class="btn btn-primary" id="btn-confirm-repurchase">Confirm Repurchase</button>' +
      '</div>'
    );
    function updateRepChange() {
      var tend = Math.round(Number($('rpm-tendered').value || 0) * 100);
      var diff = tend - total;
      var box = $('rpm-change-box');
      if (diff >= 0) {
        box.classList.remove('short');
        box.firstElementChild.textContent = 'Change to Return';
        $('rpm-change-val').textContent = money(diff);
      } else {
        box.classList.add('short');
        box.firstElementChild.textContent = 'Amount Short';
        $('rpm-change-val').textContent = money(-diff);
      }
    }
    function updateRepSplitRem() {
      var c = Math.round(Number($('rsp-cash').value || 0) * 100);
      var u = Math.round(Number($('rsp-upi').value || 0) * 100);
      var k = Math.round(Number($('rsp-card').value || 0) * 100);
      var rem = total - (c + u + k);
      $('rsp-rem').textContent = money(rem);
      $('rsp-rem').style.color = rem === 0 ? 'var(--accent-ink)' : 'var(--danger)';
    }
    $('rpm-tendered').addEventListener('input', updateRepChange);
    ['rsp-cash', 'rsp-upi', 'rsp-card'].forEach(function (sid) {
      $(sid).addEventListener('input', updateRepSplitRem);
    });
    document.querySelectorAll('[data-rpm]').forEach(function (tab) {
      tab.addEventListener('click', function () {
        method = tab.getAttribute('data-rpm');
        document.querySelectorAll('[data-rpm]').forEach(function (t) { t.classList.toggle('active', t === tab); });
        $('rpm-cash-pane').classList.toggle('hidden', method !== 'cash');
        $('rpm-split-pane').classList.toggle('hidden', method !== 'split');
      });
    });
    $('btn-confirm-repurchase').addEventListener('click', function () {
      $('btn-confirm-repurchase').disabled = true;
      api.repurchaseSale({
        id: sale.id,
        payment_method: method,
        cash_paise: method === 'split' ? Math.round(Number($('rsp-cash').value || 0) * 100) : 0,
        upi_paise: method === 'split' ? Math.round(Number($('rsp-upi').value || 0) * 100) : 0,
        card_paise: method === 'split' ? Math.round(Number($('rsp-card').value || 0) * 100) : 0,
        tendered_paise: method === 'cash' ? Math.round(Number($('rpm-tendered').value || 0) * 100) : total,
        notes: $('rpm-notes').value || ''
      }).then(function (newSale) {
        closeModal();
        loadInvoices();
        loadCoreData();
        openReceiptModal(newSale);
        toast('Created repurchase invoice ' + newSale.invoice_no, 'ok');
      }).catch(function (err) {
        $('btn-confirm-repurchase').disabled = false;
        toast(err.message, 'err');
      });
    });
  }

  // ---------------------------------------------------------------------------
  // Inventory View
  // ---------------------------------------------------------------------------

  function loadInventory() {
    var catSel = $('prod-cat-filter');
    var prevCat = catSel.value;
    catSel.innerHTML = '<option value="">All Categories</option>' +
      state.categories.map(function (c) { return '<option value="' + esc(c) + '">' + esc(c) + '</option>'; }).join('');
    catSel.value = prevCat;

    var isMoves = state.invTab === 'movements';
    $('inv-toolbar-search').classList.toggle('hidden', isMoves);
    $('inv-products-wrap').classList.toggle('hidden', isMoves);
    $('inv-movements-wrap').classList.toggle('hidden', !isMoves);

    if (isMoves) {
      api.listStockMovements(150).then(function (rows) {
        var tb = $('movements-tbody');
        if (!rows.length) {
          tb.innerHTML = '<tr><td colspan="7" class="text-center muted" style="padding:24px;">No stock movements recorded yet.</td></tr>';
          return;
        }
        tb.innerHTML = rows.map(function (m) {
          var cls = m.delta_qty > 0 ? 'badge-green' : (m.delta_qty < 0 ? 'badge-red' : 'badge-gray');
          return (
            '<tr>' +
              '<td class="small">' + esc(m.created_at) + '</td>' +
              '<td class="mono">' + esc(m.sku) + '</td>' +
              '<td>' + esc(m.product_name) + '</td>' +
              '<td class="text-right"><span class="badge ' + cls + '">' + (m.delta_qty > 0 ? '+' : '') + printer.fmtQty(m.delta_qty) + '</span></td>' +
              '<td>' + esc(m.reason) + '</td>' +
              '<td class="mono small">' + esc(m.ref_no || '-') + '</td>' +
              '<td>' + esc(m.user_name) + '</td>' +
            '</tr>'
          );
        }).join('');
      });
      return;
    }

    api.listProducts({
      search: $('prod-search').value,
      category: $('prod-cat-filter').value,
      low_stock: state.invTab === 'low'
    }).then(function (rows) {
      var tb = $('inventory-tbody');
      if (!rows.length) {
        tb.innerHTML = '<tr><td colspan="9" class="text-center muted" style="padding:24px;">No products match this view.</td></tr>';
        return;
      }
      tb.innerHTML = rows.map(function (p) {
        var st = p.stock_qty <= 0
          ? '<span class="badge badge-red">Out of Stock</span>'
          : (p.stock_qty <= p.low_stock_threshold
            ? '<span class="badge badge-amber">Low Stock</span>'
            : '<span class="badge badge-green">In Stock</span>');
        return (
          '<tr>' +
            '<td class="mono"><strong>' + esc(p.sku) + '</strong></td>' +
            '<td><strong>' + esc(p.name) + '</strong>' + (p.barcode ? '<div class="small muted mono">' + esc(p.barcode) + '</div>' : '') + '</td>' +
            '<td>' + esc(p.category) + '</td>' +
            '<td class="mono small">' + esc(p.hsn_code || '-') + '</td>' +
            '<td class="text-right tabular">' + money(p.price_paise) + '</td>' +
            '<td class="text-right tabular">' + printer.fmtPct(p.gst_rate_bps) + '</td>' +
            '<td class="text-right tabular"><strong>' + printer.fmtQty(p.stock_qty) + '</strong> <span class="muted small">' + esc(p.unit) + '</span></td>' +
            '<td>' + st + '</td>' +
            (isAdmin()
              ? '<td class="text-right">' +
                  '<button type="button" class="btn btn-sm" data-adj-prod="' + p.id + '">Stock</button> ' +
                  '<button type="button" class="btn btn-sm" data-edit-prod="' + p.id + '">Edit</button>' +
                '</td>'
              : '') +
          '</tr>'
        );
      }).join('');

      tb.querySelectorAll('[data-edit-prod]').forEach(function (b) {
        b.addEventListener('click', function () {
          var id = Number(b.getAttribute('data-edit-prod'));
          var p = rows.filter(function (x) { return x.id === id; })[0];
          if (p) openProductModal(p);
        });
      });
      tb.querySelectorAll('[data-adj-prod]').forEach(function (b) {
        b.addEventListener('click', function () {
          var id = Number(b.getAttribute('data-adj-prod'));
          var p = rows.filter(function (x) { return x.id === id; })[0];
          if (p) openStockAdjustModal(p);
        });
      });
    });
  }

  function openProductModal(p) {
    var editing = Boolean(p);
    var curCat = p ? (p.category || 'General') : (state.categories[0] || 'General');
    var catOpts = state.categories.slice();
    if (curCat && catOpts.indexOf(curCat) === -1) catOpts.push(curCat);
    catOpts.sort(function (a, b) { return a.toLowerCase().localeCompare(b.toLowerCase()); });

    openModal(
      '<div class="modal-head"><h3>' + (editing ? 'Edit Product' : 'Add Product') + '</h3><button type="button" class="btn btn-ghost btn-sm" data-close-modal>X</button></div>' +
      '<div class="modal-body">' +
        '<div class="form-grid">' +
          '<div class="field"><label>SKU *</label><input id="mp-sku" class="input" value="' + esc(p ? p.sku : '') + '" /></div>' +
          '<div class="field"><label>Barcode</label><input id="mp-bc" class="input" value="' + esc(p ? p.barcode : '') + '" /></div>' +
          '<div class="field span-2"><label>Product Name *</label><input id="mp-name" class="input" value="' + esc(p ? p.name : '') + '" /></div>' +
          '<div class="field"><label for="mp-cat-select">Category</label>' +
            '<select id="mp-cat-select" class="select">' +
              catOpts.map(function (c) {
                return '<option value="' + esc(c) + '"' + (c === curCat ? ' selected' : '') + '>' + esc(c) + '</option>';
              }).join('') +
              '<option value="__new__">+ Add New Category...</option>' +
            '</select>' +
            '<input id="mp-cat-new" class="input hidden" style="margin-top:6px;" placeholder="Enter new category name" />' +
          '</div>' +
          '<div class="field"><label>HSN Code</label><input id="mp-hsn" class="input" value="' + esc(p ? p.hsn_code : '') + '" /></div>' +
          '<div class="field"><label>Selling Price (Rs.)</label><input id="mp-price" class="input tabular" type="number" step="0.01" min="0" value="' + (p ? (p.price_paise / 100).toFixed(2) : '0.00') + '" /></div>' +
          '<div class="field"><label>Cost Price (Rs.)</label><input id="mp-cost" class="input tabular" type="number" step="0.01" min="0" value="' + (p ? (p.cost_paise / 100).toFixed(2) : '0.00') + '" /></div>' +
          '<div class="field"><label>GST Rate</label>' +
            '<select id="mp-gst" class="select">' +
              [0, 500, 1200, 1800, 2800].map(function (bps) {
                return '<option value="' + bps + '"' + ((p ? p.gst_rate_bps : 1800) === bps ? ' selected' : '') + '>' + printer.fmtPct(bps) + '</option>';
              }).join('') +
            '</select>' +
          '</div>' +
          '<div class="field"><label>Unit</label><input id="mp-unit" class="input" value="' + esc(p ? p.unit : 'pcs') + '" /></div>' +
          '<div class="field"><label>Stock Qty</label><input id="mp-stock" class="input tabular" type="number" step="0.01" value="' + (p ? p.stock_qty : 0) + '" /></div>' +
          '<div class="field"><label>Low Stock Alert At</label><input id="mp-thresh" class="input tabular" type="number" step="0.01" min="0" value="' + (p ? p.low_stock_threshold : 5) + '" /></div>' +
        '</div>' +
      '</div>' +
      '<div class="modal-foot">' +
        (editing ? '<button type="button" class="btn" style="margin-right:auto;color:var(--danger);" id="mp-delete">Archive</button>' : '') +
        '<button type="button" class="btn" data-close-modal>Cancel</button>' +
        '<button type="button" class="btn btn-primary" id="mp-save">Save Product</button>' +
      '</div>'
    );
    $('mp-cat-select').addEventListener('change', function () {
      var isNew = $('mp-cat-select').value === '__new__';
      $('mp-cat-new').classList.toggle('hidden', !isNew);
      if (isNew) $('mp-cat-new').focus();
    });
    $('mp-save').addEventListener('click', function () {
      var selCat = $('mp-cat-select').value;
      var category = selCat === '__new__' ? ($('mp-cat-new').value || '').trim() : selCat;
      if (!category) {
        return toast('Please enter a new category name', 'warn');
      }
      api.upsertProduct({
        id: p ? p.id : null,
        sku: $('mp-sku').value,
        barcode: $('mp-bc').value,
        name: $('mp-name').value,
        category: category,
        hsn_code: $('mp-hsn').value,
        unit: $('mp-unit').value,
        price_paise: Math.round(Number($('mp-price').value || 0) * 100),
        cost_paise: Math.round(Number($('mp-cost').value || 0) * 100),
        gst_rate_bps: Number($('mp-gst').value || 0),
        stock_qty: Number($('mp-stock').value || 0),
        low_stock_threshold: Number($('mp-thresh').value || 5),
        active: true
      }).then(function () {
        closeModal();
        loadCoreData().then(loadInventory);
        toast(editing ? 'Product updated' : 'Product added', 'ok');
      }).catch(function (err) { toast(err.message, 'err'); });
    });
    if (editing) {
      $('mp-delete').addEventListener('click', function () {
        api.deleteProduct(p.id).then(function () {
          closeModal();
          loadCoreData().then(loadInventory);
          toast('Product archived');
        }).catch(function (err) { toast(err.message, 'err'); });
      });
    }
  }

  function openStockAdjustModal(p) {
    openModal(
      '<div class="modal-head"><h3>Adjust Stock - ' + esc(p.name) + '</h3><button type="button" class="btn btn-ghost btn-sm" data-close-modal>X</button></div>' +
      '<div class="modal-body">' +
        '<p class="small muted">Current Stock: <strong>' + printer.fmtQty(p.stock_qty) + ' ' + esc(p.unit) + '</strong>. Use positive to add (restock) or negative to remove (damage/audit).</p>' +
        '<div class="form-grid">' +
          '<div class="field"><label>Quantity Delta (+/-)</label><input id="adj-delta" class="input tabular" type="number" step="0.1" value="10" /></div>' +
          '<div class="field"><label>Reference # (PO / Note)</label><input id="adj-ref" class="input" placeholder="PO-2026-01" /></div>' +
          '<div class="field span-2"><label>Reason</label><input id="adj-reason" class="input" value="Stock Inward" /></div>' +
        '</div>' +
      '</div>' +
      '<div class="modal-foot">' +
        '<button type="button" class="btn" data-close-modal>Cancel</button>' +
        '<button type="button" class="btn btn-primary" id="adj-save">Apply Adjustment</button>' +
      '</div>'
    );
    $('adj-save').addEventListener('click', function () {
      api.adjustStock({
        product_id: p.id,
        delta_qty: Number($('adj-delta').value || 0),
        reason: $('adj-reason').value,
        ref_no: $('adj-ref').value
      }).then(function () {
        closeModal();
        loadCoreData().then(loadInventory);
        toast('Stock updated', 'ok');
      }).catch(function (err) { toast(err.message, 'err'); });
    });
  }

  function openCsvImportModal() {
    openModal(
      '<div class="modal-head"><h3>Import Products from CSV</h3><button type="button" class="btn btn-ghost btn-sm" data-close-modal>X</button></div>' +
      '<div class="modal-body">' +
        '<p class="small muted">Required columns: <code>sku</code>, <code>name</code>, <code>price_inr</code>. Optional: <code>barcode, category, hsn_code, unit, cost_inr, gst_percent, stock_qty, low_stock_threshold, active</code>. Existing SKUs are updated automatically.</p>' +
        '<div class="field" style="margin-bottom:10px;"><label>Choose CSV File</label><input id="csv-file" type="file" accept=".csv,text/csv" /></div>' +
        '<div class="field"><label>Or Paste CSV Text</label><textarea id="csv-text" class="textarea mono" style="min-height:130px;" placeholder="sku,name,category,hsn_code,unit,price_inr,gst_percent,stock_qty"></textarea></div>' +
      '</div>' +
      '<div class="modal-foot">' +
        '<button type="button" class="btn" data-close-modal>Cancel</button>' +
        '<button type="button" class="btn btn-primary" id="csv-do-import">Import Now</button>' +
      '</div>'
    );
    $('csv-file').addEventListener('change', function (e) {
      var file = e.target.files && e.target.files[0];
      if (!file) return;
      var reader = new FileReader();
      reader.onload = function () { $('csv-text').value = String(reader.result || ''); };
      reader.readAsText(file);
    });
    $('csv-do-import').addEventListener('click', function () {
      var txt = $('csv-text').value;
      if (!txt.trim()) return toast('Select a CSV file or paste CSV rows', 'warn');
      api.importProductsCsv(txt).then(function (res) {
        closeModal();
        loadCoreData().then(loadInventory);
        toast('CSV imported: ' + res.inserted + ' added, ' + res.updated + ' updated, ' + res.skipped + ' skipped', 'ok');
      }).catch(function (err) { toast(err.message, 'err'); });
    });
  }

  // ---------------------------------------------------------------------------
  // Customers View
  // ---------------------------------------------------------------------------

  function loadCustomersView() {
    api.listCustomers($('cust-search').value).then(function (rows) {
      var tb = $('customers-tbody');
      if (!rows.length) {
        tb.innerHTML = '<tr><td colspan="7" class="text-center muted" style="padding:24px;">No customers found.</td></tr>';
        return;
      }
      tb.innerHTML = rows.map(function (c) {
        return (
          '<tr>' +
            '<td><strong>' + esc(c.name) + '</strong>' + (c.address ? '<div class="small muted">' + esc(c.address) + '</div>' : '') + '</td>' +
            '<td>' + esc(c.phone || '-') + '</td>' +
            '<td class="mono small">' + esc(c.gstin || '-') + '</td>' +
            '<td>' + esc(c.state_code || '-') + '</td>' +
            '<td class="text-right tabular"><span class="badge badge-green">' + c.loyalty_points + ' pts</span></td>' +
            '<td class="text-right tabular"><strong>' + money(c.total_spent_paise) + '</strong></td>' +
            '<td class="text-right"><button type="button" class="btn btn-sm" data-edit-cust="' + c.id + '">Edit</button></td>' +
          '</tr>'
        );
      }).join('');
      tb.querySelectorAll('[data-edit-cust]').forEach(function (b) {
        b.addEventListener('click', function () {
          var id = Number(b.getAttribute('data-edit-cust'));
          var c = rows.filter(function (x) { return x.id === id; })[0];
          if (c) openCustomerModal(c);
        });
      });
    });
  }

  function openCustomerModal(c, onSaved) {
    var editing = Boolean(c);
    openModal(
      '<div class="modal-head"><h3>' + (editing ? 'Edit Customer' : 'Add Customer') + '</h3><button type="button" class="btn btn-ghost btn-sm" data-close-modal>X</button></div>' +
      '<div class="modal-body">' +
        '<div class="form-grid">' +
          '<div class="field span-2"><label>Customer Name *</label><input id="mc-name" class="input" value="' + esc(c ? c.name : '') + '" /></div>' +
          '<div class="field"><label>Phone</label><input id="mc-phone" class="input" value="' + esc(c ? c.phone : '') + '" /></div>' +
          '<div class="field"><label>Email</label><input id="mc-email" class="input" value="' + esc(c ? c.email : '') + '" /></div>' +
          '<div class="field"><label>GSTIN</label><input id="mc-gstin" class="input mono" value="' + esc(c ? c.gstin : '') + '" /></div>' +
          '<div class="field"><label>State Code (e.g. 29)</label><input id="mc-state" class="input" maxlength="2" value="' + esc(c ? c.state_code : (state.settings ? state.settings.state_code : '')) + '" /></div>' +
          '<div class="field span-2"><label>Address</label><input id="mc-addr" class="input" value="' + esc(c ? c.address : '') + '" /></div>' +
        '</div>' +
      '</div>' +
      '<div class="modal-foot">' +
        (editing && isAdmin() ? '<button type="button" class="btn" style="margin-right:auto;color:var(--danger);" id="mc-del">Delete</button>' : '') +
        '<button type="button" class="btn" data-close-modal>Cancel</button>' +
        '<button type="button" class="btn btn-primary" id="mc-save">Save Customer</button>' +
      '</div>'
    );
    setTimeout(function () { if ($('mc-name')) $('mc-name').focus(); }, 40);
    $('mc-save').addEventListener('click', function () {
      api.upsertCustomer({
        id: c ? c.id : null,
        name: $('mc-name').value,
        phone: $('mc-phone').value,
        email: $('mc-email').value,
        gstin: $('mc-gstin').value,
        state_code: $('mc-state').value,
        address: $('mc-addr').value
      }).then(function (saved) {
        closeModal();
        if (typeof onSaved === 'function') {
          onSaved(saved);
        } else {
          loadCoreData().then(loadCustomersView);
        }
        toast(editing ? 'Customer updated' : 'Customer added', 'ok');
      }).catch(function (err) { toast(err.message, 'err'); });
    });
    if (editing && isAdmin()) {
      $('mc-del').addEventListener('click', function () {
        api.deleteCustomer(c.id).then(function () {
          closeModal();
          loadCoreData().then(loadCustomersView);
          toast('Customer deleted');
        }).catch(function (err) { toast(err.message, 'err'); });
      });
    }
  }

  // ---------------------------------------------------------------------------
  // Reports View
  // ---------------------------------------------------------------------------

  function loadReport() {
    api.salesReport($('rep-from').value, $('rep-to').value).then(function (r) {
      var kpiHtml =
        '<div class="kpi-card"><div class="kpi-label">Gross Sales</div><div class="kpi-value">' + money(r.gross_sales_paise) + '</div><div class="kpi-sub">' + r.bill_count + ' paid bills</div></div>' +
        '<div class="kpi-card"><div class="kpi-label">Total GST Collected</div><div class="kpi-value">' + money(r.total_tax_paise) + '</div><div class="kpi-sub">Taxable: ' + money(r.taxable_paise) + '</div></div>' +
        '<div class="kpi-card"><div class="kpi-label">Average Bill</div><div class="kpi-value">' + money(r.avg_bill_paise) + '</div><div class="kpi-sub">Discounts: ' + money(r.discount_paise) + '</div></div>' +
        '<div class="kpi-card"><div class="kpi-label">Refunds</div><div class="kpi-value">' + money(r.refund_total_paise) + '</div><div class="kpi-sub">' + r.refund_count + ' refunded | ' + r.low_stock_count + ' low stock</div></div>';
      if (isAdmin()) {
        kpiHtml +=
          '<div class="kpi-card"><div class="kpi-label">Total Expenses</div><div class="kpi-value" style="color:var(--danger);">' + money(r.total_expenses_paise || 0) + '</div><div class="kpi-sub">Shop outflows in range</div></div>' +
          '<div class="kpi-card"><div class="kpi-label">Net (Sales - Expenses)</div><div class="kpi-value" style="color:' + ((r.net_cash_flow_paise || 0) >= 0 ? 'var(--accent-ink)' : 'var(--danger)') + ';">' + money(r.net_cash_flow_paise || 0) + '</div><div class="kpi-sub">Gross sales minus expenses</div></div>';
      }
      $('rep-kpis').classList.toggle('kpi-grid-3', isAdmin());
      $('rep-kpis').innerHTML = kpiHtml;

      var paySum = Math.max(1, r.cash_paise + r.upi_paise + r.card_paise);
      var paySegs = '';
      if (r.cash_paise > 0) paySegs += '<div class="pay-bar-seg pm-cash" style="width:' + (r.cash_paise * 100 / paySum).toFixed(2) + '%"></div>';
      if (r.upi_paise > 0) paySegs += '<div class="pay-bar-seg pm-upi" style="width:' + (r.upi_paise * 100 / paySum).toFixed(2) + '%"></div>';
      if (r.card_paise > 0) paySegs += '<div class="pay-bar-seg pm-card" style="width:' + (r.card_paise * 100 / paySum).toFixed(2) + '%"></div>';
      $('rep-pay-bar').innerHTML = paySegs;
      $('rep-pay-legend').innerHTML =
        '<span><span class="legend-dot" style="background:#0d7a5f"></span>Cash: <strong>' + money(r.cash_paise) + '</strong></span>' +
        '<span><span class="legend-dot" style="background:#1d4ed8"></span>UPI: <strong>' + money(r.upi_paise) + '</strong></span>' +
        '<span><span class="legend-dot" style="background:#d97706"></span>Card: <strong>' + money(r.card_paise) + '</strong></span>';

      $('rep-slabs-tbody').innerHTML = r.gst_slabs.length
        ? r.gst_slabs.map(function (s) {
            return '<tr><td><strong>' + printer.fmtPct(s.gst_rate_bps) + '</strong></td>' +
              '<td class="text-right tabular">' + money(s.taxable_paise) + '</td>' +
              '<td class="text-right tabular">' + money(s.cgst_paise) + '</td>' +
              '<td class="text-right tabular">' + money(s.sgst_paise) + '</td>' +
              '<td class="text-right tabular">' + money(s.igst_paise) + '</td>' +
              '<td class="text-right tabular"><strong>' + money(s.total_tax_paise) + '</strong></td></tr>';
          }).join('')
        : '<tr><td colspan="6" class="text-center muted">No sales in range</td></tr>';

      $('rep-hsn-tbody').innerHTML = r.hsn_summary.length
        ? r.hsn_summary.map(function (h) {
            return '<tr><td class="mono">' + esc(h.hsn_code) + '</td>' +
              '<td class="text-right">' + printer.fmtPct(h.gst_rate_bps) + '</td>' +
              '<td class="text-right tabular">' + printer.fmtQty(h.total_qty) + '</td>' +
              '<td class="text-right tabular">' + money(h.taxable_paise) + '</td>' +
              '<td class="text-right tabular"><strong>' + money(h.total_tax_paise) + '</strong></td></tr>';
          }).join('')
        : '<tr><td colspan="5" class="text-center muted">No HSN entries in range</td></tr>';

      $('rep-top-tbody').innerHTML = r.top_products.length
        ? r.top_products.map(function (t) {
            return '<tr><td><strong>' + esc(t.name) + '</strong><div class="small muted mono">' + esc(t.sku) + '</div></td>' +
              '<td class="text-right tabular">' + printer.fmtQty(t.qty_sold) + '</td>' +
              '<td class="text-right tabular"><strong>' + money(t.revenue_paise) + '</strong></td></tr>';
          }).join('')
        : '<tr><td colspan="3" class="text-center muted">No items sold in range</td></tr>';
    });
  }

  // ---------------------------------------------------------------------------
  // Expenses View (Admin Only)
  // ---------------------------------------------------------------------------

  var EXPENSE_CATEGORIES = [
    'Rent',
    'Electricity & Utilities',
    'Staff Salary',
    'Transport & Delivery',
    'Packaging & Bags',
    'Maintenance & Repairs',
    'Tea & Snacks',
    'Stock Purchase',
    'Miscellaneous'
  ];

  function loadExpensesView() {
    if (!isAdmin()) return;
    api.listExpenses({
      search: $('exp-search').value,
      category: $('exp-cat-filter').value,
      from: $('exp-from').value,
      to: $('exp-to').value,
      limit: 250
    }).then(function (rows) {
      var list = rows || [];
      var totalP = 0;
      var cashP = 0;
      var digitalP = 0;
      list.forEach(function (e) {
        totalP += e.amount_paise || 0;
        if (e.payment_method === 'cash') cashP += e.amount_paise || 0;
        else digitalP += e.amount_paise || 0;
      });
      $('exp-kpis').innerHTML =
        '<div class="kpi-card"><div class="kpi-label">Total Expenses</div><div class="kpi-value" style="color:var(--danger);">' + money(totalP) + '</div><div class="kpi-sub">Filtered period outflow</div></div>' +
        '<div class="kpi-card"><div class="kpi-label">Cash Outflow</div><div class="kpi-value">' + money(cashP) + '</div><div class="kpi-sub">Paid from cash drawer</div></div>' +
        '<div class="kpi-card"><div class="kpi-label">UPI / Card / Bank</div><div class="kpi-value">' + money(digitalP) + '</div><div class="kpi-sub">Digital / bank payouts</div></div>' +
        '<div class="kpi-card"><div class="kpi-label">Entries</div><div class="kpi-value">' + list.length + '</div><div class="kpi-sub">Recorded expense rows</div></div>';

      var tb = $('expenses-tbody');
      if (!list.length) {
        tb.innerHTML = '<tr><td colspan="8" class="text-center muted" style="padding:26px;">No shop expenses recorded for this filter. Click <strong>+ Add Expense</strong> to start tracking.</td></tr>';
        return;
      }
      tb.innerHTML = list.map(function (e) {
        return (
          '<tr>' +
            '<td class="small mono" style="white-space:nowrap;">' + esc(e.expense_date) + '</td>' +
            '<td><span class="badge badge-gray">' + esc(e.category) + '</span></td>' +
            '<td><strong>' + esc(e.description) + '</strong>' + (e.notes ? '<div class="small muted">' + esc(e.notes) + '</div>' : '') + '</td>' +
            '<td>' + esc(e.vendor || '-') + '</td>' +
            '<td><span class="badge badge-blue">' + esc((e.payment_method || 'cash').toUpperCase()) + '</span></td>' +
            '<td class="text-right tabular"><strong>' + money(e.amount_paise) + '</strong></td>' +
            '<td class="small">' + esc(e.created_by || '-') + '</td>' +
            '<td class="text-right" style="white-space:nowrap;">' +
              '<button type="button" class="btn btn-sm" data-edit-exp="' + e.id + '">Edit</button> ' +
              '<button type="button" class="btn btn-sm" style="color:var(--danger);" data-del-exp="' + e.id + '">Delete</button>' +
            '</td>' +
          '</tr>'
        );
      }).join('');

      tb.querySelectorAll('[data-edit-exp]').forEach(function (b) {
        b.addEventListener('click', function () {
          var id = Number(b.getAttribute('data-edit-exp'));
          var row = list.filter(function (x) { return x.id === id; })[0];
          if (row) openExpenseModal(row);
        });
      });
      tb.querySelectorAll('[data-del-exp]').forEach(function (b) {
        b.addEventListener('click', function () {
          var id = Number(b.getAttribute('data-del-exp'));
          api.deleteExpense(id).then(function () {
            loadExpensesView();
            toast('Expense deleted');
          }).catch(function (err) { toast(err.message, 'err'); });
        });
      });
    }).catch(function (err) { toast(err.message, 'err'); });
  }

  function openExpenseModal(exp) {
    var editing = Boolean(exp);
    var curCat = exp ? (exp.category || 'Miscellaneous') : 'Miscellaneous';
    var catOpts = EXPENSE_CATEGORIES.slice();
    if (catOpts.indexOf(curCat) === -1) catOpts.push(curCat);
    openModal(
      '<div class="modal-head"><h3>' + (editing ? 'Edit Expense' : 'Add Shop Expense') + '</h3><button type="button" class="btn btn-ghost btn-sm" data-close-modal>X</button></div>' +
      '<div class="modal-body">' +
        '<div class="form-grid">' +
          '<div class="field"><label for="me-date">Date *</label><input id="me-date" class="input" type="date" value="' + esc(exp ? exp.expense_date : todayIso()) + '" /></div>' +
          '<div class="field"><label for="me-cat">Category</label>' +
            '<select id="me-cat" class="select">' +
              catOpts.map(function (c) {
                return '<option value="' + esc(c) + '"' + (c === curCat ? ' selected' : '') + '>' + esc(c) + '</option>';
              }).join('') +
              '<option value="__new__">+ Custom Category...</option>' +
            '</select>' +
            '<input id="me-cat-new" class="input hidden" style="margin-top:6px;" placeholder="Enter custom category" />' +
          '</div>' +
          '<div class="field span-2"><label for="me-desc">Description *</label><input id="me-desc" class="input" value="' + esc(exp ? exp.description : '') + '" placeholder="e.g. Monthly shop electricity bill" /></div>' +
          '<div class="field"><label for="me-amt">Amount (Rs.) *</label><input id="me-amt" class="input tabular" type="number" step="0.01" min="0.01" value="' + (exp ? (exp.amount_paise / 100).toFixed(2) : '') + '" placeholder="0.00" /></div>' +
          '<div class="field"><label for="me-method">Payment Method</label>' +
            '<select id="me-method" class="select">' +
              ['cash', 'upi', 'card', 'bank'].map(function (m) {
                return '<option value="' + m + '"' + ((exp ? exp.payment_method : 'cash') === m ? ' selected' : '') + '>' + m.toUpperCase() + '</option>';
              }).join('') +
            '</select>' +
          '</div>' +
          '<div class="field"><label for="me-vendor">Vendor / Paid To</label><input id="me-vendor" class="input" value="' + esc(exp ? exp.vendor : '') + '" placeholder="Optional payee name" /></div>' +
          '<div class="field"><label for="me-notes">Notes</label><input id="me-notes" class="input" value="' + esc(exp ? exp.notes : '') + '" placeholder="Receipt #, note..." /></div>' +
        '</div>' +
      '</div>' +
      '<div class="modal-foot">' +
        '<button type="button" class="btn" data-close-modal>Cancel</button>' +
        '<button type="button" class="btn btn-primary" id="me-save">Save Expense</button>' +
      '</div>'
    );
    $('me-cat').addEventListener('change', function () {
      var isNew = $('me-cat').value === '__new__';
      $('me-cat-new').classList.toggle('hidden', !isNew);
      if (isNew) $('me-cat-new').focus();
    });
    setTimeout(function () { if ($('me-desc')) $('me-desc').focus(); }, 40);
    $('me-save').addEventListener('click', function () {
      var selCat = $('me-cat').value;
      var category = selCat === '__new__' ? ($('me-cat-new').value || '').trim() : selCat;
      if (!category) return toast('Enter a category name', 'warn');
      var amtPaise = Math.round(Number($('me-amt').value || 0) * 100);
      if (amtPaise <= 0) return toast('Amount must be greater than zero', 'warn');
      api.upsertExpense({
        id: exp ? exp.id : null,
        expense_date: $('me-date').value || todayIso(),
        category: category,
        description: $('me-desc').value,
        amount_paise: amtPaise,
        payment_method: $('me-method').value,
        vendor: $('me-vendor').value,
        notes: $('me-notes').value
      }).then(function () {
        closeModal();
        loadExpensesView();
        toast(editing ? 'Expense updated' : 'Expense saved', 'ok');
      }).catch(function (err) { toast(err.message, 'err'); });
    });
  }

  // ---------------------------------------------------------------------------
  // Settings, Categories & Users
  // ---------------------------------------------------------------------------

  function fillSettingsForm() {
    var s = state.settings;
    if (!s) return;
    $('set-name').value = s.store_name || '';
    $('set-phone').value = s.store_phone || '';
    $('set-address').value = s.store_address || '';
    $('set-gstin').value = s.gstin || '';
    $('set-upi').value = s.upi_id || '';
    $('set-state-code').value = s.state_code || '';
    $('set-state-name').value = s.state_name || '';
    $('set-prefix').value = s.invoice_prefix || 'INV';
    $('set-paper').value = s.default_paper_size || '80mm';
    $('set-currency').value = s.currency_symbol || 'Rs.';
    $('set-inclusive').checked = Boolean(s.tax_inclusive);
    $('set-roundoff').checked = Boolean(s.round_off);
    $('set-show-preview').checked = s.show_bill_preview !== false;
    $('set-refund-pw').checked = s.require_refund_password !== false;
    $('set-footer').value = s.receipt_footer || '';
  }

  function loadCategoriesManage() {
    if (!isAdmin()) return;
    api.listCategoryRecords().then(function (cats) {
      var tb = $('categories-tbody');
      if (!cats.length) {
        tb.innerHTML = '<tr><td colspan="4" class="text-center muted" style="padding:20px;">No categories yet.</td></tr>';
        return;
      }
      tb.innerHTML = cats.map(function (c) {
        return (
          '<tr>' +
            '<td><strong>' + esc(c.name) + '</strong></td>' +
            '<td class="text-right tabular"><span class="badge ' + (c.product_count > 0 ? 'badge-blue' : 'badge-gray') + '">' + c.product_count + '</span></td>' +
            '<td class="small">' + esc(c.created_at) + '</td>' +
            '<td class="text-right" style="white-space:nowrap;">' +
              '<button type="button" class="btn btn-sm" data-edit-cat="' + c.id + '">Rename</button> ' +
              '<button type="button" class="btn btn-sm" style="color:var(--danger);" data-del-cat="' + c.id + '"' + (c.product_count > 0 ? ' title="Reassign products before deleting"' : '') + '>Delete</button>' +
            '</td>' +
          '</tr>'
        );
      }).join('');

      tb.querySelectorAll('[data-edit-cat]').forEach(function (b) {
        b.addEventListener('click', function () {
          var id = Number(b.getAttribute('data-edit-cat'));
          var cat = cats.filter(function (x) { return x.id === id; })[0];
          if (cat) openCategoryModal(cat);
        });
      });
      tb.querySelectorAll('[data-del-cat]').forEach(function (b) {
        b.addEventListener('click', function () {
          var id = Number(b.getAttribute('data-del-cat'));
          api.deleteCategory(id).then(function () {
            loadCategoriesManage();
            loadCoreData();
            toast('Category deleted');
          }).catch(function (err) { toast(err.message, 'err'); });
        });
      });
    }).catch(function (err) { toast(err.message, 'err'); });
  }

  function openCategoryModal(cat) {
    var editing = Boolean(cat);
    openModal(
      '<div class="modal-head"><h3>' + (editing ? 'Rename Category' : 'Add Category') + '</h3><button type="button" class="btn btn-ghost btn-sm" data-close-modal>X</button></div>' +
      '<div class="modal-body">' +
        '<div class="field"><label for="mcat-name">Category Name *</label><input id="mcat-name" class="input" value="' + esc(cat ? cat.name : '') + '" placeholder="e.g. Stationery" /></div>' +
        (editing ? '<p class="small muted" style="margin-top:8px;">Renaming will automatically update all ' + cat.product_count + ' product(s) in this category.</p>' : '') +
      '</div>' +
      '<div class="modal-foot">' +
        '<button type="button" class="btn" data-close-modal>Cancel</button>' +
        '<button type="button" class="btn btn-primary" id="mcat-save">' + (editing ? 'Rename Category' : 'Add Category') + '</button>' +
      '</div>'
    );
    setTimeout(function () { if ($('mcat-name')) $('mcat-name').focus(); }, 40);
    $('mcat-save').addEventListener('click', function () {
      api.upsertCategory({
        id: cat ? cat.id : null,
        name: $('mcat-name').value
      }).then(function () {
        closeModal();
        loadCategoriesManage();
        loadCoreData();
        toast(editing ? 'Category renamed' : 'Category added', 'ok');
      }).catch(function (err) { toast(err.message, 'err'); });
    });
  }

  function applySettingsTabVisibility() {
    document.querySelectorAll('[data-set-tab]').forEach(function (x) {
      x.classList.toggle('active', x.getAttribute('data-set-tab') === state.setTab);
    });
    if ($('set-appearance-wrap')) $('set-appearance-wrap').classList.toggle('hidden', state.setTab !== 'appearance');
    if ($('set-store-wrap')) $('set-store-wrap').classList.toggle('hidden', !(isAdmin() && state.setTab === 'store'));
    if ($('set-categories-wrap')) $('set-categories-wrap').classList.toggle('hidden', !(isAdmin() && state.setTab === 'categories'));
    if ($('set-updates-wrap')) $('set-updates-wrap').classList.toggle('hidden', !(isAdmin() && state.setTab === 'updates'));
    if ($('set-users-wrap')) $('set-users-wrap').classList.toggle('hidden', !(isSuperAdmin() && state.setTab === 'users'));
    if ($('set-backup-wrap')) $('set-backup-wrap').classList.toggle('hidden', !(isSuperAdmin() && state.setTab === 'backup'));
    if ($('set-logs-wrap')) $('set-logs-wrap').classList.toggle('hidden', !(isSuperAdmin() && state.setTab === 'logs'));
  }

  function loadUsers() {
    if (!isSuperAdmin()) return;
    api.listUsers().then(function (users) {
      $('users-tbody').innerHTML = users.map(function (u) {
        return (
          '<tr>' +
            '<td class="mono"><strong>' + esc(u.username) + '</strong></td>' +
            '<td>' + esc(u.display_name) + '</td>' +
            '<td><span class="badge ' + roleBadgeClass(u.role) + '">' + esc(roleDisplayLabel(u.role)) + '</span></td>' +
            '<td class="small">' + esc(u.font_size || 'normal') + '</td>' +
            '<td><span class="badge ' + (u.active ? 'badge-green' : 'badge-red') + '">' + (u.active ? 'Active' : 'Disabled') + '</span></td>' +
            '<td class="small">' + esc(u.created_at) + '</td>' +
            '<td class="text-right"><button type="button" class="btn btn-sm" data-edit-user="' + u.id + '">Edit</button></td>' +
          '</tr>'
        );
      }).join('');
      $('users-tbody').querySelectorAll('[data-edit-user]').forEach(function (b) {
        b.addEventListener('click', function () {
          var id = Number(b.getAttribute('data-edit-user'));
          var u = users.filter(function (x) { return x.id === id; })[0];
          if (u) openUserModal(u);
        });
      });
    }).catch(function (err) { toast(err.message, 'err'); });
  }

  function openUserModal(u) {
    var editing = Boolean(u);
    var fs = (u && u.font_size) ? u.font_size : 'normal';
    openModal(
      '<div class="modal-head"><h3>' + (editing ? 'Edit User' : 'Add User') + '</h3><button type="button" class="btn btn-ghost btn-sm" data-close-modal>X</button></div>' +
      '<div class="modal-body">' +
        '<div class="form-grid">' +
          '<div class="field"><label>Username</label><input id="mu-uname" class="input" autocomplete="off" data-lpignore="true" ' + (editing ? 'disabled' : '') + ' value="' + esc(u ? u.username : '') + '" /></div>' +
          '<div class="field"><label>Display Name *</label><input id="mu-dname" class="input" value="' + esc(u ? u.display_name : '') + '" /></div>' +
          '<div class="field"><label>Role</label><select id="mu-role" class="select">' +
            '<option value="cashier"' + (u && u.role === 'cashier' ? ' selected' : '') + '>Cashier</option>' +
            '<option value="admin"' + (u && u.role === 'admin' ? ' selected' : '') + '>Admin (Store Owner)</option>' +
            '<option value="superadmin"' + (u && u.role === 'superadmin' ? ' selected' : '') + '>Super Admin</option>' +
          '</select></div>' +
          '<div class="field"><label>Text Size</label><select id="mu-font" class="select">' +
            '<option value="small"' + (fs === 'small' ? ' selected' : '') + '>Small</option>' +
            '<option value="normal"' + (fs === 'normal' ? ' selected' : '') + '>Normal</option>' +
            '<option value="large"' + (fs === 'large' ? ' selected' : '') + '>Large</option>' +
            '<option value="xlarge"' + (fs === 'xlarge' ? ' selected' : '') + '>X-Large</option>' +
          '</select></div>' +
          '<div class="field span-2"><label>' + (editing ? 'New Password (optional)' : 'Password * (min 6 chars)') + '</label><input id="mu-pass" class="input" type="password" autocomplete="off" data-lpignore="true" /></div>' +
          (editing ? '<div class="field span-2"><label style="display:flex;align-items:center;gap:6px;"><input id="mu-active" type="checkbox"' + (u.active ? ' checked' : '') + ' /> Account Active</label></div>' : '') +
        '</div>' +
      '</div>' +
      '<div class="modal-foot">' +
        '<button type="button" class="btn" data-close-modal>Cancel</button>' +
        '<button type="button" class="btn btn-primary" id="mu-save">Save User</button>' +
      '</div>'
    );
    $('mu-save').addEventListener('click', function () {
      var p = editing
        ? api.updateUser({
            id: u.id,
            display_name: $('mu-dname').value,
            role: $('mu-role').value,
            active: $('mu-active').checked,
            font_size: $('mu-font').value,
            new_password: $('mu-pass').value || null
          })
        : api.createUser({
            username: $('mu-uname').value,
            display_name: $('mu-dname').value,
            password: $('mu-pass').value,
            role: $('mu-role').value,
            font_size: $('mu-font').value
          });
      p.then(function (saved) {
        if (state.user && saved && saved.id === state.user.id) {
          state.user.font_size = saved.font_size;
          applyFontSize(saved.font_size);
        }
        closeModal();
        loadUsers();
        toast(editing ? 'User updated' : 'User created', 'ok');
      }).catch(function (err) { toast(err.message, 'err'); });
    });
  }

  function loadBackupsView() {
    if (!isSuperAdmin()) return;
    api.getBackupConfig().then(function (cfg) {
      if ($('backup-dir')) $('backup-dir').value = cfg.backup_dir || '';
      if ($('backup-retention')) $('backup-retention').value = String(cfg.retention_days || 30);
      if ($('backup-auto-enabled')) $('backup-auto-enabled').checked = Boolean(cfg.auto_enabled);
      if ($('backup-schedule-status')) {
        $('backup-schedule-status').textContent =
          'Effective folder: ' + (cfg.effective_dir || '-') +
          (cfg.last_date ? ' | Last daily backup: ' + cfg.last_date + (cfg.last_status ? ' (' + cfg.last_status + ')' : '') : ' | Last daily backup: Pending');
      }
    }).catch(function (err) { toast(err.message, 'err'); });

    api.listBackups().then(function (list) {
      var tb = $('backups-tbody');
      if (!tb) return;
      if (!list || !list.length) {
        tb.innerHTML = '<tr><td colspan="5" class="text-center muted" style="padding:18px;">No encrypted backups found in the backup folder yet.</td></tr>';
        return;
      }
      tb.innerHTML = list.map(function (b) {
        var badgeCls = b.kind === 'daily' ? 'badge-green' : (b.kind === 'pre-restore' ? 'badge-amber' : 'badge-blue');
        return (
          '<tr>' +
            '<td class="mono small"><strong>' + esc(b.filename) + '</strong></td>' +
            '<td><span class="badge ' + badgeCls + '">' + esc(b.kind.toUpperCase()) + '</span></td>' +
            '<td class="text-right tabular small">' + esc(formatBytes(b.size_bytes)) + '</td>' +
            '<td class="small">' + esc(b.modified_at) + '</td>' +
            '<td class="text-right" style="white-space:nowrap;">' +
              '<button type="button" class="btn btn-amber btn-sm" data-restore-bk="' + esc(b.filename) + '">Restore</button> ' +
              '<button type="button" class="btn btn-ghost btn-sm" data-del-bk="' + esc(b.filename) + '">Delete</button>' +
            '</td>' +
          '</tr>'
        );
      }).join('');
      tb.querySelectorAll('[data-restore-bk]').forEach(function (btn) {
        btn.addEventListener('click', function () { openRestoreModal(btn.getAttribute('data-restore-bk')); });
      });
      tb.querySelectorAll('[data-del-bk]').forEach(function (btn) {
        btn.addEventListener('click', function () {
          var fname = btn.getAttribute('data-del-bk');
          openModal(
            '<div class="modal-head"><h3>Delete Backup</h3><button type="button" class="btn btn-ghost btn-sm" data-close-modal>X</button></div>' +
            '<div class="modal-body"><p class="small">Permanently delete backup file <strong class="mono">' + esc(fname) + '</strong>?</p></div>' +
            '<div class="modal-foot">' +
              '<button type="button" class="btn" data-close-modal>Cancel</button>' +
              '<button type="button" class="btn btn-danger" id="btn-confirm-del-bk">Delete File</button>' +
            '</div>'
          );
          $('btn-confirm-del-bk').addEventListener('click', function () {
            api.deleteBackup(fname).then(function () {
              closeModal();
              loadBackupsView();
              toast('Backup deleted', 'ok');
            }).catch(function (err) { toast(err.message, 'err'); });
          });
        });
      });
    }).catch(function (err) { toast(err.message, 'err'); });
  }

  function openRestoreModal(filename) {
    if (!isSuperAdmin()) return;
    openModal(
      '<div class="modal-head"><h3>Restore Database Backup</h3><button type="button" class="btn btn-ghost btn-sm" data-close-modal>X</button></div>' +
      '<div class="modal-body">' +
        '<p class="small" style="margin-top:0;">Restore live database from <strong class="mono">' + esc(filename) + '</strong>.</p>' +
        '<p class="small muted">The backup is decrypted and integrity-checked first. An automatic <strong>pre-restore safety backup</strong> of your current database is saved before swapping.</p>' +
        '<div class="field">' +
          '<label for="rst-password">Super Admin Password *</label>' +
          '<input id="rst-password" class="input" type="password" autocomplete="off" data-lpignore="true" placeholder="Enter your Super Admin password to restore" />' +
        '</div>' +
      '</div>' +
      '<div class="modal-foot">' +
        '<button type="button" class="btn" data-close-modal>Cancel</button>' +
        '<button type="button" class="btn btn-danger" id="btn-confirm-restore">Verify &amp; Restore</button>' +
      '</div>'
    );
    setTimeout(function () { if ($('rst-password')) $('rst-password').focus(); }, 40);
    $('btn-confirm-restore').addEventListener('click', function () {
      var pw = $('rst-password').value || '';
      if (!pw) return toast('Super Admin password is required to restore', 'warn');
      var btn = $('btn-confirm-restore');
      btn.disabled = true;
      btn.textContent = 'Restoring...';
      api.restoreBackup(filename, pw).then(function (res) {
        closeModal();
        toast('Database restored! Safety backup saved.', 'ok');
        if ($('backup-result') && res && res.pre_restore_backup) {
          $('backup-result').textContent = 'Restored ' + filename + '. Pre-restore safety backup: ' + res.pre_restore_backup;
        }
        loadBackupsView();
        loadCoreData();
      }).catch(function (err) {
        btn.disabled = false;
        btn.textContent = 'Verify & Restore';
        toast(err.message || 'Restore failed', 'err');
      });
    });
  }

  function loadFeedbackView() {
    if ($('fb-subtitle')) {
      $('fb-subtitle').textContent = isSuperAdmin()
        ? 'Review bug reports and feedback submitted by all users, or submit a new note.'
        : 'Report an issue or share feedback directly from the app. Saved securely inside the encrypted database.';
    }
    api.listFeedback().then(function (rows) {
      var tb = $('feedback-tbody');
      if (!tb) return;
      if (!rows || !rows.length) {
        var cols = isSuperAdmin() ? 7 : 5;
        tb.innerHTML = '<tr><td colspan="' + cols + '" class="text-center muted" style="padding:18px;">No reports submitted yet.</td></tr>';
        return;
      }
      tb.innerHTML = rows.map(function (r) {
        var kCls = r.kind === 'bug' ? 'badge-red' : (r.kind === 'feature' ? 'badge-blue' : 'badge-gray');
        var sCls = r.status === 'resolved' ? 'badge-green' : 'badge-amber';
        return (
          '<tr>' +
            '<td class="small" style="white-space:nowrap;">' + esc(r.created_at) + '</td>' +
            '<td><span class="badge ' + kCls + '">' + esc(r.kind.toUpperCase()) + '</span></td>' +
            '<td><strong>' + esc(r.title) + '</strong><div class="small muted" style="white-space:pre-wrap;margin-top:2px;">' + esc(r.description) + '</div></td>' +
            (isSuperAdmin() ? '<td class="small">' + esc(r.username) + ' <span class="badge ' + roleBadgeClass(r.user_role) + '">' + esc(roleDisplayLabel(r.user_role)) + '</span></td>' : '') +
            '<td class="mono small">v' + esc(r.app_version || '-') + '</td>' +
            '<td><span class="badge ' + sCls + '">' + esc(r.status.toUpperCase()) + '</span></td>' +
            (isSuperAdmin()
              ? '<td class="text-right" style="white-space:nowrap;">' +
                  '<button type="button" class="btn btn-sm" data-fb-toggle="' + r.id + '" data-fb-next="' + (r.status === 'resolved' ? 'open' : 'resolved') + '">' +
                    (r.status === 'resolved' ? 'Reopen' : 'Resolve') +
                  '</button> ' +
                  '<button type="button" class="btn btn-ghost btn-sm" data-fb-del="' + r.id + '">Delete</button>' +
                '</td>'
              : '') +
          '</tr>'
        );
      }).join('');
      if (isSuperAdmin()) {
        tb.querySelectorAll('[data-fb-toggle]').forEach(function (b) {
          b.addEventListener('click', function () {
            api.updateFeedbackStatus(Number(b.getAttribute('data-fb-toggle')), b.getAttribute('data-fb-next'))
              .then(function () { loadFeedbackView(); toast('Status updated', 'ok'); })
              .catch(function (err) { toast(err.message, 'err'); });
          });
        });
        tb.querySelectorAll('[data-fb-del]').forEach(function (b) {
          b.addEventListener('click', function () {
            api.deleteFeedback(Number(b.getAttribute('data-fb-del')))
              .then(function () { loadFeedbackView(); toast('Report deleted', 'ok'); })
              .catch(function (err) { toast(err.message, 'err'); });
          });
        });
      }
    }).catch(function (err) { toast(err.message, 'err'); });
  }

  function parseLogLine(rawLine) {
    var m = rawLine.match(/^(.+?)\s*\|\s*\[([A-Z\s]+)\]\s*\|\s*\[([A-Z\s]+)\]\s*\|\s*(.*)$/i);
    if (m) {
      return {
        ts: m[1].trim(),
        level: m[2].trim().toUpperCase(),
        cat: m[3].trim().toUpperCase(),
        msg: m[4]
      };
    }
    var upper = rawLine.toUpperCase();
    var inferredLevel = 'INFO';
    if (upper.indexOf('ERROR') !== -1 || upper.indexOf('FAILED') !== -1) inferredLevel = 'ERROR';
    else if (upper.indexOf('WARN') !== -1 || upper.indexOf('SKIPPED') !== -1) inferredLevel = 'WARN';
    var inferredCat = 'SYSTEM';
    if (upper.indexOf('UPDATE') !== -1 || upper.indexOf('UPDATER') !== -1) inferredCat = 'UPDATE';
    else if (upper.indexOf('BACKUP') !== -1) inferredCat = 'BACKUP';
    else if (upper.indexOf('SHORTCUT') !== -1 || upper.indexOf('REGISTRATION') !== -1) inferredCat = 'OS';
    return { ts: '', level: inferredLevel, cat: inferredCat, msg: rawLine };
  }

  function renderLogsContent() {
    var viewer = $('logs-viewer');
    if (!viewer) return;
    var raw = state.lastLogsText || '';
    var q = ($('logs-filter') && $('logs-filter').value || '').trim().toLowerCase();
    var lvlFilter = ($('logs-level') && $('logs-level').value) || 'all';
    var catFilter = ($('logs-cat') && $('logs-cat').value) || 'all';

    var rawLines = raw ? raw.split(/\r?\n/).filter(function (l) { return l.length > 0; }) : [];
    var parsed = rawLines.map(parseLogLine);

    var errCount = 0;
    var warnCount = 0;
    var updCount = 0;
    parsed.forEach(function (e) {
      if (e.level === 'ERROR') errCount += 1;
      else if (e.level === 'WARN') warnCount += 1;
      if (e.cat === 'UPDATE') updCount += 1;
    });

    var filtered = parsed.filter(function (e) {
      if (lvlFilter !== 'all' && e.level !== lvlFilter) return false;
      if (catFilter !== 'all' && e.cat !== catFilter) return false;
      if (q) {
        var hay = (e.ts + ' ' + e.level + ' ' + e.cat + ' ' + e.msg).toLowerCase();
        if (hay.indexOf(q) === -1) return false;
      }
      return true;
    });

    if ($('logs-summary')) {
      $('logs-summary').innerHTML =
        '<span class="logs-stat">' + filtered.length + ' shown / ' + parsed.length + ' loaded</span>' +
        '<span class="logs-stat' + (errCount > 0 ? ' err' : '') + '">' + errCount + ' errors</span>' +
        '<span class="logs-stat' + (warnCount > 0 ? ' warn' : '') + '">' + warnCount + ' warnings</span>' +
        '<span class="logs-stat upd">' + updCount + ' update events</span>';
    }

    if (!filtered.length) {
      viewer.innerHTML = '<div class="log-empty">' +
        (parsed.length ? 'No log entries match the current filters.' : 'Log file is empty.') +
        '</div>';
      return;
    }

    viewer.innerHTML = filtered.map(function (e) {
      var rowCls = e.level === 'ERROR' ? ' is-error' : (e.level === 'WARN' ? ' is-warn' : '');
      var lvlCls = e.level === 'ERROR' ? 'log-lvl-error' : (e.level === 'WARN' ? 'log-lvl-warn' : 'log-lvl-info');
      var catCls = 'log-cat-' + e.cat.toLowerCase();
      return (
        '<div class="log-row' + rowCls + '">' +
          (e.ts ? '<span class="log-ts">' + esc(e.ts) + '</span>' : '') +
          '<span class="log-badge ' + lvlCls + '">' + esc(e.level) + '</span>' +
          '<span class="log-badge log-cat ' + esc(catCls) + '">' + esc(e.cat) + '</span>' +
          '<span class="log-msg">' + esc(e.msg) + '</span>' +
        '</div>'
      );
    }).join('');
    viewer.scrollTop = viewer.scrollHeight;
  }

  function loadLogsView() {
    if (!isSuperAdmin()) return;
    var lines = $('logs-lines') ? Number($('logs-lines').value || 300) : 300;
    api.getLogs(lines).then(function (res) {
      state.lastLogsText = res.content || '';
      if ($('logs-meta')) {
        $('logs-meta').textContent = (res.path || 'tilvosmartbills.log') +
          ' | Showing ' + res.showing_lines + ' of ' + res.total_lines + ' lines';
      }
      renderLogsContent();
    }).catch(function (err) { toast(err.message, 'err'); });
  }

  // ---------------------------------------------------------------------------
  // Event Binding
  // ---------------------------------------------------------------------------

  function bindEvents() {
    $('setup-form').addEventListener('submit', function (e) {
      e.preventDefault();
      var errEl = $('setup-error');
      errEl.classList.add('hidden');
      var pw1 = $('su-pass').value;
      var pw2 = $('su-pass2').value;
      if (pw1 !== pw2) {
        errEl.textContent = 'Passwords do not match';
        errEl.classList.remove('hidden');
        return;
      }
      api.setup({
        store_name: $('su-store').value,
        store_phone: $('su-phone').value,
        store_address: '',
        gstin: $('su-gstin').value.toUpperCase(),
        state_code: $('su-state-code').value,
        state_name: '',
        invoice_prefix: $('su-prefix').value || 'INV',
        admin_username: $('su-user').value,
        admin_display_name: $('su-display').value,
        admin_password: pw1
      }).then(function (res) {
        api.setToken(res.token);
        enterApp(res.user, res.settings, res.db_path, res.demo_mode, res);
        toast('Store initialized! Add products in Inventory to start billing.', 'ok');
      }).catch(function (err) {
        errEl.textContent = err.message || 'Initial setup failed';
        errEl.classList.remove('hidden');
      });
    });

    $('login-form').addEventListener('submit', function (e) {
      e.preventDefault();
      var errEl = $('login-error');
      errEl.classList.add('hidden');
      api.login($('login-username').value, $('login-password').value).then(function (res) {
        api.setToken(res.token);
        enterApp(res.user, res.settings, res.db_path, res.demo_mode, res);
      }).catch(function (err) {
        errEl.textContent = err.message || 'Sign in failed';
        errEl.classList.remove('hidden');
      });
    });

    $('btn-logout').addEventListener('click', function () {
      if (state.updatePollTimer) {
        clearTimeout(state.updatePollTimer);
        state.updatePollTimer = null;
      }
      api.logout().finally(function () {
        closeModal();
        state.dbPath = '';
        state.lastLogsText = '';
        state.updateStatus = null;
        if ($('active-db-path')) $('active-db-path').textContent = '-';
        ['logs-viewer', 'logs-summary', 'backup-result'].forEach(function (id) {
          if ($(id)) $(id).innerHTML = '';
        });
        ['backups-tbody', 'users-tbody', 'expenses-tbody', 'invoices-tbody', 'feedback-tbody', 'held-bills-list'].forEach(function (id) {
          if ($(id)) $(id).innerHTML = '';
        });
        clearCart(false);
        showLogin();
      });
    });

    if ($('btn-sidebar-toggle')) {
      $('btn-sidebar-toggle').addEventListener('click', function () {
        var sb = $('app-sidebar');
        applySidebarCollapsed(!(sb && sb.classList.contains('collapsed')));
      });
    }
    if ($('sidebar-profile-collapsed')) {
      var profBtn = $('sidebar-profile-collapsed');
      profBtn.addEventListener('mouseenter', showProfilePopover);
      profBtn.addEventListener('mouseleave', hideProfilePopover);
      profBtn.addEventListener('focus', showProfilePopover);
      profBtn.addEventListener('blur', hideProfilePopover);
      profBtn.addEventListener('click', function () {
        var card = $('profile-hover-card');
        if (card && !card.classList.contains('hidden')) hideProfilePopover();
        else showProfilePopover();
      });
    }
    window.addEventListener('resize', hideProfilePopover);
    document.addEventListener('keydown', function (e) {
      if (e.key === 'Escape') hideProfilePopover();
    });
    if ($('ob-btn-dismiss')) {
      $('ob-btn-dismiss').addEventListener('click', dismissOpeningBanner);
    }
    if ($('ob-btn-update')) {
      $('ob-btn-update').addEventListener('click', function () {
        if (state.updateStatus && state.updateStatus.update_available) {
          openUpdateDialog(state.updateStatus);
        } else {
          switchView('settings');
          var t = document.querySelector('[data-set-tab="updates"]');
          if (t) t.click();
        }
      });
    }

    // Sidebar nav
    document.querySelectorAll('.nav-btn').forEach(function (btn) {
      btn.addEventListener('click', function () { switchView(btn.getAttribute('data-view')); });
    });

    // Modal backdrop close
    $('modal-root').addEventListener('click', function (e) {
      if (e.target === $('modal-root') || e.target.hasAttribute('data-close-modal')) {
        closeModal();
      }
    });

    // POS search & barcode scanner Enter key
    $('pos-search').addEventListener('input', renderProductGrid);
    $('pos-search').addEventListener('keydown', function (e) {
      if (e.key === 'Enter') {
        var code = ($('pos-search').value || '').trim().toLowerCase();
        if (!code) return;
        var exact = state.allProducts.filter(function (p) {
          return p.sku.toLowerCase() === code || (p.barcode || '').toLowerCase() === code;
        })[0];
        if (!exact) {
          var list = filteredPosProducts();
          if (list.length === 1) exact = list[0];
        }
        if (exact) {
          e.preventDefault();
          if (addToCart(exact)) {
            $('pos-search').value = '';
            renderProductGrid();
            toast('Added ' + exact.name, 'ok');
          }
        }
      }
    });

    // Category filter click
    $('pos-categories').addEventListener('click', function (e) {
      var btn = e.target.closest('[data-cat]');
      if (!btn) return;
      state.selectedCategory = btn.getAttribute('data-cat');
      renderCategories();
      renderProductGrid();
    });

    // Product grid add click
    $('pos-product-grid').addEventListener('click', function (e) {
      var card = e.target.closest('[data-add-id]');
      if (!card || card.disabled) return;
      var id = Number(card.getAttribute('data-add-id'));
      var prod = state.allProducts.filter(function (p) { return p.id === id; })[0];
      if (prod) addToCart(prod);
    });

    // Cart item events
    $('cart-items').addEventListener('click', function (e) {
      var dec = e.target.closest('[data-qdec]');
      var inc = e.target.closest('[data-qinc]');
      var del = e.target.closest('[data-qdel]');
      if (dec) {
        var i = Number(dec.getAttribute('data-qdec'));
        if (state.cart[i].qty > 1) state.cart[i].qty = Math.round((state.cart[i].qty - 1) * 1000) / 1000;
        else state.cart.splice(i, 1);
        refreshCartQuote();
      } else if (inc) {
        var j = Number(inc.getAttribute('data-qinc'));
        var line = state.cart[j];
        var nextQ = Math.round((line.qty + 1) * 1000) / 1000;
        var avail = availableStockFor(line.product);
        if (!allowNegativeStock() && nextQ > avail + 1e-6) {
          toast('Only ' + printer.fmtQty(avail) + ' ' + line.product.unit + ' of ' + line.product.name + ' in stock', 'warn');
          return;
        }
        line.qty = nextQ;
        refreshCartQuote();
      } else if (del) {
        state.cart.splice(Number(del.getAttribute('data-qdel')), 1);
        refreshCartQuote();
      }
    });
    $('cart-items').addEventListener('change', function (e) {
      if (e.target.hasAttribute('data-qinp')) {
        var i = Number(e.target.getAttribute('data-qinp'));
        var v = Number(e.target.value);
        var line = state.cart[i];
        var avail = availableStockFor(line.product);
        if (v > 0) {
          if (!allowNegativeStock() && v > avail + 1e-6) {
            toast('Only ' + printer.fmtQty(avail) + ' ' + line.product.unit + ' of ' + line.product.name + ' in stock', 'warn');
            if (avail > 0) line.qty = avail;
            e.target.value = printer.fmtQty(line.qty);
          } else {
            line.qty = v;
          }
        } else {
          e.target.value = printer.fmtQty(line.qty);
        }
        setTimeout(refreshCartQuote, 0);
      } else if (e.target.hasAttribute('data-ldisc')) {
        var j = Number(e.target.getAttribute('data-ldisc'));
        state.cart[j].line_discount_paise = Math.max(0, Math.round(Number(e.target.value || 0) * 100));
        setTimeout(refreshCartQuote, 0);
      }
    });

    // Customer & GST toggles
    $('cart-customer').addEventListener('change', function () {
      var val = $('cart-customer').value;
      state.cartCustomerId = val ? Number(val) : null;
      if (state.cartCustomerId && state.settings) {
        var c = state.customers.filter(function (x) { return x.id === state.cartCustomerId; })[0];
        if (c && c.state_code && state.settings.state_code) {
          state.supplyType = c.state_code === state.settings.state_code ? 'intra' : 'inter';
          updateToggleButtons();
        }
      }
      refreshCartQuote();
    });
    $('toggle-supply-intra').addEventListener('click', function () {
      state.supplyType = 'intra'; updateToggleButtons(); refreshCartQuote();
    });
    $('toggle-supply-inter').addEventListener('click', function () {
      state.supplyType = 'inter'; updateToggleButtons(); refreshCartQuote();
    });
    $('toggle-tax-mode').addEventListener('click', function () {
      state.taxInclusive = !state.taxInclusive; updateToggleButtons(); refreshCartQuote();
    });

    // Bill discount
    $('cart-disc-type').addEventListener('change', function () {
      state.discountType = $('cart-disc-type').value;
      $('cart-disc-value').disabled = state.discountType === 'none';
      if (state.discountType === 'none') {
        state.discountValue = 0;
        $('cart-disc-value').value = '0';
      }
      refreshCartQuote();
    });
    $('cart-disc-value').addEventListener('input', function () {
      state.discountValue = Math.max(0, Number($('cart-disc-value').value || 0));
      refreshCartQuote();
    });

    $('btn-cart-clear').addEventListener('click', function () { clearCart(false); });
    $('btn-cart-hold').addEventListener('click', openHoldModal);
    $('btn-cart-add-cust').addEventListener('click', function () {
      openCustomerModal(null, function (saved) {
        api.listCustomers('').then(function (list) {
          state.customers = list || [];
          state.cartCustomerId = saved.id;
          renderCustomerDropdown();
          if (saved.state_code && state.settings && state.settings.state_code) {
            state.supplyType = saved.state_code === state.settings.state_code ? 'intra' : 'inter';
            updateToggleButtons();
          }
          refreshCartQuote();
        }).catch(function () {});
      });
    });
    $('btn-cart-pay').addEventListener('click', openCheckoutModal);
    $('btn-refresh-held').addEventListener('click', loadHeldBills);

    // Invoices
    $('btn-inv-filter').addEventListener('click', loadInvoices);
    $('inv-search').addEventListener('keydown', function (e) { if (e.key === 'Enter') loadInvoices(); });
    $('btn-inv-csv').addEventListener('click', function () {
      api.exportSalesCsv($('inv-from').value, $('inv-to').value).then(function (csv) {
        downloadCsv('tilvosmartbills_sales.csv', csv);
        toast('Sales CSV downloaded', 'ok');
      }).catch(function (err) { toast(err.message, 'err'); });
    });

    // Inventory
    document.querySelectorAll('[data-inv-tab]').forEach(function (t) {
      t.addEventListener('click', function () {
        state.invTab = t.getAttribute('data-inv-tab');
        document.querySelectorAll('[data-inv-tab]').forEach(function (x) { x.classList.toggle('active', x === t); });
        loadInventory();
      });
    });
    $('prod-search').addEventListener('input', loadInventory);
    $('prod-cat-filter').addEventListener('change', loadInventory);
    $('btn-prod-add').addEventListener('click', function () { openProductModal(null); });
    $('btn-prod-import').addEventListener('click', openCsvImportModal);
    $('btn-prod-export').addEventListener('click', function () {
      api.exportProductsCsv().then(function (csv) {
        downloadCsv('tilvosmartbills_products.csv', csv);
        toast('Products CSV downloaded', 'ok');
      }).catch(function (err) { toast(err.message, 'err'); });
    });

    // Customers
    $('cust-search').addEventListener('input', loadCustomersView);
    $('btn-cust-add').addEventListener('click', function () { openCustomerModal(null); });

    // Reports
    $('btn-rep-run').addEventListener('click', loadReport);
    $('btn-rep-today').addEventListener('click', function () {
      $('rep-from').value = todayIso();
      $('rep-to').value = todayIso();
      loadReport();
    });
    $('btn-rep-csv').addEventListener('click', function () {
      api.exportSalesCsv($('rep-from').value, $('rep-to').value).then(function (csv) {
        downloadCsv('tilvosmartbills_gst_sales_' + $('rep-from').value + '.csv', csv);
        toast('Report CSV downloaded', 'ok');
      }).catch(function (err) { toast(err.message, 'err'); });
    });

    // Expenses (Admin Only)
    $('btn-exp-filter').addEventListener('click', loadExpensesView);
    $('exp-search').addEventListener('keydown', function (e) { if (e.key === 'Enter') loadExpensesView(); });
    $('exp-cat-filter').addEventListener('change', loadExpensesView);
    $('btn-exp-add').addEventListener('click', function () { openExpenseModal(null); });
    $('btn-exp-csv').addEventListener('click', function () {
      api.exportExpensesCsv($('exp-from').value, $('exp-to').value).then(function (csv) {
        downloadCsv('tilvosmartbills_expenses.csv', csv);
        toast('Expenses CSV downloaded', 'ok');
      }).catch(function (err) { toast(err.message, 'err'); });
    });

    // Appearance preferences (Text Size saved to DB per user; App Size saved per user locally)
    function saveFontSizePref(val) {
      applyFontSize(val);
      if (!state.user) return;
      api.setFontSize(val).then(function (u) {
        state.user.font_size = u.font_size;
        updateProfilePopover();
        toast('Text size saved: ' + fontSizeLabel(u.font_size), 'ok');
      }).catch(function (err) { toast(err.message, 'err'); });
    }
    function saveAppSizePref(val) {
      applyAppSize(val, true);
      toast('App size set to ' + appSizeLabel(val), 'ok');
    }
    if ($('set-font-size')) {
      $('set-font-size').addEventListener('change', function () {
        saveFontSizePref($('set-font-size').value);
      });
    }
    document.querySelectorAll('[data-font-opt]').forEach(function (btn) {
      btn.addEventListener('click', function () {
        saveFontSizePref(btn.getAttribute('data-font-opt'));
      });
    });
    if ($('set-app-size')) {
      $('set-app-size').addEventListener('change', function () {
        saveAppSizePref($('set-app-size').value);
      });
    }
    document.querySelectorAll('[data-size-opt]').forEach(function (btn) {
      btn.addEventListener('click', function () {
        saveAppSizePref(btn.getAttribute('data-size-opt'));
      });
    });
    if ($('btn-appearance-reset')) {
      $('btn-appearance-reset').addEventListener('click', function () {
        applyAppSize('normal', true);
        applyFontSize('normal');
        if (state.user) {
          api.setFontSize('normal').then(function (u) {
            state.user.font_size = u.font_size;
            updateProfilePopover();
          }).catch(function () {});
        }
        toast('Appearance reset to defaults', 'ok');
      });
    }

    // Bug Report & Feedback
    if ($('feedback-form')) {
      $('feedback-form').addEventListener('submit', function (e) {
        e.preventDefault();
        api.submitFeedback({
          kind: $('fb-kind').value,
          title: $('fb-title').value,
          description: $('fb-desc').value,
          page_context: state.activeView || 'feedback',
          app_version: state.appVersion || '1.0.4'
        }).then(function () {
          $('fb-title').value = '';
          $('fb-desc').value = '';
          loadFeedbackView();
          toast('Thank you! Your report has been saved.', 'ok');
        }).catch(function (err) { toast(err.message, 'err'); });
      });
    }

    // Settings
    document.querySelectorAll('[data-set-tab]').forEach(function (t) {
      t.addEventListener('click', function () {
        var tab = t.getAttribute('data-set-tab');
        if ((tab === 'store' || tab === 'categories' || tab === 'updates') && !isAdmin()) {
          return toast('Administrator access required', 'warn');
        }
        if ((tab === 'users' || tab === 'backup' || tab === 'logs') && !isSuperAdmin()) {
          return toast('Super Admin access required', 'warn');
        }
        state.setTab = tab;
        applySettingsTabVisibility();
        if (state.setTab === 'categories') loadCategoriesManage();
        if (state.setTab === 'users') loadUsers();
        if (state.setTab === 'backup') loadBackupsView();
        if (state.setTab === 'logs') loadLogsView();
        if (state.setTab === 'updates') refreshUpdateStatus(false);
      });
    });

    $('btn-cat-add').addEventListener('click', function () { openCategoryModal(null); });

    $('settings-form').addEventListener('submit', function (e) {
      e.preventDefault();
      api.updateSettings({
        store_name: $('set-name').value,
        store_phone: $('set-phone').value,
        store_address: $('set-address').value,
        gstin: $('set-gstin').value.toUpperCase(),
        upi_id: $('set-upi').value,
        state_code: $('set-state-code').value,
        state_name: $('set-state-name').value,
        invoice_prefix: $('set-prefix').value,
        default_paper_size: $('set-paper').value,
        currency_symbol: $('set-currency').value || 'Rs.',
        tax_inclusive: $('set-inclusive').checked,
        round_off: $('set-roundoff').checked,
        show_bill_preview: $('set-show-preview').checked,
        require_refund_password: $('set-refund-pw').checked,
        allow_negative_stock: $('set-allow-neg-stock') ? $('set-allow-neg-stock').checked : false,
        receipt_footer: $('set-footer').value
      }).then(function (saved) {
        state.settings = saved;
        $('nav-store-name').textContent = saved.store_name;
        renderProductGrid();
        renderCartItems();
        toast('Store settings saved', 'ok');
      }).catch(function (err) { toast(err.message, 'err'); });
    });

    $('btn-user-add').addEventListener('click', function () { openUserModal(null); });
    if ($('backup-config-form')) {
      $('backup-config-form').addEventListener('submit', function (e) {
        e.preventDefault();
        api.saveBackupConfig({
          auto_enabled: $('backup-auto-enabled').checked,
          backup_dir: $('backup-dir').value,
          retention_days: Number($('backup-retention').value || 30)
        }).then(function () {
          loadBackupsView();
          toast('Backup schedule saved', 'ok');
        }).catch(function (err) { toast(err.message, 'err'); });
      });
    }
    if ($('btn-backup-refresh')) {
      $('btn-backup-refresh').addEventListener('click', loadBackupsView);
    }
    $('btn-backup-now').addEventListener('click', function () {
      api.backupDb($('backup-dir').value).then(function (path) {
        $('backup-result').textContent = 'Backup created at: ' + path;
        loadBackupsView();
        toast('Database backup saved', 'ok');
      }).catch(function (err) { toast(err.message, 'err'); });
    });

    // Application Logs (Super Admin only)
    if ($('btn-logs-refresh')) $('btn-logs-refresh').addEventListener('click', loadLogsView);
    if ($('logs-lines')) $('logs-lines').addEventListener('change', loadLogsView);
    if ($('logs-level')) $('logs-level').addEventListener('change', renderLogsContent);
    if ($('logs-cat')) $('logs-cat').addEventListener('change', renderLogsContent);
    if ($('logs-filter')) $('logs-filter').addEventListener('input', renderLogsContent);
    if ($('btn-logs-copy')) {
      $('btn-logs-copy').addEventListener('click', function () {
        var text = state.lastLogsText || '';
        if (!text) return toast('No log content to copy', 'warn');
        if (navigator.clipboard && navigator.clipboard.writeText) {
          navigator.clipboard.writeText(text).then(function () {
            toast('Logs copied to clipboard', 'ok');
          }).catch(function () { fallbackCopyText(text); });
        } else {
          fallbackCopyText(text);
        }
      });
    }
    function fallbackCopyText(text) {
      var ta = document.createElement('textarea');
      ta.value = text;
      ta.style.position = 'fixed';
      ta.style.opacity = '0';
      document.body.appendChild(ta);
      ta.focus();
      ta.select();
      try {
        document.execCommand('copy');
        toast('Logs copied to clipboard', 'ok');
      } catch (_e) {
        toast('Copy failed - use Download instead', 'warn');
      }
      document.body.removeChild(ta);
    }
    if ($('btn-logs-download')) {
      $('btn-logs-download').addEventListener('click', function () {
        var blob = new Blob([state.lastLogsText || ''], { type: 'text/plain;charset=utf-8;' });
        var url = URL.createObjectURL(blob);
        var a = document.createElement('a');
        a.href = url;
        a.download = 'tilvosmartbills.log';
        document.body.appendChild(a);
        a.click();
        document.body.removeChild(a);
        setTimeout(function () { URL.revokeObjectURL(url); }, 1000);
      });
    }
    if ($('btn-logs-clear')) {
      $('btn-logs-clear').addEventListener('click', function () {
        openModal(
          '<div class="modal-head"><h3>Clear Application Log</h3><button type="button" class="btn btn-ghost btn-sm" data-close-modal>X</button></div>' +
          '<div class="modal-body"><p class="small">Clear all existing lines from the application log file?</p></div>' +
          '<div class="modal-foot">' +
            '<button type="button" class="btn" data-close-modal>Cancel</button>' +
            '<button type="button" class="btn btn-danger" id="btn-confirm-clear-log">Clear Log</button>' +
          '</div>'
        );
        $('btn-confirm-clear-log').addEventListener('click', function () {
          api.clearLogs().then(function () {
            closeModal();
            loadLogsView();
            toast('Application log cleared', 'ok');
          }).catch(function (err) { toast(err.message, 'err'); });
        });
      });
    }

    // Software Updates tab controls
    if ($('btn-check-updates')) {
      $('btn-check-updates').addEventListener('click', function () {
        var btn = $('btn-check-updates');
        btn.disabled = true;
        btn.textContent = 'Checking...';
        if ($('upd-status-badge')) {
          $('upd-status-badge').className = 'badge badge-blue';
          $('upd-status-badge').textContent = 'Checking...';
        }
        api.checkUpdates().then(function (st) {
          renderUpdateUi(st);
          if (st.update_available && st.release) {
            toast('New version available: v' + st.release.version, 'ok');
            openUpdateDialog(st);
          } else if (st.error) {
            toast(st.error, 'warn');
          } else {
            toast('You are running the latest version', 'ok');
          }
        }).catch(function (err) {
          toast(err.message || 'Update check failed', 'err');
        }).finally(function () {
          btn.disabled = false;
          btn.textContent = 'Check for Updates Now';
        });
      });
    }
    if ($('btn-upd-install')) {
      $('btn-upd-install').addEventListener('click', function () { runInstallUpdate($('btn-upd-install')); });
    }
    if ($('btn-upd-skip')) {
      $('btn-upd-skip').addEventListener('click', function () {
        var ver = state.updateStatus && state.updateStatus.release ? state.updateStatus.release.version : '';
        if (!ver) return;
        api.skipUpdateVersion(ver).then(function (st) {
          renderUpdateUi(st);
          toast('Skipped v' + ver, 'ok');
        }).catch(function (err) { toast(err.message, 'err'); });
      });
    }
    if ($('btn-reset-skip')) {
      $('btn-reset-skip').addEventListener('click', function () {
        api.skipUpdateVersion('').then(function (st) {
          renderUpdateUi(st);
          toast('Skipped version cleared', 'ok');
        }).catch(function (err) { toast(err.message, 'err'); });
      });
    }
    if ($('update-settings-form')) {
      $('update-settings-form').addEventListener('submit', function (e) {
        e.preventDefault();
        api.saveUpdateSettings({
          repo: '',
          auto_check: $('upd-auto-check').checked
        }).then(function (st) {
          renderUpdateUi(st);
          toast('Update settings saved', 'ok');
        }).catch(function (err) { toast(err.message, 'err'); });
      });
    }

    // Global keyboard guard: preserve POS shortcuts and text editing in inputs,
    // block all web/browser navigation, reload, print, zoom, tab, and devtools shortcuts.
    document.addEventListener('keydown', function (e) {
      var k = (e.key || '').toLowerCase();
      var target = e.target;
      var tag = target && target.tagName ? target.tagName.toUpperCase() : '';
      var inputType = tag === 'INPUT' ? ((target.type || 'text').toLowerCase()) : '';
      var isTextEditable = (
        tag === 'TEXTAREA' ||
        (tag === 'INPUT' && inputType !== 'checkbox' && inputType !== 'radio' && inputType !== 'button' && inputType !== 'submit' && inputType !== 'reset') ||
        Boolean(target && target.isContentEditable)
      );
      var mod = e.ctrlKey || e.metaKey;

      if (e.key === 'Escape' && !$('modal-root').classList.contains('hidden')) {
        e.preventDefault();
        closeModal();
        return;
      }

      // POS shortcuts (without Ctrl/Meta/Alt)
      if (!mod && !e.altKey) {
        if (k === 'f2') {
          e.preventDefault();
          if (state.user) {
            switchView('pos');
            $('pos-search').focus();
          }
          return;
        }
        if (k === 'f4') {
          e.preventDefault();
          if (state.user && state.activeView === 'pos') openHoldModal();
          return;
        }
        if (k === 'f8') {
          e.preventDefault();
          if (state.user && state.activeView === 'pos' && state.cart.length) openCheckoutModal();
          return;
        }
      }

      // Block browser function keys (leave Alt+F4 for OS window close)
      if (
        k === 'f1' || k === 'f3' || k === 'f5' || k === 'f6' ||
        k === 'f7' || k === 'f9' || k === 'f10' || k === 'f11' || k === 'f12'
      ) {
        e.preventDefault();
        e.stopPropagation();
        return;
      }

      // Block Alt browser navigation and menu shortcuts
      if (e.altKey && !mod) {
        if (k === 'arrowleft' || k === 'arrowright' || k === 'home' || k === 'd' || k === 'e' || k === 'f') {
          e.preventDefault();
          e.stopPropagation();
          return;
        }
      }

      // Block Ctrl/Meta browser shortcuts (allow standard text editing inside editable fields)
      if (mod) {
        if (isTextEditable && !e.altKey) {
          if (!e.shiftKey && (k === 'c' || k === 'v' || k === 'x' || k === 'a' || k === 'z' || k === 'y')) {
            return;
          }
          if (e.shiftKey && k === 'z') {
            return;
          }
        }
        var blockCtrlShift = e.shiftKey && (
          k === 'i' || k === 'j' || k === 'c' || k === 'r' || k === 'n' ||
          k === 't' || k === 'b' || k === 'delete' || k === 'm' || k === 'k'
        );
        var blockCtrlKey = (
          k === 'r' || k === 'f' || k === 'g' || k === 'p' || k === 's' ||
          k === 'o' || k === 'u' || k === 'n' || k === 't' || k === 'w' ||
          k === 'h' || k === 'j' || k === 'd' || k === 'l' || k === 'k' ||
          k === 'e' || k === 'b' || k === 'i' || k === 'm' || k === 'q' ||
          k === '+' || k === '=' || k === '-' || k === '_' || k === '0' ||
          k === 'tab' || k === 'pageup' || k === 'pagedown' || k === 'f4' || k === 'f5' ||
          k === 'c' || k === 'v' || k === 'x' || k === 'a' || k === 'z' || k === 'y'
        );
        if (blockCtrlShift || blockCtrlKey) {
          e.preventDefault();
          e.stopPropagation();
          return;
        }
      }

      // Block Backspace browser navigation outside text inputs
      if (k === 'backspace' && !isTextEditable) {
        e.preventDefault();
        e.stopPropagation();
      }
    }, true);

    // Block browser right-click context menu
    document.addEventListener('contextmenu', function (e) {
      e.preventDefault();
    });

    // Block Ctrl+Wheel browser zoom
    document.addEventListener('wheel', function (e) {
      if (e.ctrlKey) {
        e.preventDefault();
      }
    }, { passive: false });

    // Prevent drag/drop of files or links from navigating away from the POS
    document.addEventListener('dragover', function (e) {
      e.preventDefault();
    });
    document.addEventListener('drop', function (e) {
      e.preventDefault();
    });
  }

  function showSetupOrLogin() {
    api.setupStatus().then(function (st) {
      if (st) {
        applyDemoBadge(st.demo_mode);
        applyAppMeta(st);
      }
      if (st && st.needs_setup) showSetup();
      else showLogin();
    }).catch(function () {
      showLogin();
    });
  }

  // Boot
  bindEvents();
  api.session().then(function (res) {
    if (res && res.user) enterApp(res.user, res.settings, res.db_path, res.demo_mode, res);
    else showSetupOrLogin();
  }).catch(function () {
    showSetupOrLogin();
  });
})();

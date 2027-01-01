/**
 * Tilvo Smart Bills Main Application Controller
 * ES2019 compatible for Windows 7 SP1 WebView2 109 / Chrome 109 / Firefox 115 ESR.
 */
(function () {
  'use strict';

  var api = window.PosApi;
  var printer = window.PosPrint;
  var ui = window.PosUi;

  var SIDEBAR_KEY = 'tilvosmartbills_sidebar_collapsed';
  var UPDATE_DIALOG_KEY = 'tilvosmartbills_update_dialog_boot';
  var APP_SIZE_KEY = 'tilvosmartbills_app_size';
  var CART_DRAFT_KEY = 'tilvosmartbills_cart_draft';

  var state = {
    user: null,
    settings: null,
    dbPath: '',
    appVersion: '3.0.1',
    appEdition: 'retail',
    appArch: 'x64',
    bootId: '',
    appSize: 'normal',
    updateStatus: null,
    updatePollTimer: null,
    updateBootPollTimer: null,
    updateInstallPollTimer: null,
    updateInstalling: false,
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
    roundOff: null, // null follows the store setting
    discountType: 'none',
    discountValue: 0,
    resumedHoldId: null,
    editingSaleId: null,
    editingInvoiceNo: '',
    editingNotes: '',
    editingPaymentMethod: 'cash',
    editingSplitAmounts: null,
    editingOriginalQtyByProduct: {},
    lastQuote: null,
    cartDraftReady: false,
    invoiceDate: null,
    selectedCustomerId: null,
    cdTab: 'purchases',
    selectedSupplierId: null,
    sdTab: 'products',
    currentSupplierDetail: null,
    logsTab: 'system',
    invTab: 'all',
    salesTab: 'invoices',
    repTab: 'summary',
    activeShift: null,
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

  function count(n) { return printer.addCommas(n || 0); }

  function boxQty(q) { return String(Math.round(Number(q || 0) * 1000) / 1000); }

  // Number boxes show 1,25,000 until they are clicked. Browsers refuse commas in a number box, so it
  // is a text box meanwhile; code that reads its value always gets the plain number.
  var boxValue = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value');

  function restBox(el) {
    if (el.type === 'number' && document.activeElement === el) return;
    var plain = el.value;
    var text = printer.addCommas(plain);
    if (text === plain) return editBox(el);
    el.type = 'text';
    boxValue.set.call(el, text);
  }

  function editBox(el) {
    if (el.type === 'number') return;
    var plain = el.value;
    el.type = 'number';
    boxValue.set.call(el, plain);
  }

  function adoptBoxes(root) {
    Array.prototype.forEach.call(root.querySelectorAll('input[type="number"]'), function (el) {
      if (el.commaBox) return;
      el.commaBox = true;
      Object.defineProperty(el, 'value', {
        configurable: true,
        get: function () {
          var v = boxValue.get.call(el);
          return el.type === 'text' ? v.replace(/,/g, '') : v;
        },
        set: function (v) {
          editBox(el);
          boxValue.set.call(el, v);
          restBox(el);
        }
      });
      el.classList.add('num-box');
      restBox(el);
    });
  }

  function startCommaBoxes() {
    adoptBoxes(document);
    new MutationObserver(function (changes) {
      changes.forEach(function (c) {
        Array.prototype.forEach.call(c.addedNodes, function (n) { if (n.nodeType === 1) adoptBoxes(n); });
      });
    }).observe(document.body, { childList: true, subtree: true });
    document.addEventListener('focusin', function (e) {
      var el = e.target;
      if (el.commaBox) editBox(el);
    }, true);
    document.addEventListener('focusout', function (e) {
      var el = e.target;
      if (el.commaBox) setTimeout(function () { restBox(el); }, 0);
    }, true);
  }

  function money(paise) {
    var n = Number(paise || 0);
    var neg = n < 0;
    var s = sym();
    var prefix = (s === 'Rs.' || /^[A-Za-z.]+$/.test(s)) ? (s + ' ') : s;
    return (neg ? '-' : '') + prefix + printer.fmtNum(Math.abs(n));
  }

  function parsePaiseExact(raw) {
    var s = String(raw == null ? '' : raw).trim().replace(/,/g, '');
    if (!s) return NaN;
    if (!/^-?\d+(\.\d+)?$/.test(s)) return NaN;
    var neg = s.charAt(0) === '-';
    var abs = neg ? s.slice(1) : s;
    var parts = abs.split('.');
    var whole = parseInt(parts[0] || '0', 10);
    var fracStr = parts[1] || '';
    var p2 = (fracStr + '000').slice(0, 3);
    var p = parseInt(p2.slice(0, 2), 10);
    var roundUp = parseInt(p2.charAt(2), 10) >= 5 ? 1 : 0;
    var total = whole * 100 + p + roundUp;
    if (!isFinite(total)) return NaN;
    return neg ? -total : total;
  }

  function todayIso() {
    var d = new Date();
    var m = String(d.getMonth() + 1).padStart(2, '0');
    var day = String(d.getDate()).padStart(2, '0');
    return d.getFullYear() + '-' + m + '-' + day;
  }

  function minusMonthsIso(months) {
    var d = new Date();
    var origDay = d.getDate();
    d.setDate(1);
    d.setMonth(d.getMonth() - months);
    var lastDay = new Date(d.getFullYear(), d.getMonth() + 1, 0).getDate();
    d.setDate(Math.min(origDay, lastDay));
    var m = String(d.getMonth() + 1).padStart(2, '0');
    var day = String(d.getDate()).padStart(2, '0');
    return d.getFullYear() + '-' + m + '-' + day;
  }

  var VIEW_TITLES = {
    pos: 'Billing',
    invoices: 'Invoices',
    inventory: 'Inventory',
    customers: 'Customers',
    'customer-detail': 'Customer Account',
    suppliers: 'Suppliers',
    'supplier-detail': 'Supplier Account',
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
    var val = user && user.username ? (storageGet(appSizeStorageKey(user)) || 'normal') : 'normal';
    var allowed = { compact: 1, normal: 1, large: 1, xlarge: 1 };
    return allowed[val] ? val : 'normal';
  }

  function showLook(look) {
    document.querySelectorAll('[data-look]').forEach(function (btn) {
      var active = look[btn.getAttribute('data-look')] === btn.getAttribute('data-look-val');
      btn.classList.toggle('active', active);
      btn.setAttribute('aria-pressed', active ? 'true' : 'false');
    });
  }

  function applyFontSize(fs) {
    var allowed = { small: 1, normal: 1, large: 1, xlarge: 1 };
    var val = allowed[fs] ? fs : 'normal';
    document.documentElement.setAttribute('data-font-size', val);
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
    document.querySelectorAll('[data-size-opt]').forEach(function (btn) {
      var active = btn.getAttribute('data-size-opt') === val;
      btn.classList.toggle('active', active);
      btn.setAttribute('aria-pressed', active ? 'true' : 'false');
    });
    if (persist && state.user && state.user.username) {
      storageSet(appSizeStorageKey(state.user), val);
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

  function toast(msg, kind, action) {
    var box = $('toast-container');
    // One failure often breaks several requests; say it once.
    for (var i = 0; i < box.children.length; i += 1) {
      if (!box.children[i].classList.contains('leaving') && box.children[i].firstChild.textContent === String(msg)) return;
    }
    var el = document.createElement('div');
    el.className = 'toast ' + (kind || '');
    var txt = document.createElement('span');
    txt.textContent = msg;
    el.appendChild(txt);
    if (action && action.label && typeof action.onClick === 'function') {
      var btn = document.createElement('button');
      btn.type = 'button';
      btn.className = 'btn btn-sm';
      btn.textContent = action.label;
      btn.addEventListener('click', function () {
        ui.removeToast(el);
        action.onClick();
      });
      el.appendChild(btn);
    }
    box.appendChild(el);
    setTimeout(function () { ui.removeToast(el); }, action ? 12000 : (kind === 'err' ? 6000 : 3200));
  }

  function confirmDialog(message, onOk, opts) {
    opts = opts || {};
    var returnFocus = document.activeElement;
    var prev = $('tilvo-confirm-overlay');
    if (prev && prev.parentNode) prev.parentNode.removeChild(prev);
    var ov = document.createElement('div');
    ov.id = 'tilvo-confirm-overlay';
    ov.className = 'modal-backdrop confirm-overlay';
    var danger = opts.danger !== false;
    var okLabel = opts.okLabel || 'Confirm';
    var title = opts.title || 'Please Confirm';
    ov.innerHTML =
      '<div class="modal-card" role="alertdialog" aria-modal="true" aria-labelledby="tcf-title" aria-describedby="tcf-text">' +
        '<div class="modal-head"><h3 id="tcf-title">' + esc(title) + '</h3><button type="button" class="btn btn-ghost btn-sm" id="tcf-close" aria-label="Close">' + ICONS.close + '</button></div>' +
        '<div class="modal-body"><p id="tcf-text" style="margin:0;line-height:1.45;">' + esc(message) + '</p></div>' +
        '<div class="modal-foot">' +
          '<button type="button" class="btn" id="tcf-cancel">Cancel</button>' +
          '<button type="button" class="btn ' + (danger ? 'btn-danger' : 'btn-primary') + '" id="tcf-ok">' + esc(okLabel) + '</button>' +
        '</div>' +
      '</div>';
    document.body.appendChild(ov);
    syncInert();
    function close() {
      document.removeEventListener('keydown', onKey, true);
      if (ov.parentNode) {
        ui.closeList(false);
        ui.ghost(ov);
        ov.parentNode.removeChild(ov);
      }
      syncInert();
      restoreFocus(returnFocus);
    }
    function onKey(e) {
      if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); close(); }
    }
    document.addEventListener('keydown', onKey, true);
    $('tcf-close').addEventListener('click', close);
    $('tcf-cancel').addEventListener('click', close);
    $('tcf-ok').addEventListener('click', function () {
      close();
      if (typeof onOk === 'function') onOk();
    });
    ov.addEventListener('click', function (e) {
      if (e.target === ov) close();
    });
    // focusCancel: for actions a barcode scanner's trailing Enter must not confirm.
    var focusId = opts.focusCancel ? 'tcf-cancel' : 'tcf-ok';
    setTimeout(function () { if ($(focusId)) $(focusId).focus(); }, 20);
  }

  var ICONS = {
    plus: '<svg class="ico" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round"><line x1="8" y1="3" x2="8" y2="13"/><line x1="3" y1="8" x2="13" y2="8"/></svg>',
    minus: '<svg class="ico" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round"><line x1="3" y1="8" x2="13" y2="8"/></svg>',
    close: '<svg class="ico" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round"><line x1="4" y1="4" x2="12" y2="12"/><line x1="12" y1="4" x2="4" y2="12"/></svg>',
    filter: '<svg class="ico" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-linecap="round"><path d="M2.5 4.5h11M4.5 8h7M6.5 11.5h3"/></svg>',
    columns: '<svg class="ico" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-linejoin="round"><rect x="2" y="2.5" width="12" height="11" rx="2.5"/><path d="M6 2.5v11M10 2.5v11"/></svg>',
    refresh: '<svg class="ico" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"><path d="M13.5 8a5.5 5.5 0 1 1-1.7-4L13.5 5.5M13.5 2.3v3.2h-3.2"/></svg>',
    prev: '<svg class="ico" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"><path d="M9.8 3.8L5.6 8l4.2 4.2"/></svg>',
    next: '<svg class="ico" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"><path d="M6.2 3.8L10.4 8l-4.2 4.2"/></svg>',
    edit: '<svg class="ico" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><path d="M10.8 2.7a1.6 1.6 0 0 1 2.3 0l.2.2a1.6 1.6 0 0 1 0 2.3L5.9 12.6l-3.2.7.7-3.2z"/><path d="M9.4 4.1l2.5 2.5"/></svg>',
    adjust: '<svg class="ico" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><path d="M5 2.2v5.6M2.2 5h5.6M8.8 11.2h5M3.2 13.2l9.6-10.4"/></svg>',
    history: '<svg class="ico" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><path d="M2.6 6.2A5.7 5.7 0 1 1 2.3 8.6"/><path d="M2.2 3v3.3h3.3M8 5v3.2l2.2 1.4"/></svg>',
    trash: '<svg class="ico" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><polyline points="2.5 4.5 13.5 4.5"/><path d="M5.5 4.5V3a1 1 0 0 1 1-1h3a1 1 0 0 1 1 1v1.5"/><path d="M4 4.5l.8 9a1 1 0 0 0 1 .9h4.4a1 1 0 0 0 1-.9l.8-9"/></svg>'
  };

  // ---- List controls: refresh, filter, columns and pages, the same on every main list ----
  // The rows stay as the loaders draw them; this only hides the ones that are not wanted.

  var tables = {};
  var TABLE_PAGE_SIZES = [25, 50, 100];
  var UNSORTED_COLUMNS = ['Actions', 'Notes', 'Notes / CN', 'Details', 'Error & Details', 'Title & Details'];

  // How many records a loader should ask for. "Load older" raises it.
  function tableLimit(id) { return tables[id].limit; }

  function setupTables() {
    function add(id, load, filters, limits) {
      var body = $(id);
      var wrap = body.closest('.table-wrap');
      var t = tables[id] = {
        id: id, body: body, table: body.closest('table'), load: load, filterNames: filters,
        limit: limits ? limits[0] : 0, maxLimit: limits ? limits[1] : 0,
        page: 1, filters: {}, hidden: [], sort: null
      };
      t.bar = document.createElement('div');
      t.bar.className = 'tt-bar';
      t.bar.innerHTML =
        '<span class="small muted tt-updated"></span>' +
        (filters.length ? '<button type="button" class="btn btn-sm" data-tt="filter" aria-expanded="false">' + ICONS.filter + '<span>Filter</span></button>' : '') +
        '<button type="button" class="btn btn-sm" data-tt="columns" aria-expanded="false">' + ICONS.columns + '<span>Columns</span></button>' +
        '<button type="button" class="btn btn-sm" data-tt="refresh">' + ICONS.refresh + 'Refresh</button>' +
        '<div class="tt-menu hidden"></div>';
      Array.prototype.forEach.call(t.table.tHead.rows[0].cells, function (th) {
        if (UNSORTED_COLUMNS.indexOf(th.textContent.trim()) >= 0) return;
        th.innerHTML = '<button type="button" class="tt-sort">' + th.innerHTML.trim() +
          '<svg viewBox="0 0 8 12" aria-hidden="true"><path d="M4 1l3 4H1z"/><path d="M4 11l3-4H1z"/></svg></button>';
      });
      t.table.tHead.addEventListener('click', function (e) {
        var btn = e.target.closest('.tt-sort');
        if (btn) sortTable(t, btn.textContent.trim());
      });
      t.foot = document.createElement('div');
      t.foot.className = 'tt-foot';
      t.foot.innerHTML =
        '<span class="small tt-info"></span><span class="tt-acts"></span>' +
        '<div class="tt-pages hidden">' +
          '<label class="small">Rows <select class="select">' + TABLE_PAGE_SIZES.map(function (n) { return '<option>' + n + '</option>'; }).join('') + '</select></label>' +
          '<div class="tt-pager" role="group" aria-label="Pages">' +
            '<button type="button" class="tt-num" data-tt="prev" aria-label="Previous page">' + ICONS.prev + '</button>' +
            '<div class="tt-nums"></div>' +
            '<button type="button" class="tt-num" data-tt="next" aria-label="Next page">' + ICONS.next + '</button>' +
          '</div>' +
        '</div>';
      wrap.parentNode.insertBefore(t.bar, wrap);
      wrap.parentNode.insertBefore(t.foot, wrap.nextSibling);
      t.menu = t.bar.querySelector('.tt-menu');
      t.bar.addEventListener('click', function (e) { onTableBarClick(t, e); });
      t.menu.addEventListener('change', function (e) { onTableMenuChange(t, e.target); });
      t.foot.addEventListener('click', function (e) { onTableFootClick(t, e); });
      t.foot.addEventListener('change', function (e) {
        storageSet('tilvo_rows_per_page', e.target.value);
        t.page = 1;
        renderTable(t);
      });
      t.observer = new MutationObserver(function () {
        t.bar.querySelector('[data-tt=refresh]').disabled = false;
        t.bar.querySelector('.tt-updated').textContent = body.rows.length
          ? 'Updated ' + new Date().toLocaleTimeString([], { hour: '2-digit', minute: '2-digit', second: '2-digit' }) : '';
        renderTable(t);
      });
      t.observer.observe(body, { childList: true });
    }
    function customer() { loadCustomerDetailView(state.selectedCustomerId); }
    function supplier() { loadSupplierDetailView(state.selectedSupplierId); }

    add('invoices-tbody', loadInvoices, ['Cashier', 'Payment', 'Status'], [300, 50000]);
    add('refund-requests-tbody', loadRefundRequestsView, ['Type', 'Requested By']);
    add('inventory-tbody', loadInventory, ['Supplier', 'GST', 'Status']);
    add('purchases-tbody', loadStockPurchasesView, ['Supplier / Receiver', 'Status'], [300, 5000]);
    add('movements-tbody', loadInventory, ['Reason', 'By'], [300, 50000]);
    add('customers-tbody', loadCustomersView, ['State', 'Balance Due']);
    add('cd-sales-tbody', customer, ['Method', 'Status']);
    add('cd-payments-tbody', customer, ['Method', 'Recorded By']);
    add('suppliers-page-tbody', loadSuppliersPage, ['Balance Due']);
    add('sd-products-tbody', supplier, ['Category']);
    add('sd-bills-tbody', supplier, ['Status']);
    add('sd-payments-tbody', supplier, ['Method', 'Recorded By']);
    add('dayend-history-tbody', loadDayEndView, ['Closed By'], [90, 5000]);
    add('rep-shifts-tbody', loadShiftHistoryView, ['User', 'Status'], [100, 5000]);
    add('expenses-tbody', loadExpensesView, ['Status'], [300, 50000]);
    add('feedback-tbody', loadFeedbackView, ['Type', 'Status']);
    add('categories-tbody', loadCategoriesManage, []);
    add('users-tbody', loadUsers, ['Role', 'Status']);
    add('backups-tbody', loadBackupsView, ['Type']);
    add('activity-tbody', loadActivityLogsView, ['Role'], [300, 5000]);
    add('errors-tbody', loadErrorReportsView, ['Source', 'Status']);

    // A new search, date or tab starts again at the first page.
    function firstPage(e) {
      var el = e.target;
      if (!el.closest || el.closest('.tt-bar, .tt-foot') || (e.type === 'click' && !el.closest('.sub-tab'))) return;
      var panel = el.closest('.view-panel');
      if (!panel) return;
      eachTable(function (t) {
        if (t.page > 1 && panel.contains(t.body)) { t.page = 1; renderTable(t); }
      });
    }
    ['input', 'change', 'click'].forEach(function (type) { document.addEventListener(type, firstPage); });
    document.addEventListener('click', function (e) {
      // Opening or using a select list inside the menu is not a click outside it
      if (document.querySelector('.pop-list') || (e.target.closest && e.target.closest('.pop-list, .pop-catch'))) return;
      eachTable(function (t) { if (!t.bar.contains(e.target)) closeTableMenu(t); });
    });
    document.addEventListener('keydown', function (e) {
      if (e.key !== 'Escape') return;
      eachTable(function (t) {
        var opener = t.menu.contains(document.activeElement) && t.bar.querySelector('[aria-expanded=true]');
        closeTableMenu(t);
        if (opener) opener.focus();
      });
    });
    ui.watchGroups(document);
  }

  function eachTable(fn) {
    Object.keys(tables).forEach(function (id) { fn(tables[id]); });
  }

  // Back to the start, for the lists whose id begins with `prefix`: another customer, or another user signing in.
  function resetTables(prefix) {
    eachTable(function (t) {
      if (t.id.indexOf(prefix) !== 0) return;
      t.page = 1;
      t.filters = {};
      t.sort = null;
      try { t.hidden = JSON.parse(storageGet(tableColumnsKey(t))) || []; } catch (_) { t.hidden = []; }
      if (!Array.isArray(t.hidden)) t.hidden = [];
      closeTableMenu(t);
      renderTable(t);
    });
  }

  function tableColumnsKey(t) {
    return 'tilvo_cols_' + (state.user ? state.user.username : '') + '_' + t.id;
  }

  // Columns this user has. `cell` is the place in a row, which has no cell for a column hidden by role.
  function tableColumns(t) {
    var cell = 0;
    return Array.prototype.map.call(t.table.tHead.rows[0].cells, function (th, i) {
      if (th.classList.contains('hidden')) return null;
      return { name: th.textContent.trim(), th: i, cell: cell++ };
    }).filter(Boolean);
  }

  // What a cell counts as in a filter: "Partial (Due Rs. 40.00)" is "Partial".
  function tableCellValue(col, row) {
    var td = row.cells[col.cell];
    if (!td) return '';
    var text = ((td.querySelector('.badge') || td.firstChild || td).textContent || '').trim();
    if (col.name === 'Balance Due') {
      return /^Adv/.test(text) ? 'Advance' : (/[1-9]/.test(text) ? 'Balance due' : 'Nothing due');
    }
    if (col.name === 'Reason') text = text.split(' - ')[0]; // without the note
    return text.replace(/\s*\(.*$/, '') || '-';
  }

  function tableRows(t) {
    return Array.prototype.filter.call(t.body.rows, function (r) {
      return !(r.cells.length === 1 && r.cells[0].hasAttribute('colspan')); // "Nothing found" message
    });
  }

  function renderTable(t) {
    var cols = tableColumns(t);
    for (var n = 0; n < t.table.tHead.rows[0].cells.length; n++) {
      t.table.classList.remove('tt-th-' + (n + 1), 'tt-td-' + (n + 1));
    }
    cols.forEach(function (c) {
      if (t.hidden.indexOf(c.name) < 0) return;
      t.table.classList.add('tt-th-' + (c.th + 1), 'tt-td-' + (c.cell + 1));
    });

    var rows = sortRows(t, cols, tableRows(t));
    var active = cols.filter(function (c) { return t.filters[c.name]; });
    var shown = !active.length ? rows : rows.filter(function (r) {
      return active.every(function (c) { return tableCellValue(c, r) === t.filters[c.name]; });
    });
    var size = Number(storageGet('tilvo_rows_per_page'));
    if (TABLE_PAGE_SIZES.indexOf(size) < 0) size = TABLE_PAGE_SIZES[0];
    var pages = Math.max(1, Math.ceil(shown.length / size));
    t.page = Math.min(t.page, pages);
    var from = (t.page - 1) * size;
    if (shown !== rows || rows.length > size) {
      rows.forEach(function (r) { r.classList.add('tt-off'); });
      shown.slice(from, from + size).forEach(function (r) { r.classList.remove('tt-off'); });
    } else {
      rows.forEach(function (r) { r.classList.remove('tt-off'); });
    }
    var lastRow = shown[Math.min(from + size, shown.length) - 1];
    rows.forEach(function (r) { r.classList.toggle('tt-last', r === lastRow); });

    var filterBtn = t.bar.querySelector('[data-tt=filter]');
    if (filterBtn) {
      filterBtn.lastChild.textContent = 'Filter' + (active.length ? ' (' + active.length + ')' : '');
      filterBtn.classList.toggle('is-on', active.length > 0);
    }
    var hiddenCount = cols.filter(function (c) { return t.hidden.indexOf(c.name) >= 0; }).length;
    t.bar.querySelector('[data-tt=columns]').lastChild.textContent = 'Columns' + (hiddenCount ? ' (' + (cols.length - hiddenCount) + '/' + cols.length + ')' : '');

    var more = t.limit && rows.length >= t.limit;
    var canLoad = more && t.limit < t.maxLimit;
    var button = function (act, label) {
      return '<button type="button" class="btn btn-sm" data-tt="' + act + '">' + label + '</button>';
    };
    t.foot.querySelector('.tt-info').innerHTML = !rows.length ? '' :
      (shown.length
        ? count(from + 1) + '-' + count(Math.min(from + size, shown.length)) + ' of ' + count(shown.length) + (active.length ? ' matching' : '')
        : 'Nothing matches the filter') +
      (more ? ' <span class="muted">(latest ' + count(rows.length) + ' records loaded)</span>' : '');
    t.foot.querySelector('.tt-acts').innerHTML = !rows.length ? '' :
      (active.length ? button('clear', 'Clear filter') : '') + (canLoad ? button('older', 'Load older') : '');
    t.foot.querySelector('.tt-pages').classList.toggle('hidden', rows.length <= TABLE_PAGE_SIZES[0]);
    t.foot.querySelector('select').value = String(size);
    t.foot.querySelector('[data-tt=prev]').disabled = t.page <= 1;
    t.foot.querySelector('[data-tt=next]').disabled = t.page >= pages;
    // Drawn only when they change, so the highlight can slide from one to the next
    var nums = t.page + '/' + pages;
    if (t.nums !== nums) {
      t.nums = nums;
      t.foot.querySelector('.tt-nums').innerHTML = pageSlots(t.page, pages).map(function (n) {
        if (!n) return '<span class="tt-gap" aria-hidden="true">...</span>';
        var on = n === t.page;
        return '<button type="button" class="tt-num' + (on ? ' active' : '') + '" data-tt="page" data-page="' + n + '" aria-label="Page ' + n + '"' + (on ? ' aria-current="page"' : '') + '>' + n + '</button>';
      }).join('');
    }
  }

  // First click: smallest first. Second: largest first. Third: the usual order again.
  function sortTable(t, name) {
    var dir = !t.sort || t.sort.name !== name ? 1 : (t.sort.dir === 1 ? -1 : 0);
    t.sort = dir ? { name: name, dir: dir } : null;
    t.page = 1;
    renderTable(t);
  }

  // Puts the rows in the chosen order and returns them. Only what is loaded is sorted.
  function sortRows(t, cols, rows) {
    rows.forEach(function (r, i) { if (r.ttIndex === undefined) r.ttIndex = i; }); // the usual order
    var col = t.sort && cols.filter(function (c) { return c.name === t.sort.name; })[0];
    Array.prototype.forEach.call(t.table.tHead.rows[0].cells, function (th, i) {
      if (col && col.th === i) th.setAttribute('aria-sort', t.sort.dir > 0 ? 'ascending' : 'descending');
      else th.removeAttribute('aria-sort');
    });
    var collator = new Intl.Collator(undefined, { numeric: true, sensitivity: 'base' });
    var sorted = rows.map(function (r) { return { row: r, key: col ? sortKey(r.cells[col.cell]) : null }; });
    sorted.sort(function (a, b) {
      var order = 0;
      if (a.key === null || b.key === null) order = (a.key === null) - (b.key === null); // empty ones last, both ways
      else order = t.sort.dir * (typeof a.key === 'number' ? a.key - b.key : collator.compare(a.key, b.key));
      return order || a.row.ttIndex - b.row.ttIndex;
    });
    sorted = sorted.map(function (s) { return s.row; });
    if (sorted.some(function (r, i) { return r !== rows[i]; })) {
      var all = document.createDocumentFragment();
      sorted.forEach(function (r) { all.appendChild(r); });
      t.body.appendChild(all);
      t.observer.takeRecords(); // moved, not reloaded
    }
    return sorted;
  }

  // Amounts and quantities are the right-aligned cells. Dates are year-first, so they sort as text.
  function sortKey(td) {
    var text = td ? td.textContent.trim() : '';
    if (!text || text === '-') return null;
    if (!td.classList.contains('text-right')) return text;
    var m = /^([+-]?)\s*(\d[\d,]*\.?\d*)\s*(KB|MB)?/.exec(text.replace(/^Adv\s+/, '-').replace(sym(), ''));
    if (!m) return null;
    return (m[1] === '-' ? -1 : 1) * Number(m[2].replace(/,/g, '')) * (m[3] === 'MB' ? 1048576 : (m[3] === 'KB' ? 1024 : 1));
  }

  // Page numbers to show, 0 for a gap. Always 7 places on long lists, so the arrows stay put.
  function pageSlots(page, pages) {
    var all = [];
    for (var n = 1; n <= pages; n++) all.push(n);
    if (pages <= 7) return all;
    if (page <= 4) return [1, 2, 3, 4, 5, 0, pages];
    if (page >= pages - 3) return [1, 0].concat(all.slice(-5));
    return [1, 0, page - 1, page, page + 1, 0, pages];
  }

  function closeTableMenu(t) {
    if (t.menu.classList.contains('hidden')) return;
    t.menu.classList.add('hidden');
    t.menu.innerHTML = '';
    t.bar.querySelectorAll('[aria-expanded]').forEach(function (b) { b.setAttribute('aria-expanded', 'false'); });
  }

  function onTableBarClick(t, e) {
    var btn = e.target.closest('[data-tt]');
    if (!btn) return;
    var act = btn.getAttribute('data-tt');
    if (act === 'refresh') {
      closeTableMenu(t);
      ui.replay(btn.querySelector('.ico'), 'spin-once');
      btn.disabled = true; // until the new rows arrive, or for a while if they do not
      setTimeout(function () { btn.disabled = false; }, 5000);
      return t.load();
    }
    if (act === 'all-columns') {
      t.hidden = [];
      storageRemove(tableColumnsKey(t));
      closeTableMenu(t);
      return renderTable(t);
    }
    if (act === 'clear') {
      t.filters = {};
      t.page = 1;
      closeTableMenu(t);
      return renderTable(t);
    }
    var wasOpen = btn.getAttribute('aria-expanded') === 'true';
    closeTableMenu(t);
    if (wasOpen) return;
    btn.setAttribute('aria-expanded', 'true');
    t.menu.innerHTML = act === 'filter' ? tableFilterHtml(t) : tableColumnsHtml(t);
    t.menu.style.right = Math.max(0, t.bar.clientWidth - btn.offsetLeft - btn.offsetWidth) + 'px';
    t.menu.classList.remove('hidden');
    var first = t.menu.querySelector('select, input');
    if (first) first.focus();
  }

  function tableFilterHtml(t) {
    var rows = tableRows(t);
    return tableColumns(t).filter(function (c) { return t.filterNames.indexOf(c.name) >= 0; }).map(function (c) {
      var values = t.filters[c.name] ? [t.filters[c.name]] : [];
      var seen = {};
      values.forEach(function (v) { seen['v' + v] = true; });
      rows.forEach(function (r) {
        var v = tableCellValue(c, r);
        if (!seen['v' + v]) { seen['v' + v] = true; values.push(v); }
      });
      values.sort(function (a, b) { return a.localeCompare(b, undefined, { numeric: true }); });
      return '<label class="field"><span>' + esc(c.name) + '</span><select class="select" data-tt-filter="' + esc(c.name) + '"><option value="">All</option>' +
        values.map(function (v) {
          return '<option value="' + esc(v) + '"' + (t.filters[c.name] === v ? ' selected' : '') + '>' + esc(v) + '</option>';
        }).join('') + '</select></label>';
    }).join('') + '<button type="button" class="btn btn-sm" data-tt="clear">Clear filter</button>';
  }

  function tableColumnsHtml(t) {
    return '<div class="tt-checks">' + tableColumns(t).filter(function (c) { return c.name !== 'Actions'; }).map(function (c) {
      return '<label class="tt-check">' + esc(c.name) + '<input type="checkbox" class="switch" role="switch" data-tt-col="' + esc(c.name) + '"' + (t.hidden.indexOf(c.name) < 0 ? ' checked' : '') + ' /></label>';
    }).join('') + '</div><button type="button" class="btn btn-sm" data-tt="all-columns">Show all</button>';
  }

  function onTableMenuChange(t, el) {
    if (el.hasAttribute('data-tt-filter')) {
      t.filters[el.getAttribute('data-tt-filter')] = el.value;
      t.page = 1;
      return renderTable(t);
    }
    if (!t.menu.querySelector('[data-tt-col]:checked')) {
      el.checked = true;
      return toast('Keep at least one column', 'warn');
    }
    var name = el.getAttribute('data-tt-col');
    t.hidden = t.hidden.filter(function (n) { return n !== name; });
    if (!el.checked) t.hidden.push(name);
    storageSet(tableColumnsKey(t), JSON.stringify(t.hidden));
    renderTable(t);
  }

  function onTableFootClick(t, e) {
    var btn = e.target.closest('[data-tt]');
    if (!btn) return;
    var act = btn.getAttribute('data-tt');
    if (act === 'older') {
      btn.disabled = true;
      t.limit = Math.min(t.limit * 4, t.maxLimit);
      return t.load();
    }
    var was = t.page;
    if (act === 'clear') { t.filters = {}; t.page = 1; }
    else t.page = act === 'page' ? Number(btn.getAttribute('data-page')) : was + (act === 'next' ? 1 : -1);
    renderTable(t);
    if (act !== 'clear' && t.page !== was) ui.replay(t.body, t.page > was ? 'turn-next' : 'turn-prev');
    // The numbers were drawn again, and the arrows stop at each end: keep the keyboard here.
    var current = t.foot.querySelector('[aria-current=page]');
    if (t.page !== was) ui.replay(current, 'num-on');
    if (current && (act === 'page' || btn.disabled)) current.focus();
  }

  function isModalOpen() {
    return !$('modal-root').classList.contains('hidden');
  }

  // Small windows that sit on top of any dialog.
  function isOverlayOpen() {
    return Boolean($('tilvo-confirm-overlay') || $('error-report-overlay'));
  }

  // Only the topmost dialog may take clicks, keys or focus.
  function syncInert() {
    var confirmOpen = isOverlayOpen();
    var blocked = confirmOpen || isModalOpen();
    $('app-shell').inert = blocked;
    $('login-screen').inert = blocked;
    $('modal-root').inert = confirmOpen;
  }

  // Put focus back after a dialog closes. On Billing, fall back to the search box
  // rather than a product card, where a stray Enter would add another unit.
  function restoreFocus(el) {
    var root = $('modal-root');
    if (isModalOpen()) {
      if (!el || !root.contains(el)) el = root.querySelector('.modal');
    } else if (state.activeView === 'pos' && (!el || !el.offsetParent || $('pos-product-grid').contains(el))) {
      el = $('pos-search');
    }
    if (el && el.offsetParent) el.focus();
  }

  function setBusy(btn, busy) {
    btn.disabled = busy;
    btn.classList.toggle('is-loading', busy);
  }

  var modalReturnFocus = null;
  var modalDirty = false; // the open dialog has unsaved input

  function openModal(html, size) {
    var root = $('modal-root');
    var isStep = isModalOpen(); // replaces the open dialog, as preview -> payment does
    ui.closeList(true);
    if (!isStep) modalReturnFocus = document.activeElement;
    modalDirty = false;
    var cls = size === 'xl' ? ' modal-xl' : (size ? ' modal-lg' : '');
    if (isStep) cls += ' is-step';
    root.innerHTML = '<div class="modal' + cls + '" tabindex="-1" role="dialog" aria-modal="true">' + html + '</div>';
    var heading = root.querySelector('.modal-head h3');
    if (heading) {
      heading.id = heading.id || 'modal-title';
      root.firstElementChild.setAttribute('aria-labelledby', heading.id);
    }
    root.querySelectorAll('.modal-head [data-close-modal]').forEach(function (b) { b.setAttribute('aria-label', 'Close'); });
    root.classList.remove('hidden');
    syncInert();
    // Focus the dialog itself, not a button, so a scanner's Enter does nothing.
    root.firstElementChild.focus();
  }

  function closeModal() {
    var root = $('modal-root');
    var wasOpen = isModalOpen();
    modalDirty = false;
    ui.closeList(false);
    if (wasOpen) ui.ghost(root);
    root.classList.add('hidden');
    root.innerHTML = '';
    syncInert();
    if (wasOpen) restoreFocus(modalReturnFocus);
    modalReturnFocus = null;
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

  function storageRemove(k) {
    try { localStorage.removeItem(k); } catch (_) {}
  }

  function applyAppMeta(meta) {
    if (!meta) return;
    if (meta.app_version) state.appVersion = String(meta.app_version);
    if (meta.app_edition) state.appEdition = String(meta.app_edition);
    if (meta.app_arch) state.appArch = String(meta.app_arch);
    if (meta.boot_id) state.bootId = String(meta.boot_id);
    if ($('sidebar-version')) $('sidebar-version').textContent = 'v' + state.appVersion;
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
    if (state.updateInstalling) {
      toast('An update installation is already in progress', 'warn');
      return;
    }
    state.updateInstalling = true;
    if (state.updateInstallPollTimer) {
      clearTimeout(state.updateInstallPollTimer);
      state.updateInstallPollTimer = null;
    }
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
        var maxExitAttempts = 15; // ~22s waiting for old instance to close
        var restartAttempts = 0;
        var maxRestartAttempts = 35; // ~42s waiting for new instance to come back up
        var sawExit = false;

        function pollForRestart() {
          if (!state.updateInstalling) return;
          if (!sawExit) {
            attempts += 1;
          } else {
            restartAttempts += 1;
          }
          api.health().then(function (h) {
            if (h && (sawExit || (oldBoot && h.boot_id && h.boot_id !== oldBoot))) {
              state.updateInstalling = false;
              state.updateInstallPollTimer = null;
              if (btnEl) btnEl.textContent = 'Updated!';
              setRestartStatusBox(
                statusHost,
                'Update installed! Reloading Tilvo Smart Bills ' + targetVer + '...',
                'done'
              );
              setTimeout(function () { window.location.reload(); }, 600);
              return;
            }
            if (attempts >= maxExitAttempts) {
              state.updateInstalling = false;
              state.updateInstallPollTimer = null;
              if (btnEl) {
                btnEl.disabled = false;
                btnEl.textContent = 'Retry Install';
              }
              setRestartStatusBox(
                statusHost,
                'This window is still connected to the old instance after 22s. Please check Settings -> Logs (as Super Admin), or close and reopen Tilvo Smart Bills to finish installing.',
                'err'
              );
              toast('Restart timed out - check Settings -> Logs', 'warn');
              return;
            }
            setRestartStatusBox(
              statusHost,
              'Waiting for old app instance to close (' + attempts + '/' + maxExitAttempts + ')...',
              ''
            );
            state.updateInstallPollTimer = setTimeout(pollForRestart, 1500);
          }).catch(function () {
            sawExit = true;
            if (restartAttempts >= maxRestartAttempts) {
              state.updateInstalling = false;
              state.updateInstallPollTimer = null;
              if (btnEl) {
                btnEl.disabled = false;
                btnEl.textContent = 'Reload App';
                btnEl.onclick = function () { window.location.reload(); };
              }
              setRestartStatusBox(
                statusHost,
                'Old instance closed cleanly. If Tilvo Smart Bills ' + targetVer + ' did not open automatically, click "Reload App" or reopen it from your desktop shortcut.',
                'done'
              );
              return;
            }
            if (btnEl) btnEl.textContent = 'Installing...';
            setRestartStatusBox(
              statusHost,
              'Old instance closed. Installing ' + targetVer + ' and waiting for the new app to start (' + restartAttempts + '/' + maxRestartAttempts + ')...',
              ''
            );
            state.updateInstallPollTimer = setTimeout(pollForRestart, 1200);
          });
        }
        state.updateInstallPollTimer = setTimeout(pollForRestart, 1000);
      } else {
        state.updateInstalling = false;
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
      state.updateInstalling = false;
      setRestartStatusBox(statusHost, err.message || 'Update failed', 'err');
      showError(err, 'Update failed');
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
        '<button type="button" class="btn btn-ghost btn-sm" data-close-modal>' + ICONS.close + '</button>' +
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
      }).catch(function (err) { showError(err); });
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

  function showRestoreForm(on) {
    $('setup-form').classList.toggle('hidden', on);
    $('restore-form').classList.toggle('hidden', !on);
    $('login-subtitle').textContent = on ? 'Restore From Backup' : 'Initial Store Setup';
    $(on ? 'rs-file' : 'su-store').focus();
  }

  function showSetup() {
    state.user = null;
    $('app-shell').classList.add('hidden');
    $('login-screen').classList.remove('hidden');
    $('login-form').classList.add('hidden');
    $('setup-form').classList.remove('hidden');
    $('login-subtitle').textContent = 'Initial Store Setup';
    $('login-card-box').classList.remove('checking');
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
    $('login-card-box').classList.remove('checking');
    $('login-card-box').style.maxWidth = '';
    setTimeout(function () {
      // Someone may already be typing: a password must not end up in the username box.
      if (!$('login-form').contains(document.activeElement)) $('login-username').focus();
    }, 60);
  }

  function enterApp(user, settings, dbPath, demoMode, meta) {
    var resumeBill = state.expiredUserId === user.id && state.cart.length > 0;
    state.user = user;
    state.cartDraftReady = false;
    state.settings = settings;
    state.dbPath = (user && user.role === 'superadmin' && dbPath) ? dbPath : '';
    state.taxInclusive = resumeBill ? state.expiredTaxInclusive : Boolean(settings.tax_inclusive);
    if (demoMode !== undefined) applyDemoBadge(demoMode);
    if (meta) applyAppMeta(meta);
    showLook(ui.loadLook(user && user.username));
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

    resetTables('');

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

    if (state.expiredUserId && !resumeBill) clearCart(false); // never hand a bill to another user
    state.expiredUserId = null;
    updateToggleButtons();
    state.activeView = 'pos';
    if ($('app-page-title')) $('app-page-title').textContent = VIEW_TITLES.pos;
    document.querySelectorAll('.nav-btn').forEach(function (btn) {
      var isAct = btn.getAttribute('data-view') === 'pos';
      btn.classList.toggle('active', isAct);
      if (isAct) btn.setAttribute('aria-current', 'page');
      else btn.removeAttribute('aria-current');
    });
    document.querySelectorAll('.view-panel').forEach(function (panel) {
      panel.classList.toggle('hidden', panel.id !== 'view-pos');
    });
    if (!state.allProducts.length) showGridLoading();
    loadCoreData().then(function () {
      switchView('pos');
      if (resumeBill) refreshCartQuote();
      refreshTopbarShift();
      refreshRefundRequestBadge();
      setTimeout(function () { if ($('pos-search')) $('pos-search').focus(); }, 60);
    });
    // Check cached/background update status and prompt admin if newer release exists
    refreshUpdateStatus(true);
    if (state.updateBootPollTimer) {
      clearTimeout(state.updateBootPollTimer);
      state.updateBootPollTimer = null;
    }
    state.updateBootPollTimer = setTimeout(function () {
      state.updateBootPollTimer = null;
      if (state.user && (!state.updateStatus || (!state.updateStatus.release && !state.updateStatus.error))) {
        refreshUpdateStatus(true);
      }
    }, 3000);
  }

  function showGridLoading() {
    $('pos-product-grid').innerHTML = new Array(13).join('<div class="prod-skeleton" aria-hidden="true"></div>');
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
      var firstLoad = !$('pos-product-grid').querySelector('[data-add-id]');
      renderProductGrid();
      if (firstLoad) ui.enter($('pos-product-grid'));
      renderCustomerDropdown();
      renderCartTabs();
      restoreCartDraft();
    }).catch(function (err) {
      // Do not leave the loading placeholders running
      if (!$('pos-product-grid').querySelector('[data-add-id]')) {
        $('pos-product-grid').innerHTML = '<div class="grid-note">Products could not be loaded.<br /><button type="button" class="btn" data-retry-load>Try Again</button></div>';
      }
      showError(err, 'Failed to load store data');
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
    ui.setText($('pos-today-sales'), money(d.today_sales_paise));
    ui.setText($('pos-today-bills'), String(d.today_bills || 0));

    var held = $('badge-held');
    if (d.held_bill_count > 0) {
      held.textContent = String(d.held_bill_count);
      held.title = d.held_bill_count + ' held bill(s)';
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
    if (view === 'feedback') {
      state.setTab = 'feedback';
      view = 'settings';
    }
    if ((view === 'expenses' || view === 'reports' || view === 'suppliers' || view === 'supplier-detail') && !isAdmin()) {
      toast('Administrator access required', 'warn');
      view = 'pos';
    }
    state.activeView = view;
    if (view === 'customer-detail') resetTables('cd-');
    if (view === 'supplier-detail') resetTables('sd-');
    if ($('app-page-title')) $('app-page-title').textContent = VIEW_TITLES[view] || 'Tilvo Smart Bills';
    document.querySelectorAll('.nav-btn').forEach(function (btn) {
      var navView = btn.getAttribute('data-view');
      var isActive = navView === view ||
        (view === 'customer-detail' && navView === 'customers') ||
        (view === 'supplier-detail' && navView === 'suppliers');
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
      updateBackdateBanner();
      $('pos-search').focus();
    } else if (view === 'invoices') {
      renderSalesSubTabs();
      if (state.salesTab === 'refund-requests') loadRefundRequestsView();
      else loadInvoices();
      refreshRefundRequestBadge();
    } else if (view === 'inventory') {
      loadInventory();
    } else if (view === 'customers') {
      loadCustomersView();
    } else if (view === 'customer-detail') {
      loadCustomerDetailView(state.selectedCustomerId);
    } else if (view === 'suppliers') {
      loadSuppliersPage();
    } else if (view === 'supplier-detail') {
      loadSupplierDetailView(state.selectedSupplierId);
    } else if (view === 'reports') {
      renderReportSubTabs();
      if (state.repTab === 'day-end') loadDayEndView();
      else if (state.repTab === 'shifts') loadShiftHistoryView();
      else loadReport();
    } else if (view === 'expenses') {
      loadExpensesView();
    } else if (view === 'settings') {
      if (!isAdmin() && ['feedback', 'appearance', 'account'].indexOf(state.setTab) < 0) {
        state.setTab = 'appearance';
      } else if (!isSuperAdmin() && (state.setTab === 'users' || state.setTab === 'backup' || state.setTab === 'logs')) {
        state.setTab = 'store';
      }
      if ($('settings-page-sub')) {
        $('settings-page-sub').textContent = isAdmin()
          ? 'Customize appearance, send feedback, and configure store GST details, categories, updates, and administration.'
          : 'Customize your theme, text size and layout, change your password, and send feedback.';
      }
      applySettingsTabVisibility();
      applyAppSize(state.appSize || loadSavedAppSize(state.user), false);
      applyFontSize((state.user && state.user.font_size) || 'normal');
      if (isAdmin()) fillSettingsForm();
      if (state.setTab === 'feedback') loadFeedbackView();
      if (state.setTab === 'categories' && isAdmin()) loadCategoriesManage();
      if (state.setTab === 'users' && isSuperAdmin()) loadUsers();
      if (state.setTab === 'backup' && isSuperAdmin()) loadBackupsView();
      if (state.setTab === 'logs' && isSuperAdmin()) loadLogsSubTab();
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
            ? 'No products added yet. Open <strong>Inventory -> New Stock-In</strong> (or Import CSV) to start billing.'
            : 'No products available yet. Ask your store administrator to add products in Inventory.')
        : 'No matching products found.';
      grid.innerHTML = '<div class="grid-note">' + msg + '</div>';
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
    markBilledProducts();
  }

  // Show on each product card how much of it is already in the bill.
  function markBilledProducts() {
    var qtyById = {};
    state.cart.forEach(function (c) { qtyById[c.product.id] = c.qty; });
    document.querySelectorAll('#pos-product-grid [data-add-id]').forEach(function (card) {
      var qty = qtyById[card.getAttribute('data-add-id')];
      card.classList.toggle('in-bill', Boolean(qty));
      var top = card.querySelector('.prod-top');
      var was = top.getAttribute('data-qty'); // null on a card that was just drawn
      var now = qty ? printer.fmtQty(qty) : '';
      top.setAttribute('data-qty', now);
      if (now && was !== null && was !== now) ui.replay(top, 'qty-pop');
    });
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

  function canChangeGst() {
    return isAdmin() || !(state.settings && state.settings.cashier_can_change_gst === false);
  }

  // The server refuses it too. Said here first, before the customer is asked to pay.
  function overDiscountLimit(quote) {
    var limit = state.settings ? state.settings.cashier_max_discount_percent : 100;
    if (isAdmin() || limit == null || limit >= 100) return false;
    var list = quote.lines.reduce(function (sum, l) { return sum + l.gross_paise; }, 0);
    if (quote.line_discount_total_paise + quote.bill_discount_paise <= list * limit / 100 + 50) return false;
    toast('Cashiers can give up to ' + limit + '% discount. Ask an administrator to make this bill.', 'warn');
    return true;
  }

  function updateToggleButtons() {
    var ng = Boolean(state.noGst);
    $('toggle-supply-intra').classList.toggle('active', !ng && state.supplyType === 'intra');
    $('toggle-supply-inter').classList.toggle('active', !ng && state.supplyType === 'inter');
    $('toggle-tax-mode').classList.toggle('active', !ng && state.taxInclusive);
    $('toggle-tax-mode').textContent = state.taxInclusive ? 'Incl. GST' : 'Excl. GST';
    $('toggle-supply-intra').disabled = ng;
    $('toggle-supply-inter').disabled = ng;
    $('toggle-tax-mode').disabled = ng || !canChangeGst();
    $('toggle-no-gst').disabled = !canChangeGst();
    $('toggle-no-gst').classList.toggle('active', ng);
    document.querySelectorAll('.cart-toggles .toggle-seg').forEach(function (b) {
      b.setAttribute('aria-pressed', b.classList.contains('active') ? 'true' : 'false');
    });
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

  function updateBackdateBanner() {
    var b = $('pos-backdate-banner');
    if (!b) return;
    if (state.invoiceDate && !state.editingSaleId) {
      if ($('pos-backdate-label')) $('pos-backdate-label').textContent = state.invoiceDate;
      b.classList.remove('hidden');
    } else {
      b.classList.add('hidden');
    }
  }

  function clearCart(keepHoldId) {
    state.cart = [];
    state.unconfirmedCheckoutId = null;
    state.discountType = 'none';
    state.discountValue = 0;
    state.lastQuote = null;
    if (!keepHoldId) state.resumedHoldId = null;
    state.editingSaleId = null;
    state.editingInvoiceNo = '';
    state.editingNotes = '';
    state.editingPaymentMethod = 'cash';
    state.editingSplitAmounts = null;
    state.editingOriginalQtyByProduct = {};
    state.invoiceDate = null;
    state.cartCustomerId = null;
    state.supplyType = 'intra';
    state.taxInclusive = state.settings ? Boolean(state.settings.tax_inclusive) : true;
    state.noGst = false;
    state.roundOff = null;
    if ($('cart-customer')) $('cart-customer').value = '';
    $('cart-disc-type').value = 'none';
    $('cart-disc-value').value = '0';
    $('cart-disc-value').disabled = true;
    updateBackdateBanner();
    updateToggleButtons();
    renderCartTabs();
    renderCartItems();
    renderQuoteSummary(null);
  }

  // ---- Unfinished bill, kept per user in localStorage so a reload does not lose it ----

  var CART_DRAFT_FIELDS = [
    'cartCustomerId', 'supplyType', 'taxInclusive', 'noGst', 'roundOff', 'discountType', 'discountValue',
    'resumedHoldId', 'invoiceDate', 'editingSaleId', 'editingInvoiceNo', 'editingNotes',
    'editingPaymentMethod', 'editingSplitAmounts', 'editingOriginalQtyByProduct'
  ];

  function cartDraftKey() {
    return CART_DRAFT_KEY + '_' + String(state.user.username).toLowerCase();
  }

  // `submitting` marks a bill sent to the server but not yet answered. For a new bill it is the
  // request id, so that saving it again after a restart returns the same invoice.
  function saveCartDraft(submitting) {
    if (!state.user || !state.cartDraftReady) return;
    if (!state.cart.length) {
      storageRemove(cartDraftKey());
      return;
    }
    var draft = { submitting: state.unconfirmedCheckoutId || submitting || false };
    CART_DRAFT_FIELDS.forEach(function (f) { draft[f] = state[f]; });
    draft.items = state.cart.map(function (c) {
      return {
        product_id: c.product.id,
        qty: c.qty,
        line_discount_paise: c.line_discount_paise || 0,
        price_paise: c.product.price_paise
      };
    });
    storageSet(cartDraftKey(), JSON.stringify(draft));
  }

  function restoreCartDraft() {
    if (!state.user || state.cartDraftReady) return;
    state.cartDraftReady = true;
    if (state.cart.length) return;
    var draft = null;
    try { draft = JSON.parse(storageGet(cartDraftKey())); } catch (_) {}
    if (!draft || !Array.isArray(draft.items) || !draft.items.length) return;

    var missingCount = 0;
    var cart = draft.items.map(function (it) {
      var prod = state.allProducts.filter(function (p) { return p.id === it.product_id; })[0];
      if (!prod) {
        missingCount += 1;
        return null;
      }
      // An invoice being edited keeps its own prices; a new bill takes current ones.
      if (draft.editingSaleId) prod = Object.assign({}, prod, { price_paise: it.price_paise });
      return { product: prod, qty: it.qty, line_discount_paise: it.line_discount_paise || 0 };
    }).filter(Boolean);
    if (!cart.length) {
      storageRemove(cartDraftKey());
      return;
    }

    CART_DRAFT_FIELDS.forEach(function (f) {
      if (draft[f] !== undefined) state[f] = draft[f];
    });
    state.cart = cart;
    if (!state.customers.some(function (c) { return c.id === state.cartCustomerId; })) state.cartCustomerId = null;
    if (!state.heldBills.some(function (h) { return h.id === state.resumedHoldId; })) state.resumedHoldId = null;
    $('cart-customer').value = state.cartCustomerId ? String(state.cartCustomerId) : '';
    $('cart-disc-type').value = state.discountType;
    $('cart-disc-value').value = String(state.discountValue);
    $('cart-disc-value').disabled = state.discountType === 'none';
    updateToggleButtons();
    renderCartTabs();
    refreshCartQuote();
    if (typeof draft.submitting === 'string') state.unconfirmedCheckoutId = draft.submitting;
    if (draft.submitting) {
      confirmDialog(
        'The app closed while this bill was being saved, so it may already be saved. Check Invoices before billing it again.',
        null,
        { title: 'Check This Bill', okLabel: 'OK', danger: false }
      );
    } else if (missingCount > 0) {
      toast(missingCount + ' unavailable/archived item(s) removed from the restored bill - please verify cart', 'warn');
    } else {
      toast('Restored your unfinished bill', 'ok');
    }
  }

  function loadHeldIntoCart(held) {
    state.unconfirmedCheckoutId = null;
    state.editingSaleId = null;
    state.editingInvoiceNo = '';
    state.editingNotes = '';
    state.editingSplitAmounts = null;
    state.editingOriginalQtyByProduct = {};
    var missingCount = 0;
    var shortStockCount = 0;
    var allowNeg = allowNegativeStock();
    state.cart = (held.items || []).map(function (it) {
      var prod = state.allProducts.filter(function (p) { return p.id === it.product_id; })[0];
      if (!prod) {
        missingCount += 1;
        return null;
      }
      var avail = availableStockFor(prod);
      if (!allowNeg && Number(it.qty) > avail + 1e-6) {
        shortStockCount += 1;
      }
      return { product: prod, qty: it.qty, line_discount_paise: it.line_discount_paise || 0 };
    }).filter(Boolean);
    state.cartCustomerId = held.customer_id || null;
    state.discountType = held.discount_type || 'none';
    state.discountValue = held.discount_value || 0;
    state.supplyType = held.supply_type || 'intra';
    if (typeof held.tax_inclusive === 'boolean') {
      state.taxInclusive = held.tax_inclusive;
    } else {
      state.taxInclusive = state.settings ? Boolean(state.settings.tax_inclusive) : true;
    }
    state.noGst = Boolean(held.no_gst);
    state.roundOff = typeof held.round_off === 'boolean' ? held.round_off : null;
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
    } else if (shortStockCount > 0) {
      toast(shortStockCount + ' item(s) exceed current stock - please adjust before checkout', 'warn');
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
      tax_inclusive: state.taxInclusive,
      no_gst: Boolean(state.noGst),
      round_off: state.roundOff,
      notes: ''
    }).then(function (hb) {
      toast('Parked current bill as ' + hb.hold_code, 'ok');
    });
  }

  function confirmDiscardEditIfNeeded() {
    if (!state.editingSaleId) return true;
    return window.confirm('Discard unsaved edits to invoice ' + (state.editingInvoiceNo || '') + '?');
  }

  function renderCartTabs() {
    var strip = $('cart-tabs');
    if (!strip) return;
    var activeNew = !state.resumedHoldId && !state.editingSaleId;
    var html = '<button type="button" class="bill-tab' + (activeNew ? ' active' : '') + '" data-tab-new="1">' + ICONS.plus + 'New Bill</button>';
    // More tabs than fit are hard to look through.
    if (state.heldBills.length > 2) {
      html += '<button type="button" class="bill-tab held" id="btn-all-held">All held (' + state.heldBills.length + ')</button>';
    }
    (state.heldBills || []).forEach(function (hb) {
      var isAct = state.resumedHoldId === hb.id;
      html += '<button type="button" class="bill-tab held' + (isAct ? ' active' : '') + '" data-tab-hold="' + hb.id + '" title="' +
          esc([hb.hold_code, hb.label, hb.item_count + ' item(s)', 'Held ' + hb.created_at].filter(Boolean).join(' | ') +
            (hb.has_unavailable_items ? ' | Contains unavailable item(s)' : '')) + '">' +
        '<span class="bill-tab-name">' + esc(hb.customer_id ? hb.customer_name : hb.hold_code) + '</span><span>| ' + money(hb.estimated_total_paise) + '</span>' +
        '<span class="bill-tab-x" data-tab-discard="' + hb.id + '" title="Discard held bill">' + ICONS.close + '</span>' +
      '</button>';
    });
    strip.innerHTML = html;

    var newBtn = strip.querySelector('[data-tab-new]');
    if (newBtn) {
      newBtn.addEventListener('click', function () {
        if (!state.resumedHoldId && !state.editingSaleId) return;
        if (!confirmDiscardEditIfNeeded()) return;
        clearCart(false);
        renderCartTabs();
        toast('Switched to new bill');
      });
    }
    if ($('btn-all-held')) $('btn-all-held').addEventListener('click', openHeldBillsModal);
    strip.querySelectorAll('[data-tab-hold]').forEach(function (btn) {
      btn.addEventListener('click', function (e) {
        if (e.target && e.target.closest && e.target.closest('[data-tab-discard]')) return;
        resumeHeldBill(Number(btn.getAttribute('data-tab-hold')));
      });
    });
    strip.querySelectorAll('[data-tab-discard]').forEach(function (x) {
      x.addEventListener('click', function (e) {
        e.stopPropagation();
        discardHeldBill(Number(x.getAttribute('data-tab-discard')));
      });
    });
  }

  function heldBillById(id) {
    return state.heldBills.filter(function (h) { return h.id === id; })[0];
  }

  function resumeHeldBill(id) {
    var found = heldBillById(id);
    if (!found || state.resumedHoldId === id || !confirmDiscardEditIfNeeded()) return;
    autoParkCurrentIfNeeded().then(function () {
      loadHeldIntoCart(found);
      return refreshHeldTabs();
    }).then(function () {
      toast('Resumed ' + found.hold_code, 'ok');
    }).catch(function (err) { showError(err, 'Failed to resume held bill'); });
  }

  function discardHeldBill(id, onDone) {
    var found = heldBillById(id);
    confirmDialog('Discard held bill ' + (found ? found.hold_code : '') + '?', function () {
      api.deleteHeldBill(id).then(function () {
        if (state.resumedHoldId === id) clearCart(false);
        return refreshHeldTabs();
      }).then(function () {
        toast('Held bill discarded');
        if (onDone) onDone();
      }).catch(function (err) { showError(err, 'Failed to discard held bill'); });
    }, { title: 'Discard Held Bill', okLabel: 'Discard' });
  }

  function openHeldBillsModal() {
    openModal(
      '<div class="modal-head"><h3>Held Bills</h3><button type="button" class="btn btn-ghost btn-sm" data-close-modal>' + ICONS.close + '</button></div>' +
      '<div class="modal-body"><div id="held-bills-list" class="held-grid"></div></div>',
      true
    );
    renderHeldBillsList();
  }

  function renderHeldBillsList() {
    var wrap = $('held-bills-list');
    if (!wrap) return;
    if (!state.heldBills.length) return closeModal();
    wrap.innerHTML = state.heldBills.map(function (b) {
      return (
        '<div class="held-card">' +
          '<div style="display:flex;justify-content:space-between;align-items:center;">' +
            '<strong>' + esc(b.hold_code) + ' | ' + esc(b.label) + '</strong>' +
            '<span class="badge badge-amber">' + b.item_count + ' item(s)</span>' +
          '</div>' +
          '<div class="small muted">' + esc(b.customer_name) + ' | ' + esc(b.created_at) + '</div>' +
          (b.has_unavailable_items ? '<div class="small" style="color:var(--danger);">Contains unavailable/archived item(s)</div>' : '') +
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
        discardHeldBill(Number(btn.getAttribute('data-del-hold')), renderHeldBillsList);
      });
    });
    wrap.querySelectorAll('[data-resume-hold]').forEach(function (btn) {
      btn.addEventListener('click', function () {
        closeModal();
        resumeHeldBill(Number(btn.getAttribute('data-resume-hold')));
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

  function syncPendingCartInputs() {
    var qInps = document.querySelectorAll('#cart-items [data-qinp]');
    qInps.forEach(function (el) {
      var idx = Number(el.getAttribute('data-qinp'));
      var line = state.cart[idx];
      if (!line) return;
      var v = Number(el.value);
      if (isFinite(v) && v > 0) {
        var avail = availableStockFor(line.product);
        if (!allowNegativeStock() && v > avail + 1e-6) {
          if (avail > 0) line.qty = avail;
        } else {
          line.qty = Math.round(v * 1000) / 1000;
        }
      }
    });
    var dInps = document.querySelectorAll('#cart-items [data-ldisc]');
    dInps.forEach(function (el) {
      var idx = Number(el.getAttribute('data-ldisc'));
      var line = state.cart[idx];
      if (!line) return;
      var gross = Math.max(0, Math.round(line.product.price_paise * line.qty));
      var d = Math.max(0, Math.round(Number(el.value || 0) * 100));
      line.line_discount_paise = Math.min(gross, isFinite(d) ? d : 0);
    });
    if ($('cart-disc-value') && !$('cart-disc-value').disabled) {
      var bv = Math.max(0, Number($('cart-disc-value').value || 0));
      state.discountValue = isFinite(bv) ? bv : 0;
    }
  }

  function refreshCartQuote() {
    renderCartItems();
    if (!state.cart.length) {
      state.lastQuote = null;
      renderQuoteSummary(null);
      return Promise.resolve(null);
    }
    var seq = ++state.quoteSeq;
    return api.quote({
      items: cartToInputs(),
      supply_type: state.supplyType,
      discount_type: state.discountType,
      discount_value: Number(state.discountValue || 0),
      tax_inclusive: state.taxInclusive,
      no_gst: Boolean(state.noGst),
      round_off: state.roundOff
    }).then(function (q) {
      if (seq !== state.quoteSeq) return null;
      state.lastQuote = q;
      if ($('btn-cart-pay')) $('btn-cart-pay').disabled = false;
      renderQuoteSummary(q);
      return q;
    }).catch(function (err) {
      if (seq !== state.quoteSeq) return null;
      state.lastQuote = null;
      if ($('btn-cart-pay')) $('btn-cart-pay').disabled = true;
      renderQuoteSummary(null);
      showError(err, 'Quote failed');
      return null;
    });
  }

  function renderCartItems() {
    saveCartDraft();
    markBilledProducts();
    var box = $('cart-items');
    ui.setText($('cart-item-count'), String(state.cart.length));
    var payBtn = $('btn-cart-pay');
    var showPreview = !(state.settings && state.settings.show_bill_preview === false);
    payBtn.disabled = state.cart.length === 0 || !state.lastQuote;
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
    var linesHtml = state.cart.map(function (line, idx) {
      var p = line.product;
      var raw = Math.round(p.price_paise * line.qty) - (line.line_discount_paise || 0);
      return (
        '<div class="cart-line" data-key="' + p.id + '">' +
          '<div class="cart-line-top">' +
            '<div>' +
              '<div class="cart-line-name">' + esc(p.name) + '</div>' +
              '<div class="cart-line-meta">' + money(p.price_paise) + ' / ' + esc(p.unit) + ' | GST ' + printer.fmtPct(p.gst_rate_bps) + '</div>' +
            '</div>' +
            '<div class="cart-line-total">' + money(Math.max(0, raw)) + '</div>' +
          '</div>' +
          '<div class="cart-line-ctrl">' +
            '<div class="qty-stepper">' +
              '<button type="button" data-qdec="' + idx + '" title="Decrease quantity" aria-label="Decrease quantity">' + ICONS.minus + '</button>' +
              '<input type="number" step="any" min="0.001" value="' + boxQty(line.qty) + '" data-qinp="' + idx + '" aria-label="Quantity or weight" />' +
              '<button type="button" data-qinc="' + idx + '" title="Increase quantity" aria-label="Increase quantity">' + ICONS.plus + '</button>' +
            '</div>' +
            '<button type="button" class="wt-btn" data-qwt="' + idx + '" title="Enter custom weight / qty">Wt</button>' +
            '<span class="disc-inline">Disc Rs. <input type="number" min="0" step="any" value="' + ((line.line_discount_paise || 0) / 100) + '" data-ldisc="' + idx + '" aria-label="Line discount in rupees" /></span>' +
            '<button type="button" class="btn btn-ghost btn-sm" style="color:var(--danger);padding:3px 6px;" data-qdel="' + idx + '" title="Remove item" aria-label="Remove item">' + ICONS.trash + '</button>' +
          '</div>' +
        '</div>'
      );
    }).join('');
    ui.animateList(box, '.cart-line', function () { box.innerHTML = linesHtml; });
  }

  function openWeightModal(idx) {
    var line = state.cart[idx];
    if (!line) return;
    var p = line.product;
    var prodUnit = (p.unit || 'pcs').toLowerCase();
    var isMass = prodUnit === 'kg' || prodUnit === 'g' || prodUnit === 'gm' || prodUnit === 'gms';
    var isVol = prodUnit === 'l' || prodUnit === 'ltr' || prodUnit === 'ml';
    var defaultEntryUnit = (prodUnit === 'kg' || prodUnit === 'l' || prodUnit === 'ltr') ? prodUnit : prodUnit;
    var unitOptions = [];
    if (isMass) {
      unitOptions = ['kg', 'g'];
      defaultEntryUnit = 'g';
    } else if (isVol) {
      unitOptions = ['L', 'ml'];
      defaultEntryUnit = 'ml';
    } else {
      unitOptions = [p.unit || 'pcs'];
      defaultEntryUnit = p.unit || 'pcs';
    }
    var curVal = (isMass && prodUnit === 'kg')
      ? Math.round(line.qty * 1000)
      : ((isVol && (prodUnit === 'l' || prodUnit === 'ltr')) ? Math.round(line.qty * 1000) : line.qty);
    var presets = isMass
      ? [['100g', 100, 'g'], ['250g', 250, 'g'], ['500g', 500, 'g'], ['750g', 750, 'g'], ['1 kg', 1, 'kg'], ['2 kg', 2, 'kg']]
      : (isVol
          ? [['100ml', 100, 'ml'], ['250ml', 250, 'ml'], ['500ml', 500, 'ml'], ['1 L', 1, 'L']]
          : [['0.25', 0.25, p.unit || 'pcs'], ['0.5', 0.5, p.unit || 'pcs'], ['1', 1, p.unit || 'pcs'], ['1.5', 1.5, p.unit || 'pcs'], ['2', 2, p.unit || 'pcs']]);

    openModal(
      '<div class="modal-head"><h3>Custom Weight / Quantity</h3><button type="button" class="btn btn-ghost btn-sm" data-close-modal>' + ICONS.close + '</button></div>' +
      '<div class="modal-body">' +
        '<div style="margin-bottom:10px;"><strong>' + esc(p.name) + '</strong><div class="small muted">Base rate: ' + money(p.price_paise) + ' / ' + esc(p.unit) + ' | Available: ' + printer.fmtQty(availableStockFor(p)) + ' ' + esc(p.unit) + '</div></div>' +
        '<div class="form-grid">' +
          '<div class="field"><label for="wt-val">Weight / Qty</label><input id="wt-val" class="input tabular" type="number" min="0.001" step="any" value="' + esc(curVal) + '" /></div>' +
          '<div class="field"><label for="wt-unit">Entry Unit</label><select id="wt-unit" class="select">' +
            unitOptions.map(function (u) { return '<option value="' + esc(u) + '"' + (u === defaultEntryUnit ? ' selected' : '') + '>' + esc(u) + '</option>'; }).join('') +
          '</select></div>' +
        '</div>' +
        '<div class="wt-presets">' +
          presets.map(function (pr) {
            return '<button type="button" class="btn btn-sm" data-wt-preset="' + pr[1] + '" data-wt-pu="' + esc(pr[2]) + '">' + esc(pr[0]) + '</button>';
          }).join('') +
        '</div>' +
        '<div class="change-box" style="margin-top:12px;"><span>Calculated (' + esc(p.unit) + ')</span><strong id="wt-calc-out" class="tabular">-</strong></div>' +
      '</div>' +
      '<div class="modal-foot">' +
        '<button type="button" class="btn" data-close-modal>Cancel</button>' +
        '<button type="button" class="btn btn-primary" id="wt-apply-btn">Apply to Bill</button>' +
      '</div>'
    );

    function toProductQty(val, entryUnit) {
      var eu = (entryUnit || '').toLowerCase();
      var pu = prodUnit;
      if (isMass) {
        if (eu === 'g' && pu === 'kg') return val / 1000.0;
        if (eu === 'kg' && (pu === 'g' || pu === 'gm' || pu === 'gms')) return val * 1000.0;
      }
      if (isVol) {
        if (eu === 'ml' && (pu === 'l' || pu === 'ltr')) return val / 1000.0;
        if (eu === 'l' && pu === 'ml') return val * 1000.0;
      }
      return val;
    }

    function updateWtPreview() {
      var v = Number($('wt-val').value || 0);
      var u = $('wt-unit').value;
      if (!isFinite(v) || v <= 0) {
        $('wt-calc-out').textContent = 'Invalid';
        return NaN;
      }
      var q = Math.round(toProductQty(v, u) * 1000) / 1000;
      var lineAmt = Math.round(p.price_paise * q);
      $('wt-calc-out').textContent = printer.fmtQty(q) + ' ' + p.unit + ' = ' + money(lineAmt);
      return q;
    }

    updateWtPreview();
    $('wt-val').addEventListener('input', updateWtPreview);
    $('wt-unit').addEventListener('change', updateWtPreview);
    document.querySelectorAll('[data-wt-preset]').forEach(function (b) {
      b.addEventListener('click', function () {
        $('wt-val').value = b.getAttribute('data-wt-preset');
        $('wt-unit').value = b.getAttribute('data-wt-pu');
        updateWtPreview();
      });
    });
    setTimeout(function () { if ($('wt-val')) { $('wt-val').focus(); $('wt-val').select(); } }, 40);
    $('wt-apply-btn').addEventListener('click', function () {
      var q = updateWtPreview();
      if (!isFinite(q) || q < 0.001) return toast('Enter a valid weight/quantity (min 0.001)', 'warn');
      var avail = availableStockFor(p);
      if (!allowNegativeStock() && q > avail + 1e-6) {
        return toast('Only ' + printer.fmtQty(avail) + ' ' + p.unit + ' in stock', 'warn');
      }
      line.qty = q;
      closeModal();
      refreshCartQuote();
      toast('Updated ' + p.name + ' to ' + printer.fmtQty(q) + ' ' + p.unit, 'ok');
    });
  }

  function renderQuoteSummary(q) {
    var ng = q ? Boolean(q.no_gst) : Boolean(state.noGst);
    var taxRow = $('sum-taxable') && $('sum-taxable').parentElement;
    if (taxRow) taxRow.classList.toggle('hidden', ng);
    $('cart-round').checked = typeof state.roundOff === 'boolean' ? state.roundOff : Boolean(state.settings && state.settings.round_off);
    if (!q) {
      $('sum-subtotal').textContent = money(0);
      $('sum-discount').textContent = '-' + money(0);
      $('sum-taxable').textContent = money(0);
      $('sum-cgst').textContent = money(0);
      $('sum-sgst').textContent = money(0);
      $('sum-igst').textContent = money(0);
      $('sum-round').textContent = money(0);
      ui.setText($('sum-grand'), money(0));
      $('sum-cgst-row').classList.toggle('hidden', ng || state.supplyType === 'inter');
      $('sum-sgst-row').classList.toggle('hidden', ng || state.supplyType === 'inter');
      $('sum-igst-row').classList.toggle('hidden', ng || state.supplyType !== 'inter');
      return;
    }
    $('sum-subtotal').textContent = money(q.subtotal_paise);
    $('sum-discount').textContent = '-' + money(q.discount_paise);
    $('sum-disc-row').classList.toggle('hidden', q.discount_paise <= 0);
    $('sum-taxable').textContent = money(q.taxable_paise);
    $('sum-cgst').textContent = money(q.cgst_paise);
    $('sum-sgst').textContent = money(q.sgst_paise);
    $('sum-igst').textContent = money(q.igst_paise);
    $('sum-cgst-row').classList.toggle('hidden', ng || q.supply_type === 'inter');
    $('sum-sgst-row').classList.toggle('hidden', ng || q.supply_type === 'inter');
    $('sum-igst-row').classList.toggle('hidden', ng || q.supply_type !== 'inter');
    $('sum-round').textContent = (q.round_off_paise > 0 ? '+' : '') + money(q.round_off_paise);
    ui.setText($('sum-grand'), money(q.grand_total_paise));
  }

  // ---------------------------------------------------------------------------
  // Hold Bill & Checkout Modals
  // ---------------------------------------------------------------------------

  function openHoldModal() {
    if (!state.cart.length) return toast('Add items before holding a bill', 'warn');
    if (state.editingSaleId) {
      return toast('Cannot hold a bill while editing an existing invoice. Save or Clear first.', 'warn');
    }
    var custSel = $('cart-customer');
    var label = '';
    if (state.cartCustomerId && custSel && custSel.selectedIndex > 0) {
      label = String(custSel.options[custSel.selectedIndex].text || '').split('(')[0].trim();
    }
    var oldHoldId = state.resumedHoldId;
    var holdBtn = $('btn-cart-hold');
    if (holdBtn) holdBtn.disabled = true;
    api.holdBill({
      label: label,
      customer_id: state.cartCustomerId,
      items: cartToInputs(),
      discount_type: state.discountType,
      discount_value: Number(state.discountValue || 0),
      supply_type: state.supplyType,
      tax_inclusive: state.taxInclusive,
      no_gst: Boolean(state.noGst),
      round_off: state.roundOff,
      notes: ''
    }).then(function (hb) {
      var cleanup = oldHoldId ? api.deleteHeldBill(oldHoldId).catch(function () {}) : Promise.resolve();
      return cleanup.then(function () { return hb; });
    }).then(function (hb) {
      clearCart(false);
      refreshHeldTabs();
      toast('Bill parked as ' + hb.hold_code, 'ok', {
        label: 'Undo',
        onClick: function () {
          loadHeldIntoCart(hb);
          refreshHeldTabs();
        }
      });
    }).catch(function (err) {
      showError(err);
    }).finally(function () {
      if (holdBtn) holdBtn.disabled = false;
    });
  }

  // `prefill` carries the choices made so far when the preview is reopened with a new quote.
  function openCheckoutModal(prefill) {
    prefill = prefill || {};
    if (!state.cart.length) return;
    if (!state.lastQuote) {
      toast('Calculating bill totals, please wait a moment...', 'warn');
      return;
    }
    var quote = state.lastQuote;
    if (overDiscountLimit(quote)) return;
    var customer = state.cartCustomerId
      ? state.customers.filter(function (x) { return x.id === state.cartCustomerId; })[0]
      : null;
    var paper = prefill.paper || (state.settings && state.settings.default_paper_size) || '80mm';
    var isEdit = Boolean(state.editingSaleId);
    var showPreview = !(state.settings && state.settings.show_bill_preview === false);
    var total = quote.grand_total_paise;
    var totalRupees = (total / 100).toFixed(2);
    var method = prefill.method || (isEdit ? (state.editingPaymentMethod || 'cash') : 'cash');
    var savedTendered = totalRupees;
    var savedCash = (isEdit && state.editingSplitAmounts) ? (state.editingSplitAmounts.cash_paise / 100).toFixed(2) : totalRupees;
    var savedUpi = (isEdit && state.editingSplitAmounts) ? (state.editingSplitAmounts.upi_paise / 100).toFixed(2) : '0';
    var savedCard = (isEdit && state.editingSplitAmounts) ? (state.editingSplitAmounts.card_paise / 100).toFixed(2) : '0';
    var savedPartialAmt = '0';
    var savedPartialMethod = 'cash';
    var savedNotes = prefill.notes != null ? prefill.notes : (isEdit ? (state.editingNotes || '') : '');
    // Bill exactly what was quoted, whatever happens to the cart while this is open.
    var editingSaleId = state.editingSaleId;
    var bill = {
      items: cartToInputs(),
      customer_id: state.cartCustomerId,
      supply_type: state.supplyType,
      discount_type: state.discountType,
      discount_value: Number(state.discountValue || 0),
      tax_inclusive: state.taxInclusive,
      no_gst: Boolean(state.noGst),
      round_off: state.roundOff
    };
    var heldBillId = state.resumedHoldId;
    var invoiceDate = state.invoiceDate || null;
    var clientRequestId = (!isEdit && state.unconfirmedCheckoutId) || 'req_' + Date.now() + '_' + Math.random().toString(36).slice(2, 10);

    // STEP 1: Printable Bill / Estimation Preview FIRST (before payment)
    var noGst = Boolean(state.noGst);
    function showPreviewStep() {
      openModal(
        '<div class="modal-head">' +
          '<h3>' + (isEdit ? ('Step 1/2: Preview Edited Bill ' + esc(state.editingInvoiceNo)) : 'Step 1/2: Estimation / Bill Preview') + '</h3>' +
          '<div class="toolbar">' +
            '<button type="button" class="btn btn-sm' + (!noGst ? ' btn-primary' : '') + '" data-dgst="gst">GST</button>' +
            '<button type="button" class="btn btn-sm' + (noGst ? ' btn-primary' : '') + '" data-dgst="nogst"' + (canChangeGst() ? '' : ' disabled') + '>No GST</button>' +
            '<button type="button" class="btn btn-sm' + (paper === '58mm' ? ' btn-primary' : '') + '" data-dp="58mm">58mm</button>' +
            '<button type="button" class="btn btn-sm' + (paper === '80mm' ? ' btn-primary' : '') + '" data-dp="80mm">80mm</button>' +
            '<button type="button" class="btn btn-sm' + (paper === 'a4' ? ' btn-primary' : '') + '" data-dp="a4">A4</button>' +
            '<button type="button" class="btn btn-ghost btn-sm" data-close-modal>' + ICONS.close + '</button>' +
          '</div>' +
        '</div>' +
        '<div class="modal-body">' +
          '<div id="draft-receipt-stage" class="receipt-preview-stage" style="align-items:flex-start;">' +
            printer.renderDraftReceipt(quote, state.settings, customer, state.user && state.user.display_name, paper, { noGst: noGst }) +
          '</div>' +
        '</div>' +
        '<div class="modal-foot">' +
          '<button type="button" class="btn" data-close-modal>Edit Cart</button>' +
          '<button type="button" class="btn" id="btn-print-draft">' + (noGst ? 'Print Estimation' : 'Print Draft') + '</button>' +
          '<button type="button" class="btn btn-primary btn-lg" id="btn-proceed-pay">' + (isEdit ? 'Proceed to Save & Pay' : 'Proceed to Payment') + '</button>' +
        '</div>',
        true
      );

      function rerenderDraft() {
        $('draft-receipt-stage').innerHTML = printer.renderDraftReceipt(
          quote,
          state.settings,
          customer,
          state.user && state.user.display_name,
          paper,
          { noGst: noGst }
        );
        if ($('btn-print-draft')) {
          $('btn-print-draft').textContent = noGst ? 'Print Estimation' : 'Print Draft';
        }
      }

      document.querySelectorAll('[data-dgst]').forEach(function (b) {
        b.addEventListener('click', function () {
          var next = b.getAttribute('data-dgst') === 'nogst';
          if (next === noGst) return;
          // Change the bill itself, not just the printout, then preview the new quote.
          var buttons = document.querySelectorAll('#modal-root button');
          buttons.forEach(function (x) { x.disabled = true; });
          state.noGst = next;
          updateToggleButtons();
          refreshCartQuote().then(function (q) {
            if (!$('draft-receipt-stage')) return; // preview was closed meanwhile
            if (q) {
              openCheckoutModal({ paper: paper, method: method, notes: savedNotes });
              return;
            }
            state.noGst = noGst;
            updateToggleButtons();
            refreshCartQuote();
            buttons.forEach(function (x) { x.disabled = false; });
          });
        });
      });

      document.querySelectorAll('[data-dp]').forEach(function (b) {
        b.addEventListener('click', function () {
          paper = b.getAttribute('data-dp');
          document.querySelectorAll('[data-dp]').forEach(function (x) {
            x.classList.toggle('btn-primary', x === b);
          });
          rerenderDraft();
        });
      });

      $('btn-print-draft').addEventListener('click', function () {
        printer.printDraftReceipt(quote, state.settings, customer, state.user && state.user.display_name, paper, { noGst: noGst });
      });

      $('btn-proceed-pay').addEventListener('click', showPaymentStep);
    }

    // STEP 2: Payment Collection & Final Invoice
    function showPaymentStep() {
      var payTitle = showPreview
        ? (isEdit ? ('Step 2/2: Save Changes - ' + esc(state.editingInvoiceNo)) : 'Step 2/2: Complete Payment')
        : (isEdit ? ('Save Changes - ' + esc(state.editingInvoiceNo)) : 'Complete Payment');

      openModal(
        '<div class="modal-head">' +
          '<h3>' + payTitle + '</h3>' +
          '<button type="button" class="btn btn-ghost btn-sm" data-close-modal>' + ICONS.close + '</button>' +
        '</div>' +
        '<div class="modal-body">' +
          '<div class="checkout-total-banner">' +
            '<div><div class="small muted">Amount Payable (' + bill.items.length + ' items)</div><div class="small">' + (bill.no_gst ? 'No GST Bill' : ('GST: ' + money(quote.total_tax_paise))) + '</div></div>' +
            '<div class="amt">' + money(total) + '</div>' +
          '</div>' +
          '<div class="pay-method-tabs" style="grid-template-columns:repeat(6,1fr);">' +
            '<button type="button" class="pay-tab' + (method === 'cash' ? ' active' : '') + '" data-pm="cash">Cash</button>' +
            '<button type="button" class="pay-tab' + (method === 'upi' ? ' active' : '') + '" data-pm="upi">UPI</button>' +
            '<button type="button" class="pay-tab' + (method === 'card' ? ' active' : '') + '" data-pm="card">Card</button>' +
            '<button type="button" class="pay-tab' + (method === 'split' ? ' active' : '') + '" data-pm="split">Split</button>' +
            '<button type="button" class="pay-tab' + (method === 'partial' ? ' active' : '') + '" data-pm="partial">Partial</button>' +
            '<button type="button" class="pay-tab' + (method === 'credit' ? ' active' : '') + '" data-pm="credit">Pay Later</button>' +
          '</div>' +
          '<div id="pm-cash-pane"' + (method !== 'cash' ? ' class="hidden"' : '') + '>' +
            '<div class="field"><label for="chk-tendered">Cash Tendered (' + esc(sym()) + ')</label><input id="chk-tendered" class="input tabular" type="number" step="any" min="0" value="' + esc(savedTendered) + '" style="font-size:17px;font-weight:700;" /></div>' +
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
          '<div id="pm-upi-pane" class="note-box info' + (method !== 'upi' ? ' hidden' : '') + '">' +
            'Collect <strong>' + money(total) + '</strong> via UPI to <strong>' + esc((state.settings && state.settings.upi_id) || 'your store UPI') + '</strong> and confirm.' +
          '</div>' +
          '<div id="pm-card-pane" class="note-box' + (method !== 'card' ? ' hidden' : '') + '">' +
            'Swipe/tap card for <strong>' + money(total) + '</strong> on EDC terminal and confirm.' +
          '</div>' +
          '<div id="pm-split-pane"' + (method !== 'split' ? ' class="hidden"' : '') + '>' +
            '<div class="form-grid">' +
              '<div class="field"><label>Cash (' + esc(sym()) + ')</label><input id="sp-cash" class="input tabular" type="number" min="0" step="any" value="' + esc(savedCash) + '" /></div>' +
              '<div class="field"><label>UPI (' + esc(sym()) + ')</label><input id="sp-upi" class="input tabular" type="number" min="0" step="any" value="' + esc(savedUpi) + '" /></div>' +
              '<div class="field"><label>Card (' + esc(sym()) + ')</label><input id="sp-card" class="input tabular" type="number" min="0" step="any" value="' + esc(savedCard) + '" /></div>' +
              '<div class="field" style="justify-content:center;"><div class="small muted">Remaining</div><strong id="sp-rem" class="tabular">' + money(0) + '</strong></div>' +
            '</div>' +
          '</div>' +
          '<div id="pm-partial-pane"' + (method !== 'partial' ? ' class="hidden"' : '') + '>' +
            (!customer ? '<div class="small" style="color:var(--danger);margin-bottom:8px;"><strong>Customer required:</strong> Select or add a customer in the cart before saving a partial payment bill.</div>' : '<div class="small muted" style="margin-bottom:8px;">Customer: <strong>' + esc(customer.name) + '</strong>. Track balance installments on their Customer page.</div>') +
            '<div class="form-grid">' +
              '<div class="field"><label>Paid Now - Method</label><select id="pt-method" class="select">' +
                '<option value="cash"' + (savedPartialMethod === 'cash' ? ' selected' : '') + '>Cash</option>' +
                '<option value="upi"' + (savedPartialMethod === 'upi' ? ' selected' : '') + '>UPI</option>' +
                '<option value="card"' + (savedPartialMethod === 'card' ? ' selected' : '') + '>Card</option>' +
              '</select></div>' +
              '<div class="field"><label>Paid Now (' + esc(sym()) + ')</label><input id="pt-paid" class="input tabular" type="number" min="0.01" step="any" value="' + esc(savedPartialAmt) + '" /></div>' +
            '</div>' +
            '<div class="change-box" style="margin-top:8px;"><span>Balance Due Later</span><strong id="pt-due" class="tabular">' + money(total) + '</strong></div>' +
          '</div>' +
          '<div id="pm-credit-pane" class="note-box warn' + (method !== 'credit' ? ' hidden' : '') + '">' +
            (!customer
              ? '<span><strong>Customer required:</strong> Select or add a customer in the cart before creating an unpaid / Pay Later bill.</span>'
              : '<span>Full amount <strong>' + money(total) + '</strong> will be recorded as <strong>Unpaid Balance</strong> under <strong>' + esc(customer.name) + '</strong>. Collect installments anytime from Customers.</span>') +
          '</div>' +
          (invoiceDate && !isEdit ? '<div class="backdate-banner" style="margin-top:10px;margin-bottom:0;"><span><strong>Invoice Date:</strong> ' + esc(invoiceDate) + ' (Backdated)</span></div>' : '') +
          '<div class="form-grid" style="margin-top:12px;">' +
            '<div class="field"><label for="chk-paper">Receipt Format</label>' +
              '<select id="chk-paper" class="select">' +
                '<option value="80mm"' + (paper === '80mm' ? ' selected' : '') + '>80mm Thermal</option>' +
                '<option value="58mm"' + (paper === '58mm' ? ' selected' : '') + '>58mm Thermal</option>' +
                '<option value="a4"' + (paper === 'a4' ? ' selected' : '') + '>A4 GST Invoice</option>' +
              '</select>' +
            '</div>' +
            '<div class="field"><label for="chk-notes">Bill Note (optional)</label><input id="chk-notes" class="input" value="' + esc(savedNotes) + '" placeholder="e.g. Home delivery" /></div>' +
          '</div>' +
        '</div>' +
        '<div class="modal-foot">' +
          '<button type="button" class="btn" id="btn-back-preview">' + (showPreview ? 'Back to Preview' : 'Preview Bill') + '</button>' +
          '<button type="button" class="btn btn-primary btn-lg" id="confirm-pay-btn">' + (isEdit ? 'Save Updated Bill' : 'Complete Sale & View Receipt') + '</button>' +
        '</div>'
      );

      function parsePaiseStrict(raw) {
        return parsePaiseExact(raw);
      }

      function updateCashChange() {
        var raw = $('chk-tendered').value;
        var tend = parsePaiseStrict(raw);
        var box = $('chk-change-box');
        if (isNaN(tend) || tend < 0) {
          box.classList.add('short');
          box.firstElementChild.textContent = 'Enter Valid Cash Amount';
          $('chk-change-val').textContent = money(total);
          return;
        }
        var diff = tend - total;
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
        var c = parsePaiseStrict($('sp-cash').value || '0');
        var u = parsePaiseStrict($('sp-upi').value || '0');
        var k = parsePaiseStrict($('sp-card').value || '0');
        if (isNaN(c) || isNaN(u) || isNaN(k) || c < 0 || u < 0 || k < 0) {
          $('sp-rem').textContent = 'Negative not allowed';
          $('sp-rem').style.color = 'var(--danger)';
          return;
        }
        var rem = total - (c + u + k);
        $('sp-rem').textContent = money(rem);
        $('sp-rem').style.color = rem === 0 ? 'var(--ok)' : 'var(--danger)';
      }

      function updatePartialDue() {
        if (!$('pt-paid') || !$('pt-due')) return;
        var p = parsePaiseStrict($('pt-paid').value || '0');
        if (isNaN(p) || p < 0) {
          $('pt-due').textContent = 'Invalid';
          return;
        }
        $('pt-due').textContent = money(Math.max(0, total - p));
      }

      updateCashChange();
      updateSplitRem();
      updatePartialDue();

      document.querySelectorAll('.pay-tab').forEach(function (tab) {
        tab.addEventListener('click', function () {
          method = tab.getAttribute('data-pm');
          document.querySelectorAll('.pay-tab').forEach(function (t) { t.classList.toggle('active', t === tab); });
          $('pm-cash-pane').classList.toggle('hidden', method !== 'cash');
          $('pm-upi-pane').classList.toggle('hidden', method !== 'upi');
          $('pm-card-pane').classList.toggle('hidden', method !== 'card');
          $('pm-split-pane').classList.toggle('hidden', method !== 'split');
          if ($('pm-partial-pane')) $('pm-partial-pane').classList.toggle('hidden', method !== 'partial');
          if ($('pm-credit-pane')) $('pm-credit-pane').classList.toggle('hidden', method !== 'credit');
          ui.replay($('pm-' + method + '-pane'), 'pane-in');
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
      if ($('pt-paid')) $('pt-paid').addEventListener('input', updatePartialDue);
      $('btn-back-preview').addEventListener('click', function () {
        paper = $('chk-paper').value;
        savedTendered = $('chk-tendered').value;
        savedCash = $('sp-cash').value;
        savedUpi = $('sp-upi').value;
        savedCard = $('sp-card').value;
        if ($('pt-paid')) savedPartialAmt = $('pt-paid').value;
        if ($('pt-method')) savedPartialMethod = $('pt-method').value;
        savedNotes = $('chk-notes').value;
        showPreviewStep();
      });

      $('confirm-pay-btn').addEventListener('click', function () {
        var selectedPaper = $('chk-paper').value;
        var tendPaise = total;
        var cPaise = 0;
        var uPaise = 0;
        var kPaise = 0;
        if (method === 'cash') {
          tendPaise = parsePaiseStrict($('chk-tendered').value);
          if (isNaN(tendPaise) || tendPaise < 0) {
            return toast('Enter a valid cash tendered amount', 'warn');
          }
          if (total > 0 && tendPaise <= 0) {
            return toast('Cash tendered must be greater than zero', 'warn');
          }
          if (tendPaise < total) {
            return toast('Cash tendered is short by ' + money(total - tendPaise), 'warn');
          }
        } else if (method === 'split') {
          cPaise = parsePaiseStrict($('sp-cash').value || '0');
          uPaise = parsePaiseStrict($('sp-upi').value || '0');
          kPaise = parsePaiseStrict($('sp-card').value || '0');
          if (isNaN(cPaise) || isNaN(uPaise) || isNaN(kPaise) || cPaise < 0 || uPaise < 0 || kPaise < 0) {
            return toast('Split payment amounts cannot be negative or invalid', 'warn');
          }
          if (cPaise + uPaise + kPaise !== total) {
            return toast('Split payment amounts must equal ' + money(total), 'warn');
          }
        } else if (method === 'partial') {
          if (!bill.customer_id) {
            return toast('Please select or add a customer for partial payment bills', 'warn');
          }
          var ptAmt = parsePaiseStrict($('pt-paid').value || '0');
          if (isNaN(ptAmt) || ptAmt <= 0 || ptAmt >= total) {
            return toast('Enter an initial paid amount between 0 and ' + money(total), 'warn');
          }
          var ptM = $('pt-method').value;
          if (ptM === 'upi') uPaise = ptAmt;
          else if (ptM === 'card') kPaise = ptAmt;
          else cPaise = ptAmt;
          tendPaise = ptAmt;
        } else if (method === 'credit') {
          if (!bill.customer_id) {
            return toast('Please select or add a customer for Pay Later / Unpaid bills', 'warn');
          }
          tendPaise = 0;
        }
        var basePayload = Object.assign({}, bill, {
          payment_method: method,
          cash_paise: cPaise,
          upi_paise: uPaise,
          card_paise: kPaise,
          tendered_paise: tendPaise,
          notes: $('chk-notes').value || ''
        });
        setBusy($('confirm-pay-btn'), true);
        saveCartDraft(isEdit ? true : clientRequestId);
        var reqPromise = isEdit
          ? api.updateSale(Object.assign({ id: editingSaleId }, basePayload))
          : api.checkout(Object.assign({
              held_bill_id: heldBillId,
              invoice_date: invoiceDate,
              client_request_id: clientRequestId
            }, basePayload));

        reqPromise.then(function (sale) {
          // A retry returns the bill saved the first time. Keep a cart that was changed since then.
          var retried = !isEdit && Boolean(state.unconfirmedCheckoutId);
          var changed = retried && sale.grand_total_paise !== total;
          state.unconfirmedCheckoutId = null;
          if (!changed) clearCart(false);
          loadCoreData();
          if (changed) {
            saveCartDraft();
            toast('Invoice ' + sale.invoice_no + ' was already saved for ' + money(sale.grand_total_paise) + ' before you changed this bill. Remove the items already billed.', 'warn', { label: 'OK', onClick: function () {} });
          } else if (retried && sale.payment_method !== method) {
            toast('Invoice ' + sale.invoice_no + ' was already saved as ' + sale.payment_method.toUpperCase(), 'warn');
          } else {
            toast((isEdit ? 'Updated invoice ' : 'Saved invoice ') + sale.invoice_no, 'ok');
          }
          try {
            openReceiptModal(sale, selectedPaper);
          } catch (e) {
            // The bill is saved. Do not let a display fault look like a failed payment.
            closeModal();
            toast('Invoice ' + sale.invoice_no + ' is saved, but its receipt could not be shown. Print it from Invoices.', 'warn');
            handleCrash(e && e.message, e && e.stack);
          }
        }, function (err) {
          if ($('confirm-pay-btn')) setBusy($('confirm-pay-btn'), false);
          // No answer means it may have been saved. Reusing this id means trying again cannot bill twice.
          var unanswered = Boolean(err && (err.network || (api.mode() === 'server' && !err.status)));
          if (unanswered && !isEdit) state.unconfirmedCheckoutId = clientRequestId;
          if (err && err.status >= 400 && err.status < 500) state.unconfirmedCheckoutId = null;
          saveCartDraft(unanswered);
          if (err && err.network && !isEdit) {
            showConnectionProblem();
            toast('No reply from the billing server. Wait until it reconnects, then save again - this bill will not be charged twice.', 'err', { label: 'OK', onClick: function () {} });
            return;
          }
          showError(err);
        }).catch(showError);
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
          '<button type="button" class="btn btn-ghost btn-sm" data-close-modal>' + ICONS.close + '</button>' +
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
  // Invoices View
  // ---------------------------------------------------------------------------

  function checkDateRange(from, to) {
    if (from && to && from > to) {
      toast('"From" date cannot be after "To" date', 'warn');
      return false;
    }
    return true;
  }

  function renderSalesSubTabs() {
    document.querySelectorAll('[data-sales-tab]').forEach(function (t) {
      t.classList.toggle('active', t.getAttribute('data-sales-tab') === state.salesTab);
    });
    if ($('inv-sales-wrap')) $('inv-sales-wrap').classList.toggle('hidden', state.salesTab === 'refund-requests');
    if ($('inv-refund-reqs-wrap')) $('inv-refund-reqs-wrap').classList.toggle('hidden', state.salesTab !== 'refund-requests');
    if ($('ref-reqs-heading')) {
      $('ref-reqs-heading').textContent = isAdmin() ? 'Staff Refund Requests (Admin Review Queue)' : 'My Refund Requests';
    }
  }

  function refreshRefundRequestBadge() {
    if (!state.user) return;
    api.listRefundRequests('pending').then(function (rows) {
      var n = (rows || []).length;
      var badge = $('badge-ref-reqs');
      if (badge) {
        badge.textContent = String(n);
        badge.classList.toggle('hidden', n === 0);
      }
    }).catch(function () {});
  }

  function loadRefundRequestsView() {
    renderSalesSubTabs();
    var statusFilter = $('ref-req-status-filter') ? $('ref-req-status-filter').value : 'all';
    api.listRefundRequests(statusFilter === 'all' ? '' : statusFilter).then(function (rows) {
      var list = rows || [];
      var tb = $('refund-requests-tbody');
      if (!tb) return;
      if (!list.length) {
        tb.innerHTML = '<tr><td colspan="8" class="text-center muted" style="padding:26px;">No refund requests found.</td></tr>';
        return;
      }
      tb.innerHTML = list.map(function (r) {
        var stBadge = r.status === 'pending'
          ? '<span class="badge badge-amber">Pending</span>'
          : (r.status === 'approved' ? '<span class="badge badge-green">Approved</span>' : '<span class="badge badge-red">Rejected</span>');
        var typeBadge = r.kind === 'partial'
          ? '<span class="badge badge-blue">Partial (' + (r.items ? r.items.length : 0) + ')</span>'
          : '<span class="badge badge-gray">Full</span>';
        var meta = '';
        if (r.return_no) meta += '<div class="mono small"><strong>' + esc(r.return_no) + '</strong></div>';
        if (r.review_notes) meta += '<div class="small muted">' + esc(r.review_notes) + '</div>';
        if (r.reviewed_by) meta += '<div class="small muted">By ' + esc(r.reviewed_by) + '</div>';
        var actions = '';
        if (isAdmin() && r.status === 'pending') {
          actions = '<button type="button" class="btn btn-sm btn-primary" data-review-rr="' + r.id + '">Review</button>';
        } else {
          actions = '<button type="button" class="btn btn-sm" data-rr-view-sale="' + r.sale_id + '">Receipt</button>';
        }
        return (
          '<tr>' +
            '<td class="mono" style="white-space:nowrap;"><strong>' + esc(r.invoice_no) + '</strong></td>' +
            '<td>' + typeBadge + '</td>' +
            '<td>' + esc(r.requested_by || '-') + '</td>' +
            '<td class="small" style="white-space:nowrap;">' + esc(r.requested_at || '-') + '</td>' +
            '<td class="small">' + esc(r.reason || '-') + '</td>' +
            '<td>' + stBadge + '</td>' +
            '<td>' + (meta || '-') + '</td>' +
            '<td class="text-right" style="white-space:nowrap;">' + actions + '</td>' +
          '</tr>'
        );
      }).join('');

      tb.querySelectorAll('[data-review-rr]').forEach(function (b) {
        b.addEventListener('click', function () {
          var id = Number(b.getAttribute('data-review-rr'));
          var row = list.filter(function (x) { return x.id === id; })[0];
          if (row) openReviewRefundRequestModal(row);
        });
      });
      tb.querySelectorAll('[data-rr-view-sale]').forEach(function (b) {
        b.addEventListener('click', function () {
          api.getSale(Number(b.getAttribute('data-rr-view-sale'))).then(function (sale) {
            openReceiptModal(sale);
          }).catch(function (err) { showError(err); });
        });
      });
      refreshRefundRequestBadge();
    }).catch(function (err) {
      showError(err, 'Failed to load refund requests');
    });
  }

  function openRequestRefundModal(sale) {
    var items = (sale.items || []).filter(function (it) {
      return (Number(it.qty) - Number(it.returned_qty || 0)) > 0.0005;
    });
    var itemRowsHtml = items.map(function (it, idx) {
      var avail = Math.max(0, Number(it.qty) - Number(it.returned_qty || 0));
      return (
        '<tr>' +
          '<td>' + esc(it.name) + '<div class="small muted mono">' + esc(it.sku) + '</div></td>' +
          '<td class="text-right tabular">' + printer.fmtQty(avail) + '</td>' +
          '<td class="text-right"><input type="number" class="input tabular rr-item-qty" data-sale-item-id="' + it.id + '" data-max-qty="' + avail + '" min="0" max="' + avail + '" step="any" value="0" style="width:90px;text-align:right;" id="rr-qty-' + idx + '" /></td>' +
        '</tr>'
      );
    }).join('');
    openModal(
      '<div class="modal-head"><h3>Request Refund: ' + esc(sale.invoice_no) + '</h3><button type="button" class="btn btn-ghost btn-sm" data-close-modal>' + ICONS.close + '</button></div>' +
      '<div class="modal-body">' +
        '<p class="small muted" style="margin-top:0;">Submit a refund request for Administrator approval. Stock and credit notes are only updated if an Admin approves it.</p>' +
        '<div class="form-grid" style="margin-bottom:10px;">' +
          '<div class="field"><label for="rr-kind">Refund Type</label>' +
            '<select id="rr-kind" class="select"><option value="full">Full Invoice Refund</option><option value="partial">Partial Item Return</option></select>' +
          '</div>' +
          '<div class="field"><label for="rr-method">Preferred Payout</label>' +
            '<select id="rr-method" class="select"><option value="cash">Cash</option><option value="upi">UPI</option><option value="card">Card</option><option value="bank">Bank Transfer</option></select>' +
          '</div>' +
          '<div class="field span-2"><label for="rr-reason">Reason *</label><input id="rr-reason" class="input" placeholder="e.g. Customer returned damaged pack" /></div>' +
        '</div>' +
        '<div id="rr-items-wrap" class="hidden" style="margin-top:8px;">' +
          '<div class="small" style="font-weight:600;margin-bottom:6px;">Select quantities to return:</div>' +
          '<table class="data-table"><thead><tr><th>Item</th><th class="text-right">Remaining</th><th class="text-right">Return Qty</th></tr></thead><tbody>' + itemRowsHtml + '</tbody></table>' +
        '</div>' +
      '</div>' +
      '<div class="modal-foot">' +
        '<button type="button" class="btn" data-close-modal>Cancel</button>' +
        '<button type="button" class="btn btn-primary" id="btn-rr-submit">Submit Request</button>' +
      '</div>'
    );
    $('rr-kind').addEventListener('change', function () {
      $('rr-items-wrap').classList.toggle('hidden', $('rr-kind').value !== 'partial');
    });
    $('btn-rr-submit').addEventListener('click', function () {
      var kind = $('rr-kind').value;
      var reason = ($('rr-reason').value || '').trim();
      if (!reason) return toast('Please enter a reason for the refund request', 'warn');
      var selItems = [];
      if (kind === 'partial') {
        document.querySelectorAll('.rr-item-qty').forEach(function (inp) {
          var q = Number(inp.value || 0);
          if (q > 0) {
            selItems.push({ sale_item_id: Number(inp.getAttribute('data-sale-item-id')), qty: q });
          }
        });
        if (!selItems.length) return toast('Enter return quantity for at least one item', 'warn');
      }
      var btn = $('btn-rr-submit');
      btn.disabled = true;
      api.createRefundRequest({
        sale_id: sale.id,
        kind: kind,
        items: selItems,
        refund_method: $('rr-method').value,
        reason: reason
      }).then(function () {
        closeModal();
        refreshRefundRequestBadge();
        toast('Refund request submitted for Admin approval', 'ok');
      }).catch(function (err) {
        btn.disabled = false;
        showError(err);
      });
    });
  }

  function openReviewRefundRequestModal(reqRow) {
    var needPw = !(state.settings && state.settings.require_refund_password === false);
    var itemsNote = reqRow.kind === 'partial'
      ? ('Partial return of ' + (reqRow.items ? reqRow.items.length : 0) + ' line item(s)')
      : 'Full invoice refund';
    openModal(
      '<div class="modal-head"><h3>Review Refund Request #' + reqRow.id + '</h3><button type="button" class="btn btn-ghost btn-sm" data-close-modal>' + ICONS.close + '</button></div>' +
      '<div class="modal-body">' +
        '<div class="card" style="padding:10px 12px;margin-bottom:12px;background:var(--surface-alt);">' +
          '<div><strong>Invoice:</strong> <span class="mono">' + esc(reqRow.invoice_no) + '</span> &nbsp;|&nbsp; <strong>Type:</strong> ' + esc(itemsNote) + '</div>' +
          '<div class="small" style="margin-top:4px;"><strong>Requested by:</strong> ' + esc(reqRow.requested_by) + ' at ' + esc(reqRow.requested_at) + '</div>' +
          '<div class="small" style="margin-top:4px;"><strong>Reason:</strong> ' + esc(reqRow.reason || '-') + '</div>' +
        '</div>' +
        '<div class="form-grid">' +
          '<div class="field"><label for="rv-method">Payout Method (if approving)</label>' +
            '<select id="rv-method" class="select">' +
              '<option value="cash"' + (reqRow.refund_method === 'cash' ? ' selected' : '') + '>Cash</option>' +
              '<option value="upi"' + (reqRow.refund_method === 'upi' ? ' selected' : '') + '>UPI</option>' +
              '<option value="card"' + (reqRow.refund_method === 'card' ? ' selected' : '') + '>Card</option>' +
              '<option value="bank"' + (reqRow.refund_method === 'bank' ? ' selected' : '') + '>Bank Transfer</option>' +
            '</select>' +
          '</div>' +
          (needPw
            ? '<div class="field"><label for="rv-password">Admin Password (to approve)</label><input id="rv-password" class="input" type="password" autocomplete="off" data-lpignore="true" placeholder="Required to approve" /></div>'
            : '<div class="field"></div>') +
          '<div class="field span-2"><label for="rv-notes">Review Notes</label><input id="rv-notes" class="input" placeholder="Optional note for staff" /></div>' +
        '</div>' +
      '</div>' +
      '<div class="modal-foot">' +
        '<button type="button" class="btn" data-close-modal>Cancel</button>' +
        '<button type="button" class="btn btn-danger" id="btn-rv-reject">Reject</button>' +
        '<button type="button" class="btn btn-primary" id="btn-rv-approve">Approve &amp; Refund</button>' +
      '</div>'
    );
    function submitReview(approve) {
      var pw = (approve && needPw && $('rv-password')) ? ($('rv-password').value || '') : '';
      if (approve && needPw && !pw) {
        return toast('Administrator password is required to approve refund', 'warn');
      }
      var btnA = $('btn-rv-approve');
      var btnR = $('btn-rv-reject');
      if (btnA) btnA.disabled = true;
      if (btnR) btnR.disabled = true;
      api.reviewRefundRequest({
        id: reqRow.id,
        approve: approve,
        refund_method: $('rv-method').value,
        review_notes: $('rv-notes').value || '',
        password: pw || null
      }).then(function (updated) {
        closeModal();
        loadRefundRequestsView();
        loadCoreData();
        if (approve) {
          toast('Request approved' + (updated.return_no ? (' (' + updated.return_no + ')') : ''), 'ok');
        } else {
          toast('Refund request rejected', 'ok');
        }
      }).catch(function (err) {
        if (btnA) btnA.disabled = false;
        if (btnR) btnR.disabled = false;
        showError(err);
      });
    }
    $('btn-rv-approve').addEventListener('click', function () { submitReview(true); });
    $('btn-rv-reject').addEventListener('click', function () { submitReview(false); });
  }

  function openPartialReturnModal(sale) {
    var needPw = !(state.settings && state.settings.require_refund_password === false);
    var items = (sale.items || []).filter(function (it) {
      return (Number(it.qty) - Number(it.returned_qty || 0)) > 0.0005;
    });
    if (!items.length) {
      return toast('All items on this invoice have already been returned', 'warn');
    }
    var rowsHtml = items.map(function (it) {
      var avail = Math.max(0, Number(it.qty) - Number(it.returned_qty || 0));
      return (
        '<tr>' +
          '<td>' + esc(it.name) + '<div class="small muted mono">' + esc(it.sku) + '</div></td>' +
          '<td class="text-right tabular">' + printer.fmtQty(avail) + '</td>' +
          '<td class="text-right"><input type="number" class="input tabular pr-item-qty" data-sale-item-id="' + it.id + '" min="0" max="' + avail + '" step="any" value="0" style="width:90px;text-align:right;" /></td>' +
        '</tr>'
      );
    }).join('');
    openModal(
      '<div class="modal-head"><h3>Partial Return: ' + esc(sale.invoice_no) + '</h3><button type="button" class="btn btn-ghost btn-sm" data-close-modal>' + ICONS.close + '</button></div>' +
      '<div class="modal-body">' +
        '<p class="small muted" style="margin-top:0;">Return selected item quantities, issue a credit note, and restore those units back to inventory.</p>' +
        '<table class="data-table" style="margin-bottom:12px;"><thead><tr><th>Item</th><th class="text-right">Remaining</th><th class="text-right">Return Qty</th></tr></thead><tbody>' + rowsHtml + '</tbody></table>' +
        '<div class="form-grid">' +
          '<div class="field"><label for="pr-method">Refund Payout Method</label>' +
            '<select id="pr-method" class="select"><option value="cash">Cash</option><option value="upi">UPI</option><option value="card">Card</option><option value="bank">Bank Transfer</option></select>' +
          '</div>' +
          '<div class="field"><label for="pr-reason">Reason</label><input id="pr-reason" class="input" placeholder="e.g. Damaged piece" /></div>' +
          (needPw
            ? '<div class="field span-2"><label for="pr-password">Administrator Password *</label><input id="pr-password" class="input" type="password" autocomplete="off" data-lpignore="true" placeholder="Enter your admin password" /></div>'
            : '') +
        '</div>' +
      '</div>' +
      '<div class="modal-foot">' +
        '<button type="button" class="btn" data-close-modal>Cancel</button>' +
        '<button type="button" class="btn btn-danger" id="btn-pr-confirm">Process Return</button>' +
      '</div>'
    );
    $('btn-pr-confirm').addEventListener('click', function () {
      var selItems = [];
      document.querySelectorAll('.pr-item-qty').forEach(function (inp) {
        var q = Number(inp.value || 0);
        if (q > 0) selItems.push({ sale_item_id: Number(inp.getAttribute('data-sale-item-id')), qty: q });
      });
      if (!selItems.length) return toast('Enter return quantity for at least one item', 'warn');
      var pw = needPw && $('pr-password') ? ($('pr-password').value || '') : '';
      if (needPw && !pw) return toast('Administrator password is required', 'warn');
      var btn = $('btn-pr-confirm');
      btn.disabled = true;
      api.partialReturnSale({
        sale_id: sale.id,
        items: selItems,
        refund_method: $('pr-method').value,
        reason: $('pr-reason').value || '',
        password: pw || null
      }).then(function (rec) {
        closeModal();
        loadInvoices();
        loadCoreData();
        toast('Partial return processed (' + rec.return_no + ')', 'ok');
      }).catch(function (err) {
        btn.disabled = false;
        showError(err);
      });
    });
  }

  function openVoidModal(sale) {
    var needPw = !(state.settings && state.settings.require_refund_password === false);
    openModal(
      '<div class="modal-head"><h3>Void Invoice ' + esc(sale.invoice_no) + '</h3><button type="button" class="btn btn-ghost btn-sm" data-close-modal>' + ICONS.close + '</button></div>' +
      '<div class="modal-body">' +
        '<p class="small">Voiding cancels this <strong>same-day</strong> invoice without issuing a credit note, reverses collected payments, and restores stock. Use Refund / Partial Return for previous days.</p>' +
        '<div class="field" style="margin-bottom:10px;"><label for="vd-reason">Reason</label><input id="vd-reason" class="input" placeholder="e.g. Wrong bill created" /></div>' +
        (needPw
          ? '<div class="field"><label for="vd-password">Administrator Password *</label><input id="vd-password" class="input" type="password" autocomplete="off" data-lpignore="true" placeholder="Enter your admin password" /></div>'
          : '') +
      '</div>' +
      '<div class="modal-foot">' +
        '<button type="button" class="btn" data-close-modal>Cancel</button>' +
        '<button type="button" class="btn btn-danger" id="btn-vd-confirm">Void Invoice</button>' +
      '</div>'
    );
    $('btn-vd-confirm').addEventListener('click', function () {
      var pw = needPw && $('vd-password') ? ($('vd-password').value || '') : '';
      if (needPw && !pw) return toast('Administrator password is required to void', 'warn');
      var btn = $('btn-vd-confirm');
      btn.disabled = true;
      api.voidSale({
        id: sale.id,
        reason: $('vd-reason').value || '',
        password: pw || null
      }).then(function () {
        closeModal();
        loadInvoices();
        loadCoreData();
        toast('Invoice ' + sale.invoice_no + ' voided & stock restored', 'ok');
      }).catch(function (err) {
        btn.disabled = false;
        showError(err);
      });
    });
  }

  function loadInvoices() {
    var fromVal = $('inv-from').value;
    var toVal = $('inv-to').value;
    if (!checkDateRange(fromVal, toVal)) return;
    api.listSales({
      search: $('inv-search').value,
      from: fromVal,
      to: toVal,
      limit: tableLimit('invoices-tbody')
    }).then(function (rows) {
      var tb = $('invoices-tbody');
      if (!rows.length) {
        tb.innerHTML = '<tr><td colspan="9" class="text-center muted" style="padding:26px;">No invoices found for the selected filter.</td></tr>';
        return;
      }
      var today = todayIso();
      tb.innerHTML = rows.map(function (s) {
        var stBadge;
        if (s.status === 'voided') {
          stBadge = '<span class="badge badge-gray">Voided</span>';
        } else if (s.status === 'refunded') {
          stBadge = '<span class="badge badge-red">Refunded</span>';
        } else if ((s.balance_due_paise || 0) > 0) {
          stBadge = s.payment_status === 'unpaid'
            ? '<span class="badge badge-red">Unpaid (' + money(s.balance_due_paise) + ')</span>'
            : '<span class="badge badge-amber">Partial (Due ' + money(s.balance_due_paise) + ')</span>';
        } else {
          stBadge = '<span class="badge badge-green">Paid</span>';
        }
        var isSameDay = String(s.created_at || '').slice(0, 10) === today;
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
              ((s.status === 'completed' && (s.balance_due_paise || 0) > 0)
                ? '<button type="button" class="btn btn-sm btn-amber" data-pay-sale="' + s.id + '" data-inv-no="' + esc(s.invoice_no) + '" data-due="' + (s.balance_due_paise || 0) + '">Pay Due</button>'
                : '') +
              (s.editable
                ? '<button type="button" class="btn btn-sm" data-edit-sale="' + s.id + '">Edit</button>'
                : '') +
              (!isAdmin() && s.status === 'completed'
                ? '<button type="button" class="btn btn-sm btn-amber" data-req-refund="' + s.id + '">Request Refund</button>'
                : '') +
              (isAdmin() && s.status === 'completed'
                ? '<button type="button" class="btn btn-sm" data-return-sale="' + s.id + '">Return</button>'
                : '') +
              (isAdmin() && s.status === 'completed' && isSameDay
                ? '<button type="button" class="btn btn-sm" data-void-sale="' + s.id + '">Void</button>'
                : '') +
              (isAdmin() && s.status === 'completed'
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
          }).catch(function (err) { showError(err); });
        });
      });

      tb.querySelectorAll('[data-pay-sale]').forEach(function (b) {
        b.addEventListener('click', function () {
          openSalePaymentModal(
            Number(b.getAttribute('data-pay-sale')),
            b.getAttribute('data-inv-no'),
            Number(b.getAttribute('data-due') || 0),
            function () { loadInvoices(); }
          );
        });
      });

      tb.querySelectorAll('[data-edit-sale]').forEach(function (b) {
        b.addEventListener('click', function () {
          var saleId = Number(b.getAttribute('data-edit-sale'));
          if (state.editingSaleId && state.editingSaleId !== saleId && !confirmDiscardEditIfNeeded()) return;
          api.getSale(saleId).then(function (sale) {
            return autoParkCurrentIfNeeded().then(function () { return sale; });
          }).then(function (sale) {
            state.unconfirmedCheckoutId = null;
            state.resumedHoldId = null;
            state.editingSaleId = sale.id;
            state.editingInvoiceNo = sale.invoice_no;
            state.editingNotes = sale.notes || '';
            state.editingPaymentMethod = sale.payment_method || 'cash';
            state.editingSplitAmounts = sale.payment_method === 'split' ? {
              cash_paise: sale.cash_paise || 0,
              upi_paise: sale.upi_paise || 0,
              card_paise: sale.card_paise || 0
            } : null;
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
            state.noGst = Boolean(sale.no_gst);
            // A total in whole rupees does not tell, so that follows the store setting.
            state.roundOff = sale.round_off_paise ? true : (sale.grand_total_paise % 100 ? false : null);
            state.discountType = sale.discount_type || 'none';
            state.discountValue = sale.discount_value || 0;
            var missingCount = 0;
            state.cart = (sale.items || []).map(function (it) {
              var prod = state.allProducts.filter(function (p) { return p.id === it.product_id; })[0];
              if (!prod) {
                missingCount += 1;
                return null;
              }
              var snapProd = Object.assign({}, prod, { price_paise: it.unit_price_paise });
              var rawDisc = (it.raw_line_discount_paise && it.raw_line_discount_paise > 0)
                ? it.raw_line_discount_paise
                : ((it.bill_discount_share_paise || 0) === 0 ? (it.line_discount_paise || 0) : 0);
              return { product: snapProd, qty: it.qty, line_discount_paise: rawDisc };
            }).filter(Boolean);
            $('cart-customer').value = state.cartCustomerId ? String(state.cartCustomerId) : '';
            $('cart-disc-type').value = state.discountType;
            $('cart-disc-value').value = String(state.discountValue);
            $('cart-disc-value').disabled = state.discountType === 'none';
            updateToggleButtons();
            renderCartTabs();
            switchView('pos');
            refreshCartQuote();
            refreshHeldTabs();
            if (missingCount > 0) {
              toast(missingCount + ' archived/missing item(s) could not be loaded for edit - please verify before saving', 'warn');
            } else {
              var suffix = (state.user && state.user.role === 'cashier') ? ' (cashier edit window: 1 hr)' : '';
              toast('Editing ' + sale.invoice_no + suffix, 'ok');
            }
          }).catch(function (err) { showError(err); });
        });
      });

      tb.querySelectorAll('[data-req-refund]').forEach(function (b) {
        b.addEventListener('click', function () {
          api.getSale(Number(b.getAttribute('data-req-refund'))).then(function (sale) {
            openRequestRefundModal(sale);
          }).catch(function (err) { showError(err); });
        });
      });

      tb.querySelectorAll('[data-return-sale]').forEach(function (b) {
        b.addEventListener('click', function () {
          api.getSale(Number(b.getAttribute('data-return-sale'))).then(function (sale) {
            openPartialReturnModal(sale);
          }).catch(function (err) { showError(err); });
        });
      });

      tb.querySelectorAll('[data-void-sale]').forEach(function (b) {
        b.addEventListener('click', function () {
          api.getSale(Number(b.getAttribute('data-void-sale'))).then(function (sale) {
            openVoidModal(sale);
          }).catch(function (err) { showError(err); });
        });
      });

      tb.querySelectorAll('[data-refund-sale]').forEach(function (b) {
        b.addEventListener('click', function () {
          var id = Number(b.getAttribute('data-refund-sale'));
          var no = b.getAttribute('data-inv-no');
          var needPw = !(state.settings && state.settings.require_refund_password === false);
          openModal(
            '<div class="modal-head"><h3>Refund ' + esc(no) + '</h3><button type="button" class="btn btn-ghost btn-sm" data-close-modal>' + ICONS.close + '</button></div>' +
            '<div class="modal-body">' +
              '<p class="small">This marks the invoice as <strong>Refunded</strong>, issues a sequential credit note, and restores remaining sold quantities back to inventory.</p>' +
              '<div class="field" style="margin-bottom:10px;"><label for="ref-method">Refund Payout Method</label>' +
                '<select id="ref-method" class="select"><option value="cash">Cash</option><option value="upi">UPI</option><option value="card">Card</option><option value="bank">Bank Transfer</option></select>' +
              '</div>' +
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
            api.refundSale(id, $('ref-reason').value, pw, $('ref-method').value).then(function (refunded) {
              closeModal();
              loadInvoices();
              loadCoreData();
              var cn = refunded && refunded.credit_note_no ? (' (Credit Note ' + refunded.credit_note_no + ')') : '';
              toast('Invoice ' + no + ' refunded' + cn + ' & stock restored', 'ok');
            }).catch(function (err) {
              refBtn.disabled = false;
              showError(err);
            });
          });
        });
      });

      tb.querySelectorAll('[data-repurchase-sale]').forEach(function (b) {
        b.addEventListener('click', function () {
          var id = Number(b.getAttribute('data-repurchase-sale'));
          api.getSale(id).then(function (sale) {
            openRepurchaseModal(sale);
          }).catch(function (err) { showError(err); });
        });
      });
    }).catch(function (err) {
      showError(err, 'Failed to load invoices');
    });
  }

  function openRepurchaseModal(sale) {
    var total = sale.grand_total_paise;
    var totalRupees = (total / 100).toFixed(2);
    var method = 'cash';
    openModal(
      '<div class="modal-head"><h3>Repurchase Refunded ' + esc(sale.invoice_no) + '</h3><button type="button" class="btn btn-ghost btn-sm" data-close-modal>' + ICONS.close + '</button></div>' +
      '<div class="modal-body">' +
        '<p class="small muted" style="margin-top:0;">Creates a new sequential invoice linked to <strong>' + esc(sale.invoice_no) + '</strong> preserving original line discounts, re-deducts stock, and keeps the original bill marked Refunded for audit history.</p>' +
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
          '<div class="field"><label for="rpm-tendered">Cash Tendered (' + esc(sym()) + ')</label><input id="rpm-tendered" class="input tabular" type="number" step="any" min="0" value="' + totalRupees + '" style="font-size:16px;font-weight:700;" /></div>' +
          '<div id="rpm-change-box" class="change-box"><span>Change to Return</span><span id="rpm-change-val">' + money(0) + '</span></div>' +
        '</div>' +
        '<div id="rpm-split-pane" class="hidden">' +
          '<div class="form-grid">' +
            '<div class="field"><label>Cash (' + esc(sym()) + ')</label><input id="rsp-cash" class="input tabular" type="number" min="0" step="any" value="' + totalRupees + '" /></div>' +
            '<div class="field"><label>UPI (' + esc(sym()) + ')</label><input id="rsp-upi" class="input tabular" type="number" min="0" step="any" value="0" /></div>' +
            '<div class="field"><label>Card (' + esc(sym()) + ')</label><input id="rsp-card" class="input tabular" type="number" min="0" step="any" value="0" /></div>' +
            '<div class="field" style="justify-content:center;"><div class="small muted">Remaining</div><strong id="rsp-rem" class="tabular">' + money(0) + '</strong></div>' +
          '</div>' +
        '</div>' +
        '<div class="field" style="margin-top:10px;"><label for="rpm-notes">Note (optional)</label><input id="rpm-notes" class="input" placeholder="e.g. Customer repurchased same items" /></div>' +
      '</div>' +
      '<div class="modal-foot">' +
        '<button type="button" class="btn" data-close-modal>Cancel</button>' +
        '<button type="button" class="btn btn-primary" id="btn-confirm-repurchase">Confirm Repurchase</button>' +
      '</div>'
    );
    function parsePaiseStrict(raw) {
      var s = String(raw == null ? '' : raw).trim();
      if (!s) return NaN;
      var n = Number(s);
      return isFinite(n) ? Math.round(n * 100) : NaN;
    }
    function updateRepChange() {
      var tend = parsePaiseStrict($('rpm-tendered').value);
      var box = $('rpm-change-box');
      if (isNaN(tend) || tend < 0) {
        box.classList.add('short');
        box.firstElementChild.textContent = 'Enter Valid Cash Amount';
        $('rpm-change-val').textContent = money(total);
        return;
      }
      var diff = tend - total;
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
      if (!isFinite(c) || !isFinite(u) || !isFinite(k) || c < 0 || u < 0 || k < 0) {
        $('rsp-rem').textContent = 'Negative not allowed';
        $('rsp-rem').style.color = 'var(--danger)';
        return;
      }
      var rem = total - (c + u + k);
      $('rsp-rem').textContent = money(rem);
      $('rsp-rem').style.color = rem === 0 ? 'var(--ok)' : 'var(--danger)';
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
      var tendPaise = total;
      var cPaise = 0;
      var uPaise = 0;
      var kPaise = 0;
      if (method === 'cash') {
        tendPaise = parsePaiseStrict($('rpm-tendered').value);
        if (isNaN(tendPaise) || tendPaise < 0) {
          return toast('Enter a valid cash tendered amount', 'warn');
        }
        if (total > 0 && tendPaise <= 0) {
          return toast('Cash tendered must be greater than zero', 'warn');
        }
        if (tendPaise < total) {
          return toast('Cash tendered is short by ' + money(total - tendPaise), 'warn');
        }
      } else if (method === 'split') {
        cPaise = parsePaiseStrict($('rsp-cash').value || '0');
        uPaise = parsePaiseStrict($('rsp-upi').value || '0');
        kPaise = parsePaiseStrict($('rsp-card').value || '0');
        if (isNaN(cPaise) || isNaN(uPaise) || isNaN(kPaise) || cPaise < 0 || uPaise < 0 || kPaise < 0) {
          return toast('Split payment amounts cannot be negative or invalid', 'warn');
        }
        if (cPaise + uPaise + kPaise !== total) {
          return toast('Split payment amounts must equal ' + money(total), 'warn');
        }
      }
      $('btn-confirm-repurchase').disabled = true;
      api.repurchaseSale({
        id: sale.id,
        payment_method: method,
        cash_paise: cPaise,
        upi_paise: uPaise,
        card_paise: kPaise,
        tendered_paise: tendPaise,
        notes: $('rpm-notes').value || ''
      }).then(function (newSale) {
        closeModal();
        loadInvoices();
        loadCoreData();
        openReceiptModal(newSale);
        toast('Created repurchase invoice ' + newSale.invoice_no, 'ok');
      }).catch(function (err) {
        $('btn-confirm-repurchase').disabled = false;
        showError(err);
      });
    });
  }

  // ---------------------------------------------------------------------------
  // Inventory View
  // ---------------------------------------------------------------------------

  function loadStockPurchasesView() {
    if (!isAdmin()) return;
    var request = state.poRequest = (state.poRequest || 0) + 1;
    api.listStockPurchases({
      search: $('po-search') ? $('po-search').value : '',
      from: $('po-from') ? $('po-from').value : '',
      to: $('po-to') ? $('po-to').value : '',
      limit: 5000
    }).then(function (rows) {
      if (request !== state.poRequest) return;
      var list = rows || [];
      var totalBilled = 0;
      var totalPaid = 0;
      var totalDue = 0;
      var unpaidCount = 0;
      var activeBills = 0;
      var activeItems = 0;
      list.forEach(function (p) {
        if (p.status === 'voided') return;
        activeBills += 1;
        activeItems += p.item_count || 0;
        totalBilled += p.total_paise || 0;
        totalPaid += p.paid_amount_paise || 0;
        totalDue += p.balance_due_paise || 0;
        if ((p.balance_due_paise || 0) > 0) unpaidCount += 1;
      });
      if ($('po-kpis')) {
        $('po-kpis').innerHTML =
          '<div class="kpi-card"><div class="kpi-label">Total Stock-In Billed</div><div class="kpi-value">' + money(totalBilled) + '</div><div class="kpi-sub">' + activeBills + ' active purchase bill(s)</div></div>' +
          '<div class="kpi-card"><div class="kpi-label">Total Paid</div><div class="kpi-value" style="color:var(--ok);">' + money(totalPaid) + '</div><div class="kpi-sub">Paid to suppliers</div></div>' +
          '<div class="kpi-card"><div class="kpi-label">Balance Due</div><div class="kpi-value" style="color:' + (totalDue > 0 ? 'var(--danger)' : 'var(--ok)') + ';">' + money(totalDue) + '</div><div class="kpi-sub">' + unpaidCount + ' unpaid/partial bill(s)</div></div>' +
          '<div class="kpi-card"><div class="kpi-label">Bulk Restock</div><div class="kpi-value">' + count(activeItems) + '</div><div class="kpi-sub">Line items stocked in</div></div>';
      }
      var tb = $('purchases-tbody');
      if (!tb) return;
      var poFiltered = $('po-search').value.trim() || $('po-from').value || $('po-to').value;
      if (!list.length) {
        tb.innerHTML = '<tr><td colspan="9" class="text-center muted" style="padding:26px;">' +
          (poFiltered ? 'No stock-in bills match your search.' : 'No stock-in purchase bills yet. Click "+ New Stock-In" to add stock from a supplier.') + '</td></tr>';
        return;
      }
      // Totals above cover every bill; only the newest rows are drawn to stay fast on old PCs.
      var MAX_ROWS = tableLimit('purchases-tbody');
      tb.innerHTML = list.slice(0, MAX_ROWS).map(function (p) {
        var isVoid = p.status === 'voided';
        var stBadge = p.status === 'paid'
          ? '<span class="badge badge-green">Paid</span>'
          : (p.status === 'partial'
              ? '<span class="badge badge-amber">Partial</span>'
              : (isVoid ? '<span class="badge badge-gray">Voided</span>' : '<span class="badge badge-red">Unpaid</span>'));
        var supSub = [];
        if (p.supplier_phone) supSub.push(p.supplier_phone);
        if (p.supplier_gstin) supSub.push(p.supplier_gstin);
        var supHtml = p.supplier_id
          ? '<a href="#" class="cust-link" data-po-sup="' + p.supplier_id + '"><strong>' + esc(p.supplier_name) + '</strong></a>'
          : '<strong>' + esc(p.supplier_name) + '</strong>';
        return (
          '<tr style="' + (isVoid ? 'opacity:0.6;' : '') + '">' +
            '<td class="small" style="white-space:nowrap;">' + esc(p.purchase_date) + '</td>' +
            '<td class="mono"><strong>' + esc(p.bill_no || ('PO-' + p.id)) + '</strong></td>' +
            '<td>' + supHtml + (supSub.length ? '<div class="small muted">' + esc(supSub.join(' | ')) + '</div>' : '') + '</td>' +
            '<td class="text-right tabular">' + count(p.item_count) + '</td>' +
            '<td class="text-right tabular"><strong>' + money(p.total_paise) + '</strong></td>' +
            '<td class="text-right tabular">' + money(p.paid_amount_paise) + '</td>' +
            '<td class="text-right tabular" style="' + (!isVoid && (p.balance_due_paise || 0) > 0 ? 'color:var(--danger);font-weight:700;' : '') + '">' + money(p.balance_due_paise) + '</td>' +
            '<td>' + stBadge + '</td>' +
            '<td class="text-right" style="white-space:nowrap;">' +
              '<button type="button" class="btn btn-sm" data-po-view="' + p.id + '">Details</button> ' +
              (isVoid ? '' : '<button type="button" class="btn btn-sm" data-po-edit="' + p.id + '">Edit</button> ') +
              (!isVoid && (p.balance_due_paise || 0) > 0
                ? '<button type="button" class="btn btn-sm btn-amber" data-po-pay="' + p.id + '">Pay Due</button>'
                : '') +
            '</td>' +
          '</tr>'
        );
      }).join('');
      tb.querySelectorAll('[data-po-sup]').forEach(function (a) {
        a.addEventListener('click', function (ev) {
          ev.preventDefault();
          state.selectedSupplierId = Number(a.getAttribute('data-po-sup'));
          state.sdTab = 'products';
          switchView('supplier-detail');
        });
      });
      tb.querySelectorAll('[data-po-view]').forEach(function (b) {
        b.addEventListener('click', function () {
          openStockPurchaseDetailModal(Number(b.getAttribute('data-po-view')));
        });
      });
      tb.querySelectorAll('[data-po-edit]').forEach(function (b) {
        b.addEventListener('click', function () { editStockPurchase(Number(b.getAttribute('data-po-edit'))); });
      });
      tb.querySelectorAll('[data-po-pay]').forEach(function (b) {
        b.addEventListener('click', function () {
          var id = Number(b.getAttribute('data-po-pay'));
          var row = list.filter(function (x) { return x.id === id; })[0];
          if (row) openStockPurchasePayModal(row);
        });
      });
    }).catch(function (err) {
      showError(err, 'Failed to load stock-in bills');
    });
  }

  function openSupplierFormModal(s, onSaved) {
    var editing = Boolean(s);
    var obRupees = s && s.opening_balance_paise ? (s.opening_balance_paise / 100).toFixed(2) : '';
    var obDate = s && s.opening_balance_date ? s.opening_balance_date : '';
    openModal(
      '<div class="modal-head"><h3>' + (editing ? 'Edit Supplier' : 'Add Supplier / Receiver') + '</h3><button type="button" class="btn btn-ghost btn-sm" data-close-modal>' + ICONS.close + '</button></div>' +
      '<div class="modal-body">' +
        '<div class="form-grid">' +
          '<div class="field span-2"><label for="ms-name">Supplier / Receiver Name *</label><input id="ms-name" class="input" value="' + esc(s ? s.name : '') + '" placeholder="e.g. Metro Wholesale Traders" /></div>' +
          '<div class="field"><label for="ms-phone">Phone</label><input id="ms-phone" class="input" value="' + esc(s ? s.phone : '') + '" placeholder="Phone number" /></div>' +
          '<div class="field"><label for="ms-gstin">GSTIN</label><input id="ms-gstin" class="input mono" value="' + esc(s ? s.gstin : '') + '" placeholder="Optional GSTIN" /></div>' +
          '<div class="field span-2"><label for="ms-addr">Address</label><input id="ms-addr" class="input" value="' + esc(s ? s.address : '') + '" placeholder="City / address" /></div>' +
          '<div class="field"><label for="ms-ob">Opening Balance (Rs.)</label><input id="ms-ob" class="input mono" type="number" min="0" step="any" value="' + esc(obRupees) + '" placeholder="0.00 (previous due)" /></div>' +
          '<div class="field"><label for="ms-ob-date">Opening Balance As-of Date</label><input id="ms-ob-date" class="input" type="date" value="' + esc(obDate) + '" /></div>' +
          '<div class="field span-2"><label for="ms-notes">Notes</label><input id="ms-notes" class="input" value="' + esc(s ? s.notes : '') + '" placeholder="Payment terms, contact person..." /></div>' +
        '</div>' +
      '</div>' +
      '<div class="modal-foot">' +
        (editing ? '<button type="button" class="btn" style="margin-right:auto;color:var(--danger);" id="ms-del">Delete</button>' : '') +
        '<button type="button" class="btn" data-close-modal>Cancel</button>' +
        '<button type="button" class="btn btn-primary" id="ms-save">Save Supplier</button>' +
      '</div>'
    );
    setTimeout(function () { if ($('ms-name')) $('ms-name').focus(); }, 40);
    $('ms-save').addEventListener('click', function () {
      var name = ($('ms-name').value || '').trim();
      if (!name) return toast('Supplier / receiver name is required', 'warn');
      var obRaw = ($('ms-ob').value || '').trim();
      var obPaise = 0;
      if (obRaw !== '') {
        var obNum = Number(obRaw);
        if (isNaN(obNum) || obNum < 0) return toast('Opening balance must be 0 or greater', 'warn');
        obPaise = Math.round(obNum * 100);
      }
      var btn = $('ms-save');
      btn.disabled = true;
      api.upsertSupplier({
        id: s ? s.id : null,
        name: name,
        phone: $('ms-phone').value || '',
        gstin: $('ms-gstin').value || '',
        address: $('ms-addr').value || '',
        notes: $('ms-notes').value || '',
        opening_balance_paise: obPaise,
        opening_balance_date: ($('ms-ob-date').value || '').trim()
      }).then(function (saved) {
        closeModal();
        toast(editing ? 'Supplier updated' : 'Supplier added', 'ok');
        if (typeof onSaved === 'function') onSaved(saved);
        else loadSuppliersPage();
      }).catch(function (err) {
        btn.disabled = false;
        showError(err);
      });
    });
    if (editing) {
      $('ms-del').addEventListener('click', function () {
        confirmDialog('Delete supplier "' + s.name + '"? Suppliers with historical bills will be archived.', function () {
          api.deleteSupplier(s.id).then(function () {
            closeModal();
            toast('Supplier removed');
            switchView('suppliers');
          }).catch(function (err) { showError(err); });
        }, { title: 'Delete Supplier', okLabel: 'Delete' });
      });
    }
  }

  function openSupplierOpeningBalanceModal(s, onSaved) {
    if (!s) return;
    var curOb = s.opening_balance_paise || 0;
    var curPaid = s.opening_paid_paise || 0;
    var curDue = s.opening_due_paise || 0;
    var defaultDate = s.opening_balance_date || todayIso();
    var today = todayIso();
    openModal(
      '<div class="modal-head"><h3>Opening Balance &amp; Charges &mdash; ' + esc(s.name) + '</h3><button type="button" class="btn btn-ghost btn-sm" data-close-modal>' + ICONS.close + '</button></div>' +
      '<div class="modal-body">' +
        '<div style="background:var(--bg-muted);padding:10px 12px;border-radius:8px;margin-bottom:12px;font-size:12.5px;">' +
          'Current Opening Balance: <strong>' + money(curOb) + '</strong>' +
          ' &nbsp;|&nbsp; Paid: <strong>' + money(curPaid) + '</strong>' +
          ' &nbsp;|&nbsp; Net Due: <strong style="color:' + (curDue > 0 ? 'var(--danger)' : 'var(--ok)') + ';">' + money(curDue) + '</strong>' +
        '</div>' +
        '<div class="form-grid">' +
          '<div class="field span-2">' +
            '<label for="sob-mode">Action</label>' +
            '<select id="sob-mode" class="input">' +
              '<option value="add" selected>Add Charge / Increase Opening Balance (adds to current ' + esc(money(curOb)) + ')</option>' +
              '<option value="set">Set Exact Opening Balance (replaces current amount)</option>' +
            '</select>' +
          '</div>' +
          '<div class="field"><label for="sob-amt">Amount (Rs.) *</label><input id="sob-amt" class="input mono" type="number" min="0" step="any" placeholder="0.00" /></div>' +
          '<div class="field"><label for="sob-date">As-of Date</label><input id="sob-date" class="input" type="date" value="' + esc(defaultDate) + '" max="' + esc(today) + '" /></div>' +
          '<div class="field span-2"><label for="sob-note">Charge / Reason (optional)</label><input id="sob-note" class="input" placeholder="e.g. Old pending bill, freight charge, adjustment..." /></div>' +
        '</div>' +
        '<div id="sob-preview" class="small muted" style="margin-top:8px;">New Opening Balance: <strong>' + money(curOb) + '</strong></div>' +
      '</div>' +
      '<div class="modal-foot">' +
        '<button type="button" class="btn" data-close-modal>Cancel</button>' +
        '<button type="button" class="btn btn-primary" id="sob-save">Save Opening Balance</button>' +
      '</div>'
    );
    function updatePreview() {
      var mode = $('sob-mode').value;
      var raw = ($('sob-amt').value || '').trim();
      var num = raw === '' ? 0 : Number(raw);
      if (isNaN(num) || num < 0) num = 0;
      var paise = Math.round(num * 100);
      var next = mode === 'add' ? (curOb + paise) : paise;
      if ($('sob-preview')) {
        $('sob-preview').innerHTML = 'New Opening Balance: <strong>' + money(next) + '</strong>' +
          ' (Net Opening Due after paid ' + money(curPaid) + ': <strong>' + money(next - curPaid) + '</strong>)';
      }
    }
    $('sob-mode').addEventListener('change', updatePreview);
    $('sob-amt').addEventListener('input', updatePreview);
    setTimeout(function () { if ($('sob-amt')) $('sob-amt').focus(); }, 40);
    $('sob-save').addEventListener('click', function () {
      var mode = $('sob-mode').value;
      var raw = ($('sob-amt').value || '').trim();
      if (raw === '') return toast('Enter an amount', 'warn');
      var num = Number(raw);
      if (isNaN(num) || num < 0 || (mode === 'add' && num === 0)) {
        return toast(mode === 'add' ? 'Enter a charge amount greater than zero' : 'Amount must be 0 or greater', 'warn');
      }
      var paise = Math.round(num * 100);
      var nextOb = mode === 'add' ? (curOb + paise) : paise;
      var noteTxt = ($('sob-note').value || '').trim();
      var nextNotes = s.notes || '';
      if (noteTxt) {
        var entry = '[' + today + ' ' + (mode === 'add' ? '+Rs.' + num.toFixed(2) : 'OB=Rs.' + num.toFixed(2)) + ': ' + noteTxt + ']';
        nextNotes = nextNotes ? (nextNotes + ' ' + entry) : entry;
      }
      var btn = $('sob-save');
      btn.disabled = true;
      api.upsertSupplier({
        id: s.id,
        name: s.name,
        phone: s.phone || '',
        gstin: s.gstin || '',
        address: s.address || '',
        notes: nextNotes,
        opening_balance_paise: nextOb,
        opening_balance_date: ($('sob-date').value || '').trim()
      }).then(function () {
        closeModal();
        toast(mode === 'add' ? 'Opening balance charge added' : 'Opening balance updated', 'ok');
        if (typeof onSaved === 'function') onSaved();
      }).catch(function (err) {
        btn.disabled = false;
        showError(err);
      });
    });
  }

  function openSupplierDirectPaymentModal(s, defaultHistorical, onSaved) {
    if (!s) return;
    var today = todayIso();
    var suggestedDue = (s.opening_due_paise && s.opening_due_paise > 0)
      ? (s.opening_due_paise / 100).toFixed(2)
      : '';
    openModal(
      '<div class="modal-head"><h3>Record Payment &mdash; ' + esc(s.name) + '</h3><button type="button" class="btn btn-ghost btn-sm" data-close-modal>' + ICONS.close + '</button></div>' +
      '<div class="modal-body">' +
        '<div style="background:var(--bg-muted);padding:10px 12px;border-radius:8px;margin-bottom:12px;font-size:12.5px;">' +
          'Opening Balance: <strong>' + money(s.opening_balance_paise || 0) + '</strong>' +
          ' &nbsp;|&nbsp; Already Paid: <strong>' + money(s.opening_paid_paise || 0) + '</strong>' +
          ' &nbsp;|&nbsp; Net Opening Due: <strong style="color:' + ((s.opening_due_paise || 0) > 0 ? 'var(--danger)' : 'var(--ok)') + ';">' + money(s.opening_due_paise || 0) + '</strong>' +
        '</div>' +
        '<div class="form-grid">' +
          '<div class="field span-2">' +
            '<label for="sdp-type">Payment Type</label>' +
            '<select id="sdp-type" class="input">' +
              '<option value="historical"' + (defaultHistorical !== false ? ' selected' : '') + '>Previous / Historical Payment (already paid earlier; does not affect today\'s drawer)</option>' +
              '<option value="current"' + (defaultHistorical === false ? ' selected' : '') + '>Current Payment (paid from shop today; counted in Reports &amp; Day-End)</option>' +
            '</select>' +
          '</div>' +
          '<div class="field"><label for="sdp-amt">Amount (Rs.) *</label><input id="sdp-amt" class="input mono" type="number" min="0.01" step="any" value="' + esc(suggestedDue) + '" placeholder="0.00" /></div>' +
          '<div class="field"><label for="sdp-date">Payment Date *</label><input id="sdp-date" class="input" type="date" value="' + esc(today) + '" max="' + esc(today) + '" /></div>' +
          '<div class="field"><label for="sdp-method">Method</label>' +
            '<select id="sdp-method" class="input">' +
              '<option value="cash">Cash</option>' +
              '<option value="upi">UPI</option>' +
              '<option value="bank">Bank Transfer</option>' +
              '<option value="card">Card</option>' +
            '</select>' +
          '</div>' +
          '<div class="field"><label for="sdp-notes">Notes / Reference</label><input id="sdp-notes" class="input" placeholder="e.g. Old account settlement / NEFT ref" /></div>' +
        '</div>' +
      '</div>' +
      '<div class="modal-foot">' +
        '<button type="button" class="btn" data-close-modal>Cancel</button>' +
        '<button type="button" class="btn btn-primary" id="sdp-save">Save Payment</button>' +
      '</div>'
    );
    setTimeout(function () { if ($('sdp-amt')) $('sdp-amt').focus(); }, 40);
    $('sdp-save').addEventListener('click', function () {
      var amt = Number($('sdp-amt').value || 0);
      if (!(amt > 0)) return toast('Enter a payment amount greater than zero', 'warn');
      var dt = ($('sdp-date').value || '').trim();
      if (!dt) return toast('Payment date is required', 'warn');
      var isHist = $('sdp-type').value === 'historical';
      var btn = $('sdp-save');
      btn.disabled = true;
      api.recordSupplierPayment({
        supplier_id: s.id,
        amount_paise: Math.round(amt * 100),
        payment_method: $('sdp-method').value || 'cash',
        paid_at: dt,
        notes: ($('sdp-notes').value || '').trim(),
        is_historical: isHist
      }).then(function () {
        closeModal();
        toast(isHist ? 'Previous supplier payment recorded' : 'Supplier payment recorded', 'ok');
        if (typeof onSaved === 'function') onSaved();
      }).catch(function (err) {
        btn.disabled = false;
        showError(err);
      });
    });
  }

  function loadSuppliersPage() {
    if (!isAdmin()) return;
    api.listSuppliers($('sup-page-search') ? $('sup-page-search').value : '').then(function (rows) {
      var list = rows || [];
      var totalBilled = 0;
      var totalDue = 0;
      var totalLinks = 0;
      list.forEach(function (s) {
        totalBilled += s.total_billed_paise || 0;
        totalDue += s.total_due_paise || 0;
        totalLinks += s.product_count || 0;
      });
      if ($('sup-kpis')) {
        $('sup-kpis').innerHTML =
          '<div class="kpi-card"><div class="kpi-label">Suppliers</div><div class="kpi-value">' + count(list.length) + '</div><div class="kpi-sub">Active supplier / receiver profiles</div></div>' +
          '<div class="kpi-card"><div class="kpi-label">Linked Products</div><div class="kpi-value">' + count(totalLinks) + '</div><div class="kpi-sub">Product-supplier mappings</div></div>' +
          '<div class="kpi-card"><div class="kpi-label">Total Purchased</div><div class="kpi-value">' + money(totalBilled) + '</div><div class="kpi-sub">All stock-in bills</div></div>' +
          '<div class="kpi-card"><div class="kpi-label">Balance Due</div><div class="kpi-value" style="color:' + (totalDue > 0 ? 'var(--danger)' : 'var(--ok)') + ';">' + money(totalDue) + '</div><div class="kpi-sub">Pending supplier payouts</div></div>';
      }
      var tb = $('suppliers-page-tbody');
      if (!tb) return;
      if (!list.length) {
        tb.innerHTML = '<tr><td colspan="8" class="text-center muted" style="padding:26px;">No suppliers found. Click "+ Add Supplier" to create one.</td></tr>';
        return;
      }
      tb.innerHTML = list.map(function (s) {
        var due = s.total_due_paise || 0;
        return (
          '<tr class="clickable-row" data-open-sup="' + s.id + '">' +
            '<td><a href="#" class="cust-link" data-open-sup="' + s.id + '">' + esc(s.name) + '</a>' + (s.address ? '<div class="small muted">' + esc(s.address) + '</div>' : '') + '</td>' +
            '<td class="small">' + esc(s.phone || '-') + '</td>' +
            '<td class="mono small">' + esc(s.gstin || '-') + '</td>' +
            '<td class="text-right tabular"><span class="badge badge-blue">' + count(s.product_count) + '</span></td>' +
            '<td class="text-right tabular">' + count(s.bill_count) + '</td>' +
            '<td class="text-right tabular"><strong>' + money(s.total_billed_paise) + '</strong>' + (s.opening_balance_paise > 0 ? '<div class="small muted">OB: ' + money(s.opening_balance_paise) + '</div>' : '') + '</td>' +
            '<td class="text-right tabular">' + (due > 0 ? '<span class="badge badge-red">' + money(due) + '</span>' : (due < 0 ? '<span class="badge badge-green">Adv ' + money(Math.abs(due)) + '</span>' : '<span class="badge badge-gray">Rs. 0.00</span>')) + '</td>' +
            '<td class="text-right" style="white-space:nowrap;">' +
              '<button type="button" class="btn btn-sm btn-primary" data-open-sup="' + s.id + '">View</button> ' +
              '<button type="button" class="btn btn-sm" data-edit-sup="' + s.id + '">Edit</button>' +
            '</td>' +
          '</tr>'
        );
      }).join('');
      tb.querySelectorAll('[data-open-sup]').forEach(function (el) {
        el.addEventListener('click', function (ev) {
          if (ev.target && ev.target.hasAttribute('data-edit-sup')) return;
          ev.preventDefault();
          state.selectedSupplierId = Number(el.getAttribute('data-open-sup'));
          state.sdTab = 'products';
          switchView('supplier-detail');
        });
      });
      tb.querySelectorAll('[data-edit-sup]').forEach(function (b) {
        b.addEventListener('click', function (ev) {
          ev.stopPropagation();
          var id = Number(b.getAttribute('data-edit-sup'));
          var row = list.filter(function (x) { return x.id === id; })[0];
          if (row) openSupplierFormModal(row, loadSuppliersPage);
        });
      });
    }).catch(function (err) {
      showError(err, 'Failed to load suppliers');
    });
  }

  function renderSupplierDetailTabs() {
    document.querySelectorAll('[data-sd-tab]').forEach(function (t) {
      t.classList.toggle('active', t.getAttribute('data-sd-tab') === state.sdTab);
    });
    if ($('sd-products-wrap')) $('sd-products-wrap').classList.toggle('hidden', state.sdTab !== 'products');
    if ($('sd-bills-wrap')) $('sd-bills-wrap').classList.toggle('hidden', state.sdTab !== 'bills');
    if ($('sd-payments-wrap')) $('sd-payments-wrap').classList.toggle('hidden', state.sdTab !== 'payments');
  }

  function openLinkSupplierProductModal(supplierId) {
    api.listProducts({}).then(function (products) {
      if (!products.length) {
        toast('Add a product first before linking', 'warn');
        return;
      }
      var opts = products.map(function (p) {
        return '<option value="' + p.id + '" data-cost="' + (p.cost_paise || 0) + '">' + esc(p.sku) + ' - ' + esc(p.name) + '</option>';
      }).join('');
      openModal(
        '<div class="modal-head"><h3>Link Product to Supplier</h3><button type="button" class="btn btn-ghost btn-sm" data-close-modal>' + ICONS.close + '</button></div>' +
        '<div class="modal-body">' +
          '<div class="form-grid">' +
            '<div class="field span-2"><label for="lsp-prod">Product *</label><select id="lsp-prod" class="select">' + opts + '</select></div>' +
            '<div class="field"><label for="lsp-cost">Last Purchase Cost (Rs.)</label><input id="lsp-cost" class="input tabular" type="number" min="0" step="any" value="0.00" /></div>' +
            '<div class="field"><label for="lsp-sku">Supplier SKU / Code (optional)</label><input id="lsp-sku" class="input mono" placeholder="Supplier reference code" /></div>' +
          '</div>' +
        '</div>' +
        '<div class="modal-foot"><button type="button" class="btn" data-close-modal>Cancel</button><button type="button" class="btn btn-primary" id="btn-lsp-save">Link Product</button></div>'
      );
      function syncCost() {
        var sel = $('lsp-prod');
        var opt = sel && sel.options[sel.selectedIndex];
        var cp = opt ? Number(opt.getAttribute('data-cost') || 0) : 0;
        if ($('lsp-cost')) $('lsp-cost').value = (cp / 100).toFixed(2);
      }
      $('lsp-prod').addEventListener('change', syncCost);
      syncCost();
      $('btn-lsp-save').addEventListener('click', function () {
        var btn = $('btn-lsp-save');
        btn.disabled = true;
        api.linkSupplierProduct({
          supplier_id: supplierId,
          product_id: Number($('lsp-prod').value),
          last_cost_paise: parsePaiseExact($('lsp-cost').value || '0'),
          supplier_sku: $('lsp-sku').value || ''
        }).then(function () {
          closeModal();
          toast('Product linked to supplier', 'ok');
          loadSupplierDetailView(supplierId);
        }).catch(function (err) {
          btn.disabled = false;
          showError(err);
        });
      });
    }).catch(function (err) { showError(err); });
  }

  function loadSupplierDetailView(supplierId) {
    if (!supplierId) return switchView('suppliers');
    renderSupplierDetailTabs();
    api.getSupplierDetail(supplierId).then(function (d) {
      var s = d.supplier;
      state.currentSupplierDetail = d;
      if ($('sd-name')) $('sd-name').textContent = s.name;
      if ($('sd-meta')) {
        var meta = [];
        if (s.phone) meta.push('Phone: ' + s.phone);
        if (s.gstin) meta.push('GSTIN: ' + s.gstin);
        if (s.address) meta.push(s.address);
        $('sd-meta').textContent = meta.length ? meta.join(' | ') : 'No contact details saved';
      }
      if ($('sd-kpis')) {
        var obPaise = s.opening_balance_paise || 0;
        var obPaid = s.opening_paid_paise || 0;
        var obDue = s.opening_due_paise || 0;
        var obSub = obPaise > 0
          ? ('Paid ' + money(obPaid) + (s.opening_balance_date ? ' | as of ' + s.opening_balance_date : ''))
          : (obPaid > 0 ? ('Advance paid ' + money(obPaid)) : 'Click Opening Balance to set');
        var totalDue = s.total_due_paise || 0;
        var dueLabel = totalDue < 0 ? 'Advance Credit' : 'Balance Due';
        var dueSub = totalDue < 0 ? 'Overpaid / advance to supplier' : ('Bills + Opening Due (' + money(obDue) + ')');
        $('sd-kpis').innerHTML =
          '<div class="kpi-card"><div class="kpi-label">Supplied Products</div><div class="kpi-value">' + count((d.products || []).length) + '</div><div class="kpi-sub">Linked SKUs</div></div>' +
          '<div class="kpi-card"><div class="kpi-label">Opening Balance</div><div class="kpi-value">' + money(obPaise) + '</div><div class="kpi-sub">' + esc(obSub) + '</div></div>' +
          '<div class="kpi-card"><div class="kpi-label">Total Billed</div><div class="kpi-value">' + money(s.total_billed_paise) + '</div><div class="kpi-sub">' + (d.purchases || []).length + ' stock-in bill(s)</div></div>' +
          '<div class="kpi-card"><div class="kpi-label">' + dueLabel + '</div><div class="kpi-value" style="color:' + (totalDue > 0 ? 'var(--danger)' : 'var(--ok)') + ';">' + money(Math.abs(totalDue)) + '</div><div class="kpi-sub">' + esc(dueSub) + '</div></div>';
      }
      var ptb = $('sd-products-tbody');
      var prods = d.products || [];
      if (ptb) {
        ptb.innerHTML = prods.length
          ? prods.map(function (pr) {
              return '<tr>' +
                '<td class="mono"><strong>' + esc(pr.sku) + '</strong></td>' +
                '<td><strong>' + esc(pr.name) + '</strong></td>' +
                '<td>' + esc(pr.category || '-') + '</td>' +
                '<td class="text-right tabular">' + printer.fmtQty(pr.current_stock_qty) + ' ' + esc(pr.unit) + '</td>' +
                '<td class="text-right tabular">' + money(pr.last_cost_paise) + '</td>' +
                '<td class="mono small">' + esc(pr.supplier_sku || '-') + '</td>' +
                '<td class="text-right"><button type="button" class="btn btn-sm" style="color:var(--danger);" data-sd-unlink="' + pr.product_id + '">Unlink</button></td>' +
              '</tr>';
            }).join('')
          : '<tr><td colspan="7" class="text-center muted" style="padding:20px;">No products linked to this supplier yet. Click "Link Product" or create a Stock-In bill.</td></tr>';
        ptb.querySelectorAll('[data-sd-unlink]').forEach(function (b) {
          b.addEventListener('click', function () {
            confirmDialog('Unlink this product from ' + s.name + '? Past stock-in bills are preserved.', function () {
              api.unlinkSupplierProduct(s.id, Number(b.getAttribute('data-sd-unlink'))).then(function () {
                toast('Product unlinked');
                loadSupplierDetailView(s.id);
              }).catch(function (err) { showError(err); });
            }, { title: 'Unlink Product', okLabel: 'Unlink' });
          });
        });
      }
      var btb = $('sd-bills-tbody');
      var bills = d.purchases || [];
      if (btb) {
        btb.innerHTML = bills.length
          ? bills.map(function (b) {
              var stBadge = b.status === 'paid' ? '<span class="badge badge-green">Paid</span>'
                : (b.status === 'partial' ? '<span class="badge badge-amber">Partial</span>'
                  : (b.status === 'voided' ? '<span class="badge badge-gray">Voided</span>' : '<span class="badge badge-red">Unpaid</span>'));
              return '<tr>' +
                '<td class="small">' + esc(b.purchase_date) + '</td>' +
                '<td class="mono"><strong>' + esc(b.bill_no) + '</strong></td>' +
                '<td class="text-right tabular">' + count(b.item_count) + '</td>' +
                '<td class="text-right tabular"><strong>' + money(b.total_paise) + '</strong></td>' +
                '<td class="text-right tabular">' + money(b.paid_amount_paise) + '</td>' +
                '<td class="text-right tabular">' + money(b.balance_due_paise) + '</td>' +
                '<td>' + stBadge + '</td>' +
                '<td class="text-right"><button type="button" class="btn btn-sm" data-sd-bill="' + b.id + '">Details</button>' +
                (b.status !== 'voided' && b.balance_due_paise > 0 ? ' <button type="button" class="btn btn-sm btn-amber" data-sd-pay="' + b.id + '">Pay Due</button>' : '') +
                '</td>' +
              '</tr>';
            }).join('')
          : '<tr><td colspan="8" class="text-center muted" style="padding:20px;">No stock-in bills recorded for this supplier yet.</td></tr>';
        btb.querySelectorAll('[data-sd-bill]').forEach(function (btn) {
          btn.addEventListener('click', function () {
            openStockPurchaseDetailModal(Number(btn.getAttribute('data-sd-bill')));
          });
        });
        btb.querySelectorAll('[data-sd-pay]').forEach(function (btn) {
          btn.addEventListener('click', function () {
            var id = Number(btn.getAttribute('data-sd-pay'));
            var row = bills.filter(function (x) { return x.id === id; })[0];
            if (row) openStockPurchasePayModal(row);
          });
        });
      }
      var paytb = $('sd-payments-tbody');
      var mergedPays = [];
      (d.payments || []).forEach(function (pay) {
        mergedPays.push({
          kind: 'bill',
          id: pay.id,
          paid_at: pay.paid_at || '',
          refLabel: pay.bill_no || ('#' + pay.purchase_id),
          badge: '',
          payment_method: pay.payment_method || '',
          amount_paise: pay.amount_paise || 0,
          notes: pay.notes || '',
          created_by: pay.created_by || '',
          voided_at: pay.voided_at || '',
          void_reason: pay.void_reason || ''
        });
      });
      (d.direct_payments || []).forEach(function (pay) {
        mergedPays.push({
          kind: 'direct',
          id: pay.id,
          paid_at: pay.paid_at || '',
          refLabel: pay.is_historical ? 'Previous Payment' : 'Opening / Direct',
          badge: pay.is_historical ? 'badge-amber' : 'badge-green',
          payment_method: pay.payment_method || '',
          amount_paise: pay.amount_paise || 0,
          notes: pay.notes || '',
          created_by: pay.created_by || '',
          voided_at: pay.voided_at || '',
          void_reason: pay.void_reason || ''
        });
      });
      mergedPays.sort(function (a, b) {
        if (a.paid_at < b.paid_at) return 1;
        if (a.paid_at > b.paid_at) return -1;
        return b.id - a.id;
      });
      if (paytb) {
        paytb.innerHTML = mergedPays.length
          ? mergedPays.map(function (pay) {
              var isVoid = Boolean(pay.voided_at);
              var refHtml = pay.kind === 'direct'
                ? '<span class="badge ' + pay.badge + '" style="text-decoration:none;">' + esc(pay.refLabel) + '</span>'
                : '<span class="mono"><strong>' + esc(pay.refLabel) + '</strong></span>';
              var actHtml = (!isVoid && pay.kind === 'direct')
                ? '<button type="button" class="btn btn-sm" style="color:var(--danger);" data-sd-void-dpay="' + pay.id + '">Void</button>'
                : '';
              return '<tr style="' + (isVoid ? 'opacity:0.6;text-decoration:line-through;' : '') + '">' +
                '<td class="small mono">' + esc(pay.paid_at) + '</td>' +
                '<td>' + refHtml + (isVoid ? ' <span class="badge badge-gray" style="text-decoration:none;">Voided</span>' : '') + '</td>' +
                '<td><span class="badge badge-blue">' + esc((pay.payment_method || '').toUpperCase()) + '</span></td>' +
                '<td class="text-right tabular"><strong>' + money(pay.amount_paise) + '</strong></td>' +
                '<td class="small">' + esc(isVoid ? (pay.void_reason || pay.notes || 'Voided') : (pay.notes || '-')) + '</td>' +
                '<td class="small">' + esc(pay.created_by || '-') + '</td>' +
                '<td class="text-right">' + actHtml + '</td>' +
              '</tr>';
            }).join('')
          : '<tr><td colspan="7" class="text-center muted" style="padding:20px;">No payments recorded yet.</td></tr>';
        paytb.querySelectorAll('[data-sd-void-dpay]').forEach(function (btn) {
          btn.addEventListener('click', function () {
            var pid = Number(btn.getAttribute('data-sd-void-dpay'));
            promptReasonModal(
              'Void Supplier Payment',
              'Enter reason for voiding this supplier payment:',
              'Void Payment',
              function (reason) {
                api.voidSupplierPayment({ payment_id: pid, reason: reason }).then(function () {
                  toast('Supplier payment voided', 'ok');
                  loadSupplierDetailView(s.id);
                }).catch(function (err) { showError(err); });
              }
            );
          });
        });
      }
    }).catch(function (err) {
      showError(err, 'Failed to load supplier details');
      switchView('suppliers');
    });
  }

  function editStockPurchase(id) {
    api.getStockPurchase(id).then(function (p) {
      openNewStockPurchaseModal({
        edit: p,
        unchanged: true,
        supplier_id: p.supplier_id,
        supplier_name: p.supplier_name,
        supplier_phone: p.supplier_phone,
        supplier_gstin: p.supplier_gstin,
        supplier_address: p.supplier_address,
        purchase_date: p.purchase_date,
        bill_no: p.bill_no,
        due_date: p.due_date,
        payment_method: p.payment_method,
        extras: p.extra_expenses.map(function (x) { return { note: x.note, amount: (x.amount_paise / 100).toFixed(2) }; }),
        gst_mode: p.gst_mode,
        gst_type: p.gst_mode === 'total' && !p.gst_rate_bps ? 'flat' : 'percent',
        gst_value: p.gst_mode === 'total' ? (p.gst_rate_bps ? String(p.gst_rate_bps / 100) : (p.gst_paise / 100).toFixed(2)) : '',
        round_off: p.round_off_paise ? (p.round_off_paise / 100).toFixed(2) : '',
        notes: p.notes,
        items: p.items.filter(function (it) { return it.product_id; }).map(function (it) {
          return {
            product_id: it.product_id,
            qty: it.qty,
            unit_cost: (it.unit_cost_paise / 100).toFixed(2),
            discount: it.discount_paise ? (it.discount_paise / 100).toFixed(2) : '',
            gst: p.gst_mode === 'product' ? String(it.gst_rate_bps / 100) : undefined,
            update_product_cost: it.updated_cost
          };
        })
      });
    }).catch(function (err) { showError(err); });
  }

  // A new bill, or with `draft.edit` a saved one that is being corrected.
  function openNewStockPurchaseModal(draft) {
    Promise.all([
      api.listSuppliers(''),
      api.listProducts({})
    ]).then(function (results) {
      var suppliers = results[0] || [];
      var products = results[1] || [];
      var d = draft || {};
      var edit = d.edit || null;
      if (!products.length && !edit) {
        toast('Add your first product SKU to begin stocking in', 'warn');
        openProductModal(null, function (saved) {
          if (saved) openNewStockPurchaseModal();
        });
        return;
      }
      // Lines of products that no longer exist stay on the bill as they are.
      var gone = edit ? edit.items.filter(function (it) { return !it.product_id; }) : [];
      var goneTotal = gone.reduce(function (sum, it) { return sum + it.line_total_paise; }, 0);
      var supOpts = '<option value="">New supplier</option>' +
        suppliers.map(function (s) {
          return '<option value="' + s.id + '"' + (Number(d.supplier_id || 0) === s.id ? ' selected' : '') + '>' + esc(s.name) + (s.phone ? (' (' + esc(s.phone) + ')') : '') + '</option>';
        }).join('');
      var payMethod = d.payment_method || 'cash';
      function productLabel(p) { return p.sku + ' - ' + p.name; }

      openModal(
        '<div class="modal-head"><h3>' + (edit ? 'Edit Stock-In Bill ' + esc(edit.bill_no) : 'New Stock-In Bill') + '</h3><button type="button" class="btn btn-ghost btn-sm" data-close-modal aria-label="Close">' + ICONS.close + '</button></div>' +
        '<div class="modal-body po-layout">' +
          '<div class="po-main">' +
            '<div class="po-grid">' +
              '<div class="field"><label for="po-sup-pick">Saved Supplier</label><select id="po-sup-pick" class="select">' + supOpts + '</select></div>' +
              '<div class="field"><label for="po-sup-name">Supplier Name *</label><input id="po-sup-name" class="input" value="' + esc(d.supplier_name || '') + '" placeholder="e.g. Shree Wholesale Traders" /></div>' +
              '<div class="field"><label for="po-date">Bill Date *</label><input id="po-date" class="input" type="date" max="' + todayIso() + '" value="' + esc(d.purchase_date || todayIso()) + '" /></div>' +
              '<div class="field"><label for="po-bill-no">Supplier Bill #</label><input id="po-bill-no" class="input mono" value="' + esc(d.bill_no || '') + '" placeholder="Auto if blank" /></div>' +
            '</div>' +
            '<details class="po-more"><summary>Phone, GSTIN and address <span class="muted" id="po-sup-brief"></span></summary>' +
              '<div class="po-grid po-grid-3">' +
                '<div class="field"><label for="po-sup-phone">Phone</label><input id="po-sup-phone" class="input" value="' + esc(d.supplier_phone || '') + '" /></div>' +
                '<div class="field"><label for="po-sup-gstin">GSTIN</label><input id="po-sup-gstin" class="input mono" value="' + esc(d.supplier_gstin || '') + '" /></div>' +
                '<div class="field"><label for="po-sup-addr">Address</label><input id="po-sup-addr" class="input" value="' + esc(d.supplier_address || '') + '" /></div>' +
              '</div>' +
            '</details>' +
            '<div class="po-add">' +
              '<div class="field"><label for="po-find">Add Product</label>' +
                '<input id="po-find" class="input" list="po-find-list" autocomplete="off" placeholder="Scan barcode, or type SKU or name" />' +
                '<datalist id="po-find-list">' + products.map(function (p) {
                  return '<option value="' + esc(productLabel(p)) + '">' + esc((p.barcode ? p.barcode + ' | ' : '') + 'Stock ' + printer.fmtQty(p.stock_qty) + ' ' + p.unit) + '</option>';
                }).join('') + '</datalist>' +
              '</div>' +
              '<button type="button" class="btn" id="btn-po-add-row">Add</button>' +
              '<button type="button" class="btn" id="btn-po-new-sku">' + ICONS.plus + 'New Product</button>' +
            '</div>' +
            '<div class="table-wrap po-lines">' +
              '<table class="data-table"><thead><tr><th>Product</th><th class="text-right">Qty</th><th class="text-right">Unit Cost (Rs.)</th><th class="text-right">Item Discount</th><th class="text-right po-gst-col">GST %</th><th class="text-right">Total</th><th></th></tr></thead>' +
              '<tbody id="po-lines-tbody"></tbody></table>' +
              gone.map(function (it) {
                return '<div class="small muted">' + esc(it.name) + ' x ' + printer.fmtQty(it.qty) + ', ' + money(it.line_total_paise) + ' (deleted product, stays on the bill)</div>';
              }).join('') +
              '<div id="po-empty" class="muted small text-center">No products added yet.</div>' +
            '</div>' +
            '<div class="field"><label for="po-notes">Notes</label><input id="po-notes" class="input" value="' + esc(d.notes || '') + '" placeholder="Batch, vehicle #, terms..." /></div>' +
          '</div>' +
          '<div class="po-side">' +
            '<div class="po-side-title"><label for="po-gst-mode">GST</label></div>' +
            '<select id="po-gst-mode" class="select">' +
              [['', 'No GST, or already in the prices'], ['total', 'On the total amount'], ['product', 'As per each product']].map(function (m) {
                return '<option value="' + m[0] + '"' + ((d.gst_mode || '') === m[0] ? ' selected' : '') + '>' + m[1] + '</option>';
              }).join('') +
            '</select>' +
            '<div class="po-disc" id="po-gst-total"><input id="po-gst-value" class="input tabular text-right" type="number" min="0" step="any" aria-label="GST on the total amount" value="' + esc(d.gst_value || '') + '" />' +
              '<select id="po-gst-type" class="select" aria-label="GST type"><option value="percent">%</option><option value="flat"' + (d.gst_type === 'flat' ? ' selected' : '') + '>Rs.</option></select></div>' +
            '<div class="po-side-title">Extra Expense</div>' +
            '<div id="po-extras"></div>' +
            '<datalist id="po-extra-list"><option value="Transport"></option><option value="Loading"></option><option value="Customs duty"></option><option value="Packing"></option><option value="Insurance"></option></datalist>' +
            '<button type="button" class="btn btn-sm po-extra-add" id="btn-po-extra-add">' + ICONS.plus + 'Add Expense</button>' +
            '<div class="po-sum">' +
              '<div><span>Items</span><span id="po-sum-items" class="tabular"></span></div>' +
              '<div><span>Item discounts</span><span id="po-sum-disc" class="tabular"></span></div>' +
              '<div id="po-sum-gst-row"><span>GST</span><span id="po-sum-gst" class="tabular"></span></div>' +
              '<div><span>Extra expense</span><span id="po-sum-extra" class="tabular"></span></div>' +
              '<div class="po-round"><label><input type="checkbox" class="switch" role="switch" id="po-round-on"' + (d.round_off ? ' checked' : '') + ' /> Round off</label>' +
                '<input id="po-round" class="input tabular text-right" type="number" min="-10" max="10" step="any" aria-label="Round off (Rs.)" value="' + esc(d.round_off || '') + '" /></div>' +
              '<div class="po-sum-total"><span>Bill Total</span><strong id="po-grand-total" class="tabular"></strong></div>' +
            '</div>' +
            '<div class="po-side-title">Payment</div>' +
            (edit ? '<div class="po-sum"><div><span>Paid so far</span><strong class="tabular">' + money(edit.paid_amount_paise) + '</strong></div></div>' : '') +
            '<div class="po-grid' + (edit ? ' hidden' : '') + '">' +
              '<div class="field"><label for="po-init-paid">Paid Now (Rs.)</label><input id="po-init-paid" class="input tabular" type="number" min="0" step="any" value="' + esc(d.initial_paid || '') + '" placeholder="Full amount" /></div>' +
              '<div class="field"><label for="po-method">Method</label><select id="po-method" class="select">' +
                ['cash', 'upi', 'card', 'bank'].map(function (m) {
                  return '<option value="' + m + '"' + (payMethod === m ? ' selected' : '') + '>' + m.toUpperCase() + '</option>';
                }).join('') +
              '</select></div>' +
            '</div>' +
            '<div class="small muted">' + (edit ? 'Payments are not changed here. Use Pay Due for what is left.' : 'Leave blank if paid in full. Enter 0 to pay later.') + '</div>' +
            '<div class="po-sum"><div><span>Balance Due</span><strong id="po-grand-due" class="tabular"></strong></div>' +
              '<div id="po-owed" class="po-sum-total hidden"><span>Total due to supplier</span><span id="po-sup-total" class="tabular"></span></div></div>' +
            '<div class="field hidden" id="po-due-wrap"><label for="po-due">Balance Due Date (optional)</label><input id="po-due" class="input" type="date" value="' + esc(d.due_date || '') + '" /></div>' +
          '</div>' +
        '</div>' +
        '<div class="modal-foot">' +
          '<button type="button" class="btn" data-close-modal>Cancel</button><button type="button" class="btn btn-primary" id="btn-po-save">' + (edit ? 'Save Changes' : 'Save &amp; Add Stock') + '</button>' +
        '</div>',
        'xl'
      );

      modalDirty = Boolean(d.items && !d.unchanged); // back from New Product with work in progress
      var tbody = $('po-lines-tbody');
      var roundTyped = null; // not known yet for an amount that came with the draft
      function rowsOf() { return Array.prototype.slice.call(tbody.querySelectorAll('tr')); }

      function percentToBps(text) {
        var bps = Math.round(Number(text || 0) * 100);
        return bps >= 0 && bps <= 4000 ? bps : NaN;
      }

      function gstOn(paise, bps) { return Math.round(paise * bps / 10000); }

      // GST on the whole bill, where `net` is the items after discount. NaN marks a bad rate or amount.
      function billGst(net) {
        var mode = $('po-gst-mode').value;
        if (mode === 'total') {
          var raw = $('po-gst-value').value;
          if ($('po-gst-type').value === 'percent') return gstOn(net, percentToBps(raw));
          var typed = parsePaiseExact(raw || '0');
          return typed >= 0 && typed <= gstOn(net, 4000) ? typed : NaN;
        }
        if (mode !== 'product') return 0;
        return rowsOf().reduce(function (sum, tr) {
          var r = readRow(tr);
          return sum + (r.goodQty && r.goodCost && r.goodDisc ? gstOn(r.gross - r.disc, r.gst_bps) : 0);
        }, gone.reduce(function (sum, it) { return sum + gstOn(it.line_total_paise, it.gst_rate_bps); }, 0));
      }

      function showGstMode() {
        var mode = $('po-gst-mode').value;
        $('po-gst-total').classList.toggle('hidden', mode !== 'total');
        $('po-sum-gst-row').classList.toggle('hidden', !mode);
        tbody.parentNode.classList.toggle('po-with-gst', mode === 'product');
      }
      showGstMode();

      // All amounts of one row in paise, rounded the same way as the server. NaN marks a bad field.
      function readRow(tr) {
        var qty = Number(tr.querySelector('.po-row-qty').value || 0);
        var cost = parsePaiseExact(tr.querySelector('.po-row-cost').value || '0');
        var gross = Math.round(Math.round(qty * 1000) * cost / 1000);
        var rawDisc = tr.querySelector('.po-row-disc').value.trim();
        var disc = 0;
        if (rawDisc !== '') {
          disc = tr.querySelector('.po-row-disc-type').value === 'percent'
            ? Math.round(gross * Number(rawDisc) / 100)
            : parsePaiseExact(rawDisc);
        }
        return {
          product_id: Number(tr.getAttribute('data-pid')),
          qty: qty,
          cost: cost,
          gross: gross,
          disc: disc,
          gst_bps: percentToBps(tr.querySelector('.po-row-gst').value),
          goodQty: isFinite(qty) && Math.round(qty * 1000) > 0,
          goodCost: isFinite(cost) && cost >= 0,
          goodDisc: isFinite(disc) && disc >= 0 && !(disc > gross)
        };
      }

      // The saved supplier on the form. A typed name counts too, because saving matches by name.
      function currentSupplier() {
        var sid = Number($('po-sup-pick').value || 0);
        var name = $('po-sup-name').value.trim().toLowerCase();
        return suppliers.filter(function (s) { return sid ? s.id === sid : (name && s.name.trim().toLowerCase() === name); })[0] || null;
      }

      // All the shop owes this supplier once this bill is saved, opening balance included. Below zero is an advance.
      function showSupplierDue(billDue) {
        var sup = currentSupplier();
        var total = (sup ? sup.total_due_paise || 0 : 0) + billDue;
        if (sup && edit && edit.supplier_id === sup.id) total -= edit.balance_due_paise;
        $('po-owed').classList.toggle('hidden', !sup);
        $('po-sup-total').textContent = total < 0 ? 'Advance ' + money(-total) : money(total);
      }

      function extraRows() {
        return Array.prototype.map.call($('po-extras').children, function (row) {
          var note = row.querySelector('.po-extra-note');
          var amt = row.querySelector('.po-extra-amt');
          return { note: note.value.trim(), amtEl: amt, paise: parsePaiseExact(amt.value || '0') };
        });
      }

      function addExtraRow(preset) {
        var row = document.createElement('div');
        row.className = 'po-extra';
        row.innerHTML =
          '<input class="input po-extra-note" list="po-extra-list" maxlength="80" autocomplete="off" aria-label="Extra expense for" placeholder="Transport" value="' + esc(preset.note || '') + '" />' +
          '<input class="input tabular text-right po-extra-amt" type="number" min="0" step="any" aria-label="Extra expense amount (Rs.)" placeholder="0.00" value="' + esc(preset.amount || '') + '" />' +
          '<button type="button" class="btn btn-sm btn-ghost po-extra-del" title="Remove" aria-label="Remove extra expense">' + ICONS.trash + '</button>';
        $('po-extras').appendChild(row);
        row.querySelector('.po-extra-amt').addEventListener('input', recalcPoTotal);
        row.querySelector('.po-extra-del').addEventListener('click', function () {
          row.parentNode.removeChild(row);
          $('btn-po-extra-add').disabled = false;
          modalDirty = true;
          recalcPoTotal();
          $('btn-po-extra-add').focus();
        });
        $('btn-po-extra-add').disabled = $('po-extras').children.length >= 20;
        return row;
      }

      // To the nearest rupee, unless another amount was typed to match the supplier's bill. NaN marks a bad one.
      function roundOff(total) {
        var on = $('po-round-on').checked;
        $('po-round').classList.toggle('hidden', !on);
        if (!on) return 0;
        if (roundTyped === null) roundTyped = parsePaiseExact($('po-round').value || '0') !== Math.round(total / 100) * 100 - total && $('po-round').value !== '';
        if (!roundTyped) $('po-round').value = ((Math.round(total / 100) * 100 - total) / 100).toFixed(2);
        var v = parsePaiseExact($('po-round').value || '0');
        var ok = isFinite(v) && Math.abs(v) <= 1000;
        $('po-round').classList.toggle('input-bad', !ok);
        return ok ? v : 0;
      }

      function recalcPoTotal() {
        var items = goneTotal;
        var discounts = 0;
        rowsOf().forEach(function (tr) {
          var r = readRow(tr);
          var ok = r.goodQty && r.goodCost;
          tr.querySelector('.po-row-disc').classList.toggle('input-bad', ok && !r.goodDisc);
          tr.querySelector('.po-row-gst').classList.toggle('input-bad', isNaN(r.gst_bps));
          var gross = ok ? r.gross : 0;
          var disc = ok && r.goodDisc ? r.disc : 0;
          tr.querySelector('.po-row-total').textContent = money(gross - disc);
          items += gross;
          discounts += disc;
        });
        var extra = extraRows().reduce(function (sum, x) { return sum + (x.paise > 0 ? x.paise : 0); }, 0);
        var gst = billGst(items - discounts);
        $('po-gst-value').classList.toggle('input-bad', isNaN(gst));
        gst = gst || 0;
        var total = items - discounts + gst + extra;
        total += roundOff(total);
        $('po-sum-items').textContent = money(items);
        $('po-sum-disc').textContent = (discounts > 0 ? '- ' : '') + money(discounts);
        $('po-sum-gst').textContent = money(gst);
        $('po-sum-extra').textContent = money(extra);
        $('po-grand-total').textContent = money(total);
        var rawInit = String($('po-init-paid').value || '').trim();
        var paidNow = edit ? edit.paid_amount_paise : (rawInit === '' ? total : parsePaiseExact(rawInit));
        if (!isFinite(paidNow) || paidNow < 0) paidNow = 0;
        var due = Math.max(0, total - paidNow);
        $('po-grand-due').textContent = money(due);
        $('po-grand-due').style.color = due > 0 ? 'var(--danger)' : 'var(--ok)';
        $('po-due-wrap').classList.toggle('hidden', due <= 0);
        showSupplierDue(due);
        $('po-empty').classList.toggle('hidden', rowsOf().length > 0);
      }

      function addPoRow(p, preset) {
        var it = preset || {};
        var name = esc(p.name);
        var tr = document.createElement('tr');
        tr.setAttribute('data-pid', String(p.id));
        tr.innerHTML =
          '<td><strong>' + name + '</strong><div class="small muted"><span class="mono">' + esc(p.sku) + '</span>' + (p.stock_qty === undefined ? '' : ' | Stock ' + printer.fmtQty(p.stock_qty) + ' ' + esc(p.unit)) + '</div>' +
            '<label class="small po-upd" title="Sets the product cost to the price after discount"><input type="checkbox" class="po-row-updcost"' + (it.update_product_cost !== false ? ' checked' : '') + ' /> Update cost price</label></td>' +
          '<td><input type="number" class="input tabular text-right po-row-qty" min="0.001" step="any" value="' + esc(it.qty !== undefined ? it.qty : '1') + '" aria-label="Quantity of ' + name + '" /></td>' +
          '<td><input type="number" class="input tabular text-right po-row-cost" min="0" step="any" value="' + esc(it.unit_cost || ((p.cost_paise || 0) / 100).toFixed(2)) + '" aria-label="Unit cost of ' + name + '" /></td>' +
          '<td><div class="po-disc"><input type="number" class="input tabular text-right po-row-disc" min="0" step="any" placeholder="0" value="' + esc(it.discount || '') + '" aria-label="Discount on ' + name + '" />' +
            '<select class="select po-row-disc-type" aria-label="Discount type for ' + name + '"><option value="flat">Rs.</option><option value="percent"' + (it.discount_type === 'percent' ? ' selected' : '') + '>%</option></select></div></td>' +
          '<td class="po-gst-col"><input type="number" class="input tabular text-right po-row-gst" min="0" max="40" step="any" value="' + esc(it.gst !== undefined ? it.gst : String((p.gst_rate_bps || 0) / 100)) + '" aria-label="GST % of ' + name + '" /></td>' +
          '<td class="text-right tabular"><strong class="po-row-total"></strong></td>' +
          '<td class="text-center"><button type="button" class="btn btn-sm btn-ghost po-row-del" title="Remove" aria-label="Remove ' + name + '">' + ICONS.trash + '</button></td>';
        tbody.appendChild(tr);
        tr.querySelectorAll('input[type="number"]').forEach(function (inp) {
          inp.addEventListener('input', recalcPoTotal);
        });
        tr.querySelector('.po-row-disc-type').addEventListener('change', recalcPoTotal);
        tr.querySelector('.po-row-del').addEventListener('click', function () {
          tbody.removeChild(tr);
          recalcPoTotal();
          $('po-find').focus();
        });
        return tr;
      }

      function productById(id) {
        id = Number(id);
        var p = products.filter(function (x) { return x.id === id; })[0];
        // A product that was switched off since is not in the list, but must not drop off the bill.
        if (!p && edit) {
          var it = edit.items.filter(function (x) { return x.product_id === id; })[0];
          if (it) p = { id: id, sku: it.sku, name: it.name, unit: it.unit, cost_paise: it.unit_cost_paise };
        }
        return p;
      }

      // A product already on the bill gets one more instead of a second row, so repeat scans count up.
      function addProduct(p) {
        var tr = rowsOf().filter(function (x) { return Number(x.getAttribute('data-pid')) === p.id; })[0];
        if (tr) {
          var q = tr.querySelector('.po-row-qty');
          q.value = String(Math.round((Number(q.value || 0) + 1) * 1000) / 1000);
        } else {
          tr = addPoRow(p, null);
        }
        $('po-find').value = '';
        recalcPoTotal();
        tr.scrollIntoView({ block: 'nearest' });
        return tr;
      }

      function exactProduct(text) {
        var t = text.trim().toLowerCase();
        if (!t) return null;
        return products.filter(function (p) {
          return productLabel(p).toLowerCase() === t || p.sku.toLowerCase() === t || (p.barcode && p.barcode.toLowerCase() === t);
        })[0] || null;
      }

      function addFromSearch() {
        var text = $('po-find').value.trim();
        if (!text) return $('po-find').focus();
        var hit = exactProduct(text);
        if (!hit) {
          var t = text.toLowerCase();
          var near = products.filter(function (p) { return productLabel(p).toLowerCase().indexOf(t) >= 0; });
          if (!near.length) return toast('No product matches "' + text + '". Use New Product to create it.', 'warn');
          if (near.length > 1) return toast(near.length + ' products match "' + text + '". Type more or pick one from the list.', 'warn');
          hit = near[0];
        }
        addProduct(hit);
        $('po-find').focus();
      }

      (d.extras && d.extras.length ? d.extras : [{}]).forEach(addExtraRow);
      (d.items || []).forEach(function (it) {
        var p = productById(it.product_id);
        if (p) addPoRow(p, it);
      });

      function showSupplierBrief() {
        var bits = [$('po-sup-phone').value, $('po-sup-gstin').value, $('po-sup-addr').value].filter(function (x) { return x.trim(); });
        $('po-sup-brief').textContent = bits.length ? '(' + bits.join(' | ') + ')' : '(optional)';
      }
      ['po-sup-phone', 'po-sup-gstin', 'po-sup-addr'].forEach(function (id) {
        $(id).addEventListener('input', showSupplierBrief);
      });
      showSupplierBrief();
      recalcPoTotal();
      var opened = document.activeElement;
      setTimeout(function () {
        var first = $('po-sup-name');
        // Someone quick may already be in another field or its calendar.
        if (!first || document.activeElement !== opened) return;
        (first.value ? $('po-find') : first).focus();
      }, 40);

      function snapshotPoDraft() {
        return {
          edit: edit,
          supplier_id: Number($('po-sup-pick').value || 0) || null,
          supplier_name: $('po-sup-name').value || '',
          supplier_phone: $('po-sup-phone').value || '',
          supplier_gstin: $('po-sup-gstin').value || '',
          supplier_address: $('po-sup-addr').value || '',
          purchase_date: $('po-date').value || todayIso(),
          bill_no: $('po-bill-no').value || '',
          due_date: $('po-due').value || '',
          payment_method: $('po-method').value || 'cash',
          initial_paid: $('po-init-paid').value || '',
          gst_mode: $('po-gst-mode').value,
          gst_type: $('po-gst-type').value,
          gst_value: $('po-gst-value').value,
          round_off: $('po-round-on').checked ? $('po-round').value || '0' : '',
          extras: extraRows().map(function (x) { return { note: x.note, amount: x.amtEl.value }; }),
          notes: $('po-notes').value || '',
          items: rowsOf().map(function (tr) {
            return {
              product_id: Number(tr.getAttribute('data-pid')),
              qty: tr.querySelector('.po-row-qty').value || '1',
              unit_cost: tr.querySelector('.po-row-cost').value || '0.00',
              discount: tr.querySelector('.po-row-disc').value || '',
              discount_type: tr.querySelector('.po-row-disc-type').value,
              gst: tr.querySelector('.po-row-gst').value,
              update_product_cost: tr.querySelector('.po-row-updcost').checked
            };
          })
        };
      }

      $('po-init-paid').addEventListener('input', recalcPoTotal);
      $('po-gst-mode').addEventListener('change', function () {
        showGstMode();
        recalcPoTotal();
        if ($('po-gst-mode').value === 'total') $('po-gst-value').focus();
      });
      $('po-gst-type').addEventListener('change', recalcPoTotal);
      $('po-gst-value').addEventListener('input', recalcPoTotal);
      $('po-round').addEventListener('input', function () { roundTyped = true; recalcPoTotal(); });
      $('po-round-on').addEventListener('change', function () { roundTyped = false; recalcPoTotal(); });
      $('btn-po-extra-add').addEventListener('click', function () { addExtraRow({}).querySelector('.po-extra-note').focus(); });

      $('btn-po-new-sku').addEventListener('click', function () {
        var poDraft = snapshotPoDraft();
        openProductModal(null, function (savedProd) {
          if (savedProd && savedProd.id) {
            poDraft.items.push({
              product_id: savedProd.id,
              qty: '1',
              unit_cost: ((savedProd.cost_paise || 0) / 100).toFixed(2),
              update_product_cost: true
            });
          }
          openNewStockPurchaseModal(poDraft);
        });
      });
      $('btn-po-add-row').addEventListener('click', addFromSearch);
      $('po-find').addEventListener('keydown', function (e) {
        if (e.key !== 'Enter') return;
        e.preventDefault();
        addFromSearch();
      });
      // Picking from the suggestion list fills the whole label at once; go straight to its quantity.
      $('po-find').addEventListener('input', function (e) {
        if (e.inputType && e.inputType !== 'insertReplacementText') return;
        var text = $('po-find').value.trim().toLowerCase();
        var hit = products.filter(function (p) { return productLabel(p).toLowerCase() === text; })[0];
        if (hit) addProduct(hit).querySelector('.po-row-qty').focus();
      });

      // A saved supplier's details are changed on the Suppliers page, not on a bill.
      function lockSupplier() {
        var saved = Boolean($('po-sup-pick').value);
        ['po-sup-name', 'po-sup-phone', 'po-sup-gstin', 'po-sup-addr'].forEach(function (id) { $(id).disabled = saved; });
      }
      lockSupplier();

      $('po-sup-pick').addEventListener('change', function () {
        var sup = suppliers.filter(function (s) { return s.id === Number($('po-sup-pick').value || 0); })[0] || {};
        $('po-sup-name').value = sup.name || '';
        $('po-sup-phone').value = sup.phone || '';
        $('po-sup-gstin').value = sup.gstin || '';
        $('po-sup-addr').value = sup.address || '';
        lockSupplier();
        showSupplierBrief();
        recalcPoTotal();
        if (!sup.id) $('po-sup-name').focus();
      });
      $('po-sup-name').addEventListener('input', recalcPoTotal);

      function reject(el, message) {
        el.focus();
        toast(message, 'warn');
      }

      $('btn-po-save').addEventListener('click', function () {
        var supName = ($('po-sup-name').value || '').trim();
        if (!supName) return reject($('po-sup-name'), 'Enter the supplier name');
        var gstMode = $('po-gst-mode').value;
        var trs = rowsOf();
        if (!trs.length) return reject($('po-find'), 'Add at least one product');
        var items = [];
        for (var i = 0; i < trs.length; i += 1) {
          var r = readRow(trs[i]);
          var pname = (productById(r.product_id) || {}).name || 'this product';
          if (!r.goodQty) return reject(trs[i].querySelector('.po-row-qty'), 'Enter a quantity for ' + pname);
          if (!r.goodCost) return reject(trs[i].querySelector('.po-row-cost'), 'Check the unit cost of ' + pname);
          if (!r.goodDisc) return reject(trs[i].querySelector('.po-row-disc'), 'The discount on ' + pname + ' cannot be more than ' + money(r.gross));
          if (gstMode === 'product' && isNaN(r.gst_bps)) return reject(trs[i].querySelector('.po-row-gst'), 'The GST of ' + pname + ' must be between 0% and 40%');
          items.push({
            product_id: r.product_id,
            gst_rate_bps: gstMode === 'product' ? r.gst_bps : 0,
            qty: r.qty,
            unit_cost_paise: r.cost,
            discount_paise: r.disc,
            update_product_cost: trs[i].querySelector('.po-row-updcost').checked
          });
        }
        var net = items.reduce(function (sum, it) {
          return sum + Math.round(Math.round(it.qty * 1000) * it.unit_cost_paise / 1000) - it.discount_paise;
        }, goneTotal);
        var gst = billGst(net);
        if (gstMode === 'total' && !Number($('po-gst-value').value)) return reject($('po-gst-value'), 'Enter the GST, or choose No GST');
        if (isNaN(gst)) return reject($('po-gst-value'), 'GST must be between 0% and 40% of the items');
        var extras = extraRows();
        var extra = 0;
        for (var n = 0; n < extras.length; n += 1) {
          var x = extras[n];
          if (!isFinite(x.paise) || x.paise < 0) return reject(x.amtEl, 'Check the extra expense amount');
          if (!x.paise && x.note) return reject(x.amtEl, 'Enter the amount for ' + x.note + ', or clear it');
          extra += x.paise;
        }
        var round = $('po-round-on').checked ? parsePaiseExact($('po-round').value || '0') : 0;
        if (!isFinite(round) || Math.abs(round) > 1000) return reject($('po-round'), 'Round off can be at most ' + money(1000) + ' up or down');
        var rawInit = String($('po-init-paid').value || '').trim();
        var initPaid = rawInit === '' ? null : parsePaiseExact(rawInit);
        if (initPaid !== null && (!isFinite(initPaid) || initPaid < 0)) {
          return reject($('po-init-paid'), 'Invalid Paid Now amount');
        }
        var billTotal = net + gst + extra + round;
        if (edit && billTotal < edit.paid_amount_paise) {
          return toast(money(edit.paid_amount_paise) + ' is already paid on this bill, more than its new total. Void a payment in its details first.', 'warn');
        }
        var btn = $('btn-po-save');
        btn.disabled = true;
        var payload = {
          purchase_id: edit ? edit.id : undefined,
          bill_no: $('po-bill-no').value || '',
          purchase_date: $('po-date').value || todayIso(),
          due_date: $('po-due-wrap').classList.contains('hidden') ? '' : ($('po-due').value || ''),
          supplier_id: Number($('po-sup-pick').value || 0) || null,
          supplier_name: supName,
          supplier_phone: $('po-sup-phone').value || '',
          supplier_gstin: $('po-sup-gstin').value || '',
          supplier_address: $('po-sup-addr').value || '',
          save_supplier: true,
          items: items,
          extra_expenses: extras.filter(function (x) { return x.paise; }).map(function (x) { return { note: x.note, amount_paise: x.paise }; }),
          gst_mode: gstMode,
          gst_rate_bps: gstMode === 'total' && $('po-gst-type').value === 'percent' ? percentToBps($('po-gst-value').value) : 0,
          gst_paise: gst,
          round_off_paise: round,
          initial_paid_paise: initPaid,
          payment_method: $('po-method').value,
          notes: $('po-notes').value || ''
        };
        (edit ? api.updateStockPurchase(payload) : api.createStockPurchase(payload)).then(function (rec) {
          closeModal();
          loadCoreData();
          if (state.activeView === 'supplier-detail' && state.selectedSupplierId) {
            loadSupplierDetailView(state.selectedSupplierId);
          } else {
            loadStockPurchasesView();
          }
          if (edit) {
            var due = rec.balance_due_paise > 0;
            toast('Stock-in bill ' + rec.bill_no + ' updated' + (due ? '. ' + money(rec.balance_due_paise) + ' is due.' : ''), 'ok',
              due ? { label: 'Pay Due', onClick: function () { openStockPurchasePayModal(rec); } } : null);
          } else toast('Stock-in bill ' + rec.bill_no + ' saved (' + rec.item_count + ' item(s) added to stock)', 'ok');
        }).catch(function (err) {
          btn.disabled = false;
          showError(err);
        });
      });
    }).catch(function (err) { showError(err); });
  }

  function promptReasonModal(title, description, confirmLabel, onConfirm) {
    openModal(
      '<div class="modal-head"><h3>' + esc(title) + '</h3><button type="button" class="btn btn-ghost btn-sm" data-close-modal>' + ICONS.close + '</button></div>' +
      '<div class="modal-body">' +
        (description ? '<p class="small" style="margin-top:0;">' + esc(description) + '</p>' : '') +
        '<div class="field"><label for="prm-reason">Reason *</label><input id="prm-reason" class="input" placeholder="Enter reason for voiding..." /></div>' +
      '</div>' +
      '<div class="modal-foot">' +
        '<button type="button" class="btn" data-close-modal>Cancel</button>' +
        '<button type="button" class="btn btn-danger" id="prm-ok">' + esc(confirmLabel || 'Void') + '</button>' +
      '</div>'
    );
    setTimeout(function () { if ($('prm-reason')) $('prm-reason').focus(); }, 40);
    $('prm-ok').addEventListener('click', function () {
      var reason = ($('prm-reason').value || '').trim();
      if (!reason) {
        $('prm-reason').focus();
        return toast('Please enter a reason', 'warn');
      }
      var btn = $('prm-ok');
      btn.disabled = true;
      onConfirm(reason, function () { btn.disabled = false; });
    });
  }

  function openStockPurchaseDetailModal(id) {
    api.getStockPurchase(id).then(function (p) {
      var isVoided = p.status === 'voided';
      var itemRows = (p.items || []).map(function (it) {
        return '<tr><td><strong>' + esc(it.name) + '</strong><div class="small muted"><span class="mono">' + esc(it.sku) + '</span>' + (p.gst_mode === 'product' ? ' | GST ' + printer.fmtPct(it.gst_rate_bps) : '') + '</div></td>' +
          '<td class="text-right tabular">' + printer.fmtQty(it.qty) + ' ' + esc(it.unit) + '</td>' +
          '<td class="text-right tabular">' + money(it.unit_cost_paise) + (it.updated_cost ? ' <span class="badge badge-blue">updated</span>' : '') + '</td>' +
          '<td class="text-right tabular">' + (it.discount_paise ? '- ' + money(it.discount_paise) : '-') + '</td>' +
          '<td class="text-right tabular"><strong>' + money(it.line_total_paise) + '</strong></td></tr>';
      }).join('') + (p.gst_mode
        ? '<tr><td colspan="4">GST' + (p.gst_rate_bps ? ' ' + printer.fmtPct(p.gst_rate_bps) : '') + ' <span class="small muted">(' + (p.gst_mode === 'product' ? 'as per each product' : 'on the total amount') + ')</span></td><td class="text-right tabular"><strong>' + money(p.gst_paise) + '</strong></td></tr>'
        : '') + p.extra_expenses.map(function (x) {
        return '<tr><td colspan="4">' + esc(x.note) + ' <span class="small muted">(extra expense)</span></td><td class="text-right tabular"><strong>' + money(x.amount_paise) + '</strong></td></tr>';
      }).join('') + (p.round_off_paise
        ? '<tr><td colspan="4">Round off</td><td class="text-right tabular"><strong>' + (p.round_off_paise < 0 ? '- ' : '') + money(Math.abs(p.round_off_paise)) + '</strong></td></tr>'
        : '');
      var payRows = (p.payments || []).length
        ? p.payments.map(function (pay) {
            var pv = Boolean(pay.voided_at);
            var act = (!isVoided && !pv && isAdmin())
              ? '<button type="button" class="btn btn-sm" style="color:var(--danger);" data-void-popay="' + pay.id + '">Void</button>'
              : (pv ? '<span class="badge badge-gray">Voided</span>' : '-');
            return '<tr style="' + (pv ? 'opacity:0.6;text-decoration:line-through;' : '') + '">' +
              '<td class="small mono">' + esc(pay.paid_at) + '</td>' +
              '<td><span class="badge badge-blue">' + esc(pay.payment_method.toUpperCase()) + '</span></td>' +
              '<td class="text-right tabular"><strong>' + money(pay.amount_paise) + '</strong></td>' +
              '<td class="small">' + esc(pv ? (pay.void_reason || pay.notes || 'Voided') : (pay.notes || '-')) + '</td>' +
              '<td class="text-right" style="text-decoration:none;">' + act + '</td></tr>';
          }).join('')
        : '<tr><td colspan="5" class="text-center muted">No payments recorded yet.</td></tr>';
      openModal(
        '<div class="modal-head"><h3>Stock-In Bill ' + esc(p.bill_no) + (isVoided ? ' <span class="badge badge-gray">Voided</span>' : '') + '</h3><button type="button" class="btn btn-ghost btn-sm" data-close-modal>' + ICONS.close + '</button></div>' +
        '<div class="modal-body">' +
          (isVoided ? '<div class="card" style="padding:8px 12px;margin-bottom:10px;border-color:var(--danger);background:var(--surface-alt);font-size:12px;"><strong>Voided:</strong> ' + esc(p.void_reason || 'Cancelled') + ' (' + esc(p.voided_by || '-') + ' on ' + esc(p.voided_at || '-') + ')</div>' : '') +
          '<div class="card" style="padding:10px 12px;margin-bottom:12px;background:var(--surface-alt);">' +
            '<div><strong>Supplier / Receiver:</strong> ' + esc(p.supplier_name) + (p.supplier_phone ? ' | ' + esc(p.supplier_phone) : '') + '</div>' +
            (p.supplier_gstin || p.supplier_address ? '<div class="small muted">' + esc([p.supplier_gstin, p.supplier_address].filter(Boolean).join(' | ')) + '</div>' : '') +
            '<div class="small" style="margin-top:4px;">Date: ' + esc(p.purchase_date) + (p.due_date ? ' | Due: ' + esc(p.due_date) : '') + ' | Total: <strong>' + money(p.total_paise) + '</strong> | Paid: <strong>' + money(p.paid_amount_paise) + '</strong> | Balance Due: <strong>' + money(p.balance_due_paise) + '</strong></div>' +
          '</div>' +
          '<div class="small" style="font-weight:600;margin-bottom:4px;">Items Stocked In</div>' +
          '<div class="table-wrap" style="margin-bottom:12px;"><table class="data-table"><thead><tr><th>Product</th><th class="text-right">Qty</th><th class="text-right">Unit Cost</th><th class="text-right">Discount</th><th class="text-right">Line Total</th></tr></thead><tbody>' + itemRows + '</tbody></table></div>' +
          '<div class="small" style="font-weight:600;margin-bottom:4px;">Payment History</div>' +
          '<div class="table-wrap"><table class="data-table"><thead><tr><th>Date</th><th>Method</th><th class="text-right">Amount</th><th>Notes</th><th class="text-right">Action</th></tr></thead><tbody>' + payRows + '</tbody></table></div>' +
        '</div>' +
        '<div class="modal-foot" style="justify-content:space-between;">' +
          ((!isVoided && isAdmin()) ? '<button type="button" class="btn" style="color:var(--danger);" id="btn-po-void-bill">Void Bill</button>' : '<span></span>') +
          '<span><button type="button" class="btn" data-close-modal>Close</button>' +
          ((!isVoided && isAdmin()) ? ' <button type="button" class="btn btn-primary" id="btn-po-edit-bill">Edit Bill</button>' : '') + '</span>' +
        '</div>',
        'lg'
      );
      if ($('btn-po-edit-bill')) $('btn-po-edit-bill').addEventListener('click', function () { editStockPurchase(p.id); });
      if ($('btn-po-void-bill')) {
        $('btn-po-void-bill').addEventListener('click', function () {
          promptReasonModal(
            'Void Stock-In Bill ' + p.bill_no,
            'This will reverse the stocked-in quantities from inventory and void all payments on this bill.',
            'Void Bill',
            function (reason, enable) {
              api.voidStockPurchase({ purchase_id: p.id, reason: reason }).then(function () {
                closeModal();
                loadCoreData();
                if (state.activeView === 'supplier-detail' && state.selectedSupplierId) {
                  loadSupplierDetailView(state.selectedSupplierId);
                } else {
                  loadStockPurchasesView();
                }
                toast('Stock-in bill ' + p.bill_no + ' voided', 'ok');
              }).catch(function (err) {
                enable();
                showError(err);
              });
            }
          );
        });
      }
      document.querySelectorAll('[data-void-popay]').forEach(function (b) {
        b.addEventListener('click', function () {
          var payId = Number(b.getAttribute('data-void-popay'));
          promptReasonModal(
            'Void Supplier Payment',
            'This will reverse this payment entry and restore the bill balance due.',
            'Void Payment',
            function (reason, enable) {
              api.voidStockPurchasePayment({ payment_id: payId, reason: reason }).then(function () {
                if (state.activeView === 'supplier-detail' && state.selectedSupplierId) {
                  loadSupplierDetailView(state.selectedSupplierId);
                } else {
                  loadStockPurchasesView();
                }
                toast('Supplier payment voided', 'ok');
                openStockPurchaseDetailModal(p.id);
              }).catch(function (err) {
                enable();
                showError(err);
              });
            }
          );
        });
      });
    }).catch(function (err) { showError(err); });
  }

  function openStockPurchasePayModal(p) {
    openModal(
      '<div class="modal-head"><h3>Pay Supplier Due: ' + esc(p.bill_no) + '</h3><button type="button" class="btn btn-ghost btn-sm" data-close-modal>' + ICONS.close + '</button></div>' +
      '<div class="modal-body">' +
        '<div class="small" style="margin-bottom:10px;">Supplier: <strong>' + esc(p.supplier_name) + '</strong> | Remaining Due: <strong style="color:var(--danger);">' + money(p.balance_due_paise) + '</strong></div>' +
        '<div class="form-grid">' +
          '<div class="field"><label for="pop-amt">Payment Amount (Rs.) *</label><input id="pop-amt" class="input tabular" type="number" step="any" min="0.01" value="' + (p.balance_due_paise / 100).toFixed(2) + '" /></div>' +
          '<div class="field"><label for="pop-method">Payment Method</label><select id="pop-method" class="select"><option value="cash">CASH</option><option value="upi">UPI</option><option value="card">CARD</option><option value="bank">BANK</option></select></div>' +
          '<div class="field"><label for="pop-date">Payment Date</label><input id="pop-date" class="input" type="date" value="' + todayIso() + '" /></div>' +
          '<div class="field"><label for="pop-notes">Notes</label><input id="pop-notes" class="input" placeholder="Installment / reference #" /></div>' +
        '</div>' +
      '</div>' +
      '<div class="modal-foot"><button type="button" class="btn" data-close-modal>Cancel</button><button type="button" class="btn btn-primary" id="btn-pop-save">Record Payment</button></div>'
    );
    $('btn-pop-save').addEventListener('click', function () {
      var amt = parsePaiseExact($('pop-amt').value || '0');
      if (!isFinite(amt) || amt <= 0 || amt > p.balance_due_paise) {
        return toast('Amount must be between Rs. 0.01 and ' + money(p.balance_due_paise), 'warn');
      }
      var btn = $('btn-pop-save');
      btn.disabled = true;
      api.recordStockPurchasePayment({
        purchase_id: p.id,
        amount_paise: amt,
        payment_method: $('pop-method').value,
        paid_at: $('pop-date').value || todayIso(),
        notes: $('pop-notes').value || ''
      }).then(function () {
        closeModal();
        if (state.activeView === 'supplier-detail' && state.selectedSupplierId) {
          loadSupplierDetailView(state.selectedSupplierId);
        } else {
          loadStockPurchasesView();
        }
        toast('Supplier payment recorded', 'ok');
      }).catch(function (err) {
        btn.disabled = false;
        showError(err);
      });
    });
  }

  // The supplier of the latest purchase, then how many others.
  function supplierCell(names) {
    if (!names.length) return '<td>-</td>';
    return '<td title="' + esc(names.join(', ')) + '"><span>' + esc(names[0]) + '</span>' +
      (names.length > 1 ? ' <span class="small muted">+' + (names.length - 1) + ' more</span>' : '') + '</td>';
  }

  function loadInventory() {
    var catSel = $('prod-cat-filter');
    var prevCat = catSel.value;
    catSel.innerHTML = '<option value="">All Categories</option>' +
      state.categories.map(function (c) { return '<option value="' + esc(c) + '">' + esc(c) + '</option>'; }).join('');
    catSel.value = prevCat;

    var isMoves = state.invTab === 'movements';
    var isPurchases = state.invTab === 'purchases';
    if (isPurchases && !isAdmin()) {
      state.invTab = 'all';
      isPurchases = false;
    }
    $('inv-toolbar-search').classList.toggle('hidden', isMoves || isPurchases);
    $('inv-products-wrap').classList.toggle('hidden', isMoves || isPurchases);
    if ($('inv-purchases-wrap')) $('inv-purchases-wrap').classList.toggle('hidden', !isPurchases);
    $('inv-movements-wrap').classList.toggle('hidden', !isMoves);

    if (isPurchases) {
      loadStockPurchasesView();
      return;
    }

    if (isMoves) {
      api.listStockMovements(tableLimit('movements-tbody')).then(function (rows) {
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
      }).catch(function (err) {
        showError(err, 'Failed to load stock movements');
      });
      return;
    }

    // Answers can arrive out of order while typing; only the latest search may fill the list.
    var request = state.invRequest = (state.invRequest || 0) + 1;
    api.listProducts({
      search: $('prod-search').value,
      category: $('prod-cat-filter').value,
      low_stock: state.invTab === 'low'
    }).then(function (rows) {
      if (request !== state.invRequest) return;
      var tb = $('inventory-tbody');
      if (!rows.length) {
        var filtered = $('prod-search').value.trim() || $('prod-cat-filter').value;
        tb.innerHTML = '<tr><td colspan="' + (isAdmin() ? 10 : 8) + '" class="text-center muted" style="padding:24px;">' +
          (filtered ? 'No products match your search.' : (state.invTab === 'low' ? 'No products are low on stock.' : 'No products yet. Use New Stock-In or Import CSV to add them.')) + '</td></tr>';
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
            '<td class="mono" style="white-space:nowrap;"><strong>' + esc(p.sku) + '</strong></td>' +
            '<td><strong>' + esc(p.name) + '</strong>' + (p.barcode ? '<div class="small muted mono">' + esc(p.barcode) + '</div>' : '') + '</td>' +
            (isAdmin() ? supplierCell(p.suppliers || []) : '') +
            '<td>' + esc(p.category) + '</td>' +
            '<td class="mono small">' + esc(p.hsn_code || '-') + '</td>' +
            '<td class="text-right tabular">' + money(p.price_paise) + '</td>' +
            '<td class="text-right tabular">' + printer.fmtPct(p.gst_rate_bps) + '</td>' +
            '<td class="text-right tabular"><strong>' + printer.fmtQty(p.stock_qty) + '</strong> <span class="muted small">' + esc(p.unit) + '</span></td>' +
            '<td>' + st + '</td>' +
            (isAdmin()
              ? '<td class="text-right" style="white-space:nowrap;">' +
                  '<button type="button" class="btn btn-sm btn-icon" data-adjust-prod="' + p.id + '" title="Adjust stock" aria-label="Adjust stock of ' + esc(p.name) + '">' + ICONS.adjust + '</button> ' +
                  '<button type="button" class="btn btn-sm btn-icon" data-price-prod="' + p.id + '" title="Price history" aria-label="Price history of ' + esc(p.name) + '">' + ICONS.history + '</button> ' +
                  '<button type="button" class="btn btn-sm btn-icon" data-edit-prod="' + p.id + '" title="Edit product" aria-label="Edit ' + esc(p.name) + '">' + ICONS.edit + '</button> ' +
                  '<button type="button" class="btn btn-sm btn-icon" style="color:var(--danger);" data-remove-prod="' + p.id + '" title="Remove product" aria-label="Remove ' + esc(p.name) + '">' + ICONS.trash + '</button>' +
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
      tb.querySelectorAll('[data-price-prod]').forEach(function (b) {
        b.addEventListener('click', function () {
          var id = Number(b.getAttribute('data-price-prod'));
          openPriceHistoryModal(rows.filter(function (x) { return x.id === id; })[0]);
        });
      });
      tb.querySelectorAll('[data-remove-prod]').forEach(function (b) {
        b.addEventListener('click', function () {
          var id = Number(b.getAttribute('data-remove-prod'));
          var p = rows.filter(function (x) { return x.id === id; })[0];
          if (p) confirmRemoveProduct(p, b);
        });
      });
      tb.querySelectorAll('[data-adjust-prod]').forEach(function (b) {
        b.addEventListener('click', function () {
          var id = Number(b.getAttribute('data-adjust-prod'));
          var p = rows.filter(function (x) { return x.id === id; })[0];
          if (p) openAdjustStockModal(p);
        });
      });
    }).catch(function (err) {
      if (request === state.invRequest) showError(err, 'Failed to load inventory');
    });
  }

  // Who changed a selling or cost price, when and how. One product, or with null all of them.
  function openPriceHistoryModal(p) {
    openModal(
      '<div class="modal-head"><h3>Price History</h3><button type="button" class="btn btn-ghost btn-sm" data-close-modal aria-label="Close">' + ICONS.close + '</button></div>' +
      '<div class="modal-body">' +
        (p
          ? '<div class="ph-now"><div><strong>' + esc(p.name) + '</strong><div class="small muted mono">' + esc(p.sku) + '</div></div>' +
              '<div><span class="small muted">Selling price now</span><strong id="ph-price" class="tabular">' + money(p.price_paise) + '</strong></div>' +
              '<div><span class="small muted">Cost price now</span><strong id="ph-cost" class="tabular">' + money(p.cost_paise) + '</strong></div></div>'
          : '') +
        '<div class="ph-filters">' +
          (p ? '' : '<input id="ph-search" class="input" type="search" placeholder="Search product, SKU or barcode" aria-label="Search product, SKU or barcode" />') +
          '<select id="ph-kind" class="select" aria-label="Which price"><option value="">Selling and cost price</option><option value="price">Selling price only</option><option value="cost">Cost price only</option></select>' +
          '<label for="ph-from">From</label><input id="ph-from" class="input" type="date" max="' + todayIso() + '" />' +
          '<label for="ph-to">To</label><input id="ph-to" class="input" type="date" max="' + todayIso() + '" />' +
        '</div>' +
        '<div class="table-wrap"><table class="data-table"><thead><tr><th>Date</th>' + (p ? '' : '<th>Product</th>') +
          '<th>Selling Price</th><th>Cost Price</th><th>Changed In</th><th>Changed By</th></tr></thead><tbody id="ph-rows"></tbody></table></div>' +
      '</div>' +
      '<div class="modal-foot"><button type="button" class="btn hidden" id="ph-more">Load older</button><button type="button" class="btn" data-close-modal>Close</button></div>',
      'xl'
    );
    var cols = p ? 5 : 6;
    var limit = 100;
    var latest = 0;

    function priceCell(before, after) {
      if (before === null) return '<strong>' + money(after) + '</strong> <span class="small muted">first price</span>';
      if (before === after) return '<span class="muted">' + money(after) + '</span>';
      var up = after > before;
      var pct = before > 0 ? printer.addCommas(Math.round(Math.abs(after - before) * 1000 / before) / 10) + '%' : '';
      return '<span class="muted">' + money(before) + '</span> &rarr; <strong>' + money(after) + '</strong> ' +
        '<span class="badge badge-gray">' + (up ? '&uarr;' : '&darr;') + (pct ? ' ' + pct : '') + '<span class="sr-only">' + (up ? ' higher' : ' lower') + '</span></span>';
    }

    function load() {
      var request = latest += 1;
      var box = $('ph-rows');
      var filter = { kind: $('ph-kind').value, from: $('ph-from').value, to: $('ph-to').value, limit: limit + 1 };
      if (p) filter.product_id = p.id;
      else filter.search = $('ph-search').value;
      var filtered = filter.kind || filter.from || filter.to || filter.search;
      api.listPriceChanges(filter).then(function (rows) {
        // Closed, or a newer search is on its way
        if (request !== latest || !document.body.contains(box)) return;
        $('ph-more').classList.toggle('hidden', rows.length <= limit);
        if (p && !filtered && rows.length) { // newer than the product list behind this window
          $('ph-price').textContent = money(rows[0].new_price_paise);
          $('ph-cost').textContent = money(rows[0].new_cost_paise);
        }
        box.innerHTML = rows.slice(0, limit).map(function (c) {
          return '<tr><td class="small" style="white-space:nowrap;">' + esc(c.created_at) + '</td>' +
            (p ? '' : '<td><strong>' + esc(c.product_name) + '</strong><div class="small muted mono">' + esc(c.sku) + '</div></td>') +
            '<td class="tabular">' + priceCell(c.old_price_paise, c.new_price_paise) + '</td>' +
            '<td class="tabular">' + priceCell(c.old_cost_paise, c.new_cost_paise) + '</td>' +
            '<td>' + esc(c.source) + (c.ref_no ? '<div class="small muted mono">' + esc(c.ref_no) + '</div>' : '') + '</td>' +
            '<td>' + esc(c.user_name || '-') + '</td></tr>';
        }).join('') || '<tr><td colspan="' + cols + '" class="text-center muted" style="padding:24px;">' +
          (filtered ? 'No price changes match.' : 'No price changes recorded yet. The next change will show here.') + '</td></tr>';
      }).catch(function (err) { if (request === latest) showError(err, 'Failed to load price history'); });
    }

    var wait;
    function restart() { limit = 100; load(); }
    ['ph-kind', 'ph-from', 'ph-to'].forEach(function (id) { $(id).addEventListener('change', restart); });
    if (!p) $('ph-search').addEventListener('input', function () { clearTimeout(wait); wait = setTimeout(function () { if ($('ph-search')) restart(); }, 200); });
    $('ph-more').addEventListener('click', function () { limit += 200; load(); });
    load();
  }

  // Correct stock for damage, loss or a physical count. Purchases go through Stock-In.
  function openAdjustStockModal(p) {
    var stock = Number(p.stock_qty) || 0;
    openModal(
      '<div class="modal-head"><h3>Adjust Stock</h3><button type="button" class="btn btn-ghost btn-sm" data-close-modal>' + ICONS.close + '</button></div>' +
      '<div class="modal-body">' +
        '<div style="margin-bottom:12px;"><strong>' + esc(p.name) + '</strong><div class="small muted">' + esc(p.sku) + ' | Current stock: <strong id="adj-current"></strong></div></div>' +
        '<div class="form-grid">' +
          '<div class="field"><label for="adj-mode">Action</label><select id="adj-mode" class="select">' +
            '<option value="remove">Remove from stock</option>' +
            '<option value="add">Add to stock</option>' +
            '<option value="count">Set to counted quantity</option>' +
          '</select></div>' +
          '<div class="field"><label for="adj-qty">Quantity (' + esc(p.unit) + ') *</label><input id="adj-qty" class="input tabular" type="number" min="0" step="any" /></div>' +
          '<div class="field"><label for="adj-reason">Reason *</label><select id="adj-reason" class="select">' +
            '<option value="">Select a reason</option>' +
            ['Damaged', 'Expired', 'Lost / Stolen', 'Own Use', 'Count Correction', 'Other'].map(function (x) {
              return '<option>' + esc(x) + '</option>';
            }).join('') +
          '</select></div>' +
          '<div class="field"><label for="adj-note">Note (optional)</label><input id="adj-note" class="input" maxlength="120" /></div>' +
        '</div>' +
        '<div class="change-box" style="margin-top:12px;"><span>New Stock</span><strong id="adj-new" class="tabular">-</strong></div>' +
      '</div>' +
      '<div class="modal-foot">' +
        '<button type="button" class="btn" data-close-modal>Cancel</button>' +
        '<button type="button" class="btn btn-primary" id="btn-adj-save">Save Adjustment</button>' +
      '</div>'
    );

    // Signed change to apply, or NaN while the quantity is missing or invalid.
    function delta() {
      var raw = $('adj-qty').value.trim();
      var qty = Math.round(Number(raw) * 1000) / 1000;
      if (raw === '' || !isFinite(qty) || qty < 0) return NaN;
      var mode = $('adj-mode').value;
      if (mode === 'count') return Math.round((qty - stock) * 1000) / 1000;
      return mode === 'add' ? qty : -qty;
    }
    function render() {
      var d = delta();
      $('adj-current').textContent = printer.fmtQty(stock) + ' ' + p.unit;
      $('adj-new').textContent = isNaN(d) ? '-' : printer.fmtQty(Math.round((stock + d) * 1000) / 1000) + ' ' + p.unit;
    }
    render();
    $('adj-mode').addEventListener('change', render);
    $('adj-qty').addEventListener('input', render);
    setTimeout(function () { if ($('adj-qty')) $('adj-qty').focus(); }, 40);

    var btn = $('btn-adj-save');
    btn.addEventListener('click', function () {
      var d = delta();
      if (isNaN(d)) return toast('Enter a valid quantity', 'warn');
      if (d === 0) return toast('This does not change the stock', 'warn');
      if (!allowNegativeStock() && stock + d < -1e-6) {
        return toast('Only ' + printer.fmtQty(stock) + ' ' + p.unit + ' in stock', 'warn');
      }
      var reason = $('adj-reason').value;
      if (!reason) return toast('Select a reason', 'warn');
      var note = $('adj-note').value.trim();
      btn.disabled = true;
      // Re-read stock first: a sale since the list loaded would make a count wrong.
      api.listProducts({}).then(function (list) {
        var now = (list || []).filter(function (x) { return x.id === p.id; })[0];
        if (now && Number(now.stock_qty) !== stock) {
          stock = Number(now.stock_qty);
          render();
          btn.disabled = false;
          toast('Stock changed to ' + printer.fmtQty(stock) + ' ' + p.unit + '. Check the new total and save again.', 'warn');
          return null;
        }
        return api.adjustStock({
          product_id: p.id,
          delta_qty: d,
          reason: note ? reason + ' - ' + note : reason
        }).then(function (saved) {
          closeModal();
          toast(saved.name + ' stock is now ' + printer.fmtQty(saved.stock_qty) + ' ' + saved.unit, 'ok');
          return loadCoreData().then(loadInventory);
        });
      }).catch(function (err) {
        btn.disabled = false;
        showError(err);
      });
    });
  }

  function suggestSkuFromName(name) {
    var cleaned = String(name || '').toUpperCase().replace(/[^A-Z0-9\s]+/g, ' ').trim();
    if (!cleaned) return '';
    var words = cleaned.split(/\s+/).filter(Boolean);
    var prefix;
    if (words.length >= 2) {
      prefix = words[0].slice(0, 3) + '-' + words[1].slice(0, 3);
    } else {
      prefix = words[0].slice(0, 4);
    }
    var existing = {};
    (state.allProducts || []).forEach(function (prod) {
      if (prod && prod.sku) existing[String(prod.sku).toUpperCase()] = true;
    });
    for (var n = 1; n <= 999; n += 1) {
      var seq = String(n);
      while (seq.length < 3) seq = '0' + seq;
      var candidate = prefix + '-' + seq;
      if (!existing[candidate]) return candidate;
    }
    return prefix + '-' + String(Date.now()).slice(-4);
  }

  // Today's rates, the 12% and 28% that ended on 22 Sep 2025 for older products, and whatever
  // rate this product already has, so that saving it never changes its GST.
  function gstRateChoices(p) {
    var rates = [0, 300, 500, 1200, 1800, 2800, 4000];
    if (p && rates.indexOf(p.gst_rate_bps) < 0) rates.push(p.gst_rate_bps);
    return rates.sort(function (a, b) { return a - b; });
  }

  function confirmRemoveProduct(p, btn) {
    if (state.cart.some(function (c) { return c.product.id === p.id; })) {
      return toast(p.name + ' is in the current bill. Take it out of the bill first.', 'warn');
    }
    var stock = p.stock_qty > 0 ? ' It still has ' + printer.fmtQty(p.stock_qty) + ' ' + p.unit + ' in stock.' : '';
    confirmDialog('Remove "' + p.name + '"?' + stock + ' It will no longer show in billing or inventory. Old bills and reports keep it.', function () {
      btn.disabled = true;
      api.deleteProduct(p.id).then(function () {
        closeModal();
        loadCoreData().then(loadInventory);
        toast(p.name + ' removed', 'ok', {
          label: 'Undo',
          onClick: function () {
            api.upsertProduct(Object.assign({}, p, { active: true })).then(function () {
              loadCoreData().then(loadInventory);
              toast(p.name + ' is back', 'ok');
            }).catch(showError);
          }
        });
      }).catch(function (err) {
        btn.disabled = false;
        showError(err);
      });
    }, { title: 'Remove Product', okLabel: 'Remove' });
  }

  function openProductModal(p, onDone) {
    var editing = Boolean(p);
    var curCat = p ? (p.category || 'General') : (state.categories[0] || 'General');
    var catOpts = state.categories.slice();
    if (curCat && catOpts.indexOf(curCat) === -1) catOpts.push(curCat);
    catOpts.sort(function (a, b) { return a.toLowerCase().localeCompare(b.toLowerCase()); });

    var closeAttr = typeof onDone === 'function' ? 'id="mp-cancel-x"' : 'data-close-modal';
    var cancelAttr = typeof onDone === 'function' ? 'id="mp-cancel-btn"' : 'data-close-modal';
    var cancelLabel = typeof onDone === 'function' ? 'Back to Stock-In' : 'Cancel';

    openModal(
      '<div class="modal-head"><h3>' + (editing ? 'Edit Product' : 'Add Product') + '</h3><button type="button" class="btn btn-ghost btn-sm" ' + closeAttr + '>' + ICONS.close + '</button></div>' +
      '<div class="modal-body">' +
        '<div class="form-grid">' +
          '<div class="field span-2"><label for="mp-name">Product Name *</label><input id="mp-name" class="input" value="' + esc(p ? p.name : '') + '" placeholder="e.g. Amul Butter 500g" /></div>' +
          '<div class="field"><label for="mp-sku">SKU *' + (!editing ? ' <span class="small muted">(auto-suggested)</span>' : '') + '</label>' +
            '<div style="display:flex;gap:6px;">' +
              '<input id="mp-sku" class="input mono" value="' + esc(p ? p.sku : '') + '" placeholder="e.g. AMU-BUT-001" style="flex:1;" />' +
              (!editing ? '<button type="button" class="btn btn-sm" id="btn-mp-suggest-sku" title="Suggest SKU from product name">Suggest</button>' : '') +
            '</div>' +
          '</div>' +
          '<div class="field"><label>Barcode</label><input id="mp-bc" class="input" value="' + esc(p ? p.barcode : '') + '" /></div>' +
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
          '<div class="field"><label>Selling Price (Rs.)</label><input id="mp-price" class="input tabular" type="number" step="any" min="0" value="' + (p ? (p.price_paise / 100).toFixed(2) : '0.00') + '" /></div>' +
          '<div class="field"><label>Cost Price (Rs.)</label><input id="mp-cost" class="input tabular" type="number" step="any" min="0" value="' + (p ? (p.cost_paise / 100).toFixed(2) : '0.00') + '" /></div>' +
          '<div class="field"><label>GST Rate</label>' +
            '<select id="mp-gst" class="select">' +
              gstRateChoices(p).map(function (bps) {
                return '<option value="' + bps + '"' + ((p ? p.gst_rate_bps : 1800) === bps ? ' selected' : '') + '>' + printer.fmtPct(bps) + '</option>';
              }).join('') +
            '</select>' +
          '</div>' +
          '<div class="field"><label>Unit</label><input id="mp-unit" class="input" value="' + esc(p ? p.unit : 'pcs') + '" /></div>' +
          '<div class="field"><label>Stock Qty <span class="small muted">(via Stock-In)</span></label><input id="mp-stock" class="input tabular" type="number" step="any" value="' + (p ? p.stock_qty : 0) + '" readonly style="background:var(--bg-muted);cursor:not-allowed;" /><div class="small muted" style="margin-top:4px;">Use <b>New Stock-In</b> for purchases, or <b>Adjust</b> in the product list for corrections.</div></div>' +
          '<div class="field"><label>Low Stock Alert At</label><input id="mp-thresh" class="input tabular" type="number" step="any" min="0" value="' + (p ? p.low_stock_threshold : 5) + '" /></div>' +
          (editing ? '<div class="field span-2"><label>Linked Suppliers</label><div id="mp-suppliers-list" class="small muted" style="padding:8px 10px;border:1px solid var(--border);border-radius:8px;background:var(--bg-muted);">Loading suppliers...</div></div>' : '') +
        '</div>' +
      '</div>' +
      '<div class="modal-foot">' +
        (editing ? '<button type="button" class="btn" style="margin-right:auto;color:var(--danger);" id="mp-delete">Remove</button>' : '') +
        '<button type="button" class="btn" ' + cancelAttr + '>' + cancelLabel + '</button>' +
        '<button type="button" class="btn btn-primary" id="mp-save">Save Product</button>' +
      '</div>'
    );
    if (typeof onDone === 'function') {
      if ($('mp-cancel-x')) $('mp-cancel-x').addEventListener('click', function () { onDone(null); });
      if ($('mp-cancel-btn')) $('mp-cancel-btn').addEventListener('click', function () { onDone(null); });
    }
    if (editing && api.listProductSuppliers) {
      api.listProductSuppliers(p.id).then(function (rows) {
        var box = $('mp-suppliers-list');
        if (!box) return;
        if (!rows || !rows.length) {
          box.innerHTML = 'No suppliers linked yet. Link this product on the <b>Suppliers</b> page or record a <b>New Stock-In</b> bill.';
          return;
        }
        box.innerHTML = rows.map(function (r) {
          return '<div style="display:flex;justify-content:space-between;align-items:center;padding:3px 0;border-bottom:1px solid var(--border);">' +
            '<span><a href="#" class="cust-link" data-jump-sup="' + r.supplier_id + '"><b>' + esc(r.supplier_name || ('Supplier #' + r.supplier_id)) + '</b></a>' + (r.supplier_sku ? ' <span class="mono muted">(' + esc(r.supplier_sku) + ')</span>' : '') + '</span>' +
            '<span class="tabular">' + (r.last_cost_paise ? ('Last cost: ' + money(r.last_cost_paise)) : '') + '</span>' +
          '</div>';
        }).join('');
        box.querySelectorAll('[data-jump-sup]').forEach(function (a) {
          a.addEventListener('click', function (ev) {
            ev.preventDefault();
            var sid = Number(a.getAttribute('data-jump-sup'));
            closeModal();
            state.selectedSupplierId = sid;
            state.sdTab = 'products';
            switchView('supplier-detail');
          });
        });
      }).catch(function () {
        var box = $('mp-suppliers-list');
        if (box) box.textContent = 'Could not load linked suppliers.';
      });
    }
    if (!editing) {
      var skuManuallyEdited = false;
      $('mp-sku').addEventListener('input', function () {
        skuManuallyEdited = ($('mp-sku').value || '').trim().length > 0;
      });
      $('mp-name').addEventListener('input', function () {
        if (!skuManuallyEdited) {
          $('mp-sku').value = suggestSkuFromName($('mp-name').value);
        }
      });
      if ($('btn-mp-suggest-sku')) {
        $('btn-mp-suggest-sku').addEventListener('click', function () {
          var sug = suggestSkuFromName($('mp-name').value);
          if (!sug) return toast('Enter a product name first to suggest a SKU', 'warn');
          $('mp-sku').value = sug;
          skuManuallyEdited = false;
        });
      }
      $('mp-name').focus();
    }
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
      // Asked, not refused: a shop may stock one barcode at two prices.
      var barcode = $('mp-bc').value.trim().toLowerCase();
      var same = barcode && (!p || barcode !== (p.barcode || '').trim().toLowerCase())
        ? state.allProducts.filter(function (x) {
            return (!p || x.id !== p.id) && (x.barcode || '').trim().toLowerCase() === barcode;
          })[0]
        : null;
      if (!same) return saveProduct(category);
      confirmDialog(
        '"' + same.name + '" (' + same.sku + ') already uses this barcode. Scanning it on Billing adds only one of the two products.',
        function () { saveProduct(category); },
        { title: 'Barcode Already Used', okLabel: 'Save Anyway', danger: false, focusCancel: true }
      );
    });
    function saveProduct(category) {
      var btn = $('mp-save');
      btn.disabled = true;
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
        stock_qty: p ? Number(p.stock_qty || 0) : 0,
        low_stock_threshold: Number($('mp-thresh').value || 5),
        active: true
      }).then(function (saved) {
        toast(editing ? 'Product updated' : 'Product added', 'ok');
        if (typeof onDone === 'function') {
          loadCoreData().then(function () {
            onDone(saved);
          });
        } else {
          closeModal();
          loadCoreData().then(loadInventory);
        }
      }).catch(function (err) {
        btn.disabled = false;
        showError(err);
        if (/A product named /.test((err && err.message) || '') && $('mp-name')) {
          $('mp-name').classList.add('input-bad');
          $('mp-name').addEventListener('input', function () { this.classList.remove('input-bad'); }, { once: true });
          $('mp-name').focus();
          $('mp-name').select();
        }
      });
    }
    if (editing) {
      $('mp-delete').addEventListener('click', function () {
        confirmRemoveProduct(p, $('mp-delete'));
      });
    }
  }

  function openCsvImportModal() {
    openModal(
      '<div class="modal-head"><h3>Import Products from CSV</h3><button type="button" class="btn btn-ghost btn-sm" data-close-modal>' + ICONS.close + '</button></div>' +
      '<div class="modal-body">' +
        '<p class="small muted">Required columns: <code>sku</code>, <code>name</code>, <code>price_inr</code>. Optional: <code>barcode, category, hsn_code, unit, cost_inr, gst_percent, stock_qty, low_stock_threshold, active</code>. Existing SKUs are updated while preserving omitted columns.</p>' +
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
      reader.onerror = function () { toast('Could not read the selected CSV file', 'err'); };
      reader.readAsText(file);
    });
    $('csv-do-import').addEventListener('click', function () {
      var txt = $('csv-text').value;
      if (!txt.trim()) return toast('Select a CSV file or paste CSV rows', 'warn');
      var btn = $('csv-do-import');
      btn.disabled = true;
      btn.textContent = 'Importing...';
      api.importProductsCsv(txt).then(function (res) {
        loadCoreData().then(loadInventory);
        var summary = 'CSV imported: ' + res.inserted + ' added, ' + res.updated + ' updated, ' + res.skipped + ' skipped';
        if (res.errors && res.errors.length) {
          openModal(
            '<div class="modal-head"><h3>CSV Import Summary</h3><button type="button" class="btn btn-ghost btn-sm" data-close-modal>' + ICONS.close + '</button></div>' +
            '<div class="modal-body">' +
              '<p class="small"><strong>' + esc(summary) + '</strong></p>' +
              '<p class="small muted">The following rows had issues and were skipped:</p>' +
              '<pre class="upd-rel-notes" style="max-height:240px;overflow:auto;">' + esc(res.errors.join('\n')) + '</pre>' +
            '</div>' +
            '<div class="modal-foot"><button type="button" class="btn btn-primary" data-close-modal>Close</button></div>'
          );
          toast(summary + ' (see skipped details)', 'warn');
        } else {
          closeModal();
          toast(summary, 'ok');
        }
      }).catch(function (err) {
        btn.disabled = false;
        btn.textContent = 'Import Now';
        showError(err);
      });
    });
  }

  // ---------------------------------------------------------------------------
  // Customers View
  // ---------------------------------------------------------------------------

  function openBackdateBillModal() {
    if (!isAdmin()) return toast('Only Store Admin or Super Admin can create backdated invoices', 'warn');
    var minD = minusMonthsIso(3);
    var maxD = todayIso();
    openModal(
      '<div class="modal-head"><h3>Create Backdated Invoice</h3><button type="button" class="btn btn-ghost btn-sm" data-close-modal>' + ICONS.close + '</button></div>' +
      '<div class="modal-body">' +
        '<p class="small muted" style="margin-top:0;">Choose an invoice date up to <strong>3 months</strong> earlier (<strong>' + esc(minD) + '</strong> to <strong>' + esc(maxD) + '</strong>). Future dates are not allowed.</p>' +
        '<div class="field"><label for="bd-date">Invoice Date *</label><input id="bd-date" class="input" type="date" min="' + esc(minD) + '" max="' + esc(maxD) + '" value="' + esc(state.invoiceDate || maxD) + '" /></div>' +
      '</div>' +
      '<div class="modal-foot">' +
        '<button type="button" class="btn" data-close-modal>Cancel</button>' +
        '<button type="button" class="btn btn-primary" id="btn-bd-start">Start Billing for Date</button>' +
      '</div>'
    );
    setTimeout(function () { if ($('bd-date')) $('bd-date').focus(); }, 40);
    $('btn-bd-start').addEventListener('click', function () {
      var val = ($('bd-date').value || '').trim();
      if (!val) return toast('Select an invoice date', 'warn');
      if (val > maxD) return toast('Invoice date cannot be in the future', 'warn');
      if (val < minD) return toast('Backdated date cannot be older than 3 months (min: ' + minD + ')', 'warn');
      if (state.editingSaleId) clearCart(false);
      state.invoiceDate = val === maxD ? null : val;
      saveCartDraft();
      closeModal();
      switchView('pos');
      toast(state.invoiceDate ? ('Backdated billing active for ' + state.invoiceDate) : 'Billing set to today', 'ok');
    });
  }

  function openOpeningPaymentModal(c, onDone) {
    openReceiveModal('Collect Opening Balance', 'Opening balance of <strong>' + esc(c.name) + '</strong>', c.opening_due_paise, function (pay) {
      pay.customer_id = c.id;
      return api.recordCustomerPayment(pay).then(function (saved) {
        toast('Recorded ' + money(pay.amount_paise) + ' for ' + saved.name + (saved.opening_due_paise === 0 ? ' (Opening balance cleared!)' : ''), 'ok');
        return saved;
      });
    }, onDone);
  }

  function openSalePaymentModal(saleId, invoiceNo, balanceDuePaise, onDone) {
    openReceiveModal('Record Installment Payment', 'Invoice <strong class="mono">' + esc(invoiceNo) + '</strong>', balanceDuePaise, function (pay) {
      pay.sale_id = saleId;
      return api.recordSalePayment(pay).then(function (updated) {
        toast('Recorded ' + money(pay.amount_paise) + ' for ' + updated.invoice_no + (updated.balance_due_paise === 0 ? ' (Fully Paid!)' : ''), 'ok');
        return updated;
      });
    }, onDone);
  }

  // `whatHtml` must already be escaped. `send` gets the payment and returns the promise of the saved record.
  function openReceiveModal(title, whatHtml, balanceDuePaise, send, onDone) {
    openModal(
      '<div class="modal-head"><h3>' + esc(title) + '</h3><button type="button" class="btn btn-ghost btn-sm" data-close-modal>' + ICONS.close + '</button></div>' +
      '<div class="modal-body">' +
        '<p class="small" style="margin-top:0;">' + whatHtml + ' &mdash; Remaining Balance: <strong class="tabular" style="color:var(--danger);">' + money(balanceDuePaise) + '</strong></p>' +
        '<div class="form-grid">' +
          '<div class="field"><label for="spay-amt">Amount Received (Rs.) *</label><input id="spay-amt" class="input tabular" type="number" step="any" min="0.01" max="' + (balanceDuePaise / 100).toFixed(2) + '" value="' + (balanceDuePaise / 100).toFixed(2) + '" /></div>' +
          '<div class="field"><label for="spay-method">Payment Method</label><select id="spay-method" class="select"><option value="cash">CASH</option><option value="upi">UPI</option><option value="card">CARD</option><option value="bank">BANK</option></select></div>' +
          '<div class="field"><label for="spay-date">Payment Date</label><input id="spay-date" class="input" type="date" value="' + esc(todayIso()) + '" /></div>' +
          '<div class="field"><label for="spay-notes">Notes (optional)</label><input id="spay-notes" class="input" placeholder="e.g. 2nd installment / UPI ref" /></div>' +
        '</div>' +
      '</div>' +
      '<div class="modal-foot">' +
        '<button type="button" class="btn" data-close-modal>Cancel</button>' +
        '<button type="button" class="btn btn-primary" id="btn-spay-save">Save Payment</button>' +
      '</div>'
    );
    setTimeout(function () { if ($('spay-amt')) { $('spay-amt').focus(); $('spay-amt').select(); } }, 40);
    $('btn-spay-save').addEventListener('click', function () {
      var amtP = Math.round(Number($('spay-amt').value || 0) * 100);
      if (!isFinite(amtP) || amtP <= 0) return toast('Enter a valid amount greater than zero', 'warn');
      if (amtP > balanceDuePaise) return toast('Amount exceeds remaining balance of ' + money(balanceDuePaise), 'warn');
      var btn = $('btn-spay-save');
      btn.disabled = true;
      send({
        amount_paise: amtP,
        payment_method: $('spay-method').value,
        paid_at: $('spay-date').value || todayIso(),
        notes: $('spay-notes').value || ''
      }).then(function (updated) {
        closeModal();
        if (typeof onDone === 'function') onDone(updated);
      }).catch(function (err) {
        btn.disabled = false;
        showError(err);
      });
    });
  }

  function loadCustomersView() {
    api.listCustomers($('cust-search').value).then(function (rows) {
      var list = rows || [];
      var totalDue = 0;
      var dueCustomers = 0;
      var totalSpent = 0;
      list.forEach(function (c) {
        totalSpent += c.total_spent_paise || 0;
        if ((c.unpaid_balance_paise || 0) > 0) {
          totalDue += c.unpaid_balance_paise || 0;
          dueCustomers += 1;
        }
      });
      if ($('cust-kpis')) {
        $('cust-kpis').innerHTML =
          '<div class="kpi-card"><div class="kpi-label">Customers</div><div class="kpi-value">' + count(list.length) + '</div><div class="kpi-sub">Registered customer profiles</div></div>' +
          '<div class="kpi-card"><div class="kpi-label">Total Billed</div><div class="kpi-value">' + money(totalSpent) + '</div><div class="kpi-sub">Lifetime customer sales</div></div>' +
          '<div class="kpi-card"><div class="kpi-label">Unpaid Receivables</div><div class="kpi-value" style="color:' + (totalDue > 0 ? 'var(--danger)' : 'var(--ok)') + ';">' + money(totalDue) + '</div><div class="kpi-sub">Unpaid bills and opening balances</div></div>' +
          '<div class="kpi-card"><div class="kpi-label">Accounts with Due</div><div class="kpi-value">' + count(dueCustomers) + '</div><div class="kpi-sub">Click a row to collect</div></div>';
      }
      var tb = $('customers-tbody');
      if (!list.length) {
        tb.innerHTML = '<tr><td colspan="7" class="text-center muted" style="padding:24px;">No customers found.</td></tr>';
        return;
      }
      tb.innerHTML = list.map(function (c) {
        var due = c.unpaid_balance_paise || 0;
        return (
          '<tr class="clickable-row" data-open-cust="' + c.id + '">' +
            '<td><a href="#" class="cust-link" data-open-cust="' + c.id + '">' + esc(c.name) + '</a>' + (c.address ? '<div class="small muted">' + esc(c.address) + '</div>' : '') + '</td>' +
            '<td>' + esc(c.phone || '-') + '</td>' +
            '<td class="mono small">' + esc(c.gstin || '-') + '</td>' +
            '<td>' + esc(c.state_code || '-') + '</td>' +
            '<td class="text-right tabular"><strong>' + money(c.total_spent_paise) + '</strong></td>' +
            '<td class="text-right tabular">' + (due > 0 ? '<span class="badge badge-red">' + money(due) + (c.unpaid_bill_count ? ' (' + c.unpaid_bill_count + ')' : '') + '</span>' +
              (c.opening_due_paise > 0 ? '<div class="small muted">Opening: ' + money(c.opening_due_paise) + '</div>' : '') : '<span class="badge badge-gray">Rs. 0.00</span>') + '</td>' +
            '<td class="text-right" style="white-space:nowrap;">' +
              '<button type="button" class="btn btn-sm btn-primary" data-open-cust="' + c.id + '">View</button> ' +
              '<button type="button" class="btn btn-sm" data-edit-cust="' + c.id + '">Edit</button>' +
            '</td>' +
          '</tr>'
        );
      }).join('');
      tb.querySelectorAll('[data-open-cust]').forEach(function (el) {
        el.addEventListener('click', function (ev) {
          if (ev.target && ev.target.hasAttribute('data-edit-cust')) return;
          ev.preventDefault();
          state.selectedCustomerId = Number(el.getAttribute('data-open-cust'));
          state.cdTab = 'purchases';
          switchView('customer-detail');
        });
      });
      tb.querySelectorAll('[data-edit-cust]').forEach(function (b) {
        b.addEventListener('click', function (ev) {
          ev.stopPropagation();
          var id = Number(b.getAttribute('data-edit-cust'));
          var c = list.filter(function (x) { return x.id === id; })[0];
          if (c) openCustomerModal(c);
        });
      });
    }).catch(function (err) {
      showError(err, 'Failed to load customers');
    });
  }

  function renderCustomerDetailTabs() {
    document.querySelectorAll('[data-cd-tab]').forEach(function (t) {
      t.classList.toggle('active', t.getAttribute('data-cd-tab') === state.cdTab);
    });
    if ($('cd-sales-wrap')) $('cd-sales-wrap').classList.toggle('hidden', state.cdTab === 'payments');
    if ($('cd-payments-wrap')) $('cd-payments-wrap').classList.toggle('hidden', state.cdTab !== 'payments');
  }

  function loadCustomerDetailView(customerId) {
    if (!customerId) return switchView('customers');
    renderCustomerDetailTabs();
    api.getCustomerDetail(customerId).then(function (d) {
      var c = d.customer;
      state.currentCustomerDetail = d;
      if ($('cd-name')) $('cd-name').textContent = c.name;
      if ($('cd-meta')) {
        var parts = [];
        if (c.phone) parts.push('Phone: ' + c.phone);
        if (c.gstin) parts.push('GSTIN: ' + c.gstin);
        if (c.state_code) parts.push('State: ' + c.state_code);
        if (c.address) parts.push(c.address);
        $('cd-meta').textContent = parts.length ? parts.join(' | ') : 'No contact details saved';
      }
      if ($('cd-kpis')) {
        $('cd-kpis').innerHTML =
          '<div class="kpi-card"><div class="kpi-label">Total Purchases</div><div class="kpi-value">' + count(d.total_bills) + '</div><div class="kpi-sub">Active bills</div></div>' +
          '<div class="kpi-card"><div class="kpi-label">Total Billed</div><div class="kpi-value">' + money(d.total_spent_paise) + '</div><div class="kpi-sub">Lifetime billed value</div></div>' +
          '<div class="kpi-card"><div class="kpi-label">Total Paid</div><div class="kpi-value" style="color:var(--ok);">' + money(d.total_paid_paise) + '</div><div class="kpi-sub">' + ((d.payments || []).length + (d.opening_payments || []).length) + ' payment entries</div></div>' +
          '<div class="kpi-card"><div class="kpi-label">Balance Due</div><div class="kpi-value" style="color:' + (d.total_due_paise > 0 ? 'var(--danger)' : 'var(--ok)') + ';">' + money(d.total_due_paise) + '</div><div class="kpi-sub">' + d.unpaid_bill_count + ' unpaid/partial bill(s)' + (c.opening_due_paise > 0 ? ' + opening balance' : '') + '</div></div>';
      }
      var allSales = d.sales || [];
      var shownSales = state.cdTab === 'unpaid'
        ? allSales.filter(function (s) { return s.status === 'completed' && (s.balance_due_paise || 0) > 0; })
        : allSales;
      var stb = $('cd-sales-tbody');
      // The opening balance is listed with the bills, as the oldest entry.
      var showOpening = state.cdTab === 'unpaid' ? c.opening_due_paise > 0 : c.opening_balance_paise > 0;
      var openingRow = !showOpening ? '' :
        '<tr>' +
          '<td><strong>Opening Balance</strong></td>' +
          '<td class="small">' + esc(c.opening_balance_date || '-') + '</td>' +
          '<td>-</td>' +
          '<td class="text-right tabular"><strong>' + money(c.opening_balance_paise) + '</strong></td>' +
          '<td class="text-right tabular">' + money(c.opening_balance_paise - c.opening_due_paise) + '</td>' +
          '<td class="text-right tabular" style="' + (c.opening_due_paise > 0 ? 'color:var(--danger);font-weight:700;' : '') + '">' + money(c.opening_due_paise) + '</td>' +
          '<td>' + (c.opening_due_paise <= 0 ? '<span class="badge badge-green">Paid</span>'
            : c.opening_due_paise < c.opening_balance_paise ? '<span class="badge badge-amber">Partial</span>'
            : '<span class="badge badge-red">Unpaid</span>') + '</td>' +
          '<td class="text-right">' + (c.opening_due_paise > 0 ? '<button type="button" class="btn btn-sm btn-amber" id="btn-cd-opening-pay">Collect Payment</button>' : '') + '</td>' +
        '</tr>';
      if (stb) {
        if (!shownSales.length && !showOpening) {
          stb.innerHTML = '<tr><td colspan="8" class="text-center muted" style="padding:20px;">' +
            (state.cdTab === 'unpaid' ? 'No unpaid or partial bills for this customer.' : 'No purchases recorded yet.') + '</td></tr>';
        } else {
          stb.innerHTML = shownSales.map(function (s) {
            var stBadge;
            if (s.status === 'refunded') stBadge = '<span class="badge badge-red">Refunded</span>';
            else if ((s.balance_due_paise || 0) > 0) stBadge = s.payment_status === 'unpaid' ? '<span class="badge badge-red">Unpaid</span>' : '<span class="badge badge-amber">Partial</span>';
            else stBadge = '<span class="badge badge-green">Paid</span>';
            return (
              '<tr>' +
                '<td class="mono"><strong>' + esc(s.invoice_no) + '</strong></td>' +
                '<td class="small">' + esc(s.created_at) + '</td>' +
                '<td><span class="badge badge-blue">' + esc((s.payment_method || '').toUpperCase()) + '</span></td>' +
                '<td class="text-right tabular"><strong>' + money(s.grand_total_paise) + '</strong></td>' +
                '<td class="text-right tabular">' + money(s.paid_amount_paise) + '</td>' +
                '<td class="text-right tabular" style="' + ((s.balance_due_paise || 0) > 0 ? 'color:var(--danger);font-weight:700;' : '') + '">' + money(s.balance_due_paise) + '</td>' +
                '<td>' + stBadge + '</td>' +
                '<td class="text-right" style="white-space:nowrap;">' +
                  '<button type="button" class="btn btn-sm" data-cd-receipt="' + s.id + '">Receipt</button> ' +
                  ((s.status === 'completed' && (s.balance_due_paise || 0) > 0)
                    ? '<button type="button" class="btn btn-sm btn-amber" data-cd-pay="' + s.id + '" data-inv-no="' + esc(s.invoice_no) + '" data-due="' + s.balance_due_paise + '">Pay Installment</button>'
                    : '') +
                '</td>' +
              '</tr>'
            );
          }).join('') + openingRow;
          if ($('btn-cd-opening-pay')) {
            $('btn-cd-opening-pay').addEventListener('click', function () {
              openOpeningPaymentModal(c, function () { loadCustomerDetailView(customerId); loadCoreData(); });
            });
          }
          stb.querySelectorAll('[data-cd-receipt]').forEach(function (b) {
            b.addEventListener('click', function () {
              api.getSale(Number(b.getAttribute('data-cd-receipt'))).then(function (sale) { openReceiptModal(sale); }).catch(function (err) { showError(err); });
            });
          });
          stb.querySelectorAll('[data-cd-pay]').forEach(function (b) {
            b.addEventListener('click', function () {
              openSalePaymentModal(
                Number(b.getAttribute('data-cd-pay')),
                b.getAttribute('data-inv-no'),
                Number(b.getAttribute('data-due') || 0),
                function () { loadCustomerDetailView(customerId); loadCoreData(); }
              );
            });
          });
        }
      }

      var ptb = $('cd-payments-tbody');
      var pays = (d.payments || []).concat((d.opening_payments || []).map(function (p) {
        return Object.assign({ opening: true, invoice_no: 'Opening Balance' }, p);
      })).sort(function (a, b) {
        return a.paid_at === b.paid_at ? (a.created_at < b.created_at ? 1 : -1) : (a.paid_at < b.paid_at ? 1 : -1);
      });
      if (ptb) {
        if (!pays.length) {
          ptb.innerHTML = '<tr><td colspan="6" class="text-center muted" style="padding:20px;">No payment records yet.</td></tr>';
        } else {
          ptb.innerHTML = pays.map(function (p) {
            var pv = Boolean(p.voided_at);
            var canVoid = !pv && isAdmin() && (p.kind || 'payment') === 'payment';
            return (
              '<tr style="' + (pv ? 'opacity:0.6;text-decoration:line-through;' : '') + '">' +
                '<td class="small mono">' + esc(p.paid_at) + '</td>' +
                '<td class="mono"><strong>' + esc(p.invoice_no) + '</strong>' + (pv ? ' <span class="badge badge-gray" style="text-decoration:none;">Voided</span>' : '') + '</td>' +
                '<td><span class="badge badge-blue">' + esc((p.payment_method || '').toUpperCase()) + '</span></td>' +
                '<td class="text-right tabular"><strong>' + money(p.amount_paise) + '</strong></td>' +
                '<td class="small">' + esc(pv ? (p.void_reason || p.notes || 'Voided') : (p.notes || '-')) + '</td>' +
                '<td class="small" style="text-decoration:none;white-space:nowrap;">' + esc(p.created_by || '-') +
                  (canVoid ? ' <button type="button" class="btn btn-sm" style="color:var(--danger);margin-left:6px;" data-void-salepay="' + p.id + '"' + (p.opening ? ' data-opening="1"' : '') + '>Void</button>' : '') +
                '</td>' +
              '</tr>'
            );
          }).join('');
          ptb.querySelectorAll('[data-void-salepay]').forEach(function (b) {
            b.addEventListener('click', function () {
              var payId = Number(b.getAttribute('data-void-salepay'));
              var opening = b.hasAttribute('data-opening');
              promptReasonModal(
                'Void Customer Payment',
                'This will reverse this payment entry and restore the ' + (opening ? 'opening' : 'invoice') + ' balance due.',
                'Void Payment',
                function (reason, enable) {
                  (opening ? api.voidCustomerPayment : api.voidSalePayment)({ payment_id: payId, reason: reason }).then(function () {
                    closeModal();
                    toast('Customer payment voided', 'ok');
                    loadCustomerDetailView(state.selectedCustomerId);
                  }).catch(function (err) {
                    enable();
                    showError(err);
                  });
                }
              );
            });
          });
        }
      }
    }).catch(function (err) {
      showError(err, 'Failed to load customer details');
      switchView('customers');
    });
  }

  function openCustomerModal(c, onSaved) {
    var editing = Boolean(c);
    openModal(
      '<div class="modal-head"><h3>' + (editing ? 'Edit Customer' : 'Add Customer') + '</h3><button type="button" class="btn btn-ghost btn-sm" data-close-modal>' + ICONS.close + '</button></div>' +
      '<div class="modal-body">' +
        '<div class="form-grid">' +
          '<div class="field span-2"><label>Customer Name *</label><input id="mc-name" class="input" value="' + esc(c ? c.name : '') + '" /></div>' +
          '<div class="field"><label>Phone</label><input id="mc-phone" class="input" value="' + esc(c ? c.phone : '') + '" /></div>' +
          '<div class="field"><label>Email</label><input id="mc-email" class="input" value="' + esc(c ? c.email : '') + '" /></div>' +
          '<div class="field"><label>GSTIN</label><input id="mc-gstin" class="input mono" value="' + esc(c ? c.gstin : '') + '" /></div>' +
          '<div class="field"><label>State Code (e.g. 29)</label><input id="mc-state" class="input" maxlength="2" value="' + esc(c ? c.state_code : (state.settings ? state.settings.state_code : '')) + '" /></div>' +
          '<div class="field span-2"><label>Address</label><input id="mc-addr" class="input" value="' + esc(c ? c.address : '') + '" /></div>' +
          (isAdmin()
            ? '<div class="field"><label for="mc-ob">Opening Balance (Rs.)</label><input id="mc-ob" class="input tabular" type="number" min="0" step="any" value="' + (c && c.opening_balance_paise ? (c.opening_balance_paise / 100).toFixed(2) : '') + '" placeholder="0.00" /><span class="small muted">What this customer already owes you from before.</span></div>' +
              '<div class="field"><label for="mc-ob-date">As of Date</label><input id="mc-ob-date" class="input" type="date" max="' + esc(todayIso()) + '" value="' + esc(c && c.opening_balance_paise ? c.opening_balance_date : todayIso()) + '" /></div>'
            : '') +
        '</div>' +
      '</div>' +
      '<div class="modal-foot">' +
        (editing && isAdmin() ? '<button type="button" class="btn" style="margin-right:auto;color:var(--danger);" id="mc-del">Delete</button>' : '') +
        '<button type="button" class="btn" data-close-modal>Cancel</button>' +
        '<button type="button" class="btn btn-primary" id="mc-save">Save Customer</button>' +
      '</div>'
    );
    $('mc-name').focus();
    $('mc-save').addEventListener('click', function () {
      var btn = $('mc-save');
      var obPaise = null;
      if ($('mc-ob')) {
        obPaise = Math.round(Number($('mc-ob').value || 0) * 100);
        // A half-typed number reads as empty: do not save that as zero.
        if ($('mc-ob').validity.badInput || !isFinite(obPaise) || obPaise < 0) return toast('Opening balance must be 0 or greater', 'warn');
      }
      btn.disabled = true;
      api.upsertCustomer({
        id: c ? c.id : null,
        name: $('mc-name').value,
        phone: $('mc-phone').value,
        email: $('mc-email').value,
        gstin: $('mc-gstin').value,
        state_code: $('mc-state').value,
        address: $('mc-addr').value,
        opening_balance_paise: obPaise,
        opening_balance_date: obPaise === null ? null : (obPaise > 0 ? $('mc-ob-date').value : '')
      }).then(function (saved) {
        closeModal();
        if (typeof onSaved === 'function') {
          onSaved(saved);
        } else {
          loadCoreData().then(loadCustomersView);
        }
        toast(editing ? 'Customer updated' : 'Customer added', 'ok');
      }).catch(function (err) {
        btn.disabled = false;
        showError(err);
      });
    });
    if (editing && isAdmin()) {
      $('mc-del').addEventListener('click', function () {
        confirmDialog('Delete customer "' + c.name + '"? Customers linked to invoices, held bills or an opening balance cannot be deleted.', function () {
          var delBtn = $('mc-del');
          delBtn.disabled = true;
          api.deleteCustomer(c.id).then(function () {
            closeModal();
            loadCoreData().then(loadCustomersView);
            toast('Customer deleted');
          }).catch(function (err) {
            delBtn.disabled = false;
            showError(err);
          });
        }, { title: 'Delete Customer', okLabel: 'Delete' });
      });
    }
  }

  // ---------------------------------------------------------------------------
  // Reports View
  // ---------------------------------------------------------------------------

  function renderReportSubTabs() {
    document.querySelectorAll('[data-rep-tab]').forEach(function (t) {
      t.classList.toggle('active', t.getAttribute('data-rep-tab') === state.repTab);
    });
    if ($('rep-summary-wrap')) $('rep-summary-wrap').classList.toggle('hidden', state.repTab !== 'summary');
    if ($('rep-dayend-wrap')) $('rep-dayend-wrap').classList.toggle('hidden', state.repTab !== 'day-end');
    if ($('rep-shifts-wrap')) $('rep-shifts-wrap').classList.toggle('hidden', state.repTab !== 'shifts');
  }

  function refreshTopbarShift() {
    if (!state.user) return;
    api.getActiveShift().then(function (sh) {
      state.activeShift = sh || null;
      var btn = $('btn-topbar-shift');
      if (!btn) return;
      if (sh) {
        btn.textContent = 'Shift Open';
        btn.className = 'btn btn-sm btn-primary';
        btn.title = 'Expected cash: ' + money(sh.expected_cash_paise) + ', opened by ' + (sh.display_name || sh.username) + ' (Click for Pay-In / Drop / Close)';
      } else {
        btn.textContent = 'Open Shift';
        btn.className = 'btn btn-sm';
        btn.title = 'No active cash drawer shift. Click to open.';
      }
    }).catch(function () {});
  }

  function openShiftModal() {
    api.getActiveShift().then(function (sh) {
      state.activeShift = sh || null;
      if (!sh) {
        openModal(
          '<div class="modal-head"><h3>Open Cash Drawer Shift</h3><button type="button" class="btn btn-ghost btn-sm" data-close-modal>' + ICONS.close + '</button></div>' +
          '<div class="modal-body">' +
            '<p class="small muted" style="margin-top:0;">Enter your starting cash float in the drawer to begin tracking sales, refunds, pay-ins, and drops.</p>' +
            '<div class="field" style="margin-bottom:10px;"><label for="sh-float">Opening Cash Float (' + esc(sym()) + ')</label><input id="sh-float" class="input tabular" type="number" min="0" step="any" value="0.00" /></div>' +
            '<div class="field"><label for="sh-open-notes">Notes</label><input id="sh-open-notes" class="input" placeholder="e.g. Morning counter" /></div>' +
          '</div>' +
          '<div class="modal-foot">' +
            '<button type="button" class="btn" data-close-modal>Cancel</button>' +
            '<button type="button" class="btn btn-primary" id="btn-sh-open">Open Shift</button>' +
          '</div>'
        );
        $('btn-sh-open').addEventListener('click', function () {
          var fl = parsePaiseExact($('sh-float').value || '0');
          if (fl < 0) return toast('Opening float cannot be negative', 'warn');
          var btn = $('btn-sh-open');
          btn.disabled = true;
          api.openShift({ opening_float_paise: fl, notes: $('sh-open-notes').value || '' }).then(function () {
            closeModal();
            refreshTopbarShift();
            toast('Shift opened', 'ok');
          }).catch(function (err) {
            btn.disabled = false;
            showError(err);
          });
        });
        return;
      }

      var mvRows = (sh.movements || []).map(function (m) {
        return '<tr><td class="small mono">' + esc(m.created_at) + '</td><td>' + (m.kind === 'pay_in' ? '<span class="badge badge-green">Pay-In</span>' : '<span class="badge badge-amber">Drop</span>') + '</td><td class="text-right tabular"><strong>' + money(m.amount_paise) + '</strong></td><td class="small">' + esc(m.reason || '-') + '</td><td class="small">' + esc(m.created_by || '-') + '</td></tr>';
      }).join('');
      openModal(
        '<div class="modal-head"><h3>Active Shift #' + sh.id + ' (X-Report)</h3><button type="button" class="btn btn-ghost btn-sm" data-close-modal>' + ICONS.close + '</button></div>' +
        '<div class="modal-body">' +
          '<p class="small muted" style="margin-top:0;">Opened by <strong>' + esc(sh.display_name || sh.username || '-') + '</strong> at ' + esc(sh.opened_at) + '. This balance is shared by all accounts.</p>' +
          '<div class="kpi-grid" style="margin-bottom:12px;">' +
            '<div class="kpi-card"><div class="kpi-label">Opening Float</div><div class="kpi-value">' + money(sh.opening_float_paise) + '</div></div>' +
            '<div class="kpi-card"><div class="kpi-label">Cash Sales</div><div class="kpi-value" style="color:var(--ok);">' + money(sh.cash_sales_paise) + '</div></div>' +
            '<div class="kpi-card"><div class="kpi-label">Cash Refunds</div><div class="kpi-value" style="color:var(--danger);">' + money(sh.cash_refunds_paise) + '</div></div>' +
            '<div class="kpi-card"><div class="kpi-label">Expected Cash</div><div class="kpi-value">' + money(sh.expected_cash_paise) + '</div><div class="kpi-sub">In: ' + money(sh.cash_in_paise) + ' | Out: ' + money(sh.cash_out_paise) + '</div></div>' +
          '</div>' +
          '<div class="card" style="padding:10px 12px;margin-bottom:12px;background:var(--surface-alt);">' +
            '<div class="small" style="font-weight:600;margin-bottom:6px;">Cash Pay-In / Safe Drop</div>' +
            '<div style="display:flex;gap:8px;flex-wrap:wrap;align-items:center;">' +
              '<select id="sh-mv-kind" class="select" style="width:110px;"><option value="pay_in">Pay-In</option><option value="drop">Safe Drop</option></select>' +
              '<input id="sh-mv-amt" class="input tabular" type="number" min="0.01" step="any" placeholder="Amount" style="width:110px;" />' +
              '<input id="sh-mv-reason" class="input" placeholder="Reason" style="flex:1;min-width:140px;" />' +
              '<button type="button" class="btn btn-sm" id="btn-sh-mv-add">Record</button>' +
            '</div>' +
          '</div>' +
          (mvRows ? '<div class="table-wrap" style="margin-bottom:12px;"><table class="data-table"><thead><tr><th>Time</th><th>Type</th><th class="text-right">Amount</th><th>Reason</th><th>By</th></tr></thead><tbody>' + mvRows + '</tbody></table></div>' : '') +
          '<div class="card" style="padding:10px 12px;">' +
            '<div class="small" style="font-weight:600;margin-bottom:6px;">Close Shift</div>' +
            '<div class="form-grid">' +
              '<div class="field"><label for="sh-counted">Counted Cash in Drawer (' + esc(sym()) + ')</label><input id="sh-counted" class="input tabular" type="number" min="0" step="any" value="' + (sh.expected_cash_paise / 100).toFixed(2) + '" /></div>' +
              '<div class="field"><label for="sh-close-notes">Closing Notes</label><input id="sh-close-notes" class="input" placeholder="Optional variance note" /></div>' +
            '</div>' +
          '</div>' +
        '</div>' +
        '<div class="modal-foot">' +
          '<button type="button" class="btn" data-close-modal>Done</button>' +
          '<button type="button" class="btn btn-danger" id="btn-sh-close">Close Shift</button>' +
        '</div>'
      );
      $('btn-sh-mv-add').addEventListener('click', function () {
        var amt = parsePaiseExact($('sh-mv-amt').value || '0');
        if (amt <= 0) return toast('Enter a positive amount', 'warn');
        var btn = $('btn-sh-mv-add');
        btn.disabled = true;
        api.shiftCashMovement({
          kind: $('sh-mv-kind').value,
          amount_paise: amt,
          reason: $('sh-mv-reason').value || ''
        }).then(function () {
          refreshTopbarShift();
          openShiftModal();
          toast('Cash movement recorded', 'ok');
        }).catch(function (err) {
          btn.disabled = false;
          showError(err);
        });
      });
      $('btn-sh-close').addEventListener('click', function () {
        var counted = parsePaiseExact($('sh-counted').value || '0');
        if (counted < 0) return toast('Counted cash cannot be negative', 'warn');
        var btn = $('btn-sh-close');
        btn.disabled = true;
        api.closeShift({
          counted_cash_paise: counted,
          notes: $('sh-close-notes').value || ''
        }).then(function (closed) {
          closeModal();
          refreshTopbarShift();
          var v = closed.variance_paise || 0;
          toast('Shift closed (variance: ' + money(v) + ')', 'ok');
          if (state.activeView === 'reports' && state.repTab === 'shifts') loadShiftHistoryView();
        }).catch(function (err) {
          btn.disabled = false;
          showError(err);
        });
      });
    }).catch(function (err) {
      showError(err, 'Failed to load shift');
    });
  }

  function loadDayEndView() {
    if (!isAdmin()) return;
    renderReportSubTabs();
    var dtInput = $('dayend-date');
    var dateVal = (dtInput && dtInput.value) ? dtInput.value : todayIso();
    if (dtInput && !dtInput.value) dtInput.value = dateVal;
    Promise.all([
      api.previewDayEnd(dateVal),
      api.listDayCloses(tableLimit('dayend-history-tbody'))
    ]).then(function (results) {
      var p = results[0];
      var hist = results[1] || [];
      var body = $('dayend-preview-body');
      if (body) {
        var statusHtml = p.is_closed
          ? '<span class="badge badge-green">Day Closed &amp; Locked</span>'
          : (p.open_shift_count > 0
              ? '<span class="badge badge-amber">' + p.open_shift_count + ' open shift(s) - close shifts first</span>'
              : '<span class="badge badge-blue">Ready to Close</span>');
        body.innerHTML =
          '<div style="display:flex;justify-content:space-between;align-items:center;margin-bottom:10px;gap:8px;flex-wrap:wrap;">' +
            '<div><strong>Business Date:</strong> <span class="mono">' + esc(p.business_date) + '</span> &nbsp; ' + statusHtml + '</div>' +
          '</div>' +
          '<div class="kpi-grid" style="margin-bottom:12px;">' +
            '<div class="kpi-card"><div class="kpi-label">Bills / Voids / Returns</div><div class="kpi-value">' + count(p.bill_count) + ' / ' + count(p.void_count) + ' / ' + count(p.refund_count) + '</div></div>' +
            '<div class="kpi-card"><div class="kpi-label">Gross Sales</div><div class="kpi-value">' + money(p.gross_sales_paise) + '</div></div>' +
            '<div class="kpi-card"><div class="kpi-label">Net Sales</div><div class="kpi-value" style="color:var(--ok);">' + money(p.net_sales_paise) + '</div><div class="kpi-sub">GST: ' + money(p.total_tax_paise) + '</div></div>' +
            '<div class="kpi-card"><div class="kpi-label">Refunds Paid</div><div class="kpi-value" style="color:var(--danger);">' + money(p.refunds_paid_paise) + '</div><div class="kpi-sub">Expenses: ' + money(p.expenses_paid_paise) + '</div></div>' +
          '</div>' +
          '<div class="small muted" style="margin-bottom:10px;">Collections &mdash; Cash: <strong>' + money(p.cash_collected_paise) + '</strong> | UPI: <strong>' + money(p.upi_collected_paise) + '</strong> | Card: <strong>' + money(p.card_collected_paise) + '</strong> | Bank: <strong>' + money(p.bank_collected_paise) + '</strong></div>' +
          (!p.is_closed
            ? '<div style="display:flex;gap:8px;align-items:center;flex-wrap:wrap;">' +
                '<input id="dayend-notes" class="input" placeholder="Optional day-end notes" style="flex:1;min-width:200px;" />' +
                '<button type="button" class="btn btn-primary" id="btn-dayend-close"' + (p.open_shift_count > 0 ? ' disabled' : '') + '>Close &amp; Lock Day (' + esc(p.business_date) + ')</button>' +
              '</div>'
            : '');
        if ($('btn-dayend-close')) {
          $('btn-dayend-close').addEventListener('click', function () {
            confirmDialog('Close and lock business day ' + p.business_date + '? No new bills, edits, voids, or returns will be allowed on this date.', function () {
            var btn = $('btn-dayend-close');
            btn.disabled = true;
            api.closeDay({
              business_date: p.business_date,
              notes: ($('dayend-notes') ? $('dayend-notes').value : '') || ''
            }).then(function () {
              toast('Day ' + p.business_date + ' closed and locked', 'ok');
              loadDayEndView();
            }).catch(function (err) {
              btn.disabled = false;
              showError(err);
            });
            }, { title: 'Close & Lock Day', okLabel: 'Close Day' });
          });
        }
      }
      var tb = $('dayend-history-tbody');
      if (tb) {
        tb.innerHTML = hist.length
          ? hist.map(function (d) {
              return '<tr>' +
                '<td class="mono"><strong>' + esc(d.business_date) + '</strong></td>' +
                '<td>' + esc(d.closed_by) + '<div class="small muted">' + esc(d.closed_at) + '</div></td>' +
                '<td class="text-right tabular">' + count(d.bill_count) + '</td>' +
                '<td class="text-right tabular">' + count(d.void_count) + '</td>' +
                '<td class="text-right tabular">' + count(d.refund_count) + '</td>' +
                '<td class="text-right tabular">' + money(d.gross_sales_paise) + '</td>' +
                '<td class="text-right tabular"><strong>' + money(d.net_sales_paise) + '</strong></td>' +
                '<td class="text-right tabular">' + money(d.refunds_paid_paise) + '</td>' +
                '<td class="small">' + esc(d.notes || '-') + '</td>' +
              '</tr>';
            }).join('')
          : '<tr><td colspan="9" class="text-center muted" style="padding:20px;">No closed days yet.</td></tr>';
      }
    }).catch(function (err) {
      showError(err, 'Failed to load Day-End Z-Report');
    });
  }

  function loadShiftHistoryView() {
    if (!isAdmin()) return;
    renderReportSubTabs();
    api.listShifts(tableLimit('rep-shifts-tbody')).then(function (rows) {
      var list = rows || [];
      var tb = $('rep-shifts-tbody');
      if (!tb) return;
      tb.innerHTML = list.length
        ? list.map(function (s) {
            var varVal = s.variance_paise;
            var varHtml = varVal === null || varVal === undefined
              ? '-'
              : '<span style="color:' + (varVal === 0 ? 'var(--ok)' : 'var(--danger)') + ';font-weight:600;">' + money(varVal) + '</span>';
            return '<tr>' +
              '<td class="mono">#' + s.id + '</td>' +
              '<td>' + esc(s.display_name || s.username) + '</td>' +
              '<td class="small">' + esc(s.opened_at) + '</td>' +
              '<td class="small">' + esc(s.closed_at || '-') + (s.closed_by ? '<div class="muted">by ' + esc(s.closed_by) + '</div>' : '') + '</td>' +
              '<td class="text-right tabular">' + money(s.opening_float_paise) + '</td>' +
              '<td class="text-right tabular">' + money(s.expected_cash_paise) + '</td>' +
              '<td class="text-right tabular">' + (s.counted_cash_paise !== null && s.counted_cash_paise !== undefined ? money(s.counted_cash_paise) : '-') + '</td>' +
              '<td class="text-right tabular">' + varHtml + '</td>' +
              '<td>' + (s.status === 'open' ? '<span class="badge badge-blue">Open</span>' : '<span class="badge badge-gray">Closed</span>') + '</td>' +
            '</tr>';
          }).join('')
        : '<tr><td colspan="9" class="text-center muted" style="padding:20px;">No shift records yet.</td></tr>';
    }).catch(function (err) {
      showError(err, 'Failed to load shifts');
    });
  }

  function loadReport() {
    if (!isAdmin()) return;
    var fromVal = $('rep-from').value;
    var toVal = $('rep-to').value;
    if (!checkDateRange(fromVal, toVal)) return;
    api.salesReport(fromVal, toVal).then(function (r) {
      var bankPaise = r.bank_paise || 0;
      var kpiHtml =
        '<div class="kpi-card"><div class="kpi-label">Gross Sales</div><div class="kpi-value">' + money(r.gross_sales_paise) + '</div><div class="kpi-sub">' + r.bill_count + ' bills | ' + (r.void_count || 0) + ' voided</div></div>' +
        '<div class="kpi-card"><div class="kpi-label">GST After Returns</div><div class="kpi-value">' + money(r.total_tax_paise) + '</div><div class="kpi-sub">Taxable: ' + money(r.taxable_paise) + '</div></div>' +
        '<div class="kpi-card"><div class="kpi-label">Average Bill</div><div class="kpi-value">' + money(r.avg_bill_paise) + '</div><div class="kpi-sub">Discounts: ' + money(r.discount_paise) + '</div></div>' +
        '<div class="kpi-card"><div class="kpi-label">Refunds &amp; Returns</div><div class="kpi-value">' + money(r.returns_total_paise || 0) + '</div><div class="kpi-sub">' + r.refund_count + ' full | Cash out: ' + money(r.cash_refunds_paise || 0) + '</div></div>';
      if (isAdmin()) {
        kpiHtml +=
          '<div class="kpi-card"><div class="kpi-label">Total Expenses</div><div class="kpi-value" style="color:var(--danger);">' + money(r.total_expenses_paise || 0) + '</div><div class="kpi-sub">Shop outflows in range</div></div>' +
          '<div class="kpi-card"><div class="kpi-label">Net (Sales - Expenses)</div><div class="kpi-value" style="color:' + ((r.net_cash_flow_paise || 0) >= 0 ? 'var(--ok)' : 'var(--danger)') + ';">' + money(r.net_cash_flow_paise || 0) + '</div><div class="kpi-sub">' + r.low_stock_count + ' low stock SKU(s)</div></div>';
      }
      $('rep-kpis').classList.toggle('kpi-grid-3', isAdmin());
      $('rep-kpis').innerHTML = kpiHtml;

      var paySum = Math.max(1, r.cash_paise + r.upi_paise + r.card_paise + bankPaise);
      var paySegs = '';
      if (r.cash_paise > 0) paySegs += '<div class="pay-bar-seg pm-cash" style="width:' + (r.cash_paise * 100 / paySum).toFixed(2) + '%"></div>';
      if (r.upi_paise > 0) paySegs += '<div class="pay-bar-seg pm-upi" style="width:' + (r.upi_paise * 100 / paySum).toFixed(2) + '%"></div>';
      if (r.card_paise > 0) paySegs += '<div class="pay-bar-seg pm-card" style="width:' + (r.card_paise * 100 / paySum).toFixed(2) + '%"></div>';
      if (bankPaise > 0) paySegs += '<div class="pay-bar-seg" style="background:#6d28d9;width:' + (bankPaise * 100 / paySum).toFixed(2) + '%"></div>';
      $('rep-pay-bar').innerHTML = paySegs;
      $('rep-pay-legend').innerHTML =
        '<span><span class="legend-dot" style="background:#0d7a5f"></span>Cash: <strong>' + money(r.cash_paise) + '</strong></span>' +
        '<span><span class="legend-dot" style="background:#1d4ed8"></span>UPI: <strong>' + money(r.upi_paise) + '</strong></span>' +
        '<span><span class="legend-dot" style="background:#d97706"></span>Card: <strong>' + money(r.card_paise) + '</strong></span>' +
        '<span><span class="legend-dot" style="background:#6d28d9"></span>Bank: <strong>' + money(bankPaise) + '</strong></span>';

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
    }).catch(function (err) {
      showError(err, 'Failed to load sales report');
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
    'Miscellaneous'
  ];

  function loadExpensesView() {
    if (!isAdmin()) return;
    var fromVal = $('exp-from').value;
    var toVal = $('exp-to').value;
    if (!checkDateRange(fromVal, toVal)) return;
    api.listExpenses({
      search: $('exp-search').value,
      category: $('exp-cat-filter').value,
      from: fromVal,
      to: toVal,
      limit: tableLimit('expenses-tbody')
    }).then(function (rows) {
      var list = rows || [];
      var totalBilled = 0;
      var totalPaid = 0;
      var totalDue = 0;
      var dueCount = 0;
      list.forEach(function (e) {
        var amt = e.amount_paise || 0;
        var paid = (e.paid_amount_paise !== undefined && e.paid_amount_paise !== null) ? e.paid_amount_paise : amt;
        var bal = (e.balance_due_paise !== undefined && e.balance_due_paise !== null) ? e.balance_due_paise : 0;
        totalBilled += amt;
        totalPaid += paid;
        if (bal > 0) {
          totalDue += bal;
          dueCount += 1;
        }
      });
      var truncNote = list.length >= tableLimit('expenses-tbody') ? ' (latest ' + list.length + ')' : '';
      $('exp-kpis').innerHTML =
        '<div class="kpi-card"><div class="kpi-label">Total Billed</div><div class="kpi-value">' + money(totalBilled) + '</div><div class="kpi-sub">' + list.length + ' bill(s)' + truncNote + '</div></div>' +
        '<div class="kpi-card"><div class="kpi-label">Total Paid</div><div class="kpi-value" style="color:var(--ok);">' + money(totalPaid) + '</div><div class="kpi-sub">Installments paid so far</div></div>' +
        '<div class="kpi-card"><div class="kpi-label">Balance Due</div><div class="kpi-value" style="color:' + (totalDue > 0 ? 'var(--danger)' : 'var(--ok)') + ';">' + money(totalDue) + '</div><div class="kpi-sub">' + dueCount + ' unpaid/partial bill(s)</div></div>' +
        '<div class="kpi-card"><div class="kpi-label">Entries</div><div class="kpi-value">' + count(list.length) + '</div><div class="kpi-sub">Click Pay Due to log installment</div></div>';

      var tb = $('expenses-tbody');
      if (!list.length) {
        tb.innerHTML = '<tr><td colspan="9" class="text-center muted" style="padding:26px;">No shop expenses or bills recorded for this filter. Click <strong>+ Add Expense / Bill</strong> to start tracking.</td></tr>';
        return;
      }
      tb.innerHTML = list.map(function (e) {
        var amt = e.amount_paise || 0;
        var paid = (e.paid_amount_paise !== undefined && e.paid_amount_paise !== null) ? e.paid_amount_paise : amt;
        var bal = (e.balance_due_paise !== undefined && e.balance_due_paise !== null) ? e.balance_due_paise : 0;
        var status = e.status || (bal === 0 ? 'paid' : (paid > 0 ? 'partial' : 'unpaid'));
        var stBadge = status === 'paid'
          ? '<span class="badge badge-green">Paid</span>'
          : (status === 'partial' ? '<span class="badge badge-amber">Partial</span>' : '<span class="badge badge-red">Unpaid</span>');
        return (
          '<tr>' +
            '<td class="small mono" style="white-space:nowrap;">' + esc(e.expense_date) + '</td>' +
            '<td><span class="badge badge-gray">' + esc(e.category) + '</span></td>' +
            '<td><strong>' + esc(e.description) + '</strong>' + (e.vendor ? '<div class="small muted">' + esc(e.vendor) + '</div>' : '') + (e.notes ? '<div class="small muted">' + esc(e.notes) + '</div>' : '') + '</td>' +
            '<td>' + stBadge + '</td>' +
            '<td class="text-right tabular"><strong>' + money(amt) + '</strong></td>' +
            '<td class="text-right tabular">' + money(paid) + '</td>' +
            '<td class="text-right tabular" style="' + (bal > 0 ? 'color:var(--danger);font-weight:700;' : '') + '">' + money(bal) + '</td>' +
            '<td class="small mono" style="white-space:nowrap;">' + esc(e.due_date || '-') + '</td>' +
            '<td class="text-right" style="white-space:nowrap;">' +
              (bal > 0 ? '<button type="button" class="btn btn-sm btn-amber" data-pay-exp="' + e.id + '">Pay Due</button> ' : '') +
              '<button type="button" class="btn btn-sm" data-hist-exp="' + e.id + '">History</button> ' +
              '<button type="button" class="btn btn-sm" data-edit-exp="' + e.id + '">Edit</button> ' +
              '<button type="button" class="btn btn-sm" style="color:var(--danger);" data-del-exp="' + e.id + '">Delete</button>' +
            '</td>' +
          '</tr>'
        );
      }).join('');

      tb.querySelectorAll('[data-pay-exp]').forEach(function (b) {
        b.addEventListener('click', function () {
          var id = Number(b.getAttribute('data-pay-exp'));
          var row = list.filter(function (x) { return x.id === id; })[0];
          if (row) openExpensePaymentModal(row);
        });
      });
      tb.querySelectorAll('[data-hist-exp]').forEach(function (b) {
        b.addEventListener('click', function () {
          var id = Number(b.getAttribute('data-hist-exp'));
          var row = list.filter(function (x) { return x.id === id; })[0];
          if (row) openExpenseHistoryModal(row);
        });
      });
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
          var row = list.filter(function (x) { return x.id === id; })[0];
          confirmDialog('Delete expense "' + (row ? row.description : 'entry') + '"?', function () {
            b.disabled = true;
            api.deleteExpense(id).then(function () {
              loadExpensesView();
              toast('Expense deleted');
            }).catch(function (err) {
              b.disabled = false;
              showError(err);
            });
          }, { title: 'Delete Expense', okLabel: 'Delete' });
        });
      });
    }).catch(function (err) { showError(err); });
  }

  function openExpensePaymentModal(exp) {
    var bal = exp.balance_due_paise || 0;
    openModal(
      '<div class="modal-head"><h3>Pay Expense Installment</h3><button type="button" class="btn btn-ghost btn-sm" data-close-modal>' + ICONS.close + '</button></div>' +
      '<div class="modal-body">' +
        '<p class="small" style="margin-top:0;"><strong>' + esc(exp.description) + '</strong>' + (exp.vendor ? ' (' + esc(exp.vendor) + ')' : '') + '<br/>Total: ' + money(exp.amount_paise) + ' | Paid: ' + money(exp.paid_amount_paise) + ' | Remaining: <strong style="color:var(--danger);">' + money(bal) + '</strong></p>' +
        '<div class="form-grid">' +
          '<div class="field"><label for="epay-amt">Installment Amount (Rs.) *</label><input id="epay-amt" class="input tabular" type="number" step="any" min="0.01" max="' + (bal / 100).toFixed(2) + '" value="' + (bal / 100).toFixed(2) + '" /></div>' +
          '<div class="field"><label for="epay-method">Payment Method</label><select id="epay-method" class="select"><option value="cash">CASH</option><option value="upi">UPI</option><option value="card">CARD</option><option value="bank">BANK</option></select></div>' +
          '<div class="field"><label for="epay-date">Payment Date</label><input id="epay-date" class="input" type="date" value="' + esc(todayIso()) + '" /></div>' +
          '<div class="field"><label for="epay-notes">Notes (optional)</label><input id="epay-notes" class="input" placeholder="e.g. Receipt # / ref" /></div>' +
        '</div>' +
      '</div>' +
      '<div class="modal-foot">' +
        '<button type="button" class="btn" data-close-modal>Cancel</button>' +
        '<button type="button" class="btn btn-primary" id="btn-epay-save">Record Payment</button>' +
      '</div>'
    );
    setTimeout(function () { if ($('epay-amt')) { $('epay-amt').focus(); $('epay-amt').select(); } }, 40);
    $('btn-epay-save').addEventListener('click', function () {
      var amtP = Math.round(Number($('epay-amt').value || 0) * 100);
      if (!isFinite(amtP) || amtP <= 0) return toast('Enter a valid amount greater than zero', 'warn');
      if (amtP > bal) return toast('Amount exceeds remaining balance of ' + money(bal), 'warn');
      var btn = $('btn-epay-save');
      btn.disabled = true;
      api.recordExpensePayment({
        expense_id: exp.id,
        amount_paise: amtP,
        payment_method: $('epay-method').value,
        paid_at: $('epay-date').value || todayIso(),
        notes: $('epay-notes').value || ''
      }).then(function (updated) {
        closeModal();
        loadExpensesView();
        toast('Paid ' + money(amtP) + ' (remaining: ' + money(updated.balance_due_paise) + ')', 'ok');
      }).catch(function (err) {
        btn.disabled = false;
        showError(err);
      });
    });
  }

  function openExpenseHistoryModal(exp) {
    api.listExpensePayments(exp.id).then(function (pays) {
      var rowsHtml = (pays && pays.length)
        ? pays.map(function (p) {
            var pv = Boolean(p.voided_at);
            var act = (!pv && isAdmin())
              ? '<button type="button" class="btn btn-sm" style="color:var(--danger);" data-void-exppay="' + p.id + '">Void</button>'
              : (pv ? '<span class="badge badge-gray">Voided</span>' : '-');
            return '<tr style="' + (pv ? 'opacity:0.6;text-decoration:line-through;' : '') + '">' +
              '<td class="small mono">' + esc(p.paid_at) + '</td>' +
              '<td><span class="badge badge-blue">' + esc((p.payment_method || '').toUpperCase()) + '</span></td>' +
              '<td class="text-right tabular"><strong>' + money(p.amount_paise) + '</strong></td>' +
              '<td class="small">' + esc(pv ? (p.void_reason || p.notes || 'Voided') : (p.notes || '-')) + '</td>' +
              '<td class="small">' + esc(p.created_by || '-') + '</td>' +
              '<td class="text-right" style="text-decoration:none;">' + act + '</td></tr>';
          }).join('')
        : '<tr><td colspan="6" class="text-center muted" style="padding:16px;">No installment payments recorded yet.</td></tr>';
      openModal(
        '<div class="modal-head"><h3>Payment History</h3><button type="button" class="btn btn-ghost btn-sm" data-close-modal>' + ICONS.close + '</button></div>' +
        '<div class="modal-body">' +
          '<p class="small" style="margin-top:0;"><strong>' + esc(exp.description) + '</strong> | Total: ' + money(exp.amount_paise) + ' | Paid: ' + money(exp.paid_amount_paise) + ' | Balance Due: <strong style="color:' + ((exp.balance_due_paise || 0) > 0 ? 'var(--danger)' : 'var(--ok)') + ';">' + money(exp.balance_due_paise) + '</strong></p>' +
          '<div class="table-wrap"><table class="data-table"><thead><tr><th>Date</th><th>Method</th><th class="text-right">Amount</th><th>Notes</th><th>By</th><th class="text-right">Action</th></tr></thead><tbody>' + rowsHtml + '</tbody></table></div>' +
        '</div>' +
        '<div class="modal-foot"><button type="button" class="btn btn-primary" data-close-modal>Close</button></div>',
        'lg'
      );
      document.querySelectorAll('[data-void-exppay]').forEach(function (b) {
        b.addEventListener('click', function () {
          var payId = Number(b.getAttribute('data-void-exppay'));
          promptReasonModal(
            'Void Expense Payment',
            'This will reverse this expense payment entry and restore the balance due.',
            'Void Payment',
            function (reason, enable) {
              api.voidExpensePayment({ payment_id: payId, reason: reason }).then(function (updated) {
                loadExpensesView();
                toast('Expense payment voided', 'ok');
                openExpenseHistoryModal(updated);
              }).catch(function (err) {
                enable();
                showError(err);
              });
            }
          );
        });
      });
    }).catch(function (err) { showError(err); });
  }

  function openExpenseModal(exp) {
    var editing = Boolean(exp);
    var curCat = exp ? (exp.category || 'Miscellaneous') : 'Miscellaneous';
    var catOpts = EXPENSE_CATEGORIES.slice();
    if (catOpts.indexOf(curCat) === -1) catOpts.push(curCat);
    openModal(
      '<div class="modal-head"><h3>' + (editing ? 'Edit Expense / Bill' : 'Add Shop Expense / Bill') + '</h3><button type="button" class="btn btn-ghost btn-sm" data-close-modal>' + ICONS.close + '</button></div>' +
      '<div class="modal-body">' +
        '<div class="form-grid">' +
          '<div class="field"><label for="me-date">Bill Date *</label><input id="me-date" class="input" type="date" value="' + esc(exp ? exp.expense_date : todayIso()) + '" /></div>' +
          '<div class="field"><label for="me-cat">Category</label>' +
            '<select id="me-cat" class="select">' +
              catOpts.map(function (c) {
                return '<option value="' + esc(c) + '"' + (c === curCat ? ' selected' : '') + '>' + esc(c) + '</option>';
              }).join('') +
              '<option value="__new__">+ Custom Category...</option>' +
            '</select>' +
            '<input id="me-cat-new" class="input hidden" style="margin-top:6px;" placeholder="Enter custom category" />' +
          '</div>' +
          '<div class="field span-2"><label for="me-desc">Description *</label><input id="me-desc" class="input" value="' + esc(exp ? exp.description : '') + '" placeholder="e.g. Monthly shop electricity bill / Supplier invoice" /></div>' +
          '<div class="field"><label for="me-amt">Total Bill Amount (Rs.) *</label><input id="me-amt" class="input tabular" type="number" step="any" min="0.01" value="' + (exp ? (exp.amount_paise / 100).toFixed(2) : '') + '" placeholder="0.00" /></div>' +
          (!editing
            ? '<div class="field"><label for="me-init-paid">Paid Now (Rs., blank = full)</label><input id="me-init-paid" class="input tabular" type="number" step="any" min="0" placeholder="Leave blank if paid in full" /></div>'
            : '<div class="field"><label>Already Paid</label><div class="input tabular" style="background:var(--surface-alt);">' + money(exp.paid_amount_paise) + '</div></div>') +
          '<div class="field"><label for="me-method">Payment Method</label>' +
            '<select id="me-method" class="select">' +
              ['cash', 'upi', 'card', 'bank'].map(function (m) {
                return '<option value="' + m + '"' + ((exp ? exp.payment_method : 'cash') === m ? ' selected' : '') + '>' + m.toUpperCase() + '</option>';
              }).join('') +
            '</select>' +
          '</div>' +
          '<div class="field"><label for="me-due">Due Date (optional)</label><input id="me-due" class="input" type="date" value="' + esc(exp ? (exp.due_date || '') : '') + '" /></div>' +
          '<div class="field"><label for="me-vendor">Vendor / Paid To</label><input id="me-vendor" class="input" value="' + esc(exp ? exp.vendor : '') + '" placeholder="Optional supplier/payee name" /></div>' +
          '<div class="field"><label for="me-notes">Notes</label><input id="me-notes" class="input" value="' + esc(exp ? exp.notes : '') + '" placeholder="Bill #, installment terms..." /></div>' +
        '</div>' +
      '</div>' +
      '<div class="modal-foot">' +
        '<button type="button" class="btn" data-close-modal>Cancel</button>' +
        '<button type="button" class="btn btn-primary" id="me-save">Save Bill / Expense</button>' +
      '</div>'
    );
    $('me-cat').addEventListener('change', function () {
      var isNew = $('me-cat').value === '__new__';
      $('me-cat-new').classList.toggle('hidden', !isNew);
      if (isNew) $('me-cat-new').focus();
    });
    setTimeout(function () { if ($('me-desc')) $('me-desc').focus(); }, 40);
    $('me-save').addEventListener('click', function () {
      var desc = ($('me-desc').value || '').trim();
      if (!desc) {
        $('me-desc').focus();
        return toast('Please enter a description for the expense / bill', 'warn');
      }
      var selCat = $('me-cat').value;
      var category = selCat === '__new__' ? ($('me-cat-new').value || '').trim() : selCat;
      if (!category) return toast('Enter a category name', 'warn');
      var amtPaise = parsePaiseExact($('me-amt').value || '0');
      if (!isFinite(amtPaise) || amtPaise <= 0) return toast('Total bill amount must be greater than zero', 'warn');
      var initPaid = null;
      if (!editing && $('me-init-paid')) {
        var rawInit = String($('me-init-paid').value || '').trim();
        if (rawInit !== '') {
          initPaid = parsePaiseExact(rawInit);
          if (!isFinite(initPaid) || initPaid < 0 || initPaid > amtPaise) {
            return toast('Paid Now must be between 0 and total bill amount', 'warn');
          }
        }
      }
      var btn = $('me-save');
      btn.disabled = true;
      api.upsertExpense({
        id: exp ? exp.id : null,
        expense_date: $('me-date').value || todayIso(),
        category: category,
        description: $('me-desc').value,
        amount_paise: amtPaise,
        initial_paid_paise: initPaid,
        due_date: $('me-due').value || '',
        payment_method: $('me-method').value,
        vendor: $('me-vendor').value,
        notes: $('me-notes').value
      }).then(function () {
        closeModal();
        loadExpensesView();
        toast(editing ? 'Expense bill updated' : 'Expense bill saved', 'ok');
      }).catch(function (err) {
        btn.disabled = false;
        showError(err);
      });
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
    if ($('set-allow-neg-stock')) $('set-allow-neg-stock').checked = Boolean(s.allow_negative_stock);
    $('set-cash-disc').value = s.cashier_max_discount_percent == null ? 100 : s.cashier_max_discount_percent;
    $('set-cash-gst').checked = s.cashier_can_change_gst !== false;
    $('set-auto-lock').value = s.auto_lock_minutes || 0;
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
          var cat = cats.filter(function (x) { return x.id === id; })[0];
          confirmDialog('Delete category "' + (cat ? cat.name : '') + '"?', function () {
            b.disabled = true;
            api.deleteCategory(id).then(function () {
              if (cat && state.selectedCategory === cat.name) state.selectedCategory = 'All';
              loadCategoriesManage();
              loadCoreData();
              toast('Category deleted');
            }).catch(function (err) {
              b.disabled = false;
              showError(err);
            });
          }, { title: 'Delete Category', okLabel: 'Delete' });
        });
      });
    }).catch(function (err) { showError(err); });
  }

  function openCategoryModal(cat) {
    var editing = Boolean(cat);
    var oldName = cat ? cat.name : '';
    openModal(
      '<div class="modal-head"><h3>' + (editing ? 'Rename Category' : 'Add Category') + '</h3><button type="button" class="btn btn-ghost btn-sm" data-close-modal>' + ICONS.close + '</button></div>' +
      '<div class="modal-body">' +
        '<div class="field"><label for="mcat-name">Category Name *</label><input id="mcat-name" class="input" value="' + esc(oldName) + '" placeholder="e.g. Stationery" /></div>' +
        (editing ? '<p class="small muted" style="margin-top:8px;">Renaming will automatically update all ' + cat.product_count + ' product(s) in this category.</p>' : '') +
      '</div>' +
      '<div class="modal-foot">' +
        '<button type="button" class="btn" data-close-modal>Cancel</button>' +
        '<button type="button" class="btn btn-primary" id="mcat-save">' + (editing ? 'Rename Category' : 'Add Category') + '</button>' +
      '</div>'
    );
    setTimeout(function () { if ($('mcat-name')) $('mcat-name').focus(); }, 40);
    $('mcat-save').addEventListener('click', function () {
      var newName = ($('mcat-name').value || '').trim();
      var btn = $('mcat-save');
      btn.disabled = true;
      api.upsertCategory({
        id: cat ? cat.id : null,
        name: newName
      }).then(function (saved) {
        if (editing && state.selectedCategory === oldName && saved && saved.name) {
          state.selectedCategory = saved.name;
        }
        closeModal();
        loadCategoriesManage();
        loadCoreData();
        toast(editing ? 'Category renamed' : 'Category added', 'ok');
      }).catch(function (err) {
        btn.disabled = false;
        showError(err);
      });
    });
  }

  function applySettingsTabVisibility() {
    document.querySelectorAll('[data-set-tab]').forEach(function (x) {
      x.classList.toggle('active', x.getAttribute('data-set-tab') === state.setTab);
    });
    if ($('set-appearance-wrap')) $('set-appearance-wrap').classList.toggle('hidden', state.setTab !== 'appearance');
    $('set-account-wrap').classList.toggle('hidden', state.setTab !== 'account');
    if ($('set-feedback-wrap')) $('set-feedback-wrap').classList.toggle('hidden', state.setTab !== 'feedback');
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
        var isSelf = Boolean(state.user && state.user.id === u.id);
        return (
          '<tr>' +
            '<td class="mono"><strong>' + esc(u.username) + '</strong>' + (isSelf ? ' <span class="badge badge-gray">You</span>' : '') + '</td>' +
            '<td>' + esc(u.display_name) + '</td>' +
            '<td><span class="badge ' + roleBadgeClass(u.role) + '">' + esc(roleDisplayLabel(u.role)) + '</span></td>' +
            '<td class="small">' + esc(u.font_size || 'normal') + '</td>' +
            '<td><span class="badge ' + (u.active ? 'badge-green' : 'badge-red') + '">' + (u.active ? 'Active' : 'Disabled') + '</span></td>' +
            '<td class="small">' + esc(u.created_at) + '</td>' +
            '<td class="text-right" style="white-space:nowrap;">' +
              '<button type="button" class="btn btn-sm" data-edit-user="' + u.id + '">Edit</button>' +
              (!isSelf ? ' <button type="button" class="btn btn-sm" style="color:var(--danger);" data-del-user="' + u.id + '" data-del-uname="' + esc(u.username) + '">Delete</button>' : '') +
            '</td>' +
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
      $('users-tbody').querySelectorAll('[data-del-user]').forEach(function (b) {
        b.addEventListener('click', function () {
          var id = Number(b.getAttribute('data-del-user'));
          var uname = b.getAttribute('data-del-uname') || 'user';
          openModal(
            '<div class="modal-head"><h3>Delete User</h3><button type="button" class="btn btn-ghost btn-sm" data-close-modal>' + ICONS.close + '</button></div>' +
            '<div class="modal-body"><p class="small">Permanently delete user <strong class="mono">' + esc(uname) + '</strong>? Historical invoices and activity logs will keep the recorded username snapshot.</p></div>' +
            '<div class="modal-foot">' +
              '<button type="button" class="btn" data-close-modal>Cancel</button>' +
              '<button type="button" class="btn btn-danger" id="btn-confirm-del-user">Delete User</button>' +
            '</div>'
          );
          $('btn-confirm-del-user').addEventListener('click', function () {
            var cBtn = $('btn-confirm-del-user');
            cBtn.disabled = true;
            api.deleteUser(id).then(function () {
              closeModal();
              loadUsers();
              toast('User "' + uname + '" deleted', 'ok');
            }).catch(function (err) {
              cBtn.disabled = false;
              showError(err);
            });
          });
        });
      });
    }).catch(function (err) { showError(err); });
  }

  function openUserModal(u) {
    var editing = Boolean(u);
    var fs = (u && u.font_size) ? u.font_size : 'normal';
    openModal(
      '<div class="modal-head"><h3>' + (editing ? 'Edit User' : 'Add User') + '</h3><button type="button" class="btn btn-ghost btn-sm" data-close-modal>' + ICONS.close + '</button></div>' +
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
      var btn = $('mu-save');
      btn.disabled = true;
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
          state.user.display_name = saved.display_name;
          state.user.role = saved.role;
          state.user.font_size = saved.font_size;
          if ($('nav-user-name')) $('nav-user-name').textContent = saved.display_name;
          if ($('nav-user-role')) $('nav-user-role').textContent = roleDisplayLabel(saved.role);
          if ($('topbar-role-pill')) {
            $('topbar-role-pill').textContent = roleDisplayLabel(saved.role);
            $('topbar-role-pill').className = 'badge ' + roleBadgeClass(saved.role);
          }
          applyFontSize(saved.font_size);
        }
        closeModal();
        loadUsers();
        toast(editing ? 'User updated' : 'User created', 'ok');
      }).catch(function (err) {
        btn.disabled = false;
        showError(err);
      });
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
      $('backup-pw-badge').textContent = cfg.has_password ? 'Set' : 'Not set';
      $('backup-pw-badge').className = 'badge ' + (cfg.has_password ? 'badge-green' : 'badge-amber');
      $('backup-pw-note').textContent = cfg.has_password
        ? 'Backups open on another computer with this password. A new password applies to backups made from now on; older ones keep the old password.'
        : 'Without it, backups open only on this computer and this Windows user. If the computer breaks, they cannot be opened. Set a password, write it down, and keep a copy of the backups on a USB drive.';
      $('btn-backup-pw').textContent = cfg.has_password ? 'Change Backup Password' : 'Set Backup Password';
    }).catch(function (err) { showError(err); });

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
            '<div class="modal-head"><h3>Delete Backup</h3><button type="button" class="btn btn-ghost btn-sm" data-close-modal>' + ICONS.close + '</button></div>' +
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
            }).catch(function (err) { showError(err); });
          });
        });
      });
    }).catch(function (err) { showError(err); });
  }

  function openRestoreModal(filename) {
    if (!isSuperAdmin()) return;
    openModal(
      '<div class="modal-head"><h3>Restore Database Backup</h3><button type="button" class="btn btn-ghost btn-sm" data-close-modal>' + ICONS.close + '</button></div>' +
      '<div class="modal-body">' +
        '<p class="small" style="margin-top:0;">Restore live database from <strong class="mono">' + esc(filename) + '</strong>.</p>' +
        '<p class="small muted">The backup is decrypted and integrity-checked first. An automatic <strong>pre-restore safety backup</strong> of your current database is saved before swapping.</p>' +
        '<div class="field">' +
          '<label for="rst-password">Super Admin Password *</label>' +
          '<input id="rst-password" class="input" type="password" autocomplete="off" data-lpignore="true" placeholder="Enter your Super Admin password to restore" />' +
        '</div>' +
        '<div class="field" style="margin-top:10px;">' +
          '<label for="rst-backup-pw">Backup Password (only if the backup is from another computer)</label>' +
          '<input id="rst-backup-pw" class="input" type="password" autocomplete="off" data-lpignore="true" />' +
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
      api.restoreBackup(filename, pw, $('rst-backup-pw').value).then(function (res) {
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
        showError(err, 'Restore failed');
      });
    });
  }

  function loadFeedbackView() {
    if ($('fb-subtitle')) {
      $('fb-subtitle').textContent = isSuperAdmin()
        ? 'Review bug reports and feedback submitted by all users, or submit a new note. New ones are also emailed to the developer, so leave out customer details.'
        : 'Report a problem or share an idea. It is saved here and also emailed to the developer, so leave out customer details.';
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
              .catch(function (err) { showError(err); });
          });
        });
        tb.querySelectorAll('[data-fb-del]').forEach(function (b) {
          b.addEventListener('click', function () {
            confirmDialog('Delete this feedback report?', function () {
              b.disabled = true;
              api.deleteFeedback(Number(b.getAttribute('data-fb-del')))
                .then(function () { loadFeedbackView(); toast('Report deleted', 'ok'); })
                .catch(function (err) { b.disabled = false; showError(err); });
            }, { title: 'Delete Feedback', okLabel: 'Delete' });
          });
        });
      }
    }).catch(function (err) { showError(err); });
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
        '<span class="logs-stat">' + count(filtered.length) + ' shown / ' + count(parsed.length) + ' loaded</span>' +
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
    }).catch(function (err) { showError(err); });
  }

  function applyLogsSubTabVisibility() {
    var tab = state.logsTab || 'system';
    document.querySelectorAll('[data-logs-tab]').forEach(function (b) {
      b.classList.toggle('active', b.getAttribute('data-logs-tab') === tab);
    });
    if ($('logs-system-pane')) $('logs-system-pane').classList.toggle('hidden', tab !== 'system');
    if ($('logs-activity-pane')) $('logs-activity-pane').classList.toggle('hidden', tab !== 'activity');
    if ($('logs-errors-pane')) $('logs-errors-pane').classList.toggle('hidden', tab !== 'errors');
  }

  function loadLogsSubTab() {
    if (!isSuperAdmin()) return;
    applyLogsSubTabVisibility();
    if (state.logsTab === 'activity') loadActivityLogsView();
    else if (state.logsTab === 'errors') loadErrorReportsView();
    else loadLogsView();
  }

  function loadActivityLogsView() {
    if (!isSuperAdmin()) return;
    var uSel = $('act-user-filter');
    var curUser = uSel ? uSel.value : 'all';
    api.listActivityUsers().then(function (users) {
      if (uSel) {
        uSel.innerHTML = '<option value="all">All Users</option>' +
          (users || []).map(function (u) {
            return '<option value="' + esc(u) + '"' + (u === curUser ? ' selected' : '') + '>' + esc(u) + '</option>';
          }).join('');
      }
    }).catch(function () {});

    api.listActivityLogs({
      username: curUser && curUser !== 'all' ? curUser : '',
      action: $('act-action-filter') && $('act-action-filter').value !== 'all' ? $('act-action-filter').value : '',
      from: $('act-from') ? $('act-from').value : '',
      to: $('act-to') ? $('act-to').value : '',
      limit: tableLimit('activity-tbody')
    }).then(function (rows) {
      var tb = $('activity-tbody');
      if (!tb) return;
      if (!rows || !rows.length) {
        tb.innerHTML = '<tr><td colspan="6" class="text-center muted" style="padding:20px;">No user activity logs match this filter.</td></tr>';
        return;
      }
      tb.innerHTML = rows.map(function (r) {
        return (
          '<tr>' +
            '<td class="small mono" style="white-space:nowrap;">' + esc(r.created_at) + '</td>' +
            '<td class="mono"><strong>' + esc(r.username || '-') + '</strong></td>' +
            '<td><span class="badge ' + roleBadgeClass(r.role) + '">' + esc(roleDisplayLabel(r.role)) + '</span></td>' +
            '<td><span class="badge badge-blue">' + esc(r.action) + '</span></td>' +
            '<td class="small mono">' + esc((r.entity_type ? r.entity_type + ' ' : '') + (r.entity_id || '')) + '</td>' +
            '<td class="small">' + esc(r.details || '') + '</td>' +
          '</tr>'
        );
      }).join('');
    }).catch(function (err) { showError(err); });
  }

  function loadErrorReportsView() {
    if (!isSuperAdmin()) return;
    api.listErrorReports().then(function (res) {
      var reports = (res && res.reports) || [];
      if ($('err-meta')) {
        $('err-meta').textContent = (res && res.can_send)
          ? 'Reports are mailed to the developer when the PC is online. Crash reports wait until you press Send.'
          : 'This version cannot send reports. They are kept here.';
      }
      var tb = $('errors-tbody');
      if (!tb) return;
      if (!reports.length) {
        tb.innerHTML = '<tr><td colspan="7" class="text-center muted" style="padding:20px;">No unhandled exceptions captured.</td></tr>';
        return;
      }
      tb.innerHTML = reports.map(function (r) {
        var cls = r.status === 'sent' ? 'badge-green' : (r.status === 'manual' ? 'badge-blue' : 'badge-amber');
        return (
          '<tr>' +
            '<td class="small mono" style="white-space:nowrap;">' + esc(r.created_at) + '</td>' +
            '<td><span class="badge badge-gray">' + esc(r.source || 'frontend') + '</span></td>' +
            '<td><strong>' + esc(r.title) + '</strong><div class="small muted">' + esc(r.exception_msg) + '</div>' +
              (r.last_error ? '<div class="small" style="color:var(--danger);margin-top:2px;">' + esc(r.last_error) + '</div>' : '') + '</td>' +
            '<td class="small">' + esc(r.created_by || '-') + '</td>' +
            '<td><span class="badge ' + cls + '">' + esc((r.status || 'pending').toUpperCase()) + '</span></td>' +
            '<td class="small tabular">' + (r.attempts || 0) + '</td>' +
            '<td class="text-right" style="white-space:nowrap;">' +
              (r.status !== 'sent' ? '<button type="button" class="btn btn-sm btn-primary" data-err-retry="' + r.id + '">Send</button> ' : '') +
              '<button type="button" class="btn btn-ghost btn-sm" data-err-del="' + r.id + '">Delete</button>' +
            '</td>' +
          '</tr>'
        );
      }).join('');
      tb.querySelectorAll('[data-err-retry]').forEach(function (b) {
        b.addEventListener('click', function () {
          b.disabled = true;
          api.retryErrorReport(Number(b.getAttribute('data-err-retry'))).then(function (u) {
            loadErrorReportsView();
            if (u.status === 'sent') toast('Report sent', 'ok');
            else toast('Not sent yet: ' + (u.last_error || 'no connection'), 'warn');
          }).catch(function (err) { b.disabled = false; showError(err); });
        });
      });
      tb.querySelectorAll('[data-err-del]').forEach(function (b) {
        b.addEventListener('click', function () {
          confirmDialog('Delete this captured error report?', function () {
            api.deleteErrorReport(Number(b.getAttribute('data-err-del'))).then(function () {
              loadErrorReportsView();
              toast('Error report deleted');
            }).catch(function (err) { showError(err); });
          }, { title: 'Delete Error Report', okLabel: 'Delete' });
        });
      });
    }).catch(function (err) { showError(err); });
  }

  // ---------------------------------------------------------------------------
  // Error handling
  // ---------------------------------------------------------------------------

  var recentCrashes = {};
  var connectionTimer = null;

  // Show any failure caught by a .catch(). Expected errors show their own message;
  // programming errors are never shown raw to the user.
  function showError(err, fallback) {
    if (err && err.isApi) {
      if (err.status === 401 && !state.user) return; // the sign-in screen already explains it
      if (err.network) showConnectionProblem();
      toast(err.message || fallback || 'Something went wrong', 'err');
      return;
    }
    if (err instanceof TypeError || err instanceof ReferenceError || err instanceof RangeError || err instanceof SyntaxError) {
      if (window.console && console.error) console.error(err);
      handleCrash(err.message, err.stack);
      return;
    }
    toast((err && err.message) || fallback || 'Something went wrong', 'err');
  }

  // A bug in the app itself. Never touches the open window, so a bill or payment in
  // progress survives. The same fault is announced at most once a minute.
  function handleCrash(message, stack) {
    if (state.updateInstalling) return;
    var msg = String(message || 'Unknown error');
    var now = Date.now();
    if (recentCrashes[msg] && now - recentCrashes[msg] < 60000) return;
    recentCrashes[msg] = now;
    toast(
      'Something went wrong, but you can keep working. If this screen looks wrong, open it again.',
      'err',
      state.user ? { label: 'Report', onClick: function () { openErrorReportDialog(msg, String(stack || '')); } } : null
    );
  }

  function openErrorReportDialog(msg, stack) {
    if ($('error-report-overlay') || !state.user) return;
    var title = msg.slice(0, 160);
    var sysInfo = 'UserAgent: ' + (navigator.userAgent || 'unknown') +
      '\nView: ' + (state.activeView || 'unknown') +
      '\nApp Version: v' + (state.appVersion || '3.0.1') +
      '\nEdition: ' + (state.appEdition || 'retail') + ' (' + (state.appArch || 'x64') + ')';
    var ov = document.createElement('div');
    ov.id = 'error-report-overlay';
    ov.className = 'modal-backdrop error-report-overlay';
    ov.innerHTML =
      '<div class="modal" role="dialog" aria-modal="true" aria-labelledby="ue-heading">' +
        '<div class="modal-head"><h3 id="ue-heading">Report a Problem</h3><button type="button" class="btn btn-ghost btn-sm" id="btn-ue-close" aria-label="Close">' + ICONS.close + '</button></div>' +
        '<div class="modal-body">' +
          '<p class="small" style="margin-top:0;">Send this error to the developer by email, with system information and recent app logs? If you are offline, it is saved and sent later.</p>' +
          '<div class="field" style="margin-bottom:8px;"><label for="ue-title">Summary</label><input id="ue-title" class="input" value="' + esc(title) + '" /></div>' +
          '<div class="field" style="margin-bottom:8px;"><label>Error Details</label><pre class="err-detail-pre">' + esc(msg + (stack ? '\n\n' + stack : '')) + '</pre></div>' +
          '<div class="small muted">Staff usernames, Windows usernames and home folder paths are removed before sending.</div>' +
        '</div>' +
        '<div class="modal-foot">' +
          '<button type="button" class="btn" id="btn-ue-dismiss">Don\'t Send</button>' +
          '<button type="button" class="btn btn-primary" id="btn-ue-send">Send Report</button>' +
        '</div>' +
      '</div>';
    var returnFocus = document.activeElement;
    document.body.appendChild(ov);
    syncInert();
    function close() {
      document.removeEventListener('keydown', onKey, true);
      if (ov.parentNode) {
        ui.closeList(false);
        ui.ghost(ov);
        ov.parentNode.removeChild(ov);
      }
      syncInert();
      restoreFocus(returnFocus);
    }
    function onKey(e) {
      if (e.key === 'Escape') { e.preventDefault(); e.stopImmediatePropagation(); close(); }
    }
    document.addEventListener('keydown', onKey, true);
    $('btn-ue-close').addEventListener('click', close);
    $('btn-ue-dismiss').addEventListener('click', close);
    $('btn-ue-send').addEventListener('click', function () {
      var btn = $('btn-ue-send');
      btn.disabled = true;
      btn.textContent = 'Sending...';
      api.submitErrorReport({
        title: $('ue-title').value || title,
        exception_msg: msg,
        stack_or_context: stack,
        source: 'frontend',
        system_info: sysInfo,
        log_excerpt: '',
        submit_now: true
      }).then(function (rep) {
        close();
        if (rep.status === 'sent') {
          toast('Report sent. Thank you!', 'ok');
        } else {
          toast('Report saved. It will be sent when possible.', 'warn');
        }
      }).catch(function (err) {
        btn.disabled = false;
        btn.textContent = 'Send Report';
        toast((err && err.message) || 'Could not save the report', 'err');
      });
    });
    $('btn-ue-send').focus();
  }

  // Banner shown while the billing server cannot be reached. Checks until it is back.
  function showConnectionProblem() {
    if (state.updateInstalling || connectionTimer) return;
    var bar = document.createElement('div');
    bar.id = 'connection-banner';
    bar.className = 'connection-banner';
    bar.setAttribute('role', 'alert');
    bar.textContent = 'Billing server is not responding. Keep this window open - reconnecting...';
    document.body.insertBefore(bar, document.body.firstChild);

    function check() {
      if (state.updateInstalling) return done();
      api.health().then(function () {
        done();
        toast('Connected again', 'ok');
        if (!state.user) startApp();
        else if (state.cart.length) refreshCartQuote();
        else loadCoreData();
      }).catch(function (err) {
        if (err && err.status === 403) {
          // The server restarted with a new app key, so this window can no longer sign in to it.
          bar.textContent = 'Tilvo Smart Bills was restarted. Close this window and open the app again.';
        }
        connectionTimer = setTimeout(check, 3000);
      });
    }
    function done() {
      connectionTimer = null;
      if (bar.parentNode) bar.parentNode.removeChild(bar);
    }
    connectionTimer = setTimeout(check, 2000);
  }

  // ---------------------------------------------------------------------------
  // Auto-lock (Store Settings). Locking ends the session on the server, so the page
  // holds nothing that works without the password. The screen underneath is kept.
  // ---------------------------------------------------------------------------

  var LAST_ACTIVE_KEY = 'tilvosmartbills_last_active';
  var lastActive = 0;

  // Shared between tabs, and written at most every 5 seconds.
  function markActive() {
    var now = Date.now();
    if (now - lastActive < 5000 && now >= lastActive) return;
    lastActive = now;
    storageSet(LAST_ACTIVE_KEY, String(now));
  }

  function isLocked() {
    return $('lock-screen').open;
  }

  function lockIfIdle() {
    var minutes = state.user && state.settings ? Number(state.settings.auto_lock_minutes) || 0 : 0;
    if (!minutes || isLocked() || state.updateInstalling) return;
    var since = Number(storageGet(LAST_ACTIVE_KEY)) || lastActive;
    if (!since) return markActive();
    if (Date.now() - since < minutes * 60000) return;
    $('lock-user').textContent = state.user.display_name;
    $('lock-password').value = '';
    $('lock-error').classList.add('hidden');
    $('lock-screen').showModal();
    $('lock-password').focus();
    api.logout().catch(function () {});
    api.setToken('');
  }

  function bindLockScreen() {
    ['pointerdown', 'pointermove', 'keydown', 'wheel'].forEach(function (name) {
      window.addEventListener(name, function () { if (state.user && !isLocked()) markActive(); }, { capture: true, passive: true });
    });
    setInterval(lockIfIdle, 5000);
    // Shortcuts and the barcode scanner must not reach the screen underneath.
    window.addEventListener('keydown', function (e) {
      if (!isLocked()) return;
      e.stopImmediatePropagation();
      if (e.key === 'Escape' || /^F\d+$/.test(e.key)) e.preventDefault();
    }, true);
    $('lock-screen').addEventListener('cancel', function (e) { e.preventDefault(); });

    $('lock-form').addEventListener('submit', function (e) {
      e.preventDefault();
      var btn = $('lock-submit');
      setBusy(btn, true);
      api.login(state.user.username, $('lock-password').value).then(function (res) {
        api.setToken(res.token);
        lastActive = 0;
        markActive();
        state.settings = res.settings;
        $('lock-screen').close();
        loadCoreData();
      }).catch(function (err) {
        $('lock-error').textContent = err.message || 'Could not unlock';
        $('lock-error').classList.remove('hidden');
        $('lock-password').select();
      }).finally(function () {
        $('lock-password').value = '';
        setBusy(btn, false);
      });
    });
    $('btn-lock-switch').addEventListener('click', function () {
      $('lock-screen').close();
      api.onSessionExpired();
    });
  }

  // The session ended while someone was working: sign in again, keeping the open bill.
  api.onSessionExpired = function () {
    if (!state.user) return;
    state.expiredUserId = state.user.id;
    state.expiredTaxInclusive = state.taxInclusive;
    closeModal();
    showLogin();
    $('login-error').textContent = state.cart.length
      ? 'Your session has ended. Sign in again to continue - your open bill is kept.'
      : 'Your session has ended. Please sign in again.';
    $('login-error').classList.remove('hidden');
  };

  // ---------------------------------------------------------------------------
  // Event Binding
  // ---------------------------------------------------------------------------

  function bindEvents() {
    setupTables();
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
      var btn = $('setup-submit');
      setBusy(btn, true);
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
        admin_password: pw1,
        backup_password: $('su-backup-pass').value
      }).then(function (res) {
        $('su-backup-pass').value = '';
        api.setToken(res.token);
        markActive();
        enterApp(res.user, res.settings, res.db_path, res.demo_mode, res);
        toast('Store initialized! Add products in Inventory to start billing.', 'ok');
      }).catch(function (err) {
        errEl.textContent = err.message || 'Initial setup failed';
        errEl.classList.remove('hidden');
      }).finally(function () {
        setBusy(btn, false);
      });
    });

    $('btn-setup-restore').classList.toggle('hidden', api.mode() === 'tauri');
    $('btn-setup-restore').addEventListener('click', function () { showRestoreForm(true); });
    $('btn-restore-back').addEventListener('click', function () { showRestoreForm(false); });
    $('restore-form').addEventListener('submit', function (e) {
      e.preventDefault();
      var errEl = $('restore-error');
      errEl.classList.add('hidden');
      var btn = $('restore-submit');
      setBusy(btn, true);
      api.restoreAtSetup($('rs-file').files[0], $('rs-pass').value).then(function () {
        $('restore-form').reset();
        showRestoreForm(false);
        showLogin();
        toast('Your shop is back. Sign in with your usual username and password.', 'ok');
      }).catch(function (err) {
        errEl.textContent = err.message || 'Restore failed';
        errEl.classList.remove('hidden');
      }).finally(function () {
        setBusy(btn, false);
      });
    });

    $('my-password-form').addEventListener('submit', function (e) {
      e.preventDefault();
      if ($('my-pw-new').value !== $('my-pw-new2').value) return toast('The new passwords do not match', 'warn');
      var btn = $('btn-my-password');
      setBusy(btn, true);
      api.changeMyPassword($('my-pw-old').value, $('my-pw-new').value).then(function () {
        $('my-password-form').reset();
        toast('Password changed', 'ok');
      }).catch(function (err) {
        showError(err);
      }).finally(function () {
        setBusy(btn, false);
      });
    });

    bindLockScreen();

    $('login-form').addEventListener('submit', function (e) {
      e.preventDefault();
      var errEl = $('login-error');
      errEl.classList.add('hidden');
      var btn = $('login-submit');
      setBusy(btn, true);
      api.login($('login-username').value, $('login-password').value).then(function (res) {
        api.setToken(res.token);
        markActive();
        enterApp(res.user, res.settings, res.db_path, res.demo_mode, res);
      }).catch(function (err) {
        errEl.textContent = err.message || 'Sign in failed';
        errEl.classList.remove('hidden');
      }).finally(function () {
        setBusy(btn, false);
      });
    });

    $('btn-logout').addEventListener('click', function () {
      if (state.updatePollTimer) {
        clearTimeout(state.updatePollTimer);
        state.updatePollTimer = null;
      }
      if (state.updateBootPollTimer) {
        clearTimeout(state.updateBootPollTimer);
        state.updateBootPollTimer = null;
      }
      if (state.updateInstallPollTimer) {
        clearTimeout(state.updateInstallPollTimer);
        state.updateInstallPollTimer = null;
      }
      state.updateInstalling = false;
      // Sign out on this screen even if the server cannot be told.
      api.logout().catch(function () {}).then(function () {
        closeModal();
        state.dbPath = '';
        state.settings = null;
        state.allProducts = [];
        state.products = [];
        state.categories = [];
        state.customers = [];
        state.heldBills = [];
        state.selectedCategory = 'All';
        state.setTab = 'store';
        state.invTab = 'all';
        state.salesTab = 'invoices';
        state.repTab = 'summary';
        state.activeShift = null;
        state.logsTab = 'system';
        if ($('badge-ref-reqs')) {
          $('badge-ref-reqs').textContent = '0';
          $('badge-ref-reqs').classList.add('hidden');
        }
        if ($('btn-topbar-shift')) {
          $('btn-topbar-shift').textContent = 'Shift';
          $('btn-topbar-shift').className = 'btn btn-sm';
        }
        state.invoiceDate = null;
        state.selectedCustomerId = null;
        state.currentCustomerDetail = null;
        state.selectedSupplierId = null;
        state.sdTab = 'products';
        state.currentSupplierDetail = null;
        state.lastLogsText = '';
        state.updateStatus = null;
        state.quoteSeq += 1;
        if ($('active-db-path')) $('active-db-path').textContent = '-';
        if ($('print-zone')) $('print-zone').innerHTML = '';
        ['logs-viewer', 'logs-summary', 'backup-result', 'rep-kpis', 'exp-kpis', 'cust-kpis', 'cd-kpis', 'sup-kpis', 'sd-kpis', 'po-kpis', 'rep-pay-bar', 'rep-pay-legend', 'pos-categories', 'pos-product-grid', 'dayend-preview-body'].forEach(function (id) {
          if ($(id)) $(id).innerHTML = '';
        });
        ['backups-tbody', 'users-tbody', 'expenses-tbody', 'invoices-tbody', 'refund-requests-tbody', 'feedback-tbody', 'inventory-tbody', 'purchases-tbody', 'movements-tbody', 'customers-tbody', 'cd-sales-tbody', 'cd-payments-tbody', 'suppliers-page-tbody', 'sd-products-tbody', 'sd-bills-tbody', 'sd-payments-tbody', 'categories-tbody', 'rep-slabs-tbody', 'rep-hsn-tbody', 'rep-top-tbody', 'dayend-history-tbody', 'rep-shifts-tbody', 'activity-tbody', 'errors-tbody'].forEach(function (id) {
          if ($(id)) $(id).innerHTML = '';
        });
        ['pos-search', 'inv-search', 'prod-search', 'cust-search', 'sup-page-search', 'exp-search', 'fb-title', 'fb-desc', 'logs-filter', 'backup-dir', 'err-issue-token'].forEach(function (id) {
          if ($(id)) $(id).value = '';
        });
        if ($('cart-customer')) $('cart-customer').innerHTML = '<option value="">Walk-in Customer (Intra-State)</option>';
        if ($('prod-cat-filter')) $('prod-cat-filter').innerHTML = '<option value="">All Categories</option>';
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
    // Sidebar nav
    document.querySelectorAll('.nav-btn').forEach(function (btn) {
      btn.addEventListener('click', function () { switchView(btn.getAttribute('data-view')); });
    });

    // Modal backdrop close (blocked during active update install)
    $('modal-root').addEventListener('click', function (e) {
      var onBackdrop = e.target === $('modal-root');
      if (onBackdrop || (e.target && e.target.closest && e.target.closest('[data-close-modal]'))) {
        if (state.updateInstalling) return;
        if (onBackdrop && modalDirty) {
          toast('You have unsaved changes. Use Cancel or X to close.', 'warn');
          return;
        }
        closeModal();
      }
    });

    // Track unsaved input. Capture phase, so a button that opens another dialog resets it after this.
    function markModalDirty() { modalDirty = true; }
    $('modal-root').addEventListener('input', markModalDirty, true);
    $('modal-root').addEventListener('change', markModalDirty, true);
    $('modal-root').addEventListener('click', function (e) {
      // Buttons can edit a form too (presets, added rows), but not in a view-only dialog.
      if (e.target.closest('button') && $('modal-root').querySelector('input, select, textarea')) markModalDirty();
    }, true);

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
          if (!list.length) {
            e.preventDefault();
            toast(
              'No product for this code: ' + $('pos-search').value.trim() +
                (state.selectedCategory !== 'All' ? ' (searched in ' + state.selectedCategory + ')' : ''),
              'warn'
            );
            $('pos-search').select();
          }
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
      ui.enter($('pos-product-grid'));
    });

    // Product grid add click
    $('pos-product-grid').addEventListener('click', function (e) {
      if (e.target.closest('[data-retry-load]')) {
        showGridLoading();
        loadCoreData();
        return;
      }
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
      var wt = e.target.closest('[data-qwt]');
      var del = e.target.closest('[data-qdel]');
      if (wt) {
        openWeightModal(Number(wt.getAttribute('data-qwt')));
      } else if (dec) {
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
        if (v > 0 && isFinite(v)) {
          if (!allowNegativeStock() && v > avail + 1e-6) {
            toast('Only ' + printer.fmtQty(avail) + ' ' + line.product.unit + ' of ' + line.product.name + ' in stock', 'warn');
            if (avail > 0) line.qty = avail;
            e.target.value = boxQty(line.qty);
          } else {
            line.qty = Math.round(v * 1000) / 1000;
          }
        } else {
          e.target.value = boxQty(line.qty);
        }
        setTimeout(refreshCartQuote, 0);
      } else if (e.target.hasAttribute('data-ldisc')) {
        var j = Number(e.target.getAttribute('data-ldisc'));
        var dLine = state.cart[j];
        var gross = dLine ? Math.max(0, Math.round(dLine.product.price_paise * dLine.qty)) : 0;
        var dVal = Math.max(0, Math.round(Number(e.target.value || 0) * 100));
        if (!isFinite(dVal)) dVal = 0;
        if (dVal > gross) {
          dVal = gross;
          toast('Line discount cannot exceed item total', 'warn');
        }
        dLine.line_discount_paise = dVal;
        e.target.value = (dVal / 100).toString();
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
        } else {
          state.supplyType = 'intra';
        }
      } else {
        state.supplyType = 'intra';
      }
      updateToggleButtons();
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
    if ($('toggle-no-gst')) {
      $('toggle-no-gst').addEventListener('click', function () {
        state.noGst = !state.noGst; updateToggleButtons(); refreshCartQuote();
      });
    }

    // Bill discount
    $('cart-round').addEventListener('change', function () {
      state.roundOff = $('cart-round').checked;
      refreshCartQuote();
    });
    $('cart-disc-type').addEventListener('change', function () {
      var prevType = state.discountType;
      state.discountType = $('cart-disc-type').value;
      $('cart-disc-value').disabled = state.discountType === 'none';
      if (state.discountType === 'none' || (prevType !== state.discountType && state.discountValue > 0)) {
        state.discountValue = 0;
        $('cart-disc-value').value = '0';
      }
      refreshCartQuote();
    });
    $('cart-disc-value').addEventListener('input', function () {
      var raw = Number($('cart-disc-value').value || 0);
      var clamped = (!isFinite(raw) || raw < 0) ? 0 : raw;
      if (state.discountType === 'percent' && clamped > 100) clamped = 100;
      if (clamped !== raw) $('cart-disc-value').value = String(clamped);
      state.discountValue = clamped;
      refreshCartQuote();
    });

    $('btn-cart-clear').addEventListener('click', function () {
      if (!state.cart.length && !state.editingSaleId) {
        clearCart(false);
        return;
      }
      confirmDialog(
        state.editingSaleId
          ? 'Discard unsaved edits to invoice ' + state.editingInvoiceNo + '?'
          : 'Remove all ' + state.cart.length + ' item(s) from this bill?',
        function () {
          clearCart(false);
          $('pos-search').focus();
        },
        { title: 'Clear Bill', okLabel: 'Clear Bill', focusCancel: true }
      );
    });
    $('btn-cart-hold').addEventListener('click', openHoldModal);
    $('btn-cart-add-cust').addEventListener('click', function () {
      openCustomerModal(null, function (saved) {
        api.listCustomers('').then(function (list) {
          state.customers = list || [];
          state.cartCustomerId = saved.id;
          renderCustomerDropdown();
          if (saved.state_code && state.settings && state.settings.state_code) {
            state.supplyType = saved.state_code === state.settings.state_code ? 'intra' : 'inter';
          } else {
            state.supplyType = 'intra';
          }
          updateToggleButtons();
          refreshCartQuote();
        }).catch(function () {});
      });
    });
    $('btn-cart-pay').addEventListener('click', function () {
      if (!state.cart.length) return;
      syncPendingCartInputs();
      refreshCartQuote().then(function (q) {
        if (q) openCheckoutModal();
      });
    });

    // Invoices & Staff Refund Requests
    if ($('btn-topbar-shift')) {
      $('btn-topbar-shift').addEventListener('click', openShiftModal);
    }
    document.querySelectorAll('[data-sales-tab]').forEach(function (t) {
      t.addEventListener('click', function () {
        state.salesTab = t.getAttribute('data-sales-tab') || 'invoices';
        renderSalesSubTabs();
        if (state.salesTab === 'refund-requests') loadRefundRequestsView();
        else loadInvoices();
      });
    });
    if ($('ref-req-status-filter')) {
      $('ref-req-status-filter').addEventListener('change', loadRefundRequestsView);
    }
    $('btn-inv-filter').addEventListener('click', loadInvoices);
    $('inv-search').addEventListener('keydown', function (e) { if (e.key === 'Enter') loadInvoices(); });
    $('btn-inv-csv').addEventListener('click', function () {
      var f = $('inv-from').value;
      var t = $('inv-to').value;
      if (!checkDateRange(f, t)) return;
      api.exportSalesCsv(f, t).then(function (csv) {
        downloadCsv('tilvosmartbills_sales.csv', csv);
        toast('Sales CSV downloaded', 'ok');
      }).catch(function (err) { showError(err); });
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
    $('btn-prod-add').addEventListener('click', function () { openNewStockPurchaseModal(null); });
    $('btn-prod-import').addEventListener('click', openCsvImportModal);
    $('btn-price-history').addEventListener('click', function () { openPriceHistoryModal(null); });
    $('btn-prod-export').addEventListener('click', function () {
      api.exportProductsCsv().then(function (csv) {
        downloadCsv('tilvosmartbills_products.csv', csv);
        toast('Products CSV downloaded', 'ok');
      }).catch(function (err) { showError(err); });
    });
    if ($('btn-po-filter')) $('btn-po-filter').addEventListener('click', loadStockPurchasesView);
    if ($('po-search')) $('po-search').addEventListener('keydown', function (e) { if (e.key === 'Enter') loadStockPurchasesView(); });

    // Customers
    $('cust-search').addEventListener('input', loadCustomersView);
    $('btn-cust-add').addEventListener('click', function () { openCustomerModal(null); });

    // Reports, Day-End (Z-Report) & Shift History
    document.querySelectorAll('[data-rep-tab]').forEach(function (t) {
      t.addEventListener('click', function () {
        state.repTab = t.getAttribute('data-rep-tab') || 'summary';
        renderReportSubTabs();
        if (state.repTab === 'day-end') loadDayEndView();
        else if (state.repTab === 'shifts') loadShiftHistoryView();
        else loadReport();
      });
    });
    if ($('btn-dayend-preview')) {
      $('btn-dayend-preview').addEventListener('click', loadDayEndView);
    }
    $('btn-rep-run').addEventListener('click', loadReport);
    $('btn-rep-today').addEventListener('click', function () {
      $('rep-from').value = todayIso();
      $('rep-to').value = todayIso();
      loadReport();
    });
    $('btn-rep-csv').addEventListener('click', function () {
      var f = $('rep-from').value;
      var t = $('rep-to').value;
      if (!checkDateRange(f, t)) return;
      api.exportSalesCsv(f, t).then(function (csv) {
        var suffix = f && t ? (f + '_to_' + t) : (f || t || todayIso());
        downloadCsv('tilvosmartbills_gst_sales_' + suffix + '.csv', csv);
        toast('Report CSV downloaded', 'ok');
      }).catch(function (err) { showError(err); });
    });

    // Expenses (Admin Only)
    $('btn-exp-filter').addEventListener('click', loadExpensesView);
    $('exp-search').addEventListener('keydown', function (e) { if (e.key === 'Enter') loadExpensesView(); });
    $('exp-cat-filter').addEventListener('change', loadExpensesView);
    $('btn-exp-add').addEventListener('click', function () { openExpenseModal(null); });
    $('btn-exp-csv').addEventListener('click', function () {
      var f = $('exp-from').value;
      var t = $('exp-to').value;
      if (!checkDateRange(f, t)) return;
      api.exportExpensesCsv(f, t).then(function (csv) {
        downloadCsv('tilvosmartbills_expenses.csv', csv);
        toast('Expenses CSV downloaded', 'ok');
      }).catch(function (err) { showError(err); });
    });

    // Appearance preferences (Text Size saved to DB per user; App Size saved per user locally)
    function saveFontSizePref(val) {
      var prev = (state.user && state.user.font_size) || document.documentElement.getAttribute('data-font-size') || 'normal';
      applyFontSize(val);
      if (!state.user) return;
      api.setFontSize(val).then(function (u) {
        state.user.font_size = u.font_size;
        updateProfilePopover();
        toast('Text size saved: ' + fontSizeLabel(u.font_size), 'ok');
      }).catch(function (err) {
        applyFontSize(prev);
        showError(err, 'Could not save text size');
      });
    }
    function saveAppSizePref(val) {
      applyAppSize(val, true);
      toast('App size set to ' + appSizeLabel(val), 'ok');
    }
    document.querySelectorAll('[data-font-opt]').forEach(function (btn) {
      btn.addEventListener('click', function () {
        saveFontSizePref(btn.getAttribute('data-font-opt'));
      });
    });
    document.querySelectorAll('[data-size-opt]').forEach(function (btn) {
      btn.addEventListener('click', function () {
        saveAppSizePref(btn.getAttribute('data-size-opt'));
      });
    });
    $('set-appearance-wrap').addEventListener('click', function (e) {
      var btn = e.target.closest('[data-look]');
      if (!btn || !state.user) return;
      var change = {};
      change[btn.getAttribute('data-look')] = btn.getAttribute('data-look-val');
      showLook(ui.saveLook(state.user.username, change));
    });
    if ($('btn-appearance-reset')) {
      $('btn-appearance-reset').addEventListener('click', function () {
        var prevFont = (state.user && state.user.font_size) || 'normal';
        applyAppSize('normal', true);
        applyFontSize('normal');
        if (state.user) showLook(ui.saveLook(state.user.username, { theme: '', accent: '', sidebar: '', cart: '', rows: '', motion: '' }));
        if (state.user) {
          api.setFontSize('normal').then(function (u) {
            state.user.font_size = u.font_size;
            updateProfilePopover();
            toast('Appearance reset to defaults', 'ok');
          }).catch(function (err) {
            applyFontSize(prevFont);
            showError(err, 'Could not reset text size');
          });
        } else {
          toast('Appearance reset to defaults', 'ok');
        }
      });
    }

    // Bug Report & Feedback
    if ($('feedback-form')) {
      $('feedback-form').addEventListener('submit', function (e) {
        e.preventDefault();
        var btn = $('btn-fb-submit');
        if (btn) btn.disabled = true;
        api.submitFeedback({
          kind: $('fb-kind').value,
          title: $('fb-title').value,
          description: $('fb-desc').value,
          page_context: state.activeView || 'feedback',
          app_version: state.appVersion || '3.0.1'
        }).then(function () {
          $('fb-title').value = '';
          $('fb-desc').value = '';
          loadFeedbackView();
          toast('Thank you! Your report has been saved.', 'ok');
        }).catch(function (err) {
          showError(err);
        }).finally(function () {
          if (btn) btn.disabled = false;
        });
      });
    }

    // Backdated bill controls (Task 6)
    if ($('btn-inv-backdate')) {
      $('btn-inv-backdate').addEventListener('click', openBackdateBillModal);
    }
    if ($('btn-pos-backdate-cancel')) {
      $('btn-pos-backdate-cancel').addEventListener('click', function () {
        state.invoiceDate = null;
        saveCartDraft();
        updateBackdateBanner();
        toast('Switched back to today\'s date');
      });
    }

    // Customer Detail view controls (Task 7)
    if ($('btn-cust-detail-back')) {
      $('btn-cust-detail-back').addEventListener('click', function () {
        switchView('customers');
      });
    }
    if ($('btn-cd-edit')) {
      $('btn-cd-edit').addEventListener('click', function () {
        var c = state.currentCustomerDetail && state.currentCustomerDetail.customer;
        if (c) openCustomerModal(c, function () { loadCustomerDetailView(c.id); loadCoreData(); });
      });
    }
    document.querySelectorAll('[data-cd-tab]').forEach(function (t) {
      t.addEventListener('click', function () {
        state.cdTab = t.getAttribute('data-cd-tab');
        loadCustomerDetailView(state.selectedCustomerId);
      });
    });

    // Suppliers & Supplier Detail view controls
    if ($('sup-page-search')) {
      $('sup-page-search').addEventListener('input', loadSuppliersPage);
    }
    if ($('btn-sup-page-add')) {
      $('btn-sup-page-add').addEventListener('click', function () {
        openSupplierFormModal(null, loadSuppliersPage);
      });
    }
    if ($('btn-sup-detail-back')) {
      $('btn-sup-detail-back').addEventListener('click', function () {
        switchView('suppliers');
      });
    }
    if ($('btn-sd-link-prod')) {
      $('btn-sd-link-prod').addEventListener('click', function () {
        if (state.selectedSupplierId) openLinkSupplierProductModal(state.selectedSupplierId);
      });
    }
    if ($('btn-sd-opening-bal')) {
      $('btn-sd-opening-bal').addEventListener('click', function () {
        var s = state.currentSupplierDetail && state.currentSupplierDetail.supplier;
        if (s) openSupplierOpeningBalanceModal(s, function () { loadSupplierDetailView(s.id); });
      });
    }
    if ($('btn-sd-prev-pay')) {
      $('btn-sd-prev-pay').addEventListener('click', function () {
        var s = state.currentSupplierDetail && state.currentSupplierDetail.supplier;
        if (s) openSupplierDirectPaymentModal(s, true, function () { loadSupplierDetailView(s.id); });
      });
    }
    if ($('btn-sd-edit')) {
      $('btn-sd-edit').addEventListener('click', function () {
        var s = state.currentSupplierDetail && state.currentSupplierDetail.supplier;
        if (s) openSupplierFormModal(s, function () { loadSupplierDetailView(s.id); });
      });
    }
    if ($('btn-sd-stockin')) {
      $('btn-sd-stockin').addEventListener('click', function () {
        var s = state.currentSupplierDetail && state.currentSupplierDetail.supplier;
        if (!s) return;
        openNewStockPurchaseModal({
          supplier_id: s.id,
          supplier_name: s.name || '',
          supplier_phone: s.phone || '',
          supplier_gstin: s.gstin || '',
          supplier_address: s.address || '',
          bill_no: '',
          notes: '',
          payment_mode: 'Cash',
          initial_paid: '',
          save_supplier: true,
          items: []
        });
      });
    }
    document.querySelectorAll('[data-sd-tab]').forEach(function (t) {
      t.addEventListener('click', function () {
        state.sdTab = t.getAttribute('data-sd-tab');
        renderSupplierDetailTabs();
      });
    });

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
        if (state.setTab === 'feedback') loadFeedbackView();
        if (state.setTab === 'categories') loadCategoriesManage();
        if (state.setTab === 'users') loadUsers();
        if (state.setTab === 'backup') loadBackupsView();
        if (state.setTab === 'logs') loadLogsSubTab();
        if (state.setTab === 'updates') refreshUpdateStatus(false);
      });
    });

    $('btn-cat-add').addEventListener('click', function () { openCategoryModal(null); });

    function submitStoreSettings(payload, confirmPw) {
      var saveBtn = $('btn-save-settings');
      if (saveBtn) saveBtn.disabled = true;
      return api.updateSettings(payload, confirmPw).then(function (saved) {
        state.settings = saved;
        state.taxInclusive = Boolean(saved.tax_inclusive);
        $('nav-store-name').textContent = saved.store_name || 'Tilvo Smart Bills';
        if ($('nav-store-sub')) {
          $('nav-store-sub').textContent = saved.gstin ? ('GSTIN: ' + saved.gstin.slice(0, 10) + '...') : 'Offline Retail POS';
        }
        updateToggleButtons();
        renderCustomerDropdown();
        renderProductGrid();
        renderCartItems();
        refreshCartQuote();
        toast('Store settings saved', 'ok');
        return saved;
      }).finally(function () {
        if (saveBtn) saveBtn.disabled = false;
      });
    }

    $('settings-form').addEventListener('submit', function (e) {
      e.preventDefault();
      var wasProtected = !(state.settings && state.settings.require_refund_password === false);
      var willProtect = $('set-refund-pw').checked;
      var payload = {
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
        require_refund_password: willProtect,
        allow_negative_stock: $('set-allow-neg-stock') ? $('set-allow-neg-stock').checked : false,
        cashier_max_discount_percent: Number($('set-cash-disc').value),
        cashier_can_change_gst: $('set-cash-gst').checked,
        auto_lock_minutes: Math.round(Number($('set-auto-lock').value)),
        receipt_footer: $('set-footer').value
      };
      if (wasProtected && !willProtect) {
        openModal(
          '<div class="modal-head"><h3>Confirm Password</h3><button type="button" class="btn btn-ghost btn-sm" data-close-modal>' + ICONS.close + '</button></div>' +
          '<div class="modal-body">' +
            '<p class="small">Enter your password to disable <strong>Require Admin Password for Refunds</strong>.</p>' +
            '<div class="field"><label for="set-confirm-pw">Administrator Password *</label><input id="set-confirm-pw" class="input" type="password" autocomplete="off" data-lpignore="true" /></div>' +
          '</div>' +
          '<div class="modal-foot">' +
            '<button type="button" class="btn" data-close-modal>Cancel</button>' +
            '<button type="button" class="btn btn-primary" id="btn-set-confirm-save">Confirm &amp; Save</button>' +
          '</div>'
        );
        setTimeout(function () { if ($('set-confirm-pw')) $('set-confirm-pw').focus(); }, 40);
        $('btn-set-confirm-save').addEventListener('click', function () {
          var pw = $('set-confirm-pw').value || '';
          if (!pw) return toast('Password is required to disable refund protection', 'warn');
          var cBtn = $('btn-set-confirm-save');
          cBtn.disabled = true;
          submitStoreSettings(payload, pw).then(function () {
            closeModal();
          }).catch(function (err) {
            cBtn.disabled = false;
            showError(err);
          });
        });
        return;
      }
      submitStoreSettings(payload, '').catch(function (err) {
        showError(err);
      });
    });

    $('btn-user-add').addEventListener('click', function () { openUserModal(null); });
    if ($('backup-config-form')) {
      $('backup-config-form').addEventListener('submit', function (e) {
        e.preventDefault();
        var submitBtn = $('backup-config-form').querySelector('button[type="submit"]');
        if (submitBtn) submitBtn.disabled = true;
        api.saveBackupConfig({
          auto_enabled: $('backup-auto-enabled').checked,
          backup_dir: $('backup-dir').value,
          retention_days: Number($('backup-retention').value || 30)
        }).then(function () {
          loadBackupsView();
          toast('Backup schedule saved', 'ok');
        }).catch(function (err) {
          showError(err);
        }).finally(function () {
          if (submitBtn) submitBtn.disabled = false;
        });
      });
    }
    $('backup-pw-form').addEventListener('submit', function (e) {
      e.preventDefault();
      var btn = $('btn-backup-pw');
      setBusy(btn, true);
      api.setBackupPassword($('bk-pw-own').value, $('bk-pw-new').value).then(function () {
        $('backup-pw-form').reset();
        toast('Backup password set. Write it down and keep it safe.', 'ok');
        loadBackupsView();
      }).catch(function (err) {
        showError(err);
      }).finally(function () {
        setBusy(btn, false);
      });
    });
    if ($('btn-backup-browse')) {
      $('btn-backup-browse').addEventListener('click', function () {
        var btn = $('btn-backup-browse');
        btn.disabled = true;
        api.pickBackupFolder().then(function (res) {
          if (res && res.path) {
            if ($('backup-dir')) $('backup-dir').value = res.path;
            toast('Selected backup folder: ' + res.path, 'ok');
          } else if (res && res.cancelled) {
            // User cancelled dialog
          }
        }).catch(function (err) {
          toast(err.message || 'Folder picker unavailable; paste path manually', 'warn');
        }).finally(function () {
          btn.disabled = false;
        });
      });
    }
    $('btn-backup-now').addEventListener('click', function () {
      var btn = $('btn-backup-now');
      btn.disabled = true;
      api.backupDb($('backup-dir').value).then(function (path) {
        $('backup-result').textContent = 'Backup created at: ' + path + ' (user activity & app logs exported alongside)';
        loadBackupsView();
        toast('Database backup & user logs saved', 'ok');
      }).catch(function (err) {
        showError(err);
      }).finally(function () {
        btn.disabled = false;
      });
    });

    // Application Logs, User Activity & Error Reports (Super Admin only)
    document.querySelectorAll('[data-logs-tab]').forEach(function (b) {
      b.addEventListener('click', function () {
        state.logsTab = b.getAttribute('data-logs-tab') || 'system';
        loadLogsSubTab();
      });
    });
    if ($('btn-act-refresh')) $('btn-act-refresh').addEventListener('click', loadActivityLogsView);
    if ($('act-user-filter')) $('act-user-filter').addEventListener('change', loadActivityLogsView);
    if ($('act-action-filter')) $('act-action-filter').addEventListener('change', loadActivityLogsView);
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
          '<div class="modal-head"><h3>Clear Application Log</h3><button type="button" class="btn btn-ghost btn-sm" data-close-modal>' + ICONS.close + '</button></div>' +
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
          }).catch(function (err) { showError(err); });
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
          showError(err, 'Update check failed');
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
        }).catch(function (err) { showError(err); });
      });
    }
    if ($('btn-reset-skip')) {
      $('btn-reset-skip').addEventListener('click', function () {
        api.skipUpdateVersion('').then(function (st) {
          renderUpdateUi(st);
          toast('Skipped version cleared', 'ok');
        }).catch(function (err) { showError(err); });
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
        }).catch(function (err) { showError(err); });
      });
    }

    // Keep focus inside an open dialog on engines without `inert` (before Chrome 102).
    document.addEventListener('focusin', function (e) {
      if (isModalOpen() && $('app-shell').contains(e.target)) restoreFocus(null);
    });

    startCommaBoxes();

    // Auto-select value on focus for numeric/amount inputs so typing replaces immediately
    document.addEventListener('focusin', function (e) {
      var el = e.target;
      if (!el || el.tagName !== 'INPUT' || (el.type || '').toLowerCase() !== 'number') return;
      if (el.readOnly || el.disabled) return;
      // At once, so nothing typed can join the old number. Again after a click, which puts the cursor
      // somewhere, but not once typing has begun: the next digit would replace what was typed.
      var typing = false;
      function typed() { typing = true; }
      el.addEventListener('beforeinput', typed);
      el.select();
      setTimeout(function () {
        el.removeEventListener('beforeinput', typed);
        if (document.activeElement === el && !typing) el.select();
      }, 0);
    });

    // Increment/decrement numeric/amount inputs as whole numbers (1) on ArrowUp/ArrowDown
    // step="any" makes the on-screen arrows do the same and still accepts decimals.
    document.addEventListener('keydown', function (e) {
      if (e.key !== 'ArrowUp' && e.key !== 'ArrowDown') return;
      if (e.ctrlKey || e.metaKey || e.altKey || e.shiftKey) return;
      var el = e.target;
      if (!el || el.tagName !== 'INPUT' || (el.type || '').toLowerCase() !== 'number') return;
      if (el.readOnly || el.disabled) return;
      e.preventDefault();
      var raw = String(el.value || '').trim();
      var cur = raw === '' ? 0 : Number(raw);
      if (isNaN(cur) || !isFinite(cur)) cur = 0;
      var delta = e.key === 'ArrowUp' ? 1 : -1;
      var next = Math.round((cur + delta) * 1000) / 1000;
      var minAttr = el.getAttribute('min');
      var maxAttr = el.getAttribute('max');
      if (minAttr !== null && minAttr !== '') {
        var minVal = Number(minAttr);
        if (!isNaN(minVal) && next < minVal) next = minVal;
      }
      if (maxAttr !== null && maxAttr !== '') {
        var maxVal = Number(maxAttr);
        if (!isNaN(maxVal) && next > maxVal) next = maxVal;
      }
      el.value = /\.\d\d$/.test(raw) ? next.toFixed(2) : String(next);
      el.dispatchEvent(new Event('input', { bubbles: true }));
      // Browsers send no change event for a value set by code, and the cart waits for one.
      if (!el.stepped) {
        el.stepped = true;
        el.addEventListener('blur', function () {
          el.stepped = false;
          el.dispatchEvent(new Event('change', { bubbles: true }));
        }, { once: true });
      }
    });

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

      // These sit on top of any open window and handle Escape themselves.
      var confirmOpen = isOverlayOpen();
      var modalOpen = isModalOpen();
      if (e.key === 'Escape' && modalOpen && !confirmOpen) {
        e.preventDefault();
        if (!state.updateInstalling) closeModal();
        return;
      }

      // POS shortcuts (without Ctrl/Meta/Alt; ignore while a modal is open)
      if (!mod && !e.altKey && !modalOpen && !confirmOpen) {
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
          if (state.user && state.activeView === 'pos' && state.cart.length) {
            syncPendingCartInputs();
            refreshCartQuote().then(function (q) {
              if (q) openCheckoutModal();
            });
          }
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
    }).catch(function (err) {
      showLogin();
      showError(err);
    });
  }

  function startApp() {
    if (!api.getToken()) {
      $('login-card-box').classList.remove('checking');
      showSetupOrLogin();
      return;
    }
    api.session().then(function (res) {
      if (res && res.user) {
        enterApp(res.user, res.settings, res.db_path, res.demo_mode, res);
        lockIfIdle(); // closing and opening the app is no way around the lock
      } else {
        showSetupOrLogin();
      }
    }).catch(function (err) {
      if (err && err.network) {
        showLogin();
        showError(err);
      } else {
        showSetupOrLogin();
      }
    });
  }

  // Last line of defence for anything not caught closer to its source.
  window.addEventListener('error', function (ev) {
    if (!ev) return;
    var msg = ev.message || (ev.error && ev.error.message) || '';
    if (!msg || /ResizeObserver/i.test(msg)) return;
    handleCrash(msg, (ev.error && ev.error.stack) || (ev.filename ? (ev.filename + ':' + ev.lineno + ':' + ev.colno) : ''));
  });
  window.addEventListener('unhandledrejection', function (ev) {
    var reason = ev && ev.reason;
    if (!reason) return;
    if (reason.isApi) showError(reason);
    else handleCrash(reason.message || String(reason), reason.stack);
  });

  // Boot
  try {
    bindEvents();
    startApp();
  } catch (e) {
    if (window.console && console.error) console.error(e);
    document.body.innerHTML =
      '<div class="startup-error" role="alert"><h2>Tilvo Smart Bills could not start</h2>' +
      '<p>Your data is safe. Try again, or close this window and open the app again.</p>' +
      '<button type="button" class="btn btn-primary" id="btn-startup-retry">Try Again</button></div>';
    $('btn-startup-retry').addEventListener('click', function () { window.location.reload(); });
  }
})();

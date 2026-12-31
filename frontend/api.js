/**
 * Tilvo Smart Bills Dual-Transport API Adapter
 * - Inside Tauri v1 desktop app (`window.__TAURI__.tauri.invoke`): calls native Rust commands directly.
 * - In standalone server / browser mode (Chrome 109 / Firefox 115 ESR / preview): calls `/api/*` REST endpoints.
 * Zero external dependencies, ES2019 compatible for Windows 7 SP1 WebView2 109.
 */
(function (global) {
  'use strict';

  var TOKEN_KEY = 'tilvosmartbills_session_token';

  function isTauri() {
    return Boolean(
      global.__TAURI__ &&
      global.__TAURI__.tauri &&
      typeof global.__TAURI__.tauri.invoke === 'function'
    );
  }

  function getToken() {
    try {
      return localStorage.getItem(TOKEN_KEY) || '';
    } catch (_) {
      return '';
    }
  }

  function setToken(token) {
    try {
      if (token) localStorage.setItem(TOKEN_KEY, token);
      else localStorage.removeItem(TOKEN_KEY);
    } catch (_) {}
  }

  // Every failed call rejects with an Error that has `isApi`, a readable message, and:
  //   status  - HTTP status (0 when there was no reply)
  //   network - true when the billing server could not be reached or did not answer
  function apiError(message, status, network) {
    var err = new Error(message);
    err.isApi = true;
    err.status = status || 0;
    err.network = Boolean(network);
    return err;
  }

  function sessionExpired(usedToken) {
    // Ignore late replies that belong to a session which has already ended.
    if (!usedToken || usedToken !== getToken()) return;
    setToken('');
    if (typeof api.onSessionExpired === 'function') api.onSessionExpired();
  }

  // Tauri commands reject with a plain string.
  function tauriInvoke(cmd, args) {
    var tok = args && args.token;
    return global.__TAURI__.tauri.invoke(cmd, args || {}).catch(function (e) {
      var msg = typeof e === 'string' ? e : ((e && e.message) || 'The app could not complete this action');
      var expired = msg === 'Authentication required';
      if (expired) sessionExpired(tok);
      throw apiError(msg, expired ? 401 : 0, false);
    });
  }

  function wait(ms) {
    return new Promise(function (resolve) { setTimeout(resolve, ms); });
  }

  function fetchOnce(method, path, body, timeoutMs) {
    var headers = {};
    var tok = getToken();
    if (tok) headers['X-Auth-Token'] = tok;
    var opts = { method: method, headers: headers };
    if (body instanceof Blob) {
      headers['Content-Type'] = 'application/octet-stream';
      opts.body = body;
    } else if (body !== undefined && body !== null) {
      headers['Content-Type'] = 'application/json';
      opts.body = JSON.stringify(body);
    }
    var timer = null;
    if (timeoutMs) {
      var ctrl = new AbortController();
      opts.signal = ctrl.signal;
      timer = setTimeout(function () { ctrl.abort(); }, timeoutMs);
    }
    return fetch(path, opts).then(function (res) {
      return res.text().then(function (txt) { return { res: res, txt: txt }; });
    }).catch(function () {
      throw apiError('The billing server is not responding.', 0, true);
    }).finally(function () {
      clearTimeout(timer);
    }).then(function (r) {
      var data = null;
      try {
        data = r.txt ? JSON.parse(r.txt) : null;
      } catch (_) {
        data = null;
      }
      if (!r.res.ok) {
        if (r.res.status === 401) sessionExpired(tok);
        throw apiError((data && data.error) || ('Request failed (' + r.res.status + ')'), r.res.status, false);
      }
      return data;
    });
  }

  // `timeouts` holds one entry per attempt, in ms (0 = no limit). Only calls that are safe to
  // repeat get more than one. 503 means the server refused before doing any work, so every
  // call may retry that.
  function httpJson(method, path, body, timeouts) {
    var limits = timeouts || (method === 'GET' ? [10000, 30000] : [60000]);
    var attempt = 0;
    var busy = 0;
    function run() {
      return fetchOnce(method, path, body, limits[attempt]).catch(function (err) {
        if (err.status === 503 && busy < 3) {
          busy += 1;
          return wait(300 * busy).then(run);
        }
        if (err.network && attempt + 1 < limits.length) {
          attempt += 1;
          return wait(400).then(run);
        }
        if (err.network && method !== 'GET' && limits.length === 1) {
          err.message += ' Check whether your last change was saved before trying again.';
        }
        throw err;
      });
    }
    return run();
  }

  function qs(params) {
    var pairs = [];
    Object.keys(params || {}).forEach(function (k) {
      var v = params[k];
      if (v !== undefined && v !== null && v !== '') {
        pairs.push(encodeURIComponent(k) + '=' + encodeURIComponent(String(v)));
      }
    });
    return pairs.length ? '?' + pairs.join('&') : '';
  }

  var api = {
    mode: function () { return isTauri() ? 'tauri' : 'server'; },
    getToken: getToken,
    setToken: setToken,

    setupStatus: function () {
      if (isTauri()) return tauriInvoke('api_setup_status', {});
      return httpJson('GET', '/api/setup-status');
    },

    setup: function (payload) {
      if (isTauri()) return tauriInvoke('api_setup', { payload: payload });
      return httpJson('POST', '/api/setup', payload);
    },

    // Only while the shop is not set up yet. The file goes as it is: it can be very large.
    restoreAtSetup: function (file, backupPassword) {
      if (isTauri()) return Promise.reject(new Error('Available in standalone desktop launcher'));
      return httpJson('POST', '/api/setup/restore', new Blob([backupPassword, '\n', file]), [0]);
    },

    changeMyPassword: function (currentPw, newPw) {
      if (isTauri()) return tauriInvoke('api_change_my_password', { token: getToken(), currentPassword: currentPw, newPassword: newPw });
      return httpJson('POST', '/api/profile/password', { current_password: currentPw, new_password: newPw });
    },

    login: function (username, password) {
      if (isTauri()) {
        return tauriInvoke('api_login', { username: username, password: password });
      }
      return httpJson('POST', '/api/login', { username: username, password: password });
    },

    logout: function () {
      var t = getToken();
      if (isTauri()) {
        return tauriInvoke('api_logout', { token: t }).finally(function () { setToken(''); });
      }
      return httpJson('POST', '/api/logout', {}).finally(function () { setToken(''); });
    },

    session: function () {
      var t = getToken();
      if (!t) return Promise.reject(new Error('No session'));
      if (isTauri()) return tauriInvoke('api_session', { token: t });
      return httpJson('GET', '/api/session');
    },

    dashboard: function () {
      if (isTauri()) return tauriInvoke('api_dashboard', { token: getToken() });
      return httpJson('GET', '/api/dashboard');
    },

    // Users
    listUsers: function () {
      if (isTauri()) return tauriInvoke('api_list_users', { token: getToken() });
      return httpJson('GET', '/api/users');
    },
    createUser: function (payload) {
      if (isTauri()) return tauriInvoke('api_create_user', { token: getToken(), payload: payload });
      return httpJson('POST', '/api/users/create', payload);
    },
    updateUser: function (payload) {
      if (isTauri()) return tauriInvoke('api_update_user', { token: getToken(), payload: payload });
      return httpJson('POST', '/api/users/update', payload);
    },
    deleteUser: function (id) {
      if (isTauri()) return tauriInvoke('api_delete_user', { token: getToken(), id: id });
      return httpJson('POST', '/api/users/delete', { id: id });
    },

    // Settings
    updateSettings: function (payload, confirmPassword) {
      if (isTauri()) {
        return tauriInvoke('api_update_settings', {
          token: getToken(),
          payload: payload,
          confirmPassword: confirmPassword !== undefined ? confirmPassword : null
        });
      }
      var body = payload;
      if (confirmPassword !== undefined && confirmPassword !== null) {
        body = Object.assign({}, payload, { confirm_password: confirmPassword });
      }
      return httpJson('POST', '/api/settings', body);
    },

    // Products
    listProducts: function (opts) {
      opts = opts || {};
      if (isTauri()) {
        return tauriInvoke('api_list_products', {
          token: getToken(),
          search: opts.search || null,
          category: opts.category || null,
          lowStock: Boolean(opts.low_stock),
          includeInactive: Boolean(opts.include_inactive)
        });
      }
      return httpJson('GET', '/api/products' + qs({
        search: opts.search,
        category: opts.category,
        low_stock: opts.low_stock ? '1' : '',
        include_inactive: opts.include_inactive ? '1' : ''
      }));
    },
    listCategories: function () {
      if (isTauri()) return tauriInvoke('api_list_categories', { token: getToken() });
      return httpJson('GET', '/api/categories');
    },
    listCategoryRecords: function () {
      if (isTauri()) return tauriInvoke('api_list_category_records', { token: getToken() });
      return httpJson('GET', '/api/categories/manage');
    },
    upsertCategory: function (payload) {
      if (isTauri()) return tauriInvoke('api_upsert_category', { token: getToken(), payload: payload });
      return httpJson('POST', '/api/categories/upsert', payload);
    },
    deleteCategory: function (id) {
      if (isTauri()) return tauriInvoke('api_delete_category', { token: getToken(), id: id });
      return httpJson('POST', '/api/categories/delete', { id: id });
    },
    upsertProduct: function (payload) {
      if (isTauri()) return tauriInvoke('api_upsert_product', { token: getToken(), payload: payload });
      return httpJson('POST', '/api/products/upsert', payload);
    },
    deleteProduct: function (id) {
      if (isTauri()) return tauriInvoke('api_delete_product', { token: getToken(), id: id });
      return httpJson('POST', '/api/products/delete', { id: id });
    },
    adjustStock: function (payload) {
      if (isTauri()) return tauriInvoke('api_adjust_stock', { token: getToken(), payload: payload });
      return httpJson('POST', '/api/products/adjust-stock', payload);
    },
    listStockMovements: function (limit) {
      if (isTauri()) return tauriInvoke('api_list_stock_movements', { token: getToken(), limit: limit || 100 });
      return httpJson('GET', '/api/stock-movements' + qs({ limit: limit || 100 }));
    },
    exportProductsCsv: function () {
      if (isTauri()) return tauriInvoke('api_export_products_csv', { token: getToken() });
      return httpJson('GET', '/api/products/export-csv').then(function (r) { return r.csv; });
    },
    importProductsCsv: function (csvText) {
      if (isTauri()) return tauriInvoke('api_import_products_csv', { token: getToken(), csvText: csvText });
      return httpJson('POST', '/api/products/import-csv', { csv_text: csvText }, [0]);
    },

    // Customers
    listCustomers: function (search) {
      if (isTauri()) return tauriInvoke('api_list_customers', { token: getToken(), search: search || null });
      return httpJson('GET', '/api/customers' + qs({ search: search }));
    },
    getCustomerDetail: function (id) {
      if (isTauri()) return tauriInvoke('api_get_customer_detail', { token: getToken(), id: id });
      return httpJson('GET', '/api/customers/detail' + qs({ id: id }));
    },
    upsertCustomer: function (payload) {
      if (isTauri()) return tauriInvoke('api_upsert_customer', { token: getToken(), payload: payload });
      return httpJson('POST', '/api/customers/upsert', payload);
    },
    recordCustomerPayment: function (payload) {
      if (isTauri()) return tauriInvoke('api_record_customer_payment', { token: getToken(), payload: payload });
      return httpJson('POST', '/api/customers/payment', payload);
    },
    voidCustomerPayment: function (payload) {
      if (isTauri()) return tauriInvoke('api_void_customer_payment', { token: getToken(), payload: payload });
      return httpJson('POST', '/api/customers/payments/void', payload);
    },
    deleteCustomer: function (id) {
      if (isTauri()) return tauriInvoke('api_delete_customer', { token: getToken(), id: id });
      return httpJson('POST', '/api/customers/delete', { id: id });
    },

    // Billing & Sales
    quote: function (payload) {
      if (isTauri()) return tauriInvoke('api_quote', { token: getToken(), payload: payload });
      return httpJson('POST', '/api/quote', payload, [10000, 20000]);
    },
    checkout: function (payload) {
      if (isTauri()) return tauriInvoke('api_checkout', { token: getToken(), payload: payload });
      return httpJson('POST', '/api/checkout', payload, [15000, 45000]);
    },
    listSales: function (opts) {
      opts = opts || {};
      if (isTauri()) {
        return tauriInvoke('api_list_sales', {
          token: getToken(),
          search: opts.search || null,
          from: opts.from || null,
          to: opts.to || null,
          limit: opts.limit || 100
        });
      }
      return httpJson('GET', '/api/sales' + qs(opts));
    },
    getSale: function (id) {
      if (isTauri()) return tauriInvoke('api_get_sale', { token: getToken(), id: id });
      return httpJson('GET', '/api/sales/detail' + qs({ id: id }));
    },
    updateSale: function (payload) {
      if (isTauri()) return tauriInvoke('api_update_sale', { token: getToken(), payload: payload });
      return httpJson('POST', '/api/sales/update', payload);
    },
    refundSale: function (id, reason, password, refundMethod) {
      if (isTauri()) {
        return tauriInvoke('api_refund_sale', {
          token: getToken(),
          id: id,
          reason: reason || '',
          password: password || null,
          refundMethod: refundMethod || null
        });
      }
      return httpJson('POST', '/api/sales/refund', {
        id: id,
        reason: reason || '',
        password: password || null,
        refund_method: refundMethod || null
      });
    },
    voidSale: function (payload) {
      if (isTauri()) return tauriInvoke('api_void_sale', { token: getToken(), payload: payload });
      return httpJson('POST', '/api/sales/void', payload);
    },
    partialReturnSale: function (payload) {
      if (isTauri()) return tauriInvoke('api_partial_return_sale', { token: getToken(), payload: payload });
      return httpJson('POST', '/api/sales/return', payload);
    },
    createRefundRequest: function (payload) {
      if (isTauri()) return tauriInvoke('api_create_refund_request', { token: getToken(), payload: payload });
      return httpJson('POST', '/api/refund-requests/create', payload);
    },
    listRefundRequests: function (status) {
      if (isTauri()) return tauriInvoke('api_list_refund_requests', { token: getToken(), status: status || null });
      return httpJson('GET', '/api/refund-requests' + qs({ status: status || '' }));
    },
    reviewRefundRequest: function (payload) {
      if (isTauri()) return tauriInvoke('api_review_refund_request', { token: getToken(), payload: payload });
      return httpJson('POST', '/api/refund-requests/review', payload);
    },
    repurchaseSale: function (payload) {
      if (isTauri()) return tauriInvoke('api_repurchase_sale', { token: getToken(), payload: payload });
      return httpJson('POST', '/api/sales/repurchase', payload);
    },
    recordSalePayment: function (payload) {
      if (isTauri()) return tauriInvoke('api_record_sale_payment', { token: getToken(), payload: payload });
      return httpJson('POST', '/api/sales/payment', payload);
    },
    exportSalesCsv: function (from, to) {
      if (isTauri()) return tauriInvoke('api_export_sales_csv', { token: getToken(), from: from || null, to: to || null });
      return httpJson('GET', '/api/sales/export-csv' + qs({ from: from, to: to })).then(function (r) { return r.csv; });
    },

    // Shifts & Day-End Close
    getActiveShift: function () {
      if (isTauri()) return tauriInvoke('api_get_active_shift', { token: getToken() });
      return httpJson('GET', '/api/shifts/active');
    },
    openShift: function (payload) {
      if (isTauri()) return tauriInvoke('api_open_shift', { token: getToken(), payload: payload });
      return httpJson('POST', '/api/shifts/open', payload);
    },
    shiftCashMovement: function (payload) {
      if (isTauri()) return tauriInvoke('api_shift_cash_movement', { token: getToken(), payload: payload });
      return httpJson('POST', '/api/shifts/cash-movement', payload);
    },
    closeShift: function (payload) {
      if (isTauri()) return tauriInvoke('api_close_shift', { token: getToken(), payload: payload });
      return httpJson('POST', '/api/shifts/close', payload);
    },
    listShifts: function (limit) {
      if (isTauri()) return tauriInvoke('api_list_shifts', { token: getToken(), limit: limit || 50 });
      return httpJson('GET', '/api/shifts' + qs({ limit: limit || 50 }));
    },
    previewDayEnd: function (date) {
      if (isTauri()) return tauriInvoke('api_preview_day_end', { token: getToken(), date: date || null });
      return httpJson('GET', '/api/day-end/preview' + qs({ date: date || '' }));
    },
    closeDay: function (payload) {
      if (isTauri()) return tauriInvoke('api_close_day', { token: getToken(), payload: payload });
      return httpJson('POST', '/api/day-end/close', payload);
    },
    listDayCloses: function (limit) {
      if (isTauri()) return tauriInvoke('api_list_day_closes', { token: getToken(), limit: limit || 90 });
      return httpJson('GET', '/api/day-end/history' + qs({ limit: limit || 90 }));
    },

    // Suppliers & Bulk Stock-In Purchases (Admin Only)
    listSuppliers: function (search) {
      if (isTauri()) return tauriInvoke('api_list_suppliers', { token: getToken(), search: search || null });
      return httpJson('GET', '/api/suppliers' + qs({ search: search || '' }));
    },
    upsertSupplier: function (payload) {
      if (isTauri()) return tauriInvoke('api_upsert_supplier', { token: getToken(), payload: payload });
      return httpJson('POST', '/api/suppliers/upsert', payload);
    },
    deleteSupplier: function (id) {
      if (isTauri()) return tauriInvoke('api_delete_supplier', { token: getToken(), id: id });
      return httpJson('POST', '/api/suppliers/delete', { id: id });
    },
    getSupplierDetail: function (id) {
      if (isTauri()) return tauriInvoke('api_get_supplier_detail', { token: getToken(), id: id });
      return httpJson('GET', '/api/suppliers/detail' + qs({ id: id }));
    },
    recordSupplierPayment: function (payload) {
      if (isTauri()) return tauriInvoke('api_record_supplier_payment', { token: getToken(), payload: payload });
      return httpJson('POST', '/api/suppliers/payment', payload);
    },
    voidSupplierPayment: function (payload) {
      if (isTauri()) return tauriInvoke('api_void_supplier_payment', { token: getToken(), payload: payload });
      return httpJson('POST', '/api/suppliers/payments/void', payload);
    },
    linkSupplierProduct: function (payload) {
      if (isTauri()) return tauriInvoke('api_link_supplier_product', { token: getToken(), payload: payload });
      return httpJson('POST', '/api/suppliers/products/link', payload);
    },
    unlinkSupplierProduct: function (supplierId, productId) {
      if (isTauri()) {
        return tauriInvoke('api_unlink_supplier_product', {
          token: getToken(),
          supplierId: supplierId,
          productId: productId
        });
      }
      return httpJson('POST', '/api/suppliers/products/unlink', {
        supplier_id: supplierId,
        product_id: productId
      });
    },
    listProductSuppliers: function (productId) {
      if (isTauri()) return tauriInvoke('api_list_product_suppliers', { token: getToken(), productId: productId });
      return httpJson('GET', '/api/products/suppliers' + qs({ product_id: productId }));
    },
    voidStockPurchase: function (payload) {
      if (isTauri()) return tauriInvoke('api_void_stock_purchase', { token: getToken(), payload: payload });
      return httpJson('POST', '/api/stock-purchases/void', payload);
    },
    voidStockPurchasePayment: function (payload) {
      if (isTauri()) return tauriInvoke('api_void_stock_purchase_payment', { token: getToken(), payload: payload });
      return httpJson('POST', '/api/stock-purchases/payments/void', payload);
    },
    voidExpensePayment: function (payload) {
      if (isTauri()) return tauriInvoke('api_void_expense_payment', { token: getToken(), payload: payload });
      return httpJson('POST', '/api/expenses/payments/void', payload);
    },
    voidSalePayment: function (payload) {
      if (isTauri()) return tauriInvoke('api_void_sale_payment', { token: getToken(), payload: payload });
      return httpJson('POST', '/api/sales/payments/void', payload);
    },
    listStockPurchases: function (opts) {
      opts = opts || {};
      if (isTauri()) {
        return tauriInvoke('api_list_stock_purchases', {
          token: getToken(),
          search: opts.search || null,
          from: opts.from || null,
          to: opts.to || null,
          limit: opts.limit || 200
        });
      }
      return httpJson('GET', '/api/stock-purchases' + qs(opts));
    },
    getStockPurchase: function (id) {
      if (isTauri()) return tauriInvoke('api_get_stock_purchase', { token: getToken(), id: id });
      return httpJson('GET', '/api/stock-purchases/detail' + qs({ id: id }));
    },
    createStockPurchase: function (payload) {
      if (isTauri()) return tauriInvoke('api_create_stock_purchase', { token: getToken(), payload: payload });
      return httpJson('POST', '/api/stock-purchases/create', payload);
    },
    recordStockPurchasePayment: function (payload) {
      if (isTauri()) return tauriInvoke('api_record_stock_purchase_payment', { token: getToken(), payload: payload });
      return httpJson('POST', '/api/stock-purchases/payment', payload);
    },

    // Shop Expenses (Admin Only)
    listExpenses: function (opts) {
      opts = opts || {};
      if (isTauri()) {
        return tauriInvoke('api_list_expenses', {
          token: getToken(),
          search: opts.search || null,
          category: opts.category || null,
          from: opts.from || null,
          to: opts.to || null,
          limit: opts.limit || 200
        });
      }
      return httpJson('GET', '/api/expenses' + qs(opts));
    },
    upsertExpense: function (payload) {
      if (isTauri()) return tauriInvoke('api_upsert_expense', { token: getToken(), payload: payload });
      return httpJson('POST', '/api/expenses/upsert', payload);
    },
    recordExpensePayment: function (payload) {
      if (isTauri()) return tauriInvoke('api_record_expense_payment', { token: getToken(), payload: payload });
      return httpJson('POST', '/api/expenses/payment', payload);
    },
    listExpensePayments: function (expenseId) {
      if (isTauri()) return tauriInvoke('api_list_expense_payments', { token: getToken(), expenseId: expenseId });
      return httpJson('GET', '/api/expenses/payments' + qs({ expense_id: expenseId }));
    },
    deleteExpense: function (id) {
      if (isTauri()) return tauriInvoke('api_delete_expense', { token: getToken(), id: id });
      return httpJson('POST', '/api/expenses/delete', { id: id });
    },
    exportExpensesCsv: function (from, to) {
      if (isTauri()) return tauriInvoke('api_export_expenses_csv', { token: getToken(), from: from || null, to: to || null });
      return httpJson('GET', '/api/expenses/export-csv' + qs({ from: from, to: to })).then(function (r) { return r.csv; });
    },

    // Held bills
    listHeldBills: function () {
      if (isTauri()) return tauriInvoke('api_list_held_bills', { token: getToken() });
      return httpJson('GET', '/api/held-bills');
    },
    holdBill: function (payload) {
      if (isTauri()) return tauriInvoke('api_hold_bill', { token: getToken(), payload: payload });
      return httpJson('POST', '/api/held-bills/create', payload);
    },
    deleteHeldBill: function (id) {
      if (isTauri()) return tauriInvoke('api_delete_held_bill', { token: getToken(), id: id });
      return httpJson('POST', '/api/held-bills/delete', { id: id });
    },

    // Reports & Backup
    salesReport: function (from, to) {
      if (isTauri()) return tauriInvoke('api_sales_report', { token: getToken(), from: from || null, to: to || null });
      return httpJson('GET', '/api/reports/sales' + qs({ from: from, to: to }));
    },
    backupDb: function (destDir) {
      if (isTauri()) return tauriInvoke('api_backup_db', { token: getToken(), destDir: destDir || '' });
      return httpJson('POST', '/api/backup', { dest_dir: destDir || '' }, [0]).then(function (r) { return r.backup_path; });
    },
    listBackups: function () {
      if (isTauri()) return Promise.resolve([]);
      return httpJson('GET', '/api/backups');
    },
    getBackupConfig: function () {
      if (isTauri()) return Promise.resolve({ auto_enabled: true, backup_dir: '', effective_dir: '', retention_days: 30, last_date: '', last_status: '' });
      return httpJson('GET', '/api/backups/config');
    },
    saveBackupConfig: function (payload) {
      if (isTauri()) return Promise.reject(new Error('Available in standalone desktop launcher'));
      return httpJson('POST', '/api/backups/config', payload);
    },
    setBackupPassword: function (ownPassword, backupPassword) {
      if (isTauri()) return Promise.reject(new Error('Available in standalone desktop launcher'));
      return httpJson('POST', '/api/backups/password', { password: ownPassword, backup_password: backupPassword }, [0]);
    },
    restoreBackup: function (filename, password, backupPassword) {
      if (isTauri()) return Promise.reject(new Error('Available in standalone desktop launcher'));
      return httpJson('POST', '/api/backups/restore', { filename: filename, password: password, backup_password: backupPassword || null }, [0]);
    },
    deleteBackup: function (filename) {
      if (isTauri()) return Promise.reject(new Error('Available in standalone desktop launcher'));
      return httpJson('POST', '/api/backups/delete', { filename: filename });
    },
    pickBackupFolder: function () {
      if (isTauri()) return Promise.reject(new Error('Available in standalone desktop launcher'));
      return httpJson('POST', '/api/backups/pick-folder', {}, [0]);
    },

    // User Font Size Preference
    setFontSize: function (fontSize) {
      if (isTauri()) return Promise.reject(new Error('Unavailable in embedded mode'));
      return httpJson('POST', '/api/profile/font-size', { font_size: fontSize });
    },

    // Bug Reports & Feedback
    listFeedback: function () {
      if (isTauri()) return Promise.resolve([]);
      return httpJson('GET', '/api/feedback');
    },
    submitFeedback: function (payload) {
      if (isTauri()) return Promise.reject(new Error('Unavailable in embedded mode'));
      return httpJson('POST', '/api/feedback/submit', payload);
    },
    updateFeedbackStatus: function (id, status) {
      if (isTauri()) return Promise.reject(new Error('Unavailable in embedded mode'));
      return httpJson('POST', '/api/feedback/status', { id: id, status: status });
    },
    deleteFeedback: function (id) {
      if (isTauri()) return Promise.reject(new Error('Unavailable in embedded mode'));
      return httpJson('POST', '/api/feedback/delete', { id: id });
    },

    // Application Logs, User Activity Logs & Error Reports (Super Admin)
    getLogs: function (lines) {
      if (isTauri()) return Promise.resolve({ path: '', total_lines: 0, showing_lines: 0, content: '' });
      return httpJson('GET', '/api/logs' + qs({ lines: lines || 300 }));
    },
    clearLogs: function () {
      if (isTauri()) return Promise.resolve({ ok: true });
      return httpJson('POST', '/api/logs/clear', {});
    },
    listActivityLogs: function (opts) {
      if (isTauri()) return Promise.resolve([]);
      return httpJson('GET', '/api/activity-logs' + qs(opts || {}));
    },
    listActivityUsers: function () {
      if (isTauri()) return Promise.resolve([]);
      return httpJson('GET', '/api/activity-logs/users');
    },
    submitErrorReport: function (payload) {
      if (isTauri()) return Promise.reject(new Error('Unavailable in embedded mode'));
      return httpJson('POST', '/api/errors/report', payload);
    },
    listErrorReports: function () {
      if (isTauri()) return Promise.resolve({ repo: '', has_issue_token: false, reports: [] });
      return httpJson('GET', '/api/errors/reports');
    },
    retryErrorReport: function (id) {
      if (isTauri()) return Promise.reject(new Error('Unavailable in embedded mode'));
      return httpJson('POST', '/api/errors/retry', { id: id });
    },
    deleteErrorReport: function (id) {
      if (isTauri()) return Promise.reject(new Error('Unavailable in embedded mode'));
      return httpJson('POST', '/api/errors/delete', { id: id });
    },
    openErrorIssueUrl: function (url) {
      if (isTauri()) return Promise.reject(new Error('Unavailable in embedded mode'));
      return httpJson('POST', '/api/errors/open-url', { url: url || '' });
    },
    saveIssueToken: function (token, clear) {
      if (isTauri()) return Promise.reject(new Error('Unavailable in embedded mode'));
      return httpJson('POST', '/api/errors/save-token', { token: token || '', clear: Boolean(clear) });
    },

    // Health
    health: function () {
      if (isTauri()) return Promise.resolve({ ok: true });
      return httpJson('GET', '/api/health', null, [5000]);
    },

    // Software Updates
    updateStatus: function () {
      if (isTauri()) return Promise.resolve({ current_version: '3.0.0', update_available: false, checking: false });
      return httpJson('GET', '/api/updates/status');
    },
    checkUpdates: function () {
      if (isTauri()) return Promise.reject(new Error('Auto-update is available in the standalone desktop launcher'));
      return httpJson('POST', '/api/updates/check', {}, [0]);
    },
    saveUpdateSettings: function (payload) {
      if (isTauri()) return Promise.reject(new Error('Auto-update settings are available in the standalone desktop launcher'));
      return httpJson('POST', '/api/updates/settings', payload);
    },
    skipUpdateVersion: function (version) {
      if (isTauri()) return Promise.resolve({ ok: true });
      return httpJson('POST', '/api/updates/skip', { version: version || '' });
    },
    installUpdate: function () {
      if (isTauri()) return Promise.reject(new Error('Auto-update install is available in the standalone desktop launcher'));
      return httpJson('POST', '/api/updates/install', {}, [0]);
    }
  };

  global.PosApi = api;
})(window);

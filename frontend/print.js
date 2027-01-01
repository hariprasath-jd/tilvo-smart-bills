/**
 * Tilvo Smart Bills Receipt & Tax Invoice Renderer
 * Supports:
 *  - 58mm Thermal Receipt
 *  - 80mm Thermal Receipt
 *  - A4 GST Tax Invoice (with HSN-wise GST Summary & amount in words)
 */
(function (global) {
  'use strict';

  function esc(str) {
    return String(str == null ? '' : str)
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;');
  }

  function fmtNum(paise) {
    var val = (Number(paise || 0) / 100);
    return val.toLocaleString('en-IN', { minimumFractionDigits: 2, maximumFractionDigits: 2 });
  }

  function fmtPct(bps) {
    var v = Number(bps || 0) / 100;
    if (v % 1 === 0) return v.toFixed(0) + '%';
    if (Math.round(v * 10) === v * 10) return v.toFixed(1) + '%';
    return v.toFixed(2) + '%';
  }

  function fmtQty(q) {
    var n = Number(q || 0);
    return addCommas((Math.round(n * 1000) / 1000).toString());
  }

  // 125000.5 becomes 1,25,000.5. Anything that is not a plain number stays as it is.
  function addCommas(text) {
    var m = /^(-?)(\d{4,})(\.\d*)?$/.exec(String(text));
    return m ? m[1] + m[2].replace(/(\d)(?=(\d\d)+\d$)/g, '$1,') + (m[3] || '') : String(text);
  }

  function numberToIndianWords(paise) {
    var totalPaise = Math.abs(Math.round(Number(paise || 0)));
    var rupees = Math.floor(totalPaise / 100);
    var p = totalPaise % 100;
    if (rupees === 0 && p === 0) return 'Zero Rupees Only';
    var ones = ['', 'One', 'Two', 'Three', 'Four', 'Five', 'Six', 'Seven', 'Eight', 'Nine',
      'Ten', 'Eleven', 'Twelve', 'Thirteen', 'Fourteen', 'Fifteen', 'Sixteen', 'Seventeen', 'Eighteen', 'Nineteen'];
    var tens = ['', '', 'Twenty', 'Thirty', 'Forty', 'Fifty', 'Sixty', 'Seventy', 'Eighty', 'Ninety'];
    function below100(n) {
      return n < 20 ? ones[n] : tens[Math.floor(n / 10)] + (n % 10 ? ' ' + ones[n % 10] : '');
    }
    function below1000(n) {
      if (n < 100) return below100(n);
      return ones[Math.floor(n / 100)] + ' Hundred' + (n % 100 ? ' ' + below100(n % 100) : '');
    }
    if (rupees === 0) {
      return below100(p) + ' Paise Only';
    }
    var parts = [];
    var crore = Math.floor(rupees / 10000000);
    rupees %= 10000000;
    var lakh = Math.floor(rupees / 100000);
    rupees %= 100000;
    var thousand = Math.floor(rupees / 1000);
    rupees %= 1000;
    if (crore) parts.push(below1000(crore) + ' Crore');
    if (lakh) parts.push(below1000(lakh) + ' Lakh');
    if (thousand) parts.push(below1000(thousand) + ' Thousand');
    if (rupees) parts.push(below1000(rupees));
    return parts.join(' ') + ' Rupees' + (p ? ' and ' + below100(p) + ' Paise' : '') + ' Only';
  }

  function formatRoundOff(sym, roundPaise) {
    if (!roundPaise) return sym + '0.00';
    var sign = roundPaise > 0 ? '+' : '-';
    return sign + sym + fmtNum(Math.abs(roundPaise));
  }

  function formatStateLabel(name, code) {
    var n = String(name || '').trim();
    var c = String(code || '').trim();
    if (n && c) return esc(n) + ' (' + esc(c) + ')';
    if (n) return esc(n);
    if (c) return 'Code ' + esc(c);
    return '';
  }

  function renderThermal(sale, settings, paperClass) {
    var rawSym = settings.currency_symbol || 'Rs.';
    var sym = esc(rawSym === 'Rs.' || /^[A-Za-z.]+$/.test(rawSym) ? rawSym + ' ' : rawSym);
    var isInter = sale.supply_type === 'inter';
    var noGst = Boolean(sale.no_gst);
    var itemsHtml = sale.items.map(function (it) {
      return (
        '<div class="rcpt-item">' +
          '<div class="rcpt-item-name">' + esc(it.name) +
            (!noGst && it.gst_rate_bps > 0 ? ' <span class="rcpt-muted">[' + fmtPct(it.gst_rate_bps) + ']</span>' : '') +
          '</div>' +
          '<div class="rcpt-item-row">' +
            '<span>' + fmtQty(it.qty) + ' ' + esc(it.unit) + ' x ' + fmtNum(it.unit_price_paise) +
            (it.line_discount_paise > 0 ? ' (-' + fmtNum(it.line_discount_paise) + ')' : '') + '</span>' +
            '<span class="rcpt-num">' + fmtNum(it.total_paise) + '</span>' +
          '</div>' +
        '</div>'
      );
    }).join('');

    var taxHtml = '';
    if (!noGst) {
      if (isInter) {
        taxHtml = '<div class="rcpt-row"><span>IGST</span><span>' + sym + fmtNum(sale.igst_paise) + '</span></div>';
      } else {
        taxHtml =
          '<div class="rcpt-row"><span>CGST</span><span>' + sym + fmtNum(sale.cgst_paise) + '</span></div>' +
          '<div class="rcpt-row"><span>SGST</span><span>' + sym + fmtNum(sale.sgst_paise) + '</span></div>';
      }
    }

    var hsnRows = noGst ? '' : (sale.hsn_summary || []).map(function (h) {
      return (
        '<tr>' +
          '<td>' + esc(h.hsn_code) + '</td>' +
          '<td class="rcpt-num">' + fmtPct(h.gst_rate_bps) + '</td>' +
          '<td class="rcpt-num">' + fmtNum(h.taxable_paise) + '</td>' +
          '<td class="rcpt-num">' + fmtNum(h.total_tax_paise) + '</td>' +
        '</tr>'
      );
    }).join('');

    var payBreak = '';
    if (sale.payment_method === 'split') {
      payBreak =
        '<div class="rcpt-row rcpt-muted"><span>Cash / UPI / Card</span><span>' +
        fmtNum(sale.cash_paise) + ' / ' + fmtNum(sale.upi_paise) + ' / ' + fmtNum(sale.card_paise) +
        '</span></div>';
    } else if (sale.payment_method === 'cash' && sale.tendered_paise > 0) {
      payBreak =
        '<div class="rcpt-row"><span>Cash Tendered</span><span>' + sym + fmtNum(sale.tendered_paise) + '</span></div>' +
        '<div class="rcpt-row"><span>Change Returned</span><span>' + sym + fmtNum(sale.change_paise) + '</span></div>';
    }
    if ((sale.balance_due_paise || 0) > 0 || sale.payment_method === 'credit' || sale.payment_method === 'partial') {
      payBreak +=
        '<div class="rcpt-row"><span>Amount Paid</span><span>' + sym + fmtNum(sale.paid_amount_paise || 0) + '</span></div>' +
        '<div class="rcpt-row"><span><strong>Balance Due</strong></span><span><strong>' + sym + fmtNum(sale.balance_due_paise || 0) + '</strong></span></div>';
    }
    var stateLabel = formatStateLabel(settings.state_name, settings.state_code);
    var isRepurchased = Boolean(sale.is_repurchased || sale.repurchased_invoice_no);

    return (
      '<div class="receipt-doc ' + paperClass + '">' +
        '<div class="rcpt-center">' +
          '<div class="rcpt-store">' + esc(settings.store_name) + '</div>' +
          (settings.store_address ? '<div class="rcpt-small">' + esc(settings.store_address) + '</div>' : '') +
          (settings.store_phone ? '<div class="rcpt-small">Ph: ' + esc(settings.store_phone) + '</div>' : '') +
          (!noGst && settings.gstin ? '<div class="rcpt-small">GSTIN: ' + esc(settings.gstin) + '</div>' : '') +
          '<div class="rcpt-title">' + (noGst ? 'ESTIMATION BILL' : 'TAX INVOICE') + '</div>' +
          (sale.status === 'voided' ? '<div class="rcpt-refund-stamp">VOIDED' + (sale.voided_at ? ' | ' + esc(sale.voided_at) : '') + '</div>' : '') +
          (sale.status === 'refunded' ? '<div class="rcpt-refund-stamp">REFUNDED' + (sale.credit_note_no ? ' | ' + esc(sale.credit_note_no) : '') + '</div>' : '') +
          (isRepurchased && sale.status === 'refunded' ? '<div class="rcpt-small"><strong>REPURCHASED</strong>' + (sale.repurchased_invoice_no ? ' (' + esc(sale.repurchased_invoice_no) + ')' : '') + '</div>' : '') +
          (sale.status === 'draft' ? '<div class="rcpt-draft-stamp">' + (noGst ? 'ESTIMATION ONLY - NO GST' : 'DRAFT - UNPAID PREVIEW') + '</div>' : '') +
        '</div>' +
        '<div class="rcpt-hr"></div>' +
        '<div class="rcpt-row"><span>Bill: <strong>' + esc(sale.invoice_no) + '</strong></span><span>' + esc(sale.created_at) + '</span></div>' +
        (sale.status === 'voided' && sale.void_reason ? '<div class="rcpt-small">Void Reason: ' + esc(sale.void_reason) + '</div>' : '') +
        (sale.status === 'refunded' && sale.refunded_at ? '<div class="rcpt-small">Refunded: ' + esc(sale.refunded_at) + '</div>' : '') +
        '<div class="rcpt-row"><span>Cashier: ' + esc(sale.cashier_name) + '</span><span>' + esc(sale.payment_method.toUpperCase()) + '</span></div>' +
        '<div class="rcpt-row"><span>Customer: ' + esc(sale.customer_name) + '</span>' +
          (sale.customer_phone ? '<span>' + esc(sale.customer_phone) + '</span>' : '<span></span>') + '</div>' +
        (!noGst && sale.customer_gstin ? '<div class="rcpt-small">Cust GSTIN: ' + esc(sale.customer_gstin) + '</div>' : '') +
        '<div class="rcpt-hr"></div>' +
        '<div class="rcpt-items">' + itemsHtml + '</div>' +
        '<div class="rcpt-hr"></div>' +
        '<div class="rcpt-row"><span>Subtotal' + (noGst ? '' : (' (' + (sale.tax_inclusive ? 'Incl. GST' : 'Excl. GST') + ')')) + '</span><span>' + sym + fmtNum(sale.subtotal_paise) + '</span></div>' +
        (sale.discount_paise > 0 ? '<div class="rcpt-row"><span>Discount</span><span>-' + sym + fmtNum(sale.discount_paise) + '</span></div>' : '') +
        (!noGst ? '<div class="rcpt-row"><span>Taxable Value</span><span>' + sym + fmtNum(sale.taxable_paise) + '</span></div>' : '') +
        taxHtml +
        (sale.round_off_paise !== 0 ? '<div class="rcpt-row"><span>Round Off</span><span>' + formatRoundOff(sym, sale.round_off_paise) + '</span></div>' : '') +
        '<div class="rcpt-hr-double"></div>' +
        '<div class="rcpt-row rcpt-grand"><span>GRAND TOTAL</span><span>' + sym + fmtNum(sale.grand_total_paise) + '</span></div>' +
        '<div class="rcpt-hr"></div>' +
        payBreak +
        (sale.notes ? '<div class="rcpt-small" style="margin-bottom:4px;">Note: ' + esc(sale.notes) + '</div>' : '') +
        (hsnRows ? (
          '<table class="rcpt-hsn">' +
            '<thead><tr><th>HSN</th><th class="rcpt-num">GST</th><th class="rcpt-num">Taxable</th><th class="rcpt-num">Tax</th></tr></thead>' +
            '<tbody>' + hsnRows + '</tbody>' +
          '</table>' +
          '<div class="rcpt-hr"></div>'
        ) : '') +
        '<div class="rcpt-center rcpt-small rcpt-footer">' +
          esc(settings.receipt_footer || 'Thank you for shopping with us!') +
          (!noGst && stateLabel ? '<div class="rcpt-muted" style="margin-top:4px;">State: ' + stateLabel + '</div>' : '') +
        '</div>' +
      '</div>'
    );
  }

  function renderA4(sale, settings) {
    var rawSym = settings.currency_symbol || 'Rs.';
    var sym = esc(rawSym === 'Rs.' || /^[A-Za-z.]+$/.test(rawSym) ? rawSym + ' ' : rawSym);
    var isInter = sale.supply_type === 'inter';
    var noGst = Boolean(sale.no_gst);
    var stateLabel = formatStateLabel(settings.state_name, settings.state_code);
    var posLabel = isInter ? 'Inter-State (IGST)' : ('Intra-State' + (stateLabel ? ' - ' + stateLabel : ' (CGST + SGST)'));
    var isRepurchased = Boolean(sale.is_repurchased || sale.repurchased_invoice_no);

    var itemRows = sale.items.map(function (it, idx) {
      return (
        '<tr>' +
          '<td>' + (idx + 1) + '</td>' +
          '<td><strong>' + esc(it.name) + '</strong><div class="a4-sub">SKU: ' + esc(it.sku) + '</div></td>' +
          (noGst ? '' : '<td>' + esc(it.hsn_code || '-') + '</td>') +
          '<td class="rcpt-num">' + fmtQty(it.qty) + ' ' + esc(it.unit) + '</td>' +
          '<td class="rcpt-num">' + fmtNum(it.unit_price_paise) + '</td>' +
          '<td class="rcpt-num">' + (it.line_discount_paise > 0 ? fmtNum(it.line_discount_paise) : '-') + '</td>' +
          (noGst ? '' : (
            '<td class="rcpt-num">' + fmtNum(it.taxable_paise) + '</td>' +
            '<td class="rcpt-num">' + fmtPct(it.gst_rate_bps) + '</td>' +
            '<td class="rcpt-num">' + fmtNum(it.cgst_paise + it.sgst_paise + it.igst_paise) + '</td>'
          )) +
          '<td class="rcpt-num"><strong>' + fmtNum(it.total_paise) + '</strong></td>' +
        '</tr>'
      );
    }).join('');

    var hsnRows = noGst ? '' : (sale.hsn_summary || []).map(function (h) {
      return (
        '<tr>' +
          '<td>' + esc(h.hsn_code) + '</td>' +
          '<td class="rcpt-num">' + fmtQty(h.total_qty) + '</td>' +
          '<td class="rcpt-num">' + fmtNum(h.taxable_paise) + '</td>' +
          '<td class="rcpt-num">' + fmtPct(h.gst_rate_bps) + '</td>' +
          (isInter
            ? '<td class="rcpt-num">' + fmtNum(h.igst_paise) + '</td>'
            : '<td class="rcpt-num">' + fmtNum(h.cgst_paise) + '</td><td class="rcpt-num">' + fmtNum(h.sgst_paise) + '</td>') +
          '<td class="rcpt-num"><strong>' + fmtNum(h.total_tax_paise) + '</strong></td>' +
        '</tr>'
      );
    }).join('');

    return (
      '<div class="receipt-doc paper-a4">' +
        '<div class="a4-header">' +
          '<div>' +
            '<div class="a4-store">' + esc(settings.store_name) + '</div>' +
            (settings.store_address ? '<div class="a4-sub">' + esc(settings.store_address) + '</div>' : '') +
            '<div class="a4-sub">Phone: ' + esc(settings.store_phone || '-') + (settings.upi_id ? ' | UPI: ' + esc(settings.upi_id) : '') + '</div>' +
            (noGst ? '' : '<div class="a4-sub"><strong>GSTIN: ' + esc(settings.gstin || 'N/A') + '</strong>' + (stateLabel ? ' | State: ' + stateLabel : '') + '</div>') +
          '</div>' +
          '<div class="a4-title-box">' +
            '<div class="a4-doc-type">' + (noGst ? 'ESTIMATION BILL' : 'TAX INVOICE') + '</div>' +
            (sale.status === 'voided' ? '<div class="rcpt-refund-stamp">VOIDED' + (sale.voided_at ? ' | ' + esc(sale.voided_at) : '') + '</div>' : '') +
            (sale.status === 'refunded' ? '<div class="rcpt-refund-stamp">REFUNDED' + (sale.credit_note_no ? ' | ' + esc(sale.credit_note_no) : '') + '</div>' : '') +
            (isRepurchased && sale.status === 'refunded' ? '<div class="a4-sub"><strong>REPURCHASED</strong>' + (sale.repurchased_invoice_no ? ' (' + esc(sale.repurchased_invoice_no) + ')' : '') + '</div>' : '') +
            (sale.status === 'draft' ? '<div class="rcpt-draft-stamp">' + (noGst ? 'ESTIMATION ONLY - NO GST' : 'DRAFT - UNPAID PREVIEW') + '</div>' : '') +
            '<div class="a4-sub">' + (noGst ? 'Estimate No: ' : 'Invoice No: ') + '<strong>' + esc(sale.invoice_no) + '</strong></div>' +
            (sale.status === 'voided' && sale.void_reason ? '<div class="a4-sub">Void Reason: ' + esc(sale.void_reason) + '</div>' : '') +
            (sale.status === 'refunded' && sale.refunded_at ? '<div class="a4-sub">Refunded At: ' + esc(sale.refunded_at) + '</div>' : '') +
            '<div class="a4-sub">Date: ' + esc(sale.created_at) + '</div>' +
            (noGst ? '' : '<div class="a4-sub">Place of Supply: ' + posLabel + '</div>') +
          '</div>' +
        '</div>' +
        '<div class="a4-parties">' +
          '<div>' +
            '<div class="a4-label">Billed To</div>' +
            '<div><strong>' + esc(sale.customer_name) + '</strong></div>' +
            (sale.customer_address ? '<div class="a4-sub">' + esc(sale.customer_address) + '</div>' : '') +
            (sale.customer_phone ? '<div class="a4-sub">Phone: ' + esc(sale.customer_phone) + '</div>' : '') +
            (!noGst && sale.customer_gstin ? '<div class="a4-sub">GSTIN: ' + esc(sale.customer_gstin) + '</div>' : '') +
          '</div>' +
          '<div style="text-align:right;">' +
            '<div class="a4-label">Payment Details</div>' +
            '<div>Method: <strong>' + esc(sale.payment_method.toUpperCase()) + '</strong></div>' +
            '<div class="a4-sub">Cashier: ' + esc(sale.cashier_name) + '</div>' +
            (sale.payment_method === 'split'
              ? '<div class="a4-sub">Cash ' + sym + fmtNum(sale.cash_paise) + ' | UPI ' + sym + fmtNum(sale.upi_paise) + ' | Card ' + sym + fmtNum(sale.card_paise) + '</div>'
              : (sale.payment_method === 'cash' && sale.tendered_paise > 0
                  ? '<div class="a4-sub">Cash Tendered: ' + sym + fmtNum(sale.tendered_paise) + ' | Change: ' + sym + fmtNum(sale.change_paise) + '</div>'
                  : '')) +
            (((sale.balance_due_paise || 0) > 0 || sale.payment_method === 'credit' || sale.payment_method === 'partial')
              ? '<div class="a4-sub"><strong>Paid: ' + sym + fmtNum(sale.paid_amount_paise || 0) + ' | Balance Due: ' + sym + fmtNum(sale.balance_due_paise || 0) + '</strong></div>'
              : '') +
          '</div>' +
        '</div>' +
        '<table class="a4-table">' +
          '<thead><tr><th>#</th><th>Description</th>' + (noGst ? '' : '<th>HSN</th>') + '<th class="rcpt-num">Qty</th><th class="rcpt-num">Rate</th><th class="rcpt-num">Disc</th>' + (noGst ? '' : '<th class="rcpt-num">Taxable</th><th class="rcpt-num">GST</th><th class="rcpt-num">Tax</th>') + '<th class="rcpt-num">Amount</th></tr></thead>' +
          '<tbody>' + itemRows + '</tbody>' +
        '</table>' +
        '<div class="a4-bottom">' +
          '<div class="a4-words-box">' +
            '<div class="a4-label">Amount in Words</div>' +
            '<div class="a4-words">' + esc(numberToIndianWords(sale.grand_total_paise)) + '</div>' +
            (sale.notes ? '<div class="a4-sub" style="margin-top:8px;"><strong>Notes:</strong> ' + esc(sale.notes) + '</div>' : '') +
            (noGst ? '' : (
              '<div class="a4-label" style="margin-top:12px;">HSN / SAC Tax Summary</div>' +
              '<table class="a4-hsn-table">' +
                '<thead><tr><th>HSN</th><th class="rcpt-num">Qty</th><th class="rcpt-num">Taxable</th><th class="rcpt-num">Rate</th>' +
                (isInter ? '<th class="rcpt-num">IGST</th>' : '<th class="rcpt-num">CGST</th><th class="rcpt-num">SGST</th>') +
                '<th class="rcpt-num">Total Tax</th></tr></thead>' +
                '<tbody>' + hsnRows + '</tbody>' +
              '</table>'
            )) +
          '</div>' +
          '<div class="a4-totals">' +
            '<div class="rcpt-row"><span>Subtotal</span><span>' + sym + fmtNum(sale.subtotal_paise) + '</span></div>' +
            (sale.discount_paise > 0 ? '<div class="rcpt-row"><span>Discount</span><span>-' + sym + fmtNum(sale.discount_paise) + '</span></div>' : '') +
            (noGst ? '' : (
              '<div class="rcpt-row"><span>Taxable Value</span><span>' + sym + fmtNum(sale.taxable_paise) + '</span></div>' +
              (isInter
                ? '<div class="rcpt-row"><span>IGST</span><span>' + sym + fmtNum(sale.igst_paise) + '</span></div>'
                : '<div class="rcpt-row"><span>CGST</span><span>' + sym + fmtNum(sale.cgst_paise) + '</span></div>' +
                  '<div class="rcpt-row"><span>SGST</span><span>' + sym + fmtNum(sale.sgst_paise) + '</span></div>')
            )) +
            (sale.round_off_paise !== 0 ? '<div class="rcpt-row"><span>Round Off</span><span>' + formatRoundOff(sym, sale.round_off_paise) + '</span></div>' : '') +
            '<div class="rcpt-row a4-grand"><span>Grand Total</span><span>' + sym + fmtNum(sale.grand_total_paise) + '</span></div>' +
          '</div>' +
        '</div>' +
        '<div class="a4-footer">' +
          '<div>' + esc(settings.receipt_footer || '') + '</div>' +
          '<div class="a4-sig">For ' + esc(settings.store_name) + '<br><br>Authorised Signatory</div>' +
        '</div>' +
      '</div>'
    );
  }

  function buildDraftSale(quote, customer, cashierName, opts) {
    opts = opts || {};
    var noGst = Boolean(opts.noGst);
    var now = new Date();
    var pad = function (n) { return String(n).padStart(2, '0'); };
    var stamp = now.getFullYear() + '-' + pad(now.getMonth() + 1) + '-' + pad(now.getDate()) +
      ' ' + pad(now.getHours()) + ':' + pad(now.getMinutes()) + ':' + pad(now.getSeconds());
    return {
      invoice_no: noGst ? 'ESTIMATE' : 'DRAFT (PRE-PAY)',
      created_at: stamp,
      cashier_name: cashierName || 'Cashier',
      customer_name: (customer && customer.name) || 'Walk-in Customer',
      customer_phone: (customer && customer.phone) || '',
      customer_gstin: noGst ? '' : ((customer && customer.gstin) || ''),
      supply_type: quote.supply_type,
      tax_inclusive: quote.tax_inclusive,
      no_gst: noGst,
      subtotal_paise: quote.subtotal_paise,
      discount_paise: quote.discount_paise,
      taxable_paise: noGst ? quote.grand_total_paise : quote.taxable_paise,
      cgst_paise: noGst ? 0 : quote.cgst_paise,
      sgst_paise: noGst ? 0 : quote.sgst_paise,
      igst_paise: noGst ? 0 : quote.igst_paise,
      total_tax_paise: noGst ? 0 : quote.total_tax_paise,
      round_off_paise: quote.round_off_paise,
      grand_total_paise: quote.grand_total_paise,
      payment_method: 'PENDING',
      cash_paise: 0,
      upi_paise: 0,
      card_paise: 0,
      tendered_paise: 0,
      change_paise: 0,
      status: 'draft',
      items: (quote.lines || []).map(function (l) {
        return {
          sku: l.sku,
          name: l.name,
          hsn_code: noGst ? '' : l.hsn_code,
          unit: l.unit,
          qty: l.qty,
          unit_price_paise: l.unit_price_paise,
          line_discount_paise: (l.line_discount_paise || 0) + (l.bill_discount_share_paise || 0),
          gst_rate_bps: noGst ? 0 : l.gst_rate_bps,
          taxable_paise: noGst ? l.total_paise : l.taxable_paise,
          cgst_paise: noGst ? 0 : l.cgst_paise,
          sgst_paise: noGst ? 0 : l.sgst_paise,
          igst_paise: noGst ? 0 : l.igst_paise,
          total_paise: l.total_paise
        };
      }),
      hsn_summary: noGst ? [] : (quote.hsn_summary || [])
    };
  }

  global.PosPrint = {
    renderReceipt: function (sale, settings, paperSize) {
      if (paperSize === '58mm') return renderThermal(sale, settings, 'paper-58mm');
      if (paperSize === 'a4') return renderA4(sale, settings);
      return renderThermal(sale, settings, 'paper-80mm');
    },
    renderDraftReceipt: function (quote, settings, customer, cashierName, paperSize, opts) {
      return global.PosPrint.renderReceipt(buildDraftSale(quote, customer, cashierName, opts), settings, paperSize);
    },
    printReceipt: function (sale, settings, paperSize) {
      var target = document.getElementById('print-zone');
      if (!target) return;
      target.innerHTML = global.PosPrint.renderReceipt(sale, settings, paperSize);
      document.body.setAttribute('data-print-size', paperSize || '80mm');
      window.print();
    },
    printDraftReceipt: function (quote, settings, customer, cashierName, paperSize, opts) {
      global.PosPrint.printReceipt(buildDraftSale(quote, customer, cashierName, opts), settings, paperSize);
    },
    fmtNum: fmtNum,
    fmtPct: fmtPct,
    fmtQty: fmtQty,
    addCommas: addCommas
  };
})(window);

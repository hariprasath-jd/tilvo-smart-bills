const { test, expect } = require('./fixtures');

test('a saved stock-in bill can be corrected, and products show their supplier', async ({ page, login }) => {
  await login();
  const ids = await page.evaluate(async () => {
    const ps = await window.PosApi.listProducts({});
    await window.PosApi.createStockPurchase({
      bill_no: 'UI-1', supplier_name: 'Lotus Wholesale', initial_paid_paise: null, payment_method: 'cash',
      items: [{ product_id: ps[0].id, qty: 5, unit_cost_paise: 1000, update_product_cost: true }],
    });
    return ps.slice(0, 2).map((p) => ({ id: p.id, sku: p.sku, name: p.name, stock: p.stock_qty }));
  });
  const stock = (i) => page.evaluate(async (id) => (await window.PosApi.listProducts({})).find((p) => p.id === id).stock_qty, ids[i].id);

  await page.click('.nav-btn[data-view="inventory"]');
  const row = page.locator('#inventory-tbody tr', { hasText: ids[0].sku });
  await expect(row).toContainText('Lotus Wholesale');
  await page.click('[data-inv-tab="purchases"]');
  const bill = page.locator('#purchases-tbody tr', { hasText: 'UI-1' });
  await bill.getByRole('button', { name: 'Edit' }).click();
  await expect(page.locator('.modal-head h3')).toHaveText('Edit Stock-In Bill UI-1');
  await expect(page.locator('#po-init-paid')).toBeHidden();

  // Below what is paid already: refused, and the work stays on screen.
  await page.fill('.po-row-qty', '1');
  await page.click('#btn-po-save');
  await expect(page.getByText('is already paid on this bill')).toBeVisible();

  await page.fill('.po-row-qty', '6');
  await page.fill('#po-find', ids[1].sku);
  await page.click('#btn-po-add-row');
  await page.locator('#po-lines-tbody tr').nth(1).locator('.po-row-qty').fill('3');
  await page.locator('#po-lines-tbody tr').nth(1).locator('.po-row-cost').fill('20');
  await expect(page.locator('#po-grand-due')).toContainText('70.00');
  await page.click('#btn-po-save');
  await expect(page.getByText('updated. Rs. 70.00 is due.')).toBeVisible();
  await expect(bill).toContainText('Partial');
  expect(await stock(0)).toBe(ids[0].stock + 6);
  expect(await stock(1)).toBe(ids[1].stock + 3);

  await page.locator('.toast').getByRole('button', { name: 'Pay Due' }).click();
  await expect(page.locator('#pop-amt')).toBeVisible();
});

test('a product that was switched off stays on the bill when it is edited', async ({ page, login }) => {
  await login();
  const p = await page.evaluate(async () => {
    const ps = await window.PosApi.listProducts({});
    await window.PosApi.createStockPurchase({
      bill_no: 'UI-2', supplier_name: 'Lotus Wholesale', items: [ps[0], ps[1]].map((x) => ({ product_id: x.id, qty: 2, unit_cost_paise: 1000 })),
    });
    await window.PosApi.upsertProduct(Object.assign({}, ps[0], { active: false }));
    return ps[0];
  });
  await page.click('.nav-btn[data-view="inventory"]');
  await page.click('[data-inv-tab="purchases"]');
  await page.locator('#purchases-tbody tr', { hasText: 'UI-2' }).getByRole('button', { name: 'Details' }).click();
  await page.click('#btn-po-edit-bill');
  await expect(page.locator('#po-lines-tbody tr')).toHaveCount(2);
  await expect(page.locator('#po-lines-tbody')).toContainText(p.name);
  await page.click('#btn-po-save');
  await expect(page.getByText('Stock-in bill UI-2 updated')).toBeVisible();
});

test('adding stock shows the total due to the supplier', async ({ page, login }) => {
  await login();
  const sku = await page.evaluate(async () => {
    const ps = await window.PosApi.listProducts({});
    await window.PosApi.upsertSupplier({ name: 'Owed Traders', phone: '', gstin: '', address: '', notes: '', opening_balance_paise: 5000 });
    await window.PosApi.createStockPurchase({ bill_no: 'D-1', supplier_name: 'Owed Traders', initial_paid_paise: 0, items: [{ product_id: ps[0].id, qty: 1, unit_cost_paise: 10000 }] });
    await window.PosApi.createStockPurchase({ bill_no: 'D-2', supplier_name: 'Clear Traders', items: [{ product_id: ps[0].id, qty: 1, unit_cost_paise: 10000 }] });
    return ps[0].sku;
  });
  await page.click('.nav-btn[data-view="inventory"]');
  await page.click('#btn-prod-add');
  const total = page.locator('#po-sup-total');
  await expect(total).toBeHidden();
  await page.fill('#po-sup-name', 'owed traders');
  await expect(total).toHaveText('Rs. 150.00');
  await page.fill('#po-find', sku);
  await page.click('#btn-po-add-row');
  await page.fill('.po-row-cost', '40');
  await page.fill('#po-init-paid', '10');
  await expect(total).toHaveText('Rs. 180.00');
  await page.fill('#po-sup-name', 'Clear Traders');
  await expect(total).toHaveText('Rs. 30.00');
  await page.fill('#po-sup-name', 'Someone New');
  await expect(total).toBeHidden();
  await page.click('.modal-foot [data-close-modal]');
  if (await page.locator('#tcf-ok').isVisible()) await page.click('#tcf-ok');

  // While editing, the bill's own due is not counted twice.
  await page.click('[data-inv-tab="purchases"]');
  await page.locator('#purchases-tbody tr', { hasText: 'D-1' }).getByRole('button', { name: 'Edit' }).click();
  await expect(total).toHaveText('Rs. 150.00');
});

test('a stock-in bill can have several extra expenses', async ({ page, login }) => {
  await login();
  const sku = await page.evaluate(async () => (await window.PosApi.listProducts({}))[0].sku);
  await page.click('.nav-btn[data-view="inventory"]');
  await page.click('#btn-prod-add');
  await page.fill('#po-sup-name', 'Importer');
  await page.fill('#po-bill-no', 'EX-1');
  await page.fill('#po-find', sku);
  await page.click('#btn-po-add-row');
  await page.fill('.po-row-cost', '100');
  const rows = page.locator('.po-extra');
  await expect(rows.locator('.po-extra-del')).toBeHidden();
  const fill = async (i, note, amt) => {
    await rows.nth(i).locator('.po-extra-note').fill(note);
    await rows.nth(i).locator('.po-extra-amt').fill(amt);
  };
  await fill(0, 'Transport', '50');
  await page.click('#btn-po-extra-add');
  await fill(1, 'Loading', '20');
  await page.click('#btn-po-extra-add');
  await fill(2, 'Packing', '');
  await expect(page.locator('#po-grand-total')).toHaveText('Rs. 170.00');
  await page.click('#btn-po-save');
  await expect(page.getByText('Enter the amount for Packing, or clear it')).toBeVisible();
  await rows.nth(2).locator('.po-extra-del').click();
  await page.click('#btn-po-save');
  await expect(page.getByText('Stock-in bill EX-1 saved')).toBeVisible();

  await page.click('[data-inv-tab="purchases"]');
  await page.locator('#purchases-tbody tr', { hasText: 'EX-1' }).getByRole('button', { name: 'Details' }).click();
  await expect(page.locator('.modal-body tr', { hasText: 'Transport' })).toContainText('Rs. 50.00');
  await expect(page.locator('.modal-body tr', { hasText: 'Loading' })).toContainText('Rs. 20.00');
  await page.click('#btn-po-edit-bill');
  await expect(rows).toHaveCount(2);
  await rows.nth(0).locator('.po-extra-del').click();
  await expect(rows.locator('.po-extra-note')).toHaveValue('Loading');
  await expect(page.locator('#po-grand-total')).toHaveText('Rs. 120.00');
});

test('a stock-in bill can be rounded off', async ({ page, login }) => {
  await login();
  const sku = await page.evaluate(async () => (await window.PosApi.listProducts({}))[0].sku);
  await page.click('.nav-btn[data-view="inventory"]');
  await page.click('[data-inv-tab="purchases"]');
  await page.click('#btn-prod-add');
  await page.fill('#po-sup-name', 'Rounder');
  await page.fill('#po-bill-no', 'RO-1');
  await page.fill('#po-find', sku);
  await page.click('#btn-po-add-row');
  await page.fill('.po-row-cost', '100.40');
  const total = page.locator('#po-grand-total');
  const round = page.locator('#po-round');
  await expect(round).toBeHidden();
  await page.check('#po-round-on');
  await expect(round).toHaveValue('-0.40');
  await expect(total).toHaveText('Rs. 100.00');
  await page.fill('.po-row-cost', '100.60'); // follows the bill
  await expect(round).toHaveValue('0.40');
  await expect(total).toHaveText('Rs. 101.00');
  await page.fill('#po-round', '20');
  await page.click('#btn-po-save');
  await expect(page.getByText('Round off can be at most')).toBeVisible();
  await page.fill('#po-round', '-0.60'); // as the supplier rounded it
  await expect(total).toHaveText('Rs. 100.00');
  await page.click('#btn-po-save');
  const bill = page.locator('#purchases-tbody tr', { hasText: 'RO-1' });
  await expect(bill).toContainText('Rs. 100.00');
  await bill.getByRole('button', { name: 'Edit' }).click();
  await expect(round).toHaveValue('-0.60');
  await expect(total).toHaveText('Rs. 100.00');
  await page.uncheck('#po-round-on');
  await expect(total).toHaveText('Rs. 100.60');
});

test('the details of a saved supplier cannot be typed over on a bill', async ({ page, login }) => {
  await login();
  const id = await page.evaluate(async () => {
    await window.PosApi.upsertSupplier({ name: 'Saved Traders', phone: '9876543210', gstin: '', address: 'Market Road', notes: '' });
    return (await window.PosApi.listSuppliers('')).find((s) => s.name === 'Saved Traders').id;
  });
  await page.click('.nav-btn[data-view="inventory"]');
  await page.click('#btn-prod-add');
  const fields = ['#po-sup-name', '#po-sup-phone', '#po-sup-gstin', '#po-sup-addr'];
  for (const f of fields) await expect(page.locator(f)).toBeEnabled();
  await page.selectOption('#po-sup-pick', String(id));
  for (const f of fields) await expect(page.locator(f)).toBeDisabled();
  await expect(page.locator('#po-sup-name')).toHaveValue('Saved Traders');
  await expect(page.locator('#po-sup-phone')).toHaveValue('9876543210');
  await page.selectOption('#po-sup-pick', '');
  for (const f of fields) await expect(page.locator(f)).toBeEnabled();
  await expect(page.locator('#po-sup-name')).toHaveValue('');

  await page.selectOption('#po-sup-pick', String(id));
  await page.fill('#po-find', await page.evaluate(async () => (await window.PosApi.listProducts({}))[0].sku));
  await page.click('#btn-po-add-row');
  await page.fill('#po-bill-no', 'SV-1');
  await page.click('#btn-po-save');
  await expect(page.getByText('Stock-in bill SV-1 saved')).toBeVisible();
  await page.click('[data-inv-tab="purchases"]');
  const bill = page.locator('#purchases-tbody tr', { hasText: 'SV-1' });
  await expect(bill).toContainText('9876543210');
  await bill.getByRole('button', { name: 'Edit' }).click();
  await expect(page.locator('#po-sup-name')).toBeDisabled();
});

test('GST on a stock-in bill: on the total, or as per each product', async ({ page, login }) => {
  await login();
  const sku = await page.evaluate(async () => (await window.PosApi.listProducts({})).find((p) => p.gst_rate_bps === 1800).sku);
  await page.click('.nav-btn[data-view="inventory"]');
  await page.click('[data-inv-tab="purchases"]');
  await page.click('#btn-prod-add');
  await page.fill('#po-sup-name', 'Taxed');
  await page.fill('#po-bill-no', 'GS-1');
  await page.fill('#po-find', sku);
  await page.click('#btn-po-add-row');
  await page.fill('.po-row-cost', '100');
  const total = page.locator('#po-grand-total');
  const rowGst = page.locator('.po-row-gst');
  await expect(total).toHaveText('Rs. 100.00');
  await expect(rowGst).toBeHidden();

  await page.selectOption('#po-gst-mode', 'total');
  await page.click('#btn-po-save');
  await expect(page.getByText('Enter the GST, or choose No GST')).toBeVisible();
  await page.fill('#po-gst-value', '5');
  await expect(total).toHaveText('Rs. 105.00');
  await page.selectOption('#po-gst-type', 'flat');
  await page.fill('#po-gst-value', '7.25');
  await expect(total).toHaveText('Rs. 107.25');
  await page.fill('#po-gst-value', '50');
  await page.click('#btn-po-save');
  await expect(page.getByText('GST must be between 0% and 40% of the items')).toBeVisible();

  await page.selectOption('#po-gst-mode', 'product');
  await expect(page.locator('#po-gst-value')).toBeHidden();
  await expect(rowGst).toHaveValue('18'); // the product's own rate
  await expect(total).toHaveText('Rs. 118.00');
  await rowGst.fill('12'); // the supplier's bill says otherwise
  await expect(page.locator('#po-sum-gst')).toHaveText('Rs. 12.00');
  await page.click('#btn-po-save');
  const bill = page.locator('#purchases-tbody tr', { hasText: 'GS-1' });
  await expect(bill).toContainText('Rs. 112.00');

  await bill.getByRole('button', { name: 'Details' }).click();
  await expect(page.locator('.modal-body tr', { hasText: 'as per each product' })).toContainText('Rs. 12.00');
  await page.click('#btn-po-edit-bill');
  await expect(rowGst).toHaveValue('12');
  await page.selectOption('#po-gst-mode', 'total');
  await page.selectOption('#po-gst-type', 'flat');
  await page.fill('#po-gst-value', '20');
  await page.click('#btn-po-save');
  await expect(bill).toContainText('Rs. 120.00');
  await bill.getByRole('button', { name: 'Edit' }).click();
  await expect(page.locator('#po-gst-value')).toHaveValue('20.00');
  await expect(page.locator('#po-gst-type')).toHaveValue('flat');
  await expect(total).toHaveText('Rs. 120.00');
});

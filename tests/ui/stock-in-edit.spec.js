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

test('adding stock shows what is already due to the supplier', async ({ page, login }) => {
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
  const note = page.locator('#po-sup-due');
  await expect(note).toBeHidden();
  await page.fill('#po-sup-name', 'owed traders');
  await expect(note).toHaveText('Rs. 150.00 is already due to Owed Traders');
  await page.fill('#po-find', sku);
  await page.click('#btn-po-add-row');
  await page.fill('.po-row-cost', '40');
  await page.fill('#po-init-paid', '10');
  await expect(page.locator('#po-sup-before')).toHaveText('Rs. 150.00');
  await expect(page.locator('#po-sup-after')).toHaveText('Rs. 180.00');
  await page.fill('#po-sup-name', 'Clear Traders');
  await expect(note).toHaveText('Nothing is due to Clear Traders');
  await expect(page.locator('#po-sup-after')).toBeHidden();
  await page.fill('#po-sup-name', 'Someone New');
  await expect(note).toBeHidden();
  await page.click('.modal-foot [data-close-modal]');
  if (await page.locator('#tcf-ok').isVisible()) await page.click('#tcf-ok');

  // While editing, the bill's own due is not counted twice.
  await page.click('[data-inv-tab="purchases"]');
  await page.locator('#purchases-tbody tr', { hasText: 'D-1' }).getByRole('button', { name: 'Edit' }).click();
  await expect(note).toHaveText('Rs. 50.00 is already due to Owed Traders, without this bill');
  await expect(page.locator('#po-sup-after')).toHaveText('Rs. 150.00');
});

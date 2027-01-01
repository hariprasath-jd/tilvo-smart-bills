const { test, expect } = require('./fixtures');

test('numbers have Indian commas, and number boxes show them until they are clicked', async ({ page, login }) => {
  await login();
  const p = await page.evaluate(async () => {
    const x = (await window.PosApi.listProducts({}))[0];
    await window.PosApi.createStockPurchase({ bill_no: 'C-1', supplier_name: 'Comma Traders', items: [{ product_id: x.id, qty: 125000, unit_cost_paise: 100 }] });
    return (await window.PosApi.listProducts({})).find((y) => y.id === x.id);
  });
  expect(p.stock_qty).toBeGreaterThan(125000);
  await page.click('.nav-btn[data-view="inventory"]');
  await expect(page.locator('#inventory-tbody')).toContainText(/1,25,\d{3}/);

  await page.click('#btn-prod-add');
  await page.fill('#po-sup-name', 'Comma Traders');
  await page.fill('#po-bill-no', 'C-2');
  await page.fill('#po-find', p.sku);
  await page.click('#btn-po-add-row');
  const cost = page.locator('#modal-root .po-row-cost');
  await page.evaluate(() => { window.changes = 0; document.addEventListener('change', (e) => { if (e.target.matches('.po-row-cost')) window.changes += 1; }, true); });
  const clickSelects = async (text) => {
    await cost.click();
    await expect.poll(() => page.evaluate(() => String(window.getSelection()))).toBe(text);
  };
  await clickSelects((p.cost_paise / 100).toFixed(2));
  await page.keyboard.type('123456.5');
  await page.keyboard.press('Tab');
  await expect(cost).toHaveValue('1,23,456.5');
  expect(await cost.evaluate((el) => el.value)).toBe('123456.5'); // what the app reads
  await expect(page.locator('#po-grand-total')).toHaveText('Rs. 1,23,456.50');

  await cost.click();
  await expect(cost).toHaveValue('123456.5');
  await expect(cost).toBeFocused();
  await page.keyboard.press('ArrowUp');
  await expect(cost).toHaveValue('123457.5');
  await page.fill('#po-notes', 'x');
  await expect(cost).toHaveValue('1,23,457.5');
  await cost.focus();
  await page.fill('#po-notes', 'y');
  expect(await page.evaluate(() => window.changes)).toBe(2); // the typing and the arrow; only looking is no change

  await clickSelects('123457.5'); // the plain number, all of it
  await page.keyboard.type('123457.50');
  await page.click('#btn-po-save');
  await expect(page.getByText('Stock-in bill C-2 saved')).toBeVisible();
  const total = await page.evaluate(async () => (await window.PosApi.listStockPurchases({})).find((b) => b.bill_no === 'C-2').total_paise);
  expect(total).toBe(12345750);

  await page.click('[data-inv-tab="purchases"]');
  await page.locator('#purchases-tbody tr', { hasText: 'C-2' }).getByRole('button', { name: 'Edit' }).click();
  await expect(cost).toHaveValue('1,23,457.50'); // also when the box arrives already filled
  const qty = page.locator('#modal-root .po-row-qty');
  for (const [box, text, other] of [[cost, '9999999.99', qty], [qty, '12500', cost], [cost, '8888888.88', qty]]) {
    await other.fill('1');
    await box.fill(text);
    await page.focus('#po-notes');
    await expect(box).toHaveValue(/,/);
    expect(await box.evaluate((el) => el.value)).toBe(text); // replaced, not added to
    expect(await box.evaluate((el) => el.scrollWidth <= el.clientWidth), text + ' is not cut off').toBe(true);
  }
  await cost.fill('');
  await page.fill('#po-notes', 'z');
  await expect(cost).toHaveValue('');
});

test('a large payment box keeps its exact amount', async ({ page, login }) => {
  await login();
  await page.evaluate(async () => {
    const x = (await window.PosApi.listProducts({}))[0];
    await window.PosApi.createStockPurchase({ bill_no: 'C-3', supplier_name: 'Comma Traders', initial_paid_paise: 0, items: [{ product_id: x.id, qty: 1, unit_cost_paise: 25000075 }] });
  });
  await page.click('.nav-btn[data-view="inventory"]');
  await page.click('[data-inv-tab="purchases"]');
  await page.locator('#purchases-tbody tr', { hasText: 'C-3' }).getByRole('button', { name: 'Pay Due' }).click();
  const amt = page.locator('#pop-amt');
  await amt.evaluate((el) => el.blur());
  await expect(amt).toHaveValue('2,50,000.75');
  await amt.evaluate((el) => { el.value = '250001'; }); // set by the app while nobody is in it
  await expect(amt).toHaveValue('2,50,001');
  expect(await amt.evaluate((el) => el.value)).toBe('250001');
  await amt.fill('250000.75');
  await page.click('.modal-foot .btn-primary');
  await expect(page.locator('#purchases-tbody tr', { hasText: 'C-3' })).toContainText(/paid/i);
});

test('a cart quantity changed with the arrow keys is the one that is billed', async ({ page, login }) => {
  await login();
  await page.locator('.prod-card:not([disabled])').first().click();
  const qty = page.locator('#cart-items [data-qinp]').first();
  const total = async () => Number((await page.locator('#sum-grand').textContent()).replace('Rs. ', '').replace(/,/g, ''));
  await expect.poll(total).toBeGreaterThan(0);
  const one = await total();
  await qty.focus();
  await page.keyboard.press('ArrowUp');
  await page.keyboard.press('Tab');
  await expect(qty).toHaveValue('2');
  await expect.poll(total).toBeGreaterThan(one * 1.5);
});

const { test, expect } = require('./fixtures');

test('price history shows who changed a selling or cost price, and where', async ({ page, login }) => {
  await login();
  const p = await page.evaluate(async () => {
    const [a, b] = await window.PosApi.listProducts({});
    await window.PosApi.upsertProduct(Object.assign({}, a, { price_paise: 250000, cost_paise: 200000 }));
    await window.PosApi.upsertProduct(Object.assign({}, a, { price_paise: 275000, cost_paise: 200000 }));
    await window.PosApi.createStockPurchase({ bill_no: 'PH-1', supplier_name: 'S', items: [{ product_id: a.id, qty: 1, unit_cost_paise: 150000, update_product_cost: true }] });
    await window.PosApi.upsertProduct(Object.assign({}, b, { price_paise: b.price_paise + 100 }));
    return { a, b };
  });
  await page.click('.nav-btn[data-view="inventory"]');
  const rows = page.locator('#ph-rows tr');

  // One product
  await page.locator('#inventory-tbody tr', { hasText: p.a.sku }).getByRole('button', { name: 'Price history of' }).click();
  await expect(rows).toHaveCount(3);
  await expect(rows.nth(0)).toContainText('Stock-In Bill');
  await expect(rows.nth(0)).toContainText('PH-1');
  await expect(rows.nth(0)).toContainText('Rs. 2,000.00 \u2192 Rs. 1,500.00');
  await expect(rows.nth(0)).toContainText('25%');
  await expect(rows.nth(1)).toContainText('Rs. 2,500.00 \u2192 Rs. 2,750.00');
  await expect(rows.nth(1)).toContainText('Store Owner');
  await expect(page.locator('.ph-now')).toContainText('Rs. 2,750.00');
  await expect(page.locator('#ph-cost')).toHaveText('Rs. 1,500.00');
  await page.selectOption('#ph-kind', 'price');
  await expect(rows).toHaveCount(2);
  await page.fill('#ph-to', '2020-01-01');
  await expect(page.locator('#ph-rows')).toHaveText('No price changes match.');
  await page.keyboard.press('Escape');

  // All products
  await page.click('#btn-price-history');
  await expect(rows).toHaveCount(4);
  await page.fill('#ph-search', p.b.sku);
  await expect(rows).toHaveCount(1);
  await expect(rows).toContainText(p.b.name);
  await page.fill('#ph-search', 'no such product');
  await expect(page.locator('#ph-rows')).toHaveText('No price changes match.');
});

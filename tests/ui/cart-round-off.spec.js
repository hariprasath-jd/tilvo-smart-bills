const { test, expect } = require('./fixtures');

test('round off can be switched for one bill, and stays with it', async ({ page, login }) => {
  await login();
  const name = await page.evaluate(async () => {
    const p = (await window.PosApi.listProducts({}))[0];
    await window.PosApi.upsertProduct(Object.assign({}, p, { price_paise: 10040, gst_rate_bps: 0 }));
    return p.name;
  });
  await page.reload();
  const card = page.locator('.prod-card', { hasText: name }).first();
  const total = page.locator('#sum-grand');
  const round = page.locator('#cart-round');
  await expect(card).toContainText('100.40');
  await card.click();
  await expect(total).toHaveText('Rs. 100.00');
  await expect(round).toBeChecked(); // the store setting
  await round.click();
  await expect(total).toHaveText('Rs. 100.40');

  await page.reload(); // an unfinished bill comes back as it was
  await expect(total).toHaveText('Rs. 100.40');
  await expect(round).not.toBeChecked();

  await page.click('#btn-cart-hold');
  await expect(page.getByText(/Bill parked as/)).toBeVisible();
  await expect(round).toBeChecked(); // the next bill starts from the setting
  await page.locator('#cart-tabs .bill-tab.held').first().click();
  await expect(total).toHaveText('Rs. 100.40');
  await expect(round).not.toBeChecked();

  await page.click('#btn-cart-pay');
  await expect(page.locator('#modal-root')).toContainText('100.40');
});

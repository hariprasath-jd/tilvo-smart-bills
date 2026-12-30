const { test, expect } = require('./fixtures');

test('saving a barcode that another product uses asks first', async ({ page, login }) => {
  await login();
  await page.click('.nav-btn[data-view=inventory]');
  const rows = page.locator('#inventory-tbody tr');
  const barcode = (await rows.nth(0).locator('.mono').allInnerTexts()).filter((t) => /^\d{8,}$/.test(t.trim()))[0].trim();
  await rows.nth(1).locator('[data-edit-prod]').click();
  let saves = 0;
  page.on('request', (r) => { if (r.method() === 'POST' && /products\/upsert|products$/.test(r.url())) saves += 1; });

  await page.click('#mp-save'); // its own barcode, unchanged: no question
  await expect(page.locator('#mp-save')).toHaveCount(0);
  await rows.nth(1).locator('[data-edit-prod]').click();
  await page.fill('#mp-bc', barcode);
  await page.click('#mp-save');
  await expect(page.locator('#tilvo-confirm-overlay')).toContainText('already uses this barcode');
  await expect(page.locator('#tcf-cancel')).toBeFocused();
  const before = saves;
  await page.click('#tcf-cancel');
  await expect(page.locator('#mp-bc')).toHaveValue(barcode);
  expect(saves).toBe(before);
  await page.click('#mp-save');
  await page.click('#tcf-ok');
  await expect(page.locator('#mp-save')).toHaveCount(0);
});

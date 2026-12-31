const { test, expect } = require('./fixtures');

const openTab = async (page, tab) => {
  await page.click('.nav-btn[data-view="settings"]');
  await page.click(`[data-set-tab="${tab}"]`);
};

const addFirstProduct = async (page) => {
  await page.locator('#pos-product-grid [data-add-id]').first().click();
  await expect(page.locator('#cart-items .cart-empty')).toHaveCount(0);
};

test('the screen locks when unused, keeps the bill, and unlocks with the password', async ({ page, login }) => {
  await login();
  await openTab(page, 'store');
  await page.fill('#set-auto-lock', '1');
  await page.click('#btn-save-settings');
  await expect(page.locator('.toast', { hasText: 'Store settings saved' })).toBeVisible();
  await page.click('.nav-btn[data-view="pos"]');
  await addFirstProduct(page);
  const cart = await page.locator('#cart-items').innerText();
  const oldToken = await page.evaluate(() => localStorage.getItem('tilvosmartbills_session_token'));

  await page.evaluate(() => { const now = Date.now; Date.now = () => now() + 61000; });
  await expect(page.locator('#lock-screen')).toBeVisible({ timeout: 8000 });
  // The old session is really over, and shortcuts do not reach the bill.
  await expect.poll(() => page.evaluate((t) => fetch('/api/settings', { headers: { 'X-Auth-Token': t } }).then((r) => r.status), oldToken)).toBe(401);
  await page.keyboard.press('Escape');
  await page.keyboard.press('F8');
  await expect(page.locator('#lock-screen')).toBeVisible();
  await expect(page.locator('#modal-root .modal')).toHaveCount(0);

  await page.fill('#lock-password', 'wrong');
  await page.keyboard.press('Enter');
  await expect(page.locator('#lock-error')).toBeVisible();
  await page.fill('#lock-password', 'admin123');
  await page.keyboard.press('Enter');
  await expect(page.locator('#lock-screen')).toBeHidden();
  expect(await page.locator('#cart-items').innerText()).toBe(cart);
  await page.keyboard.press('F8');
  await expect(page.locator('#modal-root .modal')).toBeVisible();
});

test('opening the app again after a long break asks for the password', async ({ page, login }) => {
  await login();
  await openTab(page, 'store');
  await page.fill('#set-auto-lock', '5');
  await page.click('#btn-save-settings');
  await expect(page.locator('.toast', { hasText: 'Store settings saved' })).toBeVisible();
  await page.reload();
  await expect(page.locator('#pos-product-grid [data-add-id]').first()).toBeVisible();
  await expect(page.locator('#lock-screen')).toBeHidden();

  await page.addInitScript(() => localStorage.setItem('tilvosmartbills_last_active', String(Date.now() - 6 * 60000)));
  await page.reload();
  await expect(page.locator('#lock-screen')).toBeVisible();
  await page.click('#btn-lock-switch');
  await expect(page.locator('#login-form')).toBeVisible();
});

test('a cashier changes their own password', async ({ page, login }) => {
  await login('cashier');
  await openTab(page, 'account');
  await page.fill('#my-pw-old', 'cashier123');
  await page.fill('#my-pw-new', 'fresh-pass-1');
  await page.fill('#my-pw-new2', 'fresh-pass-1');
  await page.click('#btn-my-password');
  await expect(page.locator('.toast', { hasText: 'Password changed' })).toBeVisible();
  await page.click('#btn-logout');
  await page.fill('#login-username', 'cashier');
  await page.fill('#login-password', 'fresh-pass-1');
  await page.click('#login-submit');
  await expect(page.locator('#app-shell')).toBeVisible();
});

test('cashier limits set by the owner hold on the billing screen', async ({ page, login }) => {
  await login();
  await openTab(page, 'store');
  await page.fill('#set-cash-disc', '10');
  await page.locator('#set-cash-gst').uncheck();
  await page.click('#btn-save-settings');
  await expect(page.locator('.toast', { hasText: 'Store settings saved' })).toBeVisible();
  await page.click('#btn-logout');

  await login('cashier');
  await addFirstProduct(page);
  await expect(page.locator('#toggle-no-gst')).toBeDisabled();
  await expect(page.locator('#toggle-tax-mode')).toBeDisabled();
  await page.selectOption('#cart-disc-type', 'percent');
  await page.fill('#cart-disc-value', '25');
  await page.locator('#cart-disc-value').blur();
  await expect(page.locator('#sum-discount')).not.toHaveText(/ 0\.00$/);
  await page.keyboard.press('F8');
  await expect(page.locator('.toast', { hasText: 'up to 10% discount' })).toBeVisible();
  await expect(page.locator('#modal-root .modal')).toHaveCount(0);
  await page.fill('#cart-disc-value', '10');
  await page.locator('#cart-disc-value').blur();
  await page.waitForTimeout(500);
  await page.keyboard.press('F8');
  await expect(page.locator('#modal-root .modal')).toBeVisible();
});

test('editing a product with an unusual GST rate keeps that rate', async ({ page, login }) => {
  await login();
  const id = await page.evaluate(async () => {
    const headers = { 'X-Auth-Token': localStorage.getItem('tilvosmartbills_session_token'), 'Content-Type': 'application/json' };
    const body = JSON.stringify({ sku: 'GOLD-1', name: 'Rough Stone', category: 'Test', price_paise: 10000, gst_rate_bps: 25 });
    return (await fetch('/api/products/upsert', { method: 'POST', headers, body })).json().then((p) => p.id);
  });
  await page.click('.nav-btn[data-view="inventory"]');
  await page.locator(`[data-edit-prod="${id}"], [data-edit-id="${id}"]`).first().click();
  await expect(page.locator('#mp-gst')).toHaveValue('25');
  await expect(page.locator('#mp-gst option[value="4000"]')).toHaveCount(1);
});

test('the backup tab says when backups would be lost with the computer', async ({ page, login }) => {
  await login('suadmin');
  await openTab(page, 'backup');
  await expect(page.locator('#backup-pw-badge')).toHaveText('Not set');
  await page.fill('#bk-pw-new', 'blue-lotus-42');
  await page.fill('#bk-pw-own', 'suadmin123');
  await page.click('#btn-backup-pw');
  await expect(page.locator('#backup-pw-badge')).toHaveText('Set');
});

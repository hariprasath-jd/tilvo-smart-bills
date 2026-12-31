const { test, expect } = require('./fixtures');
test('typing at sign-in is not interrupted', async ({ page, appUrl }) => {
  for (let i = 0; i < 5; i++) {
    await page.goto(appUrl);
    await page.fill('#login-username', 'admin');
    await page.focus('#login-password');
    await page.keyboard.type('admin123', { delay: 25 });
    await expect(page.locator('#login-username')).toHaveValue('admin');
    await expect(page.locator('#login-password')).toHaveValue('admin123');
  }
});
test('username gets focus when nobody is typing', async ({ page, appUrl }) => {
  await page.goto(appUrl);
  await expect(page.locator('#login-username')).toBeFocused();
});
test('lost reply then restart does not bill twice', async ({ page, login }) => {
  await login();
  await page.locator('#pos-product-grid [data-add-id]').first().click();
  const ids = [], invs = [];
  let drop = true;
  await page.route('**/api/checkout', async (route) => {
    ids.push(route.request().postDataJSON().client_request_id);
    // Same relay settings as fixtures.js
    const headers = { ...route.request().headers(), connection: 'close' };
    const r = await route.fetch({ headers, timeout: 4000, maxRetries: 1 });
    const json = await r.json();
    invs.push(json.invoice_no);
    if (drop) return route.abort(); // saved, but the reply is lost
    return route.fulfill({ status: r.status(), json });
  });
  const pay = async () => {
    await page.keyboard.press('F8');
    await page.locator('#modal-root .modal').waitFor();
    const next = page.locator('#modal-root .modal-foot .btn-primary');
    if (!(await page.locator('#confirm-pay-btn').count())) await next.click();
    await page.click('#confirm-pay-btn');
  };
  await page.waitForTimeout(500);
  await pay();
  await expect(page.locator('#connection-banner')).toBeVisible();
  drop = false; const before = ids.length;
  await page.reload();
  await expect(page.locator('#tilvo-confirm-overlay')).toBeVisible();
  await page.click('#tcf-ok');
  await page.waitForTimeout(500);
  await pay();
  await expect(page.locator('#receipt-stage')).toBeVisible();
  expect(ids.length).toBeGreaterThan(before);
  expect(new Set(ids).size).toBe(1);
  expect(new Set(invs).size).toBe(1);
});
test('report window blocks the app and hands focus back', async ({ page, login }) => {
  await login();
  await page.evaluate(() => setTimeout(() => { throw new Error('boom'); }, 0));
  await page.getByRole('button', { name: 'Report', exact: true }).click();
  await expect(page.locator('#error-report-overlay')).toBeVisible();
  await expect(page.locator('#error-report-overlay')).toContainText('usernames and home folder paths are removed');
  expect(await page.evaluate(() => document.getElementById('app-shell').inert)).toBe(true);
  await page.keyboard.press('Escape');
  await expect(page.locator('#error-report-overlay')).toHaveCount(0);
  expect(await page.evaluate(() => document.getElementById('app-shell').inert)).toBe(false);
});

test('problem reports and feedback are saved when they cannot be sent yet', async ({ page, login }) => {
  await login();
  await page.evaluate(() => setTimeout(() => { throw new Error('boom'); }, 0));
  await page.getByRole('button', { name: 'Report', exact: true }).click();
  await expect(page.locator('#error-report-overlay')).toContainText('by email');
  await page.click('#btn-ue-send');
  await expect(page.getByText('Report saved. It will be sent when possible.')).toBeVisible();
  await expect(page.locator('#error-report-overlay')).toHaveCount(0);
  await page.click('.nav-btn[data-view="settings"]');
  await page.click('[data-set-tab="feedback"]');
  await expect(page.locator('#fb-subtitle')).toContainText('emailed to the developer');
  await page.fill('#fb-title', 'Bigger buttons');
  await page.fill('#fb-desc', 'Please');
  await page.click('#btn-fb-submit');
  await expect(page.locator('#feedback-tbody')).toContainText('Bigger buttons');
});

const { test, expect } = require('./fixtures');

test('a shift opened by one account is open for the next one, with the same balance', async ({ page, login }) => {
  await login('admin');
  await page.click('#btn-topbar-shift');
  await page.fill('#sh-float', '1500');
  await page.click('#btn-sh-open');
  await expect(page.locator('#btn-topbar-shift')).toHaveText('Shift Open');
  await page.click('#btn-logout');

  await login('cashier');
  await expect(page.locator('#btn-topbar-shift')).toHaveText('Shift Open');
  await page.click('#btn-topbar-shift');
  const modal = page.locator('#modal-root');
  await expect(modal).toContainText('Opened by Store Owner (Demo)');
  await expect(modal.locator('.kpi-card', { hasText: 'Expected Cash' })).toContainText('1,500.00');
  await page.selectOption('#sh-mv-kind', 'drop');
  await page.fill('#sh-mv-amt', '500');
  await page.click('#btn-sh-mv-add');
  await expect(modal.locator('.kpi-card', { hasText: 'Expected Cash' })).toContainText('1,000.00');
  await page.click('#btn-sh-close');
  await expect(page.locator('#btn-topbar-shift')).toHaveText('Open Shift');
});

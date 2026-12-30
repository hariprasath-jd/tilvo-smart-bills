// What a customer already owed before the shop started using this app.
const { test, expect } = require('./fixtures');

test('an opening balance is saved, collected and voided', async ({ page, login }) => {
  await login();
  await page.click('.nav-btn[data-view=customers]');
  await page.click('#btn-cust-add');
  await page.fill('#mc-name', 'Old Account Stores');
  await page.fill('#mc-ob', '2500.50');
  await page.click('#mc-save');
  const row = page.locator('#customers-tbody tr', { hasText: 'Old Account Stores' });
  await expect(row).toContainText('2,500.50');

  await row.locator('button', { hasText: 'View' }).click();
  await expect(page.locator('#cd-sales-tbody')).toContainText('Opening Balance');
  await page.click('#btn-cd-opening-pay');
  await page.fill('#spay-amt', '3000');
  await page.click('#btn-spay-save');
  await expect(page.locator('#btn-spay-save')).toBeVisible(); // refused: more than is due
  await page.fill('#spay-amt', '1000.50');
  await page.click('#btn-spay-save');
  await expect(page.locator('#cd-kpis')).toContainText('1,500.00');
  await expect(page.locator('#cd-sales-tbody')).toContainText('Partial');

  await page.click('[data-cd-tab=payments]');
  await expect(page.locator('#cd-payments-tbody')).toContainText('1,000.50');
  await page.click('[data-void-salepay][data-opening]');
  await page.fill('.modal textarea, .modal input', 'wrong customer');
  await page.click('.modal button:has-text("Void Payment")');
  await expect(page.locator('#cd-payments-tbody')).toContainText('Voided');
  await expect(page.locator('#cd-kpis')).toContainText('2,500.50');
});

test('editing a customer keeps the opening balance', async ({ page, login }) => {
  await login();
  await page.click('.nav-btn[data-view=customers]');
  await page.click('#btn-cust-add');
  await page.fill('#mc-name', 'Keeps Balance');
  await page.fill('#mc-ob', '750');
  await page.click('#mc-save');
  const row = page.locator('#customers-tbody tr', { hasText: 'Keeps Balance' });
  await row.locator('[data-edit-cust]').click();
  await expect(page.locator('#mc-ob')).toHaveValue('750.00');
  await page.fill('#mc-phone', '9876543210');
  await page.click('#mc-save');
  await expect(row).toContainText('9876543210');
  await expect(row).toContainText('750.00');
});

test('a cashier can add a customer but not an opening balance', async ({ page, login }) => {
  await login('cashier');
  await page.click('#btn-cart-add-cust');
  await expect(page.locator('#mc-name')).toBeVisible();
  await expect(page.locator('#mc-ob')).toHaveCount(0);
  await page.fill('#mc-name', 'Walk In Friend');
  await page.click('#mc-save');
  await expect(page.locator('#cart-customer option:checked')).toContainText('Walk In Friend');
});

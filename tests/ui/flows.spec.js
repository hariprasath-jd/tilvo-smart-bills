// Behaviour that works today. These guard against regressions.
const { test, expect } = require('./fixtures');

const firstProduct = '#pos-product-grid [data-add-id] >> nth=0';

test('wrong password shows an error', async ({ page, appUrl }) => {
  await page.goto(appUrl);
  await page.fill('#login-username', 'admin');
  await page.fill('#login-password', 'wrong');
  await page.click('#login-submit');
  await expect(page.locator('#login-error')).toContainText('Invalid username or password');
});

test('cashier does not see admin screens', async ({ page, login }) => {
  await login('cashier');
  for (const view of ['suppliers', 'reports', 'expenses']) {
    await expect(page.locator(`.nav-btn[data-view=${view}]`)).toBeHidden();
  }
});

test('every screen opens without script errors', async ({ page, login }) => {
  const errors = [];
  page.on('pageerror', (e) => errors.push(e.message));
  await login();
  for (const view of ['invoices', 'inventory', 'customers', 'suppliers', 'reports', 'expenses', 'settings', 'pos']) {
    await page.click(`.nav-btn[data-view=${view}]`);
    await expect(page.locator(`#view-${view}`)).toBeVisible();
  }
  expect(errors).toEqual([]);
});

test('typing a barcode and pressing Enter adds the item', async ({ page, login }) => {
  await login();
  await page.fill('#pos-search', '8901725123456');
  await page.press('#pos-search', 'Enter');
  await expect(page.locator('#cart-items')).toContainText('Aashirvaad Atta 10kg');
});

test('cash sale bills the amount shown', async ({ page, login }) => {
  await login();
  await page.click(firstProduct);
  await expect(page.locator('#cart-items')).toContainText('460.00');
  await page.click('#btn-cart-pay');
  await page.click('#btn-proceed-pay');
  const response = page.waitForResponse((r) => r.url().includes('checkout') && r.request().method() === 'POST');
  await page.click('#confirm-pay-btn');
  expect((await (await response).json()).grand_total_paise).toBe(46000);
});

test('Pay button stays reachable at minimum window size with largest text', async ({ page, login }) => {
  await login();
  await page.click('.nav-btn[data-view=settings]');
  await page.click('[data-set-tab=appearance]');
  await page.click('[data-font-opt=xlarge]');
  await page.click('[data-size-opt=xlarge]');
  await page.click('.nav-btn[data-view=pos]');
  await expect(page.locator('#btn-cart-pay')).toBeInViewport({ ratio: 1 });
});

test('Clear empties the bill only after confirming', async ({ page, login }) => {
  await login();
  await page.click(firstProduct);
  await page.click('#btn-cart-clear');
  await expect(page.locator('#tcf-cancel')).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(page.locator('#tilvo-confirm-overlay')).toHaveCount(0);
  await expect(page.locator('#cart-items')).toContainText('460.00');
  await page.click('#btn-cart-clear');
  await page.click('#tcf-ok');
  await expect(page.locator('#cart-items .cart-empty')).toBeVisible();
});

async function payCash(page) {
  await page.click('#btn-cart-pay');
  await page.click('#btn-proceed-pay');
  await page.click('#confirm-pay-btn');
}

test('a restored bill keeps its discount and is gone once billed', async ({ page, login }) => {
  await login();
  await page.click(firstProduct);
  await page.selectOption('#cart-disc-type', 'percent');
  await page.fill('#cart-disc-value', '10');
  await expect(page.locator('#sum-grand')).toContainText('414.00');
  await page.reload();
  await expect(page.locator('#sum-grand')).toContainText('414.00');
  await payCash(page);
  await expect(page.locator('.toast')).toContainText(['Saved invoice']);
  await page.reload();
  await expect(page.locator(firstProduct)).toBeVisible();
  await expect(page.locator('#cart-items .cart-empty')).toBeVisible();
});

test('reloading while editing an invoice still updates that invoice', async ({ page, login }) => {
  await login();
  await page.click(firstProduct);
  await payCash(page);
  await expect(page.locator('.toast')).toContainText(['Saved invoice']);
  await page.keyboard.press('Escape');
  await page.click('.nav-btn[data-view=invoices]');
  await page.locator('[data-edit-sale]').first().click();
  await expect(page.locator('#cart-resumed-badge')).toContainText('Editing');
  await page.reload();
  await expect(page.locator('#cart-resumed-badge')).toContainText('Editing');
  await payCash(page);
  await expect(page.locator('.toast')).toContainText(['Updated invoice']);
});

test('a bill interrupted while saving comes back with a warning', async ({ page, login }) => {
  await login();
  await page.click(firstProduct);
  await page.route('**/api/checkout', () => {}); // never answers
  await payCash(page);
  await expect(page.locator('#confirm-pay-btn')).toBeDisabled();
  await page.reload();
  await expect(page.locator('#tilvo-confirm-overlay')).toContainText('may already be saved');
  await expect(page.locator('#cart-items')).toContainText('460.00');
});

test("one user's unfinished bill is not shown to another", async ({ page, login }) => {
  await login('admin');
  await page.click(firstProduct);
  await expect(page.locator('#cart-items')).toContainText('460.00');
  await page.evaluate(() => localStorage.removeItem('tilvosmartbills_session_token'));
  await login('cashier');
  await expect(page.locator('#cart-items .cart-empty')).toBeVisible();
});

test('clicking outside still closes a dialog with nothing typed', async ({ page, login }) => {
  await login();
  await page.click('.nav-btn[data-view=customers]');
  await page.click('#btn-cust-add');
  await page.mouse.click(5, 5);
  await expect(page.locator('#modal-root')).toBeHidden();
  // Typing in one dialog must not affect the next.
  await page.click('#btn-cust-add');
  await page.locator('#modal-root input').first().fill('Half typed');
  await page.keyboard.press('Escape');
  await page.click('#btn-cust-add');
  await page.mouse.click(5, 5);
  await expect(page.locator('#modal-root')).toBeHidden();
});

test('after an unknown barcode the next scan replaces it', async ({ page, login }) => {
  await login();
  await page.fill('#pos-search', '0000000000');
  await page.press('#pos-search', 'Enter');
  await page.keyboard.type('8901725123456');
  await page.keyboard.press('Enter');
  await expect(page.locator('#cart-items')).toContainText('Aashirvaad Atta 10kg');
});

test('paying a supplier bill updates the balance on the supplier page', async ({ page, login }) => {
  await login();
  await page.click('.nav-btn[data-view=inventory]');
  await page.click('#btn-prod-add');
  await page.fill('#po-sup-name', 'Balance Traders');
  await page.fill('#po-find', 'tata tea');
  await page.press('#po-find', 'Enter');
  await expect(page.locator('#po-lines-tbody .po-row-qty')).toBeVisible();
  await page.fill('.po-row-cost', '245');
  await page.fill('#po-init-paid', '45');
  await page.click('#btn-po-save');
  await expect(page.locator('#btn-po-save')).toBeHidden();

  await page.click('.nav-btn[data-view=suppliers]');
  await page.locator('#suppliers-page-tbody tr', { hasText: 'Balance Traders' }).locator('button[data-open-sup]').click();
  const due = page.locator('#sd-kpis > :last-child');
  await expect(due).toContainText('200.00');
  await page.click('[data-sd-tab=bills]');
  await page.click('[data-sd-pay]');
  await page.fill('#pop-amt', '50');
  await page.click('#btn-pop-save');
  await expect(due).toContainText('150.00');
});

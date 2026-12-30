// Open UI/UX problems. Each test describes the behaviour that SHOULD happen and is
// marked test.fail(), so the suite stays green until the bug is fixed. Once fixed,
// Playwright reports "expected to fail, but passed": delete the test.fail() line.
const { test, expect } = require('./fixtures');

const firstProduct = '#pos-product-grid [data-add-id] >> nth=0';

async function openCheckout(page) {
  await page.click(firstProduct);
  await expect(page.locator('#cart-items')).toContainText('460.00');
  await page.keyboard.press('F8');
  await expect(page.locator('#btn-proceed-pay')).toBeVisible();
}

test('Enter inside checkout must not change what gets billed', async ({ page, login }) => {
  test.fail();
  await login();
  await openCheckout(page);
  await page.keyboard.press('Enter');
  await page.click('#btn-proceed-pay');
  await page.click('#modal-root button:has-text("UPI")');
  const response = page.waitForResponse((r) => r.url().includes('checkout') && r.request().method() === 'POST');
  await page.click('#confirm-pay-btn');
  // The screen still shows Rs. 460.00
  expect((await (await response).json()).grand_total_paise).toBe(46000);
});

test('checkout dialog takes keyboard focus', async ({ page, login }) => {
  test.fail();
  await login();
  await openCheckout(page);
  await expect.poll(() => page.evaluate(() => !!document.activeElement.closest('#modal-root')), { timeout: 2000 }).toBe(true);
});

test('unknown barcode tells the cashier', async ({ page, login }) => {
  test.fail();
  await login();
  await page.fill('#pos-search', '0000000000');
  await page.press('#pos-search', 'Enter');
  await expect(page.locator('.toast')).toBeVisible({ timeout: 2000 });
});

test('Clear asks before emptying the bill', async ({ page, login }) => {
  test.fail();
  await login();
  await page.click(firstProduct);
  await page.click('#btn-cart-clear');
  await expect(page.locator('#tilvo-confirm-overlay')).toBeVisible({ timeout: 2000 });
});

test('clicking outside keeps a half-filled form open', async ({ page, login }) => {
  test.fail();
  await login();
  await page.click('.nav-btn[data-view=customers]');
  await page.click('#btn-cust-add');
  await page.locator('#modal-root input').first().fill('Half typed');
  await page.mouse.click(5, 5);
  await expect(page.locator('#modal-root')).toBeVisible({ timeout: 2000 });
});

test('unfinished bill survives a reload', async ({ page, login }) => {
  test.fail();
  await login();
  await page.click(firstProduct);
  await expect(page.locator('#cart-items')).toContainText('460.00');
  await page.reload();
  await expect(page.locator('#cart-items')).toContainText('460.00', { timeout: 4000 });
});

test('dialogs are announced as dialogs', async ({ page, login }) => {
  test.fail();
  await login();
  await openCheckout(page);
  await expect(page.getByRole('dialog')).toBeVisible({ timeout: 2000 });
});

test('search boxes and discount field have accessible labels', async ({ page, login }) => {
  test.fail();
  await login();
  for (const id of ['pos-search', 'cart-disc-value']) {
    expect(await page.locator(`#${id}`).evaluate((e) => e.labels.length > 0 || e.hasAttribute('aria-label'))).toBe(true);
  }
});

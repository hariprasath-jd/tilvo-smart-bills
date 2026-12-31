// Refresh, filter, columns and pages on the lists.
const { test, expect } = require('./fixtures');

const bar = (page, tbody) => page.locator('.tt-bar', { has: page.locator('xpath=following-sibling::*[1]//tbody[@id="' + tbody + '"]') });
const visibleRows = (page, tbody) => page.locator(`#${tbody} tr:visible`);

async function addCustomers(page, count) {
  await page.evaluate(async (n) => {
    for (let i = 1; i <= n; i++) {
      await window.PosApi.upsertCustomer({
        name: 'Bulk ' + String(i).padStart(3, '0'), phone: '', email: '', gstin: '', state_code: '29', address: '',
        opening_balance_paise: i <= 3 ? 50000 : 0, opening_balance_date: '',
      });
    }
  }, count);
}

test('a long list has pages, and a search starts at the first one', async ({ page, login }) => {
  await login();
  await addCustomers(page, 60); // with the 3 demo customers: 63
  await page.click('.nav-btn[data-view=customers]');
  const foot = page.locator('#view-customers .tt-foot');
  await expect(foot).toContainText('1-25 of 63');
  await expect(visibleRows(page, 'customers-tbody')).toHaveCount(25);
  await foot.locator('[data-tt=next]').click();
  await foot.locator('[data-tt=next]').click();
  await expect(foot).toContainText('51-63 of 63');
  await expect(foot.locator('[data-tt=next]')).toBeDisabled();
  await page.fill('#cust-search', 'Bulk');
  await expect(foot).toContainText('1-25 of 60');
  await foot.locator('select').selectOption('100');
  await expect(visibleRows(page, 'customers-tbody')).toHaveCount(60);
});

test('a filter narrows the list and can be cleared', async ({ page, login }) => {
  await login();
  await addCustomers(page, 5);
  await page.click('.nav-btn[data-view=customers]');
  await bar(page, 'customers-tbody').locator('[data-tt=filter]').click();
  await page.locator('[data-tt-filter="Balance Due"]').selectOption('Balance due');
  await expect(visibleRows(page, 'customers-tbody')).toHaveCount(3);
  await expect(bar(page, 'customers-tbody').locator('[data-tt=filter]')).toHaveText('Filter (1)');
  await page.keyboard.press('Escape');
  await expect(page.locator('.tt-menu:visible')).toHaveCount(0);
  await page.locator('#view-customers .tt-foot [data-tt=clear]').click();
  await expect(visibleRows(page, 'customers-tbody')).toHaveCount(8);
});

test('chosen columns are kept after a reload', async ({ page, login }) => {
  await login();
  await page.click('.nav-btn[data-view=customers]');
  const head = page.locator('#view-customers th');
  const gstin = head.filter({ hasText: 'GSTIN' });
  await expect(gstin).toBeVisible();
  await bar(page, 'customers-tbody').locator('[data-tt=columns]').click();
  await page.locator('[data-tt-col=GSTIN]').uncheck();
  await expect(gstin).toBeHidden();
  await expect(page.locator('#customers-tbody tr:first-child td:visible')).toHaveCount(6);
  await page.reload();
  await page.click('.nav-btn[data-view=customers]');
  await expect(gstin).toBeHidden();
  await bar(page, 'customers-tbody').locator('[data-tt=columns]').click();
  await page.click('[data-tt=all-columns]:visible');
  await expect(gstin).toBeVisible();
});

test('refresh picks up a change made elsewhere', async ({ page, login }) => {
  await login();
  await page.click('.nav-btn[data-view=customers]');
  await expect(visibleRows(page, 'customers-tbody')).toHaveCount(3);
  await addCustomers(page, 1);
  await bar(page, 'customers-tbody').locator('[data-tt=refresh]').click();
  await expect(visibleRows(page, 'customers-tbody')).toHaveCount(4);
});

test('older records can be loaded past the first batch', async ({ page, login }) => {
  await login();
  await page.evaluate(async () => {
    const p = (await window.PosApi.listProducts({}))[0];
    for (let i = 0; i < 305; i++) await window.PosApi.adjustStock({ product_id: p.id, delta_qty: 1, reason: 'Count ' + i });
  });
  await page.click('.nav-btn[data-view=inventory]');
  await expect(page.locator('#inv-movements-wrap + .tt-foot')).toBeHidden();
  await page.click('[data-inv-tab=movements]');
  await expect(page.locator('#inv-products-wrap + .tt-foot')).toBeHidden();
  const foot = page.locator('#inv-movements-wrap + .tt-foot');
  await expect(foot).toContainText('of 300 (latest 300 records loaded)');
  await foot.locator('[data-tt=older]').click();
  await expect(foot).toContainText(/of 3[0-9][1-9]/);
  await expect(foot.locator('[data-tt=older]')).toHaveCount(0);
});

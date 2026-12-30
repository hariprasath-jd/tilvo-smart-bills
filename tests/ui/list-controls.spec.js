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

test('a filter can be picked from the list with the mouse, and the menu stays open', async ({ page, login }) => {
  await login();
  await addCustomers(page, 5);
  await page.click('.nav-btn[data-view=customers]');
  const controls = bar(page, 'customers-tbody');
  await controls.locator('[data-tt=filter]').click();
  await page.locator('[data-tt-filter="Balance Due"]').click();
  await expect(controls.locator('.tt-menu')).toBeVisible();
  await page.locator('.pop-option', { hasText: 'Balance due' }).click();
  await expect(visibleRows(page, 'customers-tbody')).toHaveCount(3);
  await expect(controls.locator('.tt-menu')).toBeVisible();
  await page.locator('#view-customers h2').click();
  await expect(controls.locator('.tt-menu')).toBeHidden();
});

test('page numbers jump to a page and keep the keyboard there', async ({ page, login }) => {
  await login();
  await addCustomers(page, 222); // 225 in all: 9 pages
  await page.click('.nav-btn[data-view=customers]');
  const foot = page.locator('#view-customers .tt-foot');
  await expect(foot.locator('.tt-nums')).toHaveText('12345...9');
  await foot.locator('[data-page="5"]').click();
  await expect(foot).toContainText('101-125 of 225');
  await expect(foot.locator('.tt-nums')).toHaveText('1...456...9');
  await expect(foot.locator('[data-page="5"]')).toBeFocused();
  await expect(foot.locator('[aria-current=page]')).toHaveText('5');
  await foot.locator('[data-page="9"]').press('Enter');
  await expect(foot.locator('[data-tt=next]')).toBeDisabled();
  await expect(visibleRows(page, 'customers-tbody')).toHaveCount(25);
});

test('clicking a column name sorts the whole list, then the other way, then not at all', async ({ page, login }) => {
  await login();
  await page.evaluate(async () => {
    for (let i = 1; i <= 30; i++) {
      await window.PosApi.upsertCustomer({
        name: 'Bulk ' + i, phone: '', email: '', gstin: '', state_code: '29', address: '',
        opening_balance_paise: i * 100000, opening_balance_date: '',
      });
    }
  });
  await page.click('.nav-btn[data-view=customers]');
  const rows = visibleRows(page, 'customers-tbody');
  await expect(rows).toHaveCount(25);
  const usual = await rows.first().innerText();
  const due = page.locator('#view-customers th', { hasText: 'Balance Due' });

  await due.locator('.tt-sort').click();
  await expect(due).toHaveAttribute('aria-sort', 'ascending');
  await expect(rows.first()).toContainText('Rs. 0.00');
  await expect(rows.nth(3)).toContainText('Rs. 1,000.00');
  await due.locator('.tt-sort').click();
  await expect(rows.first()).toContainText('Rs. 30,000.00'); // from what was the second page
  await expect(rows.nth(21)).toContainText('Rs. 9,000.00'); // as an amount, not as text

  await bar(page, 'customers-tbody').locator('[data-tt=refresh]').click();
  await expect(rows.first()).toContainText('Rs. 30,000.00');
  await rows.first().locator('[data-edit-cust]').click(); // the row still opens its own customer
  await expect(page.locator('#mc-name')).toHaveValue('Bulk 30');
  await page.keyboard.press('Escape');

  await due.locator('.tt-sort').click();
  await expect(due).not.toHaveAttribute('aria-sort', /./);
  expect(await rows.first().innerText()).toBe(usual);
  await expect(page.locator('#view-customers th', { hasText: 'Actions' }).locator('.tt-sort')).toHaveCount(0);
});

test('names with numbers sort in counting order', async ({ page, login }) => {
  await login();
  await page.evaluate(async () => {
    for (const name of ['Shop 10', 'Shop 9', 'shop 1']) {
      await window.PosApi.upsertCustomer({ name, phone: '', email: '', gstin: '', state_code: '29', address: '', opening_balance_paise: 0, opening_balance_date: '' });
    }
  });
  await page.click('.nav-btn[data-view=customers]');
  await page.fill('#cust-search', 'shop');
  await expect(visibleRows(page, 'customers-tbody')).toHaveCount(3);
  await page.locator('#view-customers .tt-sort', { hasText: 'Name' }).click();
  await expect(page.locator('#customers-tbody tr td:first-child')).toHaveText([/shop 1/, /Shop 9/, /Shop 10/]);
});

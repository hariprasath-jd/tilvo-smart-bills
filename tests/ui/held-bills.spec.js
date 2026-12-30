// Held bills live on the Billing screen; there is no separate page.
const { test, expect } = require('./fixtures');

const product = '#pos-product-grid [data-add-id] >> nth=0';
const tabs = '#cart-tabs [data-tab-hold]';

async function hold(page, count) {
  const before = await page.locator(tabs).count();
  for (let i = 1; i <= count; i++) {
    await page.click(product);
    await expect(page.locator('#cart-item-count')).toHaveText('1');
    await page.click('#btn-cart-hold');
    await expect(page.locator(tabs)).toHaveCount(before + i);
    await expect(page.locator('#cart-item-count')).toHaveText('0');
  }
}

test('a held bill shows the customer and is resumed from its tab', async ({ page, login }) => {
  await login();
  await expect(page.locator('.nav-btn[data-view=held]')).toHaveCount(0);
  const name = (await page.locator('#cart-customer option').nth(1).textContent()).split('|')[0].trim();
  await page.selectOption('#cart-customer', { index: 1 });
  await hold(page, 1);
  await expect(page.locator(tabs)).toContainText(name);
  await expect(page.locator(tabs)).toHaveAttribute('title', /1 item\(s\).*Held \d{4}-/);
  await expect(page.locator('#badge-held')).toHaveText('1');
  await page.click(tabs);
  await expect(page.locator('#cart-item-count')).toHaveText('1');
});

test('many held bills can be listed, discarded and resumed', async ({ page, login }) => {
  await login();
  await hold(page, 2);
  await expect(page.locator('#btn-all-held')).toHaveCount(0);
  await hold(page, 1);
  await page.click('#btn-all-held');
  const cards = page.locator('#held-bills-list .held-card');
  await expect(cards).toHaveCount(3);
  await cards.first().locator('[data-del-hold]').click();
  await page.click('#tcf-ok');
  await expect(cards).toHaveCount(2);
  await cards.first().locator('[data-resume-hold]').click();
  await expect(page.locator('#held-bills-list')).toHaveCount(0);
  await expect(page.locator('#cart-item-count')).toHaveText('1');
});

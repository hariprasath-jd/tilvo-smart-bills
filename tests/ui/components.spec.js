// The app's own select list, tab highlight and exit animations (frontend/ui.js).
const { test, expect } = require('./fixtures');

const firstProduct = '#pos-product-grid [data-add-id] >> nth=0';

test('picking a customer from the select list updates the bill', async ({ page, login }) => {
  await login();
  await page.click('#cart-customer');
  await page.locator('.pop-option', { hasText: 'Vikram Enterprise' }).click();
  await expect(page.locator('.pop-list')).toHaveCount(0);
  await expect(page.locator('#cart-customer')).toBeFocused();
  // Out-of-state customer, so the change event switched the bill to IGST
  await expect(page.locator('#toggle-supply-inter')).toHaveClass(/active/);
});

test('select list works from the keyboard', async ({ page, login }) => {
  await login();
  await page.waitForTimeout(150); // sign-in moves focus to the search box shortly after the products show
  await page.focus('#cart-disc-type');
  await page.keyboard.press('Space');
  await expect(page.locator('#pop-options')).toBeFocused();
  await page.keyboard.press('ArrowDown');
  await page.keyboard.press('ArrowDown');
  await page.keyboard.press('Enter');
  await expect(page.locator('#cart-disc-type')).toHaveValue('percent');
  await expect(page.locator('#cart-disc-value')).toBeEnabled();
});

test('long select lists can be searched', async ({ page, login }) => {
  await login('suadmin');
  await page.click('.nav-btn[data-view=settings]');
  await page.click('[data-set-tab=logs]');
  await page.click('[data-logs-tab=activity]');
  await page.click('#act-action-filter');
  await page.keyboard.type('shift_cl');
  await expect(page.locator('.pop-option')).toHaveText(['SHIFT_CLOSE']);
  await page.keyboard.press('Enter');
  await expect(page.locator('#act-action-filter')).toHaveValue('SHIFT_CLOSE');
});

test('Escape and outside clicks close only the list, not the dialog under it', async ({ page, login }) => {
  await login();
  await page.click(firstProduct);
  await page.click('#btn-cart-pay');
  await page.click('#btn-proceed-pay');
  await page.click('#chk-paper');
  await expect(page.locator('.pop-list')).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page.locator('.pop-list')).toHaveCount(0);
  await expect(page.locator('#confirm-pay-btn')).toBeVisible();
  await page.click('#chk-paper');
  await page.mouse.click(5, 5);
  await expect(page.locator('.pop-list')).toHaveCount(0);
  await expect(page.locator('#confirm-pay-btn')).toBeVisible();
});

test('a closed dialog leaves nothing behind', async ({ page, login }) => {
  await login();
  await page.click(firstProduct);
  await page.click('#btn-cart-pay');
  await page.click('#btn-proceed-pay');
  // Straight after closing, only an inert copy without ids or data hooks may remain
  const left = await page.evaluate(() => {
    document.querySelector('#modal-root [data-close-modal]').click();
    const g = document.querySelector('.modal-ghost');
    return { inert: g.inert, hooks: g.querySelectorAll('[id], [data-pm], [data-close-modal]').length, pay: !!document.getElementById('confirm-pay-btn') };
  });
  expect(left).toEqual({ inert: true, hooks: 0, pay: false });
  await expect(page.locator('.modal-ghost')).toHaveCount(0);
});

test('tab highlight follows the selected tab', async ({ page, login }) => {
  await login();
  const aligned = (group) => expect.poll(() => page.evaluate((sel) => {
    const g = document.querySelector(sel);
    const a = g.querySelector(':scope > .active').getBoundingClientRect();
    const c = g.querySelector(':scope > .seg-cursor').getBoundingClientRect();
    return Math.max(Math.abs(a.left - c.left), Math.abs(a.top - c.top), Math.abs(a.width - c.width)) < 1.5;
  }, group)).toBe(true);
  await page.click('[data-cat=Snacks]');
  await aligned('#pos-categories');
  await page.click('.nav-btn[data-view=settings]');
  await aligned('.nav-list');
  await page.click('[data-set-tab=appearance]');
  await page.click('[data-font-opt=xlarge]');
  await aligned('#view-settings .sub-tabs');
  await page.click('#btn-sidebar-toggle');
  await aligned('.nav-list');
});

test('works with animations turned off in Windows', async ({ page, login }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await login();
  await page.click(firstProduct);
  await page.click('#btn-cart-pay');
  await page.keyboard.press('Escape');
  await expect(page.locator('.modal-ghost')).toHaveCount(0);
  await expect(page.locator('#sum-grand')).toContainText('460.00');
});

test('a screen and a closing dialog each move once', async ({ page, login }) => {
  await login();
  await page.click('.nav-btn[data-view=customers]');
  await expect(page.locator('#customers-tbody tr')).toHaveCount(3);
  await page.click('.nav-btn[data-view=pos]');
  await page.waitForTimeout(900); // the product cards' own entrance after signing in
  await page.evaluate(() => {
    window.started = [];
    document.addEventListener('animationstart', (e) => window.started.push(e.animationName + ' ' + e.target.tagName + ' ' + e.target.className), true);
  });
  await page.click('.nav-btn[data-view=customers]');
  await page.waitForTimeout(700);
  expect(await page.evaluate(() => window.started.splice(0))).toEqual([expect.stringContaining('view-panel')]);

  await page.click('.nav-btn[data-view=pos]');
  await page.locator('#pos-product-grid [data-add-id]').first().click();
  await page.click('#btn-cart-pay');
  await page.click('#btn-proceed-pay');
  await page.waitForTimeout(500);
  await page.evaluate(() => window.started.splice(0));
  await page.keyboard.press('Escape');
  await page.waitForTimeout(300);
  const closing = await page.evaluate(() => window.started);
  expect(closing.map((s) => s.split(' ')[0]).sort()).toEqual(['fade-out', 'modal-out']);
});

test('reloading while signed in does not flash the sign-in form', async ({ page, login }) => {
  await login();
  await page.addInitScript(() => {
    window.cardSeen = 0;
    const look = () => {
      const card = document.getElementById('login-card-box');
      if (card && card.offsetWidth && Number(getComputedStyle(card).opacity) > 0) window.cardSeen += 1;
      requestAnimationFrame(look);
    };
    requestAnimationFrame(look);
  });
  await page.route('**/api/**', async (route) => { // a slow computer
    await new Promise((r) => setTimeout(r, 200));
    await route.fallback();
  });
  await page.reload();
  await expect(page.locator('#pos-product-grid [data-add-id]').first()).toBeVisible();
  expect(await page.evaluate(() => window.cardSeen)).toBe(0);
});

// Theme and layout choices, the calendar, tab-row scroll buttons and unique product names.
const { test, expect } = require('./fixtures');

const root = (page, name) => page.evaluate((n) => document.documentElement.getAttribute('data-' + n), name);
const pick = (page, key, val) => page.click(`[data-look=${key}][data-look-val=${val}]`);
const calendarIcon = async (page, id) => {
  const box = await page.locator(id).boundingBox();
  await page.mouse.click(box.x + box.width - 14, box.y + box.height / 2);
};
const setDate = (page, id, value) => page.locator(id).evaluate((el, v) => { el.value = v; }, value);
const signOut = async (page) => {
  await page.evaluate(() => { localStorage.removeItem('tilvosmartbills_session_token'); sessionStorage.clear(); });
  await page.reload();
  await expect(page.locator('#login-username')).toBeVisible();
};
const openAppearance = async (page) => {
  await page.click('.nav-btn[data-view=settings]');
  await page.click('[data-set-tab=appearance]');
};

test('appearance is kept per user, dresses the login screen and can be reset', async ({ page, login }) => {
  await login('admin');
  await openAppearance(page);
  await pick(page, 'theme', 'dark');
  await pick(page, 'accent', 'blue');
  await pick(page, 'cart', 'left');
  await pick(page, 'motion', 'off');
  await expect(page.locator('[data-look=theme][data-look-val=dark]')).toHaveAttribute('aria-pressed', 'true');
  await page.click('.nav-btn[data-view=pos]');
  const [cart, grid] = [await page.locator('.pos-cart').boundingBox(), await page.locator('#pos-product-grid').boundingBox()];
  expect(cart.x + cart.width).toBeLessThanOrEqual(grid.x + 6);

  await signOut(page);
  expect(await root(page, 'theme')).toBe('dark');

  await login('cashier');
  expect([await root(page, 'theme'), await root(page, 'accent'), await root(page, 'cart')]).toEqual(['light', 'green', 'right']);
  await signOut(page);
  await login('admin');
  expect([await root(page, 'theme'), await root(page, 'accent'), await root(page, 'motion')]).toEqual(['dark', 'blue', 'off']);
  await openAppearance(page);
  await page.click('#btn-appearance-reset');
  expect([await root(page, 'theme'), await root(page, 'accent'), await root(page, 'cart')]).toEqual(['light', 'green', 'right']);
});

test('Auto follows the theme of the computer', async ({ page, login }) => {
  await login();
  await openAppearance(page);
  await pick(page, 'theme', 'auto');
  expect(await root(page, 'theme')).toBe('light');
  await page.emulateMedia({ colorScheme: 'dark' });
  await expect.poll(() => root(page, 'theme')).toBe('dark');
});

test('a bill prints black on white from the dark theme', async ({ page, login }) => {
  await login();
  await openAppearance(page);
  await pick(page, 'theme', 'dark');
  const colours = () => page.evaluate(() => {
    const doc = document.createElement('div');
    doc.className = 'receipt-doc paper-80mm';
    document.body.appendChild(doc);
    const s = getComputedStyle(doc);
    const out = [s.color, s.backgroundColor, getComputedStyle(document.body).backgroundColor];
    doc.remove();
    return out;
  });
  expect((await colours()).slice(0, 2)).toEqual(['rgb(17, 17, 17)', 'rgb(255, 255, 255)']);
  await page.emulateMedia({ media: 'print' });
  expect(await colours()).toEqual(['rgb(17, 17, 17)', 'rgb(255, 255, 255)', 'rgb(244, 244, 245)']);
});

test('the calendar picks a date with the mouse and tells the screen', async ({ page, login }) => {
  await login();
  await page.click('.nav-btn[data-view=invoices]');
  await setDate(page, '#inv-from', '2026-03-31');
  await page.locator('#inv-from').evaluate((el) => { window.changes = 0; el.addEventListener('change', () => { window.changes += 1; }); });
  await calendarIcon(page, '#inv-from');
  await expect(page.locator('.cal-title')).toHaveText('March 2026');
  await expect(page.locator('.cal .picked')).toHaveText('31');
  await page.click('.cal [data-go="-1"]');
  await expect(page.locator('.cal-title')).toHaveText('February 2026');
  await page.click('.cal-title');
  await page.click('.cal [data-go="-1"]');
  await page.click('.cal [data-month="1"]');
  await expect(page.locator('.cal-title')).toHaveText('February 2025');
  await page.click('.cal [data-day="2025-02-14"]');
  await expect(page.locator('.cal')).toHaveCount(0);
  await expect(page.locator('#inv-from')).toHaveValue('2025-02-14');
  await expect(page.locator('#inv-from')).toBeFocused();
  expect(await page.evaluate(() => window.changes)).toBe(1);
  await calendarIcon(page, '#inv-from');
  await page.click('.cal [data-clear]');
  await expect(page.locator('#inv-from')).toHaveValue('');
});

test('the calendar works from the keyboard and Escape leaves the dialog open', async ({ page, login }) => {
  await login();
  await page.click('.nav-btn[data-view=inventory]');
  await page.click('#btn-prod-add');
  await setDate(page, '#po-date', '2024-01-31');
  await page.focus('#po-date');
  await page.keyboard.press('Alt+ArrowDown');
  await expect(page.locator('.cal [data-day="2024-01-31"]')).toBeFocused();
  await page.keyboard.press('PageDown'); // no 31 February
  await expect(page.locator('.cal [data-day="2024-02-29"]')).toBeFocused();
  await page.keyboard.press('ArrowRight');
  await page.keyboard.press('ArrowDown');
  await page.keyboard.press('Enter');
  await expect(page.locator('#po-date')).toHaveValue('2024-03-08');
  await page.keyboard.press('Alt+ArrowDown');
  await page.keyboard.press('Escape');
  await expect(page.locator('.cal')).toHaveCount(0);
  await expect(page.locator('#po-date')).toBeVisible();
  // Typing the date still works
  await page.locator('#po-date').fill('2024-04-05');
  await expect(page.locator('#po-date')).toHaveValue('2024-04-05');
});

test('the calendar respects the limits of the field', async ({ page, login }) => {
  await login();
  await page.click('.nav-btn[data-view=inventory]');
  await page.click('#btn-prod-add');
  await page.locator('#po-date').evaluate((el) => { el.max = '2026-05-10'; el.value = '2026-05-09'; });
  await calendarIcon(page, '#po-date');
  await expect(page.locator('.cal [data-day="2026-05-10"]').first()).toBeEnabled();
  await expect(page.locator('.cal [data-day="2026-05-11"]').first()).toBeDisabled();
  await page.keyboard.press('PageDown');
  await expect(page.locator('.cal [data-day="2026-05-10"]').first()).toBeFocused();
});

test('categories that do not fit can be scrolled with buttons and the mouse wheel', async ({ page, login }) => {
  await login();
  const row = page.locator('#pos-categories');
  const prev = page.locator('.strip:has(#pos-categories) .strip-btn.prev');
  const next = page.locator('.strip:has(#pos-categories) .strip-btn.next');
  await expect(next).toBeVisible();
  await expect(prev).toBeHidden();
  while (await next.isVisible()) {
    await next.click({ timeout: 2000 }).catch(() => {});
    await page.waitForTimeout(350);
  }
  await expect(prev).toBeVisible();
  const last = page.locator('.cat-chip').last();
  await last.click();
  await expect(last).toHaveClass(/active/);
  expect(await row.evaluate((el) => el.scrollLeft)).toBeGreaterThan(50); // choosing one does not jump back
  await row.hover();
  await page.mouse.wheel(0, -3000);
  await expect(prev).toBeHidden();
  await page.setViewportSize({ width: 1700, height: 900 });
  await expect(next).toBeHidden();
});

test('a product name can be used once, whatever its case', async ({ page, login }) => {
  await login();
  await page.click('.nav-btn[data-view=inventory]');
  const add = async (name, sku) => {
    await page.click('#btn-prod-add');
    await page.click('#btn-po-new-sku');
    await page.fill('#mp-name', name);
    await page.fill('#mp-sku', sku);
    await page.click('#mp-save');
  };
  await add('Egg', 'EGG-1');
  await expect(page.locator('#mp-name')).toHaveCount(0);
  await page.reload();
  await expect(page.locator('#pos-product-grid [data-add-id]').first()).toBeVisible();
  await page.click('.nav-btn[data-view=inventory]');
  await add(' egg ', 'EGG-2');
  await expect(page.locator('.toast.err')).toContainText('already exists (SKU EGG-1)');
  await expect(page.locator('#mp-name')).toBeFocused();
  await expect(page.locator('#mp-name')).toHaveClass(/input-bad/);
  await page.fill('#mp-name', 'Egg Tray');
  await page.click('#mp-save');
  await expect(page.locator('#mp-name')).toHaveCount(0);
});

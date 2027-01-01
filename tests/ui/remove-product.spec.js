const { test, expect } = require('./fixtures');

test('an admin removes a product from the list and can undo it', async ({ page, login }) => {
  await login();
  const card = page.locator('.prod-card', { hasText: 'Amul Butter 500g' });
  await card.click();
  await page.click('[data-view="inventory"]');
  const remove = page.getByRole('button', { name: 'Remove Amul Butter 500g', exact: true });
  await remove.click();
  await expect(page.getByText(/is in the current bill/)).toBeVisible();

  await page.click('[data-view="pos"]');
  await page.locator('[data-qdel]').first().click();
  await page.click('[data-view="inventory"]');
  await remove.click();
  const ask = page.locator('#tilvo-confirm-overlay');
  await expect(ask).toContainText('in stock');
  await ask.getByRole('button', { name: 'Remove', exact: true }).click();
  await expect(remove).toHaveCount(0);

  await page.getByRole('button', { name: 'Undo' }).click();
  await expect(remove).toBeVisible();
});

test('a cashier cannot remove products', async ({ page, login }) => {
  await login('cashier');
  await page.click('[data-view="inventory"]');
  await expect(page.locator('#inventory-tbody tr').first()).toBeVisible();
  await expect(page.locator('[data-remove-prod]')).toHaveCount(0);
});

import { expect, test } from '@playwright/test';

test('log in, browse the overview, a host and a package', async ({ page }) => {
  await page.goto('/hosts');
  await expect(page).toHaveURL(/\/login\?next=%2Fhosts$/);

  await page.getByLabel('Email').fill('admin@example.com');
  await page.getByLabel('Password').fill('correct horse battery');
  await page.getByRole('button', { name: 'Log in' }).click();
  await expect(page.getByRole('heading', { name: 'Hosts', exact: true })).toBeVisible();
  await expect(page.getByRole('link', { name: 'web-01' })).toBeVisible();

  await page.getByRole('link', { name: 'Overview' }).click();
  await expect(page.getByRole('heading', { name: /packages behind on 1 hosts/ })).toBeVisible();
  await expect(page.getByRole('heading', { name: 'Worst hosts' })).toBeVisible();

  await page.getByRole('link', { name: 'Hosts' }).click();
  await expect(page.getByRole('heading', { name: 'Hosts', exact: true })).toBeVisible();
  await page.getByRole('link', { name: 'web-01' }).click();
  await expect(page.getByRole('heading', { name: 'web-01' })).toBeVisible();
  await page.getByRole('button', { expanded: false }).first().click();
  const rows = page.getByRole('row');
  const all = await rows.count();
  await page.getByLabel('Filter packages').fill('curl');
  await expect(page.getByRole('cell', { name: 'curl', exact: true })).toBeVisible();
  expect(await rows.count()).toBeLessThan(all);

  await page.getByRole('link', { name: 'Packages' }).click();
  await page.getByLabel('Search packages by name').fill('curl');
  await page.getByRole('link', { name: 'curl', exact: true }).click();
  await expect(page.getByRole('heading', { name: /curl/ })).toBeVisible();
  await expect(page.getByRole('heading', { name: 'Deployments' })).toBeVisible();
  await expect(page.getByRole('link', { name: 'web-01' })).toBeVisible();
});

test('log out returns to the login page', async ({ page }) => {
  await page.goto('/login');
  await page.getByLabel('Email').fill('admin@example.com');
  await page.getByLabel('Password').fill('correct horse battery');
  await page.getByRole('button', { name: 'Log in' }).click();
  await page.getByText('Ada Admin').click();
  await page.getByRole('button', { name: 'Log out' }).click();
  await expect(page).toHaveURL(/\/login$/);
});

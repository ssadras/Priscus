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
  await expect(page.getByRole('heading', { name: /packages behind on 2 hosts\b/ })).toBeVisible();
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

test('create a personal API token and enroll a host', async ({ page }) => {
  await page.goto('/login');
  await page.getByLabel('Email').fill('admin@example.com');
  await page.getByLabel('Password').fill('correct horse battery');
  await page.getByRole('button', { name: 'Log in' }).click();

  await page.getByText('Ada Admin').click();
  await page.getByRole('link', { name: 'Settings', exact: true }).click();
  await page.getByLabel('Token name').fill('e2e');
  await page.getByRole('button', { name: 'Create token' }).click();
  const tokenDialog = page.getByRole('dialog');
  await expect(tokenDialog.getByText(/^prs_u_/)).toBeVisible();
  await tokenDialog.getByRole('button', { name: 'Done' }).click();
  await expect(page.getByRole('cell', { name: 'e2e' })).toBeVisible();

  await page.getByText('Ada Admin').click();
  await page.getByRole('link', { name: 'Hosts settings' }).click();
  await page.getByRole('button', { name: 'Enroll host' }).click();
  await page.getByLabel('Name').fill('db-02');
  await page.getByRole('button', { name: 'Enroll', exact: true }).click();
  await expect(page.getByRole('dialog').getByText(/install-agent\.sh/)).toBeVisible();
});

test('ignore a package from the host view and manage it in the rules list', async ({ page }) => {
  await page.goto('/login');
  await page.getByLabel('Email').fill('admin@example.com');
  await page.getByLabel('Password').fill('correct horse battery');
  await page.getByRole('button', { name: 'Log in' }).click();
  await page.getByRole('link', { name: 'Hosts' }).click();
  await expect(page.getByRole('heading', { name: 'Hosts', exact: true })).toBeVisible();
  await page.getByRole('link', { name: 'web-01' }).click();
  await page.getByRole('button', { expanded: false }).first().click();

  await page.getByRole('button', { name: 'Rule for curl' }).click();
  const dialog = page.getByRole('dialog');
  await dialog.getByLabel('Reason (optional)').fill('held for the maintenance window');
  await dialog.getByRole('button', { name: 'Create rule' }).click();
  await expect(dialog).toBeHidden();
  await expect(page.getByRole('row', { name: /curl/ }).getByText('ignore')).toBeVisible();

  await page.getByRole('link', { name: 'Rules' }).click();
  const row = page.getByRole('row', { name: /curl/ });
  await expect(row).toContainText('ignore');
  await expect(row).toContainText('web-01');
  await expect(row).toContainText('held for the maintenance window');
  await row.getByRole('button', { name: 'Delete rule for curl' }).click();
  await expect(page.getByText('No rules match.')).toBeVisible();
});

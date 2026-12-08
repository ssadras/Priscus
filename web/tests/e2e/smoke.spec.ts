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

test('create, edit and delete an alert rule', async ({ page }) => {
  await page.goto('/login');
  await page.getByLabel('Email').fill('admin@example.com');
  await page.getByLabel('Password').fill('correct horse battery');
  await page.getByRole('button', { name: 'Log in' }).click();
  await page.getByRole('link', { name: 'Alerts' }).click();
  await expect(page.getByRole('heading', { name: 'My alerts' })).toBeVisible();
  await expect(page.getByRole('row', { name: /Weekly summary/ })).toContainText('weekly digest');

  await page.getByRole('button', { name: 'New alert rule' }).click();
  const dialog = page.getByRole('dialog');
  await dialog.getByLabel('Name', { exact: true }).fill('Staging majors');
  await dialog.getByLabel('Chosen hosts').check();
  await dialog.getByLabel('Environment staging').check();
  await dialog.getByLabel('Send').selectOption('immediate');
  await dialog.getByRole('button', { name: 'Save rule' }).click();
  await expect(dialog).toBeHidden();
  const row = page.getByRole('row', { name: /Staging majors/ });
  await expect(row).toContainText('right away');

  await row.getByRole('button', { name: 'Edit alert rule Staging majors' }).click();
  await dialog.getByLabel('Name', { exact: true }).fill('Staging patches');
  await dialog.getByLabel('Minimum drift').selectOption('patch');
  await dialog.getByRole('button', { name: 'Save rule' }).click();
  await expect(dialog).toBeHidden();
  const edited = page.getByRole('row', { name: /Staging patches/ });
  await expect(edited).toContainText('Any drift');

  await edited.getByRole('button', { name: 'Delete alert rule Staging patches' }).click();
  await expect(page.getByRole('row', { name: /Staging patches/ })).toHaveCount(0);
  await expect(page.getByRole('row', { name: /Weekly summary/ })).toBeVisible();
});

test('pages load and run under the content security policy', async ({ page }) => {
  const violations: string[] = [];
  page.on('console', (message) => {
    if (message.text().includes('Content Security Policy')) violations.push(message.text());
  });
  const page_response = await page.goto('/login');
  const headers = page_response?.headers() ?? {};
  expect(headers['content-security-policy']).toContain("frame-ancestors 'none'");
  expect(headers['x-content-type-options']).toBe('nosniff');
  await expect(page.locator('meta[http-equiv="content-security-policy"]')).toHaveAttribute(
    'content',
    /script-src 'self' 'sha256-[^']+'/,
  );

  await page.getByLabel('Email').fill('admin@example.com');
  await page.getByLabel('Password').fill('correct horse battery');
  await page.getByRole('button', { name: 'Log in' }).click();
  await expect(page.getByRole('heading', { name: 'Worst hosts' })).toBeVisible();
  await page.getByRole('link', { name: 'Hosts' }).click();
  await expect(page.getByRole('heading', { name: 'Hosts', exact: true })).toBeVisible();
  expect(violations).toEqual([]);
});

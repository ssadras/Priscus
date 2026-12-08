import { expect, test, type Page } from '@playwright/test';

test.beforeEach(async ({ page }) => {
  await page.goto('/login');
  await page.getByLabel('Email').fill('admin@example.com');
  await page.getByLabel('Password').fill('correct horse battery');
  await page.getByRole('button', { name: 'Log in' }).click();
  await expect(page.getByRole('link', { name: 'Overview' })).toBeVisible();
});

const hostLink = (page: Page, name: string) => page.getByRole('link', { name, exact: true });

test('hosts filters narrow the list, land in the URL and undo with the back button', async ({
  page,
}) => {
  await page.goto('/hosts');
  await expect(hostLink(page, 'web-01')).toBeVisible();
  await expect(hostLink(page, 'db-01')).toBeVisible();

  await page.getByLabel('Environment').selectOption('staging');
  await expect(page).toHaveURL(/\/hosts\?environment=staging$/);
  await expect(hostLink(page, 'db-01')).toBeVisible();
  await expect(hostLink(page, 'web-01')).toHaveCount(0);

  await page.getByLabel('Access').selectOption('mine');
  await expect(page).toHaveURL(/environment=staging&access=mine$/);
  await expect(hostLink(page, 'db-01')).toHaveCount(0);
  await expect(page.getByText('No hosts match.')).toBeVisible();

  await page.goBack();
  await expect(page).toHaveURL(/\/hosts\?environment=staging$/);
  await expect(hostLink(page, 'db-01')).toBeVisible();
  await page.goBack();
  await expect(page).toHaveURL(/\/hosts$/);
  await expect(hostLink(page, 'web-01')).toBeVisible();
});

test('a filtered hosts link loads with its filters applied', async ({ page }) => {
  await page.goto('/hosts?access=public&ecosystem=deb&drift=unknown');
  await expect(hostLink(page, 'db-01')).toBeVisible();
  await expect(hostLink(page, 'web-01')).toHaveCount(0);
  await expect(page.getByLabel('Access')).toHaveValue('public');
  await expect(page.getByLabel('Ecosystem')).toHaveValue('deb');
  await expect(page.getByLabel('Drift')).toHaveValue('unknown');

  await page.getByLabel('Drift').selectOption('patch');
  await expect(page.getByText('No hosts match.')).toBeVisible();
});

test('hosts name search is part of the URL', async ({ page }) => {
  await page.goto('/hosts');
  await page.getByLabel('Search hosts by name').fill('WEB');
  await expect(page).toHaveURL(/\/hosts\?q=WEB$/);
  await expect(hostLink(page, 'web-01')).toBeVisible();
  await expect(hostLink(page, 'db-01')).toHaveCount(0);
});

test('overview filters re-total the fleet', async ({ page }) => {
  await page.goto('/?environment=staging');
  await expect(page.getByRole('heading', { name: /on 1 host\b/ })).toBeVisible();
  await expect(
    page.getByRole('heading', { name: '0 of 1 packages behind on 1 host' }),
  ).toBeVisible();

  await page.getByLabel('Environment').selectOption('');
  await expect(page).toHaveURL(/\/$/);
  await page.getByLabel('Ecosystem').selectOption('pypi');
  await expect(page).toHaveURL(/\/\?ecosystem=pypi$/);
  await expect(page.getByRole('heading', { name: /packages behind on 1 host\b/ })).toBeVisible();
  await expect(page.getByRole('link', { name: 'web-01' }).first()).toBeVisible();

  await page.getByLabel('Search hosts by name').fill('db-01');
  await expect(page.getByText('No hosts to show.')).toBeVisible();
});

test('package filters combine and are shareable', async ({ page }) => {
  await page.goto('/packages');
  await expect(page.getByRole('link', { name: 'curl', exact: true })).toBeVisible();
  await expect(page.getByRole('link', { name: 'bash', exact: true })).toBeVisible();

  await page.getByLabel('Environment').selectOption('staging');
  await expect(page).toHaveURL(/\/packages\?environment=staging$/);
  await expect(page.getByRole('link', { name: 'bash', exact: true })).toBeVisible();
  await expect(page.getByRole('link', { name: 'curl', exact: true })).toHaveCount(0);

  await page.getByLabel('Access').selectOption('public');
  await page.getByLabel('Search packages by name').fill('BAS');
  await expect(page).toHaveURL(/\/packages\?environment=staging&access=public&q=BAS$/);
  await expect(page.getByRole('link', { name: 'bash', exact: true })).toBeVisible();

  await page.getByLabel('Drift').selectOption('patch');
  await expect(page.getByText('No packages match.')).toBeVisible();

  await page.goto('/packages?access=mine&ecosystem=pypi');
  await expect(page.getByRole('link', { name: 'flask', exact: true })).toBeVisible();
  await expect(page.getByRole('link', { name: 'bash', exact: true })).toHaveCount(0);
});

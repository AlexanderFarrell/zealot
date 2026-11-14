import { test, expect } from '../fixtures/own_account';
import { APP_SHELL, ITEM } from '../helpers/selectors';
import { uniqueTitle } from '../helpers/unique';
import type { Locator, Page } from '@playwright/test';

// Z-E10-002: Open in New Tab / New Window from the places that navigate. In the web
// client both open a new browser page; Cmd (Ctrl off macOS) or middle click is a
// tab, Shift-click a window. Clicks use the middle button: Playwright's Chromium
// reports a non-Mac platform, and on a Mac host Ctrl+click becomes a right-click.
const MENU_ITEM = '.ctx-menu-item';

async function expectOpenMenu(page: Page, target: Locator): Promise<void> {
  await target.click({ button: 'right' });
  await expect(page.locator(MENU_ITEM, { hasText: 'Open in New Tab' })).toBeVisible();
  await expect(page.locator(MENU_ITEM, { hasText: 'Open in New Window' })).toBeVisible();
  await page.keyboard.press('Escape');
}

async function opensPage(page: Page, action: () => Promise<void>, path: RegExp): Promise<void> {
  const [opened] = await Promise.all([page.context().waitForEvent('page'), action()]);
  await opened.waitForLoadState('domcontentloaded');
  expect(new URL(opened.url()).pathname).toMatch(path);
  await opened.close();
}

test.describe('open in new tab or window (Z-E10-002)', () => {
  test.use({ viewport: { width: 1440, height: 900 } });

  test('side buttons and the calendar', async ({ page }) => {
    await page.goto('/');
    await expect(page.locator(APP_SHELL.webClient)).toBeVisible({ timeout: 10_000 });

    const daily = page.locator('side-button[title="Daily Planner"]');
    await expectOpenMenu(page, daily);
    await opensPage(page, () => daily.click({ button: 'middle' }), /^\/planner\/daily\/\d{4}-\d{2}-\d{2}$/);

    await page.locator('side-button[title="Calendar"]').click();
    const day = page.locator('calendar-tool-view .calendar-tool-day:not(.is-empty)').first();
    await expectOpenMenu(page, day);
    await opensPage(page, () => day.click({ modifiers: ['Shift'] }), /^\/planner\/daily\/\d{4}-\d{2}-01$/);
    await expectOpenMenu(page, page.locator('calendar-tool-view .calendar-tool-week-btn').first());
    await expectOpenMenu(page, page.locator('calendar-tool-view .calendar-tool-month-btn').first());
    await expectOpenMenu(page, page.locator('calendar-tool-view .calendar-tool-today'));
  });

  test('planner header navigation', async ({ page }) => {
    await page.goto('/planner/daily/2026-11-14');
    for (const label of ['Previous Day', 'Next Day', 'This Week', 'This Month', 'This Year']) {
      await expectOpenMenu(page, page.locator(`.planner-header button[aria-label="${label}"]`));
    }
    await opensPage(
      page,
      () => page.locator('.planner-header button[aria-label="Next Day"]').click({ button: 'middle' }),
      /^\/planner\/daily\/2026-11-15$/,
    );
  });

  test('links in item content and item attributes', async ({ page, createOwnItem }) => {
    const target = uniqueTitle('TabTarget');
    const targetId = await createOwnItem(target, 'target');
    const source = uniqueTitle('TabSource');
    const sourceId = await createOwnItem(source, `See [[${target}]].`);
    await page.goto(`/item/${encodeURIComponent(source)}`);
    await expect(page.locator(ITEM.title)).toHaveText(source);

    const link = page.locator('item-screen .item-content a', { hasText: target });
    await expectOpenMenu(page, link);
    await opensPage(page, () => link.click({ button: 'middle' }), new RegExp(`^/item/${encodeURIComponent(target)}$`));

    // An item-ID attribute (Parent) renders as a chip that opens its item.
    const csrf = (await page.context().storageState()).cookies.find((c) => c.name === 'csfr_')?.value;
    const res = await page.request.patch(`/api/item/${sourceId}/attr`, {
      data: { Parent: [targetId] }, headers: csrf ? { 'X-Csrf-Token': csrf } : undefined,
    });
    expect(res.ok(), await res.text()).toBe(true);
    await page.reload();
    const chip = page.locator('item-screen .attribute-summary-chip--link').first();
    await expectOpenMenu(page, chip);
    await opensPage(page, () => chip.click({ button: 'middle' }), new RegExp(`^/item_id/${targetId}$`));
  });

  test('Cmd+O search opens a result in a new tab', async ({ page, createOwnItem }) => {
    const title = uniqueTitle('TabSearch');
    await createOwnItem(title, '');
    await page.goto('/');
    await expect(page.locator(APP_SHELL.webClient)).toBeVisible({ timeout: 10_000 });
    await page.keyboard.press('Control+o');
    await page.locator('item-search-modal input[type="search"]').fill(title);
    const row = page.locator('item-search-modal .item-search-inline-row', { hasText: title });
    await expect(row).toBeVisible();
    await expectOpenMenu(page, row);
    await opensPage(page, () => page.keyboard.press('Control+Enter'), /^\/item_id\/\d+$/);
    await expect(page.locator('item-search-modal')).toHaveCount(0);
  });

  test('Types screen rows', async ({ page }) => {
    await page.goto('/types');
    const row = page.locator('types-screen tbody tr').first();
    await expectOpenMenu(page, row);
    await opensPage(page, () => row.click({ button: 'middle' }), /^\/types\/.+$/);
  });
});

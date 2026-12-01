import type { Page } from '@playwright/test';
import { test, expect } from '../fixtures/own_account';
import { APP_SHELL, ITEM } from '../helpers/selectors';
import { uniqueTitle } from '../helpers/unique';

// Z288: the desktop layout pass, in the web app at desktop width. Tabs, the
// status bar and the macOS keys live in the desktop app and are checked there.
// A Linux user agent, so the page answers to Ctrl as on Linux and Windows.
const LINUX_UA = 'Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36';

test.use({ viewport: { width: 1440, height: 900 }, userAgent: LINUX_UA });

async function createRich(page: Page, title: string, attributes: Record<string, unknown>, content = '', types: string[] = []): Promise<number> {
  const csrf = (await page.context().storageState()).cookies.find((c) => c.name === 'csfr_')?.value;
  const res = await page.request.post('/api/item', {
    data: { title, content, attributes, ...(types.length ? { types } : {}) },
    headers: csrf ? { 'X-Csrf-Token': csrf } : undefined,
  });
  expect(res.ok(), await res.text()).toBe(true);
  return (await res.json() as { item_id: number }).item_id;
}

async function setAttr(page: Page, id: number, values: Record<string, unknown>): Promise<void> {
  const csrf = (await page.context().storageState()).cookies.find((c) => c.name === 'csfr_')?.value;
  const res = await page.request.patch(`/api/item/${id}/attr`, { data: values, headers: csrf ? { 'X-Csrf-Token': csrf } : undefined });
  expect(res.ok(), await res.text()).toBe(true);
}

async function attributesOf(page: Page, id: number): Promise<Record<string, unknown>> {
  const res = await page.request.get(`/api/item/id/${id}`);
  expect(res.ok()).toBe(true);
  return (await res.json() as { attributes: Record<string, unknown> }).attributes;
}

async function openItem(page: Page, title: string): Promise<void> {
  await page.goto(`/item/${encodeURIComponent(title)}`);
  await expect(page.locator(ITEM.title)).toContainText(title);
}

const HEADINGS = '# Goal\n\nWhy.\n\n## Problem\n\n' + 'Text.\n\n'.repeat(40) + '## Direction\n\n' + 'More.\n\n'.repeat(40);

test('the side pane has its tabs on desktop and comments move into it (Z288, AC1)', async ({ page, createOwnItem }) => {
  const title = uniqueTitle('DeskSide');
  await createOwnItem(title, HEADINGS);
  await openItem(page, title);
  await expect(page.locator('html')).toHaveAttribute('data-layout', 'desktop');

  const tabs = page.locator('right-sidebar .side-tabs-bar');
  // Desktop has no Repeats tab: today's Repeats are in the top bar's ring.
  await expect(tabs.getByRole('tab', { includeHidden: false })).toHaveText(['Related', 'Comments', 'Headings']);
  await expect(page.locator('item-screen .item-comments-section')).toBeHidden();

  await tabs.getByRole('tab', { name: 'Headings' }).click();
  await expect(page.locator('right-sidebar .contents-link')).toHaveText(['Goal', 'Problem', 'Direction']);

  const other = uniqueTitle('DeskSideNext');
  await createOwnItem(other, '# Only');
  await openItem(page, other);
  await expect(page.locator('right-sidebar .side-tabs-bar').getByRole('tab', { name: 'Headings' })).toHaveAttribute('aria-selected', 'true');
});

test('the breadcrumb shows the Parent chain from one request (Z288, AC2, AC3)', async ({ page }) => {
  const root = uniqueTitle('CrumbRoot');
  const rootId = await createRich(page, root, {});
  const epic = uniqueTitle('CrumbEpic');
  const epicId = await createRich(page, epic, { Parent: [rootId] });
  const other = uniqueTitle('CrumbOther');
  const otherId = await createRich(page, other, {});
  const ticket = uniqueTitle('CrumbTicket');
  const ticketId = await createRich(page, ticket, { Parent: [epicId, otherId] });

  const ancestorCalls: string[] = [];
  page.on('request', (r) => { if (r.url().includes('/ancestors')) ancestorCalls.push(r.url()); });
  await openItem(page, ticket);

  const crumb = page.locator('header-bar item-breadcrumb');
  await expect(crumb.locator('.item-breadcrumb-step')).toHaveText([root, epic, ticket]);
  expect(ancestorCalls).toHaveLength(1);
  await expect(crumb.locator('.item-breadcrumb-more')).toHaveText('+1');

  // Another path behind +1.
  await crumb.locator('.item-breadcrumb-more').click();
  await expect(page.locator('#context-menu-overlay').getByText(other)).toBeVisible();
  await page.keyboard.press('Escape');

  // A step opens that item.
  await crumb.locator('.item-breadcrumb-step', { hasText: epic }).click();
  await expect(page.locator(ITEM.title)).toContainText(epic);
  await expect(crumb.locator('.item-breadcrumb-step')).toHaveText([root, epic]);

  // A changed Parent asks again.
  await setAttr(page, ticketId, { Parent: [otherId] });
  await openItem(page, ticket);
  await expect(crumb.locator('.item-breadcrumb-step')).toHaveText([other, ticket]);
});

test('the Repeats ring ticks off today\'s Repeats in a popover (Z288, AC4)', async ({ page, createOwnItem }) => {
  const prefix = uniqueTitle('DeskRing');
  for (let i = 0; i < 2; i++) {
    await createRich(page, `${prefix}_${i}`, { Schedule: '1111111', 'Time of Day': 'Morning' }, '', ['Repeat']);
  }
  const title = uniqueTitle('DeskRingItem');
  await createOwnItem(title, 'x');
  await openItem(page, title);

  const ring = page.locator('header-bar .repeats-ring-button');
  await expect(ring.locator('.repeats-ring-count')).toHaveText('0/2');
  await ring.click();
  const popover = page.locator('.repeats-popover');
  await popover.locator('.sidebar-repeat-row', { hasText: `${prefix}_0` }).locator('.sidebar-repeat-check').click();
  await expect(ring.locator('.repeats-ring-count')).toHaveText('1/2');
  await page.keyboard.press('Escape');
  await expect(popover).toBeHidden();
  // The planner's Repeats pane follows a tick made in the popover.
  await page.goto('/planner/daily');
  await expect(page.locator('right-sidebar .sidebar-repeat-row', { hasText: `${prefix}_0` })).toHaveClass(/is-complete/);
});

test('sidebar keys, focus mode and readable width (Z288, AC6, AC7)', async ({ page, createOwnItem }) => {
  const title = uniqueTitle('DeskKeys');
  await createOwnItem(title, HEADINGS);
  await openItem(page, title);
  const main = page.locator('#main_web_ui');

  await page.keyboard.press('Control+b');
  await expect(main).toHaveClass(/left-panel-collapsed/);
  await page.keyboard.press('Control+b');
  await expect(main).not.toHaveClass(/left-panel-collapsed/);

  await page.keyboard.press('Control+Shift+F');
  await expect(page.locator('search-tool-view input').first()).toBeFocused();
  await page.keyboard.press('Escape');
  await page.locator('item-screen h1, item-screen .item-title').first().click();

  await page.keyboard.press('Control+Alt+3');
  await expect(page.locator('right-sidebar .side-tabs-bar').getByRole('tab', { name: 'Headings' })).toHaveAttribute('aria-selected', 'true');
  await page.keyboard.press('Control+Alt+1');
  await expect(page.locator('right-sidebar .side-tabs-bar').getByRole('tab', { name: 'Related' })).toHaveAttribute('aria-selected', 'true');

  // Readable width: the item keeps to a line length on a wide window.
  const readable = (await page.locator('item-screen').boundingBox())!.width;
  expect(readable).toBeLessThan(900);

  await page.keyboard.press('Control+Alt+f');
  await expect(page.locator('html')).toHaveAttribute('data-focus', '');
  await expect(page.locator('header-bar')).toBeHidden();
  // The sidebars fold to nothing; their columns are zero wide.
  await expect.poll(async () => (await page.locator('right-sidebar').boundingBox())?.width ?? 0).toBeLessThan(2);
  await page.keyboard.press('Escape');
  await expect(page.locator('header-bar')).toBeVisible();

  await page.goto('/settings/user');
  await page.getByLabel('Readable text width').selectOption('full');
  await openItem(page, title);
  const full = (await page.locator('item-screen').boundingBox())!.width;
  expect(full).toBeGreaterThan(readable + 100);
});

test('dropping on a calendar day plans the item, with Undo (Z288, AC9)', async ({ page, createOwnItem }) => {
  const title = uniqueTitle('DeskDrop');
  const id = await createOwnItem(title, 'x');
  await openItem(page, title);

  await page.keyboard.press('Control+Shift+C');
  let day = page.locator('calendar-tool-view .calendar-tool-day:not(.is-empty)', { hasText: /^15$/ });
  if (!await day.isVisible()) {
    await page.keyboard.press('Control+Shift+C');
    day = page.locator('calendar-tool-view .calendar-tool-day:not(.is-empty)', { hasText: /^15$/ });
  }
  await expect(day).toBeVisible();

  // A dock tab carries its item in a private type; Related cards carry text/plain.
  await day.evaluate((el, itemId) => {
    const data = new DataTransfer();
    data.setData('application/x-zealot-item', String(itemId));
    el.dispatchEvent(new DragEvent('dragover', { bubbles: true, cancelable: true, dataTransfer: data }));
    el.dispatchEvent(new DragEvent('drop', { bubbles: true, cancelable: true, dataTransfer: data }));
  }, id);
  await expect.poll(async () => String((await attributesOf(page, id))['Date'] ?? '')).toMatch(/-15$/);

  const popup = page.locator('popup-', { hasText: `${title}: Date` });
  await expect(popup).toBeVisible();
  await popup.getByRole('button', { name: 'Undo' }).click();
  await expect.poll(async () => (await attributesOf(page, id))['Date']).toBeUndefined();

  // A wikilink's title works too.
  const target = uniqueTitle('DeskDropLink');
  const targetId = await createOwnItem(target, 'y');
  await day.evaluate((el, linkTitle) => {
    const data = new DataTransfer();
    data.setData('application/x-zealot-item-title', linkTitle);
    el.dispatchEvent(new DragEvent('dragover', { bubbles: true, cancelable: true, dataTransfer: data }));
    el.dispatchEvent(new DragEvent('drop', { bubbles: true, cancelable: true, dataTransfer: data }));
  }, target);
  await expect.poll(async () => String((await attributesOf(page, targetId))['Date'] ?? '')).toMatch(/-15$/);
});

test('long cards stay inside a narrow side pane (Z288)', async ({ page }) => {
  const parent = uniqueTitle('A parent with a very long title that runs on and on past any pane');
  const parentId = await createRich(page, parent, {});
  const host = uniqueTitle('NarrowHost');
  await createRich(page, host, {}, 'x');
  await createRich(page, uniqueTitle('NarrowRelated'), { Parent: [parentId], Status: 'Specify' }, `[[${host}]]`);
  await page.goto('/');
  await page.evaluate(() => localStorage.setItem('zealot:right-panel-w', '240'));
  await openItem(page, host);
  await expect(page.locator('right-sidebar .item-card').first()).toBeVisible();
  const overflow = await page.evaluate(() => {
    const edge = document.querySelector('right-sidebar')!.getBoundingClientRect().right;
    // Boxes, not text inside them: a long Parent line is clipped with an ellipsis by its box.
    return [...document.querySelectorAll('right-sidebar :is(.item-collection-section, .item-card, .item-card__header, .item-card__type, .side-tabs-bar button)')]
      .filter((el) => { const r = el.getBoundingClientRect(); return r.width > 0 && r.right > edge + 1; })
      .map((el) => el.className);
  });
  expect(overflow).toEqual([]);
});

test.describe('without an item', () => {
  test('the breadcrumb clears on other screens (Z288)', async ({ page, createOwnItem }) => {
    const title = uniqueTitle('DeskClear');
    await createOwnItem(title, 'x');
    await openItem(page, title);
    await expect(page.locator('header-bar item-breadcrumb .item-breadcrumb-step')).toHaveText([title]);
    await page.goto('/rules');
    await expect(page.locator(APP_SHELL.webClient)).toBeVisible();
    await expect(page.locator('header-bar item-breadcrumb .item-breadcrumb-step')).toHaveCount(0);
  });
});

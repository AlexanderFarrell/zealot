import { test, expect } from '../fixtures/own_account';
import { APP_SHELL, ITEM } from '../helpers/selectors';
import { uniqueTitle } from '../helpers/unique';

// Z285: tablets get their own layout, decided once from the device and kept
// across rotation, with the phone layout only in a narrow Split View window.
// Touch emulation (hasTouch + isMobile) makes Chromium report a coarse pointer
// and touch points, as an iPad does.

const TABLETS = [
  { name: 'iPad Pro 9.7 landscape', width: 1024, height: 768 },
  { name: 'iPad Pro 9.7 portrait', width: 768, height: 1024 },
  { name: 'iPad Pro 12.9 landscape', width: 1366, height: 1024 },
];

for (const tablet of TABLETS) {
  test.describe(tablet.name, () => {
    test.use({ viewport: { width: tablet.width, height: tablet.height }, hasTouch: true, isMobile: true });

    test('is a tablet with the tablet layout', async ({ page }) => {
      await page.goto('/');
      await expect(page.locator(APP_SHELL.webClient)).toBeVisible({ timeout: 10_000 });
      await expect(page.locator('html')).toHaveAttribute('data-form-factor', 'tablet');
      await expect(page.locator('html')).toHaveAttribute('data-layout', 'tablet');
    });
  });
}

test.describe('tablet in Split View', () => {
  test.use({ viewport: { width: 1024, height: 768 }, hasTouch: true, isMobile: true });

  test('a narrow window gets the phone layout and stays a tablet', async ({ page }) => {
    await page.goto('/');
    await expect(page.locator(APP_SHELL.webClient)).toBeVisible({ timeout: 10_000 });
    await expect(page.locator('html')).toHaveAttribute('data-layout', 'tablet');

    await page.setViewportSize({ width: 507, height: 768 });
    await expect(page.locator('html')).toHaveAttribute('data-layout', 'phone');
    await expect(page.locator('html')).toHaveAttribute('data-form-factor', 'tablet');

    await page.setViewportSize({ width: 1024, height: 768 });
    await expect(page.locator('html')).toHaveAttribute('data-layout', 'tablet');
  });
});

test.describe('desktop', () => {
  test.use({ viewport: { width: 1440, height: 900 } });

  test('is desktop, with the phone layout only in a narrow window', async ({ page }) => {
    await page.goto('/');
    await expect(page.locator(APP_SHELL.webClient)).toBeVisible({ timeout: 10_000 });
    await expect(page.locator('html')).toHaveAttribute('data-form-factor', 'desktop');
    await expect(page.locator('html')).toHaveAttribute('data-layout', 'desktop');

    await page.setViewportSize({ width: 700, height: 900 });
    await expect(page.locator('html')).toHaveAttribute('data-layout', 'phone');
  });
});

/** Picks the item actions mode in Settings, as item_actions.spec.ts does. */
async function chooseItemActions(page: import('@playwright/test').Page, value: 'toolbar' | 'menu'): Promise<void> {
  await page.goto('/settings/user');
  await page.getByLabel('Item actions').selectOption(value);
}

const HEADINGS = '# Goal\n\nWhy.\n\n## Problem\n\n' + 'Text.\n\n'.repeat(40) + '## Direction\n\n' + 'More.\n\n'.repeat(40);

test.describe('tablet side pane, landscape', () => {
  test.use({ viewport: { width: 1024, height: 768 }, hasTouch: true, isMobile: true });

  test('the switch survives the menu setting and opens a column beside the content (Z285)', async ({ page, createOwnItem }) => {
    const title = uniqueTitle('TabletSide');
    await createOwnItem(title, HEADINGS);
    await chooseItemActions(page, 'menu');
    await page.goto(`/item/${encodeURIComponent(title)}`);
    await expect(page.locator(ITEM.title)).toContainText(title);

    const titleSwitch = page.locator('.item-title-pane-switch');
    await expect(titleSwitch).toBeVisible();
    await expect(page.locator('item-screen .button_row')).toBeHidden();

    await titleSwitch.getByRole('tab', { name: /^Related/ }).click();
    const sidebar = page.locator('right-sidebar');
    await expect(sidebar).toBeVisible();
    // Two panes: the content stays on screen, the side pane is a column to its right.
    await expect(page.locator('item-screen .item-content')).toBeVisible();
    const side = (await sidebar.boundingBox())!;
    const content = (await page.locator('item-screen .item-content').boundingBox())!;
    expect(side.x).toBeGreaterThanOrEqual(content.x + content.width - 1);
    expect(side.x + side.width).toBeLessThanOrEqual(1024 + 1);

    const tabs = sidebar.locator('.side-tabs-bar');
    await expect(tabs.getByRole('tab')).toHaveText(['Related', 'Repeats', 'Comments', 'Headings']);

    // Comments move from under the item into the side pane.
    await expect(page.locator('item-screen .item-comments-section')).toBeHidden();
    await tabs.getByRole('tab', { name: 'Comments' }).click();
    await expect(sidebar.locator('[data-side-panel="comments"]')).toBeVisible();

    // Headings lists the item's headings and jumps to one.
    await tabs.getByRole('tab', { name: 'Headings' }).click();
    await expect(sidebar.locator('[data-side-panel="related"]')).toBeHidden();
    const links = sidebar.locator('.contents-link');
    await expect(links).toHaveText(['Goal', 'Problem', 'Direction']);
    await links.nth(2).click();
    await expect(links.nth(2)).toHaveClass(/contents-link--current/);
    const heading = page.locator('item-screen .item-content').getByRole('heading', { name: 'Direction' });
    await expect.poll(async () => (await heading.boundingBox())!.y).toBeLessThan(768 * 0.3);

    // The last tab is remembered on the next item.
    const other = uniqueTitle('TabletSideNext');
    await createOwnItem(other, '# Only');
    await page.goto(`/item/${encodeURIComponent(other)}`);
    await expect(page.locator(ITEM.title)).toContainText(other);
    await expect(page.locator('right-sidebar .side-tabs-bar').getByRole('tab', { name: 'Headings' })).toHaveAttribute('aria-selected', 'true');
  });
});

test.describe('tablet side pane, portrait', () => {
  test.use({ viewport: { width: 768, height: 1024 }, hasTouch: true, isMobile: true });

  test('the side pane is a sheet over the content that keeps its place (Z285)', async ({ page, createOwnItem }) => {
    const title = uniqueTitle('TabletSheet');
    await createOwnItem(title, HEADINGS);
    await page.goto(`/item/${encodeURIComponent(title)}`);
    await page.evaluate(() => localStorage.removeItem('zealot_mobile_pane'));
    await page.reload();
    await expect(page.locator(ITEM.title)).toContainText(title);

    await page.evaluate(() => window.scrollTo(0, 600));
    const scrolled = await page.evaluate(() => window.scrollY);
    expect(scrolled).toBeGreaterThan(0);

    // Swipe in from the right edge, so nothing scrolls the page to reach a button.
    const cdp = await page.context().newCDPSession(page);
    const touch = async (type: 'touchStart' | 'touchMove' | 'touchEnd', x: number) =>
      cdp.send('Input.dispatchTouchEvent', { type, touchPoints: type === 'touchEnd' ? [] : [{ x, y: 500 }] });
    await touch('touchStart', 760);
    await touch('touchMove', 700);
    await touch('touchMove', 640);
    await touch('touchEnd', 640);
    const sidebar = page.locator('right-sidebar');
    await expect(sidebar).toBeVisible();
    await expect.poll(async () => (await sidebar.boundingBox())!.x).toBeGreaterThan(768 - 430);
    expect(await page.evaluate(() => window.scrollY)).toBe(scrolled);
    await expect(page.locator('item-screen .item-content')).toBeVisible();

    await page.keyboard.press('Escape');
    await expect(sidebar).toBeHidden();
    expect(await page.evaluate(() => window.scrollY)).toBe(scrolled);
  });
});

test.describe('tablet planner, landscape', () => {
  test.use({ viewport: { width: 1024, height: 768 }, hasTouch: true, isMobile: true });

  test('Repeats open as a column beside the day, which stays in view (Z285)', async ({ page }) => {
    await page.goto('/planner/daily/2026-04-14');
    await expect(page.locator('daily-planner-screen .planner-header h1')).toBeVisible();
    await page.locator('mobile-pane-switch').getByRole('button', { name: /^Repeats/ }).click();
    const sidebar = page.locator('right-sidebar');
    await expect(sidebar).toBeVisible();
    await expect(page.locator('daily-planner-screen .planner-section').first()).toBeVisible();
    const side = (await sidebar.boundingBox())!;
    expect(side.x).toBeGreaterThan(1024 / 2);
    // Planners have one side view, so there is no tab bar.
    await expect(sidebar.locator('.side-tabs-bar')).toHaveCount(0);
  });
});

/** Desktop and web side buttons, in order; tablets must show the same (AC6). */
const SIDE_BUTTONS = [
  'Home Page', 'New Item', 'Random Items', 'Search', 'Navigation Side View', 'Calendar',
  'Daily Planner', 'Weekly Planner', 'Monthly Planner', 'Annual Planner',
  'Types', 'Analysis', 'Rules', 'Media', 'Settings', 'Logout',
];

/** Creates an item with attributes and types in the test's own account. */
async function createRich(page: import('@playwright/test').Page, title: string, attributes: Record<string, unknown>, types: string[] = []): Promise<number> {
  const csrf = (await page.context().storageState()).cookies.find((c) => c.name === 'csfr_')?.value;
  const res = await page.request.post('/api/item', {
    data: { title, content: '', attributes, ...(types.length ? { types } : {}) },
    headers: csrf ? { 'X-Csrf-Token': csrf } : undefined,
  });
  expect(res.ok(), await res.text()).toBe(true);
  return (await res.json() as { item_id: number }).item_id;
}

async function attributesOf(page: import('@playwright/test').Page, id: number): Promise<Record<string, unknown>> {
  const res = await page.request.get(`/api/item/id/${id}`);
  expect(res.ok()).toBe(true);
  return (await res.json() as { attributes: Record<string, unknown> }).attributes;
}

test.describe('tablet navigation', () => {
  test.use({ viewport: { width: 1024, height: 768 }, hasTouch: true, isMobile: true });

  test('a rail of the desktop side buttons replaces the phone title bar; the setting swaps it for a bar (Z285)', async ({ page }) => {
    await page.goto('/');
    await expect(page.locator(APP_SHELL.webClient)).toBeVisible({ timeout: 10_000 });
    const nav = page.locator('tablet-nav');
    await expect(nav).toBeVisible();
    await expect(page.locator('mobile-title-bar')).toBeHidden();
    await expect(page.locator('html')).toHaveAttribute('data-tablet-nav', 'rail');
    expect(await nav.locator('side-button').evaluateAll((els) => els.map((el) => el.getAttribute('title')))).toEqual(SIDE_BUTTONS);

    // The rail fits a 768pt-tall screen with nothing squashed.
    const rail = (await nav.boundingBox())!;
    expect(rail.x).toBe(0);
    expect(rail.width).toBeLessThan(80);
    const heights = await nav.locator('side-button').evaluateAll((els) => els.map((el) => el.getBoundingClientRect().height));
    expect(Math.min(...heights)).toBeGreaterThanOrEqual(40);
    const last = (await nav.locator('side-button').last().boundingBox())!;
    expect(last.y + last.height).toBeLessThanOrEqual(768);

    await page.goto('/settings/user');
    await page.getByLabel('Tablet navigation').selectOption('bar');
    await expect(page.locator('html')).toHaveAttribute('data-tablet-nav', 'bar');
    const bar = (await nav.boundingBox())!;
    expect(bar.y + bar.height).toBeGreaterThanOrEqual(767);
    expect(bar.width).toBeGreaterThan(1000);
  });

  test('the bar rises above whatever covers the bottom of the screen (Z285, AC2)', async ({ page }) => {
    await page.goto('/settings/user');
    await page.getByLabel('Tablet navigation').selectOption('bar');
    const nav = page.locator('tablet-nav');
    await expect(nav).toBeVisible();
    // Stand in for iPadOS's keyboard bar: the visual viewport loses its bottom 60px.
    await page.evaluate(() => {
      const vv = window.visualViewport!;
      Object.defineProperty(vv, 'height', { configurable: true, get: () => window.innerHeight - 60 });
      vv.dispatchEvent(new Event('resize'));
    });
    await expect.poll(async () => {
      const box = (await nav.boundingBox())!;
      return Math.round(box.y + box.height);
    }).toBe(768 - 60);
  });

  test('⌘\\ cycles the rail through icons, labels and hidden (Z285)', async ({ page }) => {
    await page.goto('/');
    const nav = page.locator('tablet-nav');
    await expect(nav).toBeVisible();
    await page.evaluate(() => (customElements.get('tablet-nav') as unknown as { cycleRail(): void }).cycleRail());
    await expect(page.locator('html')).toHaveAttribute('data-rail', 'labels');
    await expect(nav.locator('side-button .side-button-label').first()).toBeVisible();
    await page.evaluate(() => (customElements.get('tablet-nav') as unknown as { cycleRail(): void }).cycleRail());
    await expect(nav).toBeHidden();
    await page.reload();
    await expect(page.locator('html')).toHaveAttribute('data-rail', 'hidden');
  });

  test('dropping an item on a planner button plans it, as on desktop (Z285, AC7)', async ({ page, createOwnItem }) => {
    const title = uniqueTitle('TabletDrop');
    const id = await createOwnItem(title, 'x');
    await page.goto(`/item/${encodeURIComponent(title)}`);
    await expect(page.locator(ITEM.title)).toContainText(title);
    // The drop zone reads the item id from text/plain, as a drag from a card or title icon carries it.
    // A long-press drag on the iPad itself is a manual check (Z285-070).
    const drop = async (button: string) => {
      await page.locator(`tablet-nav side-button[title="${button}"]`).evaluate((el, itemId) => {
        const data = new DataTransfer();
        data.setData('text/plain', String(itemId));
        el.dispatchEvent(new DragEvent('dragover', { bubbles: true, cancelable: true, dataTransfer: data }));
        el.dispatchEvent(new DragEvent('drop', { bubbles: true, cancelable: true, dataTransfer: data }));
      }, id);
    };
    const today = await page.evaluate(() => {
      const d = new Date();
      return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`;
    });
    await drop('Daily Planner');
    await expect.poll(async () => (await attributesOf(page, id))['Date']).toBe(today);
    await drop('Monthly Planner');
    await expect.poll(async () => (await attributesOf(page, id))['Month']).toBe(Number(today.slice(5, 7)));
    expect((await attributesOf(page, id))['Year']).toBe(Number(today.slice(0, 4)));
  });

  test('the Daily Planner button rings today\'s Repeats (Z285, AC8)', async ({ page }) => {
    const prefix = uniqueTitle('TabletRing');
    for (let i = 0; i < 2; i++) {
      await createRich(page, `${prefix}_${i}`, { Schedule: '1111111', 'Time of Day': 'Morning' }, ['Repeat']);
    }
    await page.goto('/planner/daily');
    const daily = page.locator('tablet-nav side-button[title="Daily Planner"]');
    await expect(daily).toHaveAttribute('data-repeats', '0/2');
    await page.locator('mobile-pane-switch').getByRole('button', { name: /^Repeats/ }).click();
    await page.locator('right-sidebar .sidebar-repeat-row', { hasText: `${prefix}_0` }).locator('.sidebar-repeat-check').click();
    await expect(daily).toHaveAttribute('data-repeats', '1/2');
  });
});

test.describe('navigation off tablets', () => {
  test('phones keep the title bar and desktop keeps its side buttons (Z285)', async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await page.goto('/');
    await expect(page.locator(APP_SHELL.webClient)).toBeVisible({ timeout: 10_000 });
    await expect(page.locator('tablet-nav')).toBeHidden();
    await expect(page.locator('mobile-title-bar')).toBeVisible();

    await page.setViewportSize({ width: 1440, height: 900 });
    await expect(page.locator('tablet-nav')).toBeHidden();
    await expect(page.locator('#main_web_ui > side-buttons side-button')).toHaveCount(SIDE_BUTTONS.length);
  });
});

// iPadOS Safari's user agent, so the page sees an Apple device and answers to ⌘.
const IPAD_UA = 'Mozilla/5.0 (iPad; CPU OS 16_7 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/16.6 Mobile/15E148 Safari/604.1';

test.describe('tablet keyboard', () => {
  test.use({ viewport: { width: 1024, height: 768 }, hasTouch: true, isMobile: true, userAgent: IPAD_UA });

  test('⌘J, ⌘\\, ⌘P and ⌘[ work, and holding ⌘ shows the cheat sheet (Z285, AC11)', async ({ page, createOwnItem }) => {
    const first = uniqueTitle('TabletKeysA');
    const second = uniqueTitle('TabletKeysB');
    await createOwnItem(first, 'a');
    await createOwnItem(second, 'b');
    await page.goto(`/item/${encodeURIComponent(first)}`);
    await expect(page.locator(ITEM.title)).toContainText(first);
    await page.goto(`/item/${encodeURIComponent(second)}`);
    await expect(page.locator(ITEM.title)).toContainText(second);

    // ⌘J opens and closes the side pane.
    const sidebar = page.locator('right-sidebar');
    await expect(sidebar).toBeHidden();
    await page.keyboard.press('Meta+j');
    await expect(sidebar).toBeVisible();
    await page.keyboard.press('Meta+j');
    await expect(sidebar).toBeHidden();

    // ⌘\ cycles the rail.
    await expect(page.locator('html')).toHaveAttribute('data-rail', 'icons');
    await page.keyboard.press('Meta+Backslash');
    await expect(page.locator('html')).toHaveAttribute('data-rail', 'labels');

    // Holding ⌘ alone shows the cheat sheet, with the new keys in it; letting go closes it.
    await page.keyboard.down('Meta');
    const sheet = page.locator('.shortcut-sheet');
    await expect(sheet).toBeVisible();
    await expect(sheet.locator('dd', { hasText: 'Toggle Side Pane' })).toBeVisible();
    await expect(sheet.locator('dt', { hasText: '⌘J' })).toBeVisible();
    await page.keyboard.up('Meta');
    await expect(sheet).toBeHidden();

    // ⌘P opens the command palette on tablets too.
    await page.keyboard.press('Meta+p');
    await expect(page.locator('.command-palette-row').first()).toBeVisible();
    // The palette focuses its search box a frame after opening; Escape closes it from there.
    await expect.poll(() => page.evaluate(() => document.activeElement?.tagName)).toBe('INPUT');
    await page.keyboard.press('Escape');
    await expect(page.locator('.command-palette-row')).toHaveCount(0);

    // ⌘[ goes back.
    await page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());
    await page.keyboard.press('Meta+BracketLeft');
    await expect(page.locator(ITEM.title)).toContainText(first);
  });
});

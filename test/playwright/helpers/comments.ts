import type { Page } from '@playwright/test';
import { expect } from '@playwright/test';

/**
 * Opens an item's or planner's comments. On tablet and desktop an item's
 * comments live in the side pane's Comments tab (Z285, Z288); elsewhere the
 * Comments section starts collapsed and opens from its heading.
 */
export async function expandComments(page: Page): Promise<void> {
  const tab = page.locator('right-sidebar .side-tabs-bar').getByRole('tab', { name: 'Comments' });
  const toggle = page.locator('.collapsible-toggle:visible', { hasText: 'Comments' });
  await expect(tab.or(toggle).first()).toBeVisible();
  if (await tab.isVisible()) {
    await tab.click();
    await expect(tab).toHaveAttribute('aria-selected', 'true');
    return;
  }
  if ((await toggle.getAttribute('aria-expanded')) !== 'true') await toggle.click();
  await expect(toggle).toHaveAttribute('aria-expanded', 'true');
}

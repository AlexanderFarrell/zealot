import { afterEach, describe, expect, it, vi } from 'vitest';
import { formatHotkey } from './shortcuts';
import { tabKeys } from './tab_keys';

describe('tab keys (Z288)', () => {
    afterEach(() => vi.restoreAllMocks());

    it('uses ⌃ digits and ⌘⇧] on a Mac', () => {
        vi.spyOn(navigator, 'platform', 'get').mockReturnValue('MacIntel');
        const keys = tabKeys();
        expect(formatHotkey(keys.jump(3))).toBe('⌃3');
        expect(keys.next.map(formatHotkey)).toEqual(['⌃Tab', '⌘⇧]']);
        expect(keys.previous.map(formatHotkey)).toEqual(['⌃⇧Tab', '⌘⇧[']);
        expect(formatHotkey(keys.reopen)).toBe('⌘⇧T');
    });

    it('uses Alt digits and Ctrl+PageDown on Linux', () => {
        vi.spyOn(navigator, 'platform', 'get').mockReturnValue('Linux x86_64');
        const keys = tabKeys();
        expect(formatHotkey(keys.jump(3))).toBe('Alt+3');
        expect(keys.next.map(formatHotkey)).toEqual(['Ctrl+Tab', 'Ctrl+PageDown']);
        expect(keys.previous.map(formatHotkey)).toEqual(['Ctrl+Shift+Tab', 'Ctrl+PageUp']);
        expect(formatHotkey(keys.reopen)).toBe('Ctrl+Shift+T');
    });
});

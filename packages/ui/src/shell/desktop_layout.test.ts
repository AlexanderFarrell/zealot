import { afterEach, describe, expect, it, vi } from 'vitest';
import { AppSettings, commands } from '@websoil/engine';
import { formatHotkey } from './shortcuts';
import { DesktopLayoutCommands, focusModeHotkey, installDesktopLayout, isFocusMode, registerDesktopLayoutCommands, setFocusMode, toggleLeftPanel } from './desktop_layout';

describe('desktop layout (Z288)', () => {
    afterEach(() => {
        vi.restoreAllMocks();
        document.documentElement.removeAttribute('data-layout');
        document.documentElement.removeAttribute('data-focus');
        document.body.innerHTML = '';
    });

    it('uses ⌘. for focus mode on a Mac and Ctrl+Alt+F on Linux', () => {
        vi.spyOn(navigator, 'platform', 'get').mockReturnValue('MacIntel');
        expect(formatHotkey(focusModeHotkey())).toBe('⌘.');
        vi.spyOn(navigator, 'platform', 'get').mockReturnValue('Linux x86_64');
        expect(formatHotkey(focusModeHotkey())).toBe('Ctrl+Alt+F');
    });

    it('registers the sidebar and side-tab keys', () => {
        vi.spyOn(navigator, 'platform', 'get').mockReturnValue('Linux x86_64');
        registerDesktopLayoutCommands();
        const keys = (name: string) => commands.runner.Commands.get(name)?.hotkeys.map(formatHotkey);
        expect(keys(DesktopLayoutCommands.toggleLeftPanel)).toEqual(['Ctrl+B']);
        expect(keys(DesktopLayoutCommands.sideTab(3))).toEqual(['Ctrl+Alt+3']);
        expect(keys('Search Items')).toEqual(['Ctrl+Shift+F']);
        expect(keys('Open Nav Sidebar')).toEqual(['Ctrl+Shift+E']);
        expect(keys('Open Calendar')).toEqual(['Ctrl+Shift+C']);
    });

    it('toggles the left panel class', () => {
        document.body.innerHTML = '<main id="main_web_ui"></main>';
        toggleLeftPanel();
        expect(document.getElementById('main_web_ui')!.classList.contains('left-panel-collapsed')).toBe(true);
    });

    it('enters focus mode and leaves on Esc', () => {
        installDesktopLayout();
        setFocusMode(true);
        expect(isFocusMode()).toBe(true);
        document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }));
        expect(isFocusMode()).toBe(false);
    });

    it('mirrors the readable width setting on the root', () => {
        installDesktopLayout();
        AppSettings.set({ readable_width: 'full' });
        expect(document.documentElement.getAttribute('data-readable')).toBe('full');
        AppSettings.set({ readable_width: 'readable' });
        expect(document.documentElement.getAttribute('data-readable')).toBe('readable');
    });
});

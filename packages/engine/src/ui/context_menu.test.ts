import { describe, expect, it } from 'vitest';
import { attachContextMenus, registerContextMenu, showContextMenu } from './context_menu';

// Desktop popout windows are separate documents; a right-click there must open
// the menu in that document, not in the main window.
describe('context menus in another document', () => {
    it('opens in the document that was right-clicked', () => {
        const popout = document.implementation.createHTMLDocument('popout');
        attachContextMenus(popout);
        const row = popout.createElement('div');
        popout.body.appendChild(row);
        registerContextMenu(row, () => [{ label: 'Open in New Tab' }]);

        const event = new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 10, clientY: 10 });
        row.dispatchEvent(event);

        expect(event.defaultPrevented).toBe(true);
        expect(popout.querySelector('#context-menu-overlay .ctx-menu-item')?.textContent).toBe('Open in New Tab');
        expect(document.querySelector('#context-menu-overlay .ctx-menu-item')).toBeNull();
    });

    it('opens a menu shown from code in the given document', () => {
        const popout = document.implementation.createHTMLDocument('popout');
        showContextMenu([{ label: 'Copy Link' }], 5, 5, popout);
        expect(popout.querySelector('#context-menu-overlay .ctx-menu-item')?.textContent).toBe('Copy Link');
    });
});

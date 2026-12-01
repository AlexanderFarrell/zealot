import { afterEach, describe, expect, it, vi } from 'vitest';
import {
    AppPaths, bindLinkOpening, canOpenInNewTab, canOpenInNewWindow, linkOpenActions,
    linkTarget, openFromEvent, registerLink, setLinkOpeners,
    externalUrlFromHref, installExternalLinkHandler, openExternal,
} from './link_opening';

const isMac = navigator.platform.toUpperCase().includes('MAC');
const mod = isMac ? { metaKey: true } : { ctrlKey: true };

function fakeOpeners() {
    const newTab = vi.fn<(path: string) => void>();
    const newWindow = vi.fn<(path: string) => void>();
    setLinkOpeners({ newTab, newWindow });
    return { newTab, newWindow };
}

afterEach(() => {
    setLinkOpeners({});
    document.body.innerHTML = '';
});

describe('AppPaths', () => {
    it('matches the navigator routes', () => {
        expect(AppPaths.item('A/B Notes')).toBe('/item/A%2FB%20Notes');
        expect(AppPaths.itemId(42)).toBe('/item_id/42');
        expect(AppPaths.planner('weekly', '2026-W46')).toBe('/planner/weekly/2026-W46');
        expect(AppPaths.type('Ticket')).toBe('/types/Ticket');
    });
});

describe('linkTarget', () => {
    it('reads browser conventions', () => {
        expect(linkTarget(new MouseEvent('click'))).toBe('here');
        expect(linkTarget(new MouseEvent('click', mod))).toBe('tab');
        expect(linkTarget(new MouseEvent('auxclick', { button: 1 }))).toBe('tab');
        expect(linkTarget(new MouseEvent('click', { shiftKey: true }))).toBe('window');
        expect(linkTarget(new KeyboardEvent('keydown', { key: 'Enter', ...mod }))).toBe('tab');
        expect(linkTarget(new KeyboardEvent('keydown', { key: 'Enter', shiftKey: true }))).toBe('window');
    });

    it('ignores the other platform modifier', () => {
        const other = isMac ? { ctrlKey: true } : { metaKey: true };
        expect(linkTarget(new MouseEvent('click', other))).toBe('here');
    });
});

describe('platform openers', () => {
    it('offers both actions where the platform has tabs and windows', () => {
        const { newTab, newWindow } = fakeOpeners();
        const actions = linkOpenActions('/item_id/1');
        expect(actions.map((a) => a.label)).toEqual(['Open in New Tab', 'Open in New Window']);
        actions[0]!.onClick!();
        actions[1]!.onClick!();
        expect(newTab).toHaveBeenCalledWith('/item_id/1');
        expect(newWindow).toHaveBeenCalledWith('/item_id/1');
    });

    it('offers nothing on a platform with neither (phones)', () => {
        setLinkOpeners({});
        expect(canOpenInNewTab()).toBe(false);
        expect(canOpenInNewWindow()).toBe(false);
        expect(linkOpenActions('/item_id/1')).toEqual([]);
        expect(openFromEvent(new MouseEvent('click', mod), '/item_id/1')).toBe(false);
    });

    it('opens from a modified event only', () => {
        const { newTab, newWindow } = fakeOpeners();
        expect(openFromEvent(new MouseEvent('click'), '/a')).toBe(false);
        expect(openFromEvent(new MouseEvent('click', mod), '/a')).toBe(true);
        expect(openFromEvent(new MouseEvent('click', { shiftKey: true }), '/b')).toBe(true);
        expect(newTab).toHaveBeenCalledWith('/a');
        expect(newWindow).toHaveBeenCalledWith('/b');
    });
});

describe('bindLinkOpening', () => {
    it('opens a modified click elsewhere and keeps it from the element handler', () => {
        const { newTab } = fakeOpeners();
        const el = document.createElement('button');
        document.body.appendChild(el);
        const navigate = vi.fn();
        bindLinkOpening(el, () => '/item_id/7');
        el.addEventListener('click', navigate);

        el.dispatchEvent(new MouseEvent('click', { bubbles: true, ...mod }));
        expect(newTab).toHaveBeenCalledWith('/item_id/7');
        expect(navigate).not.toHaveBeenCalled();

        el.dispatchEvent(new MouseEvent('click', { bubbles: true }));
        expect(navigate).toHaveBeenCalledTimes(1);
    });

    it('covers clicks on children, before their own handlers', () => {
        const { newWindow } = fakeOpeners();
        const row = document.createElement('div');
        const child = document.createElement('button');
        row.appendChild(child);
        document.body.appendChild(row);
        const childClick = vi.fn();
        child.addEventListener('click', childClick);
        bindLinkOpening(row, () => '/types/Ticket');

        child.dispatchEvent(new MouseEvent('click', { bubbles: true, shiftKey: true }));
        expect(newWindow).toHaveBeenCalledWith('/types/Ticket');
        expect(childClick).not.toHaveBeenCalled();
    });

    it('lets the click through when there is no path', () => {
        const { newTab } = fakeOpeners();
        const el = document.createElement('span');
        const own = vi.fn();
        bindLinkOpening(el, () => null);
        el.addEventListener('click', own);
        el.dispatchEvent(new MouseEvent('click', mod));
        expect(newTab).not.toHaveBeenCalled();
        expect(own).toHaveBeenCalled();
    });
});

describe('registerLink', () => {
    it('puts the open actions first, then the extras', () => {
        fakeOpeners();
        const el = document.createElement('button');
        document.body.appendChild(el);
        registerLink(el, () => '/planner/daily/2026-11-14', () => [{ label: 'Open in Time Blocks' }]);
        const event = new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 5, clientY: 5 });
        el.dispatchEvent(event);
        expect(event.defaultPrevented).toBe(true);
        const labels = Array.from(document.querySelectorAll('#context-menu-overlay button')).map((b) => b.textContent);
        expect(labels).toEqual(['Open in New Tab', 'Open in New Window', 'Open in Time Blocks']);
    });

    it('leaves the native menu alone when it has nothing to show', () => {
        setLinkOpeners({});
        const el = document.createElement('button');
        document.body.appendChild(el);
        registerLink(el, () => '/item_id/1');
        const event = new MouseEvent('contextmenu', { bubbles: true, cancelable: true });
        el.dispatchEvent(event);
        expect(event.defaultPrevented).toBe(false);
    });
});

describe('external links', () => {
    it('only treats http, https, mailto and tel off this origin as external', () => {
        const origin = 'http://localhost:8080';
        expect(externalUrlFromHref('https://github.com/a/b', origin)).toBe('https://github.com/a/b');
        expect(externalUrlFromHref('mailto:a@b.co', origin)).toBe('mailto:a@b.co');
        expect(externalUrlFromHref('tel:+4400000000', origin)).toBe('tel:+4400000000');
        expect(externalUrlFromHref('http://localhost:8080/item/1', origin)).toBeNull();
        expect(externalUrlFromHref('/item/1', origin)).toBeNull();
        expect(externalUrlFromHref('#top', origin)).toBeNull();
        expect(externalUrlFromHref('zealot://item/5', origin)).toBeNull();
        expect(externalUrlFromHref('javascript:alert(1)', origin)).toBeNull();
        expect(externalUrlFromHref(null, origin)).toBeNull();
    });

    it('opens through the platform opener, else a new tab', () => {
        const external = vi.fn<(url: string) => void>();
        setLinkOpeners({ external });
        openExternal('https://example.com/');
        expect(external).toHaveBeenCalledWith('https://example.com/');

        setLinkOpeners({});
        const open = vi.spyOn(window, 'open').mockReturnValue(null);
        openExternal('https://example.com/');
        expect(open).toHaveBeenCalledWith('https://example.com/', '_blank', 'noopener,noreferrer');
        open.mockRestore();
    });

    it('routes anchor clicks to the system opener only when the platform has one', () => {
        document.body.innerHTML = '<a id="ext" href="https://example.com/x">x</a><a id="in" href="/item/1">y</a>';
        installExternalLinkHandler(document);
        const external = vi.fn<(url: string) => void>();
        const click = (id: string) => {
            const event = new MouseEvent('click', { bubbles: true, cancelable: true, button: 0 });
            document.getElementById(id)!.dispatchEvent(event);
            return event.defaultPrevented;
        };
        setLinkOpeners({ external });
        expect(click('ext')).toBe(true);
        expect(external).toHaveBeenCalledWith('https://example.com/x');
        expect(click('in')).toBe(false);
        expect(external).toHaveBeenCalledTimes(1);
    });
});

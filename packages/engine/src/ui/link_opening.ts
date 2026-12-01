import type { ContextAction } from './context_menu';
import { showContextMenu } from './context_menu';
import type { PlannerView } from './navigator';

/**
 * How each platform opens an app path somewhere other than the current view.
 * A missing opener means the platform has no such place (phones have neither),
 * so its menu entries and shortcuts are left out rather than doing something odd.
 */
export interface LinkOpeners {
    newTab?: (path: string) => void;
    newWindow?: (path: string) => void;
    /**
     * Opens a URL that leaves Zealot. The Tauri apps set this to the system
     * opener, because their webviews silently ignore `window.open` and
     * `target="_blank"`. Browsers leave it unset and open a new tab.
     */
    external?: (url: string) => void;
}

// The browser default: a tab, and a separate window sized like a popup.
let openers: LinkOpeners = {
    newTab: (path) => { window.open(path, '_blank'); },
    newWindow: (path) => { window.open(path, '_blank', 'popup,width=1100,height=800'); },
};

export function setLinkOpeners(next: LinkOpeners): void {
    openers = next;
}

/** Schemes that may leave the app. Everything else stays in the webview. */
const EXTERNAL_SCHEMES = new Set(['http:', 'https:', 'mailto:', 'tel:']);

/**
 * The absolute URL for an href that leaves the app, or null for in-app hrefs:
 * relative paths, fragments, `zealot:`, `javascript:`, `blob:`, `data:`, and
 * any http(s) URL on `appOrigin` itself.
 */
export function externalUrlFromHref(href: string | null | undefined, appOrigin: string): string | null {
    if (!href) return null;
    let url: URL;
    try {
        url = new URL(href);
    } catch {
        return null; // Relative or malformed: not external.
    }
    if (!EXTERNAL_SCHEMES.has(url.protocol)) return null;
    if ((url.protocol === 'http:' || url.protocol === 'https:') && url.origin === appOrigin) return null;
    return url.href;
}

/** Opens `url` outside the app: the system opener in the apps, a new tab in a browser. */
export function openExternal(url: string): void {
    if (openers.external) {
        openers.external(url);
        return;
    }
    window.open(url, '_blank', 'noopener,noreferrer');
}

/**
 * In the apps, sends every click on an external anchor to the system opener,
 * so links in rendered content, attribute fields and modals all work without
 * each one calling `openExternal`. Browsers have no `external` opener and keep
 * their own link behaviour. Capture phase, so it runs before ProseMirror's and
 * the screens' click handlers.
 */
export function installExternalLinkHandler(doc: Document = document): void {
    doc.addEventListener('click', (event) => {
        if (!openers.external || event.defaultPrevented || event.button !== 0) return;
        const anchor = (event.target as Element | null)?.closest?.('a[href]');
        if (!anchor) return;
        const url = externalUrlFromHref(anchor.getAttribute('href'), doc.defaultView?.location.origin ?? '');
        if (url === null) return;
        event.preventDefault();
        event.stopPropagation();
        openExternal(url);
    }, true);
}

export function canOpenInNewTab(): boolean {
    return openers.newTab !== undefined;
}

export function canOpenInNewWindow(): boolean {
    return openers.newWindow !== undefined;
}

export function openInNewTab(path: string): void {
    openers.newTab?.(path);
}

export function openInNewWindow(path: string): void {
    openers.newWindow?.(path);
}

// App paths, matching what every Navigator navigates to.
export const AppPaths = {
    item: (title: string): string => `/item/${encodeURIComponent(title)}`,
    itemId: (id: number): string => `/item_id/${id}`,
    planner: (view: PlannerView, date: string): string => `/planner/${view}/${date}`,
    type: (name: string): string => `/types/${encodeURIComponent(name)}`,
};

/** "Open in New Tab" and "Open in New Window", for the ones this platform has. */
export function linkOpenActions(path: string): ContextAction[] {
    const actions: ContextAction[] = [];
    if (openers.newTab) actions.push({ label: 'Open in New Tab', onClick: () => openInNewTab(path) });
    if (openers.newWindow) actions.push({ label: 'Open in New Window', onClick: () => openInNewWindow(path) });
    return actions;
}

const isMac = (): boolean => typeof navigator !== 'undefined' && navigator.platform.toUpperCase().includes('MAC');

/**
 * Where a click or Enter press asks to open a link, following browser
 * conventions: Cmd (Ctrl off macOS) or the middle button for a new tab,
 * Shift for a new window. `here` is a plain click.
 */
export function linkTarget(event: MouseEvent | KeyboardEvent): 'here' | 'tab' | 'window' {
    // Duck-typed: a popout window's events come from that window's realm.
    if ('button' in event && event.button === 1) return 'tab';
    const mod = isMac() ? event.metaKey : event.ctrlKey;
    if (mod) return 'tab';
    if (event.shiftKey) return 'window';
    return 'here';
}

/**
 * Opens `path` in a new tab or window when the event asks for one and the
 * platform has it. Returns true when it did, so the caller skips its normal
 * navigation.
 */
export function openFromEvent(event: MouseEvent | KeyboardEvent, path: string): boolean {
    const target = linkTarget(event);
    if (target === 'tab' && openers.newTab) {
        openInNewTab(path);
        return true;
    }
    if (target === 'window' && openers.newWindow) {
        openInNewWindow(path);
        return true;
    }
    return false;
}

const boundLinks = new WeakSet<HTMLElement>();

/**
 * Makes an element that navigates on click behave like a link: Cmd/middle
 * click opens a new tab, Shift-click a new window. Runs in the capture phase
 * so the element's own click handler never sees a modified click it would
 * treat as a plain one. `getPath` returns null when there is nothing to open.
 */
export function bindLinkOpening(element: HTMLElement, getPath: () => string | null): void {
    if (boundLinks.has(element)) return;
    boundLinks.add(element);
    const handle = (event: MouseEvent): void => {
        if (linkTarget(event) === 'here') return;
        const path = getPath();
        if (path === null) return;
        if (openFromEvent(event, path)) {
            event.preventDefault();
            event.stopImmediatePropagation();
        }
    };
    element.addEventListener('click', handle, { capture: true });
    element.addEventListener('auxclick', handle, { capture: true });
    // Stop the middle button's autoscroll so auxclick still fires.
    element.addEventListener('mousedown', (event) => {
        if (event.button === 1) event.preventDefault();
    });
}

/**
 * A link-like element in one call: modifier clicks plus a context menu with
 * the platform's open actions, followed by `extra` actions after a separator.
 * The menu listener lives on the element, so it goes away with it.
 */
export function registerLink(
    element: HTMLElement,
    getPath: () => string | null,
    extra: () => ContextAction[] = () => [],
): void {
    bindLinkOpening(element, getPath);
    element.addEventListener('contextmenu', (event) => {
        const path = getPath();
        const opens = path === null ? [] : linkOpenActions(path);
        const rest = extra();
        const actions = opens.length > 0 && rest.length > 0
            ? [...opens, { separator: true }, ...rest]
            : [...opens, ...rest];
        if (actions.length === 0) return;
        event.preventDefault();
        event.stopPropagation();
        showContextMenu(actions, event.clientX, event.clientY, element.ownerDocument);
    });
}

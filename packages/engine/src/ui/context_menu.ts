export interface ContextAction {
    label?: string;
    onClick?: () => void;
    danger?: boolean;
    separator?: boolean;
}

const registry = new Map<HTMLElement, () => ContextAction[]>();

export function registerContextMenu(element: HTMLElement, getActions: () => ContextAction[]): void {
    registry.set(element, getActions);
}

export function unregisterContextMenu(element: HTMLElement): void {
    registry.delete(element);
}

export function unregisterContextMenuIn(container: HTMLElement): void {
    for (const [el] of registry) {
        if (container.contains(el)) {
            registry.delete(el);
        }
    }
}

// Duck-typed rather than instanceof: nodes and events in a popout window can
// belong to that window's realm, where the main window's classes don't match.
function isEditableTarget(target: EventTarget | null): boolean {
    const el = target as HTMLElement | null;
    if (!el || typeof el.closest !== 'function') return false;
    if (el.isContentEditable) return true;
    return el.closest('input, textarea, select, [contenteditable]') !== null;
}

function findRegisteredAncestor(target: EventTarget | null): HTMLElement | null {
    let node = target as Node | null;
    if (!node || !('parentNode' in node)) return null;
    while (node) {
        if (registry.has(node as HTMLElement)) {
            return node as HTMLElement;
        }
        node = node.parentNode;
    }
    return null;
}

// One overlay per document: popout windows are separate documents that the
// main window's code renders into, and a menu must open in the window clicked.
const overlays = new WeakMap<Document, HTMLDivElement>();
let openOverlay: HTMLDivElement | null = null;
// The document the user last pressed or right-clicked in; menus opened from
// code (an overflow button) open there.
let lastDocument: Document | null = typeof document !== 'undefined' ? document : null;

function getOrCreateOverlay(doc: Document): HTMLDivElement {
    let overlay = overlays.get(doc);
    if (!overlay || !overlay.isConnected) {
        overlay = doc.createElement('div');
        overlay.id = 'context-menu-overlay';
        doc.body.appendChild(overlay);
        overlays.set(doc, overlay);
    }
    return overlay;
}

function closeMenu(): void {
    if (!openOverlay) return;
    openOverlay.style.display = 'none';
    openOverlay.innerHTML = '';
    openOverlay = null;
}

/**
 * Open the context menu at a point, e.g. from an overflow ("more") button.
 * `doc` is the window's document to open it in, by default the one the user
 * last interacted with.
 */
export function showContextMenu(actions: ContextAction[], x: number, y: number, doc?: Document): void {
    if (actions.length === 0) return;
    showMenu(actions, x, y, doc ?? lastDocument ?? document);
}

function showMenu(actions: ContextAction[], x: number, y: number, doc: Document): void {
    closeMenu();
    const el = getOrCreateOverlay(doc);
    el.innerHTML = '';
    openOverlay = el;

    const itemEls: HTMLButtonElement[] = [];

    for (const action of actions) {
        if (action.separator) {
            const hr = doc.createElement('hr');
            hr.className = 'ctx-menu-separator';
            el.appendChild(hr);
            continue;
        }
        const btn = doc.createElement('button');
        btn.type = 'button';
        btn.className = 'ctx-menu-item';
        if (action.danger) btn.classList.add('ctx-menu-item--danger');
        btn.textContent = action.label ?? '';
        btn.addEventListener('click', (e) => {
            e.stopPropagation();
            closeMenu();
            action.onClick?.();
        });
        el.appendChild(btn);
        itemEls.push(btn);
    }

    // Position off-screen first to calculate its size
    el.style.left = '-9999px';
    el.style.top = '-9999px';
    el.style.display = 'block';

    const rect = el.getBoundingClientRect();
    const view = doc.defaultView ?? window;
    el.style.left = `${Math.min(x, view.innerWidth - rect.width - 8)}px`;
    el.style.top = `${Math.min(y, view.innerHeight - rect.height - 8)}px`;

    const handleKeydown = (e: KeyboardEvent): void => {
        if (e.key === 'Escape') {
            closeMenu();
            return;
        }
        if (e.key === 'ArrowDown') {
            e.preventDefault();
            const idx = itemEls.indexOf(doc.activeElement as HTMLButtonElement);
            itemEls[(idx + 1) % itemEls.length]?.focus();
        }
        if (e.key === 'ArrowUp') {
            e.preventDefault();
            const idx = itemEls.indexOf(doc.activeElement as HTMLButtonElement);
            itemEls[(idx - 1 + itemEls.length) % itemEls.length]?.focus();
        }
    };

    el.addEventListener('keydown', handleKeydown);
}

const attachedDocuments = new WeakSet<Document>();

/**
 * Listens for right-clicks in `doc`. The main document is attached on load;
 * a desktop popout window attaches its own document when it opens.
 */
export function attachContextMenus(doc: Document): void {
    if (attachedDocuments.has(doc)) return;
    attachedDocuments.add(doc);
    const view = doc.defaultView;

    const remember = (): void => { lastDocument = doc; };
    doc.addEventListener('pointerdown', remember, { capture: true });
    doc.addEventListener('keydown', remember, { capture: true });

    doc.addEventListener('contextmenu', (e: MouseEvent) => {
        lastDocument = doc;
        if (isEditableTarget(e.target)) return;
        const el = findRegisteredAncestor(e.target);
        if (!el) return;
        e.preventDefault();
        const getActions = registry.get(el);
        if (!getActions) return;
        const actions = getActions();
        if (actions.length === 0) return;
        showMenu(actions, e.clientX, e.clientY, doc);
    }, { capture: false });

    doc.addEventListener('click', () => {
        closeMenu();
    }, { capture: true });

    doc.addEventListener('keydown', (e: KeyboardEvent) => {
        if (e.key === 'Escape') closeMenu();
    });

    view?.addEventListener('scroll', () => {
        closeMenu();
    }, { passive: true });
}

if (typeof document !== 'undefined') {
    attachContextMenus(document);
}

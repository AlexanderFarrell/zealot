import { DockviewComponent } from 'dockview-core';
import type { IContentRenderer, ITabRenderer, GroupPanelPartInitParameters, TabPartInitParameters, IDockviewPanel } from 'dockview-core';
import { ITEM_ID_DRAG_TYPE, attach_hotkeys, attachContextMenus, getRightSidebarHost, getZoom, onZoomChange, registerContextMenu, setActiveItem } from '@websoil/engine';
import { icons } from '@zealot/content';
import type { DesktopNavigator, IconMaker } from './desktop_navigator';
import { ClosedTabs } from '@zealot/ui/src/shell/closed_tabs';


interface PanelParams {
    path: string;
}

// Map from panel id → content element, so getActiveContent() can find the div
// without going through updateParameters (which triggers update() → infinite loop risk).
const panelContentMap = new Map<string, HTMLElement>();

interface PanelHistory {
    current: string;
    back: string[];
    forward: string[];
}

// Per-tab back/forward stacks, keyed by panel id. Kept independent of window.history,
// which is a single global stack and can't represent each tab's own navigation path.
const panelHistoryMap = new Map<string, PanelHistory>();

/**
 * A dock tab with the screen's icon before its title (Z288): the item's own
 * icon, or one per screen kind. Middle-click closes it; right-click offers
 * Duplicate. Closing goes through the dock host so the tab can be reopened.
 */
export class ZealotTab implements ITabRenderer {
    readonly element: HTMLElement;
    private readonly icon: HTMLElement;
    private readonly label: HTMLElement;
    private panelId = '';
    private unsubscribe: (() => void) | null = null;
    private disposeTitle: { dispose(): void } | null = null;

    constructor(private readonly host: DesktopDockHost) {
        this.element = document.createElement('div');
        this.element.className = 'dv-default-tab zealot-tab';
        this.icon = document.createElement('span');
        this.icon.className = 'zealot-tab-icon';
        this.label = document.createElement('div');
        this.label.className = 'dv-default-tab-content';
        const action = document.createElement('div');
        action.className = 'dv-default-tab-action';
        const close = document.createElement('img');
        close.src = icons.close;
        close.alt = '';
        close.className = 'zealot-tab-close';
        action.appendChild(close);
        action.title = 'Close tab';
        action.addEventListener('pointerdown', (event) => event.preventDefault());
        action.addEventListener('click', (event) => {
            event.preventDefault();
            event.stopPropagation();
            this.host.closePanel(this.panelId);
        });
        // Middle-click closes, as in browsers; stop the autoscroll so auxclick fires.
        this.element.addEventListener('mousedown', (event) => {
            if (event.button === 1) event.preventDefault();
        });
        this.element.addEventListener('auxclick', (event) => {
            if (event.button !== 1) return;
            event.preventDefault();
            this.host.closePanel(this.panelId);
        });
        this.element.append(this.icon, this.label, action);
    }

    init(params: TabPartInitParameters): void {
        this.panelId = params.api.id;
        this.label.textContent = params.title ?? '';
        this.disposeTitle = params.api.onDidTitleChange((event) => {
            this.label.textContent = event.title;
        });
        this.unsubscribe = this.host.onPanelIcon(this.panelId, (make) => this.showIcon(make));
        registerContextMenu(this.element, () => [
            { label: 'Duplicate Tab', onClick: () => this.host.duplicatePanel(this.panelId) },
            { label: 'Close Tab', onClick: () => this.host.closePanel(this.panelId) },
        ]);
    }

    private showIcon(make: IconMaker | null): void {
        let el: HTMLElement | null;
        try {
            el = make?.() ?? null;
        } catch {
            el = null;
        }
        if (!el) {
            const img = document.createElement('img');
            img.src = icons.doc;
            img.alt = '';
            el = img;
        }
        this.icon.replaceChildren(el);
    }

    dispose(): void {
        this.unsubscribe?.();
        this.disposeTitle?.dispose();
    }
}

export class ZealotPanelContent implements IContentRenderer {
    readonly element: HTMLElement;
    private _api: GroupPanelPartInitParameters['api'] | null = null;
    private _dockHost: DesktopDockHost | null = null;

    constructor() {
        this.element = document.createElement('div');
        this.element.className = 'zealot-panel';
        this.element.style.cssText = 'width:100%;height:100%;overflow:auto;padding:10px;box-sizing:border-box;';
    }

    setDockHost(host: DesktopDockHost): void {
        this._dockHost = host;
    }

    init(parameters: GroupPanelPartInitParameters): void {
        this._api = parameters.api;
        panelContentMap.set(parameters.api.id, this.element);
        const path = (parameters.params as PanelParams).path ?? '/';
        panelHistoryMap.set(parameters.api.id, { current: path, back: [], forward: [] });
        this._dockHost?.renderPath(this.element, path, parameters.api);
    }

    update(params: { params: Record<string, unknown> }): void {
        const path = (params.params as Partial<PanelParams>).path;
        if (path && this._api && this._dockHost) {
            this._dockHost.renderPath(this.element, path, this._api);
        }
    }

    dispose(): void {
        if (this._api) {
            panelContentMap.delete(this._api.id);
            panelHistoryMap.delete(this._api.id);
        }
        this.element.innerHTML = '';
    }
}

export class DesktopDockHost extends HTMLElement {
    private _dockview: DockviewComponent | null = null;
    private _navigator: DesktopNavigator | null = null;
    private readonly historyListeners = new Set<() => void>();

    private readonly panelIcons = new Map<string, IconMaker>();
    private readonly iconListeners = new Map<string, Set<(make: IconMaker | null) => void>>();
    private readonly closed = new ClosedTabs();

    /** Sets a tab's icon; every renderer of that tab follows. */
    setPanelIcon(panelId: string, make: IconMaker): void {
        this.panelIcons.set(panelId, make);
        this.iconListeners.get(panelId)?.forEach((fn) => fn(make));
    }

    onPanelIcon(panelId: string, fn: (make: IconMaker | null) => void): () => void {
        let set = this.iconListeners.get(panelId);
        if (!set) this.iconListeners.set(panelId, set = new Set());
        set.add(fn);
        fn(this.panelIcons.get(panelId) ?? null);
        return () => set!.delete(fn);
    }

    /** The item a tab shows, if it shows one. */
    panelItemId(panelId: string): number | null {
        const screen = panelContentMap.get(panelId)?.firstElementChild as (HTMLElement & { itemId?: number | null }) | null;
        return screen?.itemId ?? null;
    }

    private panel(panelId: string): IDockviewPanel | undefined {
        return this._dockview?.api.getPanel(panelId);
    }

    /** Closes a tab and remembers where it was, for Reopen Closed Tab. */
    closePanel(panelId: string): void {
        const panel = this.panel(panelId);
        if (!panel) return;
        const path = panelHistoryMap.get(panelId)?.current;
        if (path) this.closed.push(path);
        panel.api.close();
    }

    /** Opens the most recently closed tab again, at its last path. Returns false when none is left. */
    reopenClosedTab(): boolean {
        const path = this.closed.pop();
        if (path === undefined) return false;
        this.openInNewTab(path);
        return true;
    }

    /** Opens the same path in a new tab beside it. */
    duplicatePanel(panelId: string): void {
        const path = panelHistoryMap.get(panelId)?.current;
        if (!path || !this._dockview) return;
        const panel = this.panel(panelId);
        this._dockview.api.addPanel({
            id: crypto.randomUUID(),
            component: 'zealot',
            title: '…',
            params: { path } satisfies PanelParams,
            ...(panel ? { position: { referencePanel: panel, direction: 'within' as const } } : {}),
        });
    }

    /** Activates the nth tab (1-based) of the active group; 9 is always the last. */
    activateTab(n: number): void {
        const panels = this._dockview?.api.activeGroup?.panels ?? [];
        const target = n >= 9 ? panels[panels.length - 1] : panels[n - 1];
        target?.api.setActive();
    }

    /** Moves to the next (+1) or previous (-1) tab of the active group, wrapping round. */
    cycleTab(step: 1 | -1): void {
        const group = this._dockview?.api.activeGroup;
        const panels = group?.panels ?? [];
        if (panels.length < 2) return;
        const index = panels.findIndex((p) => p.id === group?.activePanel?.id);
        panels[(index + step + panels.length) % panels.length]?.api.setActive();
    }

    // Called from desktop_client.ts after the element is in the DOM.
    // Must be called before any tabs are opened.
    init(nav: DesktopNavigator): this {
        this._navigator = nav;

        this.style.cssText = 'display:block;width:100%;height:100%;min-width:0;position:relative;';
        this.classList.add('dockview-theme-dark');

        this._dockview = new DockviewComponent(this, {
            createComponent: () => {
                const panel = new ZealotPanelContent();
                panel.setDockHost(this);
                return panel;
            },
            defaultTabComponent: 'zealot',
            createTabComponent: () => new ZealotTab(this),
            popoutUrl: '/popout.html',
        });

        this._dockview.api.onDidOpenPopoutWindowFail(() => {
            console.error('dockview: popup window was blocked — ensure core:window:allow-create capability is set');
        });

        // Detect when a tab is dragged outside all drop targets and open it as an OS window.
        this._dockview.api.onWillDragPanel((event) => {
            const panel = event.panel;
            // A private type instead of dockview's empty text/plain, which Finder
            // accepted as a text clipping, so the drop never counted as "nowhere".
            event.nativeEvent.dataTransfer?.setData('application/x-zealot-tab', panel.id);
            // A tab holding an item can be dropped on a planner or calendar day (Z288).
            const itemId = this.panelItemId(panel.id);
            if (itemId != null) event.nativeEvent.dataTransfer?.setData(ITEM_ID_DRAG_TYPE, String(itemId));
            event.nativeEvent.target?.addEventListener('dragend', (e) => {
                const de = e as DragEvent;
                if (de.dataTransfer?.dropEffect === 'none' && this._dockview) {
                    // The desktop shell places it under the cursor (see open_popout in lib.rs);
                    // only the size is taken from here.
                    void this._dockview.api.addPopoutGroup(panel, {
                        popoutUrl: '/popout.html?at=cursor',
                        position: { left: 0, top: 0, width: 900, height: 700 },
                    });
                }
            }, { once: true });
        });

        const refreshActivePanel = (): void => {
            const active = this._dockview?.api.activePanel;
            if (active) {
                const path = (active.params as Partial<PanelParams>).path ?? '/';
                history.replaceState(null, '', path);
                // Re-fire sidebar for the newly active tab's screen.
                const el = panelContentMap.get(active.id);
                const screen = el?.firstElementChild as (HTMLElement & { onActivated?(): void }) | null;
                // Item screens publish themselves in onActivated; anything else clears the breadcrumb.
                if (!screen || !('loadItemById' in screen)) setActiveItem(null);
                if (screen?.onActivated) {
                    screen.onActivated();
                } else {
                    getRightSidebarHost()?.setContent(null);
                }
            }
            this.notifyHistoryChange();
        };

        this._dockview.api.onDidActivePanelChange(refreshActivePanel);
        // Dragging a tab to split creates a new group that becomes active without
        // necessarily changing which panel is "active" (same panel, new group), so
        // onDidActivePanelChange alone can miss it — also refresh on group change.
        this._dockview.api.onDidActiveGroupChange(refreshActivePanel);

        // When the last panel is closed, open a new Home tab automatically.
        this._dockview.api.onDidRemovePanel((panel) => {
            // A tab moved to a popout keeps its id; drop its icon only once it's really gone.
            queueMicrotask(() => {
                if (this.panel(panel.id)) return;
                this.panelIcons.delete(panel.id);
                this.iconListeners.delete(panel.id);
            });
            if (this._dockview && this._dockview.api.panels.length === 0) {
                this.openInNewTab('/');
            }
        });

        // Popout windows are separate documents the main window renders into, so
        // native zoom can't reach them: give them the same zoom level and hotkeys.
        this._dockview.api.onDidLayoutChange(() => {
            this.syncPopouts();
            // After the move that emptied it has finished.
            setTimeout(() => this.closeEmptyPopouts(), 0);
        });
        onZoomChange(() => this.syncPopouts());

        this.openInNewTab('/');
        return this;
    }

    private readonly hotkeyDocs = new WeakSet<Document>();

    syncPopouts(): void {
        const zoom = getZoom() / 100;
        for (const group of this._dockview?.api.groups ?? []) {
            const doc = group.element.ownerDocument;
            if (doc === document) continue;
            doc.documentElement.style.zoom = String(zoom);
            if (!this.hotkeyDocs.has(doc)) {
                this.hotkeyDocs.add(doc);
                attach_hotkeys(doc);
                attachContextMenus(doc);
            }
        }
    }

    // Popout groups that have held a tab; a new popout is empty until its tab moves in.
    private readonly filledPopouts = new WeakSet<object>();

    /**
     * Closes a popout window once its last tab is dragged out. dockview only
     * shows an empty group there, and its own window.close() does nothing in
     * Tauri (wry ignores WebKit's close request), so the OS window is closed
     * by its Tauri label, which the popout's Tauri metadata carries.
     */
    private closeEmptyPopouts(): void {
        const dockview = this._dockview;
        if (!dockview) return;
        for (const group of dockview.api.groups) {
            if (group.api.location.type !== 'popout') continue;
            if (group.panels.length > 0) {
                this.filledPopouts.add(group);
                continue;
            }
            if (!this.filledPopouts.has(group)) continue;
            const label = popoutLabel(group.element.ownerDocument.defaultView);
            // Without a label the window can't be closed; leave the group rather than a blank window.
            if (!label) continue;
            dockview.api.removeGroup(group);
            void import('@tauri-apps/api/webviewWindow')
                .then(({ WebviewWindow }) => WebviewWindow.getByLabel(label))
                .then((win) => win?.close());
        }
    }

    connectedCallback(): void {
        // Intentionally empty — init() handles setup once the navigator is ready.
    }

    getActiveContent(): HTMLElement | null {
        const active = this._dockview?.api.activePanel;
        if (!active) return null;
        return panelContentMap.get(active.id) ?? null;
    }

    getActivePanelApi(): GroupPanelPartInitParameters['api'] | null {
        return this._dockview?.api.activePanel?.api ?? null;
    }

    openInCurrentTab(path: string): void {
        const active = this._dockview?.api.activePanel;
        if (!active) {
            this.openInNewTab(path);
            return;
        }
        const el = panelContentMap.get(active.id);
        if (el) {
            this.recordPush(path);
            this.renderPath(el, path, active.api);
        }
    }

    private getActiveHistory(): PanelHistory | undefined {
        const active = this._dockview?.api.activePanel;
        if (!active) return undefined;
        return panelHistoryMap.get(active.id);
    }

    recordPush(path: string): void {
        const h = this.getActiveHistory();
        if (!h) return;
        h.back.push(h.current);
        h.forward = [];
        h.current = path;
        this.notifyHistoryChange();
    }

    recordReplace(path: string): void {
        const h = this.getActiveHistory();
        if (!h) return;
        h.current = path;
        this.notifyHistoryChange();
    }

    canGoBack(): boolean {
        return (this.getActiveHistory()?.back.length ?? 0) > 0;
    }

    canGoForward(): boolean {
        return (this.getActiveHistory()?.forward.length ?? 0) > 0;
    }

    goBack(): string | undefined {
        const h = this.getActiveHistory();
        if (!h || h.back.length === 0) return undefined;
        const prev = h.back.pop()!;
        h.forward.push(h.current);
        h.current = prev;
        this.notifyHistoryChange();
        return prev;
    }

    goForward(): string | undefined {
        const h = this.getActiveHistory();
        if (!h || h.forward.length === 0) return undefined;
        const next = h.forward.pop()!;
        h.back.push(h.current);
        h.current = next;
        this.notifyHistoryChange();
        return next;
    }

    onHistoryChange(cb: () => void): () => void {
        this.historyListeners.add(cb);
        return () => this.historyListeners.delete(cb);
    }

    private notifyHistoryChange(): void {
        this.historyListeners.forEach((cb) => cb());
    }

    openInNewTab(path: string): void {
        if (!this._dockview) return;
        const id = crypto.randomUUID();
        this._dockview.api.addPanel({
            id,
            component: 'zealot',
            title: '…',
            params: { path } satisfies PanelParams,
        });
    }

    // A new window is a dock popout: the same tab, moved into its own OS window,
    // so it shares the app's state and can be dragged back into the dock.
    openInNewWindow(path: string): void {
        if (!this._dockview) return;
        const id = crypto.randomUUID();
        const panel = this._dockview.api.addPanel({
            id,
            component: 'zealot',
            title: '…',
            params: { path } satisfies PanelParams,
            // Added behind the active tab, so it stays a background tab if the popout fails.
            inactive: true,
        });
        // Placed by the desktop shell beside the main window; only the size is used.
        void this._dockview.api.addPopoutGroup(panel, {
            position: { left: 0, top: 0, width: 1000, height: 760 },
        });
    }

    renderPath(el: HTMLElement, path: string, api: GroupPanelPartInitParameters['api']): void {
        if (!this._navigator) return;
        this._navigator.renderInto(el, path, (title) => {
            // Defer past dockview's own setTitle(params.title) call which runs after view.init().
            queueMicrotask(() => api.setTitle(title));
        }, (make) => this.setPanelIcon(api.id, make));
    }

    closeActiveTab(): void {
        const active = this._dockview?.api.activePanel;
        if (active) this.closePanel(active.id);
    }

    disconnectedCallback(): void {
        this._dockview?.dispose();
        this._dockview = null;
    }
}

let _dockHost: DesktopDockHost | null = null;
export function setDockHost(h: DesktopDockHost): void { _dockHost = h; }
export function getDockHost(): DesktopDockHost { return _dockHost!; }

customElements.define('desktop-dock-host', DesktopDockHost);

type TauriWindow = Window & { __TAURI_INTERNALS__?: { metadata?: { currentWindow?: { label?: string } } } };

/** The Tauri label of a popout window ("popout-N"), or null when it isn't one. */
function popoutLabel(win: Window | null): string | null {
    const label = (win as TauriWindow | null)?.__TAURI_INTERNALS__?.metadata?.currentWindow?.label;
    return label?.startsWith('popout-') ? label : null;
}

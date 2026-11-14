import { DockviewComponent } from 'dockview-core';
import type { IContentRenderer, GroupPanelPartInitParameters } from 'dockview-core';
import { attach_hotkeys, attachContextMenus, getRightSidebarHost, getZoom, onZoomChange } from '@websoil/engine';
import type { DesktopNavigator } from './desktop_navigator';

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
        this._dockview.api.onDidRemovePanel(() => {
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
        });
    }

    closeActiveTab(): void {
        this._dockview?.api.activePanel?.api.close();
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

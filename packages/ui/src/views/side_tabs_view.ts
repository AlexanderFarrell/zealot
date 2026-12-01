import { LAYOUT_CHANGE_EVENT, getLayout, type Layout } from '@websoil/engine';

/** One tab of the side pane: its label and how to build its panel. */
export interface SideTab {
    /** Stable id, remembered across items (for example "related"). */
    id: string;
    label: string;
    /** Builds the panel the first time the tab is shown. */
    build: () => HTMLElement;
    /** Layouts that show this tab; all when absent (desktop drops Repeats for its top-bar ring, Z288). */
    layouts?: Layout[];
}

const STORAGE_KEY = 'zealot_side_tab';
const SIDE_TAB_SELECT_EVENT = 'zealot-side-tab-select';
const SIDE_TAB_INDEX_EVENT = 'zealot-side-tab-index';

function readStoredTab(): string | null {
    try {
        return localStorage.getItem(STORAGE_KEY);
    } catch {
        return null;
    }
}

function storeTab(id: string): void {
    try {
        localStorage.setItem(STORAGE_KEY, id);
    } catch {
        // Storage unavailable (private window): the choice just won't outlive the page.
    }
}

/**
 * The item side pane on tablet (Z285) and desktop (Z288): a segmented control
 * over Related, Repeats, Comments and Contents, remembering the last tab.
 * Panels are built the first time they are shown. On the phone layout only the
 * first tab shows and the control is hidden.
 */
export class SideTabsView extends HTMLElement {
    private tabs: SideTab[] = [];
    private panels = new Map<string, HTMLElement>();
    private bar: HTMLElement | null = null;
    private body: HTMLElement | null = null;
    private readonly onLayoutChange = (): void => this.show(this.activeId());
    private readonly onSelect = (event: Event): void => {
        const id = (event as CustomEvent<string>).detail;
        if (!this.isConnected || !this.available().some((tab) => tab.id === id)) return;
        storeTab(id);
        this.show(id);
    };
    private readonly onSelectIndex = (event: Event): void => {
        const tab = this.available()[(event as CustomEvent<number>).detail];
        if (!this.isConnected || !tab) return;
        storeTab(tab.id);
        this.show(tab.id);
    };

    init(tabs: SideTab[]): this {
        this.tabs = tabs;
        return this;
    }

    connectedCallback(): void {
        if (!this.bar) this.build();
        window.addEventListener(LAYOUT_CHANGE_EVENT, this.onLayoutChange);
        window.addEventListener(SIDE_TAB_SELECT_EVENT, this.onSelect);
        window.addEventListener(SIDE_TAB_INDEX_EVENT, this.onSelectIndex);
    }

    disconnectedCallback(): void {
        window.removeEventListener(LAYOUT_CHANGE_EVENT, this.onLayoutChange);
        window.removeEventListener(SIDE_TAB_SELECT_EVENT, this.onSelect);
        window.removeEventListener(SIDE_TAB_INDEX_EVENT, this.onSelectIndex);
    }

    /** Asks the side pane on screen to show a tab, by id. */
    static select(id: string): void {
        window.dispatchEvent(new CustomEvent(SIDE_TAB_SELECT_EVENT, { detail: id }));
    }

    /** Asks the side pane on screen to show its nth visible tab, from 0 (⌘⌥1, ⌘⌥2…). */
    static selectIndex(index: number): void {
        window.dispatchEvent(new CustomEvent(SIDE_TAB_INDEX_EVENT, { detail: index }));
    }

    /** The tabs this layout shows. */
    private available(): SideTab[] {
        const layout = getLayout();
        return this.tabs.filter((tab) => !tab.layouts || tab.layouts.includes(layout));
    }

    /** The tab to show: the remembered one on tablet and desktop (Z288), else the first. */
    private activeId(): string {
        const tabs = this.available();
        const first = tabs[0]?.id ?? '';
        if (getLayout() === 'phone') return first;
        const stored = readStoredTab();
        return tabs.some((tab) => tab.id === stored) ? stored! : first;
    }

    private build(): void {
        this.bar = document.createElement('div');
        this.bar.className = 'side-tabs-bar';
        this.bar.setAttribute('role', 'tablist');
        for (const tab of this.tabs) {
            const button = document.createElement('button');
            button.type = 'button';
            button.setAttribute('role', 'tab');
            button.dataset.tab = tab.id;
            button.textContent = tab.label;
            button.addEventListener('click', () => {
                storeTab(tab.id);
                this.show(tab.id);
            });
            this.bar.appendChild(button);
        }
        this.body = document.createElement('div');
        this.body.className = 'side-tabs-body';
        this.append(this.bar, this.body);
        this.show(this.activeId());
    }

    /** Shows one tab's panel, building it on first use. */
    show(id: string): void {
        if (!this.bar || !this.body) return;
        const tabs = this.available();
        const tab = tabs.find((t) => t.id === id) ?? tabs[0];
        if (!tab) return;
        let panel = this.panels.get(tab.id);
        if (!panel) {
            panel = tab.build();
            panel.dataset.sidePanel = tab.id;
            this.panels.set(tab.id, panel);
            this.body.appendChild(panel);
        }
        for (const [panelId, el] of this.panels) el.hidden = panelId !== tab.id;
        for (const button of this.bar.querySelectorAll<HTMLButtonElement>('button')) {
            button.setAttribute('aria-selected', String(button.dataset.tab === tab.id));
            button.hidden = !tabs.some((t) => t.id === button.dataset.tab);
        }
    }
}

customElements.define('side-tabs-view', SideTabsView);

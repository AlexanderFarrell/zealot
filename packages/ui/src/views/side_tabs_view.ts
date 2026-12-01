import { LAYOUT_CHANGE_EVENT, getLayout } from '@websoil/engine';

/** One tab of the side pane: its label and how to build its panel. */
export interface SideTab {
    /** Stable id, remembered across items (for example "related"). */
    id: string;
    label: string;
    /** Builds the panel the first time the tab is shown. */
    build: () => HTMLElement;
}

const STORAGE_KEY = 'zealot_side_tab';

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
 * The item side pane on tablets (Z285): a segmented control over Related,
 * Repeats, Comments and Contents, remembering the last tab. Panels are built
 * the first time they are shown. On phone and desktop layouts only the first
 * tab shows and the control is hidden, so those layouts look as before.
 */
export class SideTabsView extends HTMLElement {
    private tabs: SideTab[] = [];
    private panels = new Map<string, HTMLElement>();
    private bar: HTMLElement | null = null;
    private body: HTMLElement | null = null;
    private readonly onLayoutChange = (): void => this.show(this.activeId());

    init(tabs: SideTab[]): this {
        this.tabs = tabs;
        return this;
    }

    connectedCallback(): void {
        if (!this.bar) this.build();
        window.addEventListener(LAYOUT_CHANGE_EVENT, this.onLayoutChange);
    }

    disconnectedCallback(): void {
        window.removeEventListener(LAYOUT_CHANGE_EVENT, this.onLayoutChange);
    }

    /** The tab to show: the remembered one on tablets, else the first. */
    private activeId(): string {
        const first = this.tabs[0]?.id ?? '';
        if (getLayout() !== 'tablet') return first;
        const stored = readStoredTab();
        return this.tabs.some((tab) => tab.id === stored) ? stored! : first;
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
        const tab = this.tabs.find((t) => t.id === id) ?? this.tabs[0];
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
        }
    }
}

customElements.define('side-tabs-view', SideTabsView);

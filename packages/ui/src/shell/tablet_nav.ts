import { AppSettings, LAYOUT_CHANGE_EVENT, getLayout, type TabletNav } from '@websoil/engine';
import { icons } from '@zealot/content';
import { CommandPaletteModal } from '../common/command_palette_modal';
import { SideButtons, default_side_button_entries } from './side_buttons';
import { goBack } from './history_nav';
import { createRepeatsRing, drawRepeatsRing, loadTodayRepeats, repeatsProgress, watchRepeats } from './repeats_ring';

/** How the rail shows: icons only, icons with labels, or hidden (Z285). */
export type RailMode = 'icons' | 'labels' | 'hidden';

const RAIL_KEY = 'zealot_tablet_rail';
const RAIL_MODES: RailMode[] = ['icons', 'labels', 'hidden'];

function readRailMode(): RailMode {
    try {
        const stored = localStorage.getItem(RAIL_KEY);
        return RAIL_MODES.includes(stored as RailMode) ? (stored as RailMode) : 'icons';
    } catch {
        return 'icons';
    }
}

/**
 * Tablet navigation (Z285): the desktop side buttons as a rail on the left or
 * a bar along the bottom, picked by the `tablet_nav` setting. It replaces the
 * phone title bar on the tablet layout and is hidden on every other layout.
 *
 * The buttons come from the same list as desktop and web
 * (`default_side_button_entries`), so their icons, order, groups, context
 * menus and planner drop targets match. Back and Commands sit ahead of them,
 * standing in for the phone title bar's.
 *
 * The bar is lifted above whatever iPadOS shows at the bottom of the screen
 * (the hardware keyboard's shortcut bar or the on-screen keyboard), measured
 * from the visual viewport rather than guessed from focus.
 */
export class TabletNavElement extends HTMLElement {
    private unsubscribeSettings: (() => void) | null = null;
    private ring: SVGCircleElement | null = null;
    private stopWatching: (() => void) | null = null;

    private readonly onLayoutChange = (): void => {
        this.buildIfTablet();
        this.applyAttributes();
    };
    private readonly onViewport = (): void => this.updateKeyboardInset();

    connectedCallback(): void {
        this.buildIfTablet();
        this.applyAttributes();
        this.unsubscribeSettings = AppSettings.subscribe(() => this.applyAttributes());
        window.addEventListener(LAYOUT_CHANGE_EVENT, this.onLayoutChange);
        window.visualViewport?.addEventListener('resize', this.onViewport);
        window.visualViewport?.addEventListener('scroll', this.onViewport);
        this.stopWatching = watchRepeats(() => void this.refreshRing());
        this.updateKeyboardInset();
        void this.refreshRing();
    }

    disconnectedCallback(): void {
        this.unsubscribeSettings?.();
        this.unsubscribeSettings = null;
        window.removeEventListener(LAYOUT_CHANGE_EVENT, this.onLayoutChange);
        window.visualViewport?.removeEventListener('resize', this.onViewport);
        window.visualViewport?.removeEventListener('scroll', this.onViewport);
        this.stopWatching?.();
        this.stopWatching = null;
    }

    /** Steps the rail through icons, labels and hidden, and remembers it on this device. */
    static cycleRail(): void {
        const next = RAIL_MODES[(RAIL_MODES.indexOf(readRailMode()) + 1) % RAIL_MODES.length]!;
        try {
            localStorage.setItem(RAIL_KEY, next);
        } catch {
            // Storage unavailable: the rail still changes for this page.
        }
        document.documentElement.setAttribute('data-rail', next);
    }

    /**
     * Builds the buttons the first time the layout is tablet. Other layouts
     * never build them, so the page holds one set of side buttons, not two.
     */
    private buildIfTablet(): void {
        if (this.firstChild || getLayout() !== 'tablet') return;
        this.build();
        this.updateKeyboardInset();
        void this.refreshRing();
    }

    private build(): void {
        this.setAttribute('role', 'navigation');
        this.setAttribute('aria-label', 'Zealot');

        const head = document.createElement('div');
        head.className = 'tablet-nav-head';
        head.append(
            this.headButton(icons.back, 'Back', goBack),
            this.headButton(icons.bolt, 'Commands', () => CommandPaletteModal.show()),
        );

        const buttons = new SideButtons();
        buttons.init(default_side_button_entries());
        // Labels for the labelled rail and the bar's accessible names.
        for (const button of buttons.querySelectorAll<HTMLElement>('side-button')) {
            const label = document.createElement('span');
            label.className = 'side-button-label';
            label.textContent = button.title;
            button.appendChild(label);
            button.setAttribute('role', 'button');
            button.setAttribute('aria-label', button.title);
        }
        this.addRepeatsRing(buttons);
        this.append(head, buttons);
    }

    private headButton(iconUrl: string, label: string, onClick: () => void): HTMLElement {
        const button = document.createElement('button');
        button.type = 'button';
        button.className = 'tablet-nav-button';
        button.title = label;
        button.setAttribute('aria-label', label);
        button.innerHTML = `<img src="${iconUrl}" alt=""><span class="side-button-label"></span>`;
        button.querySelector('.side-button-label')!.textContent = label;
        button.addEventListener('click', onClick);
        return button;
    }

    /** A thin ring round the Daily Planner icon: today's Repeats done out of total. */
    private addRepeatsRing(buttons: HTMLElement): void {
        const daily = Array.from(buttons.querySelectorAll<HTMLElement>('side-button'))
            .find((button) => button.title === 'Daily Planner');
        if (!daily) return;
        const { svg, arc } = createRepeatsRing();
        daily.prepend(svg);
        daily.classList.add('side-button--ringed');
        this.ring = arc;
    }

    /** Loads today's Repeats and redraws the ring. */
    private async refreshRing(): Promise<void> {
        const ring = this.ring;
        if (!ring || getLayout() !== 'tablet') return;
        try {
            const progress = repeatsProgress((await loadTodayRepeats()).entries);
            drawRepeatsRing(ring, progress);
            ring.closest('side-button')?.setAttribute('data-repeats', `${progress.done}/${progress.total}`);
            ring.closest('svg')!.toggleAttribute('hidden', progress.total === 0);
        } catch {
            // Offline or signed out: leave the ring as it was.
        }
    }

    /** Sets the root attributes the tablet styles read: which nav, and the rail's mode. */
    private applyAttributes(): void {
        const root = document.documentElement;
        const nav: TabletNav = AppSettings.get().tablet_nav === 'bar' ? 'bar' : 'rail';
        root.setAttribute('data-tablet-nav', nav);
        root.setAttribute('data-rail', readRailMode());
        if (getLayout() === 'tablet') void this.refreshRing();
    }

    /**
     * How much of the bottom of the layout viewport the visual viewport doesn't
     * cover: the keyboard, or iPadOS's bar for a hardware keyboard.
     */
    private updateKeyboardInset(): void {
        const viewport = window.visualViewport;
        const inset = viewport ? Math.max(0, window.innerHeight - viewport.height - viewport.offsetTop) : 0;
        document.documentElement.style.setProperty('--keyboard-inset', `${Math.round(inset)}px`);
    }
}

customElements.define('tablet-nav', TabletNavElement);

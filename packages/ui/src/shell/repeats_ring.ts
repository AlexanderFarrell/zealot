import { DateTime } from 'luxon';
import { RepeatAPI } from '@zealot/api/src/repeat';
import type { RepeatEntry } from '@zealot/domain/src/repeat';
import { RepeatsSidebarView } from '../views/repeats_sidebar_view';

const repeatApi = new RepeatAPI('/api');
const NS = 'http://www.w3.org/2000/svg';

/** Today's Repeats done out of total. */
export interface RepeatsProgress {
    done: number;
    total: number;
}

export function repeatsProgress(entries: Pick<RepeatEntry, 'Status'>[]): RepeatsProgress {
    return { done: entries.filter((entry) => entry.Status === 'Complete').length, total: entries.length };
}

/**
 * A thin progress ring: a track and an arc on a 36-unit circle. Shared by the
 * tablet rail's Daily Planner button (Z285) and the desktop top bar (Z288).
 */
export function createRepeatsRing(): { svg: SVGSVGElement; arc: SVGCircleElement } {
    const svg = document.createElementNS(NS, 'svg');
    svg.setAttribute('class', 'repeats-ring');
    svg.setAttribute('viewBox', '0 0 36 36');
    svg.setAttribute('aria-hidden', 'true');
    const track = document.createElementNS(NS, 'circle');
    const arc = document.createElementNS(NS, 'circle');
    for (const circle of [track, arc]) {
        circle.setAttribute('cx', '18');
        circle.setAttribute('cy', '18');
        circle.setAttribute('r', '16');
    }
    track.setAttribute('class', 'repeats-ring-track');
    arc.setAttribute('class', 'repeats-ring-arc');
    arc.setAttribute('transform', 'rotate(-90 18 18)');
    svg.append(track, arc);
    return { svg, arc };
}

/** The ring's circumference: r = 16 on its 36-unit box. */
const RING_LENGTH = 2 * Math.PI * 16;

/**
 * Draws the share done as the arc. Set as an inline style, which wins over the
 * stylesheet's starting value; an SVG attribute would lose to it and leave a
 * dot (Z288). Real lengths, as WebKit doesn't honour pathLength everywhere.
 */
export function drawRepeatsRing(arc: SVGCircleElement, progress: RepeatsProgress): void {
    const share = progress.total === 0 ? 0 : progress.done / progress.total;
    const done = (share * RING_LENGTH).toFixed(2);
    arc.style.strokeDasharray = `${done} ${RING_LENGTH.toFixed(2)}`;
    arc.dataset.share = String(Math.round(share * 100));
}

export async function loadTodayRepeats(): Promise<{ entries: RepeatEntry[]; today: DateTime }> {
    const today = DateTime.local().startOf('day');
    return { entries: await repeatApi.GetForDay(today), today };
}

/**
 * Calls `refresh` whenever today's Repeats may have changed: a Repeat ticked
 * anywhere, the app coming back into view, and just after midnight. Returns
 * the cleanup.
 */
export function watchRepeats(refresh: () => void): () => void {
    const onVisibility = (): void => {
        if (document.visibilityState === 'visible') refresh();
    };
    let timer = 0;
    const scheduleMidnight = (): void => {
        const now = DateTime.local();
        const wait = now.plus({ days: 1 }).startOf('day').diff(now).as('milliseconds') + 1000;
        timer = window.setTimeout(() => {
            refresh();
            scheduleMidnight();
        }, wait);
    };
    document.addEventListener('repeat-status-change', refresh);
    document.addEventListener('visibilitychange', onVisibility);
    scheduleMidnight();
    return () => {
        document.removeEventListener('repeat-status-change', refresh);
        document.removeEventListener('visibilitychange', onVisibility);
        window.clearTimeout(timer);
    };
}

/**
 * Today's Repeats in the desktop top bar (Z288): a ring with the count, and a
 * popover to tick them off without leaving the screen. Ticks go through the
 * usual Repeats list, so the ring, the side pane and the planner all follow.
 */
export class RepeatsRingButton extends HTMLElement {
    private arc: SVGCircleElement | null = null;
    private count: HTMLElement | null = null;
    private button: HTMLButtonElement | null = null;
    private panel: HTMLElement | null = null;
    private stopWatching: (() => void) | null = null;
    private readonly refresh = (): void => void this.load();
    private readonly onOutside = (event: Event): void => {
        const target = event.target as Node | null;
        if (target && (this.panel?.contains(target) || this.button?.contains(target))) return;
        this.close();
    };
    private readonly onKey = (event: KeyboardEvent): void => {
        if (event.key === 'Escape') this.close();
    };

    connectedCallback(): void {
        if (!this.button) this.build();
        this.stopWatching = watchRepeats(this.refresh);
        void this.load();
    }

    disconnectedCallback(): void {
        this.stopWatching?.();
        this.stopWatching = null;
        this.close();
    }

    private build(): void {
        const button = document.createElement('button');
        button.type = 'button';
        button.className = 'repeats-ring-button header-bar-icon-btn';
        button.title = "Today's Repeats";
        const { svg, arc } = createRepeatsRing();
        const count = document.createElement('span');
        count.className = 'repeats-ring-count';
        button.append(svg, count);
        button.addEventListener('click', () => (this.panel ? this.close() : void this.open()));
        this.append(button);
        this.button = button;
        this.arc = arc;
        this.count = count;
    }

    private async load(): Promise<void> {
        try {
            const { entries } = await loadTodayRepeats();
            this.paint(repeatsProgress(entries));
        } catch {
            // Offline or signed out: keep the last count.
        }
    }

    private paint(progress: RepeatsProgress): void {
        if (!this.arc || !this.count || !this.button) return;
        drawRepeatsRing(this.arc, progress);
        this.count.textContent = progress.total === 0 ? '' : `${progress.done}/${progress.total}`;
        this.hidden = progress.total === 0;
        this.button.title = `Today's Repeats: ${progress.done} of ${progress.total} done`;
        this.button.classList.toggle('is-done', progress.total > 0 && progress.done === progress.total);
    }

    private async open(): Promise<void> {
        const popover = document.createElement('div');
        popover.className = 'repeats-popover';
        popover.setAttribute('role', 'dialog');
        popover.setAttribute('aria-label', "Today's Repeats");
        popover.textContent = 'Loading…';
        const rect = this.button!.getBoundingClientRect();
        popover.style.top = `${rect.bottom + 6}px`;
        popover.style.right = `${Math.max(8, window.innerWidth - rect.right)}px`;
        document.body.appendChild(popover);
        this.panel = popover;
        document.addEventListener('pointerdown', this.onOutside, true);
        document.addEventListener('keydown', this.onKey);
        try {
            const { entries, today } = await loadTodayRepeats();
            if (this.panel !== popover) return;
            popover.replaceChildren(new RepeatsSidebarView().init(entries, today));
        } catch {
            popover.textContent = 'Failed to load Repeats.';
        }
    }

    private close(): void {
        this.panel?.remove();
        this.panel = null;
        document.removeEventListener('pointerdown', this.onOutside, true);
        document.removeEventListener('keydown', this.onKey);
    }
}

if (!customElements.get('repeats-ring-button')) {
    customElements.define('repeats-ring-button', RepeatsRingButton);
}

import { ACTIVE_ITEM_TEXT_EVENT, getActiveItem, getDesktopMode, getRemoteHost, onActiveItemChange, type ActiveItem } from '@websoil/engine';
import { SyncAPI, type SyncStatus } from '@zealot/api/src/sync';
import { getItemSaveQueue } from '../screens/item_save_queue';

/** Words and lines in an item's text, as an editor's status bar counts them. */
export function countText(text: string): { words: number; lines: number } {
    const words = text.match(/[\p{L}\p{N}][\p{L}\p{N}'’_-]*/gu)?.length ?? 0;
    if (text === '') return { words, lines: 0 };
    const lines = text.split('\n').length - (text.endsWith('\n') ? 1 : 0);
    return { words, lines };
}

/** "1 word", "2 words". */
export function plural(n: number, one: string, many = `${one}s`): string {
    return `${n.toLocaleString()} ${n === 1 ? one : many}`;
}

/** The sync slot's text from a replica's status, or null when there is nothing to say. */
/** `now` and the status times are milliseconds since the epoch. */
export function syncLabel(status: SyncStatus | null, now = Date.now()): string | null {
    if (!status || !status.hub_url) return null;
    if (status.last_error && (status.last_ok ?? 0) < (status.last_run ?? 0)) return 'Sync failed';
    if (status.pending) return `${plural(status.pending, 'change')} to sync`;
    if (status.last_ok == null) return 'Not synced yet';
    const minutes = Math.round((now - status.last_ok) / 60_000);
    return minutes < 1 ? 'Synced just now' : minutes < 60 ? `Synced ${minutes} min ago` : 'Synced over an hour ago';
}

const SYNC_POLL_MS = 60_000;
const SAVE_LABELS = { saved: 'Saved', saving: 'Saving…', failed: 'Not saved' } as const;

/**
 * The desktop app's status bar (Z288): which server, the active item's save
 * state, sync where this device has a hub, and the item's word and line
 * counts. Slots are plain children so later work can add more.
 */
export class DesktopStatusBar extends HTMLElement {
    private readonly slots = new Map<string, HTMLElement>();
    private unsubscribeItem: (() => void) | null = null;
    private unsubscribeSave: (() => void) | null = null;
    private syncTimer = 0;
    private countTimer = 0;
    private readonly onText = (): void => {
        window.clearTimeout(this.countTimer);
        this.countTimer = window.setTimeout(() => this.showCounts(getActiveItem()), 150);
    };

    connectedCallback(): void {
        this.setAttribute('role', 'status');
        if (this.slots.size === 0) {
            for (const name of ['connection', 'save', 'sync', 'spacer', 'counts']) {
                const slot = document.createElement('span');
                slot.className = `status-bar-${name}`;
                this.slots.set(name, slot);
                this.appendChild(slot);
            }
        }
        document.documentElement.style.setProperty('--status-bar-h', '24px');
        this.showConnection();
        this.unsubscribeItem = onActiveItemChange((item) => this.showItem(item));
        this.showItem(getActiveItem());
        window.addEventListener(ACTIVE_ITEM_TEXT_EVENT, this.onText);
        void this.pollSync();
    }

    disconnectedCallback(): void {
        document.documentElement.style.removeProperty('--status-bar-h');
        this.unsubscribeItem?.();
        this.unsubscribeSave?.();
        window.removeEventListener(ACTIVE_ITEM_TEXT_EVENT, this.onText);
        window.clearTimeout(this.syncTimer);
        window.clearTimeout(this.countTimer);
    }

    /** A slot to fill, for features that add to the bar later. */
    statusSlot(name: string): HTMLElement | undefined {
        return this.slots.get(name);
    }

    private set(name: string, text: string | null, title = ''): void {
        const slot = this.slots.get(name);
        if (!slot) return;
        slot.textContent = text ?? '';
        slot.title = title;
        slot.hidden = !text;
    }

    private showConnection(): void {
        const mode = getDesktopMode();
        const host = getRemoteHost();
        if (mode === 'local') this.set('connection', 'Local server', 'Data lives on this computer');
        else if (mode === 'remote') this.set('connection', host ? `Remote: ${hostName(host)}` : 'Remote', host ?? '');
        else this.set('connection', null);
    }

    private showItem(item: ActiveItem | null): void {
        this.unsubscribeSave?.();
        this.unsubscribeSave = null;
        if (!item) {
            this.set('save', null);
            this.set('counts', null);
            return;
        }
        this.unsubscribeSave = getItemSaveQueue(item.id).subscribe((status) => this.set('save', SAVE_LABELS[status]));
        this.showCounts(item);
    }

    private showCounts(item: ActiveItem | null): void {
        if (!item) return;
        const { words, lines } = countText(item.text());
        this.set('counts', `${plural(words, 'word')} · ${plural(lines, 'line')}`);
    }

    private async pollSync(): Promise<void> {
        if (getDesktopMode() === 'local') {
            let status: SyncStatus | null;
            try {
                status = await new SyncAPI('/api').Status();
            } catch {
                status = null;
            }
            this.set('sync', syncLabel(status), status?.last_error ?? '');
        } else {
            this.set('sync', null);
        }
        if (!this.isConnected) return;
        this.syncTimer = window.setTimeout(() => void this.pollSync(), SYNC_POLL_MS);
    }
}

function hostName(url: string): string {
    try {
        return new URL(url).host;
    } catch {
        return url;
    }
}

if (!customElements.get('desktop-status-bar')) {
    customElements.define('desktop-status-bar', DesktopStatusBar);
}

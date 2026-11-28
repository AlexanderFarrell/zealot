import { Popups } from '@websoil/engine';
import { HistoryAPI, type HistoryChange, type HistoryEntry, type RestoreMode } from '@zealot/api/src/history';
import { ConfirmDialog } from './confirm_dialog';

const historyApi = new HistoryAPI('/api');

const TABLE_LABELS: Record<string, string> = {
    comment: 'Comment',
    time_block: 'Time block',
    statistic_entry: 'Statistic entry',
    repeat_entry: 'Repeat entry',
};

/** A stored field value on one line. */
export function shortValue(value: unknown, max = 80): string {
    if (value === null || value === undefined) return '∅';
    let text: string;
    if (typeof value === 'string') {
        text = value;
    } else if (typeof value === 'object' && !Array.isArray(value)) {
        // An attribute value: {"text": ..} / {"int": ..} / {"item": ..}
        const parts = Object.values(value as Record<string, unknown>).map((v) => String(v));
        text = parts.join(' ');
    } else if (Array.isArray(value)) {
        text = value.map((v) => shortValue(v, max)).join(', ');
    } else {
        text = String(value);
    }
    text = text.replace(/\s+/g, ' ').trim();
    return text.length > max ? `${text.slice(0, max)}…` : text;
}

/** How a field reads to a person: `attr:Status` is `Status`. */
export function fieldLabel(field: string): string {
    return field.startsWith('attr:') ? field.slice(5) : field;
}

export function formatWhen(ms: number): string {
    return new Date(ms).toLocaleString(undefined, {
        year: 'numeric', month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit',
    });
}

function describe(change: HistoryChange): string {
    const row = change.table === 'item' ? '' : `${TABLE_LABELS[change.table] ?? change.table} · `;
    if (change.field === 'created') return `${row}created`;
    if (change.field === 'deleted') return `${row}${change.after == null ? 'restored' : 'deleted'}`;
    return `${row}${fieldLabel(change.field)}`;
}

/**
 * An item's history: each save with who made it, and for each change a way
 * to put the whole row back as it was then, or only that field back.
 */
export class HistoryModal extends HTMLElement {
    private itemId = 0;
    private itemTitle = '';
    private onRestored: (() => void) | null = null;
    private listEl: HTMLElement | null = null;
    private rendered = false;

    static show(itemId: number, title: string, onRestored: () => void): HistoryModal {
        document.querySelector('history-modal')?.remove();
        const modal = new HistoryModal();
        modal.itemId = itemId;
        modal.itemTitle = title;
        modal.onRestored = onRestored;
        (document.body ?? document.documentElement).appendChild(modal);
        return modal;
    }

    connectedCallback(): void {
        if (this.rendered) return;
        this.rendered = true;
        this.classList.add('modal_background');
        this.innerHTML = `
        <div class="inner_window history-modal-window" role="dialog" aria-modal="true" aria-label="History">
            <div class="tool-panel">
                <div class="tool-panel-header">
                    <h2></h2>
                    <button type="button" class="assign-type-modal-close" aria-label="Close">&times;</button>
                </div>
                <p class="tool-muted">Restoring adds a new change by you; nothing in history is rewritten.</p>
                <div class="history-list">Loading…</div>
            </div>
        </div>`;
        this.querySelector('h2')!.textContent = `History · ${this.itemTitle}`;
        this.listEl = this.querySelector('.history-list');
        this.addEventListener('click', (event) => { if (event.target === this) this.remove(); });
        this.addEventListener('keydown', (event) => {
            if (event.key === 'Escape') { event.preventDefault(); this.remove(); }
        });
        this.querySelector('.assign-type-modal-close')?.addEventListener('click', () => this.remove());
        void this.load();
    }

    private async load(): Promise<void> {
        if (!this.listEl) return;
        try {
            const entries = await historyApi.ForItem(this.itemId);
            this.renderEntries(entries);
        } catch (e) {
            this.listEl.innerHTML = '';
            const err = document.createElement('p');
            err.className = 'tool-error';
            err.textContent = 'Failed to load history.';
            this.listEl.appendChild(err);
            Popups.add_error((e as Error).message ?? 'Failed to load history.');
        }
    }

    private renderEntries(entries: HistoryEntry[]): void {
        const list = this.listEl!;
        list.innerHTML = '';
        if (entries.length === 0) {
            const empty = document.createElement('p');
            empty.className = 'tool-muted';
            empty.textContent = 'No history yet. Changes made before history was recorded are not shown.';
            list.appendChild(empty);
            return;
        }
        for (const entry of entries) {
            const block = document.createElement('section');
            block.className = 'history-entry';

            const head = document.createElement('div');
            head.className = 'history-entry-head';
            const who = document.createElement('strong');
            who.textContent = entry.username ?? 'unknown';
            const when = document.createElement('span');
            when.className = 'tool-muted';
            when.textContent = [
                formatWhen(entry.edited_at),
                entry.rule_id != null ? `rule #${entry.rule_id}` : '',
                entry.device ? `on ${entry.device}` : '',
                entry.client ? `via ${entry.client}` : '',
            ].filter(Boolean).join(' · ');
            head.append(who, when);
            block.appendChild(head);

            for (const change of entry.changes) {
                block.appendChild(this.renderChange(change));
            }
            list.appendChild(block);
        }
    }

    private renderChange(change: HistoryChange): HTMLElement {
        const row = document.createElement('div');
        row.className = 'history-change';

        const label = document.createElement('span');
        label.className = 'history-change-field';
        label.textContent = describe(change);
        row.appendChild(label);

        if (change.field !== 'created' && change.field !== 'deleted') {
            const values = document.createElement('span');
            values.className = 'history-change-values';
            const before = document.createElement('del');
            before.textContent = shortValue(change.before);
            const after = document.createElement('ins');
            after.textContent = shortValue(change.after);
            values.append(before, document.createTextNode(' → '), after);
            values.title = `Before:\n${typeof change.before === 'string' ? change.before : JSON.stringify(change.before)}\n\nAfter:\n${typeof change.after === 'string' ? change.after : JSON.stringify(change.after)}`;
            row.appendChild(values);
        }

        const actions = document.createElement('span');
        actions.className = 'history-change-actions';
        actions.appendChild(this.restoreButton('Restore version', change, 'version',
            'Put this back as it was right after this change? Every field returns to that point.'));
        if (change.field !== 'created') {
            actions.appendChild(this.restoreButton('Revert field', change, 'field',
                `Put ${fieldLabel(change.field)} back as it was before this change?`));
        }
        row.appendChild(actions);
        return row;
    }

    private restoreButton(text: string, change: HistoryChange, mode: RestoreMode, question: string): HTMLButtonElement {
        const button = document.createElement('button');
        button.type = 'button';
        button.className = 'assign-type-btn';
        button.textContent = text;
        button.addEventListener('click', () => {
            void (async () => {
                if (!(await ConfirmDialog.show(question))) return;
                try {
                    const fields = await historyApi.Restore(change.revision_id, mode);
                    Popups.add(fields.length === 0
                        ? 'Already matches; nothing to restore.'
                        : `Restored ${fields.map(fieldLabel).join(', ')}`);
                    await this.load();
                    this.onRestored?.();
                } catch (e) {
                    Popups.add_error((e as Error).message ?? 'Restore failed.');
                }
            })();
        });
        return button;
    }
}

if (!customElements.get('history-modal')) {
    customElements.define('history-modal', HistoryModal);
}

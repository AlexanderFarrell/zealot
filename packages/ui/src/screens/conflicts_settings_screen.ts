import { BaseElementEmpty, Popups, getNavigator } from '@websoil/engine';
import { SyncAPI, type SyncConflict, type SyncReport } from '@zealot/api/src/sync';
import { fieldLabel, formatWhen, shortValue } from '../common/history_modal';
import { buildSectionHeader } from '../common/settings_layout';

const syncApi = new SyncAPI('/api');

const TABLE_LABELS: Record<string, string> = {
    item: '',
    comment: 'Comment · ',
    time_block: 'Time block · ',
    statistic_entry: 'Statistic entry · ',
    repeat_entry: 'Repeat entry · ',
    item_type: 'Type · ',
    attribute_kind: 'Attribute · ',
    rule: 'Rule · ',
    media_file: 'Media · ',
};

function reportText(r: SyncReport): string {
    const parts = [
        `pushed ${r.pushed}`,
        `${r.accepted} accepted`,
        `${r.merged} merged`,
        `${r.lost} lost`,
        `${r.rejected} rejected`,
        `pulled ${r.pulled}`,
    ];
    if (r.held > 0) parts.push(`${r.held} held (no hub key for user ${r.held_users.join(', ')})`);
    return `Synced: ${parts.join(', ')}.`;
}

/** A value cell: cut to fit, the whole value on hover, with a copy button for text. */
function valueCell(value: unknown): HTMLTableCellElement {
    const td = document.createElement('td');
    td.className = 'conflicts-value';
    const text = document.createElement('span');
    text.textContent = shortValue(value, 120);
    if (typeof value === 'string') {
        text.title = value;
        const copy = document.createElement('button');
        copy.type = 'button';
        copy.className = 'conflicts-copy';
        copy.textContent = 'Copy';
        copy.addEventListener('click', () => {
            void navigator.clipboard.writeText(value).then(
                () => Popups.add('Copied'),
                () => Popups.add_error('Could not copy.'),
            );
        });
        td.append(text, copy);
    } else {
        td.appendChild(text);
    }
    return td;
}

/**
 * Conflicts: edits that didn't land when devices synced. A lost edit lost to
 * a later edit of the same field; a rejected one was refused by the hub (a
 * viewer's edit, say). Both are kept, so nothing is lost silently.
 */
export class ConflictsSettingsScreen extends BaseElementEmpty {
    private entries: SyncConflict[] | null = null;
    private replica = false;
    private paused = false;
    private report: SyncReport | null = null;
    private busy = false;

    async render() {
        this.className = 'conflicts-settings-screen';
        this.innerHTML = '';
        if (this.entries === null) {
            await this.load();
        }

        const shell = document.createElement('div');
        shell.className = 'conflicts-settings-shell';
        shell.appendChild(buildSectionHeader(
            'Conflicts',
            'Edits that did not land when devices synced. "Lost" means someone edited the same field later and their edit won; "rejected" means the hub refused the change. Each one is kept here and in the item\'s history. To use a value that did not land, copy it back into the item.',
        ).element);

        if (this.replica) {
            const bar = document.createElement('div');
            bar.className = 'conflicts-sync-bar';
            const run = document.createElement('button');
            run.type = 'button';
            run.textContent = this.busy ? 'Syncing…' : 'Sync now';
            run.disabled = this.busy || this.paused;
            if (this.paused) run.title = 'Sync is paused';
            run.addEventListener('click', () => { void this.syncNow(); });
            bar.appendChild(run);

            const pause = document.createElement('label');
            pause.className = 'conflicts-pause';
            pause.title = 'While on, this device does not talk to the hub at all. Your work saves here and goes up when you turn it off.';
            const box = document.createElement('input');
            box.type = 'checkbox';
            box.checked = this.paused;
            box.disabled = this.busy;
            box.addEventListener('change', () => { void this.setPaused(box.checked); });
            pause.append(box, ' Pause Sync');
            bar.appendChild(pause);
            if (this.report) {
                const note = document.createElement('span');
                note.className = 'conflicts-sync-report';
                note.textContent = reportText(this.report);
                bar.appendChild(note);
            }
            shell.appendChild(bar);
        }

        const entries = this.entries ?? [];
        if (entries.length === 0) {
            const empty = document.createElement('p');
            empty.className = 'conflicts-empty';
            empty.textContent = 'No conflicts.';
            shell.appendChild(empty);
        } else {
            shell.appendChild(this.renderTable(entries));
        }
        this.appendChild(shell);
    }

    private async load(): Promise<void> {
        try {
            const [entries, counter] = await Promise.all([syncApi.Conflicts(), syncApi.Counter()]);
            this.entries = entries;
            this.replica = counter.role === 'replica';
            if (this.replica) this.paused = (await syncApi.Status()).paused ?? false;
        } catch (e) {
            this.entries = [];
            Popups.add_error((e as Error).message ?? 'Could not load conflicts.');
        }
    }

    private async syncNow(): Promise<void> {
        this.busy = true;
        await this.render();
        try {
            this.report = await syncApi.Run();
            this.entries = null;
        } catch (e) {
            Popups.add_error((e as Error).message ?? 'Sync failed.');
        } finally {
            this.busy = false;
            await this.render();
        }
    }

    /** Pause Sync (Z-E17-024); the daemon syncs at once on resume. */
    private async setPaused(paused: boolean): Promise<void> {
        this.busy = true;
        await this.render();
        try {
            if (paused) await syncApi.Pause();
            else await syncApi.Resume();
            this.paused = paused;
        } catch (e) {
            Popups.add_error((e as Error).message ?? 'Could not change Pause Sync.');
        } finally {
            this.busy = false;
            await this.render();
        }
    }

    private renderTable(entries: SyncConflict[]): HTMLElement {
        const table = document.createElement('table');
        table.className = 'history-rollback-table conflicts-table';
        table.innerHTML = '<thead><tr><th>When</th><th></th><th>Item</th><th>Field</th><th>Did not land</th><th>Now</th><th>By</th></tr></thead>';
        const body = document.createElement('tbody');
        for (const entry of entries) {
            const tr = document.createElement('tr');
            tr.className = `conflicts-row conflicts-row--${entry.state}`;

            const when = document.createElement('td');
            when.textContent = formatWhen(entry.edited_at);

            const state = document.createElement('td');
            state.className = 'conflicts-state';
            state.textContent = entry.state === 'rejected' ? 'Rejected by hub' : 'Lost';

            const item = document.createElement('td');
            const label = entry.item_title ?? (entry.item_id != null ? `#${entry.item_id}` : `${entry.table} ${entry.row_id}`);
            if (entry.item_id != null) {
                const link = document.createElement('a');
                link.href = '#';
                link.textContent = label;
                link.addEventListener('click', (event) => {
                    event.preventDefault();
                    getNavigator().openItemById(entry.item_id!);
                });
                item.appendChild(link);
            } else {
                item.textContent = label;
            }

            const field = document.createElement('td');
            field.textContent = `${TABLE_LABELS[entry.table] ?? `${entry.table} · `}${fieldLabel(entry.field)}`;

            const by = document.createElement('td');
            by.textContent = [entry.user ?? 'unknown', entry.device ? `on ${entry.device}` : ''].filter(Boolean).join(' ');

            tr.append(when, state, item, field, valueCell(entry.after), valueCell(entry.current), by);
            body.appendChild(tr);
        }
        table.appendChild(body);
        return table;
    }
}

customElements.define('conflicts-settings-screen', ConflictsSettingsScreen);

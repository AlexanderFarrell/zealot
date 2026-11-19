import { BaseElementEmpty, Popups, getNavigator } from '@websoil/engine';
import { HistoryAPI, type RollbackPlan, type RollbackRow } from '@zealot/api/src/history';
import { ConfirmDialog } from '../common/confirm_dialog';
import { fieldLabel } from '../common/history_modal';
import { buildSectionHeader } from '../common/settings_layout';

const historyApi = new HistoryAPI('/api');

const STATUS_LABELS: Record<RollbackRow['status'], string> = {
    restored: 'Restore',
    partial: 'Partly',
    skipped: 'Skip',
};

const TABLE_LABELS: Record<string, string> = {
    item: 'Item',
    comment: 'Comment',
    time_block: 'Time block',
    statistic_entry: 'Statistic entry',
    repeat_entry: 'Repeat entry',
    item_type: 'Type',
    attribute_kind: 'Attribute',
    rule: 'Rule',
};

/** `YYYY-MM-DDTHH:MM` for a datetime-local input, today at midnight. */
function startOfToday(): string {
    const now = new Date();
    const pad = (n: number) => String(n).padStart(2, '0');
    return `${now.getFullYear()}-${pad(now.getMonth() + 1)}-${pad(now.getDate())}T00:00`;
}

/** What a row will have done to it, in words. */
function rowAction(row: RollbackRow): string {
    const parts: string[] = [];
    if (row.restored.includes('created')) parts.push('delete (they created it)');
    if (row.restored.includes('deleted')) parts.push('bring back (they deleted it)');
    const fields = row.restored.filter((f) => f !== 'created' && f !== 'deleted').map(fieldLabel);
    if (fields.length > 0) parts.push(`put back ${fields.join(', ')}`);
    if (row.kept.length > 0) {
        parts.push(`keep ${row.kept.map((k) => `${fieldLabel(k.field)} (${k.by ?? 'someone'})`).join(', ')}`);
    }
    return parts.join('; ');
}

/**
 * Rollback by user: undo everything one user changed since a time, after a
 * preview. Fields someone else changed later stay.
 */
export class HistorySettingsScreen extends BaseElementEmpty {
    private user = '';
    private since = startOfToday();
    private plan: RollbackPlan | null = null;
    private busy = false;

    async render() {
        this.className = 'history-settings-screen';
        this.innerHTML = '';

        const shell = document.createElement('div');
        shell.className = 'history-settings-shell';
        shell.appendChild(buildSectionHeader(
            'History',
            'Undo everything one user changed since a time, such as an agent that went wrong. Preview first; fields someone else changed later stay as they are. The rollback is recorded as you and can itself be undone from history.',
        ).element);

        const form = document.createElement('form');
        form.className = 'history-rollback-form';

        const userLabel = document.createElement('label');
        userLabel.textContent = 'User';
        const userInput = document.createElement('input');
        userInput.type = 'text';
        userInput.placeholder = 'codex';
        userInput.value = this.user;
        userInput.required = true;
        userInput.addEventListener('input', () => { this.user = userInput.value.trim(); this.plan = null; });
        userLabel.appendChild(userInput);

        const sinceLabel = document.createElement('label');
        sinceLabel.textContent = 'Since';
        const sinceInput = document.createElement('input');
        sinceInput.type = 'datetime-local';
        sinceInput.value = this.since;
        sinceInput.required = true;
        sinceInput.addEventListener('input', () => { this.since = sinceInput.value; this.plan = null; });
        sinceLabel.appendChild(sinceInput);

        const preview = document.createElement('button');
        preview.type = 'submit';
        preview.textContent = 'Preview';
        preview.disabled = this.busy;

        form.append(userLabel, sinceLabel, preview);
        form.addEventListener('submit', (event) => {
            event.preventDefault();
            void this.runPreview();
        });
        shell.appendChild(form);

        if (this.plan) shell.appendChild(this.renderPlan(this.plan));
        this.appendChild(shell);
    }

    private sinceMs(): number {
        return new Date(this.since).getTime();
    }

    private async runPreview(): Promise<void> {
        if (!this.user || Number.isNaN(this.sinceMs())) return;
        this.busy = true;
        try {
            this.plan = await historyApi.RollbackPreview(this.user, this.sinceMs());
        } catch (e) {
            Popups.add_error((e as Error).message ?? 'Preview failed.');
        } finally {
            this.busy = false;
            await this.render();
        }
    }

    private async runApply(plan: RollbackPlan): Promise<void> {
        const question = `Roll back ${plan.user}'s changes since ${new Date(plan.since).toLocaleString()}? `
            + `${plan.restored} restored, ${plan.partial} partly, ${plan.skipped} skipped.`;
        if (!(await ConfirmDialog.show(question))) return;
        this.busy = true;
        try {
            const result = await historyApi.RollbackApply(plan.user, plan.since);
            Popups.add(`Rolled back: ${result.restored} restored, ${result.partial} partly, ${result.skipped} skipped`);
            this.plan = result;
        } catch (e) {
            Popups.add_error((e as Error).message ?? 'Rollback failed.');
        } finally {
            this.busy = false;
            await this.render();
        }
    }

    private renderPlan(plan: RollbackPlan): HTMLElement {
        const section = document.createElement('section');
        section.className = 'history-rollback-plan';

        const summary = document.createElement('p');
        summary.className = 'history-rollback-summary';
        const total = plan.restored + plan.partial + plan.skipped;
        summary.textContent = total === 0
            ? `Nothing to undo: ${plan.user} has no changes since then that are still theirs.`
            : `${plan.applied ? 'Rolled back' : 'Preview'}: ${plan.restored} to restore, ${plan.partial} partly, ${plan.skipped} skipped.`
              + (plan.applied ? '' : ' Nothing has changed yet.');
        section.appendChild(summary);

        if (plan.rows.length > 0) {
            const table = document.createElement('table');
            table.className = 'history-rollback-table';
            table.innerHTML = '<thead><tr><th></th><th>What</th><th>Name</th><th>Change</th></tr></thead>';
            const body = document.createElement('tbody');
            for (const row of plan.rows) {
                const tr = document.createElement('tr');
                tr.className = `history-rollback-row history-rollback-row--${row.status}`;
                const status = document.createElement('td');
                status.textContent = STATUS_LABELS[row.status];
                const kind = document.createElement('td');
                kind.textContent = TABLE_LABELS[row.table] ?? row.table;
                const name = document.createElement('td');
                if (row.item_id != null) {
                    const link = document.createElement('a');
                    link.href = '#';
                    link.textContent = row.label;
                    link.addEventListener('click', (event) => {
                        event.preventDefault();
                        getNavigator().openItemById(row.item_id!);
                    });
                    name.appendChild(link);
                } else {
                    name.textContent = row.label;
                }
                const change = document.createElement('td');
                change.textContent = rowAction(row);
                tr.append(status, kind, name, change);
                body.appendChild(tr);
            }
            table.appendChild(body);
            section.appendChild(table);
        }

        if (!plan.applied && plan.restored + plan.partial > 0) {
            const apply = document.createElement('button');
            apply.type = 'button';
            apply.className = 'history-rollback-apply';
            apply.textContent = 'Roll back';
            apply.disabled = this.busy;
            apply.addEventListener('click', () => { void this.runApply(plan); });
            section.appendChild(apply);
        }
        return section;
    }
}

customElements.define('history-settings-screen', HistorySettingsScreen);

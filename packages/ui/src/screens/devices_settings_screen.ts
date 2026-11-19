import { BaseElementEmpty, Popups } from '@websoil/engine';
import { DevicesAPI, type AgentUser, type DeviceKey } from '@zealot/api/src/devices';
import { ConfirmDialog } from '../common/confirm_dialog';
import { buildSectionHeader } from '../common/settings_layout';

const devicesApi = new DevicesAPI('/api');

/** Server times are UTC without a zone ("2026-11-19 10:48:01"); show them local. */
function when(text: string | null): string {
    if (!text) return 'never';
    const date = new Date(text.includes('T') || text.includes('Z') ? text : `${text.replace(' ', 'T')}Z`);
    return Number.isNaN(date.getTime()) ? text : date.toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' });
}

/**
 * Devices (Sync v2, Spec R20a and R22): every key is one user on one device.
 * Lists your keys and those of agents and people in scopes you own, with
 * when each was last used; revoke any of them; issue a key for yourself or an
 * agent on a named device; add agent users.
 */
export class DevicesSettingsScreen extends BaseElementEmpty {
    private keys: DeviceKey[] = [];
    private agents: AgentUser[] = [];
    private loaded = false;
    private busy = false;
    private issued: { key: string; device: string; user: string } | null = null;
    private device = '';
    private userId: number | null = null;
    private agentName = '';

    async render() {
        this.className = 'devices-settings-screen';
        this.innerHTML = '';

        const shell = document.createElement('div');
        shell.append(buildSectionHeader(
            'Devices',
            'Each key is one user on one device. Agents write as themselves with their own keys, so history and rollback show who did what. A revoked key stops working at once.',
        ).element);
        this.appendChild(shell);

        if (!this.loaded) {
            await this.load();
        }

        if (this.issued) {
            shell.appendChild(this.renderIssued(this.issued));
        }
        shell.appendChild(this.renderKeys());
        shell.appendChild(this.renderIssueForm());
        shell.appendChild(this.renderAgents());
    }

    private async load(): Promise<void> {
        try {
            [this.keys, this.agents] = await Promise.all([devicesApi.list(), devicesApi.agents()]);
        } catch (e) {
            Popups.add_error((e as Error).message ?? 'Could not load devices.');
        }
        this.loaded = true;
    }

    private renderIssued(issued: { key: string; device: string; user: string }): HTMLElement {
        const banner = document.createElement('div');
        banner.className = 'api-key-banner';
        const note = document.createElement('p');
        note.className = 'tool-muted';
        note.textContent = `Key for ${issued.user} on ${issued.device}. Save it now; it won't be shown again.`;
        const row = document.createElement('div');
        row.className = 'api-key-row';
        const input = document.createElement('input');
        input.type = 'text';
        input.readOnly = true;
        input.value = issued.key;
        input.className = 'api-key-input';
        const copy = document.createElement('button');
        copy.type = 'button';
        copy.textContent = 'Copy';
        copy.addEventListener('click', () => {
            void navigator.clipboard.writeText(issued.key);
            copy.textContent = 'Copied!';
            setTimeout(() => { copy.textContent = 'Copy'; }, 2000);
        });
        row.append(input, copy);
        banner.append(note, row);
        return banner;
    }

    private renderKeys(): HTMLElement {
        if (this.keys.length === 0) {
            const empty = document.createElement('p');
            empty.className = 'tool-muted';
            empty.textContent = 'No keys yet.';
            return empty;
        }
        const table = document.createElement('table');
        table.className = 'api-keys-table devices-table';
        table.innerHTML = '<thead><tr><th>User</th><th>Device</th><th>Created</th><th>Last used</th><th></th></tr></thead>';
        const body = document.createElement('tbody');
        for (const key of this.keys) {
            const row = document.createElement('tr');
            const user = document.createElement('td');
            user.textContent = key.username;
            if (key.user_kind !== 'person') {
                const badge = document.createElement('span');
                badge.className = 'devices-kind';
                badge.textContent = key.user_kind;
                user.append(' ', badge);
            }
            const device = document.createElement('td');
            device.textContent = key.device;
            const created = document.createElement('td');
            created.className = 'tool-muted';
            created.textContent = when(key.created_at);
            const used = document.createElement('td');
            used.className = 'tool-muted';
            used.textContent = when(key.last_used_at);
            const action = document.createElement('td');
            const revoke = document.createElement('button');
            revoke.type = 'button';
            revoke.className = 'button-danger button-small';
            revoke.textContent = 'Revoke';
            revoke.disabled = this.busy;
            revoke.addEventListener('click', () => { void this.revoke(key); });
            action.appendChild(revoke);
            row.append(user, device, created, used, action);
            body.appendChild(row);
        }
        table.appendChild(body);
        return table;
    }

    private renderIssueForm(): HTMLElement {
        const section = document.createElement('div');
        const heading = document.createElement('h3');
        heading.textContent = 'Issue a key';
        const help = document.createElement('p');
        help.className = 'tool-muted';
        help.textContent = 'If that user already has a key on that device, the old one stops working.';

        const form = document.createElement('form');
        form.className = 'history-rollback-form devices-issue-form';

        const userLabel = document.createElement('label');
        userLabel.textContent = 'For';
        const select = document.createElement('select');
        const me = document.createElement('option');
        me.value = '';
        me.textContent = 'Me';
        select.appendChild(me);
        for (const agent of this.agents) {
            const option = document.createElement('option');
            option.value = String(agent.account_id);
            option.textContent = `${agent.username} (agent)`;
            option.selected = agent.account_id === this.userId;
            select.appendChild(option);
        }
        select.addEventListener('change', () => { this.userId = select.value ? Number(select.value) : null; });
        userLabel.appendChild(select);

        const deviceLabel = document.createElement('label');
        deviceLabel.textContent = 'Device';
        const device = document.createElement('input');
        device.type = 'text';
        device.placeholder = 'e.g. laptop';
        device.value = this.device;
        device.required = true;
        device.addEventListener('input', () => { this.device = device.value; });
        deviceLabel.appendChild(device);

        const submit = document.createElement('button');
        submit.type = 'submit';
        submit.textContent = 'Issue key';
        submit.disabled = this.busy;
        form.append(userLabel, deviceLabel, submit);
        form.addEventListener('submit', (e) => {
            e.preventDefault();
            void this.issue();
        });

        section.append(heading, help, form);
        return section;
    }

    private renderAgents(): HTMLElement {
        const section = document.createElement('div');
        const heading = document.createElement('h3');
        heading.textContent = 'Agents';
        const help = document.createElement('p');
        help.className = 'tool-muted';
        help.textContent = 'An agent is a user of its own, an editor of your notebook with keys only. Roll back what it did from Settings → History.';
        section.append(heading, help);

        if (this.agents.length > 0) {
            const list = document.createElement('ul');
            list.className = 'devices-agents';
            for (const agent of this.agents) {
                const li = document.createElement('li');
                li.textContent = agent.username;
                list.appendChild(li);
            }
            section.appendChild(list);
        }

        const form = document.createElement('form');
        form.className = 'history-rollback-form';
        const label = document.createElement('label');
        label.textContent = 'Name';
        const name = document.createElement('input');
        name.type = 'text';
        name.placeholder = 'e.g. codex';
        name.maxLength = 30;
        name.required = true;
        name.value = this.agentName;
        name.addEventListener('input', () => { this.agentName = name.value; });
        label.appendChild(name);
        const add = document.createElement('button');
        add.type = 'submit';
        add.textContent = 'Add agent';
        add.disabled = this.busy;
        form.append(label, add);
        form.addEventListener('submit', (e) => {
            e.preventDefault();
            void this.addAgent();
        });
        section.appendChild(form);
        return section;
    }

    private async issue(): Promise<void> {
        const device = this.device.trim();
        if (this.busy || !device) return;
        this.busy = true;
        try {
            const issued = await devicesApi.issue(device, this.userId);
            const user = this.agents.find((a) => a.account_id === this.userId)?.username ?? 'you';
            this.issued = { key: issued.key, device: issued.device, user };
            this.device = '';
            this.keys = await devicesApi.list();
        } catch (e) {
            Popups.add_error((e as Error).message ?? 'Could not issue the key.');
        }
        this.busy = false;
        void this.render();
    }

    private async revoke(key: DeviceKey): Promise<void> {
        if (this.busy) return;
        const ok = await ConfirmDialog.show(`Revoke ${key.username}'s key on "${key.device}"? Anything using it stops working at once.`);
        if (!ok) return;
        this.busy = true;
        try {
            await devicesApi.revoke(key.api_key_id);
            this.keys = this.keys.filter((k) => k.api_key_id !== key.api_key_id);
            this.issued = null;
            Popups.add(`Revoked ${key.username} on ${key.device}`);
        } catch (e) {
            Popups.add_error((e as Error).message ?? 'Could not revoke the key.');
        }
        this.busy = false;
        void this.render();
    }

    private async addAgent(): Promise<void> {
        const name = this.agentName.trim();
        if (this.busy || !name) return;
        this.busy = true;
        try {
            const agent = await devicesApi.addAgent(name);
            this.agents = await devicesApi.agents();
            this.agentName = '';
            this.userId = agent.account_id;
            Popups.add(`Added agent ${agent.username}. Issue it a key above.`);
        } catch (e) {
            Popups.add_error((e as Error).message ?? 'Could not add the agent.');
        }
        this.busy = false;
        void this.render();
    }
}

customElements.define('devices-settings-screen', DevicesSettingsScreen);

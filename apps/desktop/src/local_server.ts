import { invoke } from '@tauri-apps/api/core';
import { BaseElementEmpty, Popups } from '@websoil/engine';
import { SyncAPI, type SyncStatus } from '@zealot/api/src/sync';
import { buildSectionHeader } from '@zealot/ui/src/common/settings_layout';

/**
 * Local server mode (Sync v2, Z-E17-013 R10): Zealot runs on this computer as
 * a service (`zealot-server service install`), and the app talks to it over
 * HTTP. The app never starts a daemon of its own; Start, Stop and Restart ask
 * the service. Quitting the app leaves it running. These wrap the Tauri
 * commands in `src-tauri/src/local_server.rs`.
 */

export type LocalStatus = 'not_installed' | 'stopped' | 'starting' | 'running';

export interface LocalInfo {
    status: LocalStatus;
    /** What to tell the person, with the command, when it isn't running. */
    message: string | null;
    url: string | null;
    data_dir: string;
    log_path: string;
    binary: string | null;
    initialized: boolean;
    replica: boolean;
    service: string | null;
    app_version: string;
    daemon_version: string | null;
}

export interface LocalConnection {
    url: string;
    token: string;
}

export type LocalSetup =
    | { mode: 'standalone'; username: string }
    | { mode: 'replica'; username: string; hub: string; password: string; device: string };

export const LocalServer = {
    info: () => invoke<LocalInfo>('local_server_info'),
    setup: (setup: LocalSetup) => invoke<void>('local_server_setup', { ...setup }),
    install: () => invoke<void>('local_server_install'),
    start: () => invoke<LocalConnection>('local_server_start'),
    stop: () => invoke<void>('local_server_stop'),
    restart: () => invoke<LocalConnection>('local_server_restart'),
    backup: () => invoke<string>('local_server_backup'),
    openFolder: () => invoke<void>('local_server_open_folder'),
    logs: () => invoke<string>('local_server_logs'),
};

/** A Tauri command's error is its message string. */
export function errorText(err: unknown): string {
    if (typeof err === 'string') return err;
    if (err instanceof Error) return err.message;
    return 'Something went wrong.';
}

const STATUS_LABELS: Record<LocalStatus, string> = {
    not_installed: 'Not set up as a service',
    stopped: 'Stopped',
    starting: 'Starting…',
    running: 'Running',
};

/** The daemon and this app were built from different versions. */
export function versionWarning(info: LocalInfo): string | null {
    if (!info.daemon_version || info.daemon_version === info.app_version) return null;
    return `This app is ${info.app_version} and the Zealot service ${info.daemon_version}; update one of them.`;
}

function when(ms: number | null): string {
    return ms ? new Date(ms).toLocaleString() : 'never';
}

/**
 * Settings → Local server: the daemon's status and its data, with start,
 * stop, restart, backup, the data folder and the log. On a replica, the
 * last sync with the hub too.
 */
export class LocalServerSettings extends BaseElementEmpty {
    private timer: number | undefined;
    /** Called with the new connection after a start or restart. */
    static onConnection: (c: LocalConnection) => void = () => {};

    async render() {
        this.className = 'local-server-settings';
        this.innerHTML = '';
        const header = buildSectionHeader(
            'Local server',
            'Zealot runs on this computer as a service. Every app here talks to it; only it talks to a hub. Quitting this app leaves it running.',
        );
        this.appendChild(header.element);

        let info: LocalInfo;
        try {
            info = await LocalServer.info();
        } catch (err) {
            this.appendChild(this.line('Error', errorText(err)));
            return;
        }

        const status = document.createElement('p');
        status.className = `local-status local-status-${info.status}`;
        status.textContent = STATUS_LABELS[info.status];
        this.appendChild(status);
        for (const text of [info.message, versionWarning(info)]) {
            if (!text) continue;
            const note = document.createElement('pre');
            note.className = 'local-error';
            note.textContent = text;
            this.appendChild(note);
        }

        const facts = document.createElement('dl');
        facts.className = 'local-facts';
        facts.append(
            ...this.fact('Address', info.url ?? '—'),
            ...this.fact('Service', info.service ?? 'not installed'),
            ...this.fact('Version', info.daemon_version ?? '—'),
            ...this.fact('Data folder', info.data_dir),
            ...this.fact('Log', info.log_path),
            ...this.fact('Server program', info.binary ?? 'not found'),
            ...this.fact('Kind', info.replica ? 'Copy of a hub' : 'Just this computer'),
        );
        this.appendChild(facts);

        const actions = document.createElement('div');
        actions.className = 'local-actions';
        const running = info.status === 'running' || info.status === 'starting';
        const control = info.status === 'not_installed'
            ? [this.button('Set up the service', async () => {
                await LocalServer.install();
                LocalServerSettings.onConnection(await LocalServer.start());
            })]
            : [
                running
                    ? this.button('Stop', async () => { await LocalServer.stop(); })
                    : this.button('Start', async () => { LocalServerSettings.onConnection(await LocalServer.start()); }),
                this.button('Restart', async () => { LocalServerSettings.onConnection(await LocalServer.restart()); }),
            ];
        actions.append(
            ...control,
            this.button('Open data folder', async () => { await LocalServer.openFolder(); }),
            this.button('Back up now', async () => {
                const bundle = await LocalServer.backup();
                Popups.add(`Backed up to ${bundle}`);
            }),
            this.button('Show log', async () => {
                const log = document.createElement('pre');
                log.className = 'local-log';
                log.textContent = (await LocalServer.logs()) || '(empty)';
                this.querySelector('.local-log')?.remove();
                this.appendChild(log);
            }),
        );
        this.appendChild(actions);

        if (info.replica && info.status === 'running') {
            this.appendChild(await this.syncBlock());
        }

        window.clearTimeout(this.timer);
        this.timer = window.setTimeout(() => {
            if (this.isConnected && !this.querySelector('.local-log')) void this.render();
        }, 5000);
    }

    disconnectedCallback(): void {
        window.clearTimeout(this.timer);
    }

    private async syncBlock(): Promise<HTMLElement> {
        const block = document.createElement('div');
        block.className = 'local-sync';
        const heading = document.createElement('h3');
        heading.textContent = 'Sync with the hub';
        block.appendChild(heading);
        let s: SyncStatus;
        try {
            s = await new SyncAPI('/api').Status();
        } catch (err) {
            block.appendChild(this.line('Sync status', errorText(err)));
            return block;
        }
        const facts = document.createElement('dl');
        facts.className = 'local-facts';
        const hubState = s.keys_available === false
            ? 'hub keys unavailable'
            : s.auth_failed
                ? 'the hub refused the key'
                : s.hub_reachable === true ? 'reachable' : s.hub_reachable === false ? 'unreachable' : 'not tried yet';
        const r = s.requests;
        facts.append(
            ...this.fact('Hub', `${s.hub_url ?? '—'} (${hubState})`),
            ...this.fact('Waiting to send', s.pending == null ? '—' : `${s.pending} change set(s)`),
            ...this.fact('Last sync', when(s.last_run)),
            ...this.fact('Last success', when(s.last_ok)),
            ...this.fact('Next sync', s.next_sync_at ? `${when(s.next_sync_at)}${s.backoff_secs ? ` (backing off ${s.backoff_secs}s)` : ''}` : '—'),
            ...this.fact('Hub requests', r ? `push ${r.push}, pull ${r.pull}, lease ${r.lease}, media ${r.media}, other ${r.other}` : '—'),
            ...this.fact('IDs left', s.ids_left == null ? '—' : String(s.ids_left)),
        );
        if (s.held_users && s.held_users.length > 0) {
            facts.append(...this.fact('Held', `users ${s.held_users.join(', ')} have no hub key here`));
        }
        block.appendChild(facts);
        if (s.last_error) {
            const error = document.createElement('pre');
            error.className = 'local-error';
            error.textContent = s.last_error.includes('401')
                ? `${s.last_error}\nThe hub refused this device's key; it may have been revoked. Work here carries on.`
                : s.last_error;
            block.appendChild(error);
        }
        return block;
    }

    private fact(name: string, value: string): HTMLElement[] {
        const dt = document.createElement('dt');
        dt.textContent = name;
        const dd = document.createElement('dd');
        dd.textContent = value;
        return [dt, dd];
    }

    private line(name: string, value: string): HTMLElement {
        const p = document.createElement('p');
        p.textContent = `${name}: ${value}`;
        return p;
    }

    private button(label: string, run: () => Promise<void>): HTMLButtonElement {
        const button = document.createElement('button');
        button.type = 'button';
        button.textContent = label;
        button.addEventListener('click', () => {
            button.disabled = true;
            run()
                .catch((err) => Popups.add_error(errorText(err)))
                .finally(() => void this.render());
        });
        return button;
    }
}

customElements.define('local-server-settings', LocalServerSettings);

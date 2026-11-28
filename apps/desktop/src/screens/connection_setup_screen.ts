import { fetch as tauriFetch } from '@tauri-apps/plugin-http';
import { BaseElement } from '@websoil/engine';
import type { DesktopMode } from '@websoil/engine';
import { initWithServerUrl } from '../desktop_core';
import { LocalServer, errorText, type LocalConnection } from '../local_server';

interface ConnectionSetupData {
    onComplete: () => void;
    /** Local mode: the local server is set up and running. */
    onLocalReady: (connection: LocalConnection) => void;
    /** Why the app came back here, shown on open. */
    error?: string | undefined;
}

export class ConnectionSetupScreen extends BaseElement<ConnectionSetupData> {
    private selectedMode: DesktopMode = 'remote';

    render() {
        this.className = 'modal_background auth_modal';
        this.innerHTML = `
        <form id="connection_setup_form" class="inner_window">
            <h1 style="text-align: center;">Connect to Zealot</h1>
            <p style="text-align: center; color: var(--text-muted);">
                Choose how to connect to your Zealot server.
            </p>

            <div id="mode_selector" style="display:flex; gap: 8px; margin-bottom: 16px;">
                <button type="button" id="btn_remote" class="mode-btn active" style="flex:1;">
                    Fully Remote
                </button>
                <button type="button" id="btn_local" class="mode-btn" style="flex:1;">
                    Local Server
                </button>
            </div>

            <p id="mode_description" style="color: var(--text-muted); font-size: 0.9em; margin-bottom: 12px;">
                Connect to an external Zealot server. Only your server URL and API key are stored locally.
            </p>

            <div id="local_panel" style="display:none;"></div>

            <div id="remote_fields">
            <label for="server_url">Server URL</label>
            <input
                type="url"
                id="server_url"
                name="server_url"
                placeholder="https://zealot.example.com"
                autocomplete="url"
                autocorrect="off"
                autocapitalize="none"
                spellcheck="false"
            >
            <button type="submit">Connect</button>
            </div>
            <p id="setup_error" class="error" style="display:none;"></p>
        </form>
        `;

        const form      = this.querySelector<HTMLFormElement>('#connection_setup_form')!;
        const errorEl   = this.querySelector<HTMLParagraphElement>('#setup_error')!;
        const submitBtn = form.querySelector<HTMLButtonElement>('button[type="submit"]')!;
        const btnRemote = this.querySelector<HTMLButtonElement>('#btn_remote')!;
        const btnLocal  = this.querySelector<HTMLButtonElement>('#btn_local')!;
        const modeDesc  = this.querySelector<HTMLParagraphElement>('#mode_description')!;
        const urlInput  = this.querySelector<HTMLInputElement>('#server_url')!;

        const remoteDesc = 'Connect to an external Zealot server. Only your server URL and API key are stored locally.';
        const localDesc  = 'Zealot runs on this computer and works offline. It can be a notebook of its own, or a copy of your hub that syncs with it.';
        const remoteFields = this.querySelector<HTMLDivElement>('#remote_fields')!;
        const localPanel = this.querySelector<HTMLDivElement>('#local_panel')!;
        if (this.data?.error) {
            errorEl.textContent = this.data.error;
            errorEl.style.display = '';
        }

        btnRemote.addEventListener('click', () => {
            this.selectedMode = 'remote';
            btnRemote.classList.add('active');
            btnLocal.classList.remove('active');
            modeDesc.textContent = remoteDesc;
            urlInput.placeholder = 'https://zealot.example.com';
            remoteFields.style.display = '';
            localPanel.style.display = 'none';
        });

        btnLocal.addEventListener('click', () => {
            this.selectedMode = 'local';
            btnLocal.classList.add('active');
            btnRemote.classList.remove('active');
            modeDesc.textContent = localDesc;
            remoteFields.style.display = 'none';
            localPanel.style.display = '';
            void this.renderLocal(localPanel, errorEl);
        });
        if (this.data?.error) btnLocal.click();

        form.addEventListener('submit', (e) => {
            e.preventDefault();
            if (this.selectedMode === 'local') return;
            void this.handleSubmit(form, errorEl, submitBtn);
        });
    }

    /** Local mode: start the server, or set up its data folder first. */
    private async renderLocal(panel: HTMLDivElement, errorEl: HTMLParagraphElement): Promise<void> {
        panel.innerHTML = '<p>Checking this computer…</p>';
        let info;
        try {
            info = await LocalServer.info();
        } catch (err) {
            panel.innerHTML = '';
            this.showError(errorEl, errorText(err));
            return;
        }
        const folder = `<p style="color: var(--text-muted); font-size: 0.85em;">Data folder: <code>${escapeHtml(info.data_dir)}</code></p>`;
        if (!info.binary) {
            panel.innerHTML = folder;
            this.showError(errorEl, 'zealot-server was not found: install it beside the app or on PATH, or set ZEALOT_SERVER_BIN.');
            return;
        }
        if (info.initialized) {
            // Set up already: start the service, or install it first (R10).
            const installed = info.status !== 'not_installed';
            const note = info.message
                ? `<p style="white-space: pre-wrap;">${escapeHtml(info.message)}</p>`
                : '';
            panel.innerHTML = `${folder}${note}<button type="button" id="local_start">${installed ? 'Start local Zealot' : 'Set up the service and start'}</button>`;
            panel.querySelector<HTMLButtonElement>('#local_start')!.addEventListener('click', (e) => {
                const button = e.currentTarget as HTMLButtonElement;
                if (installed) {
                    void this.startLocal(button, errorEl);
                    return;
                }
                button.disabled = true;
                button.textContent = 'Setting up the service…';
                LocalServer.install().then(
                    () => this.startLocal(button, errorEl),
                    (err) => {
                        this.showError(errorEl, errorText(err));
                        button.disabled = false;
                        button.textContent = 'Set up the service and start';
                    },
                );
            });
            return;
        }
        panel.innerHTML = `${folder}
            <label><input type="radio" name="local_kind" value="standalone" checked> Just this computer</label>
            <label><input type="radio" name="local_kind" value="replica"> A copy of my hub</label>
            <label for="local_username">Your name here</label>
            <input id="local_username" autocapitalize="none" autocorrect="off" spellcheck="false">
            <div id="hub_fields" style="display:none;">
                <label for="local_hub">Hub URL</label>
                <input id="local_hub" type="url" placeholder="https://zealot.example.com" autocapitalize="none" spellcheck="false">
                <label for="local_password">Password on the hub</label>
                <input id="local_password" type="password" autocomplete="current-password">
                <label for="local_device">This device's name</label>
                <input id="local_device" placeholder="Laptop" autocapitalize="none" spellcheck="false">
            </div>
            <button type="button" id="local_setup">Set up and start</button>`;
        const hubFields = panel.querySelector<HTMLDivElement>('#hub_fields')!;
        panel.querySelectorAll<HTMLInputElement>('input[name="local_kind"]').forEach((radio) => {
            radio.addEventListener('change', () => {
                hubFields.style.display = radio.value === 'replica' && radio.checked ? '' : 'none';
            });
        });
        panel.querySelector<HTMLButtonElement>('#local_setup')!.addEventListener('click', (e) => {
            const button = e.currentTarget as HTMLButtonElement;
            const value = (id: string) => panel.querySelector<HTMLInputElement>(id)!.value.trim();
            const kind = panel.querySelector<HTMLInputElement>('input[name="local_kind"]:checked')!.value;
            const username = value('#local_username');
            if (!username) {
                this.showError(errorEl, 'Enter your name.');
                return;
            }
            button.disabled = true;
            button.textContent = kind === 'replica' ? 'Copying from the hub…' : 'Setting up…';
            const setup = kind === 'replica'
                ? LocalServer.setup({
                    mode: 'replica',
                    username,
                    hub: value('#local_hub').replace(/\/$/, ''),
                    password: panel.querySelector<HTMLInputElement>('#local_password')!.value,
                    device: value('#local_device') || 'Laptop',
                })
                : LocalServer.setup({ mode: 'standalone', username });
            setup.then(
                () => this.startLocal(button, errorEl),
                (err) => {
                    this.showError(errorEl, errorText(err));
                    button.disabled = false;
                    button.textContent = 'Set up and start';
                },
            );
        });
    }

    private async startLocal(button: HTMLButtonElement, errorEl: HTMLParagraphElement): Promise<void> {
        button.disabled = true;
        button.textContent = 'Starting…';
        errorEl.style.display = 'none';
        try {
            const connection = await LocalServer.start();
            await initWithServerUrl(connection.url, 'local');
            this.data!.onLocalReady(connection);
        } catch (err) {
            this.showError(errorEl, errorText(err));
            button.disabled = false;
            button.textContent = 'Start local Zealot';
        }
    }

    private showError(errorEl: HTMLParagraphElement, message: string): void {
        errorEl.textContent = message;
        errorEl.style.display = '';
        errorEl.style.whiteSpace = 'pre-wrap';
    }

    private async handleSubmit(
        form: HTMLFormElement,
        errorEl: HTMLParagraphElement,
        submitBtn: HTMLButtonElement,
    ): Promise<void> {
        const data   = new FormData(form);
        const rawUrl = (data.get('server_url') as string).trim().replace(/\/$/, '');

        errorEl.style.display = 'none';
        errorEl.textContent   = '';
        submitBtn.disabled    = true;
        submitBtn.textContent = 'Connecting…';

        try {
            const resp = await tauriFetch(`${rawUrl}/auth/is_logged_in`, { method: 'GET' });
            // 200 (logged in) or 401 (not logged in) both confirm the server is reachable
            if (!resp.ok && resp.status !== 401) {
                throw new Error(`Server responded with status ${resp.status}`);
            }
            await initWithServerUrl(rawUrl, this.selectedMode);
            this.data!.onComplete();
        } catch (err) {
            const msg = err instanceof Error ? err.message : 'Could not reach server.';
            errorEl.textContent   = `Connection failed: ${msg}`;
            errorEl.style.display = '';
            submitBtn.disabled    = false;
            submitBtn.textContent = 'Connect';
        }
    }
}

function escapeHtml(text: string): string {
    return text.replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);
}

customElements.define('connection-setup-screen', ConnectionSetupScreen);

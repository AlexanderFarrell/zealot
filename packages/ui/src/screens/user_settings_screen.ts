import { AppSettings, BaseElementEmpty, Events, getNavigator, type InterfaceSize, type ItemActionsMode, type Settings, type StartScreen, type TabletNav, type ReadableWidth } from '@websoil/engine';
import { AuthAPI } from '@zealot/api/src/auth';
import { ItemAPI } from '@zealot/api/src/item';
import { LoadingSpinner } from '../common/loading_spinner';
import { buildSectionHeader } from '../common/settings_layout';

let authApi = new AuthAPI('/api');
let itemApi = new ItemAPI('/api');

export function configureUserSettingsAPIs(auth: AuthAPI, item: ItemAPI): void {
    authApi = auth;
    itemApi = item;
}

function isTauriEnv(): boolean {
    return '__TAURI__' in window || '__TAURI_INTERNALS__' in window;
}

export class UserSettingsScreen extends BaseElementEmpty {
    private renderId = 0;
    private logoutError: string | null = null;
    private loggingOut = false;

    private rebuildBusy = false;
    private rebuildResult: string | null = null;
    private rebuildError: string | null = null;

    async render() {
        const renderId = ++this.renderId;

        this.className = 'user-settings-screen';
        this.innerHTML = '';

        const shell = document.createElement('div');
        shell.className = 'user-settings-shell';

        shell.appendChild(buildSectionHeader('User', 'Your account and how the app looks and opens for you.').element);

        const spinner = new LoadingSpinner();
        shell.appendChild(spinner);
        this.appendChild(shell);

        let loggedIn: boolean;
        try {
            loggedIn = await authApi.IsLoggedIn();
        } catch {
            loggedIn = false;
        }

        if (renderId !== this.renderId) {
            return;
        }

        shell.removeChild(spinner);

        if (!loggedIn || !authApi.Account) {
            Events.emit('to_auth');
            return;
        }

        const account = authApi.Account;

        const infoTable = document.createElement('table');
        infoTable.className = 'user-info-table';
        infoTable.innerHTML = `
            <tbody>
                <tr><th>Username</th><td>${escapeHtml(account.Username)}</td></tr>
                <tr><th>Email</th><td>${escapeHtml(account.Email)}</td></tr>
                <tr><th>Given Name</th><td>${escapeHtml(account.GivenName)}</td></tr>
                <tr><th>Surname</th><td>${escapeHtml(account.Surname)}</td></tr>
            </tbody>
        `;
        shell.appendChild(infoTable);
        shell.appendChild(this.renderPreferencesSection());

        if (!isTauriEnv()) {
            shell.appendChild(this.renderKeysPointer());
        }
        shell.appendChild(this.renderAdminSection());

        if (this.logoutError) {
            const error = document.createElement('p');
            error.className = 'tool-error';
            error.textContent = this.logoutError;
            shell.appendChild(error);
        }

        const logoutButton = document.createElement('button');
        logoutButton.type = 'button';
        logoutButton.textContent = this.loggingOut ? 'Logging out…' : 'Log Out';
        logoutButton.disabled = this.loggingOut;
        logoutButton.addEventListener('click', () => {
            void this.logout();
        });
        shell.appendChild(logoutButton);
    }

    private renderPreferencesSection(): HTMLElement {
        const section = document.createElement('div');
        section.className = 'preferences-section';

        const heading = document.createElement('h3');
        heading.textContent = 'Preferences';
        section.appendChild(heading);

        section.append(
            this.preferenceField<ItemActionsMode>('item_actions', 'Item actions', [
                { value: 'toolbar', text: 'Toolbar (a row of buttons)' },
                { value: 'menu', text: 'Menu (one "…" button beside the title)' },
            ], 'Applies on desktop. Phones always use the compact layout.'),
            this.preferenceField<InterfaceSize>('interface_size', 'Interface size', [
                { value: 'small', text: 'Small (90%)' },
                { value: 'default', text: 'Default (100%)' },
                { value: 'large', text: 'Large (112%)' },
                { value: 'larger', text: 'Larger (125%)' },
            ], 'Scales text and controls across the app.'),
            this.preferenceField<StartScreen>('start_screen', 'Open on', [
                { value: 'home', text: 'Home' },
                { value: 'daily', text: 'Daily planner' },
                { value: 'last_item', text: 'Last item (this device)' },
            ], 'What opens when you launch the app. Links to a specific page still open that page.'),
            this.preferenceField<TabletNav>('tablet_nav', 'Tablet navigation', [
                { value: 'rail', text: 'Side rail' },
                { value: 'bar', text: 'Bottom bar' },
            ], 'Applies on tablets. The rail keeps the bottom clear for the keyboard.'),
            this.preferenceField<ReadableWidth>('readable_width', 'Readable text width', [
                { value: 'readable', text: 'Readable (about 75 characters)' },
                { value: 'full', text: 'Full width' },
            ], 'Applies on desktop. Keeps item text to a comfortable line length on wide windows.'),
        );
        return section;
    }

    private preferenceField<T extends string>(
        key: 'item_actions' | 'interface_size' | 'start_screen' | 'tablet_nav' | 'readable_width',
        labelText: string,
        options: Array<{ value: T; text: string }>,
        help: string,
    ): HTMLElement {
        const field = document.createElement('div');
        field.className = 'preference-field';

        const label = document.createElement('label');
        const name = document.createElement('span');
        name.textContent = labelText;
        const select = document.createElement('select');
        for (const { value, text } of options) {
            const option = document.createElement('option');
            option.value = value;
            option.textContent = text;
            select.appendChild(option);
        }
        select.value = AppSettings.get()[key];
        select.addEventListener('change', () => {
            AppSettings.set({ [key]: select.value } as Partial<Settings>);
        });
        label.append(name, select);

        const note = document.createElement('p');
        note.className = 'tool-muted';
        note.textContent = help;

        field.append(label, note);
        return field;
    }

    /** API keys moved to Settings → Devices (Z-E17-004), one per user per device. */
    private renderKeysPointer(): HTMLElement {
        const section = document.createElement('div');
        section.className = 'api-key-section';
        const heading = document.createElement('h3');
        heading.textContent = 'API Keys';
        const note = document.createElement('p');
        note.className = 'tool-muted';
        note.textContent = 'Keys, one per device, and agent users are on the Devices tab. ';
        const link = document.createElement('button');
        link.type = 'button';
        link.className = 'button-small';
        link.textContent = 'Open Devices';
        link.addEventListener('click', () => { getNavigator().openSettings('devices'); });
        section.append(heading, note, link);
        return section;
    }

    private renderAdminSection(): HTMLElement {
        const section = document.createElement('div');
        section.className = 'admin-section';

        const heading = document.createElement('h3');
        heading.textContent = 'Maintenance';
        section.appendChild(heading);

        const desc = document.createElement('p');
        desc.className = 'tool-muted';
        desc.textContent = 'Rebuild the item relationship index from attribute values and wiki links. Use this if children, linked items, or backlinks are missing.';
        section.appendChild(desc);

        if (this.rebuildResult) {
            const ok = document.createElement('p');
            ok.className = 'tool-muted';
            ok.textContent = this.rebuildResult;
            section.appendChild(ok);
        }
        if (this.rebuildError) {
            const err = document.createElement('p');
            err.className = 'tool-error';
            err.textContent = this.rebuildError;
            section.appendChild(err);
        }

        const button = document.createElement('button');
        button.type = 'button';
        button.textContent = this.rebuildBusy ? 'Rebuilding…' : 'Rebuild Links';
        button.disabled = this.rebuildBusy;
        button.addEventListener('click', () => { void this.rebuildLinks(); });
        section.appendChild(button);

        return section;
    }

    private async rebuildLinks(): Promise<void> {
        if (this.rebuildBusy) return;
        this.rebuildBusy = true;
        this.rebuildResult = null;
        this.rebuildError = null;
        void this.render();

        try {
            const result = await itemApi.RebuildLinks();
            this.rebuildResult = `Done — rebuilt links for ${result.rebuilt} item(s).`;
        } catch (error) {
            this.rebuildError = error instanceof Error && error.message
                ? error.message
                : 'Rebuild failed.';
        }

        this.rebuildBusy = false;
        void this.render();
    }

    private async logout(): Promise<void> {
        if (this.loggingOut) {
            return;
        }
        this.loggingOut = true;
        this.logoutError = null;
        void this.render();

        try {
            await authApi.Basic.logout();
            Events.emit('to_auth');
        } catch (error) {
            this.logoutError = error instanceof Error && error.message
                ? error.message
                : 'Logout failed.';
            this.loggingOut = false;
            void this.render();
        }
    }
}

function escapeHtml(text: string): string {
    return text
        .replace(/&/g, '&amp;')
        .replace(/</g, '&lt;')
        .replace(/>/g, '&gt;')
        .replace(/"/g, '&quot;');
}

if (!customElements.get('user-settings-screen')) {
    customElements.define('user-settings-screen', UserSettingsScreen);
}

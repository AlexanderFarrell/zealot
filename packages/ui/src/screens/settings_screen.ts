import { BaseElementEmpty, getNavigator, getSettingsSections, type SettingsSection } from '@websoil/engine';
import { AttrKindSettingsScreen } from './attr_kind_settings_screen';
import { TypeSettingsScreen } from './type_settings_screen';
import { PlannerSettingsScreen } from './planner_settings_screen';
import { WikiSettingsScreen } from './wiki_settings_screen';
import { DataSettingsScreen } from './data_settings_screen';
import { UserSettingsScreen } from './user_settings_screen';
import { HistorySettingsScreen } from './history_settings_screen';
import { DevicesSettingsScreen } from './devices_settings_screen';
import { ConflictsSettingsScreen } from './conflicts_settings_screen';

export class SettingsScreen extends BaseElementEmpty {
    private section: SettingsSection = 'attributes';

    async render() {
        this.className = 'settings-screen';
        this.innerHTML = '';

        const shell = document.createElement('div');
        shell.className = 'settings-screen-shell';

        const title = document.createElement('h1');
        title.textContent = 'Settings';

        const nav = document.createElement('div');
        nav.className = 'settings-tabs';
        nav.setAttribute('role', 'tablist');

        const sections: Array<{ key: SettingsSection; label: string }> = [
            { key: 'attributes', label: 'Attributes' },
            { key: 'types', label: 'Types' },
            { key: 'planner', label: 'Planner' },
            { key: 'wiki', label: 'Wiki' },
            { key: 'data', label: 'Data' },
            { key: 'history', label: 'History' },
            { key: 'conflicts', label: 'Conflicts' },
            { key: 'devices', label: 'Devices' },
            ...getSettingsSections().map(({ key, label }) => ({ key, label })),
            { key: 'user', label: 'User' },
        ];

        sections.forEach(({ key, label }) => {
            const button = document.createElement('button');
            button.type = 'button';
            button.textContent = label;
            button.setAttribute('role', 'tab');
            button.setAttribute('aria-selected', String(key === this.section));
            button.addEventListener('click', () => {
                getNavigator().openSettings(key);
            });
            nav.appendChild(button);
        });

        const body = document.createElement('div');
        body.className = 'settings-screen-body';
        const extension = getSettingsSections().find((e) => e.key === this.section);
        if (extension) {
            body.appendChild(extension.create());
        } else if (this.section === 'attributes') {
            body.appendChild(new AttrKindSettingsScreen());
        } else if (this.section === 'types') {
            body.appendChild(new TypeSettingsScreen());
        } else if (this.section === 'planner') {
            body.appendChild(new PlannerSettingsScreen());
        } else if (this.section === 'wiki') {
            body.appendChild(new WikiSettingsScreen());
        } else if (this.section === 'data') {
            body.appendChild(new DataSettingsScreen());
        } else if (this.section === 'history') {
            body.appendChild(new HistorySettingsScreen());
        } else if (this.section === 'conflicts') {
            body.appendChild(new ConflictsSettingsScreen());
        } else if (this.section === 'devices') {
            body.appendChild(new DevicesSettingsScreen());
        } else if (this.section === 'user') {
            body.appendChild(new UserSettingsScreen());
        }

        shell.append(title, nav, body);
        this.appendChild(shell);
    }

    switchScreen(section: string): void {
        this.section = this.isSettingsSection(section) ? section : 'attributes';
        if (this.isConnected) {
            void this.render();
        }
    }

    private isSettingsSection(section: string): section is SettingsSection {
        return (
            ['attributes', 'types', 'planner', 'wiki', 'data', 'history', 'conflicts', 'devices', 'user'].includes(section) ||
            getSettingsSections().some((e) => e.key === section)
        );
    }
}

customElements.define('settings-screen', SettingsScreen);

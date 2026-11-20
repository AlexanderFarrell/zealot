import type { SettingsSection } from './navigator';

/** A Settings tab an app shell adds, such as the desktop's Local server. */
export interface SettingsExtension {
    key: SettingsSection;
    label: string;
    create: () => HTMLElement;
}

const extensions: SettingsExtension[] = [];

/** Add a Settings tab, or replace the one with the same key. */
export function registerSettingsSection(extension: SettingsExtension): void {
    const at = extensions.findIndex((e) => e.key === extension.key);
    if (at >= 0) {
        extensions[at] = extension;
    } else {
        extensions.push(extension);
    }
}

export function getSettingsSections(): readonly SettingsExtension[] {
    return extensions;
}

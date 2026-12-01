import {
    BaseElementEmpty,
    CTRL_OR_META_KEY,
    Hotkey,
    ModalCommands,
    commands,
    registerNavigationCommands,
    registerToolCommands,
    setNavigator,
    setLinkOpeners,
    installExternalLinkHandler,
    setRightSidebarHost,
} from '@websoil/engine';
import { invoke } from '@tauri-apps/api/core';
import { AddItemModal, ItemSearchModal, RightSidebar } from '@zealot/ui';
import { CommandPaletteModal } from '@zealot/ui/src/common/command_palette_modal';
import '@zealot/ui/src/shell/mobile_title_bar';
import '@zealot/ui/src/shell/mobile_pane_switch';
import { MobileNavigator } from './mobile_navigator';
import '@zealot/ui/src/shell/tablet_nav';
import { registerLayoutCommands, installShortcutSheet } from '@zealot/ui/src/shell/shortcuts';

/** Hands a URL to the OS (Safari, Mail, Phone, or a universal-link app). */
function openWithSystem(url: string): void {
    void invoke('open_external', { url })
        .catch((err: unknown) => { console.error('[links] system opener failed', url, err); });
}

class MobileClient extends BaseElementEmpty {
    render() {
        const nav = new MobileNavigator();
        setNavigator(nav);
        // Phones have no tabs or windows, so New Tab / New Window are hidden.
        // The webview ignores window.open, so external links go to the system.
        setLinkOpeners({ external: openWithSystem });
        installExternalLinkHandler();
        commands.runner.clear();
        registerNavigationCommands();
        registerToolCommands();
        commands.runner.register(ModalCommands.newItem, [new Hotkey('n', [CTRL_OR_META_KEY])], () => {
            AddItemModal.show();
        });
        commands.runner.register(ModalCommands.openGlobalSearch, [new Hotkey('o', [CTRL_OR_META_KEY])], () => {
            ItemSearchModal.show();
        });
        commands.runner.register(ModalCommands.openCommandRunner, [new Hotkey('p', [CTRL_OR_META_KEY])], () => {
            CommandPaletteModal.show();
        });
        // ⌘J, ⌘\, ⌘[ and ⌘] and the hold-⌘ cheat sheet (Z285).
        registerLayoutCommands();
        installShortcutSheet();

        this.innerHTML = `
        <mobile-title-bar></mobile-title-bar>
        <tablet-nav></tablet-nav>
        <main id="main_mobile_ui">
            <center-content></center-content>
            <right-sidebar></right-sidebar>
        </main>
        `;

        setRightSidebarHost(document.querySelector('right-sidebar') as RightSidebar);
        nav.resolve();
    }
}

customElements.define('zealot-mobile-client', MobileClient);

export { MobileClient };

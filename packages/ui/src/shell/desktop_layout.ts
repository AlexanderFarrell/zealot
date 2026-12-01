import {
    ALT_KEY, AppSettings, CTRL_OR_META_KEY, Hotkey, SHIFT_KEY, ToolCommands, commands, getLayout, getToolHost, isApplePlatform,
} from '@websoil/engine';
import { SideTabsView } from '../views/side_tabs_view';

/** Command names for the desktop layout keys (Z288). */
export const DesktopLayoutCommands = {
    toggleLeftPanel: 'Toggle Left Panel',
    focusMode: 'Toggle Focus Mode',
    sideTab: (n: number): string => `Side Pane: Tab ${n}`,
};

const LEFT_COLLAPSED = 'left-panel-collapsed';
const RIGHT_COLLAPSED = 'right-panel-collapsed';

function main(): HTMLElement | null {
    return document.getElementById('main_web_ui');
}

/** Shows or hides the left tool panel, keeping its current tool. */
export function toggleLeftPanel(): void {
    main()?.classList.toggle(LEFT_COLLAPSED);
}

/** Opens the right sidebar if it is collapsed, through the header so its choice is remembered. */
function openRightSidebar(): void {
    if (main()?.classList.contains(RIGHT_COLLAPSED)) {
        document.querySelector<HTMLButtonElement>('header-bar [name="toggle-right"]')?.click();
    }
}

export function isFocusMode(): boolean {
    return document.documentElement.hasAttribute('data-focus');
}

/**
 * Focus mode (Z288): hides the top bar, side buttons, both sidebars, the tab
 * strip and the status bar, leaving the screen. A session state, not a
 * setting; the sidebars come back as they were.
 */
export function setFocusMode(on: boolean): void {
    document.documentElement.toggleAttribute('data-focus', on && getLayout() === 'desktop');
    // The dock measures its groups; let it re-lay out once the chrome is gone.
    window.dispatchEvent(new Event('resize'));
}

/**
 * ⌘. toggles focus mode on Apple devices. Elsewhere it is Ctrl+Alt+F, because
 * GNOME's emoji picker takes Ctrl+. before the app sees it.
 */
export function focusModeHotkey(): Hotkey {
    return isApplePlatform()
        ? new Hotkey('.', [CTRL_OR_META_KEY], () => {}, true)
        : new Hotkey('f', [CTRL_OR_META_KEY, ALT_KEY], () => {}, true);
}

/**
 * Registers the desktop layout keys: ⌘B for the left panel, ⌘⇧E / ⌘⇧F / ⌘⇧C
 * for its tools, ⌘⌥1–4 for the side pane's tabs, and focus mode. None of
 * them types a character, so they work while editing.
 */
export function registerDesktopLayoutCommands(): void {
    const runner = commands.runner;
    const key = (k: string, mods: number[]) => new Hotkey(k, mods, () => {}, true);
    runner.register(DesktopLayoutCommands.toggleLeftPanel, [key('b', [CTRL_OR_META_KEY])], toggleLeftPanel);
    runner.register(DesktopLayoutCommands.focusMode, [focusModeHotkey()], () => setFocusMode(!isFocusMode()));
    // By position among the tabs on screen: the item pane has Related, Comments, Headings on desktop.
    for (let n = 1; n <= 4; n++) {
        runner.register(DesktopLayoutCommands.sideTab(n), [key(String(n), [CTRL_OR_META_KEY, ALT_KEY])], () => {
            openRightSidebar();
            SideTabsView.selectIndex(n - 1);
        });
    }
    // The left panel's tools already have commands; give them keys.
    runner.register(ToolCommands.openNavTree, [key('e', [CTRL_OR_META_KEY, SHIFT_KEY])], () => getToolHost().toggle('nav_tree'));
    runner.register(ToolCommands.searchItems, [key('f', [CTRL_OR_META_KEY, SHIFT_KEY])], () => getToolHost().show('search', { focus: true }));
    runner.register(ToolCommands.openCalendar, [key('c', [CTRL_OR_META_KEY, SHIFT_KEY])], () => getToolHost().toggle('calendar'));
}

let installed = false;

/**
 * Keeps the root attributes the desktop styles read in step with the
 * settings (readable width), and lets Esc leave focus mode.
 */
export function installDesktopLayout(): void {
    if (installed) return;
    installed = true;
    const apply = (): void => {
        document.documentElement.setAttribute('data-readable', AppSettings.get().readable_width === 'full' ? 'full' : 'readable');
    };
    apply();
    AppSettings.subscribe(apply);
    document.addEventListener('keydown', (event) => {
        if (event.key === 'Escape' && isFocusMode() && !event.defaultPrevented) setFocusMode(false);
    });
}

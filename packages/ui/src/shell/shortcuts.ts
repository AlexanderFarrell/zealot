import {
    CTRL_OR_META_KEY, Hotkey, MobilePaneState, commands, getLayout, isApplePlatform,
} from '@websoil/engine';
import { TabletNavElement } from './tablet_nav';
import { goBack, goForward } from './history_nav';
import { installDesktopLayout, registerDesktopLayoutCommands } from './desktop_layout';
import { installDraggedTitleResolver } from '../common/plan_drop';

/** Command names for the Z285 shortcuts, shown in the palette and the cheat sheet. */
export const LayoutCommands = {
    toggleSidePane: 'Toggle Side Pane',
    cycleRail: 'Cycle Tablet Rail',
    goBack: 'Go Back',
    goForward: 'Go Forward',
    showShortcuts: 'Show Keyboard Shortcuts',
};

/** Shows or hides the side pane: the right sidebar on desktop, the side pane elsewhere. */
function toggleSidePane(): void {
    if (getLayout() === 'desktop') {
        // The header owns the desktop sidebar's collapsed state and remembers it.
        document.querySelector<HTMLButtonElement>('header-bar [name="toggle-right"]')?.click();
        return;
    }
    if (!MobilePaneState.getSide()) return;
    MobilePaneState.setPane(MobilePaneState.getPane() === 'side' ? 'content' : 'side');
}

/**
 * Registers ⌘J (side pane) and ⌘\ (tablet rail) on every client, and ⌘[ / ⌘]
 * (back, forward) unless the client already has them, as desktop does.
 * ⌘J and ⌘\ type no character, so they work while editing too.
 */
export function registerLayoutCommands(): void {
    const runner = commands.runner;
    runner.register(LayoutCommands.toggleSidePane, [new Hotkey('j', [CTRL_OR_META_KEY], () => {}, true)], toggleSidePane);
    runner.register(LayoutCommands.cycleRail, [new Hotkey('\\', [CTRL_OR_META_KEY], () => {}, true)], () => {
        if (getLayout() === 'tablet') TabletNavElement.cycleRail();
    });
    if (!runner.Commands.has(LayoutCommands.goBack)) {
        runner.register(LayoutCommands.goBack, [new Hotkey('[', [CTRL_OR_META_KEY])], goBack);
    }
    if (!runner.Commands.has(LayoutCommands.goForward)) {
        runner.register(LayoutCommands.goForward, [new Hotkey(']', [CTRL_OR_META_KEY])], goForward);
    }
    runner.register(LayoutCommands.showShortcuts, [], () => ShortcutSheet.open(false));
    registerDesktopLayoutCommands();
    installDesktopLayout();
    // Wikilinks dragged onto planner targets arrive as titles.
    installDraggedTitleResolver();
}

/** How long ⌘ must be held alone before the cheat sheet opens. */
export const HOLD_DELAY_MS = 600;

/** Matches the hotkey handler: ⌘ on Apple devices, Ctrl elsewhere. */
const isMac = isApplePlatform;

/** A hotkey as a person reads it on this platform: ⌘⇧R on Apple devices, Ctrl+Shift+R elsewhere. */
export function formatHotkey(hotkey: Hotkey): string {
    // Shift turns [ and ] into { and }, which is what the event reports; show the key printed on the keycap.
    const raw = hotkey.shift_key ? ({ '{': '[', '}': ']' } as Record<string, string>)[hotkey.key] ?? hotkey.key : hotkey.key;
    const named: Record<string, string> = { pagedown: 'PageDown', pageup: 'PageUp' };
    const key = named[raw] ?? (raw.length === 1 ? raw.toUpperCase() : raw[0]!.toUpperCase() + raw.slice(1));
    if (isMac()) {
        return `${hotkey.ctrl_key ? '⌃' : ''}${hotkey.ctrl_or_meta_key ? '⌘' : ''}${hotkey.alt_key ? '⌥' : ''}${hotkey.shift_key ? '⇧' : ''}${key}`;
    }
    return [hotkey.ctrl_or_meta_key && 'Ctrl', hotkey.alt_key && 'Alt', hotkey.shift_key && 'Shift', key].filter(Boolean).join('+');
}

/**
 * The keyboard cheat sheet (Z285): every registered command that has a
 * hotkey, read from the command runner so it never drifts. Holding ⌘ (Ctrl
 * off Apple devices) alone for a moment shows it until the key is let go; the
 * palette's "Show Keyboard Shortcuts" shows it until Esc or a tap.
 */
export class ShortcutSheet {
    private static el: HTMLElement | null = null;
    private static fromHold = false;

    static isOpen(): boolean {
        return ShortcutSheet.el !== null;
    }

    static open(fromHold: boolean): void {
        if (ShortcutSheet.el) return;
        const rows = Array.from(commands.runner.Commands.values())
            .filter((command) => command.hotkeys.length > 0)
            .sort((a, b) => a.name.localeCompare(b.name));

        const overlay = document.createElement('div');
        overlay.className = 'shortcut-sheet';
        overlay.setAttribute('role', 'dialog');
        overlay.setAttribute('aria-label', 'Keyboard shortcuts');
        const panel = document.createElement('div');
        panel.className = 'shortcut-sheet-panel';
        const list = document.createElement('dl');
        for (const command of rows) {
            const keys = document.createElement('dt');
            for (const hotkey of command.hotkeys) {
                const kbd = document.createElement('kbd');
                kbd.textContent = formatHotkey(hotkey);
                keys.appendChild(kbd);
            }
            const name = document.createElement('dd');
            name.textContent = command.name;
            list.append(keys, name);
        }
        panel.appendChild(list);
        overlay.appendChild(panel);
        overlay.addEventListener('click', () => ShortcutSheet.close());
        document.body.appendChild(overlay);
        ShortcutSheet.el = overlay;
        ShortcutSheet.fromHold = fromHold;
    }

    static close(): void {
        ShortcutSheet.el?.remove();
        ShortcutSheet.el = null;
        ShortcutSheet.fromHold = false;
    }

    /** True when the sheet was opened by holding the modifier, so letting go closes it. */
    static openedByHold(): boolean {
        return ShortcutSheet.fromHold;
    }
}

/** The modifier the cheat sheet answers to: ⌘ on Apple devices, Ctrl elsewhere. */
function isHoldModifier(key: string): boolean {
    return isMac() ? key === 'Meta' : key === 'Control';
}

let holdTimer = 0;
/** Stops the current watcher, so a client that renders again doesn't watch twice. */
let uninstallSheet: (() => void) | null = null;

/**
 * Watches for the modifier held on its own. Any other key in the meantime
 * (a chord such as ⌘N) cancels it, so shortcuts never flash the sheet.
 * Returns a function that stops watching (for tests).
 */
export function installShortcutSheet(): () => void {
    uninstallSheet?.();
    const cancel = (): void => {
        window.clearTimeout(holdTimer);
        holdTimer = 0;
    };
    const onKeyDown = (event: KeyboardEvent): void => {
        if (event.key === 'Escape' && ShortcutSheet.isOpen()) {
            ShortcutSheet.close();
            return;
        }
        if (isHoldModifier(event.key)) {
            if (!event.repeat && !holdTimer) {
                holdTimer = window.setTimeout(() => {
                    holdTimer = 0;
                    ShortcutSheet.open(true);
                }, HOLD_DELAY_MS);
            }
            return;
        }
        cancel();
        if (ShortcutSheet.openedByHold()) ShortcutSheet.close();
    };
    const onKeyUp = (event: KeyboardEvent): void => {
        if (!isHoldModifier(event.key)) return;
        cancel();
        if (ShortcutSheet.openedByHold()) ShortcutSheet.close();
    };
    const onBlur = (): void => {
        cancel();
        if (ShortcutSheet.openedByHold()) ShortcutSheet.close();
    };
    window.addEventListener('keydown', onKeyDown, true);
    window.addEventListener('keyup', onKeyUp, true);
    window.addEventListener('blur', onBlur);
    uninstallSheet = () => {
        cancel();
        window.removeEventListener('keydown', onKeyDown, true);
        window.removeEventListener('keyup', onKeyUp, true);
        window.removeEventListener('blur', onBlur);
        uninstallSheet = null;
    };
    return uninstallSheet;
}

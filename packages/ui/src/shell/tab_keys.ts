import { ALT_KEY, CTRL_KEY, CTRL_OR_META_KEY, Hotkey, SHIFT_KEY, isApplePlatform, commands } from '@websoil/engine';

/** Command names for desktop tabs (Z288). */
export const TabCommands = {
    reopen: 'Reopen Closed Tab',
    next: 'Next Tab',
    previous: 'Previous Tab',
    jump: (n: number): string => (n === 9 ? 'Go to Last Tab' : `Go to Tab ${n}`),
};

/**
 * The tab keys for this platform. ⌘1–⌘4 already open the planners, so tabs
 * jump with ⌃1–9 on Apple devices and Alt+1–9 elsewhere, as browsers do on
 * Linux. Next and previous are ⌃Tab everywhere, plus ⌘⇧] / ⌘⇧[ on Apple
 * devices and Ctrl+PageDown / PageUp elsewhere.
 */
export function tabKeys(): { jump: (n: number) => Hotkey; next: Hotkey[]; previous: Hotkey[]; reopen: Hotkey } {
    const apple = isApplePlatform();
    return {
        jump: (n) => new Hotkey(String(n), [apple ? CTRL_KEY : ALT_KEY]),
        next: [
            new Hotkey('tab', [CTRL_KEY], () => {}, true),
            apple ? new Hotkey('}', [CTRL_OR_META_KEY, SHIFT_KEY], () => {}, true) : new Hotkey('pagedown', [CTRL_OR_META_KEY], () => {}, true),
        ],
        previous: [
            new Hotkey('tab', [CTRL_KEY, SHIFT_KEY], () => {}, true),
            apple ? new Hotkey('{', [CTRL_OR_META_KEY, SHIFT_KEY], () => {}, true) : new Hotkey('pageup', [CTRL_OR_META_KEY], () => {}, true),
        ],
        reopen: new Hotkey('t', [CTRL_OR_META_KEY, SHIFT_KEY]),
    };
}

export interface TabActions {
    reopen(): void;
    activate(n: number): void;
    cycle(step: 1 | -1): void;
}

/** Registers the desktop tab commands with their keys. */
export function registerTabCommands(actions: TabActions): void {
    const keys = tabKeys();
    const runner = commands.runner;
    runner.register(TabCommands.reopen, [keys.reopen], () => actions.reopen());
    runner.register(TabCommands.next, keys.next, () => actions.cycle(1));
    runner.register(TabCommands.previous, keys.previous, () => actions.cycle(-1));
    for (let n = 1; n <= 9; n++) {
        runner.register(TabCommands.jump(n), [keys.jump(n)], () => actions.activate(n));
    }
}

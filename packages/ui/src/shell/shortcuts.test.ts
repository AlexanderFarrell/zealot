import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { CTRL_OR_META_KEY, Hotkey, SHIFT_KEY, ALT_KEY, commands } from "@websoil/engine";
import { HOLD_DELAY_MS, LayoutCommands, ShortcutSheet, formatHotkey, installShortcutSheet, registerLayoutCommands } from "./shortcuts";

// jsdom reports no Apple platform and no touch points, so the sheet answers to Ctrl.
const press = (key: string, type: "keydown" | "keyup" = "keydown") =>
    window.dispatchEvent(new KeyboardEvent(type, { key, bubbles: true }));

describe("cheat sheet hold", () => {
    let stop: () => void;

    beforeEach(() => {
        vi.useFakeTimers();
        commands.runner.clear();
        commands.runner.register("New Item", [new Hotkey("n", [CTRL_OR_META_KEY])], () => {});
        commands.runner.register("No Keys", [], () => {});
        stop = installShortcutSheet();
    });

    afterEach(() => {
        stop();
        ShortcutSheet.close();
        vi.useRealTimers();
    });

    it("opens after the modifier is held alone, and closes on release", () => {
        press("Control");
        vi.advanceTimersByTime(HOLD_DELAY_MS - 1);
        expect(document.querySelector(".shortcut-sheet")).toBeNull();
        vi.advanceTimersByTime(1);
        expect(document.querySelector(".shortcut-sheet")).not.toBeNull();
        press("Control", "keyup");
        expect(document.querySelector(".shortcut-sheet")).toBeNull();
    });

    it("never opens for a chord such as Ctrl+N", () => {
        press("Control");
        vi.advanceTimersByTime(200);
        press("n");
        vi.advanceTimersByTime(HOLD_DELAY_MS);
        expect(document.querySelector(".shortcut-sheet")).toBeNull();
    });

    it("lists the commands that have hotkeys, from the runner", () => {
        press("Control");
        vi.advanceTimersByTime(HOLD_DELAY_MS);
        const names = Array.from(document.querySelectorAll(".shortcut-sheet dd")).map((el) => el.textContent);
        expect(names).toEqual(["New Item"]);
        expect(document.querySelector(".shortcut-sheet kbd")?.textContent).toBe("Ctrl+N");
    });

    it("stays open from the palette until Esc", () => {
        ShortcutSheet.open(false);
        press("Control", "keyup");
        expect(ShortcutSheet.isOpen()).toBe(true);
        press("Escape");
        expect(ShortcutSheet.isOpen()).toBe(false);
    });
});

describe("registerLayoutCommands", () => {
    beforeEach(() => commands.runner.clear());

    it("adds the side pane, rail, back and forward keys", () => {
        registerLayoutCommands();
        const keys = (name: string) => commands.runner.Commands.get(name)?.hotkeys.map((h) => h.toString());
        expect(keys(LayoutCommands.toggleSidePane)).toEqual(["CTRL+J"]);
        expect(keys(LayoutCommands.cycleRail)).toEqual(["CTRL+\\"]);
        expect(keys(LayoutCommands.goBack)).toEqual(["CTRL+["]);
        expect(keys(LayoutCommands.goForward)).toEqual(["CTRL+]"]);
    });

    it("leaves a client's own Back and Forward in place", () => {
        const own = vi.fn();
        commands.runner.register(LayoutCommands.goBack, [new Hotkey("[", [CTRL_OR_META_KEY])], own);
        registerLayoutCommands();
        commands.runner.run(LayoutCommands.goBack);
        expect(own).toHaveBeenCalledOnce();
    });

    it("doesn't take the planner keys", () => {
        registerLayoutCommands();
        const all = Array.from(commands.runner.Commands.values()).flatMap((c) => c.hotkeys.map((h) => h.toString()));
        expect(all).not.toContain("CTRL+1");
        expect(all).not.toContain("CTRL+2");
    });
});

describe("formatHotkey", () => {
    it("spells keys out off Apple devices", () => {
        expect(formatHotkey(new Hotkey("r", [CTRL_OR_META_KEY, SHIFT_KEY]))).toBe("Ctrl+Shift+R");
        expect(formatHotkey(new Hotkey("t", [CTRL_OR_META_KEY, ALT_KEY, SHIFT_KEY]))).toBe("Ctrl+Alt+Shift+T");
    });

    it("uses ⌘ symbols on Apple devices", () => {
        const platform = vi.spyOn(navigator, "platform", "get").mockReturnValue("MacIntel");
        expect(formatHotkey(new Hotkey("r", [CTRL_OR_META_KEY, SHIFT_KEY]))).toBe("⌘⇧R");
        platform.mockRestore();
    });
});

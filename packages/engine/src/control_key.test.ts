import { afterEach, describe, expect, it, vi } from "vitest";
import { clear_hotkeys, CTRL_KEY, Hotkey, register_hotkey } from "./ui/hotkeys";

function press(init: KeyboardEventInit): void {
    document.dispatchEvent(new KeyboardEvent("keydown", { bubbles: true, cancelable: true, ...init }));
}

describe("CTRL_KEY (Z288)", () => {
    afterEach(() => {
        clear_hotkeys();
        vi.restoreAllMocks();
    });

    it("is ⌃ on a Mac, apart from ⌘ and from no modifier", () => {
        vi.spyOn(navigator, "platform", "get").mockReturnValue("MacIntel");
        const run = vi.fn();
        register_hotkey(new Hotkey("1", [CTRL_KEY], run));
        press({ code: "Digit1", key: "1" });
        press({ code: "Digit1", key: "1", metaKey: true });
        expect(run).not.toHaveBeenCalled();
        press({ code: "Digit1", key: "1", ctrlKey: true });
        expect(run).toHaveBeenCalledOnce();
    });

    it("is plain Ctrl elsewhere", () => {
        vi.spyOn(navigator, "platform", "get").mockReturnValue("Linux x86_64");
        const run = vi.fn();
        const hotkey = new Hotkey("tab", [CTRL_KEY], run);
        expect(hotkey.ctrl_or_meta_key).toBe(true);
        expect(hotkey.ctrl_key).toBe(false);
        register_hotkey(hotkey);
        press({ code: "Tab", key: "Tab", ctrlKey: true });
        expect(run).toHaveBeenCalledOnce();
    });
});

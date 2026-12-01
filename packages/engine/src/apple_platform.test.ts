import { afterEach, describe, expect, it, vi } from "vitest";
import { isApplePlatform } from "./ui/hotkeys";

describe("isApplePlatform", () => {
    afterEach(() => vi.restoreAllMocks());

    it.each(["MacIntel", "iPad", "iPhone"])("is true for %s, which use ⌘", (platform) => {
        vi.spyOn(navigator, "platform", "get").mockReturnValue(platform);
        expect(isApplePlatform()).toBe(true);
    });

    it.each(["Win32", "Linux x86_64", "Linux armv8l"])("is false for %s, which use Ctrl", (platform) => {
        vi.spyOn(navigator, "platform", "get").mockReturnValue(platform);
        expect(isApplePlatform()).toBe(false);
    });
});

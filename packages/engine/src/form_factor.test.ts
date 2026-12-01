import { beforeEach, describe, expect, it, vi } from "vitest";
import { decideFormFactor, decideLayout } from "./form_factor";

describe("decideFormFactor", () => {
    it("is desktop without touch, whatever the screen", () => {
        expect(decideFormFactor({ touch: false, shortSide: 390 })).toBe("desktop");
        expect(decideFormFactor({ touch: false, shortSide: 1080 })).toBe("desktop");
    });

    it("is a phone for touch screens under 600 on the short side", () => {
        expect(decideFormFactor({ touch: true, shortSide: 390 })).toBe("phone");
        expect(decideFormFactor({ touch: true, shortSide: 599 })).toBe("phone");
    });

    it("is a tablet for touch screens 600 or more on the short side", () => {
        expect(decideFormFactor({ touch: true, shortSide: 600 })).toBe("tablet");
        expect(decideFormFactor({ touch: true, shortSide: 768 })).toBe("tablet"); // iPad Pro 9.7"
        expect(decideFormFactor({ touch: true, shortSide: 1024 })).toBe("tablet"); // iPad Pro 12.9"
    });
});

describe("decideLayout", () => {
    it("keeps a tablet on the tablet layout in both orientations", () => {
        expect(decideLayout("tablet", 1024)).toBe("tablet");
        expect(decideLayout("tablet", 768)).toBe("tablet");
        expect(decideLayout("tablet", 1366)).toBe("tablet");
    });

    it("gives a tablet in a narrow Split View window the phone layout", () => {
        expect(decideLayout("tablet", 639)).toBe("phone");
        expect(decideLayout("tablet", 640)).toBe("tablet");
    });

    it("always gives a phone the phone layout", () => {
        expect(decideLayout("phone", 390)).toBe("phone");
        expect(decideLayout("phone", 900)).toBe("phone");
    });

    it("keeps narrow desktop windows on the phone layout, as before", () => {
        expect(decideLayout("desktop", 768)).toBe("phone");
        expect(decideLayout("desktop", 769)).toBe("desktop");
    });
});

describe("initFormFactor", () => {
    beforeEach(() => {
        localStorage.clear();
        document.documentElement.removeAttribute("data-layout");
        document.documentElement.removeAttribute("data-form-factor");
    });

    async function load() {
        vi.resetModules();
        return await import("./form_factor");
    }

    it("sets both root attributes, honouring the stored override", async () => {
        localStorage.setItem("zealot_form_factor", "tablet");
        Object.defineProperty(window, "innerWidth", { configurable: true, value: 1024 });
        const ff = await load();
        const stop = ff.initFormFactor();
        expect(document.documentElement.getAttribute("data-form-factor")).toBe("tablet");
        expect(document.documentElement.getAttribute("data-layout")).toBe("tablet");
        stop();
    });

    it("follows the window into Split View without changing the form factor", async () => {
        localStorage.setItem("zealot_form_factor", "tablet");
        Object.defineProperty(window, "innerWidth", { configurable: true, value: 1024 });
        const ff = await load();
        const stop = ff.initFormFactor();
        const seen: string[] = [];
        window.addEventListener(ff.LAYOUT_CHANGE_EVENT, (e) => seen.push((e as CustomEvent<string>).detail));

        Object.defineProperty(window, "innerWidth", { configurable: true, value: 500 });
        window.dispatchEvent(new Event("resize"));

        expect(document.documentElement.getAttribute("data-layout")).toBe("phone");
        expect(document.documentElement.getAttribute("data-form-factor")).toBe("tablet");
        expect(ff.getLayout()).toBe("phone");
        expect(seen).toEqual(["phone"]);
        stop();
    });
});

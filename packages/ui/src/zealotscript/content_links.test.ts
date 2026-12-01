import { afterEach, describe, expect, it, vi } from "vitest";
import { setLinkOpeners } from "@websoil/engine";
import { contentLinkPath, openContentLinkFromEvent, showContentLinkMenu } from "./content_links";

function html(markup: string): HTMLElement {
	const host = document.createElement("div");
	host.innerHTML = markup;
	document.body.appendChild(host);
	return host.firstElementChild as HTMLElement;
}

afterEach(() => {
	setLinkOpeners({});
	document.body.innerHTML = "";
});

describe("contentLinkPath", () => {
	it("maps wikilinks, type links and date refs to app paths", () => {
		expect(contentLinkPath(html(`<a href="zealot://item/Daily%20Notes"><b>x</b></a>`).firstElementChild)).toBe("/item/Daily%20Notes");
		expect(contentLinkPath(html(`<a href="zealot://item/Plan%23Goals">x</a>`))).toBe("/item/Plan");
		expect(contentLinkPath(html(`<a href="zealot://type/Ticket">x</a>`))).toBe("/types/Ticket");
		expect(contentLinkPath(html(`<span data-date-ref="2026-11-14" data-date-kind="day">x</span>`))).toBe("/planner/daily/2026-11-14");
		expect(contentLinkPath(html(`<span data-date-ref="2026-W46" data-date-kind="week">x</span>`))).toBe("/planner/weekly/2026-W46");
	});

	it("leaves external links and plain text to the browser", () => {
		expect(contentLinkPath(html(`<a href="https://example.com">x</a>`))).toBeNull();
		expect(contentLinkPath(html(`<p>text</p>`))).toBeNull();
	});
});

describe("opening content links", () => {
	it("opens a modified click on a wikilink in a new tab", () => {
		const newTab = vi.fn();
		setLinkOpeners({ newTab });
		const link = html(`<a href="zealot://item/Inbox">Inbox</a>`);
		const event = new MouseEvent("click", { bubbles: true, cancelable: true, button: 1 });
		link.dispatchEvent(event);
		expect(openContentLinkFromEvent(Object.defineProperty(event, "target", { value: link }))).toBe(true);
		expect(newTab).toHaveBeenCalledWith("/item/Inbox");
	});

	it("shows the open actions on right-click", () => {
		setLinkOpeners({ newTab: vi.fn(), newWindow: vi.fn() });
		const link = html(`<a href="zealot://item/Inbox">Inbox</a>`);
		const event = new MouseEvent("contextmenu", { bubbles: true, cancelable: true });
		Object.defineProperty(event, "target", { value: link });
		expect(showContentLinkMenu(event)).toBe(true);
		const labels = Array.from(document.querySelectorAll("#context-menu-overlay button")).map((b) => b.textContent);
		expect(labels).toEqual(["Open in New Tab", "Open in New Window"]);
	});

	it("keeps the native menu where the platform has neither (phones)", () => {
		const link = html(`<a href="zealot://item/Inbox">Inbox</a>`);
		const event = new MouseEvent("contextmenu", { cancelable: true });
		Object.defineProperty(event, "target", { value: link });
		expect(showContentLinkMenu(event)).toBe(false);
		expect(event.defaultPrevented).toBe(false);
	});
});

describe("draggedWikilinkTitle (Z288)", () => {
	it("finds the item a dragged wikilink points at, from its text node", async () => {
		const { draggedWikilinkTitle } = await import("./content_links");
		document.body.innerHTML = `<p><a href="zealot://item/Z134%20Restore#Goal">Z134</a> <a href="https://example.com">x</a></p>`;
		const link = document.querySelector("a")!;
		expect(draggedWikilinkTitle(link.firstChild)).toBe("Z134 Restore");
		expect(draggedWikilinkTitle(document.querySelectorAll("a")[1]!)).toBeNull();
		expect(draggedWikilinkTitle(document.querySelector("p")!)).toBeNull();
	});
});

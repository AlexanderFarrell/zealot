import { AppPaths, linkOpenActions, linkTarget, openFromEvent, showContextMenu } from "@websoil/engine";

/**
 * The app path a link in item content points to: a wikilink to an item or a
 * type, or a date reference. Null for anything else, such as external URLs,
 * which the browser already knows how to open.
 */
export function contentLinkPath(target: EventTarget | null): string | null {
	// Duck-typed: a popout window's nodes can come from that window's realm.
	const el = target as Element | null;
	if (!el || typeof el.closest !== "function") return null;

	const dateRef = el.closest<HTMLElement>("span[data-date-ref]");
	if (dateRef) {
		const raw = dateRef.getAttribute("data-date-ref") ?? "";
		const kind = dateRef.getAttribute("data-date-kind") ?? "day";
		if (!raw) return null;
		// Same mapping as a plain click on a date reference.
		if (kind === "day") return AppPaths.planner("daily", raw);
		if (kind === "week") return AppPaths.planner("weekly", raw);
		return AppPaths.planner("annual", raw);
	}

	const anchor = el.closest<HTMLAnchorElement>("a[href]");
	const href = anchor?.getAttribute("href") ?? "";
	if (href.startsWith("zealot://item/")) {
		const raw = decodeURIComponent(href.slice("zealot://item/".length));
		const hashIdx = raw.indexOf("#");
		return AppPaths.item(hashIdx >= 0 ? raw.slice(0, hashIdx) : raw);
	}
	if (href.startsWith("zealot://type/")) {
		return AppPaths.type(decodeURIComponent(href.slice("zealot://type/".length)));
	}
	return null;
}

/**
 * Cmd/middle click opens a content link in a new tab, Shift-click in a new
 * window. Returns true when it handled the event.
 */
export function openContentLinkFromEvent(event: MouseEvent): boolean {
	if (linkTarget(event) === "here") return false;
	const path = contentLinkPath(event.target);
	if (path === null || !openFromEvent(event, path)) return false;
	event.preventDefault();
	event.stopPropagation();
	return true;
}

/** Right-click on a content link shows the platform's open actions. */
export function showContentLinkMenu(event: MouseEvent): boolean {
	const path = contentLinkPath(event.target);
	if (path === null) return false;
	const actions = linkOpenActions(path);
	if (actions.length === 0) return false;
	event.preventDefault();
	event.stopPropagation();
	showContextMenu(actions, event.clientX, event.clientY, (event.target as Node | null)?.ownerDocument ?? undefined);
	return true;
}

/** ProseMirror `handleDOMEvents` for content links; shared by the viewer and editor. */
export const contentLinkDomEvents = {
	auxclick: (_view: unknown, event: Event): boolean =>
		isMouseEvent(event) && openContentLinkFromEvent(event),
	mousedown: (_view: unknown, event: Event): boolean => {
		// Keep the middle button from autoscrolling or pasting over a link, so auxclick fires.
		if (isMouseEvent(event) && event.button === 1 && contentLinkPath(event.target) !== null) {
			event.preventDefault();
			return true;
		}
		return false;
	},
	contextmenu: (_view: unknown, event: Event): boolean =>
		isMouseEvent(event) && showContentLinkMenu(event),
};

function isMouseEvent(event: Event): event is MouseEvent {
	return "button" in event && "clientX" in event;
}

import { AppPaths, ITEM_TITLE_DRAG_TYPE, linkOpenActions, linkTarget, openFromEvent, showContextMenu } from "@websoil/engine";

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
/** The item title a dragged wikilink points at, or null (Z288). */
export function draggedWikilinkTitle(target: EventTarget | null): string | null {
	const node = target as (Node & { parentElement?: Element | null }) | null;
	// A text drag starts on the text node; its link is the parent.
	const el = (node && node.nodeType === 3 ? node.parentElement : node) as Element | null;
	if (!el || typeof el.closest !== "function") return null;
	const href = el.closest("a[href^='zealot://item/']")?.getAttribute("href");
	if (!href) return null;
	const raw = href.slice("zealot://item/".length).split("#")[0] ?? "";
	let title = raw;
	try {
		title = decodeURIComponent(raw);
	} catch {
		// A title with a bare % is stored as written.
	}
	return title || null;
}

export const contentLinkDomEvents = {
	// A wikilink dragged out of the editor can be dropped on a planner or calendar day (Z288).
	dragstart: (_view: unknown, event: Event): boolean => {
		const title = draggedWikilinkTitle(event.target);
		const transfer = (event as DragEvent).dataTransfer;
		if (title && transfer) transfer.setData(ITEM_TITLE_DRAG_TYPE, title);
		// Let the editor carry on with its own drag.
		return false;
	},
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

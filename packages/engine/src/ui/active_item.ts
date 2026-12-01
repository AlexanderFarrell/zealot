/**
 * The item on screen in the active tab or pane (Z288), so shell parts outside
 * the screen (the breadcrumb, the status bar) can follow it. Item screens
 * publish themselves when they load or become active; a screen that isn't an
 * item clears it. Each publish names its owner, so a background tab closing
 * can't clear the item another tab is showing.
 */
export interface ActiveItem {
    id: number;
    title: string;
    /** Parent ids in attribute order; a change means the breadcrumb is stale. */
    parentIds: number[];
    /** The item's text as it is now, edits included. */
    text(): string;
}

type Listener = (item: ActiveItem | null) => void;

let current: ActiveItem | null = null;
let owner: object | null = null;
const listeners = new Set<Listener>();

export function setActiveItem(item: ActiveItem | null, by: object | null = null): void {
    current = item;
    owner = item ? by : null;
    listeners.forEach((fn) => fn(current));
}

/** Clears the active item only if `by` published it. */
export function clearActiveItem(by: object): void {
    if (owner === by) setActiveItem(null);
}

export function getActiveItem(): ActiveItem | null {
    return current;
}

export function onActiveItemChange(fn: Listener): () => void {
    listeners.add(fn);
    return () => listeners.delete(fn);
}

/** Event dispatched on window when the active item's text changes while typing. */
export const ACTIVE_ITEM_TEXT_EVENT = 'zealot-active-item-text';

export type ItemActionsMode = 'toolbar' | 'menu';
export type InterfaceSize = 'small' | 'default' | 'large' | 'larger';
export type StartScreen = 'home' | 'daily' | 'last_item';
/** Navigation on tablets: a side rail or a bottom bar (Z285). */
export type TabletNav = 'rail' | 'bar';
/** Item text on wide screens: about 75 characters a line, or the full width (Z288). */
export type ReadableWidth = 'readable' | 'full';

export interface Settings {
    theme: 'light' | 'dark';
    show_tips: boolean;
    /** How the item screen shows its actions on desktop: a row of buttons or one "…" menu. */
    item_actions: ItemActionsMode;
    interface_size: InterfaceSize;
    start_screen: StartScreen;
    /** Tablets only: the side buttons as a rail on the left or a bar along the bottom (Z285). */
    tablet_nav: TabletNav;
    /** Desktop layout: item text kept to a readable line length, centred (Z288). */
    readable_width: ReadableWidth;
    /** Daily planner: the dropdown attribute its items group by; '' for no grouping (Z277). */
    planner_group_by: string;
    /** Daily planner: integer attributes multiplied into points; empty turns points off (Z277). */
    planner_points_from: string[];
    /** Daily planner: item types shown as header links instead of cards (Z277). */
    planner_header_types: string[];
    /** Daily planner: collapsed groups, as grouping attribute → collapsed values (Z277). */
    planner_collapsed_groups: Record<string, string[]>;
    /** Daily planner: dropdown and number attributes that edit inline on cards; Status is the card's select (Z277). */
    planner_card_fields: string[];
}

const DEFAULTS: Settings = {
    theme: 'light',
    show_tips: true,
    item_actions: 'toolbar',
    interface_size: 'default',
    start_screen: 'home',
    tablet_nav: 'rail',
    readable_width: 'readable',
    planner_group_by: 'Status',
    planner_points_from: [],
    planner_header_types: [],
    planner_collapsed_groups: {},
    planner_card_fields: ['Status'],
};

const STORAGE_KEY = 'zealot_settings';

type Listener = (settings: Settings) => void;

let current: Settings = load();
const listeners = new Set<Listener>();
let syncTimer: ReturnType<typeof setTimeout> | null = null;
let syncFn: ((settings: Settings) => void) | null = null;

function load(): Settings {
    try {
        const raw = localStorage.getItem(STORAGE_KEY);
        if (raw) {
            return { ...DEFAULTS, ...JSON.parse(raw) };
        }
    } catch {
        // ignore parse errors
    }
    return { ...DEFAULTS };
}

function save(settings: Settings): void {
    try {
        localStorage.setItem(STORAGE_KEY, JSON.stringify(settings));
    } catch {
        // ignore storage errors (e.g. private browsing quota)
    }
}

function notify(): void {
    for (const listener of listeners) {
        listener(current);
    }
}

function scheduleSync(): void {
    if (syncFn === null) return;
    if (syncTimer !== null) clearTimeout(syncTimer);
    syncTimer = setTimeout(() => {
        syncTimer = null;
        syncFn!(current);
    }, 500);
}

/** Read current settings. */
function get(): Settings {
    return current;
}

/** Update one or more settings keys. Persists to localStorage and schedules a debounced server sync. */
function set(partial: Partial<Settings>): void {
    current = { ...current, ...partial };
    save(current);
    notify();
    scheduleSync();
}

/**
 * Called after login. Merges server settings (server wins), writes back to localStorage.
 * Does not trigger a sync back to the server.
 */
function loadFromServer(raw: Record<string, unknown>): void {
    current = { ...current, ...raw } as Settings;
    save(current);
    notify();
}

/** Subscribe to settings changes. Returns an unsubscribe function. */
function subscribe(listener: Listener): () => void {
    listeners.add(listener);
    return () => listeners.delete(listener);
}

/**
 * Register the function used to sync settings to the server.
 * Call this once during app initialisation, passing in the API method.
 * Example: Settings.registerSync((s) => api.auth.patchSettings(s));
 */
function registerSync(fn: (settings: Settings) => void): void {
    syncFn = fn;
}

export const AppSettings = { get, set, loadFromServer, subscribe, registerSync };

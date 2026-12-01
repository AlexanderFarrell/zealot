/**
 * Form factor and layout (Z285).
 *
 * Two attributes on the document root decide which layout the styles use:
 *
 * - `data-form-factor` is the device: `phone`, `tablet` or `desktop`. It is
 *   decided once, at start-up, so rotating the device or attaching a keyboard
 *   or trackpad never changes it.
 * - `data-layout` is what the styles read. It follows the window width inside
 *   a form factor, so a tablet in a narrow Split View window gets the phone
 *   layout and a narrow desktop window keeps the phone layout it has always had.
 *
 * This module is the only place that looks at pointers or touch points. Every
 * other rule reads `data-layout` (CSS) or `getLayout()` (TypeScript).
 */

/** The kind of device Zealot is running on. */
export type FormFactor = 'phone' | 'tablet' | 'desktop';

/** The layout the styles use; follows the window width within a form factor. */
export type Layout = 'phone' | 'tablet' | 'desktop';

/** What the form-factor decision needs to know about the device. */
export interface DeviceInfo {
    /** True for iPhone, iPad (including iPadOS Safari posing as a Mac) and coarse-pointer devices. */
    touch: boolean;
    /** The screen's shorter side in CSS pixels. */
    shortSide: number;
}

/** A tablet's shorter side is at least this wide; phones are narrower. */
export const TABLET_MIN_SHORT_SIDE = 600;
/** A tablet window narrower than this (Split View) uses the phone layout. */
export const TABLET_MIN_WIDTH = 640;
/** A desktop window this wide or narrower uses the phone layout, as before Z285. */
export const DESKTOP_PHONE_MAX_WIDTH = 768;

/** Event fired on `window` when `data-layout` changes. */
export const LAYOUT_CHANGE_EVENT = 'zealot:layout-change';

const OVERRIDE_KEY = 'zealot_form_factor';

/** Decides the form factor from device facts. Pure, for tests. */
export function decideFormFactor(device: DeviceInfo): FormFactor {
    if (!device.touch) return 'desktop';
    return device.shortSide >= TABLET_MIN_SHORT_SIDE ? 'tablet' : 'phone';
}

/** Decides the layout from the form factor and window width. Pure, for tests. */
export function decideLayout(formFactor: FormFactor, windowWidth: number): Layout {
    switch (formFactor) {
        case 'phone':
            return 'phone';
        case 'tablet':
            return windowWidth < TABLET_MIN_WIDTH ? 'phone' : 'tablet';
        case 'desktop':
            return windowWidth <= DESKTOP_PHONE_MAX_WIDTH ? 'phone' : 'desktop';
    }
}

/** Reads the device facts from the browser. */
function readDevice(): DeviceInfo {
    const nav = window.navigator;
    // iPadOS Safari reports itself as a Mac; touch points give it away.
    const appleMobile = /iPad|iPhone|iPod/.test(nav.userAgent)
        || (nav.platform === 'MacIntel' && nav.maxTouchPoints > 1);
    // Primary pointer, read once: a touchscreen laptop has a fine primary pointer and stays desktop.
    const coarse = window.matchMedia?.('(pointer: coarse)').matches ?? false;
    return {
        touch: appleMobile || (coarse && nav.maxTouchPoints > 0),
        shortSide: Math.min(window.screen.width, window.screen.height),
    };
}

/** A stored override (`phone`, `tablet` or `desktop`) for testing and debugging. */
function readOverride(): FormFactor | null {
    try {
        const value = localStorage.getItem(OVERRIDE_KEY);
        return value === 'phone' || value === 'tablet' || value === 'desktop' ? value : null;
    } catch {
        return null;
    }
}

let formFactor: FormFactor | null = null;
let layout: Layout | null = null;

/** The device's form factor. Decides it on first call. */
export function getFormFactor(): FormFactor {
    if (formFactor === null) formFactor = readOverride() ?? decideFormFactor(readDevice());
    return formFactor;
}

/** The current layout. */
export function getLayout(): Layout {
    if (layout === null) layout = decideLayout(getFormFactor(), window.innerWidth);
    return layout;
}

/** True for the layouts that used to be "mobile": phone and tablet. */
export function isTouchLayout(): boolean {
    return getLayout() !== 'desktop';
}

function applyLayout(): void {
    const next = decideLayout(getFormFactor(), window.innerWidth);
    const changed = next !== layout;
    layout = next;
    document.documentElement.setAttribute('data-layout', next);
    if (changed) window.dispatchEvent(new CustomEvent(LAYOUT_CHANGE_EVENT, { detail: next }));
}

let initialized = false;

/**
 * Sets both root attributes and keeps `data-layout` current on resize. Call
 * once, before the first render, from each app's entry point. Returns a
 * function that stops following resizes (for tests).
 */
export function initFormFactor(): () => void {
    const stop = () => window.removeEventListener('resize', applyLayout);
    if (initialized) return stop;
    initialized = true;
    document.documentElement.setAttribute('data-form-factor', getFormFactor());
    applyLayout();
    window.addEventListener('resize', applyLayout);
    return stop;
}

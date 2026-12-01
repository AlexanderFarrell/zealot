import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { SetApiKey, SetClientLabel } from '@websoil/engine';

// History shows edits made here as `mobile` (Z-E17-013 R8).
SetClientLabel('mobile');
import ZealotAPI from '@zealot/api';
import { AuthAPI } from '@zealot/api/src/auth';
import { ItemAPI } from '@zealot/api/src/item';
import { configureUserSettingsAPIs } from '@zealot/ui/src/screens/user_settings_screen';

/**
 * The phone is a replica of a hub (Z-E17-010). The app's Rust side runs the
 * replica in-process and serves it on localhost; the screens call that
 * local server with a local token, never the hub. This module holds the
 * session the Rust side hands over.
 */

/** What the Rust side's `local_session` and `connect_hub` return. */
export interface LocalSession {
    /** The in-app server, such as `http://127.0.0.1:52011`. */
    url: string;
    /** A local token for the person who connected the phone. */
    token: string;
    /** The hub the replica syncs with. */
    hub_url: string;
}

/** The hub URL chosen on the setup screen, until sign-in uses it. */
let _hubUrl: string | null = null;
let _api: ZealotAPI | null = null;
let _serverUrl: string | null = null;

function applySession(session: LocalSession): void {
    _serverUrl = session.url;
    _api = new ZealotAPI(session.url);
    configureUserSettingsAPIs(new AuthAPI(session.url), new ItemAPI(session.url));
    SetApiKey(session.token);
}

// After the app comes back on screen the local server may have moved to a
// new port; the Rust side sends the session again.
void listen<LocalSession>('local-session', (event) => applySession(event.payload));

/** Load the local session if the phone is already connected to a hub. */
export async function loadLocalSession(): Promise<boolean> {
    const session = await invoke<LocalSession | null>('local_session');
    if (!session) return false;
    applySession(session);
    return true;
}

/** Remember the hub URL the setup screen checked, for sign-in. */
export function setHubUrl(url: string): void {
    _hubUrl = url;
}

/** The hub URL chosen so far, if any. */
export function getHubUrl(): string | null {
    return _hubUrl;
}

/**
 * Connect the phone to the hub chosen on the setup screen: the Rust side
 * signs in, keeps the device key in the keychain, copies every scope and
 * starts serving it locally.
 */
export async function connectHub(username: string, password: string, device: string): Promise<void> {
    if (!_hubUrl) throw new Error('Choose a server first.');
    const session = await invoke<LocalSession>('connect_hub', {
        hub: _hubUrl,
        username,
        password,
        device,
    });
    applySession(session);
}

export function getAPI(): ZealotAPI {
    if (!_api) throw new Error('API not initialised — local session not loaded');
    return _api;
}

/** The local server's URL, the base of every API call. */
export function getServerUrl(): string | null {
    return _serverUrl;
}

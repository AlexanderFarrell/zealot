import { fetch as tauriFetch } from '@tauri-apps/plugin-http';
import { Events, Popups, initFormFactor } from '@websoil/engine';
import { MobileClient } from './mobile_client';
import { MobileLoginScreen } from './screens/mobile_login_screen';
import { ServerSetupScreen } from './screens/server_setup_screen';
import { connectHub, getServerUrl, loadLocalSession } from './mobile_core';

// Decide phone, tablet or desktop layout before anything renders (Z285).
initFormFactor();

// Mark the document so CSS can distinguish Tauri native app from browser/web mobile view.
if (typeof (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ !== 'undefined') {
    document.body.classList.add('tauri-app');
}

// Route all API calls through Tauri's native HTTP client (reqwest), bypassing WKWebView CORS.
//
// UI components use relative URLs like /api/item/title/Home (hardcoded for the web app).
// The browser resolves these to tauri://localhost/api/... — not the real server.
// We resolve all URLs against tauri://localhost first, then send tauri://localhost/api/...
// to the in-app replica's local server, which serves its routes at the root
// (http://127.0.0.1:<port>/item/...), as the desktop does for its daemon.
const API_PATH_PREFIX = '/api';
const _browserFetch = fetch;
(window as unknown as { __zealotFetch: typeof fetch }).__zealotFetch = (input, init) => {
    const raw = input instanceof Request ? input.url
        : input instanceof URL ? input.href
        : String(input);

    // Resolve relative URLs so we can inspect the full URL.
    let url: string;
    try {
        url = new URL(raw, 'tauri://localhost').href;
    } catch {
        url = raw;
    }

    // Rewrite tauri://localhost/api/... → serverUrl/...
    if (url.startsWith('tauri://localhost/api/')) {
        const serverUrl = getServerUrl();
        if (serverUrl) {
            const path = url.slice('tauri://localhost'.length).slice(API_PATH_PREFIX.length);
            url = serverUrl.replace(/\/+$/, '') + path;
        }
    }

    if (url.startsWith('http://') || url.startsWith('https://')) {
        // Strip browser-only fields — tauriFetch uses new Request(url, init) internally
        // and WebKit throws SyntaxError for credentials/mode on cross-origin tauri:// requests.
        const { credentials, mode, cache, redirect, referrer, referrerPolicy, integrity, keepalive, ...nativeInit } = init ?? {};
        return tauriFetch(url, nativeInit) as Promise<Response>;
    }

    return _browserFetch(input, init);
};

window.addEventListener('unhandledrejection', (e) => {
    console.error('Unhandled promise rejection:', e.reason);
    Popups.add_error(e.reason?.message ?? 'An unexpected error occurred.');
});

const appEl = document.querySelector<HTMLDivElement>('#app')!;
appEl.innerHTML = '';

async function boot(): Promise<void> {
    appEl.innerHTML = '';

    let connected: boolean;
    try {
        connected = await loadLocalSession();
    } catch (err) {
        Popups.add_error(`Zealot couldn't open its data on this phone: ${String(err)}`);
        return;
    }

    if (!connected) {
        showServerSetup();
        return;
    }

    showDirectApp();
}

function showServerSetup(): void {
    const setup = new ServerSetupScreen();
    setup.init({
        onComplete: () => {
            appEl.innerHTML = '';
            showAuthPhase();
        },
    });
    appEl.appendChild(setup);
}

/** Sign in to the hub, which makes this phone a replica of it. */
function showAuthPhase(): void {
    const login = new MobileLoginScreen();
    login.init({
        onLogin: async (username: string, password: string, device: string) => {
            await connectHub(username, password, device);
            appEl.innerHTML = '';
            showDirectApp();
        },
        onBack: () => {
            appEl.innerHTML = '';
            showServerSetup();
        },
    });
    appEl.appendChild(login);
}

function showDirectApp(): void {
    // The screens ask for sign-in when the local token stops working. The
    // phone stays a replica, so boot again: the Rust side hands over a
    // working token. The handler removes itself so a fresh boot() cycle
    // gets a clean slate.
    const onToAuth = (): void => {
        Events.off('to_auth', onToAuth);
        void boot();
    };
    Events.on('to_auth', onToAuth);

    appEl.appendChild(new MobileClient());
}

void boot();

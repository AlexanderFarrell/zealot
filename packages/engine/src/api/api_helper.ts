import { Events } from '../logic/events';
import { logError } from '../log';

const CSRF_COOKIE_NAME = "csfr_";
let CSRF_READY_ENDPOINT = "/";
let csrfReadyPromise: Promise<void> | null = null;

let _apiKey: string | null = null;

export function SetApiKey(key: string | null): void {
    _apiKey = key;
}

// Which client this is, sent as X-Zealot-Client so history shows it
// (Z-E17-013 R8): `web` in the browser; the desktop and mobile apps set theirs.
let _clientLabel: string | null = 'web';

export function SetClientLabel(label: string | null): void {
    _clientLabel = label;
}

function withClient(headers: Record<string, string>): Record<string, string> {
    return _clientLabel ? { ...headers, 'X-Zealot-Client': _clientLabel } : headers;
}

// Mobile sets this on window to route http/https calls through native HTTP (bypass CORS).
function _fetch(url: string, init: RequestInit): Promise<Response> {
    const override = (typeof window !== 'undefined') && (window as Window & { __zealotFetch?: typeof fetch }).__zealotFetch;
if (override) return override(url, init);
    return fetch(url, init);
}

export function InitCSRFEndpoint(endpoint: string) {
    CSRF_READY_ENDPOINT = endpoint;
}

function getCookieValue(name: string): string | undefined {
    if (typeof document === "undefined") {
        return undefined;
    }
    const cookies = document.cookie.split(";").map((c) => c.trim());
    for (const cookie of cookies) {
        if (cookie.startsWith(`${name}=`)) {
            return decodeURIComponent(cookie.slice(name.length + 1));
        }
    }
    return undefined;
}

export function withCsrf(headers: Record<string, string> = {}): Record<string, string> {
    const token = getCookieValue(CSRF_COOKIE_NAME);
    if (token) {
        return { ...headers, "X-Csrf-Token": token };
    }
    return headers;
}

async function ensureCsrfToken(): Promise<void> {
    if (getCookieValue(CSRF_COOKIE_NAME)) {
        return;
    }
    if (csrfReadyPromise) {
        return csrfReadyPromise;
    }
    csrfReadyPromise = _fetch(CSRF_READY_ENDPOINT, {
        method: "GET",
        credentials: "include",
    }).then(() => undefined).finally(() => {
        csrfReadyPromise = null;
    });
    return csrfReadyPromise;
}

function needsCsrf(method: string): boolean {
    return !["GET", "HEAD", "OPTIONS"].includes(method.toUpperCase());
}

async function requestWithHandling<T>(
    url: string,
    init: RequestInit,
    on_error: string,
    parse: (response: Response) => Promise<T> | T,
): Promise<T> {
    try {
        const response = await _fetch(url, {
            credentials: "include",
            ...init,
        });
        if (!response.ok) {
            if (response.status === 401) {
                Events.emit('to_auth');
            }
            const error = new Error(`${on_error} (status ${response.status})`);
            (error as Error & { response?: Response }).response = response;
            throw error;
        }
        return await parse(response);
    } catch (e) {
        const status = (e as Error & { response?: Response })?.response?.status;
        logError(on_error, status !== undefined ? { status } : undefined);
        // Popups.add_error(on_error);
        throw e;
    }
}

async function buildRequestInit(
    method: string,
    headers: Record<string, string> = {},
    body?: BodyInit,
): Promise<RequestInit> {
    headers = withClient(headers);
    if (_apiKey) {
        const finalHeaders: Record<string, string> = { ...headers, 'X-Api-Key': _apiKey };
        const init: RequestInit = { method, headers: finalHeaders };
        if (body !== undefined) init.body = body;
        return init;
    }
    if (needsCsrf(method)) {
        await ensureCsrfToken();
    }
    const finalHeaders = needsCsrf(method) ? withCsrf(headers) : headers;
    const init: RequestInit = {
        method,
        headers: finalHeaders,
    };
    if (body !== undefined) {
        init.body = body;
    }
    return init;
}

export async function get_json(url: string, on_error: string = `Failed to get ${url}`) {
    const init = await buildRequestInit("GET", {
        "Content-Type": "application/json"
    });
    return requestWithHandling(url, init, on_error, (response) => response.json());
}

export async function get_blob(url: string, accept: string = "*/*", on_error: string = `Failed to download ${url}`) {
    const init = await buildRequestInit("GET", {
        Accept: accept
    });
    return requestWithHandling(url, init, on_error, (response) => response.blob());
}

export async function get_req(url: string, on_error: string = `Failed to request to ${url}`) {
    const init = await buildRequestInit("GET", {
        "Content-Type": "application/json"
    });
    return requestWithHandling(url, init, on_error, (response) => response);
}

export async function post_json(url: string, data: any, on_error: string = `Failed to post to ${url}`) {
    const init = await buildRequestInit(
        "POST",
        {
            "Content-Type": "application/json"
        },
        JSON.stringify(data),
    );
    return requestWithHandling(url, init, on_error, (response) => response.json());
}

export async function post_req(url: string, data: any, on_error: string = `Failed to post to ${url}`) {
    const init = await buildRequestInit(
        "POST",
        {
            "Content-Type": "application/json"
        },
        JSON.stringify(data),
    );
    return requestWithHandling(url, init, on_error, (response) => response);
}

/**
 * POST that outlives the page: it still goes out when the tab closes or the
 * app navigates away. It never waits for a CSRF token (one is loaded by any
 * earlier write) and ignores failures, so it suits best-effort signals only.
 */
export function post_keepalive(url: string): void {
    const headers: Record<string, string> = withClient(_apiKey ? { 'X-Api-Key': _apiKey } : withCsrf({}));
    void _fetch(url, { method: 'POST', headers, keepalive: true, credentials: 'include' }).catch(() => undefined);
}

export async function post_req_form_data(url: string, data: FormData, on_error: string = `Failed to submit form to ${url}`) {
    const init = await buildRequestInit("POST", {}, data);
    return requestWithHandling(url, init, on_error, (response) => response);
}

export async function patch_json(url: string, data: any, on_error: string = `Failed to patch ${url}`) {
    const init = await buildRequestInit(
        "PATCH",
        {
            "Content-Type": "application/json"
        },
        JSON.stringify(data),
    );
    return requestWithHandling(url, init, on_error, (response) => response.json());
}

export async function patch_req(url: string, data: any, on_error: string = `Failed to patch ${url}`) {
    const init = await buildRequestInit(
        "PATCH",
        {
            "Content-Type": "application/json"
        },
        JSON.stringify(data),
    );
    return requestWithHandling(url, init, on_error, (response) => response);
}

export async function put_req(url: string, data: any, on_error: string = `Failed to put ${url}`) {
    const init = await buildRequestInit(
        "PUT",
        {
            "Content-Type": "application/json"
        },
        JSON.stringify(data),
    );
    return requestWithHandling(url, init, on_error, (response) => response);
}

export async function delete_req(url: string, data: any = {}, on_error: string = `Failed to delete ${url}`) {
    const init = await buildRequestInit(
        "DELETE",
        {
            "Content-Type": "application/json"
        },
        JSON.stringify(data),
    );
    return requestWithHandling(url, init, on_error, (response) => response);
}

export class BasicAPI<Type, Dto, AddDto, UpdateDto> {
    protected URL: string;
    protected Factory: (dto: Dto) => Type;

    constructor(url: string, factory: (dto: Dto) => Type) {
        this.URL = url;
        this.Factory = factory;
    }

    async get_by_id(id: number): Promise<Type | null> {
        const dto = (await get_json(`${this.URL}/id/${id}`)) as Dto | null
        if (dto == null) {
            return null;
        }
        return this.Factory(dto);
    }

    async get_all(): Promise<Type[]> {
        const dtos = (await get_json(this.URL)) as Dto[]
        return dtos.map(d => {
            return this.Factory(d)
        })
    }

    async add(item: AddDto) {
        return post_req(this.URL, item)
    }

    async update(id: number, updates: UpdateDto) {
        return patch_json(`${this.URL}/${id}`, updates)
    }

    async remove(id: number) {
        return delete_req(`${this.URL}/${id}`)
    }
}

export class LazyData<T> {
    private data_in_flight: Promise<T> | null = null;
    private data: T | null = null;
    private source: () => Promise<T>;
    private dirty: boolean = false;

    public constructor(source: () => Promise<T>) {
        this.source = source;
    }

    public MarkDirty() {
        this.dirty = true;
    }

    public async Get() {
        if (!this.dirty && this.data) {
            return this.data;
        }

        if (this.data_in_flight) {
            return this.data_in_flight;
        }

        this.dirty = false;
        this.data_in_flight = this.source().then(d => {
            this.data = d;
            this.data_in_flight = null;
            return this.data;
        }).catch(err => {
            this.data_in_flight = null;
            this.data = null;
            throw err;
        })

        return this.data_in_flight;
    }
}

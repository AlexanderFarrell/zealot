import { AppPaths, getActiveItem, getNavigator, onActiveItemChange, registerLink, showContextMenu, type ActiveItem } from '@websoil/engine';
import { ItemAPI, type AncestorDto, type AncestorsDto } from '@zealot/api/src/item';

const itemApi = new ItemAPI('/api');

/** One crumb: an item to open, or the gap left by collapsing. */
export type Crumb = AncestorDto | 'gap';

/**
 * Shortens a route to at most `max` crumbs by dropping the middle, keeping the
 * root and the last steps: `Root › … › Epic › Ticket`. The route ends with the
 * item itself.
 */
export function collapseCrumbs(route: AncestorDto[], max = 4): Crumb[] {
    if (route.length <= max) return route;
    const tail = route.slice(route.length - (max - 2));
    return [route[0]!, 'gap', ...tail];
}

/** Cache key: an item's chain is stale once its own Parents change. */
export function crumbKey(item: Pick<ActiveItem, 'id' | 'parentIds'>): string {
    return `${item.id}:${item.parentIds.join(',')}`;
}

const cache = new Map<string, Promise<AncestorsDto>>();

/** Deepest chain the fallback walks. */
const FALLBACK_DEPTH = 12;

/**
 * For a server that predates the ancestors endpoint (the app may point at an
 * older one): follow each item's first Parent, one request a level. Only the
 * first route; no "+N".
 */
export async function walkFirstParents(
    itemId: number,
    getItem: (id: number) => Promise<{ ItemID: number; Title: string; Attributes: Record<string, unknown> }>,
): Promise<AncestorsDto> {
    const route: AncestorDto[] = [];
    const seen = new Set<number>([itemId]);
    let current = await getItem(itemId);
    for (let depth = 0; depth < FALLBACK_DEPTH; depth++) {
        const parents = current.Attributes['Parent'];
        const next = Array.isArray(parents) ? parents.find((p): p is number => typeof p === 'number' && !seen.has(p)) : undefined;
        if (next === undefined) break;
        seen.add(next);
        try {
            current = await getItem(next);
        } catch {
            break;
        }
        route.unshift({ item_id: current.ItemID, title: current.Title });
    }
    return { paths: route.length > 0 ? [route] : [] };
}

async function fetchAncestors(id: number): Promise<AncestorsDto> {
    try {
        return await itemApi.GetAncestors(id);
    } catch {
        return walkFirstParents(id, (n) => itemApi.GetById(n));
    }
}

/** The item's routes, from one request the first time and from memory after. */
export function loadAncestors(item: Pick<ActiveItem, 'id' | 'parentIds'>, fetch = fetchAncestors): Promise<AncestorsDto> {
    const key = crumbKey(item);
    let hit = cache.get(key);
    if (!hit) {
        hit = fetch(item.id);
        // A failed lookup is retried next time rather than remembered.
        hit.catch(() => cache.delete(key));
        cache.set(key, hit);
    }
    return hit;
}

/** Test hook. */
export function clearAncestorCache(): void {
    cache.clear();
}

/**
 * The active item's place in the Parent tree, in the top bar (Z288). Steps
 * open in place, or in a new tab with ⌘/Ctrl or the middle button. When the
 * item has several Parent routes, "+N" lists the others.
 */
export class ItemBreadcrumb extends HTMLElement {
    private unsubscribe: (() => void) | null = null;
    private shown = 0;

    connectedCallback(): void {
        this.classList.add('item-breadcrumb');
        this.setAttribute('aria-label', 'Breadcrumb');
        this.unsubscribe = onActiveItemChange((item) => void this.show(item));
        void this.show(getActiveItem());
    }

    disconnectedCallback(): void {
        this.unsubscribe?.();
        this.unsubscribe = null;
    }

    private async show(item: ActiveItem | null): Promise<void> {
        const ticket = ++this.shown;
        if (!item) {
            this.replaceChildren();
            return;
        }
        const self: AncestorDto = { item_id: item.id, title: item.title };
        // The item alone first, so switching tabs never shows the last item's trail.
        this.render([[self]]);
        let dto: AncestorsDto;
        try {
            dto = await loadAncestors(item);
        } catch {
            return;
        }
        if (ticket !== this.shown) return;
        const routes = dto.paths.length > 0 ? dto.paths.map((r) => [...r, self]) : [[self]];
        this.render(routes);
    }

    private render(routes: AncestorDto[][]): void {
        const [first, ...others] = routes;
        const parts: HTMLElement[] = [];
        collapseCrumbs(first!).forEach((crumb, i, all) => {
            if (i > 0) parts.push(span('item-breadcrumb-sep', '›'));
            if (crumb === 'gap') {
                parts.push(span('item-breadcrumb-gap', '…'));
                return;
            }
            const here = i === all.length - 1;
            parts.push(this.step(crumb, here));
        });
        if (others.length > 0) {
            const more = document.createElement('button');
            more.type = 'button';
            more.className = 'item-breadcrumb-more';
            more.textContent = `+${others.length}`;
            more.title = others.length === 1 ? 'Also under another Parent' : `Also under ${others.length} other Parents`;
            more.addEventListener('click', (event) => {
                const rect = more.getBoundingClientRect();
                event.stopPropagation();
                showContextMenu(others.map((route) => {
                    const top = route[route.length - 2]!;
                    return {
                        label: route.slice(0, -1).map((s) => s.title).join(' › '),
                        onClick: () => getNavigator().openItemById(top.item_id),
                    };
                }), rect.left, rect.bottom + 4, this.ownerDocument);
            });
            parts.push(more);
        }
        this.replaceChildren(...parts);
    }

    private step(crumb: AncestorDto, here: boolean): HTMLElement {
        const a = document.createElement('a');
        a.className = here ? 'item-breadcrumb-step item-breadcrumb-here' : 'item-breadcrumb-step';
        a.textContent = crumb.title;
        a.title = crumb.title;
        const path = AppPaths.itemId(crumb.item_id);
        a.href = path;
        if (here) a.setAttribute('aria-current', 'page');
        a.addEventListener('click', (event) => {
            event.preventDefault();
            if (!here) getNavigator().openItemById(crumb.item_id);
        });
        registerLink(a, () => path);
        return a;
    }
}

function span(className: string, text: string): HTMLElement {
    const el = document.createElement('span');
    el.className = className;
    el.textContent = text;
    return el;
}

if (!customElements.get('item-breadcrumb')) {
    customElements.define('item-breadcrumb', ItemBreadcrumb);
}

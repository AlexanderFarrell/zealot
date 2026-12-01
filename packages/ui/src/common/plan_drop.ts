import { Popups, setDraggedTitleResolver } from '@websoil/engine';
import { AttributeAPI } from '@zealot/api/src/attribute';
import { ItemAPI } from '@zealot/api/src/item';

const attrApi = new AttributeAPI('/api');
const itemApi = new ItemAPI('/api');

/** What a planning drop needs from the server; swapped out in tests. */
export interface PlanDropDeps {
    getItem(id: number): Promise<{ Title: string; Attributes: Record<string, unknown> }>;
    set(id: number, values: Record<string, unknown>): Promise<void>;
    remove(id: number, key: string): Promise<void>;
    notify(text: string, undo: () => void): void;
    error(text: string): void;
}

const defaultDeps: PlanDropDeps = {
    getItem: (id) => itemApi.GetById(id),
    set: async (id, values) => {
        for (const [key, value] of Object.entries(values)) await attrApi.set_value(id, key, value);
    },
    remove: (id, key) => attrApi.remove(id, key),
    notify: (text, undo) => Popups.add(text, 'note', 8, { label: 'Undo', onClick: undo }),
    error: (text) => Popups.add_error(text),
};

/**
 * Sets planning attributes on a dropped item (Z288) and says what it set,
 * with an Undo that puts the old values back (or removes ones that were new).
 * `describe` is the human part, for example "Date → Wed 2 Dec".
 */
export async function planDrop(itemId: number, values: Record<string, unknown>, describe: string, deps: PlanDropDeps = defaultDeps): Promise<void> {
    let item: { Title: string; Attributes: Record<string, unknown> };
    try {
        item = await deps.getItem(itemId);
    } catch {
        deps.error('That item could not be found.');
        return;
    }
    const before = Object.fromEntries(Object.keys(values).map((key) => [key, item.Attributes[key]]));
    try {
        await deps.set(itemId, values);
    } catch (e) {
        deps.error((e as Error).message || `Could not plan ${item.Title}.`);
        return;
    }
    deps.notify(`${item.Title}: ${describe}`, () => {
        void (async () => {
            try {
                const restore = Object.fromEntries(Object.entries(before).filter(([, v]) => v !== undefined));
                if (Object.keys(restore).length > 0) await deps.set(itemId, restore);
                for (const [key, value] of Object.entries(before)) {
                    if (value === undefined) await deps.remove(itemId, key);
                }
            } catch {
                deps.error(`Could not undo the change to ${item.Title}.`);
            }
        })();
    });
}

/** Lets a wikilink dragged out of the editor land on planner targets, by its title. */
export function installDraggedTitleResolver(): void {
    setDraggedTitleResolver(async (title) => {
        try {
            return (await itemApi.GetByTitle(title)).ItemID;
        } catch {
            return null;
        }
    });
}

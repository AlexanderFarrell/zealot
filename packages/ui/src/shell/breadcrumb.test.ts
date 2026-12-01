import { beforeEach, describe, expect, it, vi } from 'vitest';
import { clearAncestorCache, collapseCrumbs, crumbKey, loadAncestors, walkFirstParents } from './breadcrumb';

const step = (n: number) => ({ item_id: n, title: `T${n}` });

describe('collapseCrumbs', () => {
    it('keeps short routes whole', () => {
        expect(collapseCrumbs([step(1), step(2), step(3)])).toEqual([step(1), step(2), step(3)]);
    });

    it('keeps the root and the last two steps of long routes', () => {
        expect(collapseCrumbs([1, 2, 3, 4, 5, 6].map(step))).toEqual([step(1), 'gap', step(5), step(6)]);
    });
});

describe('loadAncestors', () => {
    beforeEach(() => clearAncestorCache());

    it('asks the server once per item and Parent set', async () => {
        const fetch = vi.fn(async () => ({ paths: [[step(1)]] }));
        await loadAncestors({ id: 3, parentIds: [1] }, fetch);
        await loadAncestors({ id: 3, parentIds: [1] }, fetch);
        expect(fetch).toHaveBeenCalledTimes(1);
        await loadAncestors({ id: 3, parentIds: [2] }, fetch);
        expect(fetch).toHaveBeenCalledTimes(2);
        expect(crumbKey({ id: 3, parentIds: [2, 1] })).toBe('3:2,1');
    });

    it('retries after a failed lookup', async () => {
        const fetch = vi.fn().mockRejectedValueOnce(new Error('offline')).mockResolvedValue({ paths: [] });
        await expect(loadAncestors({ id: 4, parentIds: [] }, fetch)).rejects.toThrow('offline');
        await expect(loadAncestors({ id: 4, parentIds: [] }, fetch)).resolves.toEqual({ paths: [] });
    });
});

describe('walkFirstParents (older servers)', () => {
    it('follows first Parents up to the root, stopping on a loop', async () => {
        const items: Record<number, { ItemID: number; Title: string; Attributes: Record<string, unknown> }> = {
            4: { ItemID: 4, Title: 'T4', Attributes: { Parent: [3, 9] } },
            3: { ItemID: 3, Title: 'T3', Attributes: { Parent: [2] } },
            2: { ItemID: 2, Title: 'T2', Attributes: { Parent: [3] } },
        };
        const dto = await walkFirstParents(4, async (id) => items[id]!);
        expect(dto.paths).toEqual([[step(2), step(3)]]);
        expect((await walkFirstParents(2, async (id) => ({ ...items[id]!, Attributes: {} }))).paths).toEqual([]);
    });
});

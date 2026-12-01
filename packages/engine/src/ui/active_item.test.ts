import { describe, expect, it } from 'vitest';
import { clearActiveItem, getActiveItem, onActiveItemChange, setActiveItem } from './active_item';

const item = (id: number) => ({ id, title: `T${id}`, parentIds: [], text: () => '' });

describe('active item', () => {
    it('notifies listeners and clears only for its owner', () => {
        const a = {}, b = {};
        const seen: Array<number | null> = [];
        const off = onActiveItemChange((i) => seen.push(i?.id ?? null));
        setActiveItem(item(1), a);
        clearActiveItem(b);
        expect(getActiveItem()?.id).toBe(1);
        clearActiveItem(a);
        expect(getActiveItem()).toBeNull();
        off();
        setActiveItem(item(2), a);
        expect(seen).toEqual([1, null]);
        setActiveItem(null);
    });
});

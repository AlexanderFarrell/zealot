import { describe, expect, it, vi } from 'vitest';
import { planDrop, type PlanDropDeps } from './plan_drop';

function deps(attributes: Record<string, unknown>) {
    let undo: () => void = () => {};
    const d: PlanDropDeps & { undo(): void } = {
        getItem: vi.fn(async () => ({ Title: 'Z134', Attributes: attributes })),
        set: vi.fn(async () => {}),
        remove: vi.fn(async () => {}),
        notify: vi.fn((_text: string, fn: () => void) => { undo = fn; }),
        error: vi.fn(),
        undo: () => undo(),
    };
    return d;
}

describe('planDrop (Z288)', () => {
    it('sets the values and says what it set', async () => {
        const d = deps({});
        await planDrop(7, { Date: '2026-12-02' }, 'Date → Wed 2 Dec', d);
        expect(d.set).toHaveBeenCalledWith(7, { Date: '2026-12-02' });
        expect(d.notify).toHaveBeenCalledWith('Z134: Date → Wed 2 Dec', expect.any(Function));
    });

    it('undoes by restoring old values and removing new ones', async () => {
        const d = deps({ Month: 11 });
        await planDrop(7, { Month: 12, Year: 2026 }, 'December 2026', d);
        d.undo();
        await vi.waitFor(() => expect(d.remove).toHaveBeenCalledWith(7, 'Year'));
        expect(d.set).toHaveBeenLastCalledWith(7, { Month: 11 });
    });

    it('reports a missing item without setting anything', async () => {
        const d = deps({});
        d.getItem = vi.fn(async () => { throw new Error('404'); });
        await planDrop(7, { Date: '2026-12-02' }, 'x', d);
        expect(d.set).not.toHaveBeenCalled();
        expect(d.error).toHaveBeenCalled();
    });
});

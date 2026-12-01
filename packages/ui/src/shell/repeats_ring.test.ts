import { describe, expect, it } from 'vitest';
import { createRepeatsRing, drawRepeatsRing, repeatsProgress } from './repeats_ring';

describe('repeats ring', () => {
    it('counts completed Repeats', () => {
        expect(repeatsProgress([{ Status: 'Complete' }, { Status: 'Skip' }, { Status: 'Complete' }] as never)).toEqual({ done: 2, total: 3 });
    });

    it('draws the share done as the arc', () => {
        const { arc } = createRepeatsRing();
        drawRepeatsRing(arc, { done: 1, total: 4 });
        expect(arc.dataset.share).toBe('25');
        expect(arc.style.strokeDasharray.replace(/px/g, '')).toBe('25.13 100.53');
        drawRepeatsRing(arc, { done: 0, total: 0 });
        expect(arc.dataset.share).toBe('0');
    });
});

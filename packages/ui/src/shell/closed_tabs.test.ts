import { describe, expect, it } from 'vitest';
import { ClosedTabs } from './closed_tabs';

describe('ClosedTabs', () => {
    it('reopens newest first and forgets past its limit', () => {
        const closed = new ClosedTabs(2);
        closed.push('/a');
        closed.push('/b');
        closed.push('/c');
        expect(closed.size).toBe(2);
        expect(closed.pop()).toBe('/c');
        expect(closed.pop()).toBe('/b');
        expect(closed.pop()).toBeUndefined();
    });
});

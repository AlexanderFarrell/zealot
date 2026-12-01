import { describe, expect, it } from 'vitest';
import type { SyncStatus } from '@zealot/api/src/sync';
import { countText, plural, syncLabel, syncTitle } from './status_bar';

describe('countText', () => {
    it('counts words, not markup', () => {
        expect(countText('# Goal\n\n- one *two* [[Three Four]]').words).toBe(5);
    });

    it('counts lines as the editor shows them, blank ones included', () => {
        expect(countText('')).toEqual({ words: 0, lines: 0 });
        expect(countText('a\n\nb').lines).toBe(3);
        expect(countText('a\nb\n').lines).toBe(2);
    });
});

describe('plural', () => {
    it('picks the form', () => {
        expect(plural(1, 'word')).toBe('1 word');
        expect(plural(1200, 'line')).toBe(`${(1200).toLocaleString()} lines`);
    });
});

describe('syncLabel', () => {
    const base = { role: 'replica', configured: true, hub_url: 'https://hub', last_run: 1000, last_ok: 1000, last_error: null, last_report: null, ids_left: 5 } as SyncStatus;

    it('says nothing without a hub', () => {
        expect(syncLabel({ ...base, hub_url: null })).toBeNull();
        expect(syncLabel(null)).toBeNull();
    });

    it('reports failure, pending changes and age', () => {
        expect(syncLabel({ ...base, last_run: 2000, last_error: 'offline' })).toBe('Sync failed');
        expect(syncLabel({ ...base, pending: 3 })).toBe('3 changes to sync');
        expect(syncLabel(base, 1000 + 5 * 60_000)).toBe('Synced 5 min ago');
        expect(syncLabel(base, 1000 + 10_000)).toBe('Synced just now');
    });

    it('says when sync is paused, with what waits', () => {
        expect(syncLabel({ ...base, paused: true })).toBe('Sync paused');
        expect(syncLabel({ ...base, paused: true, pending: 2 })).toBe('Sync paused · 2 changes to sync');
        expect(syncLabel({ ...base, paused: true, last_run: 2000, last_error: 'offline' })).toBe('Sync paused');
    });

    it('tells what a click does', () => {
        expect(syncTitle(base)).toBe('Click to pause sync');
        expect(syncTitle({ ...base, paused: true })).toBe('Click to resume sync');
        expect(syncTitle({ ...base, hub_url: null })).toBe('');
    });
});

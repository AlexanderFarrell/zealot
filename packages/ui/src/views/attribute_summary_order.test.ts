import { describe, expect, it } from 'vitest';
import { sortSummaryChips, webAddress } from './attribute_editor';

const chip = (key: string, label: string, href: string | null = null) => ({ key, href, label });

describe('sortSummaryChips', () => {
    it('puts Parent first, then links in attribute order, then the rest shortest first', () => {
        const sorted = sortSummaryChips([
            chip('Description', 'Description: a long description of the work'),
            chip('PR', 'PR ↗ github.com', 'https://github.com/a/b/pull/1'),
            chip('Priority', 'Priority: 3'),
            chip('Parent', 'Parent: 11'),
            chip('Link', 'Link ↗ example.com', 'https://example.com/'),
        ]);
        expect(sorted.map((c) => c.key)).toEqual(['Parent', 'PR', 'Link', 'Priority', 'Description']);
    });
});

describe('webAddress', () => {
    it('accepts one whole http(s) address and nothing else', () => {
        expect(webAddress('https://github.com/a/b')).toBe('https://github.com/a/b');
        expect(webAddress('  http://example.com/x?y=1 ')).toBe('http://example.com/x?y=1');
        expect(webAddress('-')).toBeNull();
        expect(webAddress('see https://example.com')).toBeNull();
        expect(webAddress('example.com')).toBeNull();
        expect(webAddress(['https://example.com'])).toBeNull();
        expect(webAddress(7)).toBeNull();
    });
});

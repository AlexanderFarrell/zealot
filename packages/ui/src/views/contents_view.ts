/**
 * Contents (Z285): an item's headings as an indented jump list. Tapping one
 * scrolls the content to it, and the heading of the section on screen is
 * marked while scrolling. Named Contents, not Outline, because ZealotScript
 * already has an `:::outline` block.
 */
export class ContentsView extends HTMLElement {
    private source: HTMLElement | null = null;
    private observer: MutationObserver | null = null;
    private headings: HTMLElement[] = [];
    private frame = 0;
    private readonly onScroll = (): void => {
        if (this.frame) return;
        this.frame = requestAnimationFrame(() => {
            this.frame = 0;
            this.markCurrent();
        });
    };

    /** `source` is the element the item's content renders into. */
    init(source: HTMLElement): this {
        this.source = source;
        return this;
    }

    connectedCallback(): void {
        this.className = 'contents-view';
        this.refresh();
        if (this.source) {
            // Headings change as the item is edited; rebuild after the edit settles.
            let timer = 0;
            this.observer = new MutationObserver(() => {
                window.clearTimeout(timer);
                timer = window.setTimeout(() => this.refresh(), 300);
            });
            this.observer.observe(this.source, { childList: true, subtree: true, characterData: true });
        }
        // Capture: whichever element scrolls (the document, or a pane), we hear it.
        document.addEventListener('scroll', this.onScroll, { capture: true, passive: true });
    }

    disconnectedCallback(): void {
        this.observer?.disconnect();
        this.observer = null;
        document.removeEventListener('scroll', this.onScroll, { capture: true });
        if (this.frame) cancelAnimationFrame(this.frame);
        this.frame = 0;
    }

    /** Rebuilds the list from the headings now in the content. */
    refresh(): void {
        this.headings = this.source
            ? Array.from(this.source.querySelectorAll<HTMLElement>('h1, h2, h3, h4, h5, h6'))
                .filter((h) => (h.textContent ?? '').trim() !== '')
            : [];
        this.innerHTML = '';
        if (this.headings.length === 0) {
            const empty = document.createElement('p');
            empty.className = 'contents-empty';
            empty.textContent = 'No headings.';
            this.appendChild(empty);
            return;
        }
        const top = Math.min(...this.headings.map((h) => Number(h.tagName[1])));
        const list = document.createElement('nav');
        list.setAttribute('aria-label', 'Contents');
        this.headings.forEach((heading, index) => {
            const link = document.createElement('button');
            link.type = 'button';
            link.className = 'contents-link';
            link.dataset.index = String(index);
            link.style.setProperty('--depth', String(Number(heading.tagName[1]) - top));
            link.textContent = heading.textContent!.trim();
            link.addEventListener('click', () => heading.scrollIntoView({ behavior: 'smooth', block: 'start' }));
            list.appendChild(link);
        });
        this.appendChild(list);
        this.markCurrent();
    }

    /** Marks the last heading above the top fifth of the screen. */
    private markCurrent(): void {
        const line = window.innerHeight * 0.2;
        let current = 0;
        this.headings.forEach((heading, index) => {
            if (heading.getBoundingClientRect().top <= line) current = index;
        });
        for (const link of this.querySelectorAll<HTMLElement>('.contents-link')) {
            link.classList.toggle('contents-link--current', link.dataset.index === String(current));
        }
    }
}

customElements.define('contents-view', ContentsView);

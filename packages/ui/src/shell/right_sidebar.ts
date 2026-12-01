import { MobilePaneState, getLayout, type RightSidebarHost, type SideViewMeta } from '@websoil/engine';

/** Distance from the right edge, in pixels, where a swipe opens the sheet. */
const EDGE_ZONE = 24;
/** How far a swipe must travel, in pixels, to open or close the sheet. */
const SWIPE_DISTANCE = 50;

/** True when the side pane is a sheet over the content: a tablet held in portrait (Z285). */
function isSheet(): boolean {
    return getLayout() === 'tablet' && window.innerHeight > window.innerWidth;
}

export class RightSidebar extends HTMLElement implements RightSidebarHost {
    private swipeStart: { x: number; y: number; fromEdge: boolean } | null = null;

    private readonly onClickOutside = (event: MouseEvent): void => {
        if (!isSheet() || MobilePaneState.getPane() !== 'side' || !MobilePaneState.getSide()) return;
        if (event.composedPath().includes(this)) return;
        // The scrim covers the page, so this tap was meant to close the sheet, not to press what's under it.
        event.preventDefault();
        event.stopPropagation();
        MobilePaneState.setPane('content');
    };

    private readonly onKeyDown = (event: KeyboardEvent): void => {
        if (event.key !== 'Escape' || !isSheet() || MobilePaneState.getPane() !== 'side') return;
        MobilePaneState.setPane('content');
    };

    private readonly onTouchStart = (event: TouchEvent): void => {
        const touch = event.touches[0];
        if (!touch || event.touches.length > 1 || !isSheet() || !MobilePaneState.getSide()) {
            this.swipeStart = null;
            return;
        }
        const open = MobilePaneState.getPane() === 'side';
        const fromEdge = !open && touch.clientX >= window.innerWidth - EDGE_ZONE;
        const onSheet = open && event.composedPath().includes(this);
        this.swipeStart = fromEdge || onSheet ? { x: touch.clientX, y: touch.clientY, fromEdge } : null;
    };

    private readonly onTouchEnd = (event: TouchEvent): void => {
        const start = this.swipeStart;
        this.swipeStart = null;
        const touch = event.changedTouches[0];
        if (!start || !touch) return;
        const dx = touch.clientX - start.x;
        const dy = Math.abs(touch.clientY - start.y);
        if (dy > Math.abs(dx)) return; // a scroll, not a swipe
        if (start.fromEdge && dx <= -SWIPE_DISTANCE) MobilePaneState.setPane('side');
        else if (!start.fromEdge && dx >= SWIPE_DISTANCE) MobilePaneState.setPane('content');
    };

    connectedCallback(): void {
        document.addEventListener('click', this.onClickOutside, true);
        document.addEventListener('keydown', this.onKeyDown);
        document.addEventListener('touchstart', this.onTouchStart, { passive: true });
        document.addEventListener('touchend', this.onTouchEnd, { passive: true });
    }

    disconnectedCallback(): void {
        document.removeEventListener('click', this.onClickOutside, true);
        document.removeEventListener('keydown', this.onKeyDown);
        document.removeEventListener('touchstart', this.onTouchStart);
        document.removeEventListener('touchend', this.onTouchEnd);
    }

    setContent(el: HTMLElement | null, meta?: SideViewMeta): void {
        this.innerHTML = '';
        if (el) {
            this.appendChild(el);
        }
        MobilePaneState.setSide(el ? { label: meta?.label ?? 'Side', count: meta?.count ?? null } : null);
    }

    setCount(count: number | null): void {
        MobilePaneState.setSideCount(count);
    }
}

customElements.define('right-sidebar', RightSidebar);

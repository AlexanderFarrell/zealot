import { DateTime } from 'luxon';
import { AppPaths, getNavigator, registerDropZone, registerLink, unregisterDropZone, unregisterDropZonesIn, type PlannerView } from '@websoil/engine';
import { icons } from '@zealot/content';
import { createMobilePaneSwitch } from '../shell/mobile_pane_switch';
import type { AttributeKind } from '@zealot/domain/src/attribute';
import type { Item } from '@zealot/domain/src/item';
import { loadAttributeKinds } from '../views/attribute_value_input';
import { buildItemCardList, type ItemCardExtras, type ItemCardGroup } from '../views/item_card_list';
import { buildAddPanel } from '../views/item_table_add_panel';
import { createItem } from '../views/item_table_save';
import type { CreateDraftState, ItemTableCreateRowConfig } from '../views/item_table_types';
import { makeCollapsible } from '../common/collapsible_section';

export interface PlannerHeaderAction {
    iconURL: string;
    label: string;
    onClick: () => void;
    onDrop?: (draggedItemId: number) => void;
    /** App path this action navigates to; gives it New Tab / New Window. */
    path?: () => string;
}

export interface PlannerSectionElements {
    body: HTMLDivElement;
    section: HTMLElement;
}

export function currentDay(): DateTime {
    return DateTime.local().startOf('day');
}

export function currentWeek(): DateTime {
    const today = DateTime.local();
    return DateTime.fromObject({
        weekYear: today.weekYear,
        weekNumber: today.weekNumber,
        weekday: 1,
    }).startOf('day');
}

export function currentMonth(): DateTime {
    return DateTime.local().startOf('month');
}

export function currentYear(): DateTime {
    return DateTime.local().startOf('year');
}

export function formatIsoDate(date: DateTime): string {
    return date.toISODate() ?? date.toFormat('yyyy-MM-dd');
}

export function formatIsoWeek(date: DateTime): string {
    return date.toFormat("kkkk-'W'WW");
}

export function formatMonthCode(date: DateTime): string {
    return date.toFormat('yyyy-MM');
}

export function formatYearCode(date: DateTime): string {
    return date.toFormat('yyyy');
}

/**
 * The click handler and path for a header button that opens a planner. With
 * no date it opens the current period, worked out when used, not when built.
 */
export function plannerLink(view: PlannerView, date?: string): Pick<PlannerHeaderAction, 'onClick' | 'path'> {
    return {
        onClick: () => getNavigator().openPlanner(view, date),
        path: () => AppPaths.planner(view, date ?? currentPeriod(view)),
    };
}

function currentPeriod(view: PlannerView): string {
    const now = currentDay();
    switch (view) {
        case 'daily': return formatIsoDate(now);
        case 'weekly': return formatIsoWeek(now);
        case 'monthly': return formatMonthCode(now);
        case 'annual': return formatYearCode(now);
    }
}

export function parseIsoDate(value: string): DateTime | null {
    const parsed = DateTime.fromFormat(value, 'yyyy-MM-dd');
    return parsed.isValid ? parsed.startOf('day') : null;
}

export function parseIsoWeek(value: string): DateTime | null {
    const match = /^(?<year>\d{4})-W(?<week>\d{2})$/.exec(value);
    if (!match?.groups) {
        return null;
    }

    const parsed = DateTime.fromObject({
        weekYear: Number(match.groups.year),
        weekNumber: Number(match.groups.week),
        weekday: 1,
    });
    return parsed.isValid ? parsed.startOf('day') : null;
}

export function parseMonthCode(value: string): DateTime | null {
    const parsed = DateTime.fromFormat(value, 'yyyy-MM');
    return parsed.isValid ? parsed.startOf('month') : null;
}

export function parseYearCode(value: string): DateTime | null {
    if (!/^\d{4}$/.test(value)) {
        return null;
    }

    const parsed = DateTime.fromObject({
        day: 1,
        month: 1,
        year: Number(value),
    });
    return parsed.isValid ? parsed.startOf('year') : null;
}

export function formatDayTitle(date: DateTime): string {
    return date.toFormat('EEEE, d LLLL yyyy');
}

export function formatWeekTitle(date: DateTime): string {
    const start = date.startOf('week');
    const end = start.plus({ days: 6 });
    return `Week ${date.weekNumber} · ${start.toFormat('d LLL')} - ${end.toFormat('d LLL yyyy')}`;
}

export function formatMonthTitle(date: DateTime): string {
    return date.toFormat('LLLL yyyy');
}

export function formatYearTitle(date: DateTime): string {
    return date.toFormat('yyyy');
}

function buildActionButton(action: PlannerHeaderAction, className: string): HTMLButtonElement {
    const button = document.createElement('button');
    button.type = 'button';
    button.className = className;
    button.setAttribute('aria-label', action.label);
    // Chips drop their text when the column is narrow, so the label stays on hover (Z253).
    button.title = action.label;
    button.addEventListener('click', action.onClick);
    if (action.path) registerLink(button, action.path);

    const icon = document.createElement('img');
    icon.alt = '';
    icon.src = action.iconURL;
    button.appendChild(icon);

    const label = document.createElement('span');
    label.textContent = action.label;
    button.appendChild(label);

    if (action.onDrop) {
        const onDrop = action.onDrop;
        registerDropZone({
            element: button,
            onDragOver: (e) => {
                if (e.dataTransfer) e.dataTransfer.dropEffect = 'move';
                button.classList.add('drop-zone--active');
            },
            onDrop: (id) => { onDrop(id); },
            onDragLeave: () => {
                button.classList.remove('drop-zone--active');
            },
        });
    }

    return button;
}

export function createPlannerHeader(
    title: string,
    actions: PlannerHeaderAction[],
    crossLinks?: PlannerHeaderAction[],
): HTMLElement {
    const header = document.createElement('header');
    header.className = 'planner-header mobile-pane-keep';

    const heading = document.createElement('h1');
    heading.className = 'planner-header-title';
    heading.textContent = title;
    // On phones the date title doubles as the Today button (Z239).
    const today = actions.find((action) => action.label === 'Today');
    if (today) heading.addEventListener('click', today.onClick);

    const actionBar = document.createElement('div');
    actionBar.className = 'planner-header-actions';
    actionBar.appendChild(createMobilePaneSwitch('icon'));
    actions.forEach((action) => {
        actionBar.appendChild(buildActionButton(action, 'planner-header-button'));
    });

    if (crossLinks && crossLinks.length > 0) {
        const sep = document.createElement('span');
        sep.className = 'planner-header-sep';
        sep.setAttribute('aria-hidden', 'true');
        actionBar.appendChild(sep);

        crossLinks.forEach((action) => {
            actionBar.appendChild(buildActionButton(action, 'planner-header-link'));
        });
    }

    header.append(heading, actionBar);
    return header;
}

export function createPlannerSection(
    title: string,
    options: { collapsed?: boolean } = {},
): PlannerSectionElements {
    const section = document.createElement('section');
    section.className = 'planner-section';

    const heading = document.createElement('h2');
    heading.textContent = title;
    if (options.collapsed) makeCollapsible(section, heading, title);
    section.appendChild(heading);

    const body = document.createElement('div');
    body.className = 'planner-section-body';
    section.appendChild(body);

    return { body, section };
}

export function createPlannerErrorCard(
    message: string,
    actionLabel: string,
    onAction: () => void,
): HTMLElement {
    const wrapper = document.createElement('section');
    wrapper.className = 'planner-error-card';

    const text = document.createElement('p');
    text.className = 'tool-error';
    text.textContent = message;
    wrapper.appendChild(text);

    const action = document.createElement('button');
    action.type = 'button';
    action.className = 'planner-header-button';
    action.addEventListener('click', onAction);

    const icon = document.createElement('img');
    icon.alt = '';
    icon.src = icons.today;
    action.appendChild(icon);

    const label = document.createElement('span');
    label.textContent = actionLabel;
    action.appendChild(label);

    wrapper.appendChild(action);
    return wrapper;
}

export function renderPlannerMessage(
    container: HTMLElement,
    message: string,
    tone: 'error' | 'muted' = 'muted',
): void {
    container.innerHTML = '';
    const paragraph = document.createElement('p');
    paragraph.className = tone === 'error' ? 'tool-error' : 'tool-muted';
    paragraph.textContent = message;
    container.appendChild(paragraph);
}

/** A labelled group of cards, in the order the caller wants them shown; may be collapsible. */
export type PlannerCardGroup = ItemCardGroup;

/** Lets a screen add items to a mounted card list and redraw it. */
export interface PlannerCardListHandle {
    /** The live list; mutate it and call `refresh`. */
    items: Item[];
    refresh: () => void;
}

export function mountPlannerCardList(
    container: HTMLElement,
    options: {
        createRow?: Pick<ItemTableCreateRowConfig, 'defaultAttributes' | 'submitLabel' | 'enabled'>;
        emptyMessage: string;
        items: Item[];
        /** Groups the cards itself (the daily planner's Mine and Alongside); default groups by Status. */
        groupBy?: (items: Item[]) => PlannerCardGroup[];
        /** Per-card additions such as points chips. */
        extras?: ItemCardExtras;
        /** Called after every redraw, for example to update a score. */
        onChange?: (items: Item[]) => void;
    },
): PlannerCardListHandle {
    container.innerHTML = '';

    const items = [...options.items];
    const { emptyMessage, groupBy, extras, onChange } = options;

    const cardListDiv = document.createElement('div');
    container.appendChild(cardListDiv);

    const refreshCardList = (): void => {
        unregisterDropZonesIn(cardListDiv);
        cardListDiv.innerHTML = '';
        const groups = groupBy?.(items).filter((group) => group.items.length > 0);
        cardListDiv.appendChild(buildItemCardList(items, emptyMessage, {
            grouped: true,
            showParent: true,
            onDrop: refreshCardList,
            ...(groups ? { groups } : {}),
            ...(extras ? { extras } : {}),
        }));
        onChange?.(items);
    };
    const handle: PlannerCardListHandle = { items, refresh: refreshCardList };

    if (!options.createRow) {
        refreshCardList();
        return handle;
    }

    const createRowConfig = options.createRow;
    const defaultAttributes = { ...createRowConfig.defaultAttributes };

    const newDraft = (types: string[] = []): CreateDraftState => ({
        attributes: { ...defaultAttributes },
        title: '',
        types,
    });

    let draft = newDraft();
    let attributeKinds: Record<string, AttributeKind> = {};
    let panelEl: HTMLElement | null = null;

    const rebuildPanel = (startOpen: boolean): void => {
        const fullConfig: ItemTableCreateRowConfig = { ...createRowConfig, enabled: true };
        const nextPanel = buildAddPanel(
            fullConfig,
            draft,
            attributeKinds,
            startOpen,
            onSubmit,
            onReset,
        );
        if (panelEl) {
            panelEl.replaceWith(nextPanel);
        } else {
            container.insertBefore(nextPanel, cardListDiv);
        }
        panelEl = nextPanel;
    };

    const onSubmit = (): void => {
        const title = draft.title.trim();
        if (!title) return;
        void createItem({
            attributes: draft.attributes,
            title,
            types: draft.types,
        }).then((item) => {
            items.push(item);
            refreshCardList();
            // Keep the chosen type so several items can be added in a row.
            draft = newDraft(draft.types.slice());
            rebuildPanel(true);
        });
    };

    const onReset = (): void => {
        draft = newDraft();
    };

    refreshCardList();
    rebuildPanel(false);

    void loadAttributeKinds().then((kinds) => {
        attributeKinds = kinds;
        const isOpen = panelEl !== null && !panelEl.classList.contains('item-table-add-panel--collapsed');
        rebuildPanel(isOpen);
    });

    return handle;
}

export function journalTitleForWeek(date: DateTime): string {
    return `Week ${date.weekNumber} ${date.weekYear}`;
}

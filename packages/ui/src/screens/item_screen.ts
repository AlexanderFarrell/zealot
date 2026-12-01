import { createMobilePaneSwitch } from '../shell/mobile_pane_switch';
import { ACTIVE_ITEM_TEXT_EVENT, clearActiveItem, setActiveItem, AppSettings, BaseElementEmpty, getLayout, LAYOUT_CHANGE_EVENT, Popups, commands, getNavigator, AppPaths, canOpenInNewTab, linkOpenActions, openInNewTab, getRightSidebarHost, registerContextMenu, showContextMenu, unregisterContextMenu, unregisterContextMenuIn, type ContextAction } from '@websoil/engine';
import { ItemAPI } from '@zealot/api/src/item';
import type { Item } from '@zealot/domain/src/item';
import { ConfirmDialog } from '../common/confirm_dialog';
import { HistoryModal } from '../common/history_modal';
import { LoadingSpinner } from '../common/loading_spinner';
import { icons } from '@zealot/content';
import { AttributeEditor } from '../views/attribute_editor';
import { CommentsView } from '../views/comments_view';
import { ContentsView } from '../views/contents_view';
import { SideTabsView } from '../views/side_tabs_view';
import { RepeatsSidebarView } from '../views/repeats_sidebar_view';
import { RepeatAPI } from '@zealot/api/src/repeat';
import { DateTime } from 'luxon';
import { ZealotScriptEditor } from '../zealotscript/zealotscript_editor';
import { consumeStartEditing } from '../zealotscript/view_block_view';
import { buildItemCardList } from '../views/item_card_list';
import { buildAddPanel } from '../views/item_table_add_panel';
import { createItem } from '../views/item_table_save';
import { loadAttributeKinds } from '../views/attribute_value_input';
import type { CreateDraftState } from '../views/item_table_types';
import { AssignTypeModal } from '../common/assign_type_modal';
import { PasteTemplateModal } from '../common/paste_template_modal';
import { createItemTitleIconElement } from '../views/item_title';
import { StatisticsView } from '../views/statistics_view';
import { getItemSaveQueue, type ItemSaveQueue } from './item_save_queue';
import { registerPendingWork, type PendingWork } from '../common/unsaved_changes';
import { makeCollapsible } from '../common/collapsible_section';
import { rememberLastItem } from '../common/start_screen';

const itemApi = new ItemAPI('/api');

let content_visible = true;

const repeatApi = new RepeatAPI('/api');

/** Today's Repeats for the item side pane on tablets, loaded when the tab is first shown (Z285). */
function buildTodayRepeats(): HTMLElement {
    const host = document.createElement('div');
    host.className = 'side-repeats';
    const today = DateTime.local().startOf('day');
    repeatApi.GetForDay(today).then(
        (entries) => host.replaceChildren(new RepeatsSidebarView().init(entries, today)),
        () => { host.textContent = 'Failed to load Repeats.'; },
    );
    return host;
}

const VIEW_MODE_KEY = 'zealot:view-mode';

type ViewMode = 'narrow' | 'reader' | 'wide' | 'full';
const VIEW_MODE_CYCLE: ViewMode[] = ['narrow', 'reader', 'wide', 'full'];

interface ViewModeConfig {
    icon: string;
    title: string;
    cssClass: string;
}

function getViewModeConfig(icons: Record<string, string>): Record<ViewMode, ViewModeConfig> {
    return {
        narrow:  { icon: icons['center']!,   title: 'Narrow View',  cssClass: 'item-screen--narrow'  },
        reader:  { icon: icons['pageview']!,  title: 'Reader View',  cssClass: 'item-screen--reader'  },
        wide:    { icon: icons['monitor']!,   title: 'Wide View',    cssClass: 'item-screen--wide'    },
        full:    { icon: icons['expand']!,    title: 'Full Width',   cssClass: 'item-screen--full'    },
    };
}

function getViewMode(): ViewMode {
    const stored = localStorage.getItem(VIEW_MODE_KEY);
    if (stored === 'narrow' || stored === 'reader' || stored === 'wide' || stored === 'full') return stored;
    return 'full';
}

function applyViewMode(el: HTMLElement, mode: ViewMode, configs: Record<ViewMode, ViewModeConfig>): void {
    localStorage.setItem(VIEW_MODE_KEY, mode);
    for (const cfg of Object.values(configs)) {
        el.classList.remove(cfg.cssClass);
    }
    el.classList.add(configs[mode].cssClass);
}

function nextViewMode(current: ViewMode): ViewMode {
    const idx = VIEW_MODE_CYCLE.indexOf(current);
    return VIEW_MODE_CYCLE[(idx + 1) % VIEW_MODE_CYCLE.length]!;
}

const ITEM_CONTEXT_COMMANDS = [
    'Item: Go to Parent',
    'Item: Copy Link',
    'Item: Open in New Tab',
    'Item: Toggle Content',
    'Item: History',
    'Item: Delete',
    'Item: Copy as Markdown',
    'Item: Download PDF',
    'Item: Download DOCX',
    'Item: Manage Types',
    'Item: Paste Template',
] as const;

export class ItemScreen extends BaseElementEmpty {
    private item: Item | null = null;
    private last_loaded_title: string | null = null;
    private _titleListener: ((title: string) => void) | null = null;
    private _iconListener: ((make: () => HTMLElement | null) => void) | null = null;
    private _sidebarEl: HTMLElement | null = null;
    private _relatedCount: number | null = null;
    private _saveQueue: ItemSaveQueue | null = null;
    private _unregisterPendingWork: (() => void) | null = null;
    private _unsubscribeSettings: (() => void) | null = null;
    private _paneSwitch: HTMLElement | null = null;
    private _paneSwitchRowSlot: Comment | null = null;
    private _paneSwitchTitleSlot: Comment | null = null;
    private _bottomComments: { host: HTMLElement; itemId: number; built: boolean } | null = null;
    private readonly _onLayoutChange = (): void => {
        this.placePaneSwitch();
        this.buildBottomComments();
    };
    private _contentEditor: ZealotScriptEditor | null = null;
    private _titleEditor: HTMLElement | null = null;
    private _saveStatus: HTMLElement | null = null;
    private readonly _onPageHide = (): void => this.closeEditingSession();
    private readonly _onVisibility = (): void => {
        if (document.visibilityState === 'hidden') this.closeEditingSession();
    };

    setTitleListener(fn: (title: string) => void): void {
        this._titleListener = fn;
    }

    /** The item shown, once loaded (desktop tab drags, Z288). */
    get itemId(): number | null {
        return this.item?.ItemID ?? null;
    }

    /** Hears the item's icon, as a maker for each place that shows it (desktop tabs, Z288). */
    setIconListener(fn: (make: () => HTMLElement | null) => void): void {
        this._iconListener = fn;
    }

    onActivated(): void {
        getRightSidebarHost()?.setContent(this._sidebarEl, { label: 'Related', count: this._relatedCount });
        this.publishActiveItem();
    }

    /** Tells the shell (breadcrumb, status bar) which item is on screen (Z288). */
    private publishActiveItem(): void {
        const item = this.item;
        if (!item) {
            clearActiveItem(this);
            return;
        }
        const parents = item.Attributes['Parent'];
        setActiveItem({
            id: item.ItemID,
            title: item.Title,
            parentIds: Array.isArray(parents) ? parents.filter((p): p is number => typeof p === 'number') : [],
            text: () => item.Content,
        }, this);
    }

    async render() {
        // Called by BaseElementEmpty.connectedCallback — nothing to do until
        // loadItem / loadItemById is called.
    }

    loadItem(title: string): void {
        this.last_loaded_title = title;
        void this.fetchAndRender(() => itemApi.GetByTitle(title));
    }

    loadItemById(id: number): void {
        this.last_loaded_title = null;
        void this.fetchAndRender(() => itemApi.GetById(id));
    }

    /**
     * End this item's editing session on the server once pending saves land,
     * so the next edit starts a new revision. Called when the editor switches
     * item, closes, or the page is hidden or unloaded.
     */
    private closeEditingSession(): void {
        const item = this.item;
        if (item == null) return;
        const queue = this._saveQueue;
        if (queue?.dirty) {
            void queue.flush().finally(() => itemApi.CloseSession(item.ItemID));
        } else {
            itemApi.CloseSession(item.ItemID);
        }
    }

    connectedCallback(): void {
        super.connectedCallback();
        window.addEventListener('pagehide', this._onPageHide);
        window.addEventListener(LAYOUT_CHANGE_EVENT, this._onLayoutChange);
        document.addEventListener('visibilitychange', this._onVisibility);
    }

    disconnectedCallback(): void {
        this.closeEditingSession();
        window.removeEventListener('pagehide', this._onPageHide);
        window.removeEventListener(LAYOUT_CHANGE_EVENT, this._onLayoutChange);
        document.removeEventListener('visibilitychange', this._onVisibility);
        this._unsubscribeSettings?.();
        this._unsubscribeSettings = null;
        this._unregisterPendingWork?.();
        this._unregisterPendingWork = null;
        getRightSidebarHost()?.setContent(null);
        clearActiveItem(this);
        unregisterContextMenu(this);
        for (const name of ITEM_CONTEXT_COMMANDS) {
            commands.runner.Commands.delete(name);
        }
    }

    private async fetchAndRender(fetch: () => Promise<Item>): Promise<void> {
        this.closeEditingSession();
        unregisterContextMenu(this);
        this._sidebarEl = null;
        this._relatedCount = null;
        getRightSidebarHost()?.setContent(null);
        clearActiveItem(this);
        this.innerHTML = '';
        this.appendChild(new LoadingSpinner());

        try {
            this.item = await fetch();
        } catch {
            this.item = null;
        }

        this.innerHTML = '';

        if (this.item == null) {
            this.renderNotFound();
            return;
        }

        this.renderItem();
        this.publishActiveItem();
    }

    /** Flush queued user edits without reserializing untouched editor content. */
    private async changeArchive(item: Item, subtree: boolean): Promise<void> {
        const archived = !item.Archived;
        const action = archived ? 'Archive' : 'Unarchive';
        const message = subtree
            ? `${action} "${item.Title}" and all descendants? This changes their archive flag only; all history stays intact.`
            : `${action} "${item.Title}"? All history stays intact and this can be reversed.`;
        if (!await ConfirmDialog.show(message)) return;
        try {
            if (this._saveQueue?.dirty && !await this._saveQueue.flush()) return;
            const result = await itemApi.SetArchived(item.ItemID, archived, subtree);
            Popups.add(`${archived ? 'Archived' : 'Unarchived'} ${result.item_ids.length} item(s)`);
            this.loadItemById(item.ItemID);
        } catch (e) {
            Popups.add_error((e as Error).message ?? 'Could not change archive state.');
        }
    }

    private renderNotFound(): void {
        const msg = document.createElement('p');
        msg.textContent = "That item doesn't exist.";
        this.appendChild(msg);

        if (this.last_loaded_title) {
            const btn = document.createElement('button');
            btn.textContent = 'Create it?';
            btn.addEventListener('click', async () => {
                try {
                    await itemApi.Add({ title: this.last_loaded_title!, content: '' });
                    this.loadItem(this.last_loaded_title!);
                } catch (e) {
                    Popups.add_error((e as Error).message ?? 'Failed to create item.');
                }
            });
            this.appendChild(btn);
            btn.focus();
        }
    }

    private renderItem(): void {
        const item = this.item!;
        this._unregisterPendingWork?.();
        this._saveQueue = getItemSaveQueue(item.ItemID);
        this._unregisterPendingWork = registerPendingWork(this.pendingWork(item));
        // Home is what the start screen falls back to, so it is never the "last item".
        if (window.location.pathname !== '/') rememberLastItem(item.ItemID);
        // Apply persisted view mode
        const viewConfigs = getViewModeConfig(icons);
        applyViewMode(this, getViewMode(), viewConfigs);

        // Item actions: the button row or the title's "…" menu (item.scss shows one of them)
        this._unsubscribeSettings?.();
        this.dataset['actions'] = AppSettings.get().item_actions;
        this._unsubscribeSettings = AppSettings.subscribe((settings) => {
            this.dataset['actions'] = settings.item_actions;
        });

        // Types
        const typesDiv = document.createElement('div');
        typesDiv.className = 'item-types';

        // Attributes
        const attrsSection = document.createElement('section');
        attrsSection.className = 'item-attributes';

        const titleRow = document.createElement('div');
        titleRow.className = 'item-title-row mobile-pane-keep';
        const iconEl = document.createElement('span');
        iconEl.className = 'item-title-icon';
        iconEl.draggable = true;
        iconEl.addEventListener('dragstart', (event) => {
            if (iconEl.hidden) {
                event.preventDefault();
                return;
            }
            event.dataTransfer?.setData('text/plain', String(item.ItemID));
            if (event.dataTransfer) event.dataTransfer.effectAllowed = 'move';
        });
        const renderTitleIcon = () => {
            const icon = createItemTitleIconElement(item, { className: 'item-screen-title-icon' });
            iconEl.replaceChildren(...(icon ? [icon] : []));
            iconEl.hidden = !icon;
            this._iconListener?.(() => createItemTitleIconElement(item));
        };

        const onTypesDone = () => {
            this.renderTypes(item, typesDiv, onTypesDone);
            this.renderAttributes(item, attrsSection, renderTitleIcon);
        };

        const itemActions = (): ContextAction[] => [
            { label: 'Copy Link', onClick: () => {
                void navigator.clipboard.writeText(window.location.href);
                Popups.add('Link copied');
            }},
            { label: 'Toggle Content', onClick: () => {
                content_visible = !content_visible;
                const section = this.querySelector('.item-content') as HTMLElement | null;
                if (section) section.style.display = content_visible ? 'block' : 'none';
            }},
            // This item's own path, not the window's: a popout or background tab has its own.
            ...linkOpenActions(AppPaths.itemId(item.ItemID)),
            { label: 'Copy as Markdown', onClick: () => {
                void navigator.clipboard.writeText(this.buildMarkdown(item));
                Popups.add('Copied as Markdown');
            }},
            { label: 'Download as PDF', onClick: () => { window.location.href = itemApi.ExportPdfUrl(item.ItemID); } },
            { label: 'Download as DOCX', onClick: () => { window.location.href = itemApi.ExportDocxUrl(item.ItemID); } },
            { separator: true },
            ...this.desktopOnlyActions(item, viewConfigs),
            { label: 'Manage Types', onClick: () => AssignTypeModal.show(item, () => onTypesDone()) },
            { label: 'Paste Template', onClick: () => {
                PasteTemplateModal.show((templateContent) => {
                    this.pasteTemplate(item, templateContent);
                });
            }},
            { label: 'History', onClick: () => this.openHistory(item) },
            { separator: true },
            { label: item.Archived ? 'Unarchive Item' : 'Archive Item', onClick: () => { void this.changeArchive(item, false); } },
            { label: item.Archived ? 'Unarchive Subtree' : 'Archive Subtree', onClick: () => { void this.changeArchive(item, true); } },
            { label: 'Delete Item', danger: true, onClick: () => {
                void (async () => {
                    const confirmed = await ConfirmDialog.show('Delete this item? It is hidden, not erased: Settings → History can bring it back.');
                    if (!confirmed) return;
                    await itemApi.Delete(item.ItemID);
                    Popups.add(`Removed ${item.Title}`);
                    const parentId = this.getParentItemId(item);
                    if (parentId != null) {
                        getNavigator().openItemById(parentId);
                    } else {
                        getNavigator().openHome();
                    }
                })();
            }},
        ];
        registerContextMenu(this, itemActions);

        if (item.Archived) {
            const banner = document.createElement('p');
            banner.className = 'item-archive-banner';
            banner.textContent = 'Archived — hidden from default lists. All item history is preserved.';
            this.appendChild(banner);
        }

        // Action buttons
        this.appendChild(this.buildActions(item, () => onTypesDone(), itemActions));

        // Icon + Title row
        renderTitleIcon();
        titleRow.appendChild(iconEl);

        // Title
        const title = document.createElement('h1');
        title.contentEditable = 'true';
        title.innerText = item.Title;
        title.addEventListener('blur', () => {
            this.syncPendingItemValues(item);
            void this._saveQueue?.flush().then((saved) => {
                if (!saved || this.last_loaded_title == null) return;
                window.history.replaceState(null, '', `/item/${encodeURIComponent(item.Title)}`);
                this.last_loaded_title = item.Title;
            });
        });
        this._titleEditor = title;
        titleRow.appendChild(title);
        // Tablets put the Content/Related switch here, where no setting hides it (Z285).
        this._paneSwitchTitleSlot = document.createComment('pane switch on tablets');
        titleRow.appendChild(this._paneSwitchTitleSlot);
        titleRow.appendChild(this.buildTitleMenuButton(itemActions));
        this.appendChild(titleRow);
        this.placePaneSwitch();

        this.appendChild(typesDiv);
        this.appendChild(attrsSection);
        this.renderTypes(item, typesDiv, onTypesDone);
        this.renderAttributes(item, attrsSection, renderTitleIcon);

        // Content
        const contentSection = document.createElement('section');
        contentSection.className = 'item-content';
        contentSection.style.display = content_visible ? 'block' : 'none';
        this.appendChild(contentSection);
        this.renderContent(item, contentSection);

        // Children + Related collections — rendered into the right sidebar
        const collectionsEl = document.createElement('section');
        collectionsEl.className = 'item-collections';
        // Tablet and desktop add Repeats, Comments and Contents beside Related (Z285, Z288).
        const sideTabs = new SideTabsView().init([
            { id: 'related', label: 'Related', build: () => collectionsEl },
            // Desktop has today's Repeats in the top bar's ring instead (Z288).
            { id: 'repeats', label: 'Repeats', build: () => buildTodayRepeats(), layouts: ['tablet', 'phone'] },
            { id: 'comments', label: 'Comments', build: () => new CommentsView().init({ scope: { kind: 'item', itemId: item.ItemID } }) },
            { id: 'contents', label: 'Headings', build: () => new ContentsView().init(contentSection) },
        ]);
        this._sidebarEl = sideTabs;
        this._titleListener?.(item.Title);
        getRightSidebarHost()?.setContent(sideTabs, { label: 'Related' });
        void this.renderCollections(item, collectionsEl);

        if (item.Types.some(typeRef => typeRef.Name === 'Statistic')) {
            const statisticsSection = this.buildCollectionSection('Statistics');
            statisticsSection.content.appendChild(new StatisticsView().init(item));
            this.appendChild(statisticsSection.section);
        }

        const commentsSection = this.buildCollectionSection('Comments', { collapsed: true });
        // Tablet and desktop show comments in the side pane instead (item.scss), so the
        // list here is built only on the phone layout, once, and not loaded twice (Z288).
        commentsSection.section.classList.add('item-comments-section');
        this._bottomComments = { host: commentsSection.content, itemId: item.ItemID, built: false };
        this.buildBottomComments();
        this.appendChild(commentsSection.section);

        this.registerItemContextCommands(item, onTypesDone);
    }

    private registerItemContextCommands(item: Item, onTypesDone: () => void): void {
        const goToParent = () => {
            const parentId = this.getParentItemId(item);
            if (parentId != null) getNavigator().openItemById(parentId);
            else getNavigator().openHome();
        };
        commands.runner.register('Item: Go to Parent', [], goToParent);
        commands.runner.register('Item: Copy Link', [], () => {
            void navigator.clipboard.writeText(window.location.href);
            Popups.add('Link copied');
        });
        if (canOpenInNewTab()) {
            commands.runner.register('Item: Open in New Tab', [], () => openInNewTab(AppPaths.itemId(item.ItemID)));
        }
        commands.runner.register('Item: Toggle Content', [], () => {
            content_visible = !content_visible;
            const section = this.querySelector('.item-content') as HTMLElement | null;
            if (section) section.style.display = content_visible ? 'block' : 'none';
        });
        commands.runner.register('Item: History', [], () => this.openHistory(item));
        commands.runner.register('Item: Delete', [], () => {
            void (async () => {
                const confirmed = await ConfirmDialog.show('Delete this item? It is hidden, not erased: Settings → History can bring it back.');
                if (!confirmed) return;
                await itemApi.Delete(item.ItemID);
                Popups.add(`Removed ${item.Title}`);
                const parentId = this.getParentItemId(item);
                if (parentId != null) getNavigator().openItemById(parentId);
                else getNavigator().openHome();
            })();
        });
        commands.runner.register('Item: Copy as Markdown', [], () => {
            void navigator.clipboard.writeText(this.buildMarkdown(item));
            Popups.add('Copied as Markdown');
        });
        commands.runner.register('Item: Download PDF', [], () => { window.location.href = itemApi.ExportPdfUrl(item.ItemID); });
        commands.runner.register('Item: Download DOCX', [], () => { window.location.href = itemApi.ExportDocxUrl(item.ItemID); });
        commands.runner.register('Item: Manage Types', [], () => AssignTypeModal.show(item, onTypesDone));
        commands.runner.register('Item: Paste Template', [], () => {
            PasteTemplateModal.show((templateContent) => {
                this.pasteTemplate(item, templateContent);
            });
        });
    }

    /** The item's history; a restore reloads the item. */
    private openHistory(item: Item): void {
        HistoryModal.show(item.ItemID, item.Title, () => {
            void this.fetchAndRender(() => itemApi.GetById(item.ItemID));
        });
    }

    private buildActions(item: Item, onManageTypes: () => void, itemActions: () => ContextAction[]): HTMLElement {
        const row = document.createElement('div');
        row.className = 'button_row row gap mobile-pane-keep';

        // Secondary actions collapse into the "More" menu on phones.
        const makeBtn = (iconUrl: string, label: string, onClick: () => void, secondary = false): HTMLButtonElement => {
            const btn = document.createElement('button');
            btn.type = 'button';
            btn.title = label;
            btn.className = secondary ? 'item-action-btn item-action-btn--secondary' : 'item-action-btn';
            const img = document.createElement('img');
            img.src = iconUrl;
            img.alt = label;
            btn.appendChild(img);
            btn.addEventListener('click', onClick);
            return btn;
        };

        row.appendChild(makeBtn(icons.up, 'To Parent', () => {
            const parentId = this.getParentItemId(item);
            if (parentId != null) {
                getNavigator().openItemById(parentId);
            } else {
                getNavigator().openHome();
            }
        }));

        row.appendChild(makeBtn(icons.link, 'Copy Link', () => {
            void navigator.clipboard.writeText(window.location.href);
            Popups.add('Link copied');
        }, true));

        if (canOpenInNewTab()) {
            row.appendChild(makeBtn(icons.expand, 'Open in New Tab', () => {
                openInNewTab(AppPaths.itemId(item.ItemID));
            }, true));
        }

        row.appendChild(makeBtn(icons.edit, 'Toggle Content', () => {
            content_visible = !content_visible;
            const section = this.querySelector('.item-content') as HTMLElement | null;
            if (section) section.style.display = content_visible ? 'block' : 'none';
        }, true));

        for (const subtree of [false, true]) {
            const button = document.createElement('button');
            button.type = 'button';
            button.className = 'item-action-btn item-action-btn--secondary';
            const label = `${item.Archived ? 'Unarchive' : 'Archive'} ${subtree ? 'Subtree' : 'Item'}`;
            button.title = label;
            button.textContent = label;
            button.addEventListener('click', () => { void this.changeArchive(item, subtree); });
            row.appendChild(button);
        }

        row.appendChild(makeBtn(icons.history, 'History', () => this.openHistory(item), true));

        row.appendChild(makeBtn(icons.delete, 'Delete Item', () => {
            void (async () => {
                const confirmed = await ConfirmDialog.show('Delete this item? It is hidden, not erased: Settings → History can bring it back.');
                if (!confirmed) return;
                await itemApi.Delete(item.ItemID);
                Popups.add(`Removed ${item.Title}`);
                const parentId = this.getParentItemId(item);
                if (parentId != null) {
                    getNavigator().openItemById(parentId);
                } else {
                    getNavigator().openHome();
                }
            })();
        }, true));

        row.appendChild(this.buildDownloadBtn(item));

        row.appendChild(makeBtn(icons.tag, 'Manage types', () => {
            AssignTypeModal.show(item, onManageTypes);
        }, true));

        row.appendChild(makeBtn(icons.postAdd, 'Paste Template', () => {
            PasteTemplateModal.show((templateContent) => {
                this.pasteTemplate(item, templateContent);
            });
        }, true));

        row.appendChild(makeBtn(icons.schedule, 'Time Blocks', () => {
            getNavigator().openTimeBlocksForItem(item.ItemID);
        }));

        const viewConfigs = getViewModeConfig(icons);
        const viewBtnImg = document.createElement('img');
        const updateViewBtn = (mode: ViewMode) => {
            const cfg = viewConfigs[mode];
            viewBtnImg.src = cfg.icon;
            viewBtnImg.alt = cfg.title;
            viewBtn.title = cfg.title;
        };
        const viewBtn = document.createElement('button');
        viewBtn.type = 'button';
        viewBtn.className = 'item-action-btn item-action-btn--view-toggle';
        viewBtn.appendChild(viewBtnImg);
        updateViewBtn(getViewMode());
        viewBtn.addEventListener('click', () => {
            const next = nextViewMode(getViewMode());
            applyViewMode(this, next, viewConfigs);
            updateViewBtn(next);
        });
        viewBtn.addEventListener('zealot:view-mode', () => updateViewBtn(getViewMode()));
        row.appendChild(viewBtn);

        // One switch for the screen: it sits here on phones and moves to the title row on tablets.
        this._paneSwitch = createMobilePaneSwitch();
        this._paneSwitchRowSlot = document.createComment('pane switch on phones');
        row.appendChild(this._paneSwitchRowSlot);

        const moreBtn = makeBtn(icons.more, 'More', () => {
            const rect = moreBtn.getBoundingClientRect();
            showContextMenu(itemActions(), rect.left, rect.bottom + 4);
        });
        moreBtn.classList.add('item-action-btn--more');
        row.appendChild(moreBtn);

        return row;
    }

    /**
     * Puts the Content/Related switch in the title row on tablets, where the
     * item actions setting can't hide it, and in the button row elsewhere (Z285).
     */
    private placePaneSwitch(): void {
        const paneSwitch = this._paneSwitch;
        const slot = getLayout() === 'tablet' ? this._paneSwitchTitleSlot : this._paneSwitchRowSlot;
        if (!paneSwitch || !slot?.parentNode) return;
        slot.after(paneSwitch);
        paneSwitch.classList.toggle('item-title-pane-switch', slot === this._paneSwitchTitleSlot);
    }

    /** Time Blocks and the view toggle, which the phone layout leaves out of its menu. */
    private desktopOnlyActions(item: Item, viewConfigs: Record<ViewMode, ViewModeConfig>): ContextAction[] {
        // The phone layout in item.scss ignores the item actions setting.
        if (getLayout() === 'phone') return [];
        const next = nextViewMode(getViewMode());
        return [
            { label: 'Time Blocks', onClick: () => getNavigator().openTimeBlocksForItem(item.ItemID) },
            { label: `Switch to ${viewConfigs[next].title}`, onClick: () => {
                applyViewMode(this, next, viewConfigs);
                this.querySelector('.item-action-btn--view-toggle')?.dispatchEvent(new Event('zealot:view-mode'));
            }},
        ];
    }

    /** The "…" after the title; item.scss shows it on desktop in Menu mode. */
    private buildTitleMenuButton(itemActions: () => ContextAction[]): HTMLButtonElement {
        const btn = document.createElement('button');
        btn.type = 'button';
        btn.title = 'More';
        btn.className = 'item-action-btn item-title-more';
        const img = document.createElement('img');
        img.src = icons.more;
        img.alt = 'More';
        btn.appendChild(img);
        btn.addEventListener('click', () => {
            const rect = btn.getBoundingClientRect();
            showContextMenu(itemActions(), rect.left, rect.bottom + 4);
        });
        return btn;
    }

    private buildDownloadBtn(item: Item): HTMLElement {
        const wrapper = document.createElement('div');
        wrapper.className = 'item-action-btn--secondary';
        wrapper.style.cssText = 'position: relative; display: inline-block;';

        const btn = document.createElement('button');
        btn.type = 'button';
        btn.title = 'Download / Export';
        btn.className = 'item-action-btn';
        const img = document.createElement('img');
        img.src = icons.download;
        img.alt = 'Download';
        btn.appendChild(img);

        const menu = document.createElement('div');
        menu.style.cssText = [
            'display: none',
            'position: absolute',
            'top: calc(100% + 4px)',
            'left: 0',
            'background: var(--panel-0, var(--bg-2))',
            'border: 1px solid var(--border-0, var(--border-1))',
            'border-radius: 4px',
            'box-shadow: 0 2px 8px rgba(0,0,0,.2)',
            'min-width: 170px',
            'z-index: 200',
        ].join(';');

        menu.appendChild(this.makeMenuItem('Copy Markdown', () => {
            const md = this.buildMarkdown(item);
            void navigator.clipboard.writeText(md);
            Popups.add('Copied as Markdown');
            menu.style.display = 'none';
        }));

        menu.appendChild(this.makeMenuItem('Download as PDF', () => {
            window.location.href = itemApi.ExportPdfUrl(item.ItemID);
            menu.style.display = 'none';
        }));

        menu.appendChild(this.makeMenuItem('Download as DOCX', () => {
            window.location.href = itemApi.ExportDocxUrl(item.ItemID);
            menu.style.display = 'none';
        }));

        wrapper.appendChild(btn);
        wrapper.appendChild(menu);

        btn.addEventListener('click', (e) => {
            e.stopPropagation();
            menu.style.display = menu.style.display === 'none' ? 'block' : 'none';
        });

        document.addEventListener('click', () => {
            menu.style.display = 'none';
        }, { capture: false });

        return wrapper;
    }

    private makeMenuItem(label: string, onClick: () => void): HTMLButtonElement {
        const btn = document.createElement('button');
        btn.type = 'button';
        btn.textContent = label;
        btn.style.cssText = [
            'display: block',
            'width: 100%',
            'text-align: left',
            'padding: 6px 12px',
            'background: none',
            'border: none',
            'cursor: pointer',
            'font-size: 0.9em',
            'white-space: nowrap',
            'color: inherit',
        ].join(';');
        btn.addEventListener('click', (e) => {
            e.stopPropagation();
            onClick();
        });
        return btn;
    }

    private buildMarkdown(item: Item): string {
        const lines: string[] = [];
        lines.push(`# ${item.Title}`, '');

        const attrs = Object.entries(item.Attributes);
        if (attrs.length > 0) {
            for (const [k, v] of attrs) {
                lines.push(`**${k}**: ${String(v)}`);
            }
            lines.push('');
        }

        lines.push(item.Content);
        return lines.join('\n');
    }

    private renderTypes(item: Item, container: HTMLElement, _onDone: () => void): void {
        unregisterContextMenuIn(container);
        container.innerHTML = '';

        item.Types.forEach((typeRef) => {
            const badge = document.createElement('span');
            badge.className = 'tool-badge';
            badge.textContent = typeRef.Name;
            badge.style.cursor = 'pointer';
            badge.addEventListener('click', () => {
                getNavigator().openType(typeRef.Name);
            });
            registerContextMenu(badge, () => [
                { label: 'Open Type Screen', onClick: () => getNavigator().openType(typeRef.Name) },
                { separator: true },
                { label: 'Remove from Item', danger: true, onClick: () => {
                    void (async () => {
                        await itemApi.UnassignType(item.ItemID, typeRef.Name);
                        Popups.add(`Removed type "${typeRef.Name}"`);
                        _onDone();
                    })();
                }},
            ]);
            container.appendChild(badge);
        });
    }

    private renderAttributes(item: Item, container: HTMLElement, onIconChange?: () => void): void {
        container.innerHTML = '';
        const editor = new AttributeEditor();
        editor.onIconChange = onIconChange ?? null;
        editor.onAttributeChange = (key) => {
            if (key === 'Parent' && this.item === item) this.publishActiveItem();
        };
        container.appendChild(editor);
        editor.init(item);
    }

    private renderContent(item: Item, container: HTMLElement): void {
        const editor = document.createElement('zealotscript-editor') as ZealotScriptEditor;
        this._contentEditor = editor;
        editor.scrollRoom = true;
        if (item.Types.some((t) => t.Name === 'Saved View')) {
            editor.savedView = {
                viewId: item.ItemID,
                title: item.DisplayTitle,
                startEditing: consumeStartEditing(item.ItemID),
            };
        }
        editor.content = item.Content;
        editor.addEventListener('change', (e: Event) => {
            const value = (e as CustomEvent<string>).detail;
            item.Content = value;
            this._saveQueue?.enqueue({ content: value });
            window.dispatchEvent(new CustomEvent(ACTIVE_ITEM_TEXT_EVENT, { detail: item.ItemID }));
        });
        const status = document.createElement('span');
        status.className = 'item-save-status tool-muted';
        this._saveStatus = status;
        this._saveQueue?.subscribe((state) => {
            status.textContent = state === 'saving' ? 'Saving…' : state === 'failed' ? 'Could not save — click to retry' : '';
        });
        status.addEventListener('click', () => { void this._saveQueue?.flush(); });
        container.appendChild(editor);
        container.appendChild(status);
    }

    private pasteTemplate(item: Item, templateContent: string): void {
        const separator = item.Content.trim().length > 0 ? '\n\n' : '';
        item.Content = item.Content + separator + templateContent;
        if (this._contentEditor) this._contentEditor.content = item.Content;
        this._saveQueue?.enqueue({ content: item.Content }, 0);
        void this._saveQueue?.flush().then((saved) => {
            if (saved) Popups.add('Template pasted');
        });
    }

    private pendingWork(item: Item): PendingWork {
        return {
            id: `item-${item.ItemID}-autosave`,
            isDirty: () => this.hasPendingItemValues(item),
            flush: async () => {
                this.syncPendingItemValues(item);
                return this._saveQueue?.flush() ?? true;
            },
            prompt: () => ({
                title: 'Changes could not be saved',
                message: 'Your latest item changes are still only on this device.',
                discardLabel: 'Leave without saving',
            }),
        };
    }

    private hasPendingItemValues(item: Item): boolean {
        const title = this._titleEditor?.textContent ?? item.Title;
        const content = this._contentEditor?.content ?? item.Content;
        return title !== item.Title || content !== item.Content || this._saveQueue?.dirty === true;
    }

    private syncPendingItemValues(item: Item): void {
        const title = this._titleEditor?.textContent ?? item.Title;
        const content = this._contentEditor?.content ?? item.Content;
        const patch: { title?: string; content?: string } = {};
        if (title !== item.Title) {
            item.Title = title;
            patch.title = title;
        }
        if (content !== item.Content) {
            item.Content = content;
            patch.content = content;
        }
        if (Object.keys(patch).length > 0) this._saveQueue?.enqueue(patch, 0);
    }

    private async renderCollections(item: Item, container: HTMLElement): Promise<void> {
        container.innerHTML = '';

        const children = this.buildCollectionSection('Children');
        const related = this.buildCollectionSection('Related');

        // Backlinks section — lazy-loaded on first expand
        const backlinksSection = document.createElement('section');
        backlinksSection.className = 'item-collection-section';

        const backlinksToggle = document.createElement('button');
        backlinksToggle.className = 'item-collection-toggle';
        backlinksToggle.textContent = 'Backlinks ▶';
        backlinksSection.appendChild(backlinksToggle);

        const backlinksContent = document.createElement('div');
        backlinksContent.className = 'item-collection-content item-collection-content--hidden';
        backlinksSection.appendChild(backlinksContent);

        let backlinksLoaded = false;
        backlinksToggle.addEventListener('click', () => {
            const nowHidden = backlinksContent.classList.toggle('item-collection-content--hidden');
            backlinksToggle.textContent = `Backlinks ${nowHidden ? '▶' : '▼'}`;
            if (!nowHidden && !backlinksLoaded) {
                backlinksLoaded = true;
                void this.renderCollectionCards({
                    container: backlinksContent,
                    emptyMessage: 'No backlinks.',
                    errorMessage: 'Failed to load backlinks.',
                    grouped: true,
                    showParent: true,
                    loader: () => itemApi.GetBacklinks(item.ItemID),
                });
            }
        });

        container.appendChild(children.section);
        container.appendChild(related.section);
        container.appendChild(backlinksSection);

        // The phone strip shows one Related count for children and related together.
        const counts = { children: 0, related: 0 };
        const publishCount = (): void => {
            this._relatedCount = counts.children + counts.related;
            getRightSidebarHost()?.setCount(this._relatedCount);
        };

        await Promise.all([
            this.renderCollectionCards({
                container: children.content,
                createRow: { contextItemId: item.ItemID, relationship: 'parent', submitLabel: 'Add child' },
                emptyMessage: 'No child items.',
                errorMessage: 'Failed to load child items.',
                grouped: true,
                loader: async () => {
                    const loaded = await itemApi.GetChildren(item.ItemID);
                    counts.children = loaded.length;
                    publishCount();
                    return loaded;
                },
            }),
            this.renderCollectionCards({
                container: related.content,
                emptyMessage: 'No related items.',
                errorMessage: 'Failed to load related items.',
                grouped: true,
                showParent: true,
                loader: async () => {
                    const loaded = await itemApi.GetRelated(item.ItemID);
                    counts.related = loaded.length;
                    publishCount();
                    return loaded;
                },
            }),
        ]);
    }

    /** The comments under the item, for the phone layout only (Z288). */
    private buildBottomComments(): void {
        const bottom = this._bottomComments;
        if (!bottom || bottom.built || getLayout() !== 'phone') return;
        bottom.built = true;
        bottom.host.appendChild(new CommentsView().init({ scope: { kind: 'item', itemId: bottom.itemId } }));
    }

    private buildCollectionSection(
        title: string,
        options: { collapsed?: boolean } = {},
    ): { content: HTMLElement; section: HTMLElement } {
        const section = document.createElement('section');
        section.className = 'item-collection-section';

        const heading = document.createElement('h2');
        heading.textContent = title;
        if (options.collapsed) makeCollapsible(section, heading, title);
        section.appendChild(heading);

        const content = document.createElement('div');
        content.className = 'item-collection-content';
        section.appendChild(content);

        return { content, section };
    }

    private async renderCollectionCards(args: {
        container: HTMLElement;
        createRow?: { contextItemId: number; relationship: 'parent'; submitLabel: string };
        emptyMessage: string;
        errorMessage: string;
        grouped?: boolean;
        showParent?: boolean;
        loader: () => Promise<Item[]>;
    }): Promise<void> {
        args.container.innerHTML = '';
        args.container.appendChild(new LoadingSpinner());

        let items: Item[];
        try {
            items = await args.loader();
        } catch {
            args.container.innerHTML = `<p>${args.errorMessage}</p>`;
            return;
        }

        let draft: CreateDraftState = { attributes: {}, title: '', types: [] };
        let panelOpen = false;
        let createError: string | null = null;
        let attributeKinds: Awaited<ReturnType<typeof loadAttributeKinds>> = {};

        const render = (): void => {
            unregisterContextMenuIn(args.container);
            args.container.innerHTML = '';

            if (createError) {
                const err = document.createElement('p');
                err.className = 'tool-error';
                err.textContent = createError;
                args.container.appendChild(err);
            }

            if (args.createRow) {
                args.container.appendChild(buildAddPanel(
                    { contextItemId: args.createRow.contextItemId, enabled: true, panelMode: true, relationship: args.createRow.relationship, submitLabel: args.createRow.submitLabel },
                    draft,
                    attributeKinds,
                    panelOpen,
                    () => {
                        void (async () => {
                            const title = draft.title.trim();
                            if (!title) {
                                createError = 'Title is required.';
                                render();
                                return;
                            }
                            try {
                                const created = await createItem({
                                    attributes: draft.attributes,
                                    contextItemId: args.createRow!.contextItemId,
                                    relationship: args.createRow!.relationship,
                                    title,
                                    types: draft.types,
                                });
                                items.unshift(created);
                                const keptTypes = draft.types.slice();
                                draft = { attributes: {}, title: '', types: keptTypes };
                                panelOpen = true;
                                createError = null;
                            } catch (error) {
                                createError = (error as Error).message ?? 'Failed to create item.';
                            }
                            render();
                        })();
                    },
                    () => {
                        panelOpen = false;
                        draft = { attributes: {}, title: '', types: [] };
                    },
                ));
            }

            args.container.appendChild(buildItemCardList(items, args.emptyMessage, { ...(args.grouped ? { grouped: true } : {}), ...(args.showParent ? { showParent: true } : {}), onDrop: render }));
        };

        render();

        // Load attribute kinds for the add panel's type-required fields, then re-render
        if (args.createRow) {
            void loadAttributeKinds().then((kinds) => {
                attributeKinds = kinds;
                render();
            });
        }
    }

    private getParentItemId(item: Item): number | null {
        const parentLink = item.Links.find((link) => link.Relationship === 'parent');
        return parentLink?.OtherItemID ?? null;
    }
}

customElements.define('item-screen', ItemScreen);
